//! Dynamic FFI binding to bundled libvlc.dll + libvlccore.dll with PCM DSP callback support.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use libloading::Library;

use super::dsp::{DspParams, SpatialAudioProcessor};
use super::winmm::WinMmOutput;
use crate::core::constants::{
    DSP_SAMPLE_RATE, EQUALIZER_BANDS, EQUALIZER_MAX_GAIN, EQUALIZER_MIN_GAIN, PREAMP_MAX_PERCENT,
    PREAMP_MIN_PERCENT,
};
use crate::core::paths;
use crate::network::stream_proxy;

#[repr(C)]
struct LibVlcAudioOutputDevice {
    next: *mut LibVlcAudioOutputDevice,
    device: *mut c_char,
    description: *mut c_char,
}

#[derive(Debug, Clone)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerState {
    NothingSpecial,
    Opening,
    Buffering,
    Playing,
    Paused,
    Stopped,
    Ended,
    Error,
}

impl PlayerState {
    fn from_raw(code: c_int) -> Self {
        match code {
            0 => Self::NothingSpecial,
            1 => Self::Opening,
            2 => Self::Buffering,
            3 => Self::Playing,
            4 => Self::Paused,
            5 => Self::Stopped,
            6 => Self::Ended,
            _ => Self::Error,
        }
    }
}

type FnNew = unsafe extern "C" fn(c_int, *const *const c_char) -> *mut c_void;
type FnRelease = unsafe extern "C" fn(*mut c_void);
type FnMediaNewLocation = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type FnMediaAddOption = unsafe extern "C" fn(*mut c_void, *const c_char);
type FnMediaRelease = unsafe extern "C" fn(*mut c_void);
type FnMpNew = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type FnMpSetMedia = unsafe extern "C" fn(*mut c_void, *mut c_void);
type FnMpPlay = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnMpPause = unsafe extern "C" fn(*mut c_void);
type FnMpSetPause = unsafe extern "C" fn(*mut c_void, c_int);
type FnMpStop = unsafe extern "C" fn(*mut c_void);
type FnMpIsPlaying = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnMpGetState = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnMpGetTime = unsafe extern "C" fn(*mut c_void) -> i64;
type FnMpSetTime = unsafe extern "C" fn(*mut c_void, i64);
type FnMpGetLength = unsafe extern "C" fn(*mut c_void) -> i64;
type FnMpSetRate = unsafe extern "C" fn(*mut c_void, f32) -> c_int;
type FnMpSetHwnd = unsafe extern "C" fn(*mut c_void, *mut c_void);
type FnAudioSetVol = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type FnAudioGetVol = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnAudioDevEnum = unsafe extern "C" fn(*mut c_void) -> *mut LibVlcAudioOutputDevice;
type FnAudioDevListRelease = unsafe extern "C" fn(*mut LibVlcAudioOutputDevice);
type FnAudioDevSet = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char);
type FnEqNew = unsafe extern "C" fn() -> *mut c_void;
type FnEqRelease = unsafe extern "C" fn(*mut c_void);
type FnEqSetPreamp = unsafe extern "C" fn(*mut c_void, f32) -> c_int;
type FnEqSetAmp = unsafe extern "C" fn(*mut c_void, f32, c_uint) -> c_int;
type FnMpSetEq = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;

type AudioPlayCb = unsafe extern "C" fn(*mut c_void, *const c_void, c_uint, i64);
type AudioPauseCb = unsafe extern "C" fn(*mut c_void, i64);
type AudioResumeCb = unsafe extern "C" fn(*mut c_void, i64);
type AudioFlushCb = unsafe extern "C" fn(*mut c_void, i64);
type AudioDrainCb = unsafe extern "C" fn(*mut c_void);
type FnAudioSetCallbacks = unsafe extern "C" fn(
    *mut c_void,
    Option<AudioPlayCb>,
    Option<AudioPauseCb>,
    Option<AudioResumeCb>,
    Option<AudioFlushCb>,
    Option<AudioDrainCb>,
    *mut c_void,
);
type FnAudioSetFormat = unsafe extern "C" fn(*mut c_void, *const c_char, c_uint, c_uint);

struct VlcApi {
    _core_lib: Option<Library>,
    _vlc_lib: Library,
    libvlc_new: FnNew,
    libvlc_release: FnRelease,
    libvlc_media_new_location: FnMediaNewLocation,
    libvlc_media_add_option: FnMediaAddOption,
    libvlc_media_release: FnMediaRelease,
    libvlc_media_player_new: FnMpNew,
    libvlc_media_player_release: FnRelease,
    libvlc_media_player_set_media: FnMpSetMedia,
    libvlc_media_player_play: FnMpPlay,
    libvlc_media_player_pause: FnMpPause,
    libvlc_media_player_set_pause: Option<FnMpSetPause>,
    libvlc_media_player_stop: FnMpStop,
    libvlc_media_player_is_playing: FnMpIsPlaying,
    libvlc_media_player_is_seekable: FnMpIsPlaying,
    libvlc_media_player_has_vout: unsafe extern "C" fn(*mut c_void) -> u32,
    libvlc_media_slaves_add: unsafe extern "C" fn(*mut c_void, c_int, u32, *const c_char) -> c_int,
    libvlc_media_player_get_state: FnMpGetState,
    libvlc_media_player_get_time: FnMpGetTime,
    libvlc_media_player_set_time: FnMpSetTime,
    libvlc_media_player_get_length: FnMpGetLength,
    libvlc_media_player_set_rate: FnMpSetRate,
    libvlc_media_player_set_hwnd: FnMpSetHwnd,
    libvlc_audio_set_volume: FnAudioSetVol,
    libvlc_audio_get_volume: FnAudioGetVol,
    libvlc_audio_output_device_enum: FnAudioDevEnum,
    libvlc_audio_output_device_list_release: FnAudioDevListRelease,
    libvlc_audio_output_device_set: FnAudioDevSet,
    libvlc_audio_equalizer_new: FnEqNew,
    libvlc_audio_equalizer_release: FnEqRelease,
    libvlc_audio_equalizer_set_preamp: FnEqSetPreamp,
    libvlc_audio_equalizer_set_amp_at_index: FnEqSetAmp,
    libvlc_media_player_set_equalizer: FnMpSetEq,
    libvlc_audio_set_callbacks: FnAudioSetCallbacks,
    libvlc_audio_set_format: FnAudioSetFormat,
}

unsafe impl Send for VlcApi {}
unsafe impl Sync for VlcApi {}

#[derive(Clone, Copy)]
struct SyncPtr(*mut c_void);

unsafe impl Send for SyncPtr {}
unsafe impl Sync for SyncPtr {}

#[derive(Clone)]
struct EqConfig {
    enabled: bool,
    preamp_percent: i32,
    bands: [f32; EQUALIZER_BANDS],
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            preamp_percent: 100,
            bands: [0.0; EQUALIZER_BANDS],
        }
    }
}

