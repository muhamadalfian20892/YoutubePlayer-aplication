use std::collections::HashMap;
use std::io::Read;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use regex::Regex;
use reqwest::blocking::Client;
use serde_json::{json, Value};

use crate::core::settings::TrackItem;
use crate::core::utils::{get_youtube_video_id, parse_duration_str};
use crate::network::{account, player_script, stream_proxy, tv_account};

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const SAFARI_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const IOS_UA: &str = "com.google.ios.youtube/21.02.3 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)";
const ANDROID_UA: &str = "com.google.android.youtube/21.02.35 (Linux; U; Android 11) gzip";
const VISITOR_DATA_TTL: Duration = Duration::from_secs(30 * 60);
/// A session that YouTube is known to serve complete streams to is worth keeping much longer.
const VERIFIED_VISITOR_DATA_TTL: Duration = Duration::from_secs(12 * 60 * 60);
/// YouTube only serves the first minute or so to some sessions, so try a few before giving up.
const MAX_VISITOR_ROTATIONS: u8 = 5;
/// YouTube sends playlists in pages of 100 and allows at most 5,000 videos in one.
const MAX_PLAYLIST_PAGES: usize = 50;

static SHARED_CLIENT: OnceLock<Client> = OnceLock::new();
static FAST_PLAYER_CLIENT: OnceLock<Client> = OnceLock::new();
static VISITOR_DATA_CACHE: OnceLock<Mutex<Option<VisitorSession>>> = OnceLock::new();

struct VisitorSession {
    data: String,
    fetched_at: Instant,
    verified: bool,
}

impl VisitorSession {
    fn is_fresh(&self) -> bool {
        let ttl = if self.verified { VERIFIED_VISITOR_DATA_TTL } else { VISITOR_DATA_TTL };
        self.fetched_at.elapsed() < ttl
    }
}

fn http_client() -> Result<&'static Client, String> {
    if let Some(c) = SHARED_CLIENT.get() {
        return Ok(c);
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(UA)
        .build()
        .map_err(|e| e.to_string())?;
    let _ = SHARED_CLIENT.set(client);
    Ok(SHARED_CLIENT.get().expect("client initialized"))
}

fn fast_player_client() -> Result<&'static Client, String> {
    if let Some(c) = FAST_PLAYER_CLIENT.get() {
        return Ok(c);
    }
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(8))
        .pool_idle_timeout(Duration::from_secs(4 * 60))
        .build()
        .map_err(|e| e.to_string())?;
    let _ = FAST_PLAYER_CLIENT.set(client);
    Ok(FAST_PLAYER_CLIENT.get().expect("player client initialized"))
}

/// What YouTube says about an audio track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioKind {
    Original,
    Dubbed,
    AutoDubbed,
    /// Other recordings of the same video, such as audio descriptions.
    Other,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrackOption {
    pub id: String,
    pub display_name: String,
    pub lang_code: String,
    pub kind: AudioKind,
    /// The original audio. YouTube's own default can be a dub instead.
    pub is_default: bool,
    pub url: String,
    pub content_length: Option<u64>,
    pub mime_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastAudioStream {
    pub stream_url: String,
    pub title: String,
    pub uploader: String,
    pub duration_secs: u64,
    pub content_length: Option<u64>,
    pub mime_type: String,
    pub user_agent: String,
    pub audio_tracks: Vec<AudioTrackOption>,
    pub active_audio_track_id: String,
}

fn visitor_data_cache() -> &'static Mutex<Option<VisitorSession>> {
    VISITOR_DATA_CACHE.get_or_init(|| Mutex::new(None))
}

fn post_json_with_retry(
    client: &Client,
    url: &str,
    headers: &[(&str, &str)],
    payload: &Value,
    context: &str,
) -> Result<Value, String> {
    let mut last_err = String::new();
    for attempt in 0..2 {
        let mut req = client.post(url);
        for &(k, v) in headers {
            req = req.header(k, v);
        }
        match req.json(payload).send() {
            Ok(resp) => match resp.error_for_status() {
                Ok(ok_resp) => match ok_resp.bytes() {
                    Ok(bytes) if !bytes.is_empty() => match serde_json::from_slice::<Value>(&bytes) {
                        Ok(val) => return Ok(val),
                        Err(e) => {
                            last_err = format!("Invalid {} response: {}", context, e);
                        }
                    },
                    Ok(_) => {
                        last_err = format!("Invalid {} response: empty body", context);
                    }
                    Err(e) => {
                        last_err = format!("Invalid {} response: {}", context, e);
                    }
                },
                Err(e) => {
                    let retryable = e
                        .status()
                        .map(|s| s.is_server_error() || s.as_u16() == 429)
                        .unwrap_or(true);
                    last_err = format!("{} HTTP error: {}", context, e);
                    if !retryable {
                        return Err(last_err);
                    }
                }
            },
            Err(e) => {
                last_err = format!("{} request failed: {}", context, e);
            }
        }
        if attempt == 0 {
            std::thread::sleep(Duration::from_millis(120));
        }
    }
    Err(last_err)
}

fn fetch_visitor_data_fresh(client: &Client) -> Result<String, String> {
    let payload = json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20250201.00.00",
                "hl": "en",
                "gl": "US"
            }
        }
    });
    let val = post_json_with_retry(
        client,
        "https://www.youtube.com/youtubei/v1/visitor_id?prettyPrint=false",
        &[("User-Agent", UA), ("Accept-Language", "en-US,en;q=0.9")],
        &payload,
        "visitor_id",
    )?;
    let vd = val
        .pointer("/responseContext/visitorData")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing visitorData in InnerTube response".to_string())?
        .to_string();
    if let Ok(mut guard) = visitor_data_cache().lock() {
        *guard = Some(VisitorSession {
            data: vd.clone(),
            fetched_at: Instant::now(),
            verified: false,
        });
    }
    Ok(vd)
}

fn cached_visitor_data() -> Option<String> {
    let guard = visitor_data_cache().lock().ok()?;
    guard.as_ref().filter(|session| session.is_fresh()).map(|session| session.data.clone())
}

fn get_visitor_data(client: &Client) -> Result<String, String> {
    match cached_visitor_data() {
        Some(vd) => Ok(vd),
        None => fetch_visitor_data_fresh(client),
    }
}

/// Replaces a session YouTube rejected, unless another request already replaced it.
fn replace_visitor_data(client: &Client, rejected: &str) -> Result<String, String> {
    match cached_visitor_data() {
        Some(vd) if vd != rejected => Ok(vd),
        _ => fetch_visitor_data_fresh(client),
    }
}

fn mark_visitor_verified(visitor_data: &str) {
    if let Ok(mut guard) = visitor_data_cache().lock() {
        if let Some(session) = guard.as_mut().filter(|session| session.data == visitor_data) {
            session.verified = true;
        }
    }
}

/// Opens the InnerTube connection and session ahead of the first playback.
pub fn prewarm_session() {
    if let Ok(client) = fast_player_client() {
        let _ = get_visitor_data(client);
    }
}

fn extract_query_u64(url: &str, key: &str) -> Option<u64> {
    let (_, query) = url.split_once('?')?;
    for part in query.split('&') {
        if let Some((k, v)) = part.split_once('=') {
            if k == key {
                return v.parse::<u64>().ok();
            }
        }
    }
    None
}

fn extract_expire_timestamp(url: &str) -> Option<u64> {
    let no_frag = url.split('#').next().unwrap_or(url);
    if let Some(ts) = extract_query_u64(no_frag, "expire") {
        return Some(ts);
    }
    if let Some(idx) = no_frag.find("/expire/") {
        let rest = &no_frag[idx + 8..];
        let digits = rest.split(['/', '?', '&']).next().unwrap_or("");
        if let Ok(ts) = digits.parse::<u64>() {
            return Some(ts);
        }
    }
    None
}

fn url_expires_within_secs_at(url: &str, threshold_secs: u64, now_secs: u64) -> bool {
    match extract_expire_timestamp(url) {
        Some(expire_ts) => expire_ts <= now_secs.saturating_add(threshold_secs),
        None => false,
    }
}

/// Returns `true` when a YouTube stream URL contains an `expire=<unix_ts>` (or `/expire/<unix_ts>`)
/// timestamp that is already expired or expires within `threshold_secs`.
pub fn url_expires_within_secs(url: &str, threshold_secs: u64) -> bool {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    url_expires_within_secs_at(url, threshold_secs, now_secs)
}

fn extract_lang_code_from_track_id(track_id: &str) -> String {
    let trimmed = track_id.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        return String::new();
    }
    let code = trimmed.split('.').next().unwrap_or("").trim();
    code.to_ascii_lowercase()
}

/// Reads the kind of a track from its address, or else from its ID and name.
fn audio_kind(id: &str, url: &str, name: &str) -> AudioKind {
    let url = url.to_ascii_lowercase();
    // The tags look like `acont=dubbed-auto:lang=en-US`, usually with encoded separators.
    let content = url.split_once("acont").map(|(_, rest)| {
        let value = rest.strip_prefix("%3d").or_else(|| rest.strip_prefix("%253d")).or_else(|| rest.strip_prefix('='));
        value.unwrap_or("").split(|c: char| !c.is_ascii_alphanumeric() && c != '-').next().unwrap_or("")
    });
    match content {
        Some("original") => return AudioKind::Original,
        Some("dubbed") => return AudioKind::Dubbed,
        Some("dubbed-auto") => return AudioKind::AutoDubbed,
        Some(other) if !other.is_empty() => return AudioKind::Other,
        _ => {}
    }
    match id.rsplit_once('.').map(|(_, number)| number) {
        Some("4") => return AudioKind::Original,
        Some("3") => return AudioKind::Dubbed,
        Some("10") => return AudioKind::AutoDubbed,
        _ => {}
    }
    let name = name.to_ascii_lowercase();
    if name.contains("descriptive") {
        AudioKind::Other
    } else if name.contains("original") {
        AudioKind::Original
    } else {
        AudioKind::Unknown
    }
}

/// Marks the original audio as the default track and puts it first. For listeners with another
/// language, YouTube often marks an automatic dub as the default.
fn prefer_original_track(tracks: &mut [AudioTrackOption]) {
    tracks.sort_by_cached_key(|t| (t.display_name.to_ascii_lowercase(), t.id.clone()));
    let original = tracks
        .iter()
        .enumerate()
        .min_by_key(|(_, t)| match (t.kind, t.is_default) {
            (AudioKind::Original, _) => 0,
            (AudioKind::Unknown, true) => 1,
            (AudioKind::Unknown, false) => 2,
            (_, true) => 3,
            (_, false) => 4,
        })
        .map(|(idx, _)| idx);
    for (idx, track) in tracks.iter_mut().enumerate() {
        track.is_default = Some(idx) == original;
    }
    tracks.sort_by_key(|t| !t.is_default);
}

fn has_original_track(tracks: &[AudioTrackOption]) -> bool {
    tracks.iter().any(|t| t.is_default && matches!(t.kind, AudioKind::Original | AudioKind::Unknown))
}

/// The track in the preferred language, or the original audio.
pub fn select_audio_track<'a>(
    tracks: &'a [AudioTrackOption],
    preferred_lang: &str,
) -> Option<&'a AudioTrackOption> {
    if tracks.is_empty() {
        return None;
    }
    let pref = preferred_lang.trim().to_ascii_lowercase();
    if !pref.is_empty() && pref != "default" && pref != "original" {
        let pref_primary = pref.split(['-', '_']).next().unwrap_or(&pref);
        let best_match = tracks
            .iter()
            .filter_map(|t| {
                let lang_low = t.lang_code.to_ascii_lowercase();
                let name_low = t.display_name.to_ascii_lowercase();
                let lang_primary = lang_low.split(['-', '_']).next().unwrap_or(&lang_low);
                let tier: u8 = if !lang_low.is_empty() && lang_low == pref {
                    3
                } else if !lang_primary.is_empty() && lang_primary == pref_primary {
                    2
                } else if pref.len() > 3 && name_low.contains(&pref) {
                    // A short code would also be found inside other names, like "es" in "Japanese".
                    1
                } else {
                    0
                };
                if tier == 0 {
                    None
                } else {
                    let quality: u8 = match t.kind {
                        AudioKind::Original => 4,
                        AudioKind::Unknown => 3,
                        AudioKind::Dubbed => 2,
                        AudioKind::AutoDubbed => 1,
                        AudioKind::Other => 0,
                    };
                    Some(((tier, quality, t.is_default), t))
                }
            })
            .max_by_key(|(score, _)| *score)
            .map(|(_, t)| t);
        if let Some(matched) = best_match {
            return Some(matched);
        }
    }
    tracks.iter().find(|t| t.is_default).or_else(|| tracks.first())
}

