use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::audio::dsp::{DspParams, SpatialAudioProcessor};
use crate::audio::vlc::{AudioDeviceInfo, VlcEngine};
use crate::core::playlists::PlaylistManager;
use crate::core::settings::{AppSettings, TrackItem};
use crate::core::updater::UpdateCheckResult;
use crate::network::lyrics::LyricsResult;
use crate::network::sponsorblock::SponsorSegment;
use crate::network::ytdlp::{ChapterInfo, CommentItem};

pub enum UiEvent {
    VlcReady(Result<VlcEngine, String>),
    SearchDone {
        items: Vec<TrackItem>,
        continuation: Option<String>,
        append: bool,
    },
    SearchError(String),
    RelatedDone(Vec<TrackItem>),
    DiscoveryDone(Vec<TrackItem>),
    RadarDone(Vec<TrackItem>),
    StreamResolved {
        track: TrackItem,
        stream_url: String,
        chapters: Vec<ChapterInfo>,
        video_mode: bool,
    },
    StreamError(String),
    SponsorSegments(Vec<SponsorSegment>),
    LyricsDone(Result<LyricsResult, String>),
    CommentsDone(Result<Vec<CommentItem>, String>),
    DownloadProgress {
        id: usize,
        status: String,
    },
    DownloadFinished {
        id: usize,
        ok: bool,
        message: String,
    },
    YtDlpUpdateDone(Result<String, String>),
    UpdateChecked {
        result: UpdateCheckResult,
        silent: bool,
    },
}

#[derive(Debug, Clone)]
pub struct DownloadTask {
    pub id: usize,
    pub url: String,
    pub format: String,
    pub status: String,
}

pub struct AppState {
    pub settings: AppSettings,
    pub playlists: PlaylistManager,
    pub dsp: Arc<SpatialAudioProcessor>,
    pub nvda_ducking_flag: Arc<AtomicBool>,
    pub vlc: Option<VlcEngine>,
    pub vlc_error: Option<String>,
    pub audio_devices: Vec<AudioDeviceInfo>,

    pub current_track: Option<TrackItem>,
    pub current_stream_url: Option<String>,
    pub is_local_track: bool,
    pub queue: VecDeque<TrackItem>,
    pub radio_mode: bool,
    pub chapters: Vec<ChapterInfo>,
    pub sponsor_segments: Vec<SponsorSegment>,

    pub loop_a_ms: Option<i64>,
    pub loop_b_ms: Option<i64>,
    pub sleep_deadline: Option<Instant>,
    pub sleep_end_of_track: bool,
    pub sleep_base_volume: i32,

    // StreamGuard watchdog tracking
    pub last_known_pos_ms: i64,
    pub last_known_len_ms: i64,
    pub streamguard_retries: u8,
    pub last_clipboard_url: String,

    pub search_results: Vec<TrackItem>,
    pub search_continuation: Option<String>,
    pub related_videos: Vec<TrackItem>,
    pub discovery_items: Vec<TrackItem>,
    pub radar_items: Vec<TrackItem>,
    pub current_lyrics: Option<LyricsResult>,
    pub downloads: Vec<DownloadTask>,
    pub next_download_id: usize,
    pub tray_active: bool,
}

impl AppState {
    pub fn new(settings: AppSettings) -> Self {
        let dsp = SpatialAudioProcessor::new(crate::core::constants::DSP_SAMPLE_RATE);
        let nvda_ducking_flag = Arc::new(AtomicBool::new(settings.nvda_ducking_enabled));
        let mut st = Self {
            settings,
            playlists: PlaylistManager::load_default(),
            dsp,
            nvda_ducking_flag,
            vlc: None,
            vlc_error: None,
            audio_devices: Vec::new(),
            current_track: None,
            current_stream_url: None,
            is_local_track: false,
            queue: VecDeque::new(),
            radio_mode: false,
            chapters: Vec::new(),
            sponsor_segments: Vec::new(),
            loop_a_ms: None,
            loop_b_ms: None,
            sleep_deadline: None,
            sleep_end_of_track: false,
            sleep_base_volume: 100,
            last_known_pos_ms: 0,
            last_known_len_ms: 0,
            streamguard_retries: 0,
            last_clipboard_url: String::new(),
            search_results: Vec::new(),
            search_continuation: None,
            related_videos: Vec::new(),
            discovery_items: Vec::new(),
            radar_items: Vec::new(),
            current_lyrics: None,
            downloads: Vec::new(),
            next_download_id: 1,
            tray_active: false,
        };
        st.sync_dsp_from_settings();
        st
    }

    pub fn dsp_params(&self) -> DspParams {
        DspParams {
            spatial_enabled: self.settings.spatial_audio_enabled,
            width: self.settings.spatial_audio_width,
            room_size: self.settings.spatial_audio_room_size,
            depth: self.settings.spatial_audio_depth,
            mono_enabled: self.settings.mono_audio,
            normalization_enabled: self.settings.audio_normalization,
            volume_percent: self.settings.volume,
            bass_boost: self.settings.bass_boost,
            vocal_clarity: self.settings.vocal_clarity_enabled,
            night_mode: self.settings.night_mode_enabled,
            duck_factor: 1.0,
        }
    }

    pub fn sync_dsp_from_settings(&mut self) {
        self.nvda_ducking_flag
            .store(self.settings.nvda_ducking_enabled, Ordering::Relaxed);
        let params = self.dsp_params();
        self.dsp.configure(params);
        if let Some(vlc) = &self.vlc {
            vlc.configure_dsp(params);
            vlc.set_volume(self.settings.volume);
            vlc.set_rate(self.settings.playback_rate);
            vlc.apply_equalizer(
                self.settings.equalizer_enabled,
                self.settings.equalizer_preamp,
                &self.settings.equalizer_bands,
            );
        }
    }
}

pub type SharedState = Arc<Mutex<AppState>>;
