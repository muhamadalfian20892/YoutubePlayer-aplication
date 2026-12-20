use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink};

use crate::core::constants::SOUND_EVENTS;
use crate::core::paths;
use crate::core::settings::AppSettings;

struct SoundFxState {
    cache: HashMap<String, Arc<Vec<u8>>>,
    last_played: HashMap<String, Instant>,
    stream_handle: Option<OutputStreamHandle>,
}

// OutputStream must remain alive on a dedicated background thread because it is !Send on some platforms.
static FX_STATE: OnceLock<Mutex<SoundFxState>> = OnceLock::new();

fn state() -> &'static Mutex<SoundFxState> {
    FX_STATE.get_or_init(|| {
        Mutex::new(SoundFxState {
            cache: HashMap::new(),
            last_played: HashMap::new(),
            stream_handle: None,
        })
    })
}

pub fn init_async() {
    std::thread::spawn(|| {
        let mut cache = HashMap::new();
        for ev in SOUND_EVENTS {
            let p = paths::get_resource_path(&format!("sound/{}", ev.file));
            if let Ok(bytes) = fs::read(&p) {
                cache.insert(ev.file.to_string(), Arc::new(bytes));
            }
        }
        if let Ok((_stream, handle)) = OutputStream::try_default() {
            if let Ok(mut guard) = state().lock() {
                guard.cache = cache;
                guard.stream_handle = Some(handle);
            }
            // Keep OutputStream alive for the process lifetime.
            loop {
                std::thread::park();
            }
        }
    });
}

pub fn play(settings: &AppSettings, event_key: &str) {
    if !settings.sound_effects_enabled {
        return;
    }
    let Some(cfg) = settings.sound_settings.get(event_key) else {
        return;
    };
    if !cfg.enabled {
        return;
    }
    let Some(ev) = SOUND_EVENTS.iter().find(|e| e.key == event_key) else {
        return;
    };

    let master = settings.sound_effects_volume.clamp(0, 100) as f32 / 100.0;
    let indiv = cfg.volume.clamp(0, 100) as f32 / 100.0;
    let final_vol = (master * indiv).clamp(0.0, 1.0);
    if final_vol <= 0.001 {
        return;
    }

    let (handle, bytes) = {
        let Ok(mut guard) = state().lock() else {
            return;
        };
        if let Some(prev) = guard.last_played.get(event_key) {
            if prev.elapsed() < Duration::from_millis(50) {
                return;
            }
        }
        guard.last_played.insert(event_key.to_string(), Instant::now());
        let Some(handle) = guard.stream_handle.clone() else {
            return;
        };
        let bytes = guard.cache.get(ev.file).cloned().or_else(|| {
            let p = paths::get_resource_path(&format!("sound/{}", ev.file));
            fs::read(&p).ok().map(Arc::new)
        });
        (handle, bytes)
    };

    let Some(bytes) = bytes else {
        return;
    };

    if let Ok(sink) = Sink::try_new(&handle) {
        if let Ok(decoder) = Decoder::new(Cursor::new(bytes.as_ref().clone())) {
            sink.set_volume(final_vol);
            sink.append(decoder);
            sink.detach();
        }
    }
}