/// Parses an InnerTube `/youtubei/v1/player` JSON payload and extracts all distinct
/// direct (non-ciphered) audio tracks plus the best active stream for `preferred_lang`.
/// Prefers `audio/mp4` (`itag=140`/`139`) over `audio/webm` per track so LibVLC starts without EOF seeks.
pub fn parse_player_audio_stream_with_lang(
    val: &Value,
    prefer_high_bitrate: bool,
    preferred_lang: &str,
) -> Option<FastAudioStream> {
    if let Some(status) = val
        .pointer("/playabilityStatus/status")
        .and_then(|v| v.as_str())
    {
        if !status.eq_ignore_ascii_case("OK") {
            return None;
        }
    }

    let formats = val
        .pointer("/streamingData/adaptiveFormats")
        .and_then(|v| v.as_array())?;

    #[derive(Clone)]
    struct Candidate<'a> {
        url: &'a str,
        bitrate: u64,
        container_rank: u8,
        track_id: String,
        display_name: String,
        lang_code: String,
        is_default_audio: bool,
        content_length: Option<u64>,
        mime_type: String,
    }

    let mut grouped: HashMap<String, Vec<Candidate<'_>>> = HashMap::new();
    for fmt in formats {
        // Skip ciphered entries that require JS signature decryption.
        if fmt.get("signatureCipher").is_some() || fmt.get("cipher").is_some() {
            continue;
        }
        let Some(url) = fmt.get("url").and_then(|v| v.as_str()) else {
            continue;
        };
        if !url.starts_with("http://") && !url.starts_with("https://") {
            continue;
        }
        let Some(mime) = fmt.get("mimeType").and_then(|v| v.as_str()) else {
            continue;
        };
        let base_mime = mime
            .split(';')
            .next()
            .unwrap_or(mime)
            .trim()
            .to_ascii_lowercase();
        if !base_mime.starts_with("audio/") {
            continue;
        }
        let container_rank = if base_mime == "audio/mp4" {
            2
        } else if base_mime == "audio/webm" {
            1
        } else {
            0
        };

        let audio_track = fmt.get("audioTrack");
        let (track_id, display_name, lang_code, is_default_audio) = if let Some(at) = audio_track {
            let id = at
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("default")
                .to_string();
            let lang = extract_lang_code_from_track_id(&id);
            let name = at
                .get("displayName")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    if !lang.is_empty() {
                        lang.clone()
                    } else {
                        "Original".to_string()
                    }
                });
            let is_def = at
                .get("audioIsDefault")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            (id, name, lang, is_def)
        } else {
            (
                "default".to_string(),
                "Original".to_string(),
                String::new(),
                true,
            )
        };

        let bitrate = fmt
            .get("averageBitrate")
            .or_else(|| fmt.get("bitrate"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let content_length = fmt
            .get("contentLength")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
            })
            .or_else(|| extract_query_u64(url, "clen"));

        grouped.entry(track_id.clone()).or_default().push(Candidate {
            url,
            bitrate,
            container_rank,
            track_id,
            display_name,
            lang_code,
            is_default_audio,
            content_length,
            mime_type: base_mime,
        });
    }

    if grouped.is_empty() {
        return None;
    }

    let mut audio_tracks: Vec<AudioTrackOption> = Vec::with_capacity(grouped.len());
    for (_, group) in grouped {
        let best = if prefer_high_bitrate {
            group
                .into_iter()
                .max_by_key(|c| (c.container_rank, c.bitrate))?
        } else {
            let low_tier: Vec<Candidate<'_>> = group
                .iter()
                .filter(|c| c.bitrate > 0 && c.bitrate <= 96_000)
                .cloned()
                .collect();
            if !low_tier.is_empty() {
                low_tier
                    .into_iter()
                    .max_by_key(|c| (c.container_rank, c.bitrate))?
            } else {
                group
                    .into_iter()
                    .min_by_key(|c| (2u8.saturating_sub(c.container_rank), c.bitrate))?
            }
        };
        audio_tracks.push(AudioTrackOption {
            kind: audio_kind(&best.track_id, best.url, &best.display_name),
            id: best.track_id,
            display_name: best.display_name,
            lang_code: best.lang_code,
            is_default: best.is_default_audio,
            url: best.url.to_string(),
            content_length: best.content_length,
            mime_type: best.mime_type,
        });
    }

    prefer_original_track(&mut audio_tracks);

    let chosen = select_audio_track(&audio_tracks, preferred_lang)?.clone();

    let details = val.get("videoDetails");
    let title = details
        .and_then(|d| d.get("title"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown Title")
        .to_string();
    let uploader = details
        .and_then(|d| d.get("author"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown Artist")
        .to_string();
    let duration_secs = details
        .and_then(|d| d.get("lengthSeconds"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .unwrap_or(0);

    Some(FastAudioStream {
        stream_url: chosen.url,
        title,
        uploader,
        duration_secs,
        content_length: chosen.content_length,
        mime_type: chosen.mime_type,
        user_agent: String::new(),
        active_audio_track_id: chosen.id,
        audio_tracks,
    })
}

/// Live broadcasts are cut into short segments. Their direct URLs only return the newest few seconds.
fn is_segmented_stream(val: &Value) -> bool {
    val.pointer("/videoDetails/isLive").and_then(Value::as_bool) == Some(true)
        || val
            .pointer("/streamingData/adaptiveFormats")
            .and_then(Value::as_array)
            .is_some_and(|formats| formats.iter().any(|f| f.get("targetDurationSec").is_some()))
}

/// Reads the HLS manifest that keeps a live broadcast playing. It has no content length, so it is
/// never sent through the local Range proxy.
fn parse_live_stream(val: &Value) -> Option<FastAudioStream> {
    if val.pointer("/playabilityStatus/status").and_then(Value::as_str) != Some("OK") {
        return None;
    }
    let manifest = val
        .pointer("/streamingData/hlsManifestUrl")
        .and_then(Value::as_str)
        .filter(|url| url.starts_with("http"))?;
    let detail = |key: &str| {
        val.get("videoDetails")
            .and_then(|d| d.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let is_live = val.pointer("/videoDetails/isLive").and_then(Value::as_bool) == Some(true);
    Some(FastAudioStream {
        stream_url: manifest.to_string(),
        title: detail("title").unwrap_or("Unknown Title").to_string(),
        uploader: detail("author").unwrap_or("Unknown Artist").to_string(),
        // A running broadcast has no end that playback could stop short of.
        duration_secs: if is_live {
            0
        } else {
            detail("lengthSeconds").and_then(|s| s.parse().ok()).unwrap_or(0)
        },
        content_length: None,
        mime_type: "application/vnd.apple.mpegurl".to_string(),
        user_agent: String::new(),
        audio_tracks: Vec::new(),
        active_audio_track_id: String::new(),
    })
}

/// Plays only the audio of a live broadcast when its manifest lists that separately.
fn apply_live_audio_tracks(
    stream: &mut FastAudioStream,
    tracks: Vec<AudioTrackOption>,
    preferred_lang: &str,
) {
    if let Some(chosen) = select_audio_track(&tracks, preferred_lang).cloned() {
        stream.stream_url = chosen.url;
        stream.active_audio_track_id = chosen.id;
        stream.audio_tracks = tracks;
    }
}

/// Parses an InnerTube `/youtubei/v1/player` JSON payload using the default audio track.
pub fn parse_player_audio_stream(val: &Value, prefer_high_bitrate: bool) -> Option<FastAudioStream> {
    parse_player_audio_stream_with_lang(val, prefer_high_bitrate, "")
}

fn parse_hls_attr_list(rest: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && bytes[i] != b',' {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            break;
        }
        let key = rest[key_start..i].trim().to_ascii_uppercase();
        i += 1; // skip '='
        let val = if i < bytes.len() && bytes[i] == b'"' {
            i += 1; // skip opening quote
            let val_start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let v = rest[val_start..i].to_string();
            if i < bytes.len() && bytes[i] == b'"' {
                i += 1;
            }
            v
        } else {
            let val_start = i;
            while i < bytes.len() && bytes[i] != b',' {
                i += 1;
            }
            rest[val_start..i].trim().to_string()
        };
        if !key.is_empty() {
            attrs.push((key, val));
        }
    }
    attrs
}

fn hls_audio_quality_rank(group_id: &str, uri: &str) -> u32 {
    if let Ok(n) = group_id.trim().parse::<u32>() {
        return n;
    }
    if uri.contains("/itag/234/") || uri.contains("itag=234") {
        234
    } else if uri.contains("/itag/233/") || uri.contains("itag=233") {
        233
    } else {
        100
    }
}

/// Parses `#EXT-X-MEDIA` audio tracks from an HLS master playlist into deduplicated `AudioTrackOption`s.
pub fn parse_hls_audio_tracks(manifest: &str, prefer_high_bitrate: bool) -> Vec<AudioTrackOption> {
    struct HlsCandidate {
        option: AudioTrackOption,
        quality_rank: u32,
    }

    let mut grouped: HashMap<(String, String), Vec<HlsCandidate>> = HashMap::new();
    for raw_line in manifest.lines() {
        let line = raw_line.trim();
        let Some(rest) = line.strip_prefix("#EXT-X-MEDIA:") else {
            continue;
        };
        let attrs = parse_hls_attr_list(rest);
        let get = |k: &str| -> Option<&str> {
            attrs
                .iter()
                .find(|(ak, _)| ak == k)
                .map(|(_, v)| v.as_str())
        };
        if !get("TYPE")
            .map(|t| t.eq_ignore_ascii_case("AUDIO"))
            .unwrap_or(false)
        {
            continue;
        }
        let Some(uri) = get("URI").map(str::trim).filter(|u| !u.is_empty()) else {
            continue;
        };
        if !uri.starts_with("http://") && !uri.starts_with("https://") {
            continue;
        }
        let group_id = get("GROUP-ID").unwrap_or("").trim();
        let lang_code = get("LANGUAGE")
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let display_name = get("NAME")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                if !lang_code.is_empty() {
                    lang_code.clone()
                } else {
                    "Original".to_string()
                }
            });
        let is_default = get("DEFAULT")
            .map(|d| d.eq_ignore_ascii_case("YES"))
            .unwrap_or(false);
        let id = if !lang_code.is_empty() {
            format!("{}.hls", lang_code)
        } else {
            format!("hls.{}", display_name.to_ascii_lowercase())
        };
        let key = (lang_code.clone(), display_name.to_ascii_lowercase());
        let quality_rank = hls_audio_quality_rank(group_id, uri);
        let kind = audio_kind(get("YT-EXT-AUDIO-CONTENT-ID").unwrap_or(""), uri, &display_name);
        grouped.entry(key).or_default().push(HlsCandidate {
            option: AudioTrackOption {
                id,
                display_name,
                lang_code,
                kind,
                is_default,
                url: uri.to_string(),
                content_length: None,
                mime_type: "application/vnd.apple.mpegurl".to_string(),
            },
            quality_rank,
        });
    }

    let mut tracks: Vec<AudioTrackOption> = Vec::with_capacity(grouped.len());
    for (_, group) in grouped {
        let best = if prefer_high_bitrate {
            group.into_iter().max_by_key(|c| c.quality_rank)
        } else {
            group.into_iter().min_by_key(|c| c.quality_rank)
        };
        if let Some(c) = best {
            tracks.push(c.option);
        }
    }

    prefer_original_track(&mut tracks);
    tracks
}

fn fetch_hls_audio_tracks(
    client: &Client,
    manifest_url: &str,
    user_agent: &str,
    prefer_high_bitrate: bool,
) -> Vec<AudioTrackOption> {
    if !manifest_url.starts_with("http://") && !manifest_url.starts_with("https://") {
        return Vec::new();
    }
    // Playback waits for this list, so a slow answer is not worth more than a few seconds.
    for attempt in 0..2 {
        if let Ok(resp) = client
            .get(manifest_url)
            .timeout(Duration::from_secs(2))
            .header("User-Agent", user_agent)
            .send()
        {
            if let Ok(ok_resp) = resp.error_for_status() {
                if let Ok(bytes) = ok_resp.bytes() {
                    if !bytes.is_empty() {
                        let text = String::from_utf8_lossy(&bytes);
                        return parse_hls_audio_tracks(&text, prefer_high_bitrate);
                    }
                }
            }
        }
        if attempt == 0 {
            std::thread::sleep(Duration::from_millis(120));
        }
    }
    Vec::new()
}

fn apply_hls_tracks_if_richer(
    stream: &mut FastAudioStream,
    hls_tracks: Vec<AudioTrackOption>,
    preferred_lang: &str,
) {
    let adds_original = !has_original_track(&stream.audio_tracks) && has_original_track(&hls_tracks);
    if hls_tracks.len() <= stream.audio_tracks.len() && !adds_original {
        return;
    }
    let prev_default = stream.audio_tracks.iter().find(|t| t.is_default).cloned();
    stream.audio_tracks = hls_tracks;
    if let Some(chosen) = select_audio_track(&stream.audio_tracks, preferred_lang).cloned() {
        // Keep the direct audio/mp4 stream URL when the selected track is the same default language
        // so normal playback still uses the fast local Range proxy, while switching to a dub uses its HLS URI.
        let keep_direct = prev_default
            .as_ref()
            .map(|d| !d.lang_code.is_empty() && d.lang_code == chosen.lang_code && chosen.is_default)
            .unwrap_or(false);
        if keep_direct {
            if let Some(d) = prev_default {
                if let Some(slot) = stream
                    .audio_tracks
                    .iter_mut()
                    .find(|t| t.id == chosen.id)
                {
                    slot.url = d.url;
                    slot.content_length = d.content_length;
                    slot.mime_type = d.mime_type;
                }
            }
            stream.active_audio_track_id = chosen.id;
        } else {
            stream.stream_url = chosen.url;
            stream.content_length = chosen.content_length;
            stream.mime_type = chosen.mime_type;
            stream.active_audio_track_id = chosen.id;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlayerClientKind {
    VisionOs,
    Ios,
    Android,
}

impl PlayerClientKind {
    fn user_agent(self) -> &'static str {
        match self {
            Self::VisionOs => SAFARI_UA,
            Self::Ios => IOS_UA,
            Self::Android => ANDROID_UA,
        }
    }
}

struct PlayerClientRequest {
    ua: &'static str,
    client_name_id: &'static str,
    client_version: &'static str,
    payload: Value,
}

fn build_player_client_request(
    kind: PlayerClientKind,
    video_id: &str,
    visitor_data: &str,
) -> PlayerClientRequest {
    match kind {
        PlayerClientKind::VisionOs => PlayerClientRequest {
            ua: SAFARI_UA,
            client_name_id: "101",
            client_version: "1.02",
            payload: json!({
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true,
                "playbackContext": {
                    "contentPlaybackContext": {
                        "html5Preference": "HTML5_PREF_WANTS"
                    }
                },
                "context": {
                    "client": {
                        "clientName": "VISIONOS",
                        "clientVersion": "1.02",
                        "osName": "visionOS",
                        "osVersion": "26.5.23O471",
                        "deviceMake": "Apple",
                        "deviceModel": "RealityDevice17,1",
                        "userAgent": SAFARI_UA,
                        "visitorData": visitor_data,
                        "hl": "en",
                        "gl": "US",
                        "timeZone": "UTC",
                        "utcOffsetMinutes": 0
                    }
                }
            }),
        },
        PlayerClientKind::Ios => PlayerClientRequest {
            ua: IOS_UA,
            client_name_id: "5",
            client_version: "21.02.3",
            payload: json!({
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true,
                "context": {
                    "client": {
                        "clientName": "IOS",
                        "clientVersion": "21.02.3",
                        "deviceMake": "Apple",
                        "deviceModel": "iPhone16,2",
                        "osName": "iPhone",
                        "osVersion": "18.3.2.22D82",
                        "visitorData": visitor_data,
                        "hl": "en",
                        "gl": "US"
                    }
                }
            }),
        },
        PlayerClientKind::Android => PlayerClientRequest {
            ua: ANDROID_UA,
            client_name_id: "3",
            client_version: "21.02.35",
            payload: json!({
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true,
                "context": {
                    "client": {
                        "clientName": "ANDROID",
                        "clientVersion": "21.02.35",
                        "androidSdkVersion": 30,
                        "osName": "Android",
                        "osVersion": "11",
                        "visitorData": visitor_data,
                        "hl": "en",
                        "gl": "US"
                    }
                }
            }),
        },
    }
}

/// Returned for videos that YouTube only plays for a signed-in account.
pub const ERR_NEEDS_ACCOUNT: &str = "This video needs a YouTube account. Sign in on the My YouTube tab, then play it again.";

/// Age-restricted, private, and members-only videos. A check for bots is about the session instead.
fn needs_account(val: &Value) -> bool {
    let text = |key: &str| {
        val.pointer(&format!("/playabilityStatus/{key}")).and_then(Value::as_str).unwrap_or("").to_ascii_lowercase()
    };
    let reason = text("reason");
    match text("status").as_str() {
        "login_required" | "age_verification_required" | "age_check_required" => {
            !reason.is_empty() && !reason.contains("bot")
        }
        "unplayable" => reason.contains("member"),
        _ => false,
    }
}

const ERR_NO_STREAM: &str = "YouTube did not send a playable stream for this video.";
const ERR_CUT_SHORT: &str = "YouTube does not serve this stream to the end";

/// Whether another way of opening the video may still work. An expired sign-in or a video that the
/// account may not watch stays that way, so the user should hear about it at once.
pub fn is_worth_another_try(error: &str) -> bool {
    [ERR_NO_STREAM, ERR_CUT_SHORT].contains(&error) || player_script::is_own_error(error)
}

/// Gets a video with the signed-in account, with streams that are ready to use.
fn account_player(video_id: &str) -> Result<Value, String> {
    std::thread::scope(|scope| {
        let mut details = None;
        let mut val = player_script::unlocked(|timestamp| {
            let val = account::request_video(video_id, timestamp)?;
            check_account_playability(&val)?;
            if val.pointer("/videoDetails/title").is_none() {
                details = Some(scope.spawn(move || account::video_details(video_id)));
            }
            Ok(val)
        })?;
        if let Some((title, author)) = details.and_then(|d| d.join().ok()).flatten() {
            if let Some(fields) = val.get_mut("videoDetails").and_then(Value::as_object_mut) {
                fields.insert("title".to_string(), json!(title));
                fields.insert("author".to_string(), json!(author));
            }
        }
        Ok(val)
    })
}

/// Even an account cannot play everything, for example a members-only video of a channel not joined.
fn check_account_playability(val: &Value) -> Result<(), String> {
    let text = |key: &str| val.pointer(&format!("/playabilityStatus/{key}")).and_then(Value::as_str);
    match text("status") {
        Some("OK") => Ok(()),
        _ => Err(text("reason").filter(|r| !r.is_empty()).unwrap_or(account::ERR_NOT_ALLOWED).to_string()),
    }
}

/// YouTube now and then refuses an address it has just handed out. A new one then works.
fn retry_when_cut_short<T>(resolve: impl Fn() -> Result<T, String>) -> Result<T, String> {
    match resolve() {
        Err(e) if e == ERR_CUT_SHORT => resolve(),
        result => result,
    }
}

/// Resolves audio that only the signed-in account may play.
pub fn resolve_audio_with_account(
    video_id: &str,
    prefer_high_bitrate: bool,
    preferred_lang: &str,
) -> Result<FastAudioStream, String> {
    retry_when_cut_short(|| request_audio_with_account(video_id, prefer_high_bitrate, preferred_lang))
}

fn request_audio_with_account(
    video_id: &str,
    prefer_high_bitrate: bool,
    preferred_lang: &str,
) -> Result<FastAudioStream, String> {
    let val = account_player(video_id)?;
    if is_segmented_stream(&val) {
        let mut live = parse_live_stream(&val).ok_or("No playable live stream available")?;
        live.user_agent = tv_account::TV_UA.to_string();
        let tracks =
            fetch_hls_audio_tracks(fast_player_client()?, &live.stream_url, &live.user_agent, prefer_high_bitrate);
        apply_live_audio_tracks(&mut live, tracks, preferred_lang);
        return Ok(live);
    }
    let mut stream = parse_player_audio_stream_with_lang(&val, prefer_high_bitrate, preferred_lang)
        .ok_or(ERR_NO_STREAM)?;
    stream.user_agent = tv_account::TV_UA.to_string();
    if is_stream_playable(&stream.stream_url, &stream.user_agent, stream.content_length) {
        Ok(stream)
    } else {
        Err(ERR_CUT_SHORT.to_string())
    }
}

/// Resolves a video that only the signed-in account may play.
pub fn resolve_video_with_account(video_id: &str) -> Result<FastVideoStream, String> {
    retry_when_cut_short(|| request_video_with_account(video_id))
}

fn request_video_with_account(video_id: &str) -> Result<FastVideoStream, String> {
    let val = account_player(video_id)?;
    let mut found = if is_segmented_stream(&val) {
        parse_live_stream(&val).map(|video| FastVideoStream { video, audio: None })
    } else {
        parse_player_split_video_stream(&val)
    }
    .ok_or(ERR_NO_STREAM)?;
    for stream in std::iter::once(&mut found.video).chain(found.audio.as_mut()) {
        stream.user_agent = tv_account::TV_UA.to_string();
    }
    let video = &found.video;
    // A live broadcast has no end that could be checked.
    if video.content_length.is_none() || is_stream_playable(&video.stream_url, &video.user_agent, video.content_length) {
        Ok(found)
    } else {
        Err(ERR_CUT_SHORT.to_string())
    }
}

/// Describes a video for yt-dlp, which can then download it without an account of its own.
pub fn account_download_info(video_id: &str) -> Result<Value, String> {
    let val = account_player(video_id)?;
    download_info(&val, video_id).ok_or_else(|| ERR_NO_STREAM.to_string())
}

fn download_info(val: &Value, video_id: &str) -> Option<Value> {
    if is_segmented_stream(val) {
        return None;
    }
    let number = |format: &Value, key: &str| {
        format.get(key).and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
    };
    let formats: Vec<Value> = val
        .pointer("/streamingData/adaptiveFormats")?
        .as_array()?
        .iter()
        .filter(|format| format.get("isDrc").and_then(Value::as_bool) != Some(true))
        .filter_map(|format| {
            let url = format.get("url")?.as_str()?;
            let (kind, codec) = format.get("mimeType")?.as_str()?.split_once("; codecs=\"")?;
            let codec = codec.trim_end_matches('"');
            let (media, container) = kind.split_once('/')?;
            let is_audio = media == "audio";
            let track = |key: &str| format.pointer(&format!("/audioTrack/{key}"));
            let text = |key: &str| track(key).and_then(Value::as_str).unwrap_or("");
            let original = match audio_kind(text("id"), url, text("displayName")) {
                AudioKind::Original => true,
                AudioKind::Unknown => track("audioIsDefault").and_then(Value::as_bool) != Some(false),
                _ => false,
            };
            Some(json!({
                "format_id": number(format, "itag")?.to_string(),
                "url": url,
                "protocol": "https",
                "ext": if is_audio && container == "mp4" { "m4a" } else { container },
                "acodec": if is_audio { codec } else { "none" },
                "vcodec": if is_audio { "none" } else { codec },
                "height": number(format, "height"),
                "fps": number(format, "fps"),
                "tbr": number(format, "bitrate")? as f64 / 1000.0,
                "filesize": number(format, "contentLength"),
                "language_preference": if original { 10 } else { -10 },
                "http_headers": { "User-Agent": tv_account::TV_UA },
                // Larger requests are slowed down to playback speed.
                "downloader_options": { "http_chunk_size": 10 << 20 }
            }))
        })
        .collect();
    if formats.is_empty() {
        return None;
    }
    let detail = |key: &str| val.pointer(&format!("/videoDetails/{key}")).and_then(Value::as_str).filter(|s| !s.is_empty());
    Some(json!({
        "id": video_id,
        "title": detail("title").unwrap_or(video_id),
        "uploader": detail("author"),
        "duration": detail("lengthSeconds").and_then(|s| s.parse::<u64>().ok()),
        "extractor": "youtube",
        "extractor_key": "Youtube",
        "webpage_url": format!("https://www.youtube.com/watch?v={video_id}"),
        "thumbnail": format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"),
        "formats": formats
    }))
}

fn should_refresh_visitor_for_playability(val: &Value) -> bool {
    if needs_account(val) {
        return false;
    }
    val.pointer("/playabilityStatus/status")
        .and_then(|v| v.as_str())
        .map(|s| {
            s.eq_ignore_ascii_case("UNPLAYABLE") || s.eq_ignore_ascii_case("LOGIN_REQUIRED")
        })
        .unwrap_or(false)
}

fn probe_range_for_content_length(content_length: Option<u64>) -> (u64, u64) {
    // YouTube PO-token-gated clients (e.g. IOS/ANDROID) allow range 0-262143 and return HTTP 403
    // starting at byte 262144. Probing 16 KiB at offset 262144 catches 403-after-256KB streams in 1 RTT.
    if content_length.map(|len| len > 300_000).unwrap_or(false) {
        (262_144, 278_527)
    } else {
        (0, 16_383)
    }
}

/// Probes a candidate stream with a bounded 16 KiB `&range=` request (never open-ended `Range: bytes=0-`),
/// probing past 256 KiB when stream length allows so PO-token 403-after-256KB URLs are rejected immediately.
pub(super) fn probe_candidate_bounded(
    client: &Client,
    url: &str,
    user_agent: &str,
    content_length: Option<u64>,
) -> bool {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return false;
    }
    let (start, end) = probe_range_for_content_length(content_length);
    let probe_url = stream_proxy::with_range_param(url, start, end);
    match client
        .get(&probe_url)
        .header("User-Agent", user_agent)
        .send()
    {
        Ok(resp) => {
            let code = resp.status().as_u16();
            code == 200 || code == 206
        }
        Err(_) => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateCheck {
    Playable,
    /// YouTube answered, but does not serve this stream to the end.
    Refused,
    Unreachable,
}

/// Requests the last bytes of a stream. YouTube serves the beginning of streams it later refuses,
/// so only the end shows whether all of it can be played.
fn check_stream_end(
    client: &Client,
    url: &str,
    user_agent: &str,
    content_length: Option<u64>,
) -> CandidateCheck {
    const PROBE_BYTES: u64 = 16 * 1024;
    let (start, end) = match content_length {
        Some(len) if len > 0 => (len.saturating_sub(PROBE_BYTES), len - 1),
        _ => (0, PROBE_BYTES - 1),
    };
    let mut response = match client
        .get(stream_proxy::with_range_param(url, start, end))
        .header("User-Agent", user_agent)
        .send()
    {
        Ok(response) => response,
        Err(_) => return CandidateCheck::Unreachable,
    };
    match response.status().as_u16() {
        200 | 206 => {}
        429 | 500..=599 => return CandidateCheck::Unreachable,
        _ => return CandidateCheck::Refused,
    }
    if content_length.is_none() {
        return CandidateCheck::Playable;
    }
    let expected = end - start + 1;
    if response.content_length().is_some_and(|len| len != expected) {
        return CandidateCheck::Refused;
    }
    match std::io::copy(&mut response, &mut std::io::sink()) {
        Ok(read) if read == expected => CandidateCheck::Playable,
        _ => CandidateCheck::Unreachable,
    }
}

/// Like [`check_stream_end`], but a network hiccup only counts against a stream when it repeats.
fn is_stream_playable(url: &str, user_agent: &str, content_length: Option<u64>) -> bool {
    let Some(client) = stream_proxy::upstream_client() else {
        return false;
    };
    let mut check = check_stream_end(client, url, user_agent, content_length);
    if check == CandidateCheck::Unreachable {
        check = check_stream_end(client, url, user_agent, content_length);
    }
    check == CandidateCheck::Playable
}

/// Registers a stream with the local proxy, which resolves a new URL if this one stops working.
/// Returns `None` for streams the proxy cannot serve.
pub fn proxy_stream(
    video_id: &str,
    url: &str,
    content_length: Option<u64>,
    mime_type: &str,
    user_agent: &str,
) -> Option<String> {
    if !stream_proxy::is_proxyable_youtube_stream(url, content_length) {
        return None;
    }
    let refresh: Option<stream_proxy::RefreshFn> = (!video_id.is_empty()).then(|| {
        let (video_id, url) = (video_id.to_string(), url.to_string());
        std::sync::Arc::new(move || refresh_stream_url(&video_id, &url)) as stream_proxy::RefreshFn
    });
    stream_proxy::register_stream_with_refresh(
        url.to_string(),
        content_length?,
        mime_type.to_string(),
        user_agent.to_string(),
        refresh,
    )
    .ok()
}

/// Finds the format with exactly the same bytes as `url`: same itag, size, revision, and track.
fn find_same_format(val: &Value, url: &str) -> Option<String> {
    fn identity(url: &str) -> Option<[Option<&str>; 4]> {
        let (_, query) = url.split_once('?')?;
        let get = |key: &str| {
            query.split('&').find_map(|part| part.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v))
        };
        Some([Some(get("itag")?), Some(get("clen")?), get("lmt"), get("xtags")])
    }
    let wanted = identity(url)?;
    ["/streamingData/adaptiveFormats", "/streamingData/formats"]
        .into_iter()
        .filter_map(|path| val.pointer(path).and_then(Value::as_array))
        .flatten()
        .filter_map(|format| format.get("url").and_then(Value::as_str))
        .find(|candidate| identity(candidate).as_ref() == Some(&wanted))
        .map(str::to_owned)
}

/// Resolves a new URL for the stream behind `url`, for when YouTube refuses or drops it mid-playback.
fn refresh_stream_url(video_id: &str, url: &str) -> Option<(String, String)> {
    let client = fast_player_client().ok()?;
    let mut visitor_data = get_visitor_data(client).ok()?;
    for _ in 0..=MAX_VISITOR_ROTATIONS {
        let val =
            request_player(client, PlayerClientKind::VisionOs, video_id, &mut visitor_data).ok()?;
        if needs_account(&val) {
            let fresh = find_same_format(&account_player(video_id).ok()?, url)?;
            let agent = tv_account::TV_UA;
            return is_stream_playable(&fresh, agent, extract_query_u64(&fresh, "clen"))
                .then(|| (fresh, agent.to_string()));
        }
        let fresh = find_same_format(&val, url)?;
        if is_stream_playable(&fresh, SAFARI_UA, extract_query_u64(&fresh, "clen")) {
            mark_visitor_verified(&visitor_data);
            return Some((fresh, SAFARI_UA.to_string()));
        }
        visitor_data = replace_visitor_data(client, &visitor_data).ok()?;
    }
    None
}

/// Requests `/youtubei/v1/player`, retrying once after a dropped response and replacing
/// `visitor_data` once when YouTube rejects the session.
fn request_player(
    client: &Client,
    kind: PlayerClientKind,
    video_id: &str,
    visitor_data: &mut String,
) -> Result<Value, String> {
    let mut retried = false;
    let mut replaced_visitor = false;
    loop {
        let req = build_player_client_request(kind, video_id, visitor_data);
        let response = client
            .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
            .header("User-Agent", req.ua)
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("Origin", "https://www.youtube.com")
            .header("X-YouTube-Client-Name", req.client_name_id)
            .header("X-YouTube-Client-Version", req.client_version)
            .header("X-Goog-Visitor-Id", visitor_data.as_str())
            .json(&req.payload)
            .send();

        let result = match response {
            Ok(resp) if resp.status().as_u16() == 400 && !replaced_visitor => {
                replaced_visitor = true;
                if let Ok(fresh) = replace_visitor_data(client, visitor_data) {
                    *visitor_data = fresh;
                    continue;
                }
                return Err("InnerTube player rejected the session".to_string());
            }
            Ok(resp) => match resp.error_for_status() {
                Ok(ok_resp) => ok_resp
                    .bytes()
                    .map_err(|e| format!("InnerTube player body read error: {}", e))
                    .and_then(|bytes| {
                        serde_json::from_slice::<Value>(&bytes)
                            .map_err(|e| format!("InnerTube player JSON error: {}", e))
                    }),
                Err(e) => return Err(format!("InnerTube player HTTP error: {}", e)),
            },
            Err(e) => Err(format!("InnerTube player request failed: {}", e)),
        };

        match result {
            Ok(val) => {
                if should_refresh_visitor_for_playability(&val) && !replaced_visitor {
                    replaced_visitor = true;
                    if let Ok(fresh) = replace_visitor_data(client, visitor_data) {
                        *visitor_data = fresh;
                        continue;
                    }
                }
                return Ok(val);
            }
            Err(_) if !retried => retried = true,
            Err(e) => return Err(e),
        }
    }
}

/// Fast pure-Rust InnerTube `/youtubei/v1/player` audio stream resolver with language preference.
/// Prioritizes `VISIONOS` 1.02 (which exposes all direct `audio/mp4` multi-audio dubs with full byte-range
/// access plus `maudio/1` HLS fallback), falling back to `IOS` and `ANDROID`.
///
/// While the end of the stream is being checked, its beginning is already loaded into the local proxy.
/// When YouTube refuses the rest of a stream, that is decided per session, so a new session is tried
/// before another client.
pub fn resolve_audio_stream_fast_with_lang(
    video_id: &str,
    prefer_high_bitrate: bool,
    preferred_lang: &str,
) -> Result<FastAudioStream, String> {
    let client = fast_player_client()?;
    let mut visitor_data = get_visitor_data(client)?;
    let mut last_err = String::from("No direct InnerTube audio stream available");

    for (kind, rotations) in [
        (PlayerClientKind::VisionOs, MAX_VISITOR_ROTATIONS),
        (PlayerClientKind::Ios, 0),
        (PlayerClientKind::Android, 0),
    ] {
        for rotation in 0..=rotations {
            let val = match request_player(client, kind, video_id, &mut visitor_data) {
                Ok(val) => val,
                Err(e) => {
                    last_err = e;
                    break;
                }
            };
            if needs_account(&val) {
                return Err(ERR_NEEDS_ACCOUNT.to_string());
            }
            if is_segmented_stream(&val) {
                let Some(mut live) = parse_live_stream(&val) else {
                    last_err = "No playable live stream available".to_string();
                    break;
                };
                live.user_agent = kind.user_agent().to_string();
                let tracks = fetch_hls_audio_tracks(
                    client,
                    &live.stream_url,
                    &live.user_agent,
                    prefer_high_bitrate,
                );
                apply_live_audio_tracks(&mut live, tracks, preferred_lang);
                return Ok(live);
            }
            let Some(mut stream) =
                parse_player_audio_stream_with_lang(&val, prefer_high_bitrate, preferred_lang)
            else {
                break;
            };
            stream.user_agent = kind.user_agent().to_string();
            let hls_manifest_url = val
                .pointer("/streamingData/hlsManifestUrl")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .filter(|_| stream.audio_tracks.len() < 2 || !has_original_track(&stream.audio_tracks));

            let (playable, hls_tracks) = std::thread::scope(|scope| {
                let local_url = proxy_stream(
                    video_id,
                    &stream.stream_url,
                    stream.content_length,
                    &stream.mime_type,
                    &stream.user_agent,
                );
                let head = local_url.clone().map(|local_url| {
                    scope.spawn(move || {
                        stream_proxy::extract_token_from_proxy_url(&local_url)
                            .is_some_and(|token| stream_proxy::prewarm_head(&token))
                    })
                });
                let hls = hls_manifest_url.map(|url| {
                    let user_agent = stream.user_agent.as_str();
                    scope.spawn(move || {
                        fetch_hls_audio_tracks(client, url, user_agent, prefer_high_bitrate)
                    })
                });
                let playable =
                    is_stream_playable(&stream.stream_url, &stream.user_agent, stream.content_length);
                if let Some(head) = head {
                    let _ = head.join();
                }
                if !playable {
                    if let Some(local_url) = local_url {
                        stream_proxy::unregister_stream(&local_url);
                    }
                }
                let hls_tracks = hls.and_then(|hls| hls.join().ok()).unwrap_or_default();
                (playable, hls_tracks)
            });

            if playable {
                mark_visitor_verified(&visitor_data);
                apply_hls_tracks_if_richer(&mut stream, hls_tracks, preferred_lang);
                return Ok(stream);
            }
            last_err = "YouTube does not serve this stream to the end".to_string();
            if rotation < rotations {
                match replace_visitor_data(client, &visitor_data) {
                    Ok(fresh) => visitor_data = fresh,
                    Err(e) => {
                        last_err = e;
                        break;
                    }
                }
            }
        }
    }

    Err(last_err)
}

/// Extracts the best non-ciphered muxed video+audio format (e.g. MP4 itag=22/18)
/// from an InnerTube `/youtubei/v1/player` JSON payload.
pub fn parse_player_muxed_video_stream(val: &Value) -> Option<FastAudioStream> {
    if let Some(status) = val
        .pointer("/playabilityStatus/status")
        .and_then(|v| v.as_str())
    {
        if !status.eq_ignore_ascii_case("OK") {
            return None;
        }
    }

    let formats = val.pointer("/streamingData/formats").and_then(|v| v.as_array())?;
    let mut best: Option<(u8, u64, u64, String, Option<u64>, String)> = None;

    for fmt in formats {
        if fmt.get("signatureCipher").is_some() || fmt.get("cipher").is_some() {
            continue;
        }
        let Some(url) = fmt.get("url").and_then(|v| v.as_str()) else {
            continue;
        };
        if !url.starts_with("http://") && !url.starts_with("https://") {
            continue;
        }
        let Some(mime) = fmt.get("mimeType").and_then(|v| v.as_str()) else {
            continue;
        };
        let base_mime = mime
            .split(';')
            .next()
            .unwrap_or(mime)
            .trim()
            .to_ascii_lowercase();
        if !base_mime.starts_with("video/") {
            continue;
        }
        let mp4_rank: u8 = if base_mime == "video/mp4" { 2 } else { 1 };
        let height = fmt.get("height").and_then(|v| v.as_u64()).unwrap_or(0);
        let bitrate = fmt
            .get("averageBitrate")
            .or_else(|| fmt.get("bitrate"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let content_length = fmt
            .get("contentLength")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
            })
            .or_else(|| extract_query_u64(url, "clen"));

        let cand = (
            mp4_rank,
            height,
            bitrate,
            url.to_string(),
            content_length,
            base_mime,
        );
        if best
            .as_ref()
            .map(|b| (cand.0, cand.1, cand.2) > (b.0, b.1, b.2))
            .unwrap_or(true)
        {
            best = Some(cand);
        }
    }

    let (_, _, _, stream_url, content_length, mime_type) = best?;
    let details = val.get("videoDetails");
    let title = details
        .and_then(|d| d.get("title"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown Title")
        .to_string();
    let uploader = details
        .and_then(|d| d.get("author"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown Artist")
        .to_string();
    let duration_secs = details
        .and_then(|d| d.get("lengthSeconds"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .unwrap_or(0);

    Some(FastAudioStream {
        stream_url,
        title,
        uploader,
        duration_secs,
        content_length,
        mime_type,
        user_agent: String::new(),
        audio_tracks: Vec::new(),
        active_audio_track_id: String::new(),
    })
}

/// A video stream, with its audio when YouTube only offers the two separately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastVideoStream {
    pub video: FastAudioStream,
    pub audio: Option<FastAudioStream>,
}

/// Extracts the best H.264 video up to 360p, or the smallest one above it, plus the original audio.
pub fn parse_player_split_video_stream(val: &Value) -> Option<FastVideoStream> {
    const MAX_HEIGHT: u64 = 360;
    if is_segmented_stream(val) {
        return None;
    }
    let audio = parse_player_audio_stream(val, true)?;
    let (_, url, content_length) = val
        .pointer("/streamingData/adaptiveFormats")?
        .as_array()?
        .iter()
        .filter_map(|format| {
            let mime = format.get("mimeType")?.as_str()?;
            let url = format.get("url")?.as_str()?;
            if !mime.starts_with("video/mp4") || !mime.contains("avc1") || !url.starts_with("http") {
                return None;
            }
            let height = format.get("height")?.as_u64()?;
            let content_length = format
                .get("contentLength")
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
                .or_else(|| extract_query_u64(url, "clen"));
            let rank = if height <= MAX_HEIGHT { (1, height) } else { (0, u64::MAX - height) };
            Some((rank, url, content_length))
        })
        .max_by_key(|(rank, _, _)| *rank)?;
    let video = FastAudioStream {
        stream_url: url.to_string(),
        content_length,
        mime_type: "video/mp4".to_string(),
        audio_tracks: Vec::new(),
        active_audio_track_id: String::new(),
        ..audio.clone()
    };
    Some(FastVideoStream { video, audio: Some(audio) })
}

/// Fast pure-Rust InnerTube video resolver. `VISIONOS` offers separate H.264 and AAC streams for
/// normal videos, and `ANDROID`/`IOS` still have a muxed `video/mp4` stream for some of them.
/// Every candidate is checked to the end before `ytdlp` has to fall back to `yt-dlp.exe`.
pub fn resolve_video_stream_fast(video_id: &str) -> Result<FastVideoStream, String> {
    let client = fast_player_client()?;
    let mut visitor_data = get_visitor_data(client)?;
    let mut last_err = String::from("No direct InnerTube video stream available");

    for (kind, rotations) in [
        (PlayerClientKind::VisionOs, MAX_VISITOR_ROTATIONS),
        (PlayerClientKind::Android, 0),
        (PlayerClientKind::Ios, 0),
    ] {
        for rotation in 0..=rotations {
            let val = match request_player(client, kind, video_id, &mut visitor_data) {
                Ok(val) => val,
                Err(e) => {
                    last_err = e;
                    break;
                }
            };
            if needs_account(&val) {
                return Err(ERR_NEEDS_ACCOUNT.to_string());
            }
            let found = parse_player_muxed_video_stream(&val)
                .map(|video| FastVideoStream { video, audio: None })
                .or_else(|| parse_player_split_video_stream(&val));
            let Some(mut found) = found else {
                break;
            };
            found.video.user_agent = kind.user_agent().to_string();
            if let Some(audio) = found.audio.as_mut() {
                audio.user_agent = kind.user_agent().to_string();
            }
            // YouTube refuses streams per session, so checking the video covers its audio too.
            let video = &found.video;
            if is_stream_playable(&video.stream_url, &video.user_agent, video.content_length) {
                mark_visitor_verified(&visitor_data);
                return Ok(found);
            }
            last_err = "YouTube does not serve this video to the end".to_string();
            if rotation < rotations {
                match replace_visitor_data(client, &visitor_data) {
                    Ok(fresh) => visitor_data = fresh,
                    Err(e) => {
                        last_err = e;
                        break;
                    }
                }
            }
        }
    }

    Err(last_err)
}

/// Asks YouTube's website for something without an account.
pub(super) fn web_request(endpoint: &str, mut payload: Value) -> Result<Value, String> {
    payload["context"] = json!({
        "client": { "clientName": "WEB", "clientVersion": "2.20261220.01.00", "hl": "en" }
    });
    post_json_with_retry(
        http_client()?,
        &format!("https://www.youtube.com/youtubei/v1/{endpoint}?prettyPrint=false"),
        &[("User-Agent", UA), ("Origin", "https://www.youtube.com")],
        &payload,
        endpoint,
    )
}

pub fn search_suggestions(query: &str) -> Vec<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(client) = http_client() else {
        return Vec::new();
    };
    let resp = client
        .get("https://suggestqueries.google.com/complete/search")
        .query(&[("client", "firefox"), ("ds", "yt"), ("q", trimmed)])
        .send();
    let Ok(resp) = resp else {
        return Vec::new();
    };
    let Ok(val) = resp.json::<Value>() else {
        return Vec::new();
    };
    val.get(1)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(|s| s.to_string()))
                .take(10)
                .collect()
        })
        .unwrap_or_default()
}

pub fn search_youtube(query: &str, continuation: Option<&str>) -> Result<(Vec<TrackItem>, Option<String>), String> {
    let client = http_client()?;
    let mut payload = json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20240101.00.00",
                "hl": "en",
                "gl": "US"
            }
        }
    });
    if let Some(tok) = continuation {
        payload["continuation"] = json!(tok);
    } else {
        payload["query"] = json!(query);
    }

    let val = post_json_with_retry(
        client,
        "https://www.youtube.com/youtubei/v1/search",
        &[("Accept-Language", "en-US,en;q=0.9")],
        &payload,
        "search",
    )?;

    Ok(parse_search_response(&val))
}

pub fn search_ytmusic(query: &str) -> Result<(Vec<TrackItem>, Option<String>), String> {
    // Query YouTube Music search endpoint; fall back to standard YouTube search with "topic audio" if blocked.
    let client = http_client()?;
    let payload = json!({
        "context": {
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": "1.20240101.01.00",
                "hl": "en",
                "gl": "US"
            }
        },
        "query": query,
        "params": "EgWKAQIIAWoMEAMQBBAJEAoQBRAV"
    });

    if let Ok(val) = post_json_with_retry(
        client,
        "https://music.youtube.com/youtubei/v1/search",
        &[("Origin", "https://music.youtube.com")],
        &payload,
        "ytmusic search",
    ) {
        let items = parse_ytmusic_response(&val);
        if !items.is_empty() {
            return Ok((items, None));
        }
    }
    search_youtube(&format!("{} audio", query), None)
}

pub fn fetch_related(video_id: &str) -> Result<Vec<TrackItem>, String> {
    let client = http_client()?;
    let payload = json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20240101.00.00",
                "hl": "en",
                "gl": "US"
            }
        },
        "videoId": video_id
    });
    let val = post_json_with_retry(
        client,
        "https://www.youtube.com/youtubei/v1/next",
        &[],
        &payload,
        "related",
    )?;

    Ok(parse_related_response(&val, video_id))
}

