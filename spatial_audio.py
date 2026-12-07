"""Lightweight 32-bit float spatial audio DSP and event-driven Windows WinMM waveOut output."""

import array
import ctypes
from ctypes import wintypes
import math
import struct
import sys
import threading
import time


def _soft_clip(x: float) -> float:
    """Smooth C1 soft-clipper above 0.92; bit-transparent within [-0.92, 0.92], strictly bounded in (-1, 1)."""
    if x > 0.92:
        d = x - 0.92
        return 0.92 + 0.08 * d / (0.08 + d)
    if x < -0.92:
        d = -0.92 - x
        return -0.92 - 0.08 * d / (0.08 + d)
    return x


class SpatialAudioProcessor:
    """Real-time 32-bit float 48 kHz Mid-Side spatial widener, true low-pass bass, vocal/night DSP, NVDA ducking, mono, and smooth loudness leveler."""

    def __init__(self, sample_rate: int = 48000):
        self.sample_rate = max(8000, int(sample_rate))
        # State lock is only held between process_chunk and reset; configure stays lock-free.
        self._state_lock = threading.Lock()

        # Fixed-size float history rings (~120 ms per channel) prevent heap growth.
        self._hist_frames = max(64, int(self.sample_rate * 0.12))
        self._ring_l = [0.0] * self._hist_frames
        self._ring_r = [0.0] * self._hist_frames

        # Prime-spaced tap delays in frames.
        self._d1 = max(1, int(self.sample_rate * 0.011))
        self._d2 = max(1, int(self.sample_rate * 0.019))
        self._d3 = max(1, int(self.sample_rate * 0.031))
        self._d4 = max(1, int(self.sample_rate * 0.047))

        # Stateful low-pass filter (~135 Hz) for true sub/bass boost without comb aliasing.
        self._bass_alpha = 1.0 - math.exp(-2.0 * math.pi * 135.0 / float(self.sample_rate))
        self._bass_lp1_l = 0.0
        self._bass_lp1_r = 0.0
        self._bass_lp2_l = 0.0
        self._bass_lp2_r = 0.0

        # Stateful 1-pole high-pass filter (~200 Hz) for Vocal Clarity Mid channel.
        self._vc_hp_r = math.exp(-2.0 * math.pi * 200.0 / float(self.sample_rate))
        self._vc_prev_in = 0.0
        self._vc_prev_out = 0.0

        self.spatial_enabled = False
        self.width = 175
        self.room_size = 35
        self.depth = 45
        self.mono_enabled = False
        self.normalization_enabled = False
        self.volume_percent = 100
        self.bass_boost = 0
        self.vocal_clarity = False
        self.night_mode = False
        self.duck_factor = 1.0
        self._params = (False, 175, 35, 45, False, False, 100, 0, False, False, 1.0)

        self._duck_until = 0.0
        self._duck_level = 1.0

        self._norm_gain = 1.0
        self._last_norm_gain = 1.0
        self._night_gain = 1.0
        self._last_night_gain = 1.0
        self._last_gain = None
        self._was_spatial = False

    @staticmethod
    def _volume_gain(percent: int) -> float:
        if percent <= 0:
            return 0.0
        if percent >= 100:
            return 1.0
        return (percent / 100.0) ** 1.8

    def configure(
        self,
        spatial_enabled=None,
        width=None,
        room_size=None,
        depth=None,
        mono_enabled=None,
        normalization_enabled=None,
        volume_percent=None,
        bass_boost=None,
        vocal_clarity=None,
        night_mode=None,
        duck_factor=None,
    ):
        """Updates DSP parameters atomically without waiting on active PCM processing."""
        cur = self._params
        s_en = bool(spatial_enabled) if spatial_enabled is not None else cur[0]
        w_val = max(100, min(250, int(width))) if width is not None else cur[1]
        r_val = max(0, min(100, int(room_size))) if room_size is not None else cur[2]
        d_val = max(0, min(100, int(depth))) if depth is not None else cur[3]
        m_en = bool(mono_enabled) if mono_enabled is not None else cur[4]
        n_en = bool(normalization_enabled) if normalization_enabled is not None else cur[5]
        v_val = max(0, min(100, int(volume_percent))) if volume_percent is not None else cur[6]
        bb_val = max(0, min(100, int(bass_boost))) if bass_boost is not None else cur[7]
        vc_en = bool(vocal_clarity) if vocal_clarity is not None else cur[8]
        nm_en = bool(night_mode) if night_mode is not None else cur[9]
        dk_val = max(0.15, min(1.0, float(duck_factor))) if duck_factor is not None else cur[10]

        self.spatial_enabled = s_en
        self.width = w_val
        self.room_size = r_val
        self.depth = d_val
        self.mono_enabled = m_en
        self.normalization_enabled = n_en
        self.volume_percent = v_val
        self.bass_boost = bb_val
        self.vocal_clarity = vc_en
        self.night_mode = nm_en
        self.duck_factor = dk_val
        self._params = (s_en, w_val, r_val, d_val, m_en, n_en, v_val, bb_val, vc_en, nm_en, dk_val)

    def trigger_duck(self, duration_s: float = 1.6, level: float = 0.30):
        """Smoothly ducks music for `duration_s` seconds while NVDA speaks, then restores automatically."""
        lvl = max(0.15, min(1.0, float(level)))
        dur = max(0.1, min(6.0, float(duration_s)))
        self._duck_level = lvl
        self._duck_until = time.monotonic() + dur

    def reset(self):
        """Clears delay history, filter state, and cached volume ramp on seek or stop."""
        with self._state_lock:
            self._ring_l = [0.0] * self._hist_frames
            self._ring_r = [0.0] * self._hist_frames
            self._bass_lp1_l = 0.0
            self._bass_lp1_r = 0.0
            self._bass_lp2_l = 0.0
            self._bass_lp2_r = 0.0
            self._vc_prev_in = 0.0
            self._vc_prev_out = 0.0
            self._norm_gain = 1.0
            self._last_norm_gain = 1.0
            self._night_gain = 1.0
            self._last_night_gain = 1.0
            self._last_gain = None
            self._was_spatial = False
            self._duck_until = 0.0

    def _process_float_samples(self, samples) -> list:
        """Runs the entire DSP pipeline in unified 32-bit float precision."""
        n_samples = len(samples)
        n_frames = n_samples // 2
        if n_frames <= 0:
            return []

        spatial, width, room_size, depth, mono, normalize, vol_pct, bass_boost, vocal_clarity, night_mode, base_duck = self._params
        active_duck = self._duck_level if time.monotonic() < self._duck_until else base_duck

        with self._state_lock:
            target_vol = self._volume_gain(vol_pct) * active_duck
            prev_vol = target_vol if self._last_gain is None else self._last_gain
            self._last_gain = target_vol

            if target_vol <= 0.0005 and prev_vol <= 0.0005:
                return [0.0] * (n_frames * 2)

            ls = [v if math.isfinite(v) else 0.0 for v in samples[0 : n_frames * 2 : 2]]
            rs = [v if math.isfinite(v) else 0.0 for v in samples[1 : n_frames * 2 : 2]]

            # 1. Smooth Loudness Leveler (multi-second time constant, no beat pumping)
            if normalize:
                sq_sum = 0.0
                cur_peak = 0.0
                for l, r in zip(ls, rs):
                    sq_sum += l * l + r * r
                    al = l if l >= 0.0 else -l
                    ar = r if r >= 0.0 else -r
                    if al > cur_peak:
                        cur_peak = al
                    if ar > cur_peak:
                        cur_peak = ar
                cur_rms = math.sqrt(sq_sum / (n_frames * 2))
                target_norm = self._norm_gain
                if cur_rms > 0.002:
                    target_norm = max(0.7, min(1.5, 0.16 / cur_rms))
                if cur_peak > 0.0:
                    target_norm = min(target_norm, 0.88 / cur_peak)
                dt = n_frames / float(self.sample_rate)
                tau = 0.8 if target_norm < self._norm_gain else 2.0
                alpha = 1.0 - math.exp(-dt / tau)
                self._norm_gain += (target_norm - self._norm_gain) * alpha
                prev_norm = self._last_norm_gain
                self._last_norm_gain = self._norm_gain
                norm_step = (self._norm_gain - prev_norm) / n_frames
            else:
                self._norm_gain = 1.0
                self._last_norm_gain = 1.0
                prev_norm = 1.0
                norm_step = 0.0

            # 2. True 135 Hz Low-Pass Bass Boost (continuous state across chunks)
            if bass_boost > 0:
                bb_amt = (bass_boost / 100.0) * 0.85
                hr_bb = 1.0 / (1.0 + bb_amt * 0.14)
                b_alpha = self._bass_alpha
                lp1_l = self._bass_lp1_l
                lp1_r = self._bass_lp1_r
                lp2_l = self._bass_lp2_l
                lp2_r = self._bass_lp2_r
            else:
                self._bass_lp1_l = 0.0
                self._bass_lp1_r = 0.0
                self._bass_lp2_l = 0.0
                self._bass_lp2_r = 0.0
                bb_amt = 0.0
                hr_bb = 1.0

            if mono:
                self._vc_prev_in = 0.0
                self._vc_prev_out = 0.0
                if self._was_spatial:
                    self._ring_l = [0.0] * self._hist_frames
                    self._ring_r = [0.0] * self._hist_frames
                    self._was_spatial = False

            if not mono and vocal_clarity:
                vc_r = self._vc_hp_r
                vc_in = self._vc_prev_in
                vc_out = self._vc_prev_out
            else:
                self._vc_prev_in = 0.0
                self._vc_prev_out = 0.0

            # 3. Spatial Audio setup (safe headroom for out-of-phase stereo even at 225% Ultra Wide)
            use_spatial = (not mono) and spatial
            if use_spatial:
                self._was_spatial = True
                w = width / 100.0
                r = room_size / 100.0
                d = depth / 100.0
                headroom_sp = 1.0 / (1.0 + 0.42 * max(0.0, w - 1.0) + 0.22 * d + 0.20 * r)
                use_reverb = (r > 0.01 or d > 0.01)
            elif self._was_spatial:
                self._ring_l = [0.0] * self._hist_frames
                self._ring_r = [0.0] * self._hist_frames
                self._was_spatial = False

            # Per-frame processing up through spatial stage
            proc_l = []
            proc_r = []
            append_l = proc_l.append
            append_r = proc_r.append
            cur_norm = prev_norm

            for l, r_val in zip(ls, rs):
                if normalize:
                    cur_norm += norm_step
                    l *= cur_norm
                    r_val *= cur_norm

                if bass_boost > 0:
                    lp1_l += b_alpha * (l - lp1_l)
                    lp1_r += b_alpha * (r_val - lp1_r)
                    l = (l + lp1_l * bb_amt) * hr_bb
                    r_val = (r_val + lp1_r * bb_amt) * hr_bb

                if mono:
                    m = 0.5 * (l + r_val)
                    l = m
                    r_val = m
                else:
                    if vocal_clarity:
                        m = 0.5 * (l + r_val)
                        s = 0.5 * (l - r_val)
                        vc_out = vc_r * (vc_out + m - vc_in)
                        vc_in = m
                        m_boost = 0.78 * m + 0.40 * vc_out
                        s_tame = s * 0.45
                        l = m_boost + s_tame
                        r_val = m_boost - s_tame

                    if use_spatial:
                        m = 0.5 * (l + r_val)
                        s = 0.5 * (l - r_val)
                        m_sc = m * headroom_sp
                        s_sc = s * (w * headroom_sp)
                        l = m_sc + s_sc
                        r_val = m_sc - s_sc

                append_l(l)
                append_r(r_val)

            if bass_boost > 0:
                self._bass_lp1_l = lp1_l
                self._bass_lp1_r = lp1_r
                self._bass_lp2_l = lp2_l
                self._bass_lp2_r = lp2_r

            if not mono and vocal_clarity:
                self._vc_prev_in = vc_in
                self._vc_prev_out = vc_out

            if use_spatial:
                self._ring_l.extend(proc_l)
                self._ring_r.extend(proc_r)
                max_ring = self._hist_frames + n_frames
                if len(self._ring_l) > max_ring:
                    del self._ring_l[:-max_ring]
                    del self._ring_r[:-max_ring]

                if use_reverb and len(self._ring_l) >= n_frames + self._d4:
                    end = len(self._ring_l)
                    ring_l = self._ring_l
                    ring_r = self._ring_r
                    c1 = 0.32 * d
                    c2 = 0.24 * r
                    c3 = 0.20 * r
                    c4 = 0.15 * r
                    t1_r = ring_r[end - n_frames - self._d1 : end - self._d1]
                    t1_l = ring_l[end - n_frames - self._d1 : end - self._d1]
                    t2_l = ring_l[end - n_frames - self._d2 : end - self._d2]
                    t2_r = ring_r[end - n_frames - self._d2 : end - self._d2]
                    t3_r = ring_r[end - n_frames - self._d3 : end - self._d3]
                    t3_l = ring_l[end - n_frames - self._d3 : end - self._d3]
                    t4_l = ring_l[end - n_frames - self._d4 : end - self._d4]
                    t4_r = ring_r[end - n_frames - self._d4 : end - self._d4]
                    for i in range(n_frames):
                        proc_l[i] += t1_r[i] * c1 + t2_l[i] * c2 - t3_r[i] * c3 + t4_l[i] * c4
                        proc_r[i] += -t1_l[i] * c1 + t2_r[i] * c2 + t3_l[i] * c3 - t4_r[i] * c4

            # 4. Night Listening Mode smooth peak limiter/leveler
            if night_mode:
                sq_sum = 0.0
                n_peak = 0.0
                for l, r_val in zip(proc_l, proc_r):
                    sq_sum += l * l + r_val * r_val
                    al = l if l >= 0.0 else -l
                    ar = r_val if r_val >= 0.0 else -r_val
                    if al > n_peak:
                        n_peak = al
                    if ar > n_peak:
                        n_peak = ar
                n_rms = math.sqrt(sq_sum / (n_frames * 2))
                target_night = self._night_gain
                if n_rms > 0.0015:
                    target_night = max(0.35, min(1.5, 0.11 / n_rms))
                if n_peak > 0.0:
                    target_night = min(target_night, 0.46 / n_peak)
                dt = n_frames / float(self.sample_rate)
                tau_n = 0.12 if target_night < self._night_gain else 1.2
                n_alpha = 1.0 - math.exp(-dt / tau_n)
                self._night_gain += (target_night - self._night_gain) * n_alpha
                if n_peak > 0.0:
                    self._night_gain = min(self._night_gain, 0.49 / n_peak)
                prev_ng = self._last_night_gain
                self._last_night_gain = self._night_gain
                ng_step = (self._night_gain - prev_ng) / n_frames
            else:
                self._night_gain = 1.0
                self._last_night_gain = 1.0
                prev_ng = 1.0
                ng_step = 0.0

            # 5. Master Volume Ramp + Smooth C1 Soft-Clipper
            out = []
            append_out = out.append
            vol_step = (target_vol - prev_vol) / n_frames
            cur_vol = prev_vol
            cur_ng = prev_ng

            for l, r_val in zip(proc_l, proc_r):
                cur_vol += vol_step
                if night_mode:
                    cur_ng += ng_step
                    g = cur_vol * cur_ng
                else:
                    g = cur_vol
                sl = l * g
                sr = r_val * g
                if not math.isfinite(sl):
                    sl = 0.0
                if not math.isfinite(sr):
                    sr = 0.0
                if sl > 0.92:
                    d_s = sl - 0.92
                    sl = 0.92 + 0.08 * d_s / (0.08 + d_s)
                elif sl < -0.92:
                    d_s = -0.92 - sl
                    sl = -0.92 - 0.08 * d_s / (0.08 + d_s)
                if sr > 0.92:
                    d_s = sr - 0.92
                    sr = 0.92 + 0.08 * d_s / (0.08 + d_s)
                elif sr < -0.92:
                    d_s = -0.92 - sr
                    sr = -0.92 - 0.08 * d_s / (0.08 + d_s)
                append_out(sl)
                append_out(sr)

            return out

    def process_chunk(self, pcm_bytes: bytes) -> bytes:
        """Processes 16-bit signed little-endian stereo PCM bytes using 32-bit float internal DSP."""
        if not pcm_bytes:
            return b""
        aligned_len = len(pcm_bytes) - (len(pcm_bytes) % 4)
        if aligned_len <= 0:
            return b""
        pcm = pcm_bytes[:aligned_len] if aligned_len != len(pcm_bytes) else pcm_bytes
        n_samples = aligned_len // 2
        inv_scale = 1.0 / 32768.0
        in_ints = struct.unpack(f"<{n_samples}h", pcm)
        in_floats = [s * inv_scale for s in in_ints]
        out_floats = self._process_float_samples(in_floats)
        out_ints = [
            32767 if v >= 1.0 else (-32768 if v <= -1.0 else int(round(v * 32767.0)))
            for v in out_floats
        ]
        return struct.pack(f"<{n_samples}h", *out_ints)

    def process_s16_to_f32(self, pcm_bytes: bytes) -> bytes:
        """Processes 16-bit signed LE stereo PCM bytes via 32-bit float DSP into 32-bit IEEE float stereo PCM."""
        if not pcm_bytes:
            return b""
        aligned_len = len(pcm_bytes) - (len(pcm_bytes) % 4)
        if aligned_len <= 0:
            return b""
        pcm = pcm_bytes[:aligned_len] if aligned_len != len(pcm_bytes) else pcm_bytes
        n_samples = aligned_len // 2
        inv_scale = 1.0 / 32768.0
        in_ints = struct.unpack(f"<{n_samples}h", pcm)
        in_floats = [s * inv_scale for s in in_ints]
        out_floats = self._process_float_samples(in_floats)
        return struct.pack(f"<{n_samples}f", *out_floats)

    def process_chunk_f32(self, pcm_bytes: bytes) -> bytes:
        """Processes 32-bit IEEE float little-endian stereo PCM bytes natively."""
        if not pcm_bytes:
            return b""
        aligned_len = len(pcm_bytes) - (len(pcm_bytes) % 8)
        if aligned_len <= 0:
            return b""
        pcm = pcm_bytes[:aligned_len] if aligned_len != len(pcm_bytes) else pcm_bytes
        n_samples = aligned_len // 4
        in_floats = struct.unpack(f"<{n_samples}f", pcm)
        out_floats = self._process_float_samples(in_floats)
        return struct.pack(f"<{n_samples}f", *out_floats)


