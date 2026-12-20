use std::sync::OnceLock;
use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::{json, Value};

use crate::core::settings::TrackItem;
use crate::core::utils::parse_duration_str;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

static SHARED_CLIENT: OnceLock<Client> = OnceLock::new();
static FAST_PLAYER_CLIENT: OnceLock<Client> = OnceLock::new();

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
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    let _ = FAST_PLAYER_CLIENT.set(client);
    Ok(FAST_PLAYER_CLIENT.get().expect("player client initialized"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastAudioStream {
    pub stream_url: String,
    pub title: String,
    pub uploader: String,
    pub duration_secs: u64,
}

/// Parses an InnerTube `/youtubei/v1/player` JSON payload and extracts the best
/// direct (non-ciphered) audio stream URL and basic metadata.
pub fn parse_player_audio_stream(val: &Value, prefer_high_bitrate: bool) -> Option<FastAudioStream> {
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

    struct Candidate<'a> {
        url: &'a str,
        bitrate: u64,
        preferred_container: bool,
    }

    let mut candidates: Vec<Candidate<'_>> = Vec::new();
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
        let mime_low = mime.to_ascii_lowercase();
        if !mime_low.starts_with("audio/") {
            continue;
        }
        let preferred_container =
            mime_low.starts_with("audio/mp4") || mime_low.starts_with("audio/webm");
        let bitrate = fmt
            .get("averageBitrate")
            .or_else(|| fmt.get("bitrate"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        candidates.push(Candidate {
            url,
            bitrate,
            preferred_container,
        });
    }

    if candidates.is_empty() {
        return None;
    }

    let chosen = if prefer_high_bitrate {
        candidates.into_iter().max_by_key(|c| (c.preferred_container, c.bitrate))?
    } else {
        let low_tier: Vec<Candidate<'_>> = candidates
            .iter()
            .filter(|c| c.bitrate > 0 && c.bitrate <= 96_000)
            .map(|c| Candidate {
                url: c.url,
                bitrate: c.bitrate,
                preferred_container: c.preferred_container,
            })
            .collect();
        if !low_tier.is_empty() {
            low_tier
                .into_iter()
                .max_by_key(|c| (c.preferred_container, c.bitrate))?
        } else {
            candidates
                .into_iter()
                .min_by_key(|c| (!c.preferred_container, c.bitrate))?
        }
    };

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
        stream_url: chosen.url.to_string(),
        title,
        uploader,
        duration_secs,
    })
}

/// Fast pure-Rust InnerTube `/youtubei/v1/player` audio stream resolver.
/// Tries IOS, ANDROID, and TVHTML5_SIMPLY_EMBEDDED_PLAYER clients in sequence
/// to obtain a direct audio stream URL without spawning yt-dlp.exe.
pub fn resolve_audio_stream_fast(
    video_id: &str,
    prefer_high_bitrate: bool,
) -> Result<FastAudioStream, String> {
    let client = fast_player_client()?;
    let profiles: [(&str, Value); 3] = [
        (
            "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
            json!({
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true,
                "context": {
                    "client": {
                        "clientName": "IOS",
                        "clientVersion": "20.10.4",
                        "deviceMake": "Apple",
                        "deviceModel": "iPhone16,2",
                        "osName": "iPhone",
                        "osVersion": "18.3.2.22D82",
                        "hl": "en",
                        "gl": "US"
                    }
                }
            }),
        ),
        (
            "com.google.android.youtube/20.10.38 (Linux; U; Android 11) gzip",
            json!({
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true,
                "context": {
                    "client": {
                        "clientName": "ANDROID",
                        "clientVersion": "20.10.38",
                        "androidSdkVersion": 30,
                        "osName": "Android",
                        "osVersion": "11",
                        "hl": "en",
                        "gl": "US"
                    }
                }
            }),
        ),
        (
            UA,
            json!({
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true,
                "context": {
                    "client": {
                        "clientName": "TVHTML5_SIMPLY_EMBEDDED_PLAYER",
                        "clientVersion": "2.0",
                        "hl": "en",
                        "gl": "US"
                    },
                    "thirdParty": {
                        "embedUrl": "https://www.youtube.com/"
                    }
                }
            }),
        ),
    ];

    let mut last_err = String::from("No direct InnerTube audio stream available");
    for (ua, payload) in profiles {
        let resp = match client
            .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
            .header("User-Agent", ua)
            .header("Accept-Language", "en-US,en;q=0.9")
            .json(&payload)
            .send()
        {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("InnerTube player request failed: {}", e);
                continue;
            }
        };
        let ok_resp = match resp.error_for_status() {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("InnerTube player HTTP error: {}", e);
                continue;
            }
        };
        let val: Value = match ok_resp.json() {
            Ok(v) => v,
            Err(e) => {
                last_err = format!("InnerTube player JSON error: {}", e);
                continue;
            }
        };
        if let Some(stream) = parse_player_audio_stream(&val, prefer_high_bitrate) {
            return Ok(stream);
        }
    }

    Err(last_err)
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

    let resp = client
        .post("https://www.youtube.com/youtubei/v1/search")
        .header("Accept-Language", "en-US,en;q=0.9")
        .json(&payload)
        .send()
        .map_err(|e| format!("Search request failed: {}", e))?;

    let val: Value = resp
        .error_for_status()
        .map_err(|e| format!("Search HTTP error: {}", e))?
        .json()
        .map_err(|e| format!("Invalid search response: {}", e))?;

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

    if let Ok(resp) = client
        .post("https://music.youtube.com/youtubei/v1/search")
        .header("Origin", "https://music.youtube.com")
        .json(&payload)
        .send()
    {
        if let Ok(ok_resp) = resp.error_for_status() {
            if let Ok(val) = ok_resp.json::<Value>() {
                let items = parse_ytmusic_response(&val);
                if !items.is_empty() {
                    return Ok((items, None));
                }
            }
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
    let resp = client
        .post("https://www.youtube.com/youtubei/v1/next")
        .json(&payload)
        .send()
        .map_err(|e| format!("Related request failed: {}", e))?;
    let val: Value = resp
        .error_for_status()
        .map_err(|e| format!("Related HTTP error: {}", e))?
        .json()
        .map_err(|e| format!("Invalid related response: {}", e))?;

    Ok(parse_related_response(&val, video_id))
}

pub fn fetch_channel_videos(channel_id: &str) -> Result<Vec<TrackItem>, String> {
    let browse_id = if channel_id.starts_with("UC") {
        channel_id.to_string()
    } else if let Some(idx) = channel_id.find("/channel/") {
        channel_id[idx + 9..]
            .split(['/', '?', '&'])
            .next()
            .unwrap_or("")
            .to_string()
    } else {
        return Err("Unsupported channel identifier".to_string());
    };
    if browse_id.is_empty() {
        return Err("Missing channel ID".to_string());
    }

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
        "browseId": browse_id,
        "params": "EgZ2aWRlb3PyBgQKAjoA"
    });
    let resp = client
        .post("https://www.youtube.com/youtubei/v1/browse")
        .json(&payload)
        .send()
        .map_err(|e| format!("Channel browse failed: {}", e))?;
    let val: Value = resp
        .error_for_status()
        .map_err(|e| format!("Channel HTTP error: {}", e))?
        .json()
        .map_err(|e| format!("Invalid channel JSON: {}", e))?;

    let mut out = Vec::new();
    collect_video_renderers(&val, &mut out);
    Ok(out)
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

    let browse_id = if list_id.starts_with("VL") {
        list_id
    } else {
        format!("VL{}", list_id)
    };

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
        "browseId": browse_id
    });
    let resp = client
        .post("https://www.youtube.com/youtubei/v1/browse")
        .json(&payload)
        .send()
        .map_err(|e| format!("Playlist browse failed: {}", e))?;
    let val: Value = resp
        .error_for_status()
        .map_err(|e| format!("Playlist HTTP error: {}", e))?
        .json()
        .map_err(|e| format!("Invalid playlist JSON: {}", e))?;

    let mut out = Vec::new();
    collect_video_renderers(&val, &mut out);
    Ok(out)
}