fn is_valid_channel_browse_id(id: &str) -> bool {
    id.starts_with("UC")
        && id.len() >= 16
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn extract_direct_channel_browse_id(identifier: &str) -> Option<String> {
    let trimmed = identifier.trim();
    if is_valid_channel_browse_id(trimmed) {
        return Some(trimmed.to_string());
    }
    if let Some(idx) = trimmed.find("/channel/") {
        let candidate = trimmed[idx + 9..]
            .split(['/', '?', '&', '#'])
            .next()
            .unwrap_or("");
        if is_valid_channel_browse_id(candidate) {
            return Some(candidate.to_string());
        }
    }
    None
}

fn build_channel_handle_url(identifier: &str) -> Option<String> {
    let trimmed = identifier.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return Some(trimmed.to_string());
    }
    let low = trimmed.to_ascii_lowercase();
    if low.starts_with("www.youtube.com/")
        || low.starts_with("youtube.com/")
        || low.starts_with("m.youtube.com/")
    {
        return Some(format!("https://{}", trimmed));
    }
    let clean = trimmed.trim_start_matches('/');
    if clean.starts_with('@') || clean.starts_with("c/") || clean.starts_with("user/") {
        return Some(format!("https://www.youtube.com/{}", clean));
    }
    None
}

fn extract_browse_id_from_html(html: &str) -> Option<String> {
    static RE_BROWSE: OnceLock<Regex> = OnceLock::new();
    static RE_EXT: OnceLock<Regex> = OnceLock::new();
    static RE_PATH: OnceLock<Regex> = OnceLock::new();

    let re_browse = RE_BROWSE
        .get_or_init(|| Regex::new(r#"browseId["'\s:]+(UC[a-zA-Z0-9_-]{16,})"#).unwrap());
    if let Some(caps) = re_browse.captures(html) {
        if let Some(m) = caps.get(1) {
            return Some(m.as_str().to_string());
        }
    }
    let re_ext = RE_EXT.get_or_init(|| {
        Regex::new(r#"(?:externalId|channelId)["'\s:]+(UC[a-zA-Z0-9_-]{16,})"#).unwrap()
    });
    if let Some(caps) = re_ext.captures(html) {
        if let Some(m) = caps.get(1) {
            return Some(m.as_str().to_string());
        }
    }
    let re_path = RE_PATH.get_or_init(|| Regex::new(r#"/channel/(UC[a-zA-Z0-9_-]{16,})"#).unwrap());
    if let Some(caps) = re_path.captures(html) {
        if let Some(m) = caps.get(1) {
            return Some(m.as_str().to_string());
        }
    }
    None
}

fn resolve_channel_browse_id(client: &Client, channel_identifier: &str) -> Result<String, String> {
    if let Some(id) = extract_direct_channel_browse_id(channel_identifier) {
        return Ok(id);
    }
    let handle_url = build_channel_handle_url(channel_identifier)
        .ok_or_else(|| "Unsupported channel identifier".to_string())?;
    let resp = client
        .get(&handle_url)
        .header("User-Agent", UA)
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .map_err(|e| format!("Could not resolve channel handle: {}", e))?
        .error_for_status()
        .map_err(|e| format!("Channel handle HTTP error: {}", e))?;
    let mut buf = Vec::with_capacity(65_536);
    let _ = resp.take(262_144).read_to_end(&mut buf);
    let html = String::from_utf8_lossy(&buf);
    extract_browse_id_from_html(&html)
        .ok_or_else(|| "Could not find channel ID from handle page".to_string())
}

/// Reads the token out of a "load the next page" item, in the old and the new layout.
fn continuation_item_token(item: &Value) -> Option<String> {
    fn token(val: &Value) -> Option<&str> {
        match val {
            Value::Object(map) => map
                .get("continuationCommand")
                .and_then(|c| c.get("token"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| map.values().find_map(token)),
            Value::Array(items) => items.iter().find_map(token),
            _ => None,
        }
    }
    item.get("continuationItemRenderer")
        .or_else(|| item.get("continuationItemViewModel"))
        .and_then(token)
        .map(str::to_string)
}

fn find_continuation_token_recursive(val: &Value) -> Option<String> {
    match val {
        Value::Object(map) => continuation_item_token(val)
            .or_else(|| map.values().find_map(find_continuation_token_recursive)),
        Value::Array(arr) => arr.iter().find_map(find_continuation_token_recursive),
        _ => None,
    }
}

/// Finds the token for the next page of the list itself. A playlist page can carry a second token for
/// suggestions below it, so for playlists only a token that directly follows videos counts.
pub(super) fn page_continuation_token(val: &Value, is_playlist: bool) -> Option<String> {
    fn is_video(item: &Value) -> bool {
        ["lockupViewModel", "playlistVideoRenderer", "videoRenderer"].iter().any(|key| item.get(*key).is_some())
    }
    fn walk(val: &Value, is_playlist: bool) -> Option<String> {
        match val {
            Value::Object(map) => map.values().find_map(|v| walk(v, is_playlist)),
            Value::Array(items) => items.iter().find_map(|v| walk(v, is_playlist)).or_else(|| {
                let token = items.iter().rev().find_map(continuation_item_token)?;
                let follows_items = if is_playlist { items.iter().any(is_video) } else { items.len() > 1 };
                follows_items.then_some(token)
            }),
            _ => None,
        }
    }
    ["contents", "onResponseReceivedActions", "onResponseReceivedCommands", "onResponseReceivedEndpoints"]
        .iter()
        .find_map(|key| val.get(*key).and_then(|v| walk(v, is_playlist)))
}

/// Finds the channel a video card links to.
pub(super) fn linked_channel_id(val: &Value) -> Option<&str> {
    match val {
        Value::Object(map) => map
            .get("browseEndpoint")
            .and_then(|b| b.get("browseId"))
            .and_then(|v| v.as_str())
            .filter(|id| id.starts_with("UC"))
            .or_else(|| map.values().find_map(linked_channel_id)),
        Value::Array(items) => items.iter().find_map(linked_channel_id),
        _ => None,
    }
}

fn channel_page_url(channel_id: &str) -> String {
    if channel_id.is_empty() {
        String::new()
    } else {
        format!("https://www.youtube.com/channel/{}", channel_id)
    }
}

fn parse_channel_lockup(
    lvm: &Value,
    channel_title: &str,
    browse_id: &str,
    ch_url: &str,
) -> Option<TrackItem> {
    if let Some(ctype) = lvm.get("contentType").and_then(|v| v.as_str()) {
        if ctype.starts_with("LOCKUP_CONTENT_TYPE_") && ctype != "LOCKUP_CONTENT_TYPE_VIDEO" {
            return None;
        }
    }
    let vid = lvm.get("contentId")?.as_str()?.trim();
    if vid.len() != 11
        || !vid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let title = lvm
        .pointer("/metadata/lockupMetadataViewModel/title/content")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown Title")
        .to_string();
    let meta_uploader = lvm
        .pointer("/metadata/lockupMetadataViewModel/metadata/contentMetadataViewModel/metadataRows/0/metadataParts/0/text/content")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // On a channel's own page the first detail is the view count, because the channel is already known.
    let uploader = if !channel_title.is_empty() {
        channel_title.to_string()
    } else if let Some(u) = meta_uploader {
        u.to_string()
    } else {
        "Unknown Artist".to_string()
    };
    let mut dur_str = String::new();
    if let Some(overlays) = lvm
        .pointer("/contentImage/thumbnailViewModel/overlays")
        .and_then(|v| v.as_array())
    {
        'outer: for ov in overlays {
            if let Some(badges) = ov
                .pointer("/thumbnailBottomOverlayViewModel/badges")
                .and_then(|v| v.as_array())
            {
                for b in badges {
                    if let Some(t) = b
                        .pointer("/thumbnailBadgeViewModel/text")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        dur_str = t.to_string();
                        break 'outer;
                    }
                }
            }
        }
    }
    let (channel_id, channel_url) = if browse_id.is_empty() {
        let linked = ["image", "metadata"]
            .iter()
            .filter_map(|key| lvm.get("metadata")?.get("lockupMetadataViewModel")?.get(*key))
            .find_map(linked_channel_id)
            .unwrap_or("");
        (linked.to_string(), channel_page_url(linked))
    } else {
        (browse_id.to_string(), ch_url.to_string())
    };
    Some(TrackItem {
        id: vid.to_string(),
        title,
        uploader,
        url: format!("https://www.youtube.com/watch?v={}", vid),
        duration: parse_duration_str(&dur_str),
        duration_string: dur_str,
        channel_id,
        channel_url,
        timestamp: String::new(),
        source: "youtube".to_string(),
    })
}

pub fn parse_channel_videos_response(
    val: &Value,
    fallback_channel_id: &str,
) -> (Vec<TrackItem>, Option<String>) {
    let channel_title = val
        .pointer("/header/c4TabbedHeaderRenderer/title")
        .or_else(|| val.pointer("/header/pageHeaderRenderer/pageTitle"))
        .or_else(|| val.pointer("/metadata/channelMetadataRenderer/title"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let browse_id = if !fallback_channel_id.is_empty() {
        fallback_channel_id.to_string()
    } else {
        val.pointer("/metadata/channelMetadataRenderer/externalId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let ch_url = if !browse_id.is_empty() {
        format!("https://www.youtube.com/channel/{}", browse_id)
    } else {
        String::new()
    };

    let mut grid_items: Vec<&Value> = Vec::new();
    for key in ["onResponseReceivedActions", "onResponseReceivedCommands"] {
        if let Some(actions) = val.get(key).and_then(|v| v.as_array()) {
            for act in actions {
                if let Some(items) = act
                    .pointer("/appendContinuationItemsAction/continuationItems")
                    .and_then(|v| v.as_array())
                {
                    grid_items.extend(items.iter());
                }
            }
        }
    }
    if grid_items.is_empty() {
        if let Some(tabs) = val
            .pointer("/contents/twoColumnBrowseResultsRenderer/tabs")
            .and_then(|v| v.as_array())
        {
            for tab in tabs {
                let Some(tr) = tab.get("tabRenderer") else {
                    continue;
                };
                let selected = tr.get("selected").and_then(|v| v.as_bool()).unwrap_or(false);
                let title = tr.get("title").and_then(|v| v.as_str()).unwrap_or("");
                if selected || matches!(title, "Videos" | "Uploads") {
                    if let Some(contents) = tr
                        .pointer("/content/richGridRenderer/contents")
                        .and_then(|v| v.as_array())
                    {
                        grid_items.extend(contents.iter());
                    }
                }
            }
        }
    }

    let mut results: Vec<TrackItem> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut next_cont: Option<String> = None;

    for it in grid_items {
        if let Some(tok) = it
            .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            next_cont = Some(tok.to_string());
            continue;
        }
        let content = it.pointer("/richItemRenderer/content").unwrap_or(it);
        if let Some(lvm) = content.get("lockupViewModel") {
            if let Some(track) = parse_channel_lockup(lvm, &channel_title, &browse_id, &ch_url) {
                if seen.insert(track.id.clone()) {
                    results.push(track);
                }
            }
            continue;
        }
        if let Some(vr) = content
            .get("videoRenderer")
            .or_else(|| content.get("gridVideoRenderer"))
        {
            if let Some(mut track) = parse_video_renderer(vr) {
                if (track.uploader.is_empty() || track.uploader == "Unknown Artist")
                    && !channel_title.is_empty()
                {
                    track.uploader = channel_title.clone();
                }
                if track.channel_id.is_empty() && !browse_id.is_empty() {
                    track.channel_id = browse_id.clone();
                    track.channel_url = ch_url.clone();
                }
                if seen.insert(track.id.clone()) {
                    results.push(track);
                }
            }
        }
    }

    if results.is_empty() {
        collect_video_renderers(val, &mut results);
        for track in &mut results {
            if (track.uploader.is_empty() || track.uploader == "Unknown Artist")
                && !channel_title.is_empty()
            {
                track.uploader = channel_title.clone();
            }
            if track.channel_id.is_empty() && !browse_id.is_empty() {
                track.channel_id = browse_id.clone();
                track.channel_url = ch_url.clone();
            }
        }
    }
    if next_cont.is_none() {
        next_cont = find_continuation_token_recursive(val);
    }

    (results, next_cont)
}

/// Fetches a page of channel videos supporting `UC...`, `/channel/UC...`, `@handle`,
/// `https://www.youtube.com/@handle`, and pagination via InnerTube `continuation` tokens.
pub fn fetch_channel_videos_paged(
    channel_identifier: &str,
    continuation: Option<&str>,
) -> Result<(Vec<TrackItem>, Option<String>), String> {
    let client = http_client()?;
    let cont = continuation.map(str::trim).filter(|s| !s.is_empty());

    let (browse_id, payload) = if let Some(tok) = cont {
        let p = json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20240101.00.00",
                    "hl": "en",
                    "gl": "US"
                }
            },
            "continuation": tok
        });
        (
            extract_direct_channel_browse_id(channel_identifier).unwrap_or_default(),
            p,
        )
    } else {
        let resolved_id = resolve_channel_browse_id(client, channel_identifier)?;
        let p = json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20240101.00.00",
                    "hl": "en",
                    "gl": "US"
                }
            },
            "browseId": resolved_id,
            "params": "EgZ2aWRlb3PyBgQKAjoA"
        });
        (resolved_id, p)
    };

    let val = post_json_with_retry(
        client,
        "https://www.youtube.com/youtubei/v1/browse",
        &[("Accept-Language", "en-US,en;q=0.9")],
        &payload,
        "channel",
    )?;

    Ok(parse_channel_videos_response(&val, &browse_id))
}