WAVE_MAPPER = 0xFFFFFFFF
WAVE_FORMAT_PCM = 1
WAVE_FORMAT_IEEE_FLOAT = 3
WHDR_DONE = 0x00000001
WHDR_PREPARED = 0x00000002
CALLBACK_EVENT = 0x00050000
WAIT_OBJECT_0 = 0
THREAD_PRIORITY_ABOVE_NORMAL = 1


class WAVEFORMATEX(ctypes.Structure):
    _fields_ = [
        ("wFormatTag", wintypes.WORD),
        ("nChannels", wintypes.WORD),
        ("nSamplesPerSec", wintypes.DWORD),
        ("nAvgBytesPerSec", wintypes.DWORD),
        ("nBlockAlign", wintypes.WORD),
        ("wBitsPerSample", wintypes.WORD),
        ("cbSize", wintypes.WORD),
    ]


class WAVEHDR(ctypes.Structure):
    _fields_ = [
        ("lpData", ctypes.c_void_p),
        ("dwBufferLength", wintypes.DWORD),
        ("dwBytesRecorded", wintypes.DWORD),
        ("dwUser", ctypes.c_void_p),
        ("dwFlags", wintypes.DWORD),
        ("dwLoops", wintypes.DWORD),
        ("lpNext", ctypes.c_void_p),
        ("reserved", ctypes.c_void_p),
    ]


