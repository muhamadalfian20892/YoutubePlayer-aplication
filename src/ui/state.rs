use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::audio::dsp::{DspParams, SpatialAudioProcessor};
use crate::audio::vlc::{AudioDeviceInfo, VlcEngine};
use crate::core::playlists::PlaylistManager;
use crate::core::settings::{AppSettings, TrackItem};
use crate::core::updater::UpdateCheckResult;
use crate::network::account::{PageResult, Rating};
use crate::network::lyrics::LyricsResult;
use crate::network::shorts::Short;
use crate::network::sponsorblock::SponsorSegment;
use crate::network::ytdlp::{AudioTrackOption, ChapterInfo, CommentItem};

/// Something the user does to a video with the signed-in YouTube account.
#[derive(Debug, Clone)]
pub enum AccountAction {
    Rate(Rating),
    SaveTo { id: String, title: String },
    RemoveFrom { id: String },
    Subscribe(bool),
}

pub enum UiEvent {
    VlcReady(Result<VlcEngine, String>),
    SearchDone {
        items: Vec<TrackItem>,
        continuation: Option<String>,
        append: bool,
    },
    SearchError(String),
    RelatedDone(String, Vec<TrackItem>),
    DiscoveryDone(Vec<TrackItem>),
    DiscoveryChartCountries(Vec<(String, String)>),
    DiscoveryChartsFailed,
    DiscoveryReleasesFailed,
    RadarDone(Vec<TrackItem>),
    StreamResolved {
        request_id: u64,
        track: TrackItem,
        stream_url: String,
        video_audio_url: Option<String>,
        chapters: Vec<ChapterInfo>,
        audio_tracks: Vec<AudioTrackOption>,
        active_audio_track_id: String,
        user_agent: String,
        video_mode: bool,
    },
    StreamError { request_id: u64, message: String },
    /// The video can only be opened with the signed-in account, which takes longer.
    StreamNeedsAccount { request_id: u64 },
    SponsorSegments(String, Vec<SponsorSegment>),
    LyricsDone(Result<LyricsResult, String>),
    LyricsCandidatesDone(Result<Vec<LyricsResult>, String>),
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
    SuggestionsDone(Vec<String>),
    ChannelDone {
        items: Vec<TrackItem>,
        continuation: Option<String>,
        append: bool,
    },
    UpdateDownloadProgress(u8),
    UpdateDownloadDone(Result<PathBuf, String>),
    /// The code to approve, or `None` when the separate sign-in window opens instead.
    AccountSignInStep(Option<String>),
    AccountOpenBrowser(String),
    /// The name of the account that was signed in.
    AccountSignIn(Result<String, String>),
    AccountPage {
        request_id: u64,
        append: bool,
        result: PageResult,
    },
    AccountActionDone {
        track: TrackItem,
        action: AccountAction,
        result: Result<(), String>,
    },
    /// The videos of a playlist or channel that the user wants to hear completely.
    AccountPlayAll(Result<Vec<TrackItem>, String>),
    /// A Short that can start right away, or why there is none.
    ShortReady {
        generation: u64,
        result: Result<Short, String>,
    },
    AccountSaveTargets {
        track: TrackItem,
        result: Result<Vec<(String, String)>, String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadState {
    Queued,
    Running,
    Finished,
    Error,
}

#[derive(Debug, Clone)]
pub struct DownloadTask {
    pub id: usize,
    pub url: String,
    pub title: String,
    pub video_mode: bool,
    pub format: String,
    pub status: String,
    pub state: DownloadState,
    pub last_milestone: u8,
}

impl DownloadTask {
    pub fn display_row(&self) -> String {
        let label = if self.title.trim().is_empty() {
            self.url.as_str()
        } else {
            self.title.as_str()
        };
        let kind = if self.video_mode {
            "Video (MP4)".to_string()
        } else {
            format!("Audio ({})", self.format.to_ascii_uppercase())
        };
        format!("{} | {} | {}", label, kind, self.status)
    }
}

/// Extracts the highest newly crossed NVDA milestone (25, 50, 75, 100) from a humanized progress line.
pub fn extract_download_milestone(status: &str, last_milestone: u8) -> Option<u8> {
    let pct_idx = status.find('%')?;
    let prefix = &status[..pct_idx];
    let num_start = prefix
        .rfind(|c: char| !c.is_ascii_digit() && c != '.')
        .map(|i| i + 1)
        .unwrap_or(0);
    let pct: f32 = prefix[num_start..].trim().parse().ok()?;
    let mut crossed = None;
    for milestone in [25u8, 50, 75, 100] {
        if pct >= milestone as f32 && milestone > last_milestone {
            crossed = Some(milestone);
        }
    }
    crossed
}

pub struct AppState {
    pub settings: AppSettings,
    pub playlists: PlaylistManager,
    pub dsp: Arc<SpatialAudioProcessor>,
    pub vlc: Option<VlcEngine>,
    pub vlc_error: Option<String>,
    pub audio_devices: Vec<AudioDeviceInfo>,

    pub current_track: Option<TrackItem>,
    /// The current track was started from the Shorts panel, which decides what happens at its end.
    pub is_short: bool,
    pub current_stream_url: Option<String>,
    pub active_stream_raw_url: Option<String>,
    pub active_stream_source_label: String,
    pub current_stream_user_agent: String,
    pub audio_tracks: Vec<AudioTrackOption>,
    pub active_audio_track_id: String,
    pub is_track_ended: bool,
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
    pub streamguard_last_retry: Option<(Instant, i64)>,
    pub pending_stream_resume_ms: Option<i64>,
    pub stream_progress_at: Option<Instant>,
    pub video_resume_target: Option<(i64, Option<Instant>)>,
    pub current_video_audio_url: Option<String>,
    pub last_clipboard_url: String,

    pub search_results: Vec<TrackItem>,
    pub search_continuation: Option<String>,
    pub search_suggestions: Vec<String>,
    pub channel_active_id: Option<String>,
    pub channel_continuation: Option<String>,
    pub active_playlist_name: Option<String>,
    pub related_videos: Vec<TrackItem>,
    pub related_loading: bool,
    pub radio_waiting_for_related: bool,
    pub discovery_items: Vec<TrackItem>,
    pub radar_items: Vec<TrackItem>,
    pub current_lyrics: Option<LyricsResult>,
    pub downloads: Vec<DownloadTask>,
    pub download_cancel: Arc<AtomicBool>,
    pub next_download_id: usize,
    pub tray_active: bool,
}

impl AppState {
    pub fn new(settings: AppSettings) -> Self {
        let dsp = SpatialAudioProcessor::new(crate::core::constants::DSP_SAMPLE_RATE);
        let mut st = Self {
            settings,
            playlists: PlaylistManager::load_default(),
            dsp,
            vlc: None,
            vlc_error: None,
            audio_devices: Vec::new(),
            current_track: None,
            is_short: false,
            current_stream_url: None,
            active_stream_raw_url: None,
            active_stream_source_label: String::new(),
            current_stream_user_agent: String::new(),
            audio_tracks: Vec::new(),
            active_audio_track_id: String::new(),
            is_track_ended: false,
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
            streamguard_last_retry: None,
            pending_stream_resume_ms: None,
            stream_progress_at: None,
            video_resume_target: None,
            current_video_audio_url: None,
            last_clipboard_url: String::new(),
            search_results: Vec::new(),
            search_continuation: None,
            search_suggestions: Vec::new(),
            channel_active_id: None,
            channel_continuation: None,
            active_playlist_name: None,
            related_videos: Vec::new(),
            related_loading: false,
            radio_waiting_for_related: false,
            discovery_items: Vec::new(),
            radar_items: Vec::new(),
            current_lyrics: None,
            downloads: Vec::new(),
            download_cancel: Arc::new(AtomicBool::new(false)),
            next_download_id: 1,
            tray_active: false,
        };
        st.sync_dsp_from_settings();
        st
    }

    /// Forgets everything about the previous track before a new one is opened.
    pub fn begin_track(&mut self, track: &TrackItem, video_mode: bool, resume_ms: Option<i64>) {
        self.current_track = Some(track.clone());
        self.is_short = false;
        self.is_track_ended = false;
        self.active_stream_raw_url = None;
        self.chapters.clear();
        self.related_videos.clear();
        self.related_loading = false;
        self.radio_waiting_for_related = false;
        self.sponsor_segments.clear();
        self.audio_tracks.clear();
        self.active_audio_track_id.clear();
        self.current_stream_user_agent.clear();
        self.loop_a_ms = None;
        self.loop_b_ms = None;
        self.streamguard_retries = 0;
        self.streamguard_last_retry = None;
        self.pending_stream_resume_ms = resume_ms;
        self.stream_progress_at = video_mode.then(Instant::now);
        self.video_resume_target = None;
        self.current_video_audio_url = None;
        self.current_stream_url = None;
        self.last_known_pos_ms = resume_ms.unwrap_or(0);
        self.last_known_len_ms = 0;
    }

    /// A live broadcast has no total length, and LibVLC only reports how much of it can be replayed.
    pub fn is_live(&self) -> bool {
        self.current_track.as_ref().is_some_and(|track| track.duration == 0)
            && self.current_stream_url.as_deref().is_some_and(|url| url.contains("m3u8"))
    }

    pub fn dsp_params(&self) -> DspParams {
        let mut eq_bands = [0.0f32; 10];
        for (dst, &src) in eq_bands
            .iter_mut()
            .zip(self.settings.equalizer_bands.iter())
        {
            *dst = src;
        }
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
            eq_enabled: self.settings.equalizer_enabled,
            eq_preamp: self.settings.equalizer_preamp,
            eq_bands,
        }
    }

    pub fn sync_dsp_from_settings(&mut self) {
        let params = self.dsp_params();
        self.dsp.configure(params);
        if let Some(vlc) = &self.vlc {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_milestone_advances_at_25_50_75_100() {
        assert_eq!(extract_download_milestone("Downloading, 12.4% complete", 0), None);
        assert_eq!(extract_download_milestone("Downloading, 25.0% complete", 0), Some(25));
        assert_eq!(extract_download_milestone("Downloading, 49.9% complete", 25), None);
        assert_eq!(extract_download_milestone("Downloading, 78.2% complete", 25), Some(75));
        assert_eq!(extract_download_milestone("Downloading, 100.0% complete", 75), Some(100));
        assert_eq!(extract_download_milestone("Downloading, 100.0% complete", 100), None);
        assert_eq!(extract_download_milestone("Converting audio format, please wait.", 50), None);
    }

    #[test]
    fn download_task_display_row_formats_audio_and_video() {
        let audio = DownloadTask {
            id: 1,
            url: "https://www.youtube.com/watch?v=abc12345678".to_string(),
            title: "Sample Song".to_string(),
            video_mode: false,
            format: "mp3".to_string(),
            status: "Queued".to_string(),
            state: DownloadState::Queued,
            last_milestone: 0,
        };
        assert_eq!(audio.display_row(), "Sample Song | Audio (MP3) | Queued");

        let video = DownloadTask {
            id: 2,
            url: "https://www.youtube.com/watch?v=xyz12345678".to_string(),
            title: String::new(),
            video_mode: true,
            format: "mp4".to_string(),
            status: "Downloading, 50.0% complete".to_string(),
            state: DownloadState::Running,
            last_milestone: 50,
        };
        assert_eq!(
            video.display_row(),
            "https://www.youtube.com/watch?v=xyz12345678 | Video (MP4) | Downloading, 50.0% complete"
        );
    }

    #[test]
    fn dsp_params_maps_equalizer_settings() {
        let mut settings = AppSettings::default();
        settings.equalizer_enabled = true;
        settings.equalizer_preamp = 135;
        settings.equalizer_bands = vec![4.0, 2.5, -1.0, 0.0, 1.5, 3.0, -2.0, 0.5, 5.0, -3.5];

        let st = AppState::new(settings);
        let p = st.dsp_params();
        assert!(p.eq_enabled);
        assert_eq!(p.eq_preamp, 135);
        assert_eq!(
            p.eq_bands,
            [4.0, 2.5, -1.0, 0.0, 1.5, 3.0, -2.0, 0.5, 5.0, -3.5]
        );
    }
}