pub fn fetch_channel_videos(channel_id: &str) -> Result<Vec<TrackItem>, String> {
    fetch_channel_videos_paged(channel_id, None).map(|(items, _)| items)
}

fn browse_ytmusic(browse_id: &str, language: &str, country: Option<&str>) -> Result<Value, String> {
    let mut payload = json!({
        "context": {
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": "1.20240101.01.00",
                "hl": language,
                "gl": "US"
            }
        },
        "browseId": browse_id
    });
    if let Some(country) = country {
        payload["formData"] = json!({ "selectedValues": [country] });
    }
    post_json_with_retry(
        http_client()?,
        "https://music.youtube.com/youtubei/v1/browse",
        &[("Origin", "https://music.youtube.com")],
        &payload,
        "music browse",
    )
}

pub fn fetch_top_charts(country: &str) -> Result<Vec<TrackItem>, String> {
    let charts = browse_ytmusic("FEmusic_charts", "en", Some(country))?;
    let browse_id = video_chart_id(&charts)
        .ok_or_else(|| "Video chart playlist missing from YouTube Music".to_string())?;
    let playlist = browse_ytmusic(browse_id, "en", None)?;
    let items = parse_ytmusic_response(&playlist);
    if items.is_empty() {
        return Err("YouTube Music chart returned no playable tracks".to_string());
    }
    Ok(items)
}

