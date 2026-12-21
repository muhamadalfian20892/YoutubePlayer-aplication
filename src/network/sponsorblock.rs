use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct SponsorSegment {
    pub start_ms: i64,
    pub end_ms: i64,
    pub category: String,
}

#[derive(Deserialize)]
struct RawSegment {
    segment: [f64; 2],
    #[serde(default)]
    category: String,
}

pub fn fetch_segments(video_id: &str) -> Vec<SponsorSegment> {
    if video_id.trim().is_empty() {
        return Vec::new();
    }
    let Ok(client) = Client::builder().timeout(Duration::from_secs(5)).build() else {
        return Vec::new();
    };
    let url = format!(
        "https://sponsor.ajay.app/api/skipSegments?videoID={}&categories=[\"sponsor\",\"selfpromo\",\"interaction\"]",
        video_id.trim()
    );
    let Ok(resp) = client.get(&url).send() else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(raw) = resp.json::<Vec<RawSegment>>() else {
        return Vec::new();
    };
    raw.into_iter()
        .map(|s| SponsorSegment {
            start_ms: (s.segment[0] * 1000.0) as i64,
            end_ms: (s.segment[1] * 1000.0) as i64,
            category: s.category,
        })
        .collect()
}

pub fn active_segment_end(segments: &[SponsorSegment], pos_ms: i64) -> Option<(i64, &str)> {
    for seg in segments {
        if pos_ms >= seg.start_ms && pos_ms < seg.end_ms - 500 {
            return Some((seg.end_ms, seg.category.as_str()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_active_sponsor_segment() {
        let segs = vec![SponsorSegment {
            start_ms: 10_000,
            end_ms: 25_000,
            category: "sponsor".into(),
        }];
        assert_eq!(active_segment_end(&segs, 12_000), Some((25_000, "sponsor")));
        assert_eq!(active_segment_end(&segs, 26_000), None);
    }
}
