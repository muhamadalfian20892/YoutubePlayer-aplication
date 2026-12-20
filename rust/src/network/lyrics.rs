use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;

use crate::core::constants::{APP_NAME, APP_VERSION};
use crate::core::utils::clean_title_for_lyrics;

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

#[derive(Debug, Clone)]
pub struct LyricsResult {
    pub title: String,
    pub artist: String,
    pub lyrics: String,
}

pub fn search_lyrics(title: &str, artist: &str) -> Result<LyricsResult, String> {
    let clean_title = clean_title_for_lyrics(title);
    let clean_artist = artist.trim();
    if clean_title.is_empty() {
        return Err("Please enter a song title.".to_string());
    }

    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(format!("{}/{}", APP_NAME, APP_VERSION))
        .build()
        .map_err(|e| e.to_string())?;

    // 1. Exact lookup on LRCLIB when artist is known.
    if !clean_artist.is_empty() {
        if let Ok(resp) = client
            .get("https://lrclib.net/api/get")
            .query(&[("track_name", clean_title.as_str()), ("artist_name", clean_artist)])
            .send()
        {
            if resp.status().is_success() {
                if let Ok(rec) = resp.json::<LrcLibRecord>() {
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
        }
    }

    // 2. Fuzzy search on LRCLIB.
    let q = if clean_artist.is_empty() {
        clean_title.clone()
    } else {
        format!("{} {}", clean_artist, clean_title)
    };
    let resp = client
        .get("https://lrclib.net/api/search")
        .query(&[("q", q.as_str())])
        .send()
        .map_err(|e| format!("Lyrics request failed: {}", e))?;

    if resp.status().is_success() {
        if let Ok(records) = resp.json::<Vec<LrcLibRecord>>() {
            for rec in records {
                if let Some(text) = rec.plain_lyrics.or(rec.synced_lyrics) {
                    if !text.trim().is_empty() {
                        return Ok(LyricsResult {
                            title: rec.track_name.unwrap_or_else(|| clean_title.clone()),
                            artist: rec.artist_name.unwrap_or_else(|| clean_artist.to_string()),
                            lyrics: text,
                        });
                    }
                }
            }
        }
    }

    Err("Song lyrics not found.".to_string())
}
