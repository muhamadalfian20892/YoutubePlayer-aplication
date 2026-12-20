use std::f32::consts::PI;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct DspParams {
    pub spatial_enabled: bool,
    pub width: i32,
    pub room_size: i32,
    pub depth: i32,
    pub mono_enabled: bool,
    pub normalization_enabled: bool,
    pub volume_percent: i32,
    pub bass_boost: i32,
    pub vocal_clarity: bool,
    pub night_mode: bool,
    pub duck_factor: f32,
}

impl Default for DspParams {
    fn default() -> Self {
        Self {
            spatial_enabled: false,
            width: 175,
            room_size: 35,
            depth: 45,
            mono_enabled: false,
            normalization_enabled: false,
            volume_percent: 100,
            bass_boost: 0,
            vocal_clarity: false,
            night_mode: false,
            duck_factor: 1.0,
        }
    }
}

impl DspParams {
    pub fn any_dsp_active(&self) -> bool {
        self.spatial_enabled
            || self.mono_enabled
            || self.normalization_enabled
            || self.bass_boost > 0
            || self.vocal_clarity
            || self.night_mode
            || self.duck_factor < 0.99
    }
}

#[inline]
pub fn soft_clip(x: f32) -> f32 {
    if x > 0.92 {
        let d = x - 0.92;
        0.92 + 0.08 * d / (0.08 + d)
    } else if x < -0.92 {
        let d = -0.92 - x;
        -0.92 - 0.08 * d / (0.08 + d)
    } else {
        x
    }
}

#[inline]
fn volume_gain(percent: i32) -> f32 {
    if percent <= 0 {
        0.0
    } else if percent >= 100 {
        1.0
    } else {
        (percent as f32 / 100.0).powf(1.8)
    }
}

struct DspState {
    sample_rate: u32,
    hist_frames: usize,
    ring_l: Vec<f32>,
    ring_r: Vec<f32>,
    write_pos: usize,
    d1: usize,
    d2: usize,
    d3: usize,
    d4: usize,
    bass_alpha: f32,
    bass_lp_l: f32,
    bass_lp_r: f32,
    vc_hp_r: f32,
    vc_prev_in: f32,
    vc_prev_out: f32,
    norm_gain: f32,
    last_norm_gain: f32,
    night_gain: f32,
    last_night_gain: f32,
    last_gain: Option<f32>,
    was_spatial: bool,
}

pub struct SpatialAudioProcessor {
    params: Mutex<DspParams>,
    duck: Mutex<(f32, Option<Instant>)>,
    state: Mutex<DspState>,
}

impl SpatialAudioProcessor {
    pub fn new(sample_rate: u32) -> Arc<Self> {
        let sr = sample_rate.max(8_000);
        let hist_frames = ((sr as f32 * 0.12) as usize).max(64);
        let state = DspState {
            sample_rate: sr,
            hist_frames,
            ring_l: vec![0.0; hist_frames],
            ring_r: vec![0.0; hist_frames],
            write_pos: 0,
            d1: ((sr as f32 * 0.011) as usize).clamp(1, hist_frames - 1),
            d2: ((sr as f32 * 0.019) as usize).clamp(1, hist_frames - 1),
            d3: ((sr as f32 * 0.031) as usize).clamp(1, hist_frames - 1),
            d4: ((sr as f32 * 0.047) as usize).clamp(1, hist_frames - 1),
            bass_alpha: 1.0 - (-2.0 * PI * 135.0 / sr as f32).exp(),
            bass_lp_l: 0.0,
            bass_lp_r: 0.0,
            vc_hp_r: (-2.0 * PI * 200.0 / sr as f32).exp(),
            vc_prev_in: 0.0,
            vc_prev_out: 0.0,
            norm_gain: 1.0,
            last_norm_gain: 1.0,
            night_gain: 1.0,
            last_night_gain: 1.0,
            last_gain: None,
            was_spatial: false,
        };
        Arc::new(Self {
            params: Mutex::new(DspParams::default()),
            duck: Mutex::new((1.0, None)),
            state: Mutex::new(state),
        })
    }

    pub fn configure(&self, mut next: DspParams) {
        next.width = next.width.clamp(100, 250);
        next.room_size = next.room_size.clamp(0, 100);
        next.depth = next.depth.clamp(0, 100);
        next.volume_percent = next.volume_percent.clamp(0, 100);
        next.bass_boost = next.bass_boost.clamp(0, 100);
        next.duck_factor = next.duck_factor.clamp(0.15, 1.0);
        if let Ok(mut guard) = self.params.lock() {
            *guard = next;
        }
    }

    pub fn params(&self) -> DspParams {
        self.params.lock().map(|g| *g).unwrap_or_default()
    }

