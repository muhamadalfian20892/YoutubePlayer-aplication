//! Windows WinMM waveOut stereo PCM output for the real-time DSP pipeline.
//! Tries 32-bit IEEE float first and automatically falls back to 16-bit signed PCM
//! so every Windows audio driver plays clean, low-latency, glitch-free audio.

pub(crate) fn encode_pcm_samples(samples: &[f32], use_float: bool) -> Box<[u8]> {
    if use_float {
        let mut bytes = Vec::with_capacity(samples.len() * 4);
        for &s in samples {
            let clean = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            bytes.extend_from_slice(&clean.to_le_bytes());
        }
        bytes.into_boxed_slice()
    } else {
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for &s in samples {
            let clean = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            let i16_val = (clean * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
            bytes.extend_from_slice(&i16_val.to_le_bytes());
        }
        bytes.into_boxed_slice()
    }
}

#[cfg(windows)]
mod inner {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Media::Audio::{
        waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
        waveOutWrite, CALLBACK_NULL, HWAVEOUT, WAVEFORMATEX, WAVEHDR, WAVE_MAPPER,
    };

    use super::encode_pcm_samples;

    const WAVE_FORMAT_PCM: u16 = 0x0001;
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
    const WHDR_DONE: u32 = 0x0000_0001;
    const MAX_QUEUED: usize = 8;
    const MAX_PACE_WAIT_STEPS: usize = 24;

    struct QueuedBlock {
        hdr: Box<WAVEHDR>,
        _data: Box<[u8]>,
    }

    // Safety: WAVEHDR pointers stay valid until waveOutUnprepareHeader completes under Mutex.
    unsafe impl Send for QueuedBlock {}

    struct OutputInner {
        handle: HWAVEOUT,
        use_float: bool,
        queued: Vec<QueuedBlock>,
    }

    unsafe impl Send for OutputInner {}

    pub struct WinMmOutput {
        inner: Mutex<Option<OutputInner>>,
        reset_gen: AtomicU64,
        sample_rate: u32,
    }

    impl WinMmOutput {
        fn try_open_format(sample_rate: u32, format_tag: u16, bits: u16) -> Option<HWAVEOUT> {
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
                    WAVE_MAPPER,
                    &fmt,
                    0,
                    0,
                    CALLBACK_NULL,
                )
            };
            if res == 0 {
                Some(handle)
            } else {
                None
            }
        }

        pub fn open(sample_rate: u32) -> Option<Self> {
            let (handle, use_float) =
                if let Some(h) = Self::try_open_format(sample_rate, WAVE_FORMAT_IEEE_FLOAT, 32) {
                    (h, true)
                } else if let Some(h) = Self::try_open_format(sample_rate, WAVE_FORMAT_PCM, 16) {
                    (h, false)
                } else {
                    return None;
                };

            Some(Self {
                inner: Mutex::new(Some(OutputInner {
                    handle,
                    use_float,
                    queued: Vec::with_capacity(MAX_QUEUED),
                })),
                reset_gen: AtomicU64::new(0),
                sample_rate,
            })
        }

        pub fn write_f32(&self, samples: &[f32]) {
            if samples.is_empty() {
                return;
            }
            let start_gen = self.reset_gen.load(Ordering::Acquire);

            for _ in 0..MAX_PACE_WAIT_STEPS {
                if self.reset_gen.load(Ordering::Acquire) != start_gen {
                    return;
                }
                {
                    let Ok(mut guard) = self.inner.lock() else {
                        return;
                    };
                    let Some(out) = guard.as_mut() else {
                        return;
                    };
                    Self::reap_finished(out);

                    if self.reset_gen.load(Ordering::Acquire) != start_gen {
                        return;
                    }

                    if out.queued.len() < MAX_QUEUED {
                        let mut data = encode_pcm_samples(samples, out.use_float);
                        let mut hdr = Box::new(WAVEHDR {
                            lpData: windows::core::PSTR(data.as_mut_ptr()),
                            dwBufferLength: data.len() as u32,
                            dwBytesRecorded: 0,
                            dwUser: 0,
                            dwFlags: 0,
                            dwLoops: 0,
                            lpNext: std::ptr::null_mut(),
                            reserved: 0,
                        });

                        unsafe {
                            let sz = std::mem::size_of::<WAVEHDR>() as u32;
                            if waveOutPrepareHeader(out.handle, hdr.as_mut(), sz) == 0 {
                                if waveOutWrite(out.handle, hdr.as_mut(), sz) == 0 {
                                    out.queued.push(QueuedBlock { hdr, _data: data });
                                } else {
                                    let _ = waveOutUnprepareHeader(out.handle, hdr.as_mut(), sz);
                                }
                            }
                        }
                        return;
                    }
                }
                // Wait briefly outside the mutex so reset() on pause/seek/stop never blocks.
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }

        pub fn reset(&self) {
            self.reset_gen.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut guard) = self.inner.lock() {
                if let Some(out) = guard.as_mut() {
                    unsafe {
                        let _ = waveOutReset(out.handle);
                    }
                    Self::reap_finished(out);
                }
            }
        }

        pub fn sample_rate(&self) -> u32 {
            self.sample_rate
        }

        fn reap_finished(out: &mut OutputInner) {
            let sz = std::mem::size_of::<WAVEHDR>() as u32;
            let handle = out.handle;
            out.queued.retain_mut(|blk| {
                if (blk.hdr.dwFlags & WHDR_DONE) != 0 {
                    unsafe {
                        let _ = waveOutUnprepareHeader(handle, blk.hdr.as_mut(), sz);
                    }
                    false
                } else {
                    true
                }
            });
        }
    }

    impl Drop for WinMmOutput {
        fn drop(&mut self) {
            self.reset_gen.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut guard) = self.inner.lock() {
                if let Some(mut out) = guard.take() {
                    unsafe {
                        let _ = waveOutReset(out.handle);
                        Self::reap_finished(&mut out);
                        let _ = waveOutClose(out.handle);
                    }
                }
            }
        }
    }

    #[allow(dead_code)]
    fn _unused(_: *mut c_void, _: HANDLE) {}
}

#[cfg(not(windows))]
mod inner {
    pub struct WinMmOutput {
        sample_rate: u32,
    }
    impl WinMmOutput {
        pub fn open(sample_rate: u32) -> Option<Self> {
            Some(Self { sample_rate })
        }
        pub fn write_f32(&self, _samples: &[f32]) {}
        pub fn reset(&self) {}
        pub fn sample_rate(&self) -> u32 {
            self.sample_rate
        }
    }
}

pub use inner::WinMmOutput;

#[cfg(test)]
mod tests {
    use super::encode_pcm_samples;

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
}
