use std::collections::HashSet;
use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;

use crate::core::constants::{APP_NAME, APP_VERSION};
use crate::core::utils::clean_title_for_lyrics;

const MAX_LYRICS_CANDIDATES: usize = 15;

#[derive(Deserialize)]
struct LrcLibRecord {
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
    #[serde(rename = "trackName")]
    track_name: Option<String>,
    #[serde(rename = "artistName")]
    artist_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricsResult {
    pub title: String,
    pub artist: String,
    pub lyrics: String,
}

fn lyrics_http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(format!("{}/{}", APP_NAME, APP_VERSION))
        .build()
        .map_err(|e| e.to_string())
}

fn get_json_with_retry<T: serde::de::DeserializeOwned>(
    client: &Client,
    url: &str,
    query: &[(&str, &str)],
) -> Result<T, String> {
    let mut last_err = String::new();
    for attempt in 0..2 {
        match client.get(url).query(query).send() {
            Ok(resp) => match resp.error_for_status() {
                Ok(ok_resp) => match ok_resp.bytes() {
                    Ok(bytes) if !bytes.is_empty() => match serde_json::from_slice::<T>(&bytes) {
                        Ok(parsed) => return Ok(parsed),
                        Err(e) => last_err = format!("Invalid lyrics response: {}", e),
                    },
                    Ok(_) => last_err = "Lyrics service returned an empty response.".to_string(),
                    Err(e) => last_err = format!("Failed reading lyrics response: {}", e),
                },
                Err(e) => {
                    let retryable = e
                        .status()
                        .map(|s| s.is_server_error() || s.as_u16() == 429)
                        .unwrap_or(true);
                    last_err = format!("Lyrics HTTP error: {}", e);
                    if !retryable {
                        return Err(last_err);
                    }
                }
            },
            Err(e) => last_err = format!("Lyrics request failed: {}", e),
        }
        if attempt == 0 {
            std::thread::sleep(Duration::from_millis(120));
        }
    }
    Err(last_err)
}

fn extract_lyrics_candidates(
    records: Vec<LrcLibRecord>,
    fallback_title: &str,
    fallback_artist: &str,
) -> Vec<LyricsResult> {
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut out: Vec<LyricsResult> = Vec::new();

    for rec in records {
        let Some(text) = rec.plain_lyrics.or(rec.synced_lyrics) else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }
        let title = rec
            .track_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_title)
            .to_string();
        let artist = rec
            .artist_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_artist)
            .to_string();
        let key = (title.to_ascii_lowercase(), artist.to_ascii_lowercase());
        if !seen.insert(key) {
            continue;
        }
        out.push(LyricsResult {
            title,
            artist,
            lyrics: text,
        });
        if out.len() >= MAX_LYRICS_CANDIDATES {
            break;
        }
    }

    out
}

pub fn search_lyrics_candidates(title: &str) -> Result<Vec<LyricsResult>, String> {
    let clean_title = clean_title_for_lyrics(title);
    if clean_title.is_empty() {
        return Err("Please enter a song title.".to_string());
    }

    let client = lyrics_http_client()?;
    let records: Vec<LrcLibRecord> = get_json_with_retry(
        &client,
        "https://lrclib.net/api/search",
        &[("q", clean_title.as_str())],
    )?;

    let candidates = extract_lyrics_candidates(records, &clean_title, "Unknown Artist");
    if candidates.is_empty() {
        return Err("Song lyrics not found.".to_string());
    }
    Ok(candidates)
}

/// Auto-generated YouTube channels are named after the artist, with " - Topic" at the end.
fn clean_artist_name(artist: &str) -> &str {
    let artist = artist.trim();
    artist.strip_suffix(" - Topic").unwrap_or(artist).trim()
}

/// Searches to try in order. The artist is often just the channel, for example a record label, which
/// would rule out every match. A title that already names the artist is enough on its own.
fn lyrics_queries(clean_title: &str, clean_artist: &str) -> Vec<String> {
    if clean_artist.is_empty() {
        return vec![clean_title.to_string()];
    }
    let mut queries = vec![format!("{} {}", clean_artist, clean_title)];
    if [" - ", " – ", " — ", " | "].iter().any(|separator| clean_title.contains(separator)) {
        queries.push(clean_title.to_string());
    }
    queries
}

