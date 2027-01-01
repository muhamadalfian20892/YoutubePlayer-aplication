//! Windows WinMM waveOut stereo PCM output for the real-time DSP pipeline.
//! Tries 32-bit IEEE float first and automatically falls back to 16-bit signed PCM
//! so every Windows audio driver plays clean, low-latency, glitch-free audio.

pub(crate) fn encode_pcm_into(samples: &[f32], use_float: bool, dst: &mut [u8]) -> usize {
    if use_float {
        let mut offset = 0usize;
        for &s in samples {
            if offset + 4 > dst.len() {
                break;
            }
            let clean = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            dst[offset..offset + 4].copy_from_slice(&clean.to_le_bytes());
            offset += 4;
        }
        offset
    } else {
        let mut offset = 0usize;
        for &s in samples {
            if offset + 2 > dst.len() {
                break;
            }
            let clean = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            let i16_val = (clean * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
            dst[offset..offset + 2].copy_from_slice(&i16_val.to_le_bytes());
            offset += 2;
        }
        offset
    }
}

pub(crate) fn encode_pcm_samples(samples: &[f32], use_float: bool) -> Box<[u8]> {
    let bytes_per_sample = if use_float { 4 } else { 2 };
    let mut bytes = vec![0u8; samples.len() * bytes_per_sample].into_boxed_slice();
    let written = encode_pcm_into(samples, use_float, &mut bytes);
    debug_assert_eq!(written, bytes.len());
    bytes
}

pub const WINMM_WAVE_MAPPER: u32 = u32::MAX;
#[allow(dead_code)]
pub(crate) const NUM_SLOTS: usize = 4;
#[allow(dead_code)]
pub(crate) const SLOT_MS: u32 = 20;
#[allow(dead_code)]
pub(crate) const PREBUFFER_SLOTS: usize = 2;
#[allow(dead_code)]
pub(crate) const MAX_FIFO_MS: u32 = 320;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinMmDevice {
    pub id: u32,
    pub name: String,
    pub channels: u16,
}

/// Matches an optional hardware device description/substring against enumerated WinMM devices.
/// Falls back to `WINMM_WAVE_MAPPER` when `None`, empty, `"System Default"`, or unmatched.
pub fn match_device_index(devices: &[WinMmDevice], device_hint: Option<&str>) -> u32 {
    let Some(raw) = device_hint else {
        return WINMM_WAVE_MAPPER;
    };
    let target = raw.trim().to_ascii_lowercase();
    if target.is_empty() || target == "system default" || target == "default" {
        return WINMM_WAVE_MAPPER;
    }

    let mut best_id: Option<u32> = None;
    let mut best_score: (u8, u8, usize) = (0, 0, 0);

    for dev in devices {
        let p_low = dev.name.trim().to_ascii_lowercase();
        if p_low.is_empty() {
            continue;
        }
        let is_stereo: u8 = if dev.channels >= 2 { 1 } else { 0 };
        let score = if p_low == target {
            (4u8, is_stereo, p_low.len())
        } else if p_low.len() >= 12 && target.starts_with(&p_low) {
            // waveOutGetDevCapsW szPname truncates at 31 UTF-16 code units on Windows.
            (3u8, is_stereo, p_low.len())
        } else if p_low.contains(&target) {
            (2u8, is_stereo, target.len())
        } else if p_low.len() >= 6 && target.contains(&p_low) {
            (2u8, is_stereo, p_low.len())
        } else {
            let common = p_low
                .chars()
                .zip(target.chars())
                .take_while(|(a, b)| a == b)
                .count();
            if common < 12 {
                continue;
            }
            (1u8, is_stereo, common)
        };

        if score > best_score {
            best_score = score;
            best_id = Some(dev.id);
        }
    }

    best_id.unwrap_or(WINMM_WAVE_MAPPER)
}

#[cfg(windows)]
mod inner {
    use std::collections::VecDeque;
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Media::Audio::{
        waveOutClose, waveOutGetDevCapsW, waveOutGetNumDevs, waveOutOpen, waveOutPrepareHeader,
        waveOutReset, waveOutUnprepareHeader, waveOutWrite, CALLBACK_EVENT, HWAVEOUT, WAVEFORMATEX,
        WAVEHDR, WAVEOUTCAPSW, WAVE_MAPPER,
    };
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetEvent, SetThreadPriority, WaitForSingleObject,
        THREAD_PRIORITY_ABOVE_NORMAL,
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateEventW(
            lp_event_attributes: *const std::ffi::c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> *mut std::ffi::c_void;
    }

    use super::super::dsp::SpatialAudioProcessor;
    use super::{
        encode_pcm_into, match_device_index, WinMmDevice, MAX_FIFO_MS, NUM_SLOTS, PREBUFFER_SLOTS,
        SLOT_MS,
    };

    const WAVE_FORMAT_PCM: u16 = 0x0001;
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
    const WHDR_DONE: u32 = 0x0000_0001;
    const WHDR_PREPARED: u32 = 0x0000_0002;
    const WAVERR_STILLPLAYING: u32 = 33;
    /// All slots together hold 80 ms, so a device that finishes none of them this long is gone.
    const DEVICE_STALL: Duration = Duration::from_secs(2);
    const REOPEN_INTERVAL: Duration = Duration::from_secs(1);

    pub fn list_winmm_devices() -> Vec<WinMmDevice> {
        let count = unsafe { waveOutGetNumDevs() };
        let mut devices = Vec::with_capacity(count as usize);
        for id in 0..count {
            let mut caps = WAVEOUTCAPSW::default();
            let res = unsafe {
                waveOutGetDevCapsW(
                    id as usize,
                    &mut caps,
                    std::mem::size_of::<WAVEOUTCAPSW>() as u32,
                )
            };
            if res == 0 {
                let pname = caps.szPname;
                let end = pname.iter().position(|&c| c == 0).unwrap_or(pname.len());
                let name = String::from_utf16_lossy(&pname[..end]).trim().to_string();
                devices.push(WinMmDevice {
                    id,
                    name,
                    channels: caps.wChannels,
                });
            }
        }
        devices
    }

    struct PreparedSlot {
        hdr: Box<WAVEHDR>,
        buf: Box<[u8]>,
        in_use: bool,
    }

    // Safety: WAVEHDR pointers reference owned heap-pinned `buf` and stay valid until
    // `waveOutUnprepareHeader` completes under `hw` Mutex.
    unsafe impl Send for PreparedSlot {}

    struct HwOutput {
        handle: HWAVEOUT,
        use_float: bool,
        device_id: u32,
        slots: Vec<PreparedSlot>,
    }

    unsafe impl Send for HwOutput {}

    impl HwOutput {
        fn try_open_format_on_device(
            device_id: u32,
            sample_rate: u32,
            format_tag: u16,
            bits: u16,
            event: HANDLE,
        ) -> Option<HWAVEOUT> {
            let channels = 2u16;
            let block_align = channels * (bits / 8);
            let fmt = WAVEFORMATEX {
                wFormatTag: format_tag,
                nChannels: channels,
                nSamplesPerSec: sample_rate,
                nAvgBytesPerSec: sample_rate * block_align as u32,
                nBlockAlign: block_align,
                wBitsPerSample: bits,
                cbSize: 0,
            };
            let mut handle = HWAVEOUT::default();
            let res = unsafe {
                waveOutOpen(
                    Some(&mut handle),
                    device_id,
                    &fmt,
                    event.0 as usize,
                    0,
                    CALLBACK_EVENT,
                )
            };
            if res == 0 {
                Some(handle)
            } else {
                None
            }
        }

        fn open_handle(
            device_id: u32,
            sample_rate: u32,
            event: HANDLE,
        ) -> Option<(HWAVEOUT, bool, u32)> {
            if let Some(h) = Self::try_open_format_on_device(
                device_id,
                sample_rate,
                WAVE_FORMAT_IEEE_FLOAT,
                32,
                event,
            ) {
                return Some((h, true, device_id));
            }
            if let Some(h) = Self::try_open_format_on_device(
                device_id,
                sample_rate,
                WAVE_FORMAT_PCM,
                16,
                event,
            ) {
                return Some((h, false, device_id));
            }
            if device_id != WAVE_MAPPER {
                if let Some(h) = Self::try_open_format_on_device(
                    WAVE_MAPPER,
                    sample_rate,
                    WAVE_FORMAT_IEEE_FLOAT,
                    32,
                    event,
                ) {
                    return Some((h, true, WAVE_MAPPER));
                }
                if let Some(h) = Self::try_open_format_on_device(
                    WAVE_MAPPER,
                    sample_rate,
                    WAVE_FORMAT_PCM,
                    16,
                    event,
                ) {
                    return Some((h, false, WAVE_MAPPER));
                }
            }
            None
        }

        fn open(device_id: u32, sample_rate: u32, slot_frames: usize, event: HANDLE) -> Option<Self> {
            let (handle, use_float, actual_id) = Self::open_handle(device_id, sample_rate, event)?;
            let bytes_per_frame = 2 * if use_float { 4 } else { 2 };
            let slot_bytes = slot_frames * bytes_per_frame;
            let sz = std::mem::size_of::<WAVEHDR>() as u32;
            let mut slots: Vec<PreparedSlot> = Vec::with_capacity(NUM_SLOTS);

            for _ in 0..NUM_SLOTS {
                let mut buf = vec![0u8; slot_bytes].into_boxed_slice();
                let mut hdr = Box::new(WAVEHDR {
                    lpData: windows::core::PSTR(buf.as_mut_ptr()),
                    dwBufferLength: slot_bytes as u32,
                    dwBytesRecorded: 0,
                    dwUser: 0,
                    dwFlags: 0,
                    dwLoops: 0,
                    lpNext: std::ptr::null_mut(),
                    reserved: 0,
                });
                let rc = unsafe { waveOutPrepareHeader(handle, hdr.as_mut(), sz) };
                if rc != 0 {
                    for s in &mut slots {
                        if (s.hdr.dwFlags & WHDR_PREPARED) != 0 {
                            unsafe {
                                let _ = waveOutUnprepareHeader(handle, s.hdr.as_mut(), sz);
                            }
                        }
                    }
                    unsafe {
                        let _ = waveOutClose(handle);
                    }
                    return None;
                }
                slots.push(PreparedSlot {
                    hdr,
                    buf,
                    in_use: false,
                });
            }

            Some(Self {
                handle,
                use_float,
                device_id: actual_id,
                slots,
            })
        }

        fn close_hw(&mut self) {
            let sz = std::mem::size_of::<WAVEHDR>() as u32;
            unsafe {
                let _ = waveOutReset(self.handle);
                for slot in &mut self.slots {
                    if (slot.hdr.dwFlags & WHDR_PREPARED) != 0 {
                        let _ = waveOutUnprepareHeader(self.handle, slot.hdr.as_mut(), sz);
                    }
                    slot.in_use = false;
                }
                if waveOutClose(self.handle) != 0 {
                    // The driver may still use these buffers, so leak them instead of freeing them.
                    std::mem::forget(std::mem::take(&mut self.slots));
                }
            }
            self.slots.clear();
        }
    }

    struct FifoInner {
        samples: VecDeque<f32>,
        priming: bool,
        running: bool,
        flush_gen: u64,
    }

    struct FifoState {
        lock: Mutex<FifoInner>,
        cond: Condvar,
        slot_samples: usize,
        prebuffer_samples: usize,
        max_fifo_samples: usize,
    }

    pub struct WinMmOutput {
        hw: Arc<Mutex<Option<HwOutput>>>,
        fifo: Arc<FifoState>,
        device_hint: Arc<Mutex<Option<String>>>,
        event_raw: usize,
        feeder: Option<JoinHandle<()>>,
        sample_rate: u32,
        slot_frames: usize,
    }

    impl WinMmOutput {
        pub fn open(sample_rate: u32, dsp: Arc<SpatialAudioProcessor>) -> Option<Self> {
            Self::open_device(sample_rate, None, dsp)
        }

        pub fn open_device(
            sample_rate: u32,
            device_hint: Option<&str>,
            dsp: Arc<SpatialAudioProcessor>,
        ) -> Option<Self> {
            let sr = sample_rate.max(8_000);
            let slot_frames = ((sr as usize * SLOT_MS as usize) / 1000).max(256);
            let slot_samples = slot_frames * 2;
            let prebuffer_samples = slot_samples * PREBUFFER_SLOTS;
            let max_fifo_samples = (((sr as usize * MAX_FIFO_MS as usize) / 1000) * 2)
                .max(slot_samples * NUM_SLOTS);

            let raw_evt = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
            if raw_evt.is_null() {
                return None;
            }
            let event = HANDLE(raw_evt);
            let target_id = match_device_index(&list_winmm_devices(), device_hint);
            let Some(hw_out) = HwOutput::open(target_id, sr, slot_frames, event) else {
                unsafe {
                    let _ = CloseHandle(event);
                }
                return None;
            };

            let event_raw = event.0 as usize;
            let hw = Arc::new(Mutex::new(Some(hw_out)));
            let fifo = Arc::new(FifoState {
                lock: Mutex::new(FifoInner {
                    samples: VecDeque::with_capacity(max_fifo_samples),
                    priming: true,
                    running: true,
                    flush_gen: 0,
                }),
                cond: Condvar::new(),
                slot_samples,
                prebuffer_samples,
                max_fifo_samples,
            });

            let hw_bg = Arc::clone(&hw);
            let fifo_bg = Arc::clone(&fifo);
            let device_hint = Arc::new(Mutex::new(device_hint.map(str::to_owned)));
            let hint_bg = Arc::clone(&device_hint);
            let feeder = std::thread::Builder::new()
                .name("winmm-feeder".to_string())
                .spawn(move || {
                    Self::feeder_loop(hw_bg, fifo_bg, dsp, event_raw, hint_bg, sr, slot_frames)
                })
                .ok()?;

            Some(Self {
                hw,
                fifo,
                device_hint,
                event_raw,
                feeder: Some(feeder),
                sample_rate: sr,
                slot_frames,
            })
        }

        fn feeder_loop(
            hw: Arc<Mutex<Option<HwOutput>>>,
            fifo: Arc<FifoState>,
            dsp: Arc<SpatialAudioProcessor>,
            event_raw: usize,
            device_hint: Arc<Mutex<Option<String>>>,
            sample_rate: u32,
            slot_frames: usize,
        ) {
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
            }
            let event = HANDLE(event_raw as *mut std::ffi::c_void);
            let sz = std::mem::size_of::<WAVEHDR>() as u32;
            let mut scratch = vec![0.0f32; fifo.slot_samples];
            let mut last_reopen: Option<Instant> = None;
            let mut full_since: Option<Instant> = None;

            loop {
                // Step 1: Check running & find a free pre-prepared hardware slot.
                let (free_idx, all_free, has_hw) = {
                    let Ok(mut guard) = hw.lock() else {
                        break;
                    };
                    if let Some(out) = guard.as_mut() {
                        let mut free = None;
                        let mut all_f = true;
                        for (i, slot) in out.slots.iter_mut().enumerate() {
                            if slot.in_use && (slot.hdr.dwFlags & WHDR_DONE) != 0 {
                                slot.in_use = false;
                            }
                            if slot.in_use {
                                all_f = false;
                            } else if free.is_none() {
                                free = Some(i);
                            }
                        }
                        (free, all_f, true)
                    } else {
                        (None, true, false)
                    }
                };

                if !has_hw {
                    {
                        let mut guard = fifo.lock.lock().unwrap_or_else(|e| e.into_inner());
                        if !guard.running {
                            break;
                        }
                        // Nothing can play this. Keeping it would block LibVLC in `write_f32`.
                        guard.samples.clear();
                        guard.priming = true;
                        fifo.cond.notify_all();
                        let _ = fifo.cond.wait_timeout(guard, Duration::from_millis(20));
                    }
                    if last_reopen.is_none_or(|at| at.elapsed() >= REOPEN_INTERVAL) {
                        last_reopen = Some(Instant::now());
                        full_since = None;
                        // No lock is held while opening, which can take a while.
                        let hint = device_hint.lock().ok().and_then(|hint| hint.clone());
                        let id = match_device_index(&list_winmm_devices(), hint.as_deref());
                        let mut opened = HwOutput::open(id, sample_rate, slot_frames, event);
                        if let Ok(mut guard) = hw.lock() {
                            // `switch_device` may have opened a device in the meantime.
                            if guard.is_none() {
                                *guard = opened.take();
                            }
                        }
                        if let Some(mut unused) = opened {
                            unused.close_hw();
                        }
                    }
                    continue;
                }

                let Some(slot_idx) = free_idx else {
                    if let Ok(guard) = fifo.lock.lock() {
                        if !guard.running {
                            break;
                        }
                    }
                    // Event-driven wait: wakes immediately when WinMM finishes any buffer.
                    unsafe {
                        let _ = WaitForSingleObject(event, 30);
                    }
                    if full_since.get_or_insert_with(Instant::now).elapsed() >= DEVICE_STALL {
                        full_since = None;
                        let dead = hw.lock().ok().and_then(|mut guard| guard.take());
                        if let Some(mut dead) = dead {
                            dead.close_hw();
                        }
                    }
                    continue;
                };
                full_since = None;

                // Step 2: Pop one fixed-size block from the FIFO (with startup/post-seek priming).
                let gen = {
                    let mut guard = fifo.lock.lock().unwrap_or_else(|e| e.into_inner());
                    if !guard.running {
                        break;
                    }
                    let need = if guard.priming {
                        fifo.prebuffer_samples
                    } else {
                        fifo.slot_samples
                    };
                    if guard.samples.len() < need {
                        let (g2, _) = fifo
                            .cond
                            .wait_timeout(guard, Duration::from_millis(15))
                            .unwrap_or_else(|e| e.into_inner());
                        guard = g2;
                        if !guard.running {
                            break;
                        }
                        let need2 = if guard.priming {
                            fifo.prebuffer_samples
                        } else {
                            fifo.slot_samples
                        };
                        if guard.samples.len() < need2 {
                            if all_free && guard.samples.len() < fifo.slot_samples {
                                guard.priming = true;
                            }
                            continue;
                        }
                    }

                    scratch.clear();
                    for _ in 0..fifo.slot_samples {
                        if let Some(s) = guard.samples.pop_front() {
                            scratch.push(s);
                        } else {
                            scratch.push(0.0);
                        }
                    }
                    guard.priming = false;
                    let g = guard.flush_gen;
                    fifo.cond.notify_all();
                    g
                };

                // Step 3: Run real-time DSP post-FIFO right before encoding & waveOutWrite (~40-60ms latency).
                dsp.process_interleaved(&mut scratch);

                // Step 4: Encode directly into pre-prepared slot buffer and submit to WinMM.
                let Ok(mut guard) = hw.lock() else {
                    break;
                };
                let stale = fifo
                    .lock
                    .lock()
                    .map(|f| !f.running || f.flush_gen != gen)
                    .unwrap_or(true);
                if stale {
                    continue;
                }
                let mut device_lost = false;
                if let Some(out) = guard.as_mut() {
                    if slot_idx < out.slots.len() && !out.slots[slot_idx].in_use {
                        let use_float = out.use_float;
                        let handle = out.handle;
                        let slot = &mut out.slots[slot_idx];
                        let written = encode_pcm_into(&scratch, use_float, &mut slot.buf);
                        slot.hdr.dwBufferLength = written as u32;
                        slot.hdr.dwFlags &= !WHDR_DONE;
                        let rc = unsafe { waveOutWrite(handle, slot.hdr.as_mut(), sz) };
                        if rc == 0 {
                            slot.in_use = true;
                        } else {
                            device_lost = rc != WAVERR_STILLPLAYING;
                        }
                    }
                }
                // An unplugged device never plays again through the same handle, even once it is back.
                let dead = if device_lost { guard.take() } else { None };
                drop(guard);
                if let Some(mut dead) = dead {
                    dead.close_hw();
                }
            }
        }

        pub fn write_f32(&self, samples: &[f32]) {
            if samples.is_empty() {
                return;
            }
            let mut guard = self.fifo.lock.lock().unwrap_or_else(|e| e.into_inner());
            while guard.running && guard.samples.len() >= self.fifo.max_fifo_samples {
                let (g2, _) = self
                    .fifo
                    .cond
                    .wait_timeout(guard, Duration::from_millis(40))
                    .unwrap_or_else(|e| e.into_inner());
                guard = g2;
            }
            if !guard.running {
                return;
            }
            guard.samples.extend(samples.iter().copied());
            self.fifo.cond.notify_all();
        }

        pub fn reset(&self) {
            {
                let mut guard = self.fifo.lock.lock().unwrap_or_else(|e| e.into_inner());
                guard.flush_gen = guard.flush_gen.wrapping_add(1);
                guard.samples.clear();
                guard.priming = true;
                self.fifo.cond.notify_all();
            }
            if let Ok(mut guard) = self.hw.lock() {
                if let Some(out) = guard.as_mut() {
                    unsafe {
                        let _ = waveOutReset(out.handle);
                    }
                    for slot in &mut out.slots {
                        slot.in_use = false;
                    }
                }
            }
            unsafe {
                let _ = SetEvent(HANDLE(self.event_raw as *mut std::ffi::c_void));
            }
        }

        /// Switches output cleanly to the matched hardware device (or `WAVE_MAPPER` for `None`/`""`).
        pub fn switch_device(&self, device_hint: Option<&str>) -> bool {
            if let Ok(mut hint) = self.device_hint.lock() {
                *hint = device_hint.map(str::to_owned);
            }
            let target_id = match_device_index(&list_winmm_devices(), device_hint);
            let event = HANDLE(self.event_raw as *mut std::ffi::c_void);
            let Ok(mut guard) = self.hw.lock() else {
                return false;
            };
            if guard.as_ref().map(|o| o.device_id) == Some(target_id) {
                return true;
            }
            if let Some(mut old) = guard.take() {
                old.close_hw();
            }
            if let Some(new_hw) = HwOutput::open(target_id, self.sample_rate, self.slot_frames, event)
            {
                *guard = Some(new_hw);
                drop(guard);
                unsafe {
                    let _ = SetEvent(event);
                }
                self.fifo.cond.notify_all();
                true
            } else {
                false
            }
        }

        pub fn current_device_id(&self) -> Option<u32> {
            self.hw
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|o| o.device_id))
        }

        pub fn sample_rate(&self) -> u32 {
            self.sample_rate
        }
    }

    impl Drop for WinMmOutput {
        fn drop(&mut self) {
            {
                let mut guard = self.fifo.lock.lock().unwrap_or_else(|e| e.into_inner());
                guard.running = false;
                guard.flush_gen = guard.flush_gen.wrapping_add(1);
                guard.samples.clear();
                self.fifo.cond.notify_all();
            }
            let event = HANDLE(self.event_raw as *mut std::ffi::c_void);
            unsafe {
                let _ = SetEvent(event);
            }
            if let Some(feeder) = self.feeder.take() {
                let _ = feeder.join();
            }
            if let Ok(mut guard) = self.hw.lock() {
                if let Some(mut out) = guard.take() {
                    out.close_hw();
                }
            }
            unsafe {
                let _ = CloseHandle(event);
            }
        }
    }
}

