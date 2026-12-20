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

/// Matches LibVLC's perceptual cubic volume curve `(percent / 100)^3` so toggling
/// between Lossless (native LibVLC) and DSP playback keeps loudness identical.
#[inline]
pub fn volume_gain(percent: i32) -> f32 {
    if percent <= 0 {
        0.0
    } else if percent >= 100 {
        1.0
    } else {
        let x = percent as f32 / 100.0;
        x * x * x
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
    tank_l: Vec<f32>,
    tank_r: Vec<f32>,
    tank_pos_l: usize,
    tank_pos_r: usize,
    tank_lp_l: f32,
    tank_lp_r: f32,
    tank_damp_alpha: f32,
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

impl DspState {
    fn clear_spatial(&mut self) {
        self.ring_l.fill(0.0);
        self.ring_r.fill(0.0);
        self.write_pos = 0;
        self.tank_l.fill(0.0);
        self.tank_r.fill(0.0);
        self.tank_pos_l = 0;
        self.tank_pos_r = 0;
        self.tank_lp_l = 0.0;
        self.tank_lp_r = 0.0;
        self.was_spatial = false;
    }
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
        let tank_l_len = ((sr as f32 * 0.061) as usize).max(64);
        let tank_r_len = ((sr as f32 * 0.073) as usize).max(64);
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
            tank_l: vec![0.0; tank_l_len],
            tank_r: vec![0.0; tank_r_len],
            tank_pos_l: 0,
            tank_pos_r: 0,
            tank_lp_l: 0.0,
            tank_lp_r: 0.0,
            tank_damp_alpha: 1.0 - (-2.0 * PI * 3800.0 / sr as f32).exp(),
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
            st.clear_spatial();
            st.bass_lp_l = 0.0;
            st.bass_lp_r = 0.0;
            st.vc_prev_in = 0.0;
            st.vc_prev_out = 0.0;
            st.norm_gain = 1.0;
            st.last_norm_gain = 1.0;
            st.night_gain = 1.0;
            st.last_night_gain = 1.0;
            st.last_gain = None;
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

        // Ultra-fast pass-through when all DSP effects are off (always-attached pipeline stays ~0.1% CPU).
        if !p.any_dsp_active() && active_duck >= 0.99 {
            if st.was_spatial {
                st.clear_spatial();
            }
            st.bass_lp_l = 0.0;
            st.bass_lp_r = 0.0;
            st.vc_prev_in = 0.0;
            st.vc_prev_out = 0.0;
            st.norm_gain = 1.0;
            st.last_norm_gain = 1.0;
            st.night_gain = 1.0;
            st.last_night_gain = 1.0;

            if (target_vol - 1.0).abs() < 1e-4 && (prev_vol - 1.0).abs() < 1e-4 {
                for s in samples.iter_mut() {
                    if !s.is_finite() {
                        *s = 0.0;
                    }
                }
                return;
            }
            let vol_step = (target_vol - prev_vol) / n_frames as f32;
            let mut cur_vol = prev_vol;
            for frame in samples.chunks_exact_mut(2) {
                cur_vol += vol_step;
                let l = if frame[0].is_finite() {
                    frame[0] * cur_vol
                } else {
                    0.0
                };
                let r = if frame[1].is_finite() {
                    frame[1] * cur_vol
                } else {
                    0.0
                };
                frame[0] = soft_clip(l);
                frame[1] = soft_clip(r);
            }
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
        let headroom_sp = 1.0 / (1.0 + 0.34 * (w - 1.0).max(0.0) + 0.22 * d + 0.22 * r);
        let use_reverb = use_spatial && (r > 0.01 || d > 0.01);

        if p.mono_enabled || !p.vocal_clarity {
            st.vc_prev_in = 0.0;
            st.vc_prev_out = 0.0;
        }
        if !use_spatial && st.was_spatial {
            st.clear_spatial();
        } else if use_spatial {
            st.was_spatial = true;
        }

        let c1 = 0.24 * d;
        let c2 = 0.18 * r;
        let c3 = 0.15 * (0.5 * d + 0.5 * r);
        let c4 = 0.12 * r;
        let tank_fb = (0.30 + 0.40 * r).clamp(0.0, 0.70);
        let tank_wet = 0.34 * r + 0.12 * d;
        let damp_alpha = st.tank_damp_alpha;
        let hist = st.hist_frames;
        let d1 = st.d1;
        let d2 = st.d2;
        let d3 = st.d3;
        let d4 = st.d4;
        let tank_len_l = st.tank_l.len();
        let tank_len_r = st.tank_r.len();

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
                    let dry_l = m_sc + s_sc;
                    let dry_r = m_sc - s_sc;

                    let wp = st.write_pos;
                    st.ring_l[wp] = dry_l;
                    st.ring_r[wp] = dry_r;
                    if use_reverb {
                        let i1 = (wp + hist - d1) % hist;
                        let i2 = (wp + hist - d2) % hist;
                        let i3 = (wp + hist - d3) % hist;
                        let i4 = (wp + hist - d4) % hist;
                        let er_l = st.ring_r[i1] * c1 + st.ring_l[i2] * c2
                            - st.ring_r[i3] * c3
                            + st.ring_l[i4] * c4;
                        let er_r = -st.ring_l[i1] * c1 + st.ring_r[i2] * c2
                            + st.ring_l[i3] * c3
                            - st.ring_r[i4] * c4;

                        // Warm orthogonal cross-coupled feedback hall diffusion tank.
                        let tp_l = st.tank_pos_l;
                        let tp_r = st.tank_pos_r;
                        let dl = st.tank_l[tp_l];
                        let dr = st.tank_r[tp_r];
                        st.tank_lp_l += damp_alpha * (dl - st.tank_lp_l);
                        st.tank_lp_r += damp_alpha * (dr - st.tank_lp_r);
                        let rot_l = 0.70710678 * (st.tank_lp_l - st.tank_lp_r);
                        let rot_r = 0.70710678 * (st.tank_lp_l + st.tank_lp_r);
                        st.tank_l[tp_l] = (dry_l * 0.55 + er_l * 0.35) + rot_l * tank_fb;
                        st.tank_r[tp_r] = (dry_r * 0.55 + er_r * 0.35) + rot_r * tank_fb;
                        st.tank_pos_l = (tp_l + 1) % tank_len_l;
                        st.tank_pos_r = (tp_r + 1) % tank_len_r;

                        l = dry_l + er_l + rot_l * tank_wet;
                        rv = dry_r + er_r + rot_r * tank_wet;
                    } else {
                        l = dry_l;
                        rv = dry_r;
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

    #[test]
    fn passthrough_is_transparent_when_dsp_disabled() {
        let dsp = SpatialAudioProcessor::new(48_000);
        dsp.configure(DspParams {
            spatial_enabled: false,
            volume_percent: 100,
            ..Default::default()
        });
        let orig = vec![0.4f32, -0.25, 0.12, 0.65, -0.5, 0.3];
        let mut buf = orig.clone();
        dsp.process_interleaved(&mut buf);
        assert_eq!(buf, orig);
    }

    #[test]
    fn concert_hall_widens_stereo_and_produces_decaying_reverb_tail_without_clipping() {
        let dsp = SpatialAudioProcessor::new(48_000);
        dsp.configure(DspParams {
            spatial_enabled: true,
            width: 175,
            room_size: 55,
            depth: 45,
            volume_percent: 100,
            ..Default::default()
        });

        // Feed a 20ms stereo burst followed by 250ms of silence to measure widening & hall tail.
        let burst_frames = 960;
        let tail_frames = 12_000;
        let mut buf = vec![0.0f32; (burst_frames + tail_frames) * 2];
        for i in 0..burst_frames {
            let t = i as f32 / 48_000.0;
            buf[i * 2] = 0.65 * (2.0 * PI * 440.0 * t).sin();
            buf[i * 2 + 1] = 0.45 * (2.0 * PI * 440.0 * t).sin();
        }
        dsp.process_interleaved(&mut buf);

        // Verify peak stays strictly bounded below 1.0 (zero digital clipping).
        let peak = buf.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
        assert!(peak > 0.3 && peak < 1.0, "unexpected peak: {}", peak);

        // Verify distinct early/late Concert Hall reverb tail well after the 20ms burst ends (e.g. 80ms..160ms).
        let mid_tail = &buf[3840 * 2..7680 * 2];
        let tail_energy: f32 = mid_tail.iter().map(|&x| x * x).sum::<f32>() / mid_tail.len() as f32;
        assert!(
            tail_energy > 1e-4,
            "Concert Hall reverb tail too weak: {}",
            tail_energy
        );

        // Verify stereo decorrelation (L != R) in the Concert Hall tail.
        let side_energy: f32 = mid_tail
            .chunks_exact(2)
            .map(|f| {
                let s = 0.5 * (f[0] - f[1]);
                s * s
            })
            .sum::<f32>()
            / (mid_tail.len() / 2) as f32;
        assert!(
            side_energy > 1e-5,
            "Concert Hall tail should be stereo-decorrelated: {}",
            side_energy
        );
    }

    #[test]
    fn volume_curve_matches_libvlc_cubic_and_concert_hall_avoids_loudness_jump() {
        assert_eq!(volume_gain(0), 0.0);
        assert_eq!(volume_gain(100), 1.0);
        assert!((volume_gain(50) - 0.125).abs() < 1e-5);
        assert!((volume_gain(80) - 0.512).abs() < 1e-5);

        let frames = 24_000; // 500ms at 48 kHz
        let mut dry = vec![0.0f32; frames * 2];
        for i in 0..frames {
            let t = i as f32 / 48_000.0;
            let mid = 0.35 * (2.0 * PI * 330.0 * t).sin() + 0.20 * (2.0 * PI * 660.0 * t).sin();
            let side = 0.12 * (2.0 * PI * 520.0 * t).sin();
            dry[i * 2] = mid + side;
            dry[i * 2 + 1] = mid - side;
        }

        let dsp_dry = SpatialAudioProcessor::new(48_000);
        dsp_dry.configure(DspParams {
            spatial_enabled: false,
            volume_percent: 70,
            ..Default::default()
        });
        let mut dry_out = dry.clone();
        dsp_dry.process_interleaved(&mut dry_out);

        let dsp_hall = SpatialAudioProcessor::new(48_000);
        dsp_hall.configure(DspParams {
            spatial_enabled: true,
            width: 175,
            room_size: 55,
            depth: 45,
            volume_percent: 70,
            ..Default::default()
        });
        let mut hall_out = dry.clone();
        dsp_hall.process_interleaved(&mut hall_out);

        let rms = |slice: &[f32]| -> f32 {
            (slice.iter().map(|&x| x * x).sum::<f32>() / slice.len() as f32).sqrt()
        };
        // Compare steady-state second half after reverb tank settles.
        let half = frames;
        let dry_rms = rms(&dry_out[half..]);
        let hall_rms = rms(&hall_out[half..]);
        assert!(
            hall_rms <= dry_rms * 1.05,
            "Concert Hall jumped louder than dry: hall={} dry={}",
            hall_rms,
            dry_rms
        );
        assert!(
            hall_rms >= dry_rms * 0.60,
            "Concert Hall too quiet relative to dry: hall={} dry={}",
            hall_rms,
            dry_rms
        );
    }
}