fn normalize_eq_bands(bands: &[f32]) -> [f32; EQUALIZER_BANDS] {
    let mut out = [0.0f32; EQUALIZER_BANDS];
    for (dst, &src) in out.iter_mut().zip(bands.iter()) {
        *dst = if src.is_finite() {
            src.clamp(EQUALIZER_MIN_GAIN, EQUALIZER_MAX_GAIN)
        } else {
            0.0
        };
    }
    out
}

fn eq_config_changed(prev: &EqConfig, next: &EqConfig) -> bool {
    prev.enabled != next.enabled
        || prev.preamp_percent != next.preamp_percent
        || prev
            .bands
            .iter()
            .zip(next.bands.iter())
            .any(|(a, b)| (a - b).abs() > 0.01)
}

fn should_apply_eq_on_player_create(want_dsp: bool, eq_enabled: bool) -> bool {
    !want_dsp && eq_enabled
}

fn should_apply_vlc_equalizer(dsp_active: bool, eq_changed: bool) -> bool {
    !dsp_active && eq_changed
}

fn should_call_vlc_volume(dsp_active: bool) -> bool {
    !dsp_active
}

fn should_update_vlc_rate(cached_rate: f32, target_rate: f32) -> bool {
    (cached_rate - target_rate).abs() >= 0.005
}

#[derive(Clone)]
struct PlayerConfig {
    volume: i32,
    rate: f32,
    hwnd: SyncPtr,
    audio_device_id: String,
    eq: EqConfig,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            volume: 100,
            rate: 1.0,
            hwnd: SyncPtr(std::ptr::null_mut()),
            audio_device_id: String::new(),
            eq: EqConfig::default(),
        }
    }
}

fn apply_eq_to_player(
    api: &VlcApi,
    player: *mut c_void,
    enabled: bool,
    preamp_percent: i32,
    bands: &[f32],
) {
    unsafe {
        if !enabled {
            let _ = (api.libvlc_media_player_set_equalizer)(player, std::ptr::null_mut());
            return;
        }
        let eq = (api.libvlc_audio_equalizer_new)();
        if eq.is_null() {
            return;
        }
        let preamp_db = ((preamp_percent.clamp(0, 200) - 100) as f32 / 100.0) * 12.0;
        let _ = (api.libvlc_audio_equalizer_set_preamp)(eq, preamp_db);
        for (idx, &gain) in bands.iter().take(EQUALIZER_BANDS).enumerate() {
            let _ = (api.libvlc_audio_equalizer_set_amp_at_index)(
                eq,
                gain.clamp(-20.0, 20.0),
                idx as c_uint,
            );
        }
        let _ = (api.libvlc_media_player_set_equalizer)(player, eq);
        (api.libvlc_audio_equalizer_release)(eq);
    }
}

fn apply_config_to_player(
    api: &VlcApi,
    player: *mut c_void,
    cfg: &PlayerConfig,
    want_dsp: bool,
) {
    unsafe {
        if !cfg.hwnd.0.is_null() {
            (api.libvlc_media_player_set_hwnd)(player, cfg.hwnd.0);
        }
        if !want_dsp && !cfg.audio_device_id.is_empty() {
            if let Ok(c_dev) = CString::new(cfg.audio_device_id.as_str()) {
                (api.libvlc_audio_output_device_set)(player, std::ptr::null(), c_dev.as_ptr());
            }
        }
        if should_apply_eq_on_player_create(want_dsp, cfg.eq.enabled) {
            apply_eq_to_player(
                api,
                player,
                cfg.eq.enabled,
                cfg.eq.preamp_percent,
                &cfg.eq.bands,
            );
        }
        if !want_dsp {
            let _ = (api.libvlc_audio_set_volume)(player, cfg.volume.clamp(0, 100));
        }
        if (cfg.rate - 1.0).abs() > 0.01 {
            let _ = (api.libvlc_media_player_set_rate)(player, cfg.rate.clamp(0.25, 2.0));
        }
    }
}

struct PcmBridge {
    dsp: Arc<SpatialAudioProcessor>,
    winmm: WinMmOutput,
    paused: Arc<AtomicBool>,
    dsp_active: Arc<AtomicBool>,
    scratch: Mutex<Vec<f32>>,
}

const MAX_PCM_CALLBACK_FRAMES: c_uint = 65_536;
// LibVLC 3.x amem outputs signed 16-bit LE stereo PCM (s16l, 4 bytes/frame) even when FL32 is requested.
const AMEM_PCM_FORMAT: &str = "S16N";

#[inline]
fn decode_s16n_to_f32(src: &[i16], dst: &mut Vec<f32>) {
    const INV_S16: f32 = 1.0 / 32768.0;
    dst.clear();
    dst.reserve(src.len());
    dst.extend(src.iter().map(|&s| s as f32 * INV_S16));
}

unsafe extern "C" fn on_pcm_play(data: *mut c_void, samples: *const c_void, count: c_uint, _pts: i64) {
    if data.is_null() || samples.is_null() || count == 0 || count > MAX_PCM_CALLBACK_FRAMES {
        return;
    }
    let bridge = &*(data as *const PcmBridge);
    if bridge.paused.load(Ordering::Acquire) || !bridge.dsp_active.load(Ordering::Acquire) {
        return;
    }
    let total_samples = (count as usize) * 2;
    let src = std::slice::from_raw_parts(samples as *const i16, total_samples);
    if let Ok(mut buf) = bridge.scratch.lock() {
        if bridge.paused.load(Ordering::Acquire) || !bridge.dsp_active.load(Ordering::Acquire) {
            return;
        }
        decode_s16n_to_f32(src, &mut buf);
        if !bridge.paused.load(Ordering::Acquire) && bridge.dsp_active.load(Ordering::Acquire) {
            bridge.winmm.write_f32(&buf);
        }
    }
}

unsafe extern "C" fn on_pcm_flush(data: *mut c_void, _pts: i64) {
    if data.is_null() {
        return;
    }
    let bridge = &*(data as *const PcmBridge);
    bridge.dsp.reset();
    bridge.winmm.reset();
}

unsafe extern "C" fn on_pcm_pause(data: *mut c_void, _pts: i64) {
    if data.is_null() {
        return;
    }
    let bridge = &*(data as *const PcmBridge);
    bridge.winmm.reset();
}

enum VlcControlCmd {
    Play,
    Pause,
    Stop,
    Seek(i64),
    SetHwnd(usize),
    LoadAndPlay {
        source: CString,
        video_audio: Option<CString>,
        media_opts: Vec<CString>,
        attach_dsp: bool,
        is_video_mode: bool,
        volume: i32,
    },
    Shutdown,
}

