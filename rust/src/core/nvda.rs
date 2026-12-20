use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use libloading::Library;

use super::constants::{nvda_verbosity_level, DEFAULT_NVDA_VERBOSITY, NVDA_VERBOSITY_DEFAULT};
use super::paths;

type TestIfRunningFn = unsafe extern "C" fn() -> i32;
type SpeakTextFn = unsafe extern "C" fn(*const u16) -> i32;
type CancelSpeechFn = unsafe extern "C" fn() -> i32;
type BrailleMessageFn = unsafe extern "C" fn(*const u16) -> i32;

struct NvdaClient {
    _lib: Library,
    test_if_running: Option<TestIfRunningFn>,
    speak_text: Option<SpeakTextFn>,
    cancel_speech: Option<CancelSpeechFn>,
    braille_message: Option<BrailleMessageFn>,
}

// Safety: NVDA controller DLL entry points are thread-safe RPC wrappers, and we serialize calls via Mutex.
unsafe impl Send for NvdaClient {}

struct NvdaState {
    client: Option<NvdaClient>,
    initialized: bool,
    running: bool,
    last_check: Instant,
    verbosity: String,
    speech_hook: Option<Box<dyn Fn(&str) + Send + Sync>>,
}

static NVDA_STATE: OnceLock<Mutex<NvdaState>> = OnceLock::new();

fn state() -> &'static Mutex<NvdaState> {
    NVDA_STATE.get_or_init(|| {
        Mutex::new(NvdaState {
            client: None,
            initialized: false,
            running: false,
            last_check: Instant::now() - Duration::from_secs(10),
            verbosity: DEFAULT_NVDA_VERBOSITY.to_string(),
            speech_hook: None,
        })
    })
}

pub fn init(verbosity: &str) {
    let mut guard = match state().lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    guard.verbosity = verbosity.to_string();
    if guard.initialized {
        return;
    }
    guard.initialized = true;

    let dll_name = if cfg!(target_pointer_width = "64") {
        "nvdaControllerClient64.dll"
    } else {
        "nvdaControllerClient32.dll"
    };
    let local = paths::get_resource_path(&format!("libs/{}", dll_name));
    let lib = unsafe {
        if local.exists() {
            Library::new(&local).or_else(|_| Library::new(dll_name))
        } else {
            Library::new(dll_name)
        }
    };

    if let Ok(lib) = lib {
        unsafe {
            let test_if_running = lib
                .get::<TestIfRunningFn>(b"nvdaController_testIfRunning\0")
                .ok()
                .map(|s| *s);
            let speak_text = lib
                .get::<SpeakTextFn>(b"nvdaController_speakText\0")
                .ok()
                .map(|s| *s);
            let cancel_speech = lib
                .get::<CancelSpeechFn>(b"nvdaController_cancelSpeech\0")
                .ok()
                .map(|s| *s);
            let braille_message = lib
                .get::<BrailleMessageFn>(b"nvdaController_brailleMessage\0")
                .ok()
                .map(|s| *s);
            let running = test_if_running.map(|f| f() == 0).unwrap_or(true);
            guard.running = running;
            guard.last_check = Instant::now();
            guard.client = Some(NvdaClient {
                _lib: lib,
                test_if_running,
                speak_text,
                cancel_speech,
                braille_message,
            });
        }
    }
}

pub fn set_verbosity(verbosity: &str) {
    if let Ok(mut guard) = state().lock() {
        guard.verbosity = verbosity.to_string();
    }
}

pub fn set_speech_hook<F>(hook: F)
where
    F: Fn(&str) + Send + Sync + 'static,
{
    if let Ok(mut guard) = state().lock() {
        guard.speech_hook = Some(Box::new(hook));
    }
}

pub fn is_running() -> bool {
    let mut guard = match state().lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    let test_fn = match guard.client.as_ref() {
        Some(c) => c.test_if_running,
        None => return false,
    };
    if guard.last_check.elapsed() < Duration::from_secs(2) {
        return guard.running;
    }
    guard.last_check = Instant::now();
    guard.running = test_fn
        .map(|f| unsafe { f() == 0 })
        .unwrap_or(false);
    guard.running
}

pub fn speak(text: &str) {
    speak_with(text, NVDA_VERBOSITY_DEFAULT, true);
}

pub fn speak_with(text: &str, verbosity: &str, cancel: bool) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }

    let mut guard = match state().lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    if !guard.initialized {
        drop(guard);
        init(DEFAULT_NVDA_VERBOSITY);
        guard = match state().lock() {
            Ok(g) => g,
            Err(_) => return,
        };
    }

    let current_level = nvda_verbosity_level(&guard.verbosity);
    let required_level = nvda_verbosity_level(verbosity);
    if current_level < 0 || current_level < required_level {
        return;
    }

    let (test_fn, cancel_fn, speak_fn) = match guard.client.as_ref() {
        Some(c) => (c.test_if_running, c.cancel_speech, c.speak_text),
        None => return,
    };
    if guard.last_check.elapsed() >= Duration::from_secs(2) {
        guard.last_check = Instant::now();
        guard.running = test_fn
            .map(|f| unsafe { f() == 0 })
            .unwrap_or(false);
    }
    if !guard.running {
        return;
    }

    if let Some(hook) = guard.speech_hook.as_ref() {
        hook(trimmed);
    }

    let wide: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if cancel {
            if let Some(cancel_f) = cancel_fn {
                let _ = cancel_f();
            }
        }
        if let Some(speak_f) = speak_fn {
            let _ = speak_f(wide.as_ptr());
        }
    }
}

pub fn braille(text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let guard = match state().lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    if nvda_verbosity_level(&guard.verbosity) < 0 || !guard.running {
        return;
    }
    if let Some(client) = guard.client.as_ref() {
        if let Some(braille_fn) = client.braille_message {
            let wide: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                let _ = braille_fn(wide.as_ptr());
            }
        }
    }
}

pub fn beep(freq: u32, dur_ms: u32) {
    let safe_freq = freq.clamp(37, 32_767);
    let safe_dur = dur_ms.clamp(10, 2_000);
    std::thread::spawn(move || {
        #[cfg(windows)]
        unsafe {
            extern "system" {
                fn Beep(dwFreq: u32, dwDuration: u32) -> i32;
            }
            let _ = Beep(safe_freq, safe_dur);
        }
        #[cfg(not(windows))]
        {
            let _ = (safe_freq, safe_dur);
        }
    });
}