class WAVEOUTCAPSW(ctypes.Structure):
    _fields_ = [
        ("wMid", wintypes.WORD),
        ("wPid", wintypes.WORD),
        ("vDriverVersion", wintypes.UINT),
        ("szPname", wintypes.WCHAR * 32),
        ("dwFormats", wintypes.DWORD),
        ("wChannels", wintypes.WORD),
        ("wReserved1", wintypes.WORD),
        ("dwSupport", wintypes.DWORD),
    ]


_winmm = None
_kernel32 = None


def _get_winmm():
    global _winmm
    if _winmm is not None:
        return _winmm
    if sys.platform != "win32":
        return None
    try:
        lib = ctypes.WinDLL("winmm")
        lib.waveOutGetNumDevs.argtypes = []
        lib.waveOutGetNumDevs.restype = wintypes.UINT
        lib.waveOutGetDevCapsW.argtypes = [ctypes.c_size_t, ctypes.POINTER(WAVEOUTCAPSW), wintypes.UINT]
        lib.waveOutGetDevCapsW.restype = wintypes.UINT
        lib.waveOutOpen.argtypes = [
            ctypes.POINTER(ctypes.c_void_p),
            wintypes.UINT,
            ctypes.POINTER(WAVEFORMATEX),
            ctypes.c_size_t,
            ctypes.c_size_t,
            wintypes.DWORD,
        ]
        lib.waveOutOpen.restype = wintypes.UINT
        lib.waveOutPrepareHeader.argtypes = [ctypes.c_void_p, ctypes.POINTER(WAVEHDR), wintypes.UINT]
        lib.waveOutPrepareHeader.restype = wintypes.UINT
        lib.waveOutWrite.argtypes = [ctypes.c_void_p, ctypes.POINTER(WAVEHDR), wintypes.UINT]
        lib.waveOutWrite.restype = wintypes.UINT
        lib.waveOutUnprepareHeader.argtypes = [ctypes.c_void_p, ctypes.POINTER(WAVEHDR), wintypes.UINT]
        lib.waveOutUnprepareHeader.restype = wintypes.UINT
        lib.waveOutPause.argtypes = [ctypes.c_void_p]
        lib.waveOutPause.restype = wintypes.UINT
        lib.waveOutRestart.argtypes = [ctypes.c_void_p]
        lib.waveOutRestart.restype = wintypes.UINT
        lib.waveOutReset.argtypes = [ctypes.c_void_p]
        lib.waveOutReset.restype = wintypes.UINT
        lib.waveOutClose.argtypes = [ctypes.c_void_p]
        lib.waveOutClose.restype = wintypes.UINT
        _winmm = lib
    except Exception:
        _winmm = None
    return _winmm