#[cfg(not(windows))]
mod inner {
    use std::sync::Arc;

    use super::super::dsp::SpatialAudioProcessor;
    use super::{match_device_index, WinMmDevice, WINMM_WAVE_MAPPER};

    pub fn list_winmm_devices() -> Vec<WinMmDevice> {
        Vec::new()
    }

    pub struct WinMmOutput {
        sample_rate: u32,
        device_id: std::sync::atomic::AtomicU32,
        _dsp: Arc<SpatialAudioProcessor>,
    }
    impl WinMmOutput {
        pub fn open(sample_rate: u32, dsp: Arc<SpatialAudioProcessor>) -> Option<Self> {
            Self::open_device(sample_rate, None, dsp)
        }
        pub fn open_device(
            sample_rate: u32,
            device_hint: Option<&str>,
            dsp: Arc<SpatialAudioProcessor>,
        ) -> Option<Self> {
            let id = match_device_index(&list_winmm_devices(), device_hint);
            Some(Self {
                sample_rate,
                device_id: std::sync::atomic::AtomicU32::new(id),
                _dsp: dsp,
            })
        }
        pub fn switch_device(&self, device_hint: Option<&str>) -> bool {
            let id = match_device_index(&list_winmm_devices(), device_hint);
            self.device_id
                .store(id, std::sync::atomic::Ordering::Relaxed);
            true
        }
        pub fn current_device_id(&self) -> Option<u32> {
            Some(self.device_id.load(std::sync::atomic::Ordering::Relaxed))
        }
        pub fn write_f32(&self, _samples: &[f32]) {}
        pub fn reset(&self) {}
        pub fn sample_rate(&self) -> u32 {
            self.sample_rate
        }
    }