pub struct VlcEngine {
    api: Arc<VlcApi>,
    instance: *mut c_void,
    active_player: Arc<RwLock<SyncPtr>>,
    config: Arc<Mutex<PlayerConfig>>,
    video_hwnd: Arc<AtomicUsize>,
    dsp_active: Arc<AtomicBool>,
    vlc_eq_applied: Arc<AtomicBool>,
    dsp: Arc<SpatialAudioProcessor>,
    pcm_bridge: Option<Box<PcmBridge>>,
    paused: Arc<AtomicBool>,
    pending_seek: Mutex<Option<(i64, Instant)>>,
    cmd_tx: mpsc::Sender<VlcControlCmd>,
    worker: Option<JoinHandle<()>>,
}

unsafe impl Send for VlcEngine {}

fn configure_vlc_dll_search_path(dir: &Path) {
    if !dir.is_dir() {
        return;
    }
    let existing = std::env::var_os("PATH").unwrap_or_default();
    let mut entries: Vec<PathBuf> = std::env::split_paths(&existing).collect();
    if !entries.iter().any(|p| p == dir) {
        entries.insert(0, dir.to_path_buf());
        if let Ok(joined) = std::env::join_paths(entries) {
            std::env::set_var("PATH", joined);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::System::LibraryLoader::SetDllDirectoryW;

        let wide: Vec<u16> = dir
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let _ = SetDllDirectoryW(PCWSTR(wide.as_ptr()));
        }
    }
}

fn build_vlc_init_args() -> Vec<CString> {
    vec![
        CString::new("--no-video-title-show").unwrap(),
        CString::new("--quiet").unwrap(),
        CString::new("--http-reconnect").unwrap(),
        CString::new("--prefetch-buffer-size=256").unwrap(),
        CString::new("--prefetch-read-size=32768").unwrap(),
    ]
}

fn build_media_options(source: &str, is_video_mode: bool) -> Vec<CString> {
    // The local proxy already reads ahead, so LibVLC only has to cover decoding.
    let proxied = stream_proxy::extract_token_from_proxy_url(source).is_some();
    let caching = match (is_video_mode, proxied) {
        (true, true) => ":network-caching=1000",
        (true, false) => ":network-caching=2000",
        // Nothing has to arrive from the network anymore, and every wait is heard between Shorts.
        (false, true) if stream_proxy::is_preloaded(source) => ":network-caching=200",
        (false, true) => ":network-caching=400",
        (false, false) => ":network-caching=800",
    };
    let mut opts = vec![
        CString::new(caching).unwrap(),
        CString::new(":http-reconnect").unwrap(),
    ];
    if !is_video_mode {
        opts.push(CString::new(":no-video").unwrap());
        opts.push(CString::new(":no-spu").unwrap());

        // LibVLC 3's MP4 demuxer can stop early on these HTTP audio streams.
        if source.ends_with(".m4a") && proxied {
            opts.push(CString::new(":demux=avformat").unwrap());
        }
    }
    opts
}

fn should_attach_dsp(lossless_bypass: bool, is_video_mode: bool, has_pcm_bridge: bool) -> bool {
    !lossless_bypass && !is_video_mode && has_pcm_bridge
}

/// LibVLC 3.x keeps `--aout=amem` sticky after `libvlc_audio_set_callbacks` is set, so
/// switching from DSP callbacks back to native `mmdevice` (Lossless or Video) or back again
/// must recreate a fresh `libvlc_media_player_t`.
fn needs_player_recreate(has_played: bool, dsp_attached: bool, want_dsp: bool) -> bool {
    (dsp_attached && !want_dsp) || (has_played && !dsp_attached && want_dsp)
}

fn should_enforce_native_volume(dsp_active: bool, current_vol: i32, target_vol: i32) -> bool {
    !dsp_active && current_vol >= 0 && current_vol != target_vol.clamp(0, 100)
}

