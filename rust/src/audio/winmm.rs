//! Event-driven Windows WinMM waveOut 32-bit IEEE float stereo output for the DSP pipeline.

#[cfg(windows)]
mod inner {
    use std::ffi::c_void;
    use std::sync::Mutex;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Media::Audio::{
        waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
        waveOutWrite, CALLBACK_NULL, HWAVEOUT, WAVEFORMATEX, WAVEHDR, WAVE_MAPPER,
    };

    const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
    const WHDR_DONE: u32 = 0x0000_0001;
    const MAX_QUEUED: usize = 6;

    struct QueuedBlock {
        hdr: Box<WAVEHDR>,
        _data: Box<[u8]>,
    }

    // Safety: WAVEHDR pointers stay valid until waveOutUnprepareHeader completes under Mutex.
    unsafe impl Send for QueuedBlock {}

    struct OutputInner {
        handle: HWAVEOUT,
        queued: Vec<QueuedBlock>,
    }

    unsafe impl Send for OutputInner {}

    pub struct WinMmOutput {
        inner: Mutex<Option<OutputInner>>,
        sample_rate: u32,
    }

    impl WinMmOutput {
        pub fn open(sample_rate: u32) -> Option<Self> {
            let channels = 2u16;
            let bits = 32u16;
            let block_align = channels * (bits / 8);
            let fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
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
                    None,
                    None,
                    CALLBACK_NULL,
                )
            };
            if res != 0 {
                return None;
            }
            Some(Self {
                inner: Mutex::new(Some(OutputInner {
                    handle,
                    queued: Vec::with_capacity(MAX_QUEUED),
                })),
                sample_rate,
            })
        }

        pub fn write_f32(&self, samples: &[f32]) {
            if samples.is_empty() {
                return;
            }
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            let Some(out) = guard.as_mut() else {
                return;
            };

            Self::reap_finished(out);

            // Prevent unbounded latency if audio device stalls.
            if out.queued.len() >= MAX_QUEUED {
                std::thread::sleep(std::time::Duration::from_millis(8));
                Self::reap_finished(out);
            }

            let mut bytes = Vec::with_capacity(samples.len() * 4);
            for &s in samples {
                bytes.extend_from_slice(&s.to_le_bytes());
            }
            let mut data = bytes.into_boxed_slice();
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
        }

        pub fn reset(&self) {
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