    #[allow(dead_code)]
    const _KEEP: u32 = WINMM_WAVE_MAPPER;
}

#[allow(unused_imports)]
pub use inner::{list_winmm_devices, WinMmOutput};

#[cfg(test)]
mod tests {
    use super::{encode_pcm_samples, match_device_index, WinMmDevice, WINMM_WAVE_MAPPER};

    #[test]
    fn encodes_float32_and_pcm16_fallback_safely() {
        let samples = [0.0f32, 0.5, -1.5, f32::NAN, 1.0];

        let f32_bytes = encode_pcm_samples(&samples, true);
        assert_eq!(f32_bytes.len(), samples.len() * 4);
        let decoded_f32: Vec<f32> = f32_bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        assert_eq!(decoded_f32, vec![0.0, 0.5, -1.0, 0.0, 1.0]);

        let i16_bytes = encode_pcm_samples(&samples, false);
        assert_eq!(i16_bytes.len(), samples.len() * 2);
        let decoded_i16: Vec<i16> = i16_bytes
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(decoded_i16[0], 0);
        assert!((decoded_i16[1] - 16384).abs() <= 1);
        assert_eq!(decoded_i16[2], -32767);
        assert_eq!(decoded_i16[3], 0);
        assert_eq!(decoded_i16[4], 32767);
    }