/// New music videos. YouTube removes or renames pages from time to time, so this never relies on
/// one address: it tries YouTube Music's own pages and ends with a normal YouTube search.
pub fn fetch_new_releases() -> Result<Vec<TrackItem>, String> {
    first_with_tracks([
        &|| browse_music_videos("FEmusic_new_releases_videos"),
        &|| browse_music_videos("FEmusic_explore"),
        &|| search_youtube("new music video", None).map(|(items, _)| items),
    ])
}

/// Returns the tracks of the first source that has any, or the last error.
fn first_with_tracks<const N: usize>(
    sources: [&dyn Fn() -> Result<Vec<TrackItem>, String>; N],
) -> Result<Vec<TrackItem>, String> {
    let mut error = "No source returned any tracks".to_string();
    for source in sources {
        match source() {
            Ok(items) if !items.is_empty() => return Ok(items),
            Ok(_) => {}
            Err(e) => error = e,
        }
    }
    Err(error)
}

fn browse_music_videos(browse_id: &str) -> Result<Vec<TrackItem>, String> {
    let page = browse_ytmusic(browse_id, "en", None)?;
    let mut items = Vec::new();
    collect_music_video_cards(&page, &mut items);
    Ok(items)
}

fn collect_music_video_cards(val: &Value, out: &mut Vec<TrackItem>) {
    match val {
        Value::Object(map) => {
            if let Some(track) = map.get("musicTwoRowItemRenderer").and_then(parse_music_video_card) {
                if !out.iter().any(|t| t.id == track.id) {
                    out.push(track);
                }
            }
            map.values().for_each(|v| collect_music_video_cards(v, out));
        }
        Value::Array(arr) => arr.iter().for_each(|v| collect_music_video_cards(v, out)),
        _ => {}
    }
}

/// Reads a playable card. Album and playlist cards have no video of their own.
fn parse_music_video_card(card: &Value) -> Option<TrackItem> {
    let id = card.pointer("/navigationEndpoint/watchEndpoint/videoId")?.as_str()?;
    let artist = card.pointer("/subtitle/runs/0");
    let channel_id = artist
        .and_then(|run| run.pointer("/navigationEndpoint/browseEndpoint/browseId"))
        .and_then(Value::as_str)
        .filter(|id| is_valid_channel_browse_id(id))
        .unwrap_or_default();
    Some(TrackItem {
        id: id.to_string(),
        title: card.get("title").map(runs_text)?,
        uploader: artist
            .and_then(|run| run.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("Unknown Artist")
            .to_string(),
        url: format!("https://www.youtube.com/watch?v={id}"),
        duration: 0,
        duration_string: String::new(),
        channel_id: channel_id.to_string(),
        channel_url: if channel_id.is_empty() {
            String::new()
        } else {
            format!("https://www.youtube.com/channel/{channel_id}")
        },
        timestamp: String::new(),
        source: "ytmusic".to_string(),
    })
}

fn chart_sections(charts: &Value) -> Option<&Vec<Value>> {
    charts
        .pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")?
        .as_array()
}

fn video_chart_id(charts: &Value) -> Option<&str> {
    let cards = chart_sections(charts)?.iter().find_map(|section| {
        let shelf = section.get("musicCarouselShelfRenderer")?;
        let title = shelf.pointer("/header/musicCarouselShelfBasicHeaderRenderer/title")?;
        if runs_text(title) != "Video charts" {
            return None;
        }
        shelf.get("contents")?.as_array()
    })?;
    for prefix in ["Trending ", "Daily Top Music Videos", "Top 100 Music Videos"] {
        if let Some(id) = cards.iter().find_map(|card| {
            let card = card.get("musicTwoRowItemRenderer")?;
            if !runs_text(card.get("title")?).starts_with(prefix) {
                return None;
            }
            card.pointer("/navigationEndpoint/browseEndpoint/browseId")
                .and_then(Value::as_str)
                .filter(|id| id.starts_with("VL") && id.len() > 2)
        }) {
            return Some(id);
        }
    }
    None
}

pub fn fetch_chart_countries(language: &str) -> Result<Vec<(String, String)>, String> {
    let charts = browse_ytmusic("FEmusic_charts", language, Some("ZZ"))?;
    let countries = chart_countries(&charts).filter(|countries| !countries.is_empty());
    countries.ok_or_else(|| "Chart country menu missing from YouTube Music".to_string())
}

fn chart_countries(charts: &Value) -> Option<Vec<(String, String)>> {
    let options = chart_sections(charts)?.iter().find_map(|section| {
        section.pointer("/musicShelfRenderer/subheaders/0/musicSideAlignedItemRenderer/startItems/0/musicSortFilterButtonRenderer/menu/musicMultiSelectMenuRenderer/options")?.as_array()
    })?;
    let mutations = charts
        .pointer("/frameworkUpdates/entityBatchUpdate/mutations")?
        .as_array()?;
    let codes: std::collections::HashMap<_, _> = mutations.iter().filter_map(|mutation| {
        let choice = mutation.pointer("/payload/musicFormBooleanChoice")?;
        Some((mutation.get("entityKey")?.as_str()?, choice.get("opaqueToken")?.as_str()?))
    }).collect();
    let mut seen = std::collections::HashSet::new();
    let mut countries: Vec<_> = options.iter().filter_map(|option| {
        let item = option.get("musicMultiSelectMenuItemRenderer")?;
        let code = codes.get(item.get("formItemEntityKey")?.as_str()?)?;
        let label = runs_text(item.get("title")?);
        (!label.is_empty() && seen.insert(*code)).then(|| (code.to_string(), label))
    }).collect();
    if let Some(index) = countries.iter().position(|(code, _)| code == "ZZ") {
        let global = countries.remove(index);
        countries.insert(0, global);
    }
    Some(countries)
}

pub fn fetch_playlist_items(playlist_url_or_id: &str) -> Result<Vec<TrackItem>, String> {
    let list_id = if let Some(idx) = playlist_url_or_id.find("list=") {
        playlist_url_or_id[idx + 5..]
            .split('&')
            .next()
            .unwrap_or("")
            .to_string()
    } else {
        playlist_url_or_id.trim().to_string()
    };
    if list_id.is_empty() {
        return Err("Invalid playlist ID".to_string());
    }

    let items = browse_playlist_items(&list_id);
    // YouTube generates mixes while they play, so most of them have no playlist page.
    if list_id.starts_with("RD") && !items.as_ref().is_ok_and(|items| !items.is_empty()) {
        return fetch_mix_items(&list_id, get_youtube_video_id(playlist_url_or_id).as_deref());
    }
    items
}

fn fetch_mix_items(list_id: &str, video_id: Option<&str>) -> Result<Vec<TrackItem>, String> {
    let mut payload = json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20240101.00.00",
                "hl": "en",
                "gl": "US"
            }
        },
        "playlistId": list_id
    });
    if let Some(id) = video_id {
        payload["videoId"] = json!(id);
    }
    let val = post_json_with_retry(
        http_client()?,
        "https://www.youtube.com/youtubei/v1/next",
        &[],
        &payload,
        "mix",
    )?;
    let items = parse_mix_response(&val);
    if items.is_empty() {
        return Err("YouTube returned no videos for this mix.".to_string());
    }
    Ok(items)
}

/// Reads the mix panel only, because the rest of the page lists unrelated suggestions.
fn parse_mix_response(val: &Value) -> Vec<TrackItem> {
    let mut items = Vec::new();
    if let Some(panel) = val.pointer("/contents/twoColumnWatchNextResults/playlist") {
        collect_video_renderers(panel, &mut items);
    }
    items
}

