//! Dynamic FFI binding to bundled libvlc.dll + libvlccore.dll with PCM DSP callback support.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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
    scratch: Mutex<Vec<f32>>,
}

unsafe extern "C" fn on_pcm_play(data: *mut c_void, samples: *const c_void, count: c_uint, _pts: i64) {
    if data.is_null() || samples.is_null() || count == 0 {
        return;
    }
    let bridge = &*(data as *const PcmBridge);
    let total_floats = (count as usize) * 2;
    let src = std::slice::from_raw_parts(samples as *const f32, total_floats);
    if let Ok(mut buf) = bridge.scratch.lock() {
        buf.clear();
        buf.extend_from_slice(src);
        bridge.dsp.process_interleaved(&mut buf);
        bridge.winmm.write_f32(&buf);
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

pub struct VlcEngine {
    api: VlcApi,
    instance: *mut c_void,
    player: *mut c_void,
    dsp: Arc<SpatialAudioProcessor>,
    pcm_bridge: Option<Box<PcmBridge>>,
    dsp_attached: bool,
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
    ]
}

fn build_media_options(is_local: bool, lossless_bypass: bool) -> Vec<CString> {
    let mut opts = Vec::with_capacity(3);
    if is_local {
        opts.push(CString::new(":file-caching=500").unwrap());
    } else {
        opts.push(CString::new(":network-caching=1000").unwrap());
        opts.push(CString::new(":http-reconnect").unwrap());
    }
    if lossless_bypass {
        opts.push(CString::new(":audio-resampler=none").unwrap());
    }
    opts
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

        let pcm_bridge = WinMmOutput::open(DSP_SAMPLE_RATE).map(|winmm| {
            Box::new(PcmBridge {
                dsp: dsp.clone(),
                winmm,
                scratch: Mutex::new(Vec::with_capacity(4096)),
            })
        });

        Ok(Self {
            api,
            instance,
            player,
            dsp,
            pcm_bridge,
            dsp_attached: false,
        })
    }

    pub fn load_and_play(&mut self, source: &str, is_local: bool, use_dsp_pipeline: bool, lossless_bypass: bool) -> Result<(), String> {
        let c_src = CString::new(source).map_err(|e| e.to_string())?;
        let media = unsafe {
            if is_local {
                (self.api.libvlc_media_new_path)(self.instance, c_src.as_ptr())
            } else {
                (self.api.libvlc_media_new_location)(self.instance, c_src.as_ptr())
            }
        };
        if media.is_null() {
            return Err("Failed to create VLC media descriptor".to_string());
        }

        let media_opts = build_media_options(is_local, lossless_bypass);
        unsafe {
            for opt in &media_opts {
                (self.api.libvlc_media_add_option)(media, opt.as_ptr());
            }
        }

        let attach_dsp = use_dsp_pipeline && !lossless_bypass && self.pcm_bridge.is_some();
        self.set_dsp_callbacks(attach_dsp);

        let vol = self.dsp.params().volume_percent.clamp(0, 100);
        unsafe {
            (self.api.libvlc_media_player_set_media)(self.player, media);
            (self.api.libvlc_media_release)(media);
            let _ = (self.api.libvlc_audio_set_volume)(self.player, vol);
            if (self.api.libvlc_media_player_play)(self.player) != 0 {
                return Err("VLC failed to start playback".to_string());
            }
        }
        Ok(())
    }

    fn set_dsp_callbacks(&mut self, enable: bool) {
        if enable == self.dsp_attached {
            return;
        }
        if enable {
            if let Some(bridge) = self.pcm_bridge.as_mut() {
                let ptr = (&mut **bridge as *mut PcmBridge) as *mut c_void;
                let fmt = CString::new("FL32").unwrap();
                unsafe {
                    (self.api.libvlc_audio_set_format)(self.player, fmt.as_ptr(), DSP_SAMPLE_RATE, 2);
                    (self.api.libvlc_audio_set_callbacks)(
                        self.player,
                        Some(on_pcm_play),
                        Some(on_pcm_pause),
                        None,
                        Some(on_pcm_flush),
                        None,
                        ptr,
                    );
                }
                self.dsp_attached = true;
            }
        } else {
            unsafe {
                (self.api.libvlc_audio_set_callbacks)(
                    self.player,
                    None,
                    None,
                    None,
                    None,
                    None,
                    std::ptr::null_mut(),
                );
            }
            self.dsp_attached = false;
        }
    }

    pub fn configure_dsp(&self, params: DspParams) {
        self.dsp.configure(params);
    }

    pub fn trigger_nvda_duck(&self) {
        self.dsp.trigger_duck(1.6, 0.30);
    }

    pub fn play(&self) {
        unsafe {
            let _ = (self.api.libvlc_media_player_play)(self.player);
        }
    }

    pub fn pause(&self) {
        unsafe {
            (self.api.libvlc_media_player_pause)(self.player);
        }
    }

    pub fn stop(&self) {
        unsafe {
            (self.api.libvlc_media_player_stop)(self.player);
        }
        self.dsp.reset();
        if let Some(b) = &self.pcm_bridge {
            b.winmm.reset();
        }
    }

    pub fn is_playing(&self) -> bool {
        unsafe { (self.api.libvlc_media_player_is_playing)(self.player) != 0 }
    }

    pub fn state(&self) -> PlayerState {
        let raw = unsafe { (self.api.libvlc_media_player_get_state)(self.player) };
        PlayerState::from_raw(raw)
    }

    pub fn get_time_ms(&self) -> i64 {
        unsafe { (self.api.libvlc_media_player_get_time)(self.player) }
    }

    pub fn set_time_ms(&self, ms: i64) {
        unsafe {
            (self.api.libvlc_media_player_set_time)(self.player, ms.max(0));
        }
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
        unsafe {
            (self.api.libvlc_media_player_stop)(self.player);
            (self.api.libvlc_media_player_release)(self.player);
            (self.api.libvlc_release)(self.instance);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vlc_init_args_omit_deprecated_plugin_path_and_enable_reconnect() {
        let args: Vec<String> = build_vlc_init_args()
            .into_iter()
            .map(|c| c.into_string().unwrap())
            .collect();
        assert!(!args.iter().any(|a| a.starts_with("--plugin-path")));
        assert!(args.iter().any(|a| a == "--http-reconnect"));
    }

    #[test]
    fn media_options_include_reconnect_for_network_and_resampler_for_lossless() {
        let net: Vec<String> = build_media_options(false, false)
            .into_iter()
            .map(|c| c.into_string().unwrap())
            .collect();
        assert!(net.iter().any(|o| o == ":http-reconnect"));
        assert!(net.iter().any(|o| o.starts_with(":network-caching=")));

        let local_lossless: Vec<String> = build_media_options(true, true)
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
}