    #[test]
    fn matches_winmm_devices_with_substring_truncation_and_mapper_fallback() {
        let devices = vec![
            WinMmDevice {
                id: 0,
                name: "Speakers (Realtek High Definiti".to_string(),
                channels: 2,
            },
            WinMmDevice {
                id: 1,
                name: "Headphones (Sony WH-1000XM5)".to_string(),
                channels: 2,
            },
            WinMmDevice {
                id: 2,
                name: "Headphones (Mono Headset)".to_string(),
                channels: 1,
            },
        ];

        assert_eq!(match_device_index(&devices, None), WINMM_WAVE_MAPPER);
        assert_eq!(match_device_index(&devices, Some("")), WINMM_WAVE_MAPPER);
        assert_eq!(
            match_device_index(&devices, Some("System Default")),
            WINMM_WAVE_MAPPER
        );
        assert_eq!(
            match_device_index(&devices, Some("Nonexistent DAC")),
            WINMM_WAVE_MAPPER
        );
        // Exact match (case-insensitive)
        assert_eq!(
            match_device_index(&devices, Some("headphones (sony wh-1000xm5)")),
            1
        );
        // 31-char WinMM szPname truncation match against full LibVLC description
        assert_eq!(
            match_device_index(
                &devices,
                Some("Speakers (Realtek High Definition Audio)")
            ),
            0
        );
        // Substring match preferring stereo over mono
        assert_eq!(match_device_index(&devices, Some("Headphones")), 1);
        assert_eq!(match_device_index(&devices, Some("sony")), 1);
    }

    #[test]
    fn low_latency_slot_and_fifo_budget_is_tuned_for_post_fifo_dsp() {
        assert_eq!(super::SLOT_MS, 20);
        assert_eq!(super::NUM_SLOTS, 4);
        assert_eq!(super::PREBUFFER_SLOTS, 2);
        assert_eq!(super::MAX_FIFO_MS, 320);
    }
}