pub fn search_lyrics(title: &str, artist: &str) -> Result<LyricsResult, String> {
    let clean_title = clean_title_for_lyrics(title);
    let clean_artist = clean_artist_name(artist);
    if clean_title.is_empty() {
        return Err("Please enter a song title.".to_string());
    }

    let client = lyrics_http_client()?;

    // 1. Exact lookup on LRCLIB when artist is known.
    if !clean_artist.is_empty() {
        if let Ok(rec) = get_json_with_retry::<LrcLibRecord>(
            &client,
            "https://lrclib.net/api/get",
            &[("track_name", clean_title.as_str()), ("artist_name", clean_artist)],
        ) {
            if let Some(text) = rec.plain_lyrics.or(rec.synced_lyrics) {
                if !text.trim().is_empty() {
                    return Ok(LyricsResult {
                        title: rec.track_name.unwrap_or(clean_title),
                        artist: rec.artist_name.unwrap_or_else(|| clean_artist.to_string()),
                        lyrics: text,
                    });
                }
            }
        }
    }

    // 2. Fuzzy search on LRCLIB.
    let fallback_artist = if clean_artist.is_empty() {
        "Unknown Artist"
    } else {
        clean_artist
    };
    for query in lyrics_queries(&clean_title, clean_artist) {
        let records: Vec<LrcLibRecord> = get_json_with_retry(
            &client,
            "https://lrclib.net/api/search",
            &[("q", query.as_str())],
        )?;
        let mut candidates = extract_lyrics_candidates(records, &clean_title, fallback_artist);
        if !candidates.is_empty() {
            return Ok(candidates.remove(0));
        }
    }

    Err("Song lyrics not found.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lyrics_search_does_not_depend_on_the_channel_name() {
        assert_eq!(clean_artist_name(" Dewa 19 - Topic "), "Dewa 19");
        assert_eq!(clean_artist_name("Topic"), "Topic");
        assert_eq!(
            lyrics_queries("Mahalini - Sial", "HITS Records"),
            ["HITS Records Mahalini - Sial", "Mahalini - Sial"]
        );
        // A bare title could match any song, so it is never searched without its artist.
        assert_eq!(lyrics_queries("Kangen", "Dewa 19"), ["Dewa 19 Kangen"]);
        assert_eq!(lyrics_queries("Kangen", ""), ["Kangen"]);
    }

    #[test]
    fn extract_lyrics_candidates_deduplicates_skips_empty_and_caps_at_15() {
        let mut records = vec![
            LrcLibRecord {
                plain_lyrics: Some("   ".to_string()),
                synced_lyrics: None,
                track_name: Some("Empty".to_string()),
                artist_name: Some("Nobody".to_string()),
            },
            LrcLibRecord {
                plain_lyrics: Some("Line 1\nLine 2".to_string()),
                synced_lyrics: None,
                track_name: Some("Kangen".to_string()),
                artist_name: Some("Dewa 19".to_string()),
            },
            LrcLibRecord {
                plain_lyrics: None,
                synced_lyrics: Some("[00:01.00] Duplicate".to_string()),
                track_name: Some("kangen".to_string()),
                artist_name: Some("dewa 19".to_string()),
            },
        ];
        for i in 0..20 {
            records.push(LrcLibRecord {
                plain_lyrics: None,
                synced_lyrics: Some(format!("[00:01.00] Verse {}", i)),
                track_name: Some(format!("Song {}", i)),
                artist_name: Some(format!("Artist {}", i)),
            });
        }

        let candidates = extract_lyrics_candidates(records, "Fallback", "Unknown Artist");
        assert_eq!(candidates.len(), MAX_LYRICS_CANDIDATES);
        assert_eq!(candidates[0].title, "Kangen");
        assert_eq!(candidates[0].artist, "Dewa 19");
        assert_eq!(candidates[1].title, "Song 0");
    }

    #[test]
    fn search_lyrics_candidates_rejects_empty_title() {
        let err = search_lyrics_candidates("   ").unwrap_err();
        assert!(err.contains("song title"));
    }
}