impl VlcEngine {
    pub fn init(dsp: Arc<SpatialAudioProcessor>) -> Result<Self, String> {
        let vlc_dll = paths::get_resource_path("libs/libvlc.dll");
        let plugins_dir = paths::get_resource_path("libs/plugins");
        if plugins_dir.is_dir() {
            paths::sync_vlc_plugins_cache(&plugins_dir);
            std::env::set_var("VLC_PLUGIN_PATH", &plugins_dir);
        }

        if let Some(vlc_dir) = vlc_dll.parent() {
            if vlc_dll.exists() {
                configure_vlc_dll_search_path(vlc_dir);
            }
        }

        let core_path = vlc_dll
            .parent()
            .map(|d| d.join("libvlccore.dll"))
            .unwrap_or_else(|| PathBuf::from("libvlccore.dll"));

        let core_lib = if core_path.exists() {
            unsafe { Library::new(&core_path).ok() }
        } else {
            None
        };

        let vlc_lib = unsafe {
            if vlc_dll.exists() {
                Library::new(&vlc_dll)
            } else {
                Library::new("libvlc.dll")
            }
        }
        .map_err(|e| format!("Could not load libvlc.dll: {}", e))?;

        let api = unsafe {
            macro_rules! sym {
                ($name:ident, $ty:ty) => {
                    *vlc_lib
                        .get::<$ty>(concat!(stringify!($name), "\0").as_bytes())
                        .map_err(|e| format!("Missing VLC symbol {}: {}", stringify!($name), e))?
                };
            }
            VlcApi {
                libvlc_new: sym!(libvlc_new, FnNew),
                libvlc_release: sym!(libvlc_release, FnRelease),
                libvlc_media_new_location: sym!(libvlc_media_new_location, FnMediaNewLocation),
                libvlc_media_add_option: sym!(libvlc_media_add_option, FnMediaAddOption),
                libvlc_media_release: sym!(libvlc_media_release, FnMediaRelease),
                libvlc_media_player_new: sym!(libvlc_media_player_new, FnMpNew),
                libvlc_media_player_release: sym!(libvlc_media_player_release, FnRelease),
                libvlc_media_player_set_media: sym!(libvlc_media_player_set_media, FnMpSetMedia),
                libvlc_media_player_play: sym!(libvlc_media_player_play, FnMpPlay),
                libvlc_media_player_pause: sym!(libvlc_media_player_pause, FnMpPause),
                libvlc_media_player_set_pause: vlc_lib
                    .get::<FnMpSetPause>(b"libvlc_media_player_set_pause\0")
                    .ok()
                    .map(|f| *f),
                libvlc_media_player_stop: sym!(libvlc_media_player_stop, FnMpStop),
                libvlc_media_player_is_playing: sym!(libvlc_media_player_is_playing, FnMpIsPlaying),
                libvlc_media_player_is_seekable: sym!(libvlc_media_player_is_seekable, FnMpIsPlaying),
                libvlc_media_player_has_vout: sym!(libvlc_media_player_has_vout, unsafe extern "C" fn(*mut c_void) -> u32),
                libvlc_media_slaves_add: sym!(libvlc_media_slaves_add, unsafe extern "C" fn(*mut c_void, c_int, u32, *const c_char) -> c_int),
                libvlc_media_player_get_state: sym!(libvlc_media_player_get_state, FnMpGetState),
                libvlc_media_player_get_time: sym!(libvlc_media_player_get_time, FnMpGetTime),
                libvlc_media_player_set_time: sym!(libvlc_media_player_set_time, FnMpSetTime),
                libvlc_media_player_get_length: sym!(libvlc_media_player_get_length, FnMpGetLength),
                libvlc_media_player_set_rate: sym!(libvlc_media_player_set_rate, FnMpSetRate),
                libvlc_media_player_set_hwnd: sym!(libvlc_media_player_set_hwnd, FnMpSetHwnd),
                libvlc_audio_set_volume: sym!(libvlc_audio_set_volume, FnAudioSetVol),
                libvlc_audio_get_volume: sym!(libvlc_audio_get_volume, FnAudioGetVol),
                libvlc_audio_output_device_enum: sym!(libvlc_audio_output_device_enum, FnAudioDevEnum),
                libvlc_audio_output_device_list_release: sym!(libvlc_audio_output_device_list_release, FnAudioDevListRelease),
                libvlc_audio_output_device_set: sym!(libvlc_audio_output_device_set, FnAudioDevSet),
                libvlc_audio_equalizer_new: sym!(libvlc_audio_equalizer_new, FnEqNew),
                libvlc_audio_equalizer_release: sym!(libvlc_audio_equalizer_release, FnEqRelease),
                libvlc_audio_equalizer_set_preamp: sym!(libvlc_audio_equalizer_set_preamp, FnEqSetPreamp),
                libvlc_audio_equalizer_set_amp_at_index: sym!(libvlc_audio_equalizer_set_amp_at_index, FnEqSetAmp),
                libvlc_media_player_set_equalizer: sym!(libvlc_media_player_set_equalizer, FnMpSetEq),
                libvlc_audio_set_callbacks: sym!(libvlc_audio_set_callbacks, FnAudioSetCallbacks),
                libvlc_audio_set_format: sym!(libvlc_audio_set_format, FnAudioSetFormat),
                _core_lib: core_lib,
                _vlc_lib: vlc_lib,
            }
        };

        let c_args = build_vlc_init_args();
        let ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
        let instance = unsafe { (api.libvlc_new)(ptrs.len() as c_int, ptrs.as_ptr()) };
        if instance.is_null() {
            return Err("libvlc_new returned null".to_string());
        }
        let player = unsafe { (api.libvlc_media_player_new)(instance) };
        if player.is_null() {
            unsafe { (api.libvlc_release)(instance) };
            return Err("libvlc_media_player_new returned null".to_string());
        }

        let paused = Arc::new(AtomicBool::new(false));
        let dsp_active = Arc::new(AtomicBool::new(false));
        let vlc_eq_applied = Arc::new(AtomicBool::new(false));
        let pcm_bridge = WinMmOutput::open(DSP_SAMPLE_RATE, dsp.clone()).map(|winmm| {
            Box::new(PcmBridge {
                dsp: dsp.clone(),
                winmm,
                paused: paused.clone(),
                dsp_active: dsp_active.clone(),
                scratch: Mutex::new(Vec::with_capacity(4096)),
            })
        });

        let api = Arc::new(api);
        let active_player = Arc::new(RwLock::new(SyncPtr(player)));
        let config = Arc::new(Mutex::new(PlayerConfig::default()));
        let video_hwnd = Arc::new(AtomicUsize::new(0));
        let (cmd_tx, cmd_rx) = mpsc::channel::<VlcControlCmd>();
        let worker_api = api.clone();
        let worker_active_player = active_player.clone();
        let worker_config = config.clone();
        let worker_video_hwnd = video_hwnd.clone();
        let worker_dsp_active = dsp_active.clone();
        let worker_vlc_eq_applied = vlc_eq_applied.clone();
        let worker_instance_addr = instance as usize;
        let worker_bridge_addr = pcm_bridge
            .as_deref()
            .map(|b| (b as *const PcmBridge) as usize)
            .unwrap_or(0);

        let worker = std::thread::Builder::new()
            .name("vlc-ctrl".to_string())
            .spawn(move || {
                let mut dsp_attached = false;
                let mut has_played = false;
                let instance_ptr = worker_instance_addr as *mut c_void;
                let mut player_ptr = worker_active_player
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                let bridge_ptr = worker_bridge_addr as *mut c_void;
                let mut next_cmd: Option<VlcControlCmd> = None;
                loop {
                    let cmd = match next_cmd.take() {
                        Some(c) => c,
                        None => match cmd_rx.recv() {
                            Ok(c) => c,
                            Err(_) => break,
                        },
                    };
                    match cmd {
                        VlcControlCmd::Play | VlcControlCmd::Pause => {
                            let mut want_pause = matches!(cmd, VlcControlCmd::Pause);
                            while let Ok(peeked) = cmd_rx.try_recv() {
                                match peeked {
                                    VlcControlCmd::Play => want_pause = false,
                                    VlcControlCmd::Pause => want_pause = true,
                                    other => {
                                        next_cmd = Some(other);
                                        break;
                                    }
                                }
                            }
                            if want_pause {
                                unsafe {
                                    if let Some(set_pause) = worker_api.libvlc_media_player_set_pause {
                                        (set_pause)(player_ptr, 1);
                                    } else {
                                        (worker_api.libvlc_media_player_pause)(player_ptr);
                                    }
                                }
                            } else {
                                unsafe {
                                    let _ = (worker_api.libvlc_media_player_play)(player_ptr);
                                }
                            }
                        }
                        VlcControlCmd::Seek(mut target_ms) => {
                            while let Ok(peeked) = cmd_rx.try_recv() {
                                match peeked {
                                    VlcControlCmd::Seek(newer_ms) => target_ms = newer_ms,
                                    other => {
                                        next_cmd = Some(other);
                                        break;
                                    }
                                }
                            }
                            // If a Seek arrives right after LoadAndPlay while LibVLC is still Opening,
                            // wait briefly until media is seekable (interruptible by any newer command).
                            let mut aborted = false;
                            for _ in 0..60 {
                                let st = PlayerState::from_raw(unsafe {
                                    (worker_api.libvlc_media_player_get_state)(player_ptr)
                                });
                                if !matches!(st, PlayerState::NothingSpecial | PlayerState::Opening)
                                {
                                    break;
                                }
                                if matches!(
                                    next_cmd,
                                    Some(
                                        VlcControlCmd::Stop
                                            | VlcControlCmd::LoadAndPlay { .. }
                                            | VlcControlCmd::Shutdown
                                    )
                                ) {
                                    aborted = true;
                                    break;
                                }
                                if next_cmd.is_none() {
                                    if let Ok(peeked) = cmd_rx.try_recv() {
                                        match peeked {
                                            VlcControlCmd::Seek(newer_ms) => target_ms = newer_ms,
                                            other => {
                                                let cancels = matches!(
                                                    other,
                                                    VlcControlCmd::Stop
                                                        | VlcControlCmd::LoadAndPlay { .. }
                                                        | VlcControlCmd::Shutdown
                                                );
                                                next_cmd = Some(other);
                                                if cancels {
                                                    aborted = true;
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                                std::thread::sleep(Duration::from_millis(25));
                            }
                            if !aborted {
                                unsafe {
                                    (worker_api.libvlc_media_player_set_time)(
                                        player_ptr,
                                        target_ms,
                                    );
                                }
                            }
                        }
                        VlcControlCmd::Stop => unsafe {
                            (worker_api.libvlc_media_player_stop)(player_ptr);
                        },
                        VlcControlCmd::SetHwnd(raw_hwnd) => unsafe {
                            (worker_api.libvlc_media_player_set_hwnd)(
                                player_ptr,
                                raw_hwnd as *mut c_void,
                            );
                        },
                        VlcControlCmd::LoadAndPlay {
                            source,
                            video_audio,
                            media_opts,
                            attach_dsp,
                            is_video_mode,
                            volume,
                        } => {
                            let media = unsafe {
                                (worker_api.libvlc_media_new_location)(
                                    instance_ptr,
                                    source.as_ptr(),
                                )
                            };
                            if media.is_null() {
                                continue;
                            }
                            unsafe {
                                for opt in &media_opts {
                                    (worker_api.libvlc_media_add_option)(media, opt.as_ptr());
                                }
                                if let Some(audio) = video_audio {
                                    const AUDIO_SLAVE: c_int = 1;
                                    let _ = (worker_api.libvlc_media_slaves_add)(media, AUDIO_SLAVE, 4, audio.as_ptr());
                                }
                            }
                            // If a Seek was queued immediately after LoadAndPlay (e.g. audio track switch
                            // or resume position), fold it into :start-time so LibVLC seeks cleanly on open.
                            let mut start_seek_ms: Option<i64> = None;
                            while let Ok(peeked) = cmd_rx.try_recv() {
                                match peeked {
                                    VlcControlCmd::Seek(ms) => start_seek_ms = Some(ms),
                                    other => {
                                        next_cmd = Some(other);
                                        break;
                                    }
                                }
                            }
                            if let Some(ms) = start_seek_ms {
                                if ms > 0 {
                                    if let Ok(opt) =
                                        CString::new(format!(":start-time={:.3}", ms as f64 / 1000.0))
                                    {
                                        unsafe {
                                            (worker_api.libvlc_media_add_option)(media, opt.as_ptr());
                                        }
                                    }
                                }
                            }
                            let want_dsp = attach_dsp && !bridge_ptr.is_null();
                            let active_hwnd = worker_video_hwnd.load(Ordering::SeqCst) as *mut c_void;
                            let cfg_snapshot = worker_config
                                .lock()
                                .map(|mut c| {
                                    c.volume = volume;
                                    c.hwnd = SyncPtr(active_hwnd);
                                    c.clone()
                                })
                                .unwrap_or_default();

                            if needs_player_recreate(has_played, dsp_attached, want_dsp) {
                                // Stop old player FIRST and drain any in-flight `on_pcm_play` callback
                                // before creating/swapping the new player to avoid amem memcpy races.
                                worker_dsp_active.store(false, Ordering::Release);
                                if !bridge_ptr.is_null() {
                                    unsafe {
                                        let bridge = &*(bridge_ptr as *const PcmBridge);
                                        bridge.winmm.reset();
                                    }
                                }
                                unsafe {
                                    (worker_api.libvlc_media_player_stop)(player_ptr);
                                }
                                if !bridge_ptr.is_null() {
                                    unsafe {
                                        let bridge = &*(bridge_ptr as *const PcmBridge);
                                        if let Ok(_drain) = bridge.scratch.lock() {}
                                        bridge.winmm.reset();
                                    }
                                }
                                let new_player =
                                    unsafe { (worker_api.libvlc_media_player_new)(instance_ptr) };
                                if !new_player.is_null() {
                                    apply_config_to_player(
                                        &worker_api,
                                        new_player,
                                        &cfg_snapshot,
                                        want_dsp,
                                    );
                                    worker_vlc_eq_applied.store(
                                        should_apply_eq_on_player_create(
                                            want_dsp,
                                            cfg_snapshot.eq.enabled,
                                        ),
                                        Ordering::Release,
                                    );
                                    let old_player = {
                                        let mut slot = worker_active_player
                                            .write()
                                            .unwrap_or_else(|e| e.into_inner());
                                        let old = slot.0;
                                        *slot = SyncPtr(new_player);
                                        old
                                    };
                                    unsafe {
                                        (worker_api.libvlc_media_player_release)(old_player);
                                    }
                                    player_ptr = new_player;
                                    dsp_attached = false;
                                }
                            }

                            if want_dsp && !dsp_attached {
                                worker_dsp_active.store(true, Ordering::Release);
                                if worker_vlc_eq_applied.swap(false, Ordering::AcqRel) {
                                    unsafe {
                                        let _ = (worker_api.libvlc_media_player_set_equalizer)(
                                            player_ptr,
                                            std::ptr::null_mut(),
                                        );
                                    }
                                }
                                let fmt = CString::new(AMEM_PCM_FORMAT).unwrap();
                                unsafe {
                                    (worker_api.libvlc_audio_set_format)(
                                        player_ptr,
                                        fmt.as_ptr(),
                                        DSP_SAMPLE_RATE,
                                        2,
                                    );
                                    (worker_api.libvlc_audio_set_callbacks)(
                                        player_ptr,
                                        Some(on_pcm_play),
                                        Some(on_pcm_pause),
                                        None,
                                        Some(on_pcm_flush),
                                        None,
                                        bridge_ptr,
                                    );
                                }
                                dsp_attached = true;
                            } else if !want_dsp {
                                worker_dsp_active.store(false, Ordering::Release);
                            }

                            let target_hwnd = if is_video_mode {
                                active_hwnd
                            } else {
                                std::ptr::null_mut()
                            };
                            unsafe {
                                (worker_api.libvlc_media_player_set_hwnd)(player_ptr, target_hwnd);
                                (worker_api.libvlc_media_player_set_media)(player_ptr, media);
                                (worker_api.libvlc_media_release)(media);
                                if !want_dsp {
                                    let _ = (worker_api.libvlc_audio_set_volume)(player_ptr, volume);
                                }
                                let _ = (worker_api.libvlc_media_player_play)(player_ptr);
                                if (cfg_snapshot.rate - 1.0).abs() > 0.01 {
                                    let _ = (worker_api.libvlc_media_player_set_rate)(
                                        player_ptr,
                                        cfg_snapshot.rate.clamp(0.25, 2.0),
                                    );
                                }
                            }
                            // LibVLC 3.x WASAPI mmdevice ignores set_volume before play() opens
                            // the audio session; enforce target volume immediately once aout opens.
                            if !want_dsp {
                                for _ in 0..40 {
                                    if next_cmd.is_some() {
                                        break;
                                    }
                                    if let Ok(peeked) = cmd_rx.try_recv() {
                                        next_cmd = Some(peeked);
                                        break;
                                    }
                                    let target_vol = worker_config
                                        .lock()
                                        .map(|c| c.volume.clamp(0, 100))
                                        .unwrap_or(volume);
                                    let cur = unsafe {
                                        (worker_api.libvlc_audio_get_volume)(player_ptr)
                                    };
                                    if cur >= 0 {
                                        if cur != target_vol {
                                            unsafe {
                                                let _ = (worker_api.libvlc_audio_set_volume)(
                                                    player_ptr,
                                                    target_vol,
                                                );
                                            }
                                        }
                                        let verify = unsafe {
                                            (worker_api.libvlc_audio_get_volume)(player_ptr)
                                        };
                                        if verify == target_vol {
                                            break;
                                        }
                                    }
                                    std::thread::sleep(Duration::from_millis(25));
                                }
                            }
                            has_played = true;
                        }
                        VlcControlCmd::Shutdown => {
                            worker_dsp_active.store(false, Ordering::Release);
                            unsafe {
                                (worker_api.libvlc_media_player_stop)(player_ptr);
                            }
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed to spawn VLC control thread: {}", e))?;

        Ok(Self {
            api,
            instance,
            active_player,
            config,
            video_hwnd,
            dsp_active,
            vlc_eq_applied,
            dsp,
            pcm_bridge,
            paused,
            pending_seek: Mutex::new(None),
            cmd_tx,
            worker: Some(worker),
        })
    }

    pub fn load_and_play(
        &mut self,
        source: &str,
        _use_dsp_pipeline: bool,
        lossless_bypass: bool,
        is_video_mode: bool,
    ) -> Result<(), String> {
        self.load_and_play_at(source, lossless_bypass, is_video_mode, 0, "", None)
    }

    pub fn load_and_play_at(
        &mut self,
        source: &str,
        lossless_bypass: bool,
        is_video_mode: bool,
        start_ms: i64,
        user_agent: &str,
        video_audio: Option<&str>,
    ) -> Result<(), String> {
        let c_src = CString::new(source).map_err(|e| e.to_string())?;
        let video_audio = video_audio.map(CString::new).transpose().map_err(|e| e.to_string())?;
        let mut media_opts = build_media_options(source, is_video_mode);
        if start_ms > 0 {
            media_opts.push(CString::new(format!(":start-time={:.3}", start_ms as f64 / 1000.0)).unwrap());
        }
        if !user_agent.is_empty() {
            if let Ok(option) = CString::new(format!(":http-user-agent={user_agent}")) {
                media_opts.push(option);
            }
        }
        let attach_dsp = should_attach_dsp(lossless_bypass, is_video_mode, self.pcm_bridge.is_some());
        let volume = self.dsp.params().volume_percent.clamp(0, 100);
        self.paused.store(false, Ordering::Release);
        if !attach_dsp {
            self.dsp_active.store(false, Ordering::Release);
        }
        if let Ok(mut pending) = self.pending_seek.lock() {
            *pending = None;
        }
        self.dsp.reset();
        if let Some(b) = &self.pcm_bridge {
            b.winmm.reset();
        }
        self.cmd_tx
            .send(VlcControlCmd::LoadAndPlay {
                source: c_src,
                video_audio,
                media_opts,
                attach_dsp,
                is_video_mode,
                volume,
            })
            .map_err(|_| "VLC control thread is no longer running".to_string())
    }

    #[allow(dead_code)]
    pub fn configure_dsp(&self, params: DspParams) {
        self.dsp.configure(params);
    }

    pub fn play(&self) {
        self.paused.store(false, Ordering::Release);
        let _ = self.cmd_tx.send(VlcControlCmd::Play);
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::Release);
        if let Some(b) = &self.pcm_bridge {
            b.winmm.reset();
        }
        let _ = self.cmd_tx.send(VlcControlCmd::Pause);
    }

    pub fn stop(&self) {
        // Silence WinMM/DSP first so any blocked audio callback unblocks immediately,
        // then run blocking libvlc_media_player_stop off the UI thread.
        self.paused.store(false, Ordering::Release);
        if let Ok(mut pending) = self.pending_seek.lock() {
            *pending = None;
        }
        self.dsp.reset();
        if let Some(b) = &self.pcm_bridge {
            b.winmm.reset();
        }
        let _ = self.cmd_tx.send(VlcControlCmd::Stop);
    }

    pub fn is_playing(&self) -> bool {
        if self.paused.load(Ordering::Acquire) {
            return false;
        }
        let state = self.state();
        if matches!(
            state,
            PlayerState::Playing | PlayerState::Buffering | PlayerState::Opening
        ) {
            return true;
        }
        let player = self
            .active_player
            .read()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { (self.api.libvlc_media_player_is_playing)(player.0) != 0 }
    }

    fn enforce_native_volume(&self) {
        if self.dsp_active.load(Ordering::Acquire) {
            return;
        }
        let target = self
            .config
            .lock()
            .map(|c| c.volume.clamp(0, 100))
            .unwrap_or(100);
        let player = self
            .active_player
            .read()
            .unwrap_or_else(|e| e.into_inner());
        unsafe {
            let cur = (self.api.libvlc_audio_get_volume)(player.0);
            if should_enforce_native_volume(false, cur, target) {
                let _ = (self.api.libvlc_audio_set_volume)(player.0, target);
            }
        }
    }

    pub fn state(&self) -> PlayerState {
        self.enforce_native_volume();
        let player = self
            .active_player
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let raw = unsafe { (self.api.libvlc_media_player_get_state)(player.0) };
        PlayerState::from_raw(raw)
    }

    pub fn get_time_ms(&self) -> i64 {
        self.enforce_native_volume();
        let live = {
            let player = self
                .active_player
                .read()
                .unwrap_or_else(|e| e.into_inner());
            unsafe { (self.api.libvlc_media_player_get_time)(player.0) }
        };
        if let Ok(mut pending) = self.pending_seek.lock() {
            if let Some((target, ts)) = *pending {
                if ts.elapsed() < Duration::from_millis(600)
                    && (live < 0 || (live - target).abs() > 1500)
                {
                    return target;
                }
                *pending = None;
            }
        }
        live
    }

    pub fn set_time_ms(&self, ms: i64) {
        let target = ms.max(0);
        if let Ok(mut pending) = self.pending_seek.lock() {
            *pending = Some((target, Instant::now()));
        }
        self.dsp.reset();
        if let Some(b) = &self.pcm_bridge {
            b.winmm.reset();
        }
        let _ = self.cmd_tx.send(VlcControlCmd::Seek(target));
    }

    pub fn video_output_is_ready(&self) -> bool {
        let player = self.active_player.read().unwrap_or_else(|e| e.into_inner());
        unsafe { (self.api.libvlc_media_player_has_vout)(player.0) > 0 }
    }

    pub fn is_seekable(&self) -> bool {
        let player = self.active_player.read().unwrap_or_else(|e| e.into_inner());
        unsafe { (self.api.libvlc_media_player_is_seekable)(player.0) != 0 }
    }

    pub fn get_length_ms(&self) -> i64 {
        let player = self
            .active_player
            .read()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { (self.api.libvlc_media_player_get_length)(player.0) }
    }

    pub fn set_volume(&self, percent: i32) {
        let clamped = percent.clamp(0, 100);
        let mut p = self.dsp.params();
        p.volume_percent = clamped;
        self.dsp.configure(p);
        if let Ok(mut cfg) = self.config.lock() {
            cfg.volume = clamped;
        }
        if should_call_vlc_volume(self.dsp_active.load(Ordering::Acquire)) {
            let player = self
                .active_player
                .read()
                .unwrap_or_else(|e| e.into_inner());
            unsafe {
                let _ = (self.api.libvlc_audio_set_volume)(player.0, clamped);
            }
        }
    }

    pub fn get_volume(&self) -> i32 {
        let player = self
            .active_player
            .read()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { (self.api.libvlc_audio_get_volume)(player.0) }
    }

    pub fn set_rate(&self, rate: f32) {
        let clamped = rate.clamp(0.25, 2.0);
        if let Ok(mut cfg) = self.config.lock() {
            if !should_update_vlc_rate(cfg.rate, clamped) {
                return;
            }
            cfg.rate = clamped;
        }
        let player = self
            .active_player
            .read()
            .unwrap_or_else(|e| e.into_inner());
        unsafe {
            let _ = (self.api.libvlc_media_player_set_rate)(player.0, clamped);
        }
    }

    pub fn set_hwnd(&self, hwnd: *mut c_void) {
        let raw = hwnd as usize;
        self.video_hwnd.store(raw, Ordering::SeqCst);
        if let Ok(mut cfg) = self.config.lock() {
            cfg.hwnd = SyncPtr(hwnd);
        }
        let _ = self.cmd_tx.send(VlcControlCmd::SetHwnd(raw));
    }

    pub fn apply_equalizer(&self, enabled: bool, preamp_percent: i32, bands: &[f32]) {
        let clamped_preamp = preamp_percent.clamp(PREAMP_MIN_PERCENT, PREAMP_MAX_PERCENT);
        let norm_bands = normalize_eq_bands(bands);

        let mut p = self.dsp.params();
        p.eq_enabled = enabled;
        p.eq_preamp = clamped_preamp;
        p.eq_bands = norm_bands;
        self.dsp.configure(p);

        let next_eq = EqConfig {
            enabled,
            preamp_percent: clamped_preamp,
            bands: norm_bands,
        };
        let changed = if let Ok(mut cfg) = self.config.lock() {
            let c = eq_config_changed(&cfg.eq, &next_eq);
            cfg.eq = next_eq;
            c
        } else {
            true
        };

        if should_apply_vlc_equalizer(self.dsp_active.load(Ordering::Acquire), changed) {
            self.vlc_eq_applied.store(enabled, Ordering::Release);
            let player = self
                .active_player
                .read()
                .unwrap_or_else(|e| e.into_inner());
            apply_eq_to_player(&self.api, player.0, enabled, clamped_preamp, &norm_bands);
        }
    }

    pub fn list_audio_devices(&self) -> Vec<AudioDeviceInfo> {
        let mut devices = Vec::new();
        let player = self
            .active_player
            .read()
            .unwrap_or_else(|e| e.into_inner());
        unsafe {
            let head = (self.api.libvlc_audio_output_device_enum)(player.0);
            let mut cur = head;
            while !cur.is_null() {
                let d = &*cur;
                let id = if d.device.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(d.device).to_string_lossy().into_owned()
                };
                let description = if d.description.is_null() {
                    id.clone()
                } else {
                    CStr::from_ptr(d.description).to_string_lossy().into_owned()
                };
                if !id.is_empty() {
                    devices.push(AudioDeviceInfo { id, description });
                }
                cur = d.next;
            }
            if !head.is_null() {
                (self.api.libvlc_audio_output_device_list_release)(head);
            }
        }
        devices
    }

    pub fn set_audio_device(&self, device_id: &str) {
        if device_id.trim().is_empty() {
            self.set_audio_device_with_name("", "");
            return;
        }
        let desc = self
            .list_audio_devices()
            .into_iter()
            .find(|d| d.id == device_id)
            .map(|d| d.description)
            .unwrap_or_default();
        self.set_audio_device_with_name(device_id, &desc);
    }

    pub fn set_audio_device_with_name(&self, device_id: &str, device_desc: &str) {
        if let Ok(mut cfg) = self.config.lock() {
            cfg.audio_device_id = device_id.to_string();
        }
        if let Ok(c_dev) = CString::new(device_id) {
            let player = self
                .active_player
                .read()
                .unwrap_or_else(|e| e.into_inner());
            unsafe {
                (self.api.libvlc_audio_output_device_set)(
                    player.0,
                    std::ptr::null(),
                    c_dev.as_ptr(),
                );
            }
        }
        if let Some(b) = &self.pcm_bridge {
            let hint = winmm_device_hint(device_id, device_desc);
            b.winmm.switch_device(hint);
        }
    }
}

fn winmm_device_hint<'a>(device_id: &'a str, device_desc: &'a str) -> Option<&'a str> {
    if device_id.trim().is_empty() {
        None
    } else if !device_desc.trim().is_empty() {
        Some(device_desc.trim())
    } else {
        Some(device_id.trim())
    }
}

impl Drop for VlcEngine {
    fn drop(&mut self) {
        self.dsp.reset();
        if let Some(b) = &self.pcm_bridge {
            b.dsp_active.store(false, Ordering::Release);
            b.winmm.reset();
        }
        let _ = self.cmd_tx.send(VlcControlCmd::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let player_ptr = self
            .active_player
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .0;
        unsafe {
            (self.api.libvlc_media_player_release)(player_ptr);
            (self.api.libvlc_release)(self.instance);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vlc_init_args_omit_deprecated_plugin_path_and_tune_prefetch() {
        let args: Vec<String> = build_vlc_init_args()
            .into_iter()
            .map(|c| c.into_string().unwrap())
            .collect();
        assert!(!args.iter().any(|a| a.starts_with("--plugin-path")));
        assert!(args.iter().any(|a| a == "--http-reconnect"));
        assert!(args.iter().any(|a| a == "--prefetch-buffer-size=256"));
        assert!(args.iter().any(|a| a == "--prefetch-read-size=32768"));
    }

    #[test]
    fn media_options_buffer_network_playback_and_disable_video_in_audio_mode() {
        let net_audio: Vec<String> =
            build_media_options("https://example.com/audio", false)
                .into_iter()
                .map(|c| c.into_string().unwrap())
                .collect();
        assert!(net_audio.iter().any(|o| o == ":http-reconnect"));
        assert!(net_audio.iter().any(|o| o == ":network-caching=800"));
        assert!(net_audio.iter().any(|o| o == ":no-video"));
        assert!(net_audio.iter().any(|o| o == ":no-spu"));

        let net_video: Vec<String> =
            build_media_options("https://example.com/video", true)
                .into_iter()
                .map(|c| c.into_string().unwrap())
                .collect();
        assert!(net_video.iter().any(|o| o == ":network-caching=2000"));
        assert!(net_video.iter().any(|o| o == ":http-reconnect"));
        assert!(!net_video.iter().any(|o| o == ":no-video"));
        assert!(!net_video.iter().any(|o| o == ":no-spu"));

        let has_caching = |is_video_mode, option: &str| {
            build_media_options("http://127.0.0.1:12345/stream/s1.m4a", is_video_mode)
                .iter()
                .any(|o| o.to_str() == Ok(option))
        };
        assert!(has_caching(false, ":network-caching=400"));
        assert!(has_caching(true, ":network-caching=1000"));
    }

    #[test]
    fn uses_avformat_for_proxied_m4a_in_audio_mode() {
        let uses_avformat = |source, is_video_mode| {
            build_media_options(source, is_video_mode)
                .iter()
                .any(|option| option.as_bytes() == b":demux=avformat")
        };
        let m4a_proxy = "http://127.0.0.1:12345/stream/s1.m4a";
        assert!(uses_avformat(m4a_proxy, false));
        assert!(!uses_avformat(m4a_proxy, true));
        assert!(!uses_avformat("http://127.0.0.1:12345/stream/s2.webm", false));
        assert!(!uses_avformat("https://example.com/audio.m4a", false));
    }

    #[test]
    fn recreates_vlc_player_on_dsp_native_transitions() {
        // Initial playback attaches directly without recreating.
        assert!(!needs_player_recreate(false, false, true));
        assert!(!needs_player_recreate(false, false, false));
        // Switching DSP -> Native (Lossless ON or Video Window) MUST recreate player.
        assert!(needs_player_recreate(true, true, false));
        // Switching Native -> DSP (Lossless OFF) after native playback recreates cleanly.
        assert!(needs_player_recreate(true, false, true));
        // Staying in the same mode reuses player seamlessly.
        assert!(!needs_player_recreate(true, true, true));
        assert!(!needs_player_recreate(true, false, false));
    }

    #[test]
    fn player_state_maps_raw_codes() {
        assert_eq!(PlayerState::from_raw(3), PlayerState::Playing);
        assert_eq!(PlayerState::from_raw(6), PlayerState::Ended);
        assert_eq!(PlayerState::from_raw(99), PlayerState::Error);
    }

    #[test]
    fn always_attaches_dsp_for_non_lossless_audio_when_bridge_available() {
        assert!(should_attach_dsp(false, false, true));
        assert!(!should_attach_dsp(true, false, true));
        assert!(!should_attach_dsp(false, true, true));
        assert!(!should_attach_dsp(false, false, false));
    }

    #[test]
    fn converts_s16n_interleaved_to_normalized_f32() {
        assert_eq!(AMEM_PCM_FORMAT, "S16N");
        let mut out = vec![99.0f32];
        decode_s16n_to_f32(&[i16::MIN, -16384, 0, 16384, i16::MAX], &mut out);
        assert_eq!(out.len(), 5);
        assert!((out[0] - (-1.0)).abs() < 1e-6);
        assert!((out[1] - (-0.5)).abs() < 1e-6);
        assert_eq!(out[2], 0.0);
        assert!((out[3] - 0.5).abs() < 1e-6);
        assert!((out[4] - (32767.0 / 32768.0)).abs() < 1e-6);
    }

    #[test]
    fn native_volume_enforcement_triggers_only_when_drifted_in_native_mode() {
        assert!(should_enforce_native_volume(false, 100, 35));
        assert!(!should_enforce_native_volume(false, 35, 35));
        assert!(!should_enforce_native_volume(false, -1, 35));
        assert!(!should_enforce_native_volume(true, 100, 35));
    }

    #[test]
    fn winmm_device_hint_resets_on_empty_id_and_prefers_desc() {
        assert_eq!(winmm_device_hint("", "System Default"), None);
        assert_eq!(winmm_device_hint("   ", ""), None);
        assert_eq!(
            winmm_device_hint("{0.0.0.00000000}.{guid}", "Headphones (USB)"),
            Some("Headphones (USB)")
        );
        assert_eq!(winmm_device_hint("USB Audio", ""), Some("USB Audio"));
    }

    #[test]
    fn skips_libvlc_aout_restart_calls_when_dsp_active_or_unchanged() {
        // Equalizer must never call LibVLC when DSP is active, nor when unchanged.
        assert!(!should_apply_vlc_equalizer(true, true));
        assert!(!should_apply_vlc_equalizer(true, false));
        assert!(!should_apply_vlc_equalizer(false, false));
        assert!(should_apply_vlc_equalizer(false, true));

        // Player creation applies LibVLC EQ only in non-DSP mode when enabled.
        assert!(!should_apply_eq_on_player_create(true, true));
        assert!(!should_apply_eq_on_player_create(true, false));
        assert!(!should_apply_eq_on_player_create(false, false));
        assert!(should_apply_eq_on_player_create(false, true));

        // Volume skips LibVLC when DSP is active.
        assert!(!should_call_vlc_volume(true));
        assert!(should_call_vlc_volume(false));

        // Playback rate skips redundant LibVLC calls when delta < 0.005.
        assert!(!should_update_vlc_rate(1.0, 1.0));
        assert!(!should_update_vlc_rate(1.0, 1.004));
        assert!(should_update_vlc_rate(1.0, 1.01));
        assert!(should_update_vlc_rate(1.0, 1.25));

        // EqConfig change detection.
        let base = EqConfig::default();
        let same = EqConfig {
            enabled: false,
            preamp_percent: 100,
            bands: [0.005; EQUALIZER_BANDS],
        };
        assert!(!eq_config_changed(&base, &same));
        let toggled = EqConfig {
            enabled: true,
            ..base.clone()
        };
        assert!(eq_config_changed(&base, &toggled));
        let mut band_changed = base.clone();
        band_changed.bands[4] = 3.0;
        assert!(eq_config_changed(&base, &band_changed));
    }
}