    pub fn trigger_duck(&self, duration_s: f32, level: f32) {
        let dur = Duration::from_secs_f32(duration_s.clamp(0.1, 6.0));
        let lvl = level.clamp(0.15, 1.0);
        if let Ok(mut guard) = self.duck.lock() {
            *guard = (lvl, Some(Instant::now() + dur));
        }
    }

    pub fn reset(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.ring_l.fill(0.0);
            st.ring_r.fill(0.0);
            st.write_pos = 0;
            st.bass_lp_l = 0.0;
            st.bass_lp_r = 0.0;
            st.vc_prev_in = 0.0;
            st.vc_prev_out = 0.0;
            st.norm_gain = 1.0;
            st.last_norm_gain = 1.0;
            st.night_gain = 1.0;
            st.last_night_gain = 1.0;
            st.last_gain = None;
            st.was_spatial = false;
        }
        if let Ok(mut d) = self.duck.lock() {
            d.1 = None;
        }
    }

    /// Processes interleaved stereo f32 PCM samples in-place.
    pub fn process_interleaved(&self, samples: &mut [f32]) {
        let n_frames = samples.len() / 2;
        if n_frames == 0 {
            return;
        }
        let p = self.params();
        let active_duck = self
            .duck
            .lock()
            .ok()
            .and_then(|d| {
                if d.1.map(|until| Instant::now() < until).unwrap_or(false) {
                    Some(d.0)
                } else {
                    None
                }
            })
            .unwrap_or(p.duck_factor);

        let Ok(mut st) = self.state.lock() else {
            return;
        };

        let target_vol = volume_gain(p.volume_percent) * active_duck;
        let prev_vol = st.last_gain.unwrap_or(target_vol);
        st.last_gain = Some(target_vol);

        if target_vol <= 0.0005 && prev_vol <= 0.0005 {
            samples.fill(0.0);
            return;
        }

        // Sanitize non-finite input samples.
        for s in samples.iter_mut() {
            if !s.is_finite() {
                *s = 0.0;
            }
        }

        // 1. Smooth loudness leveler.
        let (prev_norm, norm_step) = if p.normalization_enabled {
            let mut sq_sum = 0.0f32;
            let mut cur_peak = 0.0f32;
            for frame in samples.chunks_exact(2) {
                let l = frame[0];
                let r = frame[1];
                sq_sum += l * l + r * r;
                cur_peak = cur_peak.max(l.abs()).max(r.abs());
            }
            let cur_rms = (sq_sum / (n_frames * 2) as f32).sqrt();
            let mut target = st.norm_gain;
            if cur_rms > 0.002 {
                target = (0.16 / cur_rms).clamp(0.7, 1.5);
            }
            if cur_peak > 0.0 {
                target = target.min(0.88 / cur_peak);
            }
            let dt = n_frames as f32 / st.sample_rate as f32;
            let tau = if target < st.norm_gain { 0.8 } else { 2.0 };
            let alpha = 1.0 - (-dt / tau).exp();
            st.norm_gain += (target - st.norm_gain) * alpha;
            let prev = st.last_norm_gain;
            st.last_norm_gain = st.norm_gain;
            (prev, (st.norm_gain - prev) / n_frames as f32)
        } else {
            st.norm_gain = 1.0;
            st.last_norm_gain = 1.0;
            (1.0, 0.0)
        };

        let bb_amt = (p.bass_boost as f32 / 100.0) * 0.85;
        let hr_bb = 1.0 / (1.0 + bb_amt * 0.14);
        if p.bass_boost == 0 {
            st.bass_lp_l = 0.0;
            st.bass_lp_r = 0.0;
        }

        let use_spatial = !p.mono_enabled && p.spatial_enabled;
        let w = p.width as f32 / 100.0;
        let r = p.room_size as f32 / 100.0;
        let d = p.depth as f32 / 100.0;
        let headroom_sp = 1.0 / (1.0 + 0.42 * (w - 1.0).max(0.0) + 0.22 * d + 0.20 * r);
        let use_reverb = use_spatial && (r > 0.01 || d > 0.01);

        if p.mono_enabled || !p.vocal_clarity {
            st.vc_prev_in = 0.0;
            st.vc_prev_out = 0.0;
        }
        if !use_spatial && st.was_spatial {
            st.ring_l.fill(0.0);
            st.ring_r.fill(0.0);
            st.write_pos = 0;
            st.was_spatial = false;
        } else if use_spatial {
            st.was_spatial = true;
        }

        let c1 = 0.32 * d;
        let c2 = 0.24 * r;
        let c3 = 0.20 * r;
        let c4 = 0.15 * r;
        let hist = st.hist_frames;
        let d1 = st.d1;
        let d2 = st.d2;
        let d3 = st.d3;
        let d4 = st.d4;

        let mut cur_norm = prev_norm;
        for frame in samples.chunks_exact_mut(2) {
            let mut l = frame[0];
            let mut rv = frame[1];

            if p.normalization_enabled {
                cur_norm += norm_step;
                l *= cur_norm;
                rv *= cur_norm;
            }

            if p.bass_boost > 0 {
                st.bass_lp_l += st.bass_alpha * (l - st.bass_lp_l);
                st.bass_lp_r += st.bass_alpha * (rv - st.bass_lp_r);
                l = (l + st.bass_lp_l * bb_amt) * hr_bb;
                rv = (rv + st.bass_lp_r * bb_amt) * hr_bb;
            }

            if p.mono_enabled {
                let m = 0.5 * (l + rv);
                l = m;
                rv = m;
            } else {
                if p.vocal_clarity {
                    let m = 0.5 * (l + rv);
                    let s = 0.5 * (l - rv);
                    st.vc_prev_out = st.vc_hp_r * (st.vc_prev_out + m - st.vc_prev_in);
                    st.vc_prev_in = m;
                    let m_boost = 0.78 * m + 0.40 * st.vc_prev_out;
                    let s_tame = s * 0.45;
                    l = m_boost + s_tame;
                    rv = m_boost - s_tame;
                }

                if use_spatial {
                    let m = 0.5 * (l + rv);
                    let s = 0.5 * (l - rv);
                    let m_sc = m * headroom_sp;
                    let s_sc = s * (w * headroom_sp);
                    l = m_sc + s_sc;
                    rv = m_sc - s_sc;

                    let wp = st.write_pos;
                    st.ring_l[wp] = l;
                    st.ring_r[wp] = rv;
                    if use_reverb {
                        let i1 = (wp + hist - d1) % hist;
                        let i2 = (wp + hist - d2) % hist;
                        let i3 = (wp + hist - d3) % hist;
                        let i4 = (wp + hist - d4) % hist;
                        l += st.ring_r[i1] * c1 + st.ring_l[i2] * c2 - st.ring_r[i3] * c3 + st.ring_l[i4] * c4;
                        rv += -st.ring_l[i1] * c1 + st.ring_r[i2] * c2 + st.ring_l[i3] * c3 - st.ring_r[i4] * c4;
                    }
                    st.write_pos = (wp + 1) % hist;
                }
            }

            frame[0] = l;
            frame[1] = rv;
        }

        // 4. Night Listening Mode smooth peak limiter.
        let (prev_night, night_step) = if p.night_mode {
            let mut sq_sum = 0.0f32;
            let mut peak = 0.0f32;
            for frame in samples.chunks_exact(2) {
                sq_sum += frame[0] * frame[0] + frame[1] * frame[1];
                peak = peak.max(frame[0].abs()).max(frame[1].abs());
            }
            let rms = (sq_sum / (n_frames * 2) as f32).sqrt();
            let mut target = st.night_gain;
            if rms > 0.0015 {
                target = (0.11 / rms).clamp(0.35, 1.5);
            }
            if peak > 0.0 {
                target = target.min(0.75 / peak);
            }
            let dt = n_frames as f32 / st.sample_rate as f32;
            let tau = if target < st.night_gain { 0.08 } else { 0.60 };
            let alpha = 1.0 - (-dt / tau).exp();
            st.night_gain += (target - st.night_gain) * alpha;
            let prev = st.last_night_gain;
            st.last_night_gain = st.night_gain;
            (prev, (st.night_gain - prev) / n_frames as f32)
        } else {
            st.night_gain = 1.0;
            st.last_night_gain = 1.0;
            (1.0, 0.0)
        };

        let vol_step = (target_vol - prev_vol) / n_frames as f32;
        let mut cur_vol = prev_vol;
        let mut cur_night = prev_night;
        for frame in samples.chunks_exact_mut(2) {
            cur_vol += vol_step;
            cur_night += night_step;
            let gain = cur_vol * cur_night;
            frame[0] = soft_clip(frame[0] * gain);
            frame[1] = soft_clip(frame[1] * gain);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_sums_channels_equally_and_soft_clip_bounds_output() {
        let dsp = SpatialAudioProcessor::new(48_000);
        dsp.configure(DspParams {
            mono_enabled: true,
            volume_percent: 100,
            ..Default::default()
        });
        let mut buf = vec![0.8f32, -0.2, 5.0, 5.0];
        dsp.process_interleaved(&mut buf);
        assert!((buf[0] - buf[1]).abs() < 1e-5);
        assert!((buf[0] - 0.3).abs() < 1e-4);
        assert!(buf[2] < 1.0 && buf[2] > 0.92);
    }

    #[test]
    fn nvda_ducking_attenuates_audio() {
        let dsp = SpatialAudioProcessor::new(48_000);
        dsp.configure(DspParams {
            volume_percent: 100,
            ..Default::default()
        });
        dsp.trigger_duck(2.0, 0.30);
        let mut buf = vec![0.5f32; 256];
        dsp.process_interleaved(&mut buf);
        assert!(buf.last().copied().unwrap().abs() <= 0.16);
    }
}