def _get_kernel32():
    global _kernel32
    if _kernel32 is not None:
        return _kernel32
    if sys.platform != "win32":
        return None
    try:
        k = ctypes.WinDLL("kernel32")
        k.CreateEventW.argtypes = [ctypes.c_void_p, wintypes.BOOL, wintypes.BOOL, wintypes.LPCWSTR]
        k.CreateEventW.restype = ctypes.c_void_p
        k.SetEvent.argtypes = [ctypes.c_void_p]
        k.SetEvent.restype = wintypes.BOOL
        k.WaitForSingleObject.argtypes = [ctypes.c_void_p, wintypes.DWORD]
        k.WaitForSingleObject.restype = wintypes.DWORD
        k.CloseHandle.argtypes = [ctypes.c_void_p]
        k.CloseHandle.restype = wintypes.BOOL
        k.GetCurrentThread.argtypes = []
        k.GetCurrentThread.restype = ctypes.c_void_p
        k.SetThreadPriority.argtypes = [ctypes.c_void_p, ctypes.c_int]
        k.SetThreadPriority.restype = wintypes.BOOL
        _kernel32 = k
    except Exception:
        _kernel32 = None
    return _kernel32


class WinMMOutput:
    """Event-driven ring-buffered Windows waveOut PCM sink with ~100ms hardware latency."""

    NUM_SLOTS = 4
    SLOT_MS = 25
    MAX_FIFO_SECONDS = 2.0

    def __init__(self):
        # Strict lock order: _fifo_cond is NEVER held while acquiring _lock, and vice versa.
        self._lock = threading.Lock()
        self._fifo_cond = threading.Condition()

        self._handle = ctypes.c_void_p()
        self._event = None
        self._is_open = False
        self._is_float = False
        self._bits = 16
        self._device_id = WAVE_MAPPER

        self._slots = []
        self._slot_in_use = []
        self._slot_bytes = 0
        self._in_slot_bytes = 0
        self._prebuffer_bytes = 0
        self._max_fifo_bytes = 0

        self._processor_fn = None
        self._fifo = bytearray()
        self._running = False
        self._paused = False
        self._paused_at = 0.0
        self._priming = True
        self._flush_gen = 0
        self._feeder_thread = None

    @staticmethod
    def list_devices_with_caps() -> list:
        """Returns [(device_id, name, channels), ...] from Windows WaveOut."""
        lib = _get_winmm()
        if not lib:
            return []
        devices = []
        try:
            count = lib.waveOutGetNumDevs()
            caps = WAVEOUTCAPSW()
            for idx in range(count):
                if lib.waveOutGetDevCapsW(idx, ctypes.byref(caps), ctypes.sizeof(caps)) == 0:
                    devices.append((idx, caps.szPname.strip(), int(caps.wChannels or 2)))
        except Exception:
            pass
        return devices

    @classmethod
    def list_devices(cls) -> list:
        return [(idx, name) for idx, name, _ch in cls.list_devices_with_caps()]

    @classmethod
    def match_device_id(cls, vlc_device_desc: str) -> int:
        if not vlc_device_desc:
            return WAVE_MAPPER
        target = vlc_device_desc.strip().lower()
        if not target or target == "default":
            return WAVE_MAPPER

        best_id = None
        best_score = (0, 0, 0)
        for dev_id, pname, ch in cls.list_devices_with_caps():
            p_low = pname.lower()
            if not p_low:
                continue
            is_stereo = 1 if ch >= 2 else 0
            if p_low == target:
                score = (3, is_stereo, len(p_low))
            elif len(p_low) >= 20 and target.startswith(p_low):
                # waveOutGetDevCapsW szPname truncates at 31 chars on Windows.
                score = (2, is_stereo, len(p_low))
            else:
                common = 0
                for a, b in zip(p_low, target):
                    if a != b:
                        break
                    common += 1
                if common < 12:
                    continue
                score = (1, is_stereo, common)
            if score > best_score:
                best_score = score
                best_id = dev_id
        return WAVE_MAPPER if best_id is None else best_id

    @property
    def is_float(self) -> bool:
        with self._lock:
            return self._is_float

    @property
    def bits(self) -> int:
        with self._lock:
            return self._bits

    def is_open(self) -> bool:
        with self._lock:
            return self._is_open

    def open(
        self,
        device_id: int = WAVE_MAPPER,
        sample_rate: int = 44100,
        channels: int = 2,
        bits: int = 16,
        processor_fn=None,
        use_float: bool = False,
        input_bits: int = None,
    ) -> bool:
        if bits not in (8, 16, 24, 32) or channels not in (1, 2) or sample_rate < 8000:
            return False
        lib = _get_winmm()
        k32 = _get_kernel32()
        if not lib or not k32:
            return False

        self.close()

        evt = k32.CreateEventW(None, False, False, None)
        if not evt:
            return False

        # Try 32-bit IEEE float first when requested, with automatic fallback to 16-bit PCM.
        attempts = []
        if use_float:
            attempts.append((WAVE_FORMAT_IEEE_FLOAT, 32, True))
            attempts.append((WAVE_FORMAT_PCM, 16, False))
        else:
            attempts.append((WAVE_FORMAT_PCM, bits, False))

        handle = ctypes.c_void_p()
        chosen_dev = device_id
        opened = False
        actual_bits = bits
        actual_float = False

        for fmt_tag, cand_bits, cand_float in attempts:
            block_align = (channels * cand_bits) // 8
            wfx = WAVEFORMATEX()
            wfx.wFormatTag = fmt_tag
            wfx.nChannels = channels
            wfx.nSamplesPerSec = sample_rate
            wfx.wBitsPerSample = cand_bits
            wfx.nBlockAlign = block_align
            wfx.nAvgBytesPerSec = sample_rate * block_align
            wfx.cbSize = 0

            rc = lib.waveOutOpen(ctypes.byref(handle), wintypes.UINT(device_id), ctypes.byref(wfx), ctypes.c_size_t(evt), 0, CALLBACK_EVENT)
            chosen_dev = device_id
            if rc != 0 and device_id != WAVE_MAPPER:
                rc = lib.waveOutOpen(ctypes.byref(handle), wintypes.UINT(WAVE_MAPPER), ctypes.byref(wfx), ctypes.c_size_t(evt), 0, CALLBACK_EVENT)
                chosen_dev = WAVE_MAPPER
            if rc == 0:
                opened = True
                actual_bits = cand_bits
                actual_float = cand_float
                break

        if not opened:
            k32.CloseHandle(evt)
            return False

        in_bits = actual_bits if input_bits is None else int(input_bits)
        if in_bits not in (8, 16, 24, 32):
            in_bits = actual_bits
        frames_per_slot = max(1, int(sample_rate * (self.SLOT_MS / 1000.0)))
        out_block_align = (channels * actual_bits) // 8
        in_block_align = (channels * in_bits) // 8
        slot_bytes = frames_per_slot * out_block_align
        in_slot_bytes = frames_per_slot * in_block_align
        prebuffer_bytes = in_slot_bytes * 2
        max_fifo_bytes = max(in_slot_bytes * 8, int(sample_rate * self.MAX_FIFO_SECONDS) * in_block_align)

        slots = []
        prep_ok = True
        for _ in range(self.NUM_SLOTS):
            buf = ctypes.create_string_buffer(slot_bytes)
            hdr = WAVEHDR()
            hdr.lpData = ctypes.addressof(buf)
            hdr.dwBufferLength = slot_bytes
            hdr.dwFlags = 0
            hdr.dwLoops = 0
            if lib.waveOutPrepareHeader(handle, ctypes.byref(hdr), ctypes.sizeof(hdr)) != 0:
                prep_ok = False
                break
            slots.append((hdr, buf))

        if not prep_ok:
            for hdr, _ in slots:
                if hdr.dwFlags & WHDR_PREPARED:
                    lib.waveOutUnprepareHeader(handle, ctypes.byref(hdr), ctypes.sizeof(hdr))
            lib.waveOutClose(handle)
            k32.CloseHandle(evt)
            return False

        with self._fifo_cond:
            self._processor_fn = processor_fn
            self._fifo = bytearray()
            self._priming = True
            self._paused = False
            self._paused_at = 0.0
            self._flush_gen = 0
            self._running = True

        with self._lock:
            self._handle = handle
            self._event = evt
            self._device_id = chosen_dev
            self._slots = slots
            self._slot_in_use = [False] * self.NUM_SLOTS
            self._slot_bytes = slot_bytes
            self._in_slot_bytes = in_slot_bytes
            self._prebuffer_bytes = prebuffer_bytes
            self._max_fifo_bytes = max_fifo_bytes
            self._is_float = actual_float
            self._bits = actual_bits
            self._is_open = True

        t = threading.Thread(target=self._feeder_loop, daemon=True, name="WinMMFeeder")
        self._feeder_thread = t
        t.start()
        return True

    def write(self, pcm_bytes: bytes) -> bool:
        if not pcm_bytes:
            return True
        lib = _get_winmm()
        k32 = _get_kernel32()
        need_restart = False
        with self._fifo_cond:
            if self._paused and (time.monotonic() - self._paused_at) > 0.15:
                self._paused = False
                self._paused_at = 0.0
                need_restart = True
            while self._running and len(self._fifo) >= self._max_fifo_bytes:
                self._fifo_cond.wait(timeout=0.05)
            if not self._running:
                return False
            self._fifo.extend(pcm_bytes)
            self._fifo_cond.notify_all()
        if need_restart and lib:
            with self._lock:
                if self._is_open and self._handle.value:
                    lib.waveOutRestart(self._handle)
        evt = self._event
        if k32 and evt:
            k32.SetEvent(evt)
        return True

    def _feeder_loop(self):
        lib = _get_winmm()
        k32 = _get_kernel32()
        if not lib or not k32:
            return
        try:
            k32.SetThreadPriority(k32.GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL)
        except Exception:
            pass

        while True:
            with self._fifo_cond:
                if not self._running:
                    break
                if self._paused:
                    self._fifo_cond.wait(timeout=0.04)
                    continue

            # Step 1: Find a free hardware slot without blocking inside _fifo_cond.
            free_idx = -1
            all_free = True
            evt = None
            with self._lock:
                if not self._is_open or not self._handle.value:
                    break
                evt = self._event
                for i in range(len(self._slots)):
                    if self._slot_in_use[i]:
                        hdr, _ = self._slots[i]
                        if hdr.dwFlags & WHDR_DONE:
                            self._slot_in_use[i] = False
                    if self._slot_in_use[i]:
                        all_free = False
                    elif free_idx == -1:
                        free_idx = i

            if free_idx == -1:
                if evt:
                    k32.WaitForSingleObject(evt, 30)
                else:
                    time.sleep(0.01)
                continue

            # Step 2: Pop one fixed-size slot from FIFO (respecting 50ms startup prebuffer).
            chunk = None
            gen = 0
            with self._fifo_cond:
                if not self._running:
                    break
                if self._paused:
                    continue
                need = self._prebuffer_bytes if self._priming else self._in_slot_bytes
                if len(self._fifo) < need:
                    self._fifo_cond.wait(timeout=0.015)
                    if not self._running or self._paused:
                        continue
                    need = self._prebuffer_bytes if self._priming else self._in_slot_bytes
                    if len(self._fifo) < need:
                        if all_free and len(self._fifo) < self._in_slot_bytes:
                            self._priming = True
                        continue

                chunk = bytes(self._fifo[: self._in_slot_bytes])
                del self._fifo[: self._in_slot_bytes]
                self._priming = False
                gen = self._flush_gen
                self._fifo_cond.notify_all()

            # Step 3 & 4: Process DSP and submit buffer to WinMM slot.
            try:
                proc_fn = self._processor_fn
                out_bytes = proc_fn(chunk) if proc_fn else chunk

                with self._lock:
                    if not self._is_open or not self._handle.value or free_idx >= len(self._slots):
                        break
                    # Discard stale chunk if flush() ran while processing.
                    if gen != self._flush_gen:
                        continue
                    hdr, buf = self._slots[free_idx]
                    copy_len = min(len(out_bytes), self._slot_bytes)
                    if copy_len > 0:
                        ctypes.memmove(hdr.lpData, out_bytes, copy_len)
                    hdr.dwBufferLength = copy_len
                    hdr.dwFlags &= ~WHDR_DONE
                    wr_rc = lib.waveOutWrite(self._handle, ctypes.byref(hdr), ctypes.sizeof(hdr))
                    if wr_rc == 0:
                        self._slot_in_use[free_idx] = True
                    else:
                        print(f"[SpatialAudio] waveOutWrite failed rc={wr_rc}")
            except Exception as e:
                print(f"[SpatialAudio] Feeder warning: {e}")

    def pause(self):
        lib = _get_winmm()
        with self._fifo_cond:
            self._paused = True
            self._paused_at = time.monotonic()
            self._fifo_cond.notify_all()
        with self._lock:
            if lib and self._is_open and self._handle.value:
                lib.waveOutPause(self._handle)

    def resume(self):
        lib = _get_winmm()
        k32 = _get_kernel32()
        with self._fifo_cond:
            self._paused = False
            self._paused_at = 0.0
            self._fifo_cond.notify_all()
        with self._lock:
            if lib and self._is_open and self._handle.value:
                lib.waveOutRestart(self._handle)
            evt = self._event
        if k32 and evt:
            k32.SetEvent(evt)

    def flush(self):
        lib = _get_winmm()
        k32 = _get_kernel32()
        with self._fifo_cond:
            self._flush_gen += 1
            self._fifo.clear()
            self._priming = True
            self._paused = False
            self._paused_at = 0.0
            self._fifo_cond.notify_all()
        with self._lock:
            if lib and self._is_open and self._handle.value:
                lib.waveOutReset(self._handle)
                lib.waveOutRestart(self._handle)
                self._slot_in_use = [False] * len(self._slots)
            evt = self._event
        if k32 and evt:
            k32.SetEvent(evt)

    def close(self):
        lib = _get_winmm()
        k32 = _get_kernel32()
        with self._fifo_cond:
            self._running = False
            self._flush_gen += 1
            self._fifo.clear()
            self._fifo_cond.notify_all()

        evt = self._event
        if k32 and evt:
            k32.SetEvent(evt)

        t = self._feeder_thread
        if t and t.is_alive() and threading.current_thread() is not t:
            t.join(timeout=1.5)
        self._feeder_thread = None

        with self._lock:
            if lib and self._is_open and self._handle.value:
                try:
                    lib.waveOutReset(self._handle)
                    for hdr, _ in self._slots:
                        if hdr.dwFlags & WHDR_PREPARED:
                            lib.waveOutUnprepareHeader(self._handle, ctypes.byref(hdr), ctypes.sizeof(hdr))
                    lib.waveOutClose(self._handle)
                except Exception:
                    pass
            if k32 and self._event:
                try:
                    k32.CloseHandle(self._event)
                except Exception:
                    pass
            self._handle = ctypes.c_void_p()
            self._event = None
            self._slots = []
            self._slot_in_use = []
            self._is_open = False
            self._is_float = False
            self._bits = 16