fn browse_playlist_items(list_id: &str) -> Result<Vec<TrackItem>, String> {
    let browse_id = if list_id.starts_with("VL") {
        list_id.to_string()
    } else {
        format!("VL{}", list_id)
    };

    let client = http_client()?;
    let mut out = Vec::new();
    let mut continuation: Option<String> = None;
    for _ in 0..MAX_PLAYLIST_PAGES {
        let mut payload = json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20240101.00.00",
                    "hl": "en",
                    "gl": "US"
                }
            }
        });
        match &continuation {
            Some(token) => payload["continuation"] = json!(token),
            None => payload["browseId"] = json!(browse_id),
        }
        let val = match post_json_with_retry(
            client,
            "https://www.youtube.com/youtubei/v1/browse",
            &[],
            &payload,
            "playlist",
        ) {
            Ok(val) => val,
            // Part of a long playlist is more useful than an error.
            Err(_) if !out.is_empty() => break,
            Err(e) => return Err(e),
        };
        let loaded = out.len();
        collect_video_renderers(&val, &mut out);
        continuation = page_continuation_token(&val, true);
        if continuation.is_none() || out.len() == loaded {
            break;
        }
    }
    Ok(out)
}

/// Looks up which channel uploaded a video.
pub(super) fn fetch_video_channel_id(video_id: &str) -> Result<String, String> {
    let payload = json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20240101.00.00",
                "hl": "en",
                "gl": "US"
            }
        },
        "videoId": video_id
    });
    let val = post_json_with_retry(
        http_client()?,
        "https://www.youtube.com/youtubei/v1/player",
        &[],
        &payload,
        "channel lookup",
    )?;
    val.pointer("/videoDetails/channelId")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| "No channel was found for this video.".to_string())
}

pub(super) fn runs_text(val: &Value) -> String {
    if let Some(simple) = val.get("simpleText").and_then(|v| v.as_str()) {
        return simple.to_string();
    }
    val.get("runs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
                .collect::<String>()
        })
        .unwrap_or_default()
}

pub fn parse_search_response(val: &Value) -> (Vec<TrackItem>, Option<String>) {
    let mut results = Vec::new();
    let mut next_cont = None;

    let mut sections: Vec<&Value> = Vec::new();
    if let Some(arr) = val
        .pointer("/contents/twoColumnSearchResultsRenderer/primaryContents/sectionListRenderer/contents")
        .and_then(|v| v.as_array())
    {
        sections.extend(arr.iter());
    }
    if sections.is_empty() {
        if let Some(cmds) = val.get("onResponseReceivedCommands").and_then(|v| v.as_array()) {
            for cmd in cmds {
                if let Some(arr) = cmd
                    .pointer("/appendContinuationItemsAction/continuationItems")
                    .and_then(|v| v.as_array())
                {
                    sections.extend(arr.iter());
                }
            }
        }
    }

    for sec in sections {
        if let Some(tok) = sec
            .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
            .and_then(|v| v.as_str())
        {
            next_cont = Some(tok.to_string());
            continue;
        }
        let items = sec
            .pointer("/itemSectionRenderer/contents")
            .and_then(|v| v.as_array());
        let Some(items) = items else { continue };
        for item in items {
            if let Some(tok) = item
                .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
                .and_then(|v| v.as_str())
            {
                next_cont = Some(tok.to_string());
                continue;
            }
            if let Some(vr) = item.get("videoRenderer") {
                if let Some(track) = parse_video_renderer(vr) {
                    results.push(track);
                }
            }
        }
    }
    (results, next_cont)
}

fn parse_video_renderer(vr: &Value) -> Option<TrackItem> {
    let vid = vr.get("videoId")?.as_str()?;
    let title = runs_text(vr.get("title").unwrap_or(&Value::Null));
    let uploader = runs_text(
        vr.get("ownerText")
            .or_else(|| vr.get("shortBylineText"))
            .unwrap_or(&Value::Null),
    );
    let duration_str = runs_text(vr.get("lengthText").unwrap_or(&Value::Null));
    let channel_id = ["ownerText", "shortBylineText", "longBylineText"]
        .iter()
        .find_map(|key| vr.get(*key).and_then(linked_channel_id))
        .unwrap_or("")
        .to_string();
    let channel_url = channel_page_url(&channel_id);

    Some(TrackItem {
        id: vid.to_string(),
        title: if title.is_empty() { "Unknown Title".into() } else { title },
        uploader: if uploader.is_empty() { "Unknown Artist".into() } else { uploader },
        url: format!("https://www.youtube.com/watch?v={}", vid),
        duration: parse_duration_str(&duration_str),
        duration_string: duration_str,
        channel_id,
        channel_url,
        timestamp: String::new(),
        source: "youtube".to_string(),
    })
}

pub fn parse_related_response(val: &Value, exclude_id: &str) -> Vec<TrackItem> {
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    seen.insert(exclude_id.to_string());

    let Some(results) = val
        .pointer("/contents/twoColumnWatchNextResults/secondaryResults/secondaryResults/results")
        .and_then(|v| v.as_array())
    else {
        return items;
    };

    for r in results {
        let track = if let Some(lockup) = r.get("lockupViewModel") {
            parse_channel_lockup(lockup, "", "", "")
        } else {
            r.get("compactVideoRenderer").and_then(parse_video_renderer)
        };
        if let Some(track) = track {
            if seen.insert(track.id.clone()) {
                items.push(track);
            }
        }
    }
    items
}

fn parse_ytmusic_response(val: &Value) -> Vec<TrackItem> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    collect_ytmusic_items(val, &mut out, &mut seen);
    out
}

fn collect_ytmusic_items(val: &Value, out: &mut Vec<TrackItem>, seen: &mut std::collections::HashSet<String>) {
    match val {
        Value::Object(map) => {
            if let Some(mrl) = map.get("musicResponsiveListItemRenderer") {
                if let Some(vid) = mrl
                    .pointer("/playlistItemData/videoId")
                    .and_then(|v| v.as_str())
                {
                    if seen.insert(vid.to_string()) {
                        let title = mrl
                            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
                            .map(runs_text)
                            .unwrap_or_else(|| "Unknown Title".into());
                        let uploader = mrl
                            .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Unknown Artist")
                            .to_string();
                        out.push(TrackItem {
                            id: vid.to_string(),
                            title,
                            uploader,
                            url: format!("https://www.youtube.com/watch?v={}", vid),
                            duration: 0,
                            duration_string: String::new(),
                            channel_id: String::new(),
                            channel_url: String::new(),
                            timestamp: String::new(),
                            source: "ytmusic".to_string(),
                        });
                    }
                }
            }
            for v in map.values() {
                collect_ytmusic_items(v, out, seen);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_ytmusic_items(v, out, seen);
            }
        }
        _ => {}
    }
}