fn runs_text(val: &Value) -> String {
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
    let channel_id = vr
        .pointer("/ownerText/runs/0/navigationEndpoint/browseEndpoint/browseId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let channel_url = if !channel_id.is_empty() {
        format!("https://www.youtube.com/channel/{}", channel_id)
    } else {
        String::new()
    };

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
        if let Some(lockup) = r.get("lockupViewModel") {
            let Some(cid) = lockup.get("contentId").and_then(|v| v.as_str()) else {
                continue;
            };
            if !seen.insert(cid.to_string()) {
                continue;
            }
            let title = lockup
                .pointer("/metadata/lockupMetadataViewModel/title/content")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown Title")
                .to_string();
            let uploader = lockup
                .pointer("/metadata/lockupMetadataViewModel/metadata/contentMetadataViewModel/metadataRows/0/metadataParts/0/text/content")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown Artist")
                .to_string();
            let duration_str = lockup
                .pointer("/contentImage/thumbnailViewModel/overlays/0/thumbnailBottomOverlayViewModel/badges/0/thumbnailBadgeViewModel/text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            items.push(TrackItem {
                id: cid.to_string(),
                title,
                uploader,
                url: format!("https://www.youtube.com/watch?v={}", cid),
                duration: parse_duration_str(&duration_str),
                duration_string: duration_str,
                channel_id: String::new(),
                channel_url: String::new(),
                timestamp: String::new(),
                source: "youtube".to_string(),
            });
        } else if let Some(compact) = r.get("compactVideoRenderer") {
            if let Some(track) = parse_video_renderer(compact) {
                if seen.insert(track.id.clone()) {
                    items.push(track);
                }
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

fn collect_video_renderers(val: &Value, out: &mut Vec<TrackItem>) {
    match val {
        Value::Object(map) => {
            for key in ["videoRenderer", "playlistVideoRenderer", "gridVideoRenderer"] {
                if let Some(vr) = map.get(key) {
                    if let Some(track) = parse_video_renderer(vr) {
                        if !out.iter().any(|t| t.id == track.id) {
                            out.push(track);
                        }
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
    fn parses_innertube_player_audio_high_and_low_bitrate() {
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
                        "bitrate": 49500,
                        "url": "https://example.invalid/audio_48k.m4a"
                    },
                    {
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 72000,
                        "url": "https://example.invalid/audio_72k.webm"
                    },
                    {
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 145000,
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
        assert_eq!(hi.stream_url, "https://example.invalid/audio_145k.webm");
        assert_eq!(hi.title, "Test Track");
        assert_eq!(hi.uploader, "Test Artist");
        assert_eq!(hi.duration_secs, 215);

        let lo = parse_player_audio_stream(&sample, false).expect("should parse low bitrate");
        assert_eq!(lo.stream_url, "https://example.invalid/audio_72k.webm");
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
}
