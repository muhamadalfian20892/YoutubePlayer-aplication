//! Dynamic FFI binding to bundled libvlc.dll + libvlccore.dll with PCM DSP callback support.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use libloading::Library;

use super::dsp::{DspParams, SpatialAudioProcessor};
use super::winmm::WinMmOutput;
use crate::core::constants::{DSP_SAMPLE_RATE, EQUALIZER_BANDS};
use crate::core::paths;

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
type FnMediaNewPath = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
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
    libvlc_media_new_path: FnMediaNewPath,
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

struct PcmBridge {
    dsp: Arc<SpatialAudioProcessor>,
    winmm: WinMmOutput,
    paused: Arc<AtomicBool>,
    scratch: Mutex<Vec<f32>>,
}

unsafe extern "C" fn on_pcm_play(data: *mut c_void, samples: *const c_void, count: c_uint, _pts: i64) {
    if data.is_null() || samples.is_null() || count == 0 {
        return;
    }
    let bridge = &*(data as *const PcmBridge);
    if bridge.paused.load(Ordering::Acquire) {
        return;
    }
    let total_floats = (count as usize) * 2;
    let src = std::slice::from_raw_parts(samples as *const f32, total_floats);
    if let Ok(mut buf) = bridge.scratch.lock() {
        buf.clear();
        buf.extend_from_slice(src);
        bridge.dsp.process_interleaved(&mut buf);
        if !bridge.paused.load(Ordering::Acquire) {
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
    LoadAndPlay {
        source: CString,
        is_local: bool,
        media_opts: Vec<CString>,
        attach_dsp: bool,
        volume: i32,
    },
    Shutdown,
}

pub struct VlcEngine {
    api: Arc<VlcApi>,
    instance: *mut c_void,
    player: *mut c_void,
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

fn is_hls_source(source: &str) -> bool {
    let low = source.to_ascii_lowercase();
    low.contains(".m3u8")
        || low.contains("/hls_playlist/")
        || low.contains("manifest.googlevideo.com")
}

fn build_media_options(
    source: &str,
    is_local: bool,
    lossless_bypass: bool,
    is_video_mode: bool,
) -> Vec<CString> {
    let mut opts = Vec::with_capacity(5);
    if is_local {
        opts.push(CString::new(":file-caching=500").unwrap());
    } else if !is_video_mode && !is_hls_source(source) {
        opts.push(CString::new(":network-caching=250").unwrap());
        opts.push(CString::new(":http-reconnect").unwrap());
        opts.push(CString::new(":no-video").unwrap());
        opts.push(CString::new(":no-spu").unwrap());
    } else {
        opts.push(CString::new(":network-caching=800").unwrap());
        opts.push(CString::new(":http-reconnect").unwrap());
        if !is_video_mode {
            opts.push(CString::new(":no-video").unwrap());
            opts.push(CString::new(":no-spu").unwrap());
        }
    }
    if lossless_bypass {
        opts.push(CString::new(":audio-resampler=none").unwrap());
    }
    opts
}

fn should_attach_dsp(lossless_bypass: bool, is_video_mode: bool, has_pcm_bridge: bool) -> bool {
    !lossless_bypass && !is_video_mode && has_pcm_bridge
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
                libvlc_media_new_path: sym!(libvlc_media_new_path, FnMediaNewPath),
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
        let pcm_bridge = WinMmOutput::open(DSP_SAMPLE_RATE).map(|winmm| {
            Box::new(PcmBridge {
                dsp: dsp.clone(),
                winmm,
                paused: paused.clone(),
                scratch: Mutex::new(Vec::with_capacity(4096)),
            })
        });

        let api = Arc::new(api);
        let (cmd_tx, cmd_rx) = mpsc::channel::<VlcControlCmd>();
        let worker_api = api.clone();
        let worker_instance_addr = instance as usize;
        let worker_player_addr = player as usize;
        let worker_bridge_addr = pcm_bridge
            .as_deref()
            .map(|b| (b as *const PcmBridge) as usize)
            .unwrap_or(0);

        let worker = std::thread::Builder::new()
            .name("vlc-ctrl".to_string())
            .spawn(move || {
                let mut dsp_attached = false;
                let instance_ptr = worker_instance_addr as *mut c_void;
                let player_ptr = worker_player_addr as *mut c_void;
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
                        VlcControlCmd::LoadAndPlay {
                            source,
                            is_local,
                            media_opts,
                            attach_dsp,
                            volume,
                        } => {
                            let media = unsafe {
                                if is_local {
                                    (worker_api.libvlc_media_new_path)(instance_ptr, source.as_ptr())
                                } else {
                                    (worker_api.libvlc_media_new_location)(
                                        instance_ptr,
                                        source.as_ptr(),
                                    )
                                }
                            };
                            if media.is_null() {
                                continue;
                            }
                            unsafe {
                                for opt in &media_opts {
                                    (worker_api.libvlc_media_add_option)(media, opt.as_ptr());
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
                            if want_dsp != dsp_attached {
                                if want_dsp {
                                    let fmt = CString::new("FL32").unwrap();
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
                                } else {
                                    unsafe {
                                        (worker_api.libvlc_audio_set_callbacks)(
                                            player_ptr,
                                            None,
                                            None,
                                            None,
                                            None,
                                            None,
                                            std::ptr::null_mut(),
                                        );
                                    }
                                    dsp_attached = false;
                                }
                            }
                            unsafe {
                                (worker_api.libvlc_media_player_set_media)(player_ptr, media);
                                (worker_api.libvlc_media_release)(media);
                                let _ = (worker_api.libvlc_audio_set_volume)(player_ptr, volume);
                                let _ = (worker_api.libvlc_media_player_play)(player_ptr);
                            }
                        }
                        VlcControlCmd::Shutdown => {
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
            player,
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
        is_local: bool,
        _use_dsp_pipeline: bool,
        lossless_bypass: bool,
        is_video_mode: bool,
    ) -> Result<(), String> {
        let c_src = CString::new(source).map_err(|e| e.to_string())?;
        let media_opts = build_media_options(source, is_local, lossless_bypass, is_video_mode);
        let attach_dsp = should_attach_dsp(lossless_bypass, is_video_mode, self.pcm_bridge.is_some());
        let volume = self.dsp.params().volume_percent.clamp(0, 100);
        self.paused.store(false, Ordering::Release);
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
                is_local,
                media_opts,
                attach_dsp,
                volume,
            })
            .map_err(|_| "VLC control thread is no longer running".to_string())
    }

    pub fn configure_dsp(&self, params: DspParams) {
        self.dsp.configure(params);
    }

    pub fn trigger_nvda_duck(&self) {
        self.dsp.trigger_duck(1.6, 0.30);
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
        unsafe { (self.api.libvlc_media_player_is_playing)(self.player) != 0 }
    }

    pub fn state(&self) -> PlayerState {
        let raw = unsafe { (self.api.libvlc_media_player_get_state)(self.player) };
        PlayerState::from_raw(raw)
    }

    pub fn get_time_ms(&self) -> i64 {
        let live = unsafe { (self.api.libvlc_media_player_get_time)(self.player) };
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

    pub fn get_length_ms(&self) -> i64 {
        unsafe { (self.api.libvlc_media_player_get_length)(self.player) }
    }

    pub fn set_volume(&self, percent: i32) {
        let clamped = percent.clamp(0, 100);
        let mut p = self.dsp.params();
        p.volume_percent = clamped;
        self.dsp.configure(p);
        unsafe {
            let _ = (self.api.libvlc_audio_set_volume)(self.player, clamped);
        }
    }

    pub fn get_volume(&self) -> i32 {
        unsafe { (self.api.libvlc_audio_get_volume)(self.player) }
    }

    pub fn set_rate(&self, rate: f32) {
        unsafe {
            let _ = (self.api.libvlc_media_player_set_rate)(self.player, rate.clamp(0.25, 2.0));
        }
    }

    pub fn set_hwnd(&self, hwnd: *mut c_void) {
        unsafe {
            (self.api.libvlc_media_player_set_hwnd)(self.player, hwnd);
        }
    }

    pub fn apply_equalizer(&self, enabled: bool, preamp_percent: i32, bands: &[f32]) {
        unsafe {
            if !enabled {
                let _ = (self.api.libvlc_media_player_set_equalizer)(self.player, std::ptr::null_mut());
                return;
            }
            let eq = (self.api.libvlc_audio_equalizer_new)();
            if eq.is_null() {
                return;
            }
            let preamp_db = ((preamp_percent.clamp(0, 200) - 100) as f32 / 100.0) * 12.0;
            let _ = (self.api.libvlc_audio_equalizer_set_preamp)(eq, preamp_db);
            for (idx, &gain) in bands.iter().take(EQUALIZER_BANDS).enumerate() {
                let _ = (self.api.libvlc_audio_equalizer_set_amp_at_index)(
                    eq,
                    gain.clamp(-20.0, 20.0),
                    idx as c_uint,
                );
            }
            let _ = (self.api.libvlc_media_player_set_equalizer)(self.player, eq);
            (self.api.libvlc_audio_equalizer_release)(eq);
        }
    }

    pub fn list_audio_devices(&self) -> Vec<AudioDeviceInfo> {
        let mut devices = Vec::new();
        unsafe {
            let head = (self.api.libvlc_audio_output_device_enum)(self.player);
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
        if device_id.is_empty() {
            return;
        }
        if let Ok(c_dev) = CString::new(device_id) {
            unsafe {
                (self.api.libvlc_audio_output_device_set)(self.player, std::ptr::null(), c_dev.as_ptr());
            }
        }
    }
}

impl Drop for VlcEngine {
    fn drop(&mut self) {
        self.dsp.reset();
        if let Some(b) = &self.pcm_bridge {
            b.winmm.reset();
        }
        let _ = self.cmd_tx.send(VlcControlCmd::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        unsafe {
            (self.api.libvlc_media_player_release)(self.player);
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
    fn media_options_tune_audio_vs_video_hls_and_local() {
        let net_audio: Vec<String> =
            build_media_options("http://127.0.0.1:50000/stream/s1.m4a", false, false, false)
                .into_iter()
                .map(|c| c.into_string().unwrap())
                .collect();
        assert!(net_audio.iter().any(|o| o == ":http-reconnect"));
        assert!(net_audio.iter().any(|o| o == ":network-caching=250"));
        assert!(net_audio.iter().any(|o| o == ":no-video"));
        assert!(net_audio.iter().any(|o| o == ":no-spu"));

        let net_video: Vec<String> =
            build_media_options("https://rr1.googlevideo.com/videoplayback", false, false, true)
                .into_iter()
                .map(|c| c.into_string().unwrap())
                .collect();
        assert!(net_video.iter().any(|o| o == ":network-caching=800"));
        assert!(net_video.iter().any(|o| o == ":http-reconnect"));
        assert!(!net_video.iter().any(|o| o == ":no-video"));

        let net_hls: Vec<String> = build_media_options(
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/index.m3u8",
            false,
            false,
            false,
        )
        .into_iter()
        .map(|c| c.into_string().unwrap())
        .collect();
        assert!(net_hls.iter().any(|o| o == ":network-caching=800"));
        assert!(net_hls.iter().any(|o| o == ":no-video"));

        let local_lossless: Vec<String> =
            build_media_options("C:\\Music\\song.flac", true, true, false)
                .into_iter()
                .map(|c| c.into_string().unwrap())
                .collect();
        assert!(local_lossless.iter().any(|o| o == ":file-caching=500"));
        assert!(local_lossless.iter().any(|o| o == ":audio-resampler=none"));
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
}