pub(super) fn collect_video_renderers(val: &Value, out: &mut Vec<TrackItem>) {
    match val {
        Value::Object(map) => {
            for key in [
                "videoRenderer",
                "playlistVideoRenderer",
                "playlistPanelVideoRenderer",
                "gridVideoRenderer",
            ] {
                if let Some(vr) = map.get(key) {
                    if let Some(track) = parse_video_renderer(vr) {
                        if !out.iter().any(|t| t.id == track.id) {
                            out.push(track);
                        }
                    }
                }
            }
            if let Some(lvm) = map.get("lockupViewModel") {
                if let Some(track) = parse_channel_lockup(lvm, "", "", "") {
                    if !out.iter().any(|t| t.id == track.id) {
                        out.push(track);
                    }
                }
            }
            for v in map.values() {
                collect_video_renderers(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_video_renderers(v, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_account_videos_for_the_downloader() {
        let val = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "title": "Trailer", "author": "Studio", "lengthSeconds": "95" },
            "streamingData": { "adaptiveFormats": [
                { "itag": 140, "url": "https://a/1", "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 130000, "contentLength": "100" },
                { "itag": 140, "url": "https://a/2", "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 130000, "isDrc": true },
                { "itag": 134, "url": "https://a/3", "mimeType": "video/mp4; codecs=\"avc1.4d401e\"", "bitrate": 400000, "height": 360 },
                { "itag": 135, "mimeType": "video/mp4; codecs=\"avc1.4d401e\"", "bitrate": 400000 }
            ] }
        });
        let info = download_info(&val, "abc").expect("info");
        assert_eq!((info["title"].as_str(), info["duration"].as_u64()), (Some("Trailer"), Some(95)));
        let formats = info["formats"].as_array().expect("formats");
        assert_eq!(formats.len(), 2);
        assert_eq!((&formats[0]["ext"], &formats[0]["vcodec"]), (&json!("m4a"), &json!("none")));
        assert_eq!((&formats[1]["ext"], &formats[1]["acodec"]), (&json!("mp4"), &json!("none")));
        assert!(download_info(&json!({}), "abc").is_none());
    }

    /// Run with `cargo test -- --ignored live_`. It plays a public video the way restricted ones are played.
    #[test]
    #[ignore = "needs a connection to YouTube and an installed browser"]
    fn live_unlocks_streams_in_the_browser() {
        let client = fast_player_client().expect("client");
        for round in ["first", "again"] {
            let start = Instant::now();
            let val = player_script::unlocked(|timestamp| {
                client
                    .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
                    .header("User-Agent", tv_account::TV_UA)
                    .json(&json!({
                        "context": { "client": { "clientName": "TVHTML5", "clientVersion": account::TV_PLAYER_VERSION, "hl": "en" } },
                        "videoId": "dQw4w9WgXcQ",
                        "playbackContext": { "contentPlaybackContext": { "signatureTimestamp": timestamp } }
                    }))
                    .send()
                    .and_then(|resp| resp.json::<Value>())
                    .map_err(|e| e.to_string())
            })
            .expect("unlocked");
            println!("{round}: unlocked after {:?}", start.elapsed());
            let audio = parse_player_audio_stream(&val, true).expect("audio");
            let video = parse_player_split_video_stream(&val).expect("video").video;
            for stream in [audio, video] {
                assert!(is_stream_playable(&stream.stream_url, tv_account::TV_UA, stream.content_length));
            }
            let info = download_info(&val, "dQw4w9WgXcQ").expect("info");
            if let Some(path) = std::env::var_os("TUNEVIA_TEST_INFO") {
                std::fs::write(path, info.to_string()).expect("saved");
            }
            println!("{round}: streams checked after {:?}", start.elapsed());
        }
    }

    #[test]
    fn repeats_why_the_account_may_not_play_a_video() {
        assert!(check_account_playability(&json!({ "playabilityStatus": { "status": "OK" } })).is_ok());
        let members = json!({ "playabilityStatus": { "status": "UNPLAYABLE", "reason": "Join this channel" } });
        assert_eq!(check_account_playability(&members), Err("Join this channel".to_string()));
        assert!(check_account_playability(&json!({})).is_err());
        assert!(!is_worth_another_try("Join this channel") && !is_worth_another_try(account::ERR_SIGNED_OUT));
        assert!(is_worth_another_try(ERR_NO_STREAM));
    }

    #[test]
    fn asks_again_only_after_a_refused_address() {
        let calls = std::cell::Cell::new(0);
        let run = |error: &str| {
            calls.set(0);
            retry_when_cut_short(|| {
                calls.set(calls.get() + 1);
                if calls.get() == 1 { Err(error.to_string()) } else { Ok(()) }
            })
        };
        assert!(run(ERR_CUT_SHORT).is_ok());
        assert!(run("Join this channel").is_err());
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn only_restricted_videos_ask_for_an_account() {
        let check = |status: &str, reason: &str| {
            needs_account(&json!({ "playabilityStatus": { "status": status, "reason": reason } }))
        };
        assert!(check("LOGIN_REQUIRED", "Sign in to confirm your age"));
        assert!(check("LOGIN_REQUIRED", "This video is private"));
        assert!(check("UNPLAYABLE", "Join this channel to get access to members-only content"));
        assert!(!check("LOGIN_REQUIRED", "Sign in to confirm you\u{2019}re not a bot"));
        assert!(!check("UNPLAYABLE", "The uploader has not made this video available in your country"));
        assert!(!check("OK", ""));
    }

    #[test]
    fn live_broadcasts_use_their_manifest_instead_of_a_few_seconds() {
        let segment = |itag: u32, mime: &str| json!({
            "itag": itag, "mimeType": mime, "height": 360, "averageBitrate": 128000, "targetDurationSec": 5,
            "url": format!("https://r1.googlevideo.com/videoplayback?itag={itag}")
        });
        let live = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "title": "News", "author": "Channel", "isLive": true, "lengthSeconds": "0" },
            "streamingData": {
                "hlsManifestUrl": "https://manifest.googlevideo.com/api/manifest/hls_variant/index.m3u8",
                "adaptiveFormats": [
                    segment(140, "audio/mp4; codecs=\"mp4a.40.2\""),
                    segment(134, "video/mp4; codecs=\"avc1.4d401e\"")
                ]
            }
        });
        assert!(is_segmented_stream(&live));
        assert!(parse_player_split_video_stream(&live).is_none());

        let mut stream = parse_live_stream(&live).expect("live stream");
        assert!(stream.stream_url.ends_with("/hls_variant/index.m3u8"));
        assert_eq!(stream.content_length, None);
        assert_eq!(stream.duration_secs, 0);
        apply_live_audio_tracks(&mut stream, Vec::new(), "");
        assert!(stream.stream_url.ends_with("/hls_variant/index.m3u8"));
        let tracks = parse_hls_audio_tracks(
            "#EXT-X-MEDIA:URI=\"https://manifest.googlevideo.com/audio.m3u8\",TYPE=AUDIO,GROUP-ID=\"234\",NAME=\"Default\",DEFAULT=YES",
            true,
        );
        apply_live_audio_tracks(&mut stream, tracks, "");
        assert_eq!(stream.stream_url, "https://manifest.googlevideo.com/audio.m3u8");
        assert_eq!(stream.audio_tracks.len(), 1);

        let mut offline = live.clone();
        offline["playabilityStatus"]["status"] = json!("LIVE_STREAM_OFFLINE");
        assert!(parse_live_stream(&offline).is_none());
        let video = json!({ "videoDetails": { "isLive": false },
            "streamingData": { "adaptiveFormats": [{ "itag": 140, "contentLength": "1000" }] } });
        assert!(!is_segmented_stream(&video));
    }

    #[test]
    fn mix_tracks_come_from_the_panel_only() {
        let page = json!({ "contents": { "twoColumnWatchNextResults": {
            "playlist": { "playlist": { "contents": [
                { "playlistPanelVideoRenderer": {
                    "videoId": "aaaaaaaaaaa",
                    "title": { "simpleText": "First" },
                    "shortBylineText": { "runs": [{ "text": "Artist" }] },
                    "lengthText": { "simpleText": "3:34" }
                } },
                { "playlistPanelVideoRenderer": { "videoId": "bbbbbbbbbbb", "title": { "simpleText": "Second" } } }
            ] } },
            "secondaryResults": { "results": [
                { "videoRenderer": { "videoId": "ccccccccccc", "title": { "simpleText": "Suggestion" } } }
            ] }
        } } });
        let items = parse_mix_response(&page);
        assert_eq!(items.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["aaaaaaaaaaa", "bbbbbbbbbbb"]);
        assert_eq!(items[0].uploader, "Artist");
        assert_eq!(items[0].duration, 214);
        assert!(parse_mix_response(&json!({ "contents": {} })).is_empty());
    }

    #[test]
    fn next_page_token_comes_from_the_list_and_not_from_suggestions_below_it() {
        let video = |id: &str| json!({ "lockupViewModel": {
            "contentId": id, "contentType": "LOCKUP_CONTENT_TYPE_VIDEO",
            "metadata": { "lockupMetadataViewModel": {
                "title": { "content": "Song" },
                "metadata": { "contentMetadataViewModel": { "metadataRows": [{ "metadataParts": [{ "text": {
                    "content": "Artist",
                    "commandRuns": [{ "onTap": { "innertubeCommand": { "browseEndpoint": { "browseId": "UCartist" } } } }]
                } }] }] } }
            } }
        } });
        let new_style = |token: &str| json!({ "continuationItemViewModel": { "continuationCommand": {
            "innertubeCommand": { "continuationCommand": { "token": token } } } } });
        let page = json!({ "contents": { "sectionListRenderer": { "contents": [
            { "itemSectionRenderer": { "contents": [video("aaaaaaaaaaa"), video("bbbbbbbbbbb"), new_style("next")] } },
            new_style("suggestions")
        ] } } });
        assert_eq!(page_continuation_token(&page, true).as_deref(), Some("next"));

        let last_page = json!({ "contents": [
            { "itemSectionRenderer": { "contents": [video("aaaaaaaaaaa"), video("bbbbbbbbbbb")] } },
            new_style("suggestions")
        ] });
        assert_eq!(page_continuation_token(&last_page, true), None);
        // History and Subscriptions are lists of sections, so there the same shape is a real next page.
        assert!(page_continuation_token(&last_page, false).is_some());

        let old_style = json!({ "onResponseReceivedActions": [{ "appendContinuationItemsAction": { "continuationItems": [
            video("ccccccccccc"),
            { "continuationItemRenderer": { "continuationEndpoint": { "commandExecutorCommand": { "commands": [
                { "playlistVotingRefreshPopupCommand": {} }, { "continuationCommand": { "token": "older" } }
            ] } } } }
        ] } }] });
        assert_eq!(page_continuation_token(&old_style, true).as_deref(), Some("older"));
        assert_eq!(page_continuation_token(&json!({ "contents": [video("ddddddddddd")] }), false), None);

        let mut tracks = Vec::new();
        collect_video_renderers(&page, &mut tracks);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].channel_id, "UCartist");
        assert_eq!(tracks[0].channel_url, "https://www.youtube.com/channel/UCartist");
    }

    #[test]
    fn stream_check_rejects_a_candidate_with_an_unavailable_end() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for (range, reply) in [
                ("1032192-1048575", "403 Forbidden"),
                ("1032192-1048575", "503 Service Unavailable"),
                ("0-9", "200 OK\r\nX-Short: yes"),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                assert!(request.contains(&format!("range={range}")));
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                        break;
                    }
                }
                write!(stream, "HTTP/1.1 {reply}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }
        });
        let client = Client::builder().timeout(Duration::from_secs(5)).build().unwrap();
        let url = format!("http://{address}/videoplayback");
        let check = |len| check_stream_end(&client, &url, SAFARI_UA, Some(len));
        assert_eq!(check(1_048_576), CandidateCheck::Refused);
        assert_eq!(check(1_048_576), CandidateCheck::Unreachable);
        // The empty body is shorter than the ten bytes that were asked for.
        assert_eq!(check(10), CandidateCheck::Refused);
        server.join().unwrap();
    }

    #[test]
    fn refreshed_url_must_serve_the_same_bytes() {
        let url = |sig: &str, itag: u32, clen: u32, xtags: &str| {
            format!("https://rr1.googlevideo.com/videoplayback?itag={itag}&clen={clen}&lmt=5&xtags={xtags}&sig={sig}")
        };
        let original = url("old", 140, 1000, "lang%3Did");
        let formats = |urls: Vec<String>| {
            let formats: Vec<_> = urls.into_iter().map(|url| json!({ "url": url })).collect();
            json!({ "streamingData": { "adaptiveFormats": formats } })
        };
        let same = url("new", 140, 1000, "lang%3Did");
        let val = formats(vec![
            url("new", 251, 1000, "lang%3Did"),
            url("new", 140, 1001, "lang%3Did"),
            url("new", 140, 1000, "lang%3Den"),
            same.clone(),
        ]);
        assert_eq!(find_same_format(&val, &original), Some(same));
        assert_eq!(find_same_format(&formats(vec![url("new", 251, 1000, "")]), &original), None);
        assert_eq!(find_same_format(&val, "https://example.invalid/audio"), None);
    }

    #[test]
    fn keeps_a_verified_session_longer_than_an_unverified_one() {
        let Some(fetched_at) = Instant::now().checked_sub(VISITOR_DATA_TTL * 2) else {
            return;
        };
        let session = |verified| VisitorSession { data: "v".into(), fetched_at, verified };
        assert!(!session(false).is_fresh());
        assert!(session(true).is_fresh());
    }

    #[test]
    fn parses_separate_video_and_audio_streams() {
        let video = |itag: u32, height: u32, codec: &str| {
            json!({
                "itag": itag,
                "mimeType": format!("video/mp4; codecs=\"{codec}\""),
                "height": height,
                "contentLength": "9000",
                "url": format!("https://rr1.googlevideo.com/videoplayback?itag={itag}")
            })
        };
        let audio = json!({
            "itag": 140,
            "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
            "bitrate": 128000,
            "contentLength": "1000",
            "url": "https://rr1.googlevideo.com/videoplayback?itag=140"
        });
        let response = |formats: Vec<Value>| {
            json!({
                "playabilityStatus": { "status": "OK" },
                "videoDetails": { "title": "Demo", "author": "Creator", "lengthSeconds": "90" },
                "streamingData": { "adaptiveFormats": formats }
            })
        };
        let found = parse_player_split_video_stream(&response(vec![
            video(137, 1080, "avc1.640028"),
            video(396, 360, "av01.0.01M.08"),
            video(134, 360, "avc1.4d401e"),
            video(160, 144, "avc1.4d400c"),
            audio.clone(),
        ]))
        .unwrap();
        assert!(found.video.stream_url.ends_with("itag=134"));
        assert_eq!(found.video.content_length, Some(9000));
        assert_eq!(found.video.mime_type, "video/mp4");
        assert_eq!(found.video.title, "Demo");
        assert!(found.audio.unwrap().stream_url.ends_with("itag=140"));

        // Without a small format, the least demanding larger one is used.
        let tall = parse_player_split_video_stream(&response(vec![
            video(137, 1080, "avc1.640028"),
            video(136, 720, "avc1.4d401f"),
            audio,
        ]))
        .unwrap();
        assert!(tall.video.stream_url.ends_with("itag=136"));
        assert!(parse_player_split_video_stream(&response(vec![video(134, 360, "avc1.4d401e")])).is_none());
    }

    #[test]
    fn related_videos_exclude_the_seed_and_non_video_lockups() {
        let response = json!({
            "contents": {"twoColumnWatchNextResults": {"secondaryResults": {"secondaryResults": {
                "results": [
                    {"lockupViewModel": {"contentId": "PL123456789012345", "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST"}},
                    {"lockupViewModel": {"contentId": "seed1234567"}},
                    {"lockupViewModel": {"contentId": "next1234567", "contentType": "LOCKUP_CONTENT_TYPE_VIDEO"}}
                ]
            }}}}
        });
        let items = parse_related_response(&response, "seed1234567");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "next1234567");
    }

    #[test]
    fn new_releases_keep_playable_videos_and_skip_albums() {
        let card = |endpoint: Value| json!({ "musicTwoRowItemRenderer": {
            "title": { "runs": [{ "text": "New Song" }] },
            "subtitle": { "runs": [
                { "text": "Artist", "navigationEndpoint": { "browseEndpoint": { "browseId": "UChAw2yfXS5hwAJWVosKuc5w" } } },
                { "text": " \u{2022} " },
                { "text": "5K views" },
            ] },
            "navigationEndpoint": endpoint,
        }});
        let video = card(json!({ "watchEndpoint": { "videoId": "ZZ2_NH52mVs" } }));
        let page = json!({ "gridRenderer": { "items": [
            card(json!({ "browseEndpoint": { "browseId": "MPREb_album" } })),
            video.clone(),
            video,
        ] } });
        let mut items = Vec::new();
        collect_music_video_cards(&page, &mut items);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "New Song");
        assert_eq!(items[0].uploader, "Artist");
        assert_eq!(items[0].url, "https://www.youtube.com/watch?v=ZZ2_NH52mVs");
        assert_eq!(items[0].channel_id, "UChAw2yfXS5hwAJWVosKuc5w");

        // A page that is gone or empty falls through to the next source.
        let gone = || Err("404".to_string());
        let empty = || Ok(Vec::new());
        let working = || Ok(items.clone());
        assert_eq!(first_with_tracks([&gone, &empty, &working]).unwrap().len(), 1);
        assert_eq!(first_with_tracks([&empty, &gone]).err().as_deref(), Some("404"));
    }

    #[test]
    fn chart_prefers_country_trending_and_uses_current_playlist_ids() {
        let chart_card = |title: &str, id: &str| json!({
            "musicTwoRowItemRenderer": {
                "title": {"runs": [{"text": title}]},
                "navigationEndpoint": {"browseEndpoint": {"browseId": id}}
            }
        });
        let daily = chart_card("Daily Top Music Videos - Global", "VLPLcurrentDaily");
        let trending = chart_card("Trending 20 Indonesia", "VLOLAKcurrentTrending");
        let live = chart_card("Top 100 Live Performances - Japan", "VLPLlive");
        let charts = |cards: Vec<Value>| json!({
            "contents": {"singleColumnBrowseResultsRenderer": {"tabs": [{
                "tabRenderer": {"content": {"sectionListRenderer": {"contents": [{
                    "musicCarouselShelfRenderer": {
                        "header": {"musicCarouselShelfBasicHeaderRenderer": {
                            "title": {"runs": [{"text": "Video charts"}]}
                        }},
                        "contents": cards
                    }
                }]}}}
            }]}}
        });
        assert_eq!(
            video_chart_id(&charts(vec![live.clone(), daily.clone(), trending])),
            Some("VLOLAKcurrentTrending")
        );
        assert_eq!(
            video_chart_id(&charts(vec![live.clone(), daily])),
            Some("VLPLcurrentDaily")
        );
        assert_eq!(video_chart_id(&charts(vec![live])), None);
    }

    #[test]
    fn parses_innertube_search_json() {
        let sample = json!({
            "contents": {
                "twoColumnSearchResultsRenderer": {
                    "primaryContents": {
                        "sectionListRenderer": {
                            "contents": [{
                                "itemSectionRenderer": {
                                    "contents": [{
                                        "videoRenderer": {
                                            "videoId": "dQw4w9WgXcQ",
                                            "title": { "runs": [{ "text": "Demo Song" }] },
                                            "ownerText": { "runs": [{ "text": "Demo Artist" }] },
                                            "lengthText": { "simpleText": "03:33" }
                                        }
                                    }]
                                }
                            }]
                        }
                    }
                }
            }
        });
        let (items, cont) = parse_search_response(&sample);
        assert!(cont.is_none());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "dQw4w9WgXcQ");
        assert_eq!(items[0].title, "Demo Song");
        assert_eq!(items[0].duration, 213);
    }

    #[test]
    fn parses_innertube_player_audio_prefers_mp4_high_and_low_bitrate() {
        let sample = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": {
                "title": "Test Track",
                "author": "Test Artist",
                "lengthSeconds": "215"
            },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "mimeType": "video/mp4; codecs=\"avc1.64001F\"",
                        "bitrate": 1500000,
                        "url": "https://example.invalid/video.mp4"
                    },
                    {
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"",
                        "averageBitrate": 49500,
                        "contentLength": "1849147",
                        "url": "https://example.invalid/audio_48k.m4a"
                    },
                    {
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 129493,
                        "contentLength": "4905628",
                        "url": "https://example.invalid/audio_129k.m4a"
                    },
                    {
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 72000,
                        "contentLength": "2538994",
                        "url": "https://example.invalid/audio_72k.webm"
                    },
                    {
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 145000,
                        "contentLength": "5014626",
                        "url": "https://example.invalid/audio_145k.webm"
                    },
                    {
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 256000,
                        "signatureCipher": "s=abc&url=https://example.invalid/ciphered"
                    }
                ]
            }
        });

        let hi = parse_player_audio_stream(&sample, true).expect("should parse high bitrate");
        assert_eq!(hi.stream_url, "https://example.invalid/audio_129k.m4a");
        assert_eq!(hi.mime_type, "audio/mp4");
        assert_eq!(hi.content_length, Some(4_905_628));
        assert_eq!(hi.title, "Test Track");
        assert_eq!(hi.uploader, "Test Artist");
        assert_eq!(hi.duration_secs, 215);

        let lo = parse_player_audio_stream(&sample, false).expect("should parse low bitrate");
        assert_eq!(lo.stream_url, "https://example.invalid/audio_48k.m4a");
        assert_eq!(lo.mime_type, "audio/mp4");
        assert_eq!(lo.content_length, Some(1_849_147));
    }

    #[test]
    fn builds_visionos_client_request_with_visitor_data_and_playability_refresh() {
        let req = build_player_client_request(PlayerClientKind::VisionOs, "zuPFcGSVqME", "CgtTEST123");
        assert_eq!(req.client_name_id, "101");
        assert_eq!(req.client_version, "1.02");
        assert!(req.ua.contains("Safari/605.1.15"));
        assert_eq!(req.payload.pointer("/context/client/clientName").and_then(|v| v.as_str()), Some("VISIONOS"));
        assert_eq!(req.payload.pointer("/context/client/osName").and_then(|v| v.as_str()), Some("visionOS"));
        assert_eq!(req.payload.pointer("/context/client/deviceModel").and_then(|v| v.as_str()), Some("RealityDevice17,1"));
        assert_eq!(req.payload.pointer("/context/client/visitorData").and_then(|v| v.as_str()), Some("CgtTEST123"));
        assert_eq!(
            req.payload
                .pointer("/playbackContext/contentPlaybackContext/html5Preference")
                .and_then(|v| v.as_str()),
            Some("HTML5_PREF_WANTS")
        );

        assert_eq!(probe_range_for_content_length(Some(14_563_241)), (262_144, 278_527));
        assert_eq!(probe_range_for_content_length(Some(100_000)), (0, 16_383));
        assert_eq!(probe_range_for_content_length(None), (0, 16_383));

        assert!(should_refresh_visitor_for_playability(&json!({"playabilityStatus": {"status": "UNPLAYABLE"}})));
        assert!(should_refresh_visitor_for_playability(&json!({"playabilityStatus": {"status": "LOGIN_REQUIRED"}})));
        assert!(!should_refresh_visitor_for_playability(&json!({"playabilityStatus": {"status": "OK"}})));
    }

    #[test]
    fn rejects_unplayable_or_cipher_only_player_response() {
        let blocked = json!({
            "playabilityStatus": { "status": "LOGIN_REQUIRED" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "mimeType": "audio/mp4",
                        "bitrate": 128000,
                        "url": "https://example.invalid/audio.m4a"
                    }
                ]
            }
        });
        assert!(parse_player_audio_stream(&blocked, true).is_none());

        let cipher_only = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "mimeType": "audio/mp4",
                        "bitrate": 128000,
                        "signatureCipher": "s=xyz&url=https://example.invalid/a.m4a"
                    }
                ]
            }
        });
        assert!(parse_player_audio_stream(&cipher_only, true).is_none());
    }

    #[test]
    fn parses_multi_audio_tracks_prefers_mp4_per_track_and_selects_preferred_lang() {
        let sample = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": {
                "title": "Multi-Audio Video",
                "author": "MrBeast",
                "lengthSeconds": "600"
            },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 145000,
                        "contentLength": "9000000",
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251&lang=en",
                        "audioTrack": {
                            "displayName": "English original",
                            "id": "en.4",
                            "audioIsDefault": true
                        }
                    },
                    {
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 129000,
                        "contentLength": "8000000",
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140&lang=en",
                        "audioTrack": {
                            "displayName": "English original",
                            "id": "en.4",
                            "audioIsDefault": true
                        }
                    },
                    {
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 140000,
                        "contentLength": "8800000",
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251&lang=id",
                        "audioTrack": {
                            "displayName": "Indonesian",
                            "id": "id.3",
                            "audioIsDefault": false
                        }
                    },
                    {
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 128000,
                        "contentLength": "7900000",
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140&lang=id",
                        "audioTrack": {
                            "displayName": "Indonesian",
                            "id": "id.3",
                            "audioIsDefault": false
                        }
                    },
                    {
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 128000,
                        "contentLength": "7800000",
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140&lang=es",
                        "audioTrack": {
                            "displayName": "Spanish (Latin America)",
                            "id": "es-419.3",
                            "audioIsDefault": false
                        }
                    }
                ]
            }
        });

        let def = parse_player_audio_stream_with_lang(&sample, true, "").expect("default track");
        assert_eq!(def.audio_tracks.len(), 3);
        assert_eq!(def.active_audio_track_id, "en.4");
        assert_eq!(def.stream_url, "https://rr1.googlevideo.com/videoplayback?itag=140&lang=en");
        assert_eq!(def.audio_tracks[0].id, "en.4");
        assert!(def.audio_tracks[0].is_default);
        assert!(def.audio_tracks.iter().all(|t| t.mime_type == "audio/mp4"));

        let id_pick = parse_player_audio_stream_with_lang(&sample, true, "id").expect("id track");
        assert_eq!(id_pick.active_audio_track_id, "id.3");
        assert_eq!(id_pick.stream_url, "https://rr1.googlevideo.com/videoplayback?itag=140&lang=id");

        let es_pick = parse_player_audio_stream_with_lang(&sample, true, "es").expect("es subtag");
        assert_eq!(es_pick.active_audio_track_id, "es-419.3");
        assert_eq!(es_pick.stream_url, "https://rr1.googlevideo.com/videoplayback?itag=140&lang=es");

        let fallback = parse_player_audio_stream_with_lang(&sample, true, "ja").expect("fallback");
        assert_eq!(fallback.active_audio_track_id, "en.4");
    }

    fn dubbed_response(tracks: &[(&str, &str, bool, &str)]) -> Value {
        let formats: Vec<Value> = tracks
            .iter()
            .map(|(id, name, default, tags)| {
                json!({
                    "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                    "averageBitrate": 128000,
                    "contentLength": "1000",
                    "url": format!("https://rr1.googlevideo.com/videoplayback?itag=140&id={id}&xtags={tags}"),
                    "audioTrack": { "id": id, "displayName": name, "audioIsDefault": default }
                })
            })
            .collect();
        json!({ "playabilityStatus": { "status": "OK" }, "streamingData": { "adaptiveFormats": formats } })
    }

    #[test]
    fn plays_the_original_audio_when_youtube_prefers_an_automatic_dub() {
        // What the ANDROID and IOS clients send for an Indonesian video.
        let val = dubbed_response(&[
            ("en-US.10", "English (US)", true, "acont%3Ddubbed-auto%3Alang%3Den-US"),
            ("id.4", "Indonesian original", false, "acont%3Doriginal%3Alang%3Did"),
        ]);
        let stream = parse_player_audio_stream_with_lang(&val, true, "").unwrap();
        assert_eq!(stream.active_audio_track_id, "id.4");
        assert_eq!(stream.audio_tracks[0].kind, AudioKind::Original);
        assert_eq!(stream.audio_tracks[1].kind, AudioKind::AutoDubbed);
        assert!(!stream.audio_tracks[1].is_default);
        // A dub only plays when its language was chosen.
        let dub = parse_player_audio_stream_with_lang(&val, true, "en").unwrap();
        assert_eq!(dub.active_audio_track_id, "en-US.10");
        let other = parse_player_audio_stream_with_lang(&val, true, "ja").unwrap();
        assert_eq!(other.active_audio_track_id, "id.4");
    }

    #[test]
    fn short_language_codes_do_not_match_other_names() {
        let val = dubbed_response(&[
            ("id.4", "Indonesian original", true, ""),
            ("ja.3", "Japanese", false, ""),
            ("fr.3", "French", false, ""),
        ]);
        for language in ["es", "en"] {
            let stream = parse_player_audio_stream_with_lang(&val, true, language).unwrap();
            assert_eq!(stream.active_audio_track_id, "id.4");
        }
    }

    #[test]
    fn finds_the_original_audio_in_the_manifest_when_only_dubs_are_direct() {
        let val = dubbed_response(&[("en-US.10", "English (US)", true, "acont%3Ddubbed-auto"), ("ja.10", "Japanese", false, "acont%3Ddubbed-auto")]);
        let mut stream = parse_player_audio_stream_with_lang(&val, true, "").unwrap();
        assert!(!has_original_track(&stream.audio_tracks));
        let manifest = r#"#EXT-X-MEDIA:URI="https://manifest.googlevideo.com/itag/234/sgoap/xtags%3Dacont%3Ddubbed-auto:lang%3Den-US/index.m3u8",TYPE=AUDIO,GROUP-ID="234",LANGUAGE="en-US",NAME="American English - dubbed-auto",YT-EXT-AUDIO-CONTENT-ID="en-US.10",DEFAULT=YES
#EXT-X-MEDIA:URI="https://manifest.googlevideo.com/itag/234/sgoap/xtags%3Dacont%3Doriginal:lang%3Did/index.m3u8",TYPE=AUDIO,GROUP-ID="234",LANGUAGE="id",NAME="Indonesia - original",YT-EXT-AUDIO-CONTENT-ID="id.4",DEFAULT=NO"#;
        let tracks = parse_hls_audio_tracks(manifest, true);
        assert_eq!(tracks.iter().map(|t| t.kind).collect::<Vec<_>>(), [AudioKind::Original, AudioKind::AutoDubbed]);
        apply_hls_tracks_if_richer(&mut stream, tracks, "");
        assert_eq!(stream.active_audio_track_id, "id.hls");
        assert!(stream.stream_url.contains("original"));
    }

    #[test]
    fn parses_hls_ext_x_media_audio_tracks_regardless_of_attribute_order() {
        let manifest = r#"#EXTM3U
#EXT-X-INDEPENDENT-SEGMENTS
#EXT-X-MEDIA:URI="https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/233/lang/en/index.m3u8",TYPE=AUDIO,GROUP-ID="233",NAME="English original",LANGUAGE="en",DEFAULT=YES,AUTOSELECT=YES
#EXT-X-MEDIA:URI="https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/lang/en/index.m3u8",TYPE=AUDIO,GROUP-ID="234",NAME="English original",LANGUAGE="en",DEFAULT=YES,AUTOSELECT=YES
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="233",NAME="Indonesian",LANGUAGE="id",DEFAULT=NO,AUTOSELECT=YES,URI="https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/233/lang/id/index.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="234",NAME="Indonesian",LANGUAGE="id",DEFAULT=NO,AUTOSELECT=YES,URI="https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/lang/id/index.m3u8"
#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",NAME="English",LANGUAGE="en",URI="https://manifest.googlevideo.com/api/manifest/hls_timedtext_playlist/index.m3u8"
"#;

        let hi = parse_hls_audio_tracks(manifest, true);
        assert_eq!(hi.len(), 2);
        assert_eq!(hi[0].display_name, "English original");
        assert_eq!(hi[0].lang_code, "en");
        assert!(hi[0].is_default);
        assert!(hi[0].url.contains("/itag/234/"));
        assert!(hi[0].content_length.is_none());
        assert_eq!(hi[1].display_name, "Indonesian");
        assert_eq!(hi[1].lang_code, "id");
        assert!(!hi[1].is_default);
        assert!(hi[1].url.contains("/itag/234/"));

        let lo = parse_hls_audio_tracks(manifest, false);
        assert_eq!(lo.len(), 2);
        assert!(lo[0].url.contains("/itag/233/"));
        assert!(lo[1].url.contains("/itag/233/"));

        let mut visionos_single = FastAudioStream {
            stream_url: "https://rr1.googlevideo.com/videoplayback?itag=140".to_string(),
            title: "Multi".to_string(),
            uploader: "MrBeast".to_string(),
            duration_secs: 600,
            content_length: Some(8_000_000),
            mime_type: "audio/mp4".to_string(),
            user_agent: SAFARI_UA.to_string(),
            active_audio_track_id: "en.4".to_string(),
            audio_tracks: vec![AudioTrackOption {
                id: "en.4".to_string(),
                display_name: "English original".to_string(),
                lang_code: "en".to_string(),
                kind: AudioKind::Original,
                is_default: true,
                url: "https://rr1.googlevideo.com/videoplayback?itag=140".to_string(),
                content_length: Some(8_000_000),
                mime_type: "audio/mp4".to_string(),
            }],
        };

        apply_hls_tracks_if_richer(&mut visionos_single, hi, "id");
        assert_eq!(visionos_single.audio_tracks.len(), 2);
        assert_eq!(visionos_single.active_audio_track_id, "id.hls");
        assert!(visionos_single.stream_url.contains("/lang/id/"));
    }

    #[test]
    fn detects_signed_youtube_url_expiry_proactively() {
        let now = 1_700_000_000u64;
        let expiring_soon =
            "https://rr1---sn-demo.googlevideo.com/videoplayback?itag=140&expire=1700000120&ei=abc";
        let fresh =
            "https://rr1---sn-demo.googlevideo.com/videoplayback?itag=140&expire=1700007200&ei=abc";
        let already_expired =
            "https://rr1---sn-demo.googlevideo.com/videoplayback?itag=140&expire=1699999900";
        let hls_expiring =
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/expire/1700000050/itag/234/index.m3u8";
        let no_expire = "http://127.0.0.1:50000/stream/s1.m4a";

        assert!(url_expires_within_secs_at(expiring_soon, 180, now));
        assert!(url_expires_within_secs_at(expiring_soon, 120, now));
        assert!(!url_expires_within_secs_at(expiring_soon, 60, now));
        assert!(!url_expires_within_secs_at(fresh, 600, now));
        assert!(url_expires_within_secs_at(already_expired, 0, now));
        assert!(url_expires_within_secs_at(hls_expiring, 60, now));
        assert!(!url_expires_within_secs_at(no_expire, 3600, now));
        assert!(url_expires_within_secs(
            "https://rr1.googlevideo.com/videoplayback?expire=1000",
            60
        ));
        assert!(!url_expires_within_secs(no_expire, 60));
    }

    #[test]
    fn parses_channel_identifiers_html_and_paginated_responses() {
        assert_eq!(
            extract_direct_channel_browse_id("UCX6OQ3DkcsbYNE6H8uQQuVA"),
            Some("UCX6OQ3DkcsbYNE6H8uQQuVA".to_string())
        );
        assert_eq!(
            extract_direct_channel_browse_id(
                "https://www.youtube.com/channel/UCX6OQ3DkcsbYNE6H8uQQuVA/videos"
            ),
            Some("UCX6OQ3DkcsbYNE6H8uQQuVA".to_string())
        );
        assert_eq!(extract_direct_channel_browse_id("@MrBeast"), None);
        assert_eq!(
            build_channel_handle_url("@MrBeast"),
            Some("https://www.youtube.com/@MrBeast".to_string())
        );
        assert_eq!(
            build_channel_handle_url("https://www.youtube.com/@MrBeast"),
            Some("https://www.youtube.com/@MrBeast".to_string())
        );

        let html = r#"<html><script>var x = {"browseId":"UCX6OQ3DkcsbYNE6H8uQQuVA"};</script></html>"#;
        assert_eq!(
            extract_browse_id_from_html(html),
            Some("UCX6OQ3DkcsbYNE6H8uQQuVA".to_string())
        );

        let initial_page = json!({
            "header": { "c4TabbedHeaderRenderer": { "title": "MrBeast" } },
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "title": "Videos",
                            "selected": true,
                            "content": {
                                "richGridRenderer": {
                                    "contents": [
                                        {
                                            "richItemRenderer": {
                                                "content": {
                                                    "videoRenderer": {
                                                        "videoId": "vid11111111",
                                                        "title": { "runs": [{ "text": "First Video" }] },
                                                        "lengthText": { "simpleText": "10:05" }
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "continuationItemRenderer": {
                                                "continuationEndpoint": {
                                                    "continuationCommand": { "token": "CONT_TOKEN_PAGE2" }
                                                }
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }]
                }
            }
        });
        let (items, cont) = parse_channel_videos_response(&initial_page, "UCX6OQ3DkcsbYNE6H8uQQuVA");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "vid11111111");
        assert_eq!(items[0].uploader, "MrBeast");
        assert_eq!(items[0].channel_id, "UCX6OQ3DkcsbYNE6H8uQQuVA");
        assert_eq!(cont.as_deref(), Some("CONT_TOKEN_PAGE2"));

        let cont_page = json!({
            "onResponseReceivedActions": [{
                "appendContinuationItemsAction": {
                    "continuationItems": [
                        {
                            "richItemRenderer": {
                                "content": {
                                    "lockupViewModel": {
                                        "contentId": "vid22222222",
                                        "metadata": {
                                            "lockupMetadataViewModel": {
                                                "title": { "content": "Second Video" }
                                            }
                                        },
                                        "contentImage": {
                                            "thumbnailViewModel": {
                                                "overlays": [{
                                                    "thumbnailBottomOverlayViewModel": {
                                                        "badges": [{
                                                            "thumbnailBadgeViewModel": { "text": "4:20" }
                                                        }]
                                                    }
                                                }]
                                            }
                                        }
                                    }
                                }
                            }
                        },
                        {
                            "continuationItemRenderer": {
                                "continuationEndpoint": {
                                    "continuationCommand": { "token": "CONT_TOKEN_PAGE3" }
                                }
                            }
                        }
                    ]
                }
            }]
        });
        let (items2, cont2) = parse_channel_videos_response(&cont_page, "UCX6OQ3DkcsbYNE6H8uQQuVA");
        assert_eq!(items2.len(), 1);
        assert_eq!(items2[0].id, "vid22222222");
        assert_eq!(items2[0].title, "Second Video");
        assert_eq!(items2[0].duration, 260);
        assert_eq!(cont2.as_deref(), Some("CONT_TOKEN_PAGE3"));
    }

    #[test]
    fn parses_muxed_mp4_video_stream_and_validates_video_hls_manifest() {
        let sample = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": {
                "title": "Demo Video",
                "author": "Demo Creator",
                "lengthSeconds": "125"
            },
            "streamingData": {
                "formats": [
                    {
                        "itag": 18,
                        "mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"",
                        "height": 360,
                        "bitrate": 500000,
                        "contentLength": "8000000",
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=18"
                    },
                    {
                        "itag": 22,
                        "mimeType": "video/mp4; codecs=\"avc1.64001F, mp4a.40.2\"",
                        "height": 720,
                        "bitrate": 2200000,
                        "contentLength": "28000000",
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=22"
                    },
                    {
                        "itag": 37,
                        "mimeType": "video/mp4",
                        "height": 1080,
                        "bitrate": 4000000,
                        "signatureCipher": "s=abc&url=https://rr1.googlevideo.com/ciphered"
                    }
                ]
            }
        });
        let vid = parse_player_muxed_video_stream(&sample).expect("should parse muxed video");
        assert_eq!(vid.stream_url, "https://rr1.googlevideo.com/videoplayback?itag=22");
        assert_eq!(vid.mime_type, "video/mp4");
        assert_eq!(vid.title, "Demo Video");
        assert_eq!(vid.duration_secs, 125);
    }

    #[test]
    fn collects_playlist_lockup_view_models_and_skips_non_videos() {
        let playlist_browse = json!({
            "contents": {
                "items": [
                    {
                        "lockupViewModel": {
                            "contentId": "Ddm7VUgw5Vw",
                            "contentType": "LOCKUP_CONTENT_TYPE_VIDEO",
                            "metadata": {
                                "lockupMetadataViewModel": {
                                    "title": { "content": "Chart Hit 1" },
                                    "metadata": {
                                        "contentMetadataViewModel": {
                                            "metadataRows": [{
                                                "metadataParts": [{
                                                    "text": { "content": "Play DMF" }
                                                }]
                                            }]
                                        }
                                    }
                                }
                            },
                            "contentImage": {
                                "thumbnailViewModel": {
                                    "overlays": [{
                                        "thumbnailBottomOverlayViewModel": {
                                            "badges": [{
                                                "thumbnailBadgeViewModel": { "text": "2:58" }
                                            }]
                                        }
                                    }]
                                }
                            }
                        }
                    },
                    {
                        "lockupViewModel": {
                            "contentId": "PL4fGSI1pDJn6puJdseH2Rt9sMvt9E2M4i",
                            "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST",
                            "metadata": {
                                "lockupMetadataViewModel": {
                                    "title": { "content": "Not A Video" }
                                }
                            }
                        }
                    },
                    {
                        "playlistPanelVideoRenderer": {
                            "videoId": "dQw4w9WgXcQ",
                            "title": { "simpleText": "Panel Song" },
                            "shortBylineText": { "runs": [{ "text": "Rick Astley" }] },
                            "lengthText": { "simpleText": "3:33" }
                        }
                    }
                ]
            }
        });

        let mut out = Vec::new();
        collect_video_renderers(&playlist_browse, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].id, "Ddm7VUgw5Vw");
        assert_eq!(out[0].title, "Chart Hit 1");
        assert_eq!(out[0].uploader, "Play DMF");
        assert_eq!(out[0].duration, 178);
        assert_eq!(out[1].id, "dQw4w9WgXcQ");
        assert_eq!(out[1].title, "Panel Song");
        assert_eq!(out[1].uploader, "Rick Astley");
    }
}
