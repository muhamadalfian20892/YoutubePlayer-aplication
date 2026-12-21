use std::f32::consts::PI;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::core::constants::{
    DEFAULT_PREAMP_PERCENT, EQUALIZER_BANDS, EQUALIZER_FREQUENCIES, EQUALIZER_MAX_GAIN,
    EQUALIZER_MIN_GAIN, PREAMP_MAX_PERCENT, PREAMP_MIN_PERCENT,
};

const EQ_Q: f64 = 1.41;
const EQ_ACTIVE_THRESHOLD_DB: f32 = 0.05;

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
    pub eq_enabled: bool,
    pub eq_preamp: i32,
    pub eq_bands: [f32; EQUALIZER_BANDS],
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
            eq_enabled: false,
            eq_preamp: DEFAULT_PREAMP_PERCENT,
            eq_bands: [0.0; EQUALIZER_BANDS],
        }
    }
}

impl DspParams {
    pub fn eq_active(&self) -> bool {
        self.eq_enabled
            && (self.eq_preamp != DEFAULT_PREAMP_PERCENT
                || self
                    .eq_bands
                    .iter()
                    .any(|&g| g.is_finite() && g.abs() >= EQ_ACTIVE_THRESHOLD_DB))
    }

    pub fn any_dsp_active(&self) -> bool {
        self.spatial_enabled
            || self.mono_enabled
            || self.normalization_enabled
            || self.bass_boost > 0
            || self.vocal_clarity
            || self.night_mode
            || self.duck_factor < 0.99
            || self.eq_active()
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

/// Converts EQ preamp slider (0..=200, default 100 -> -12 dB..+12 dB) into linear gain.
#[inline]
pub fn eq_preamp_gain(preamp_percent: i32) -> f32 {
    let clamped = preamp_percent.clamp(PREAMP_MIN_PERCENT, PREAMP_MAX_PERCENT);
    if clamped == DEFAULT_PREAMP_PERCENT {
        return 1.0;
    }
    let db = ((clamped - 100) as f32 / 100.0) * 12.0;
    10.0_f32.powf(db / 20.0)
}

#[derive(Debug, Clone, Copy)]
struct BiquadCoeffs {
    active: bool,
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl BiquadCoeffs {
    const fn bypass() -> Self {
        Self {
            active: false,
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }

    /// RBJ Audio EQ Cookbook peaking EQ biquad coefficients (Q = 1.41).
    fn peaking(sample_rate: u32, freq_hz: u32, gain_db: f32) -> Self {
        if !gain_db.is_finite() || gain_db.abs() < EQ_ACTIVE_THRESHOLD_DB {
            return Self::bypass();
        }
        let fs = sample_rate.max(8_000) as f64;
        let f0 = (freq_hz as f64).min(fs * 0.45);
        let gain = gain_db.clamp(EQUALIZER_MIN_GAIN, EQUALIZER_MAX_GAIN) as f64;
        let a = 10.0_f64.powf(gain / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * f0 / fs;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * EQ_Q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;
        let inv_a0 = 1.0 / a0;

        Self {
            active: true,
            b0: b0 * inv_a0,
            b1: b1 * inv_a0,
            b2: b2 * inv_a0,
            a1: a1 * inv_a0,
            a2: a2 * inv_a0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct BiquadState {
    z1_l: f64,
    z2_l: f64,
    z1_r: f64,
    z2_r: f64,
}

impl BiquadState {
    #[inline]
    fn flush_denormals(&mut self) {
        if self.z1_l.abs() < 1e-25 {
            self.z1_l = 0.0;
        }
        if self.z2_l.abs() < 1e-25 {
            self.z2_l = 0.0;
        }
        if self.z1_r.abs() < 1e-25 {
            self.z1_r = 0.0;
        }
        if self.z2_r.abs() < 1e-25 {
            self.z2_r = 0.0;
        }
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
    eq_cached_bands: [f32; EQUALIZER_BANDS],
    eq_coeffs: [BiquadCoeffs; EQUALIZER_BANDS],
    eq_states: [BiquadState; EQUALIZER_BANDS],
    last_eq_preamp: f32,
    was_eq: bool,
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

    fn clear_eq(&mut self) {
        self.eq_states = [BiquadState::default(); EQUALIZER_BANDS];
        self.last_eq_preamp = 1.0;
        self.was_eq = false;
    }

    fn update_eq_coeffs(&mut self, bands: &[f32; EQUALIZER_BANDS]) {
        for i in 0..EQUALIZER_BANDS {
            let target = if bands[i].is_finite() {
                bands[i].clamp(EQUALIZER_MIN_GAIN, EQUALIZER_MAX_GAIN)
            } else {
                0.0
            };
            if (target - self.eq_cached_bands[i]).abs() > 1e-4 {
                self.eq_cached_bands[i] = target;
                self.eq_coeffs[i] =
                    BiquadCoeffs::peaking(self.sample_rate, EQUALIZER_FREQUENCIES[i], target);
                if !self.eq_coeffs[i].active {
                    self.eq_states[i] = BiquadState::default();
                }
            }
        }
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
            eq_cached_bands: [0.0; EQUALIZER_BANDS],
            eq_coeffs: [BiquadCoeffs::bypass(); EQUALIZER_BANDS],
            eq_states: [BiquadState::default(); EQUALIZER_BANDS],
            last_eq_preamp: 1.0,
            was_eq: false,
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
        next.eq_preamp = next.eq_preamp.clamp(PREAMP_MIN_PERCENT, PREAMP_MAX_PERCENT);
        for g in &mut next.eq_bands {
            *g = if g.is_finite() {
                g.clamp(EQUALIZER_MIN_GAIN, EQUALIZER_MAX_GAIN)
            } else {
                0.0
            };
        }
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
            st.clear_eq();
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
            if st.was_eq {
                st.clear_eq();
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

        // 3. Real-time 10-band stereo peaking biquad EQ + preamp (zero heap allocs).
        if p.eq_active() {
            st.update_eq_coeffs(&p.eq_bands);
            st.was_eq = true;
            for band in 0..EQUALIZER_BANDS {
                let c = st.eq_coeffs[band];
                if !c.active {
                    continue;
                }
                let s = &mut st.eq_states[band];
                let mut z1_l = s.z1_l;
                let mut z2_l = s.z2_l;
                let mut z1_r = s.z1_r;
                let mut z2_r = s.z2_r;
                for frame in samples.chunks_exact_mut(2) {
                    let xl = frame[0] as f64;
                    let yl = c.b0 * xl + z1_l;
                    z1_l = c.b1 * xl - c.a1 * yl + z2_l;
                    z2_l = c.b2 * xl - c.a2 * yl;
                    frame[0] = yl as f32;

                    let xr = frame[1] as f64;
                    let yr = c.b0 * xr + z1_r;
                    z1_r = c.b1 * xr - c.a1 * yr + z2_r;
                    z2_r = c.b2 * xr - c.a2 * yr;
                    frame[1] = yr as f32;
                }
                s.z1_l = z1_l;
                s.z2_l = z2_l;
                s.z1_r = z1_r;
                s.z2_r = z2_r;
                s.flush_denormals();
            }

            let target_preamp = eq_preamp_gain(p.eq_preamp);
            let prev_preamp = st.last_eq_preamp;
            st.last_eq_preamp = target_preamp;
            if (target_preamp - 1.0).abs() > 1e-4 || (prev_preamp - 1.0).abs() > 1e-4 {
                let preamp_step = (target_preamp - prev_preamp) / n_frames as f32;
                let mut cur_preamp = prev_preamp;
                for frame in samples.chunks_exact_mut(2) {
                    cur_preamp += preamp_step;
                    frame[0] *= cur_preamp;
                    frame[1] *= cur_preamp;
                }
            }
        } else if st.was_eq {
            st.clear_eq();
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

    #[test]
    fn eq_disabled_or_flat_is_bit_transparent() {
        let orig = vec![0.42f32, -0.31, 0.15, 0.77, -0.62, 0.08, -0.05, 0.33];

        // Disabled EQ with extreme band/preamp values must remain bit-transparent.
        let dsp_off = SpatialAudioProcessor::new(48_000);
        dsp_off.configure(DspParams {
            eq_enabled: false,
            eq_preamp: 180,
            eq_bands: [12.0; EQUALIZER_BANDS],
            volume_percent: 100,
            ..Default::default()
        });
        let mut buf_off = orig.clone();
        dsp_off.process_interleaved(&mut buf_off);
        assert_eq!(buf_off, orig);

        // Enabled EQ with flat bands (all 0 dB) and default preamp (100%) must also be bit-transparent.
        let dsp_flat = SpatialAudioProcessor::new(48_000);
        dsp_flat.configure(DspParams {
            eq_enabled: true,
            eq_preamp: 100,
            eq_bands: [0.0; EQUALIZER_BANDS],
            volume_percent: 100,
            ..Default::default()
        });
        let mut buf_flat = orig.clone();
        dsp_flat.process_interleaved(&mut buf_flat);
        assert_eq!(buf_flat, orig);
    }

    #[test]
    fn eq_1000hz_peaking_biquad_boosts_and_cuts_cleanly() {
        let sr = 48_000u32;
        let frames = 9_600; // 200ms at 48 kHz
        let mut sine = vec![0.0f32; frames * 2];
        for i in 0..frames {
            let t = i as f32 / sr as f32;
            let v = 0.12 * (2.0 * PI * 1000.0 * t).sin();
            sine[i * 2] = v;
            sine[i * 2 + 1] = v;
        }
        let rms = |slice: &[f32]| -> f32 {
            (slice.iter().map(|&x| x * x).sum::<f32>() / slice.len() as f32).sqrt()
        };
        let dry_rms = rms(&sine[frames..]);

        // Band index 4 is 1000 Hz.
        assert_eq!(EQUALIZER_FREQUENCIES[4], 1000);

        let mut boost_bands = [0.0f32; EQUALIZER_BANDS];
        boost_bands[4] = 12.0;
        let dsp_boost = SpatialAudioProcessor::new(sr);
        dsp_boost.configure(DspParams {
            eq_enabled: true,
            eq_preamp: 100,
            eq_bands: boost_bands,
            volume_percent: 100,
            ..Default::default()
        });
        let mut boosted = sine.clone();
        dsp_boost.process_interleaved(&mut boosted);
        let boost_ratio = rms(&boosted[frames..]) / dry_rms;
        // +12 dB == 10^(12/20) ~= 3.981x
        assert!(
            (boost_ratio - 3.981).abs() < 0.15,
            "expected ~3.98x boost at 1000 Hz, got {:.3}x",
            boost_ratio
        );

        let mut cut_bands = [0.0f32; EQUALIZER_BANDS];
        cut_bands[4] = -12.0;
        let dsp_cut = SpatialAudioProcessor::new(sr);
        dsp_cut.configure(DspParams {
            eq_enabled: true,
            eq_preamp: 100,
            eq_bands: cut_bands,
            volume_percent: 100,
            ..Default::default()
        });
        let mut cut = sine.clone();
        dsp_cut.process_interleaved(&mut cut);
        let cut_ratio = rms(&cut[frames..]) / dry_rms;
        // -12 dB == 10^(-12/20) ~= 0.251x
        assert!(
            (cut_ratio - 0.251).abs() < 0.03,
            "expected ~0.251x cut at 1000 Hz, got {:.3}x",
            cut_ratio
        );

        // Verify reset clears internal biquad delay state so silence stays strictly silent.
        dsp_boost.reset();
        let mut silence = vec![0.0f32; 512];
        dsp_boost.process_interleaved(&mut silence);
        assert!(silence.iter().all(|&x| x == 0.0));
    }

    #[test]
    fn eq_max_boost_with_concert_hall_stays_bounded_by_soft_clip() {
        let sr = 48_000u32;
        let frames = 4_800; // 100ms
        let mut buf = vec![0.0f32; frames * 2];
        for i in 0..frames {
            let t = i as f32 / sr as f32;
            buf[i * 2] = 0.85 * (2.0 * PI * 1000.0 * t).sin() + 0.4 * (2.0 * PI * 170.0 * t).sin();
            buf[i * 2 + 1] =
                0.80 * (2.0 * PI * 3000.0 * t).sin() + 0.4 * (2.0 * PI * 60.0 * t).sin();
        }

        let dsp = SpatialAudioProcessor::new(sr);
        dsp.configure(DspParams {
            spatial_enabled: true,
            width: 250,
            room_size: 100,
            depth: 100,
            bass_boost: 100,
            eq_enabled: true,
            eq_preamp: 200,
            eq_bands: [20.0; EQUALIZER_BANDS],
            volume_percent: 100,
            ..Default::default()
        });
        dsp.process_interleaved(&mut buf);

        assert!(buf.iter().all(|x| x.is_finite()));
        let peak = buf.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
        assert!(
            peak > 0.92 && peak < 1.0,
            "expected soft-clipped bounded peak in (0.92, 1.0), got {}",
            peak
        );
    }
}
