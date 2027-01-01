//! The endless Shorts feed.
//!
//! [`Loader`] keeps a few Shorts ready ahead of the one that is playing: found, resolved, and with
//! their sound already in memory. Scrolling to one of them starts it without asking YouTube first.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use serde_json::{json, Value};

use super::ytdlp::{self, ResolvedStream};
use super::{account, innertube, stream_proxy};
use crate::core::settings::TrackItem;

/// How many Shorts are prepared ahead of the one that is playing.
pub const AHEAD: usize = 4;
/// Two can be prepared at once, so scrolling quickly does not run out of them.
const WORKERS: usize = 2;
/// Pages without a new Short that are skipped before giving up. YouTube often repeats some.
const MAX_REPEATED_PAGES: usize = 6;
/// Shorts that cannot be played are skipped, but this many in a row mean that something else is wrong.
const MAX_FAILURES: usize = 8;

const ERR_NO_SHORTS: &str = "YouTube did not send any Shorts. Try again in a moment.";

/// A Short that can start right away.
#[derive(Debug, Clone)]
pub struct Short {
    pub track: TrackItem,
    pub stream: ResolvedStream,
}

#[derive(Debug, Clone, Default)]
pub struct AudioChoice {
    pub high_bitrate: bool,
    pub language: String,
}

/// Returns the video IDs of a feed page and the token for the page after it.
fn parse_page(val: &Value) -> (Vec<String>, Option<String>) {
    let first = val.pointer("/replacementEndpoint/reelWatchEndpoint");
    let entries = val.get("entries").and_then(Value::as_array).into_iter().flatten();
    let mut ids: Vec<String> = Vec::new();
    for short in first.into_iter().chain(entries.filter_map(|e| e.pointer("/command/reelWatchEndpoint"))) {
        // Advertisements are mixed in between the other Shorts.
        if short.get("adClientParams").is_some() {
            continue;
        }
        let Some(id) = short.get("videoId").and_then(Value::as_str) else {
            continue;
        };
        if id.len() == 11 && !ids.iter().any(|known| known == id) {
            ids.push(id.to_string());
        }
    }
    let next = val
        .get("sequenceContinuation")
        .or_else(|| val.pointer("/continuationEndpoint/continuationCommand/token"))
        .and_then(Value::as_str)
        .map(str::to_string);
    (ids, next)
}

#[derive(Default)]
struct Feed {
    generation: u64,
    signed_in: bool,
    /// Set when YouTube has no Shorts for the account, so the general feed is used instead.
    general_only: bool,
    next_page: Option<String>,
    waiting: VecDeque<String>,
    seen: HashSet<String>,
}

impl Feed {
    /// Starts over, but still leaves out what was shown before.
    fn restart(&mut self, generation: u64, signed_in: bool) {
        let seen = std::mem::take(&mut self.seen);
        *self = Self { generation, signed_in, seen, ..Self::default() };
    }

    fn add_page(&mut self, val: &Value) {
        let (ids, next) = parse_page(val);
        self.next_page = next;
        for id in ids {
            if self.seen.insert(id.clone()) {
                self.waiting.push_back(id);
            }
        }
    }

    fn load_page(&mut self) -> Result<(), String> {
        let (endpoint, payload) = match self.next_page.take() {
            Some(token) => ("reel/reel_watch_sequence", json!({ "sequenceParams": token })),
            None => (
                "reel/reel_item_watch",
                json!({
                    "inputType": "REEL_WATCH_INPUT_TYPE_SEEDLESS",
                    "params": "CA8%3D",
                    "disablePlayerResponse": true
                }),
            ),
        };
        if self.signed_in && !self.general_only {
            match account::call(endpoint, payload) {
                Ok(val) => self.add_page(&val),
                Err(_) => self.general_only = true,
            }
            if self.waiting.is_empty() && self.next_page.is_none() {
                self.general_only = true;
            }
            return Ok(());
        }
        self.add_page(&innertube::web_request(endpoint, payload)?);
        Ok(())
    }

    fn next_id(&mut self) -> Result<String, String> {
        for _ in 0..MAX_REPEATED_PAGES {
            if let Some(id) = self.waiting.pop_front() {
                return Ok(id);
            }
            self.load_page()?;
        }
        self.waiting.pop_front().ok_or_else(|| ERR_NO_SHORTS.to_string())
    }
}

#[derive(Default)]
struct Plan {
    generation: u64,
    audio: AudioChoice,
    /// How many Shorts of this generation should exist, and how many are ready or being prepared.
    wanted: usize,
    started: usize,
    failures: usize,
    /// Streams of earlier Shorts that should be back in memory.
    revisit: VecDeque<String>,
    closed: bool,
}

enum Job {
    Prepare { generation: u64, audio: AudioChoice },
    Revisit(String),
}

impl Plan {
    fn next_job(&mut self) -> Option<Job> {
        if let Some(url) = self.revisit.pop_front() {
            return Some(Job::Revisit(url));
        }
        if self.started >= self.wanted {
            return None;
        }
        self.started += 1;
        Some(Job::Prepare { generation: self.generation, audio: self.audio.clone() })
    }

    /// Records a Short that could not be prepared. Returns whether to stop and report it.
    fn record_failure(&mut self, feed_failed: bool) -> bool {
        self.started = self.started.saturating_sub(1);
        self.failures += 1;
        let give_up = feed_failed || self.failures >= MAX_FAILURES;
        if give_up {
            // Waits until the user asks for more.
            self.failures = 0;
            self.wanted = self.started;
        }
        give_up
    }
}

struct Shared {
    plan: Mutex<Plan>,
    wake: Condvar,
    feed: Mutex<Feed>,
}

impl Shared {
    fn plan(&self) -> MutexGuard<'_, Plan> {
        self.plan.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn next_id(&self, generation: u64) -> Result<String, String> {
        let mut feed = self.feed.lock().unwrap_or_else(|e| e.into_inner());
        let signed_in = account::is_signed_in();
        if feed.generation != generation || feed.signed_in != signed_in {
            feed.restart(generation, signed_in);
        }
        feed.next_id()
    }
}

/// `None` when this Short cannot be played.
fn prepare(id: &str, audio: &AudioChoice) -> Option<Short> {
    let url = format!("https://www.youtube.com/shorts/{id}");
    let stream = ytdlp::resolve_directly(&url, audio.high_bitrate, &audio.language).ok()?;
    if !stream_proxy::preload(&stream.stream_url) {
        return None;
    }
    let track = TrackItem {
        url,
        title: stream.title.clone(),
        uploader: stream.uploader.clone(),
        duration: stream.duration_secs,
        ..TrackItem::default()
    };
    Some(Short { track, stream })
}

fn work(shared: &Shared, on_result: &(dyn Fn(u64, Result<Short, String>) + Send + Sync)) {
    loop {
        let job = {
            let mut plan = shared.plan();
            loop {
                if plan.closed {
                    return;
                }
                if let Some(job) = plan.next_job() {
                    break job;
                }
                plan = shared.wake.wait(plan).unwrap_or_else(|e| e.into_inner());
            }
        };
        let (generation, audio) = match job {
            Job::Revisit(url) => {
                stream_proxy::preload(&url);
                continue;
            }
            Job::Prepare { generation, audio } => (generation, audio),
        };
        let found = shared.next_id(generation).map(|id| prepare(&id, &audio));
        let report = {
            let mut plan = shared.plan();
            if plan.generation != generation {
                continue;
            }
            match found {
                Ok(Some(short)) => {
                    plan.failures = 0;
                    Some(Ok(short))
                }
                Ok(None) => plan.record_failure(false).then(|| Err(ERR_NO_SHORTS.to_string())),
                Err(e) => plan.record_failure(true).then_some(Err(e)),
            }
        };
        if let Some(result) = report {
            on_result(generation, result);
        }
    }
}

/// Prepares Shorts in the background.
pub struct Loader {
    shared: Arc<Shared>,
}

impl Loader {
    /// `on_result` runs on a background thread, with the generation a Short belongs to.
    pub fn start(on_result: impl Fn(u64, Result<Short, String>) + Send + Sync + 'static) -> Self {
        let shared = Arc::new(Shared {
            plan: Mutex::new(Plan::default()),
            wake: Condvar::new(),
            feed: Mutex::new(Feed::default()),
        });
        let on_result = Arc::new(on_result);
        for _ in 0..WORKERS {
            let shared = Arc::clone(&shared);
            let on_result = Arc::clone(&on_result);
            let _ = std::thread::Builder::new()
                .name("tunevia-shorts".to_string())
                .spawn(move || work(&shared, &*on_result));
        }
        Self { shared }
    }

    /// Starts a new list. Results with another generation belong to an older one.
    pub fn restart(&self, audio: AudioChoice) -> u64 {
        let mut plan = self.shared.plan();
        let generation = plan.generation + 1;
        *plan = Plan { generation, audio, wanted: AHEAD, ..Plan::default() };
        drop(plan);
        self.shared.wake.notify_all();
        generation
    }

    /// Makes sure that `total` Shorts exist, and that the given earlier streams are in memory.
    pub fn prepare(&self, total: usize, revisit: Vec<String>) {
        let mut plan = self.shared.plan();
        plan.wanted = plan.wanted.max(total);
        plan.revisit = revisit.into();
        drop(plan);
        self.shared.wake.notify_all();
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.shared.plan().closed = true;
        self.shared.wake.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> Value {
        json!({ "command": { "reelWatchEndpoint": { "videoId": id } } })
    }

    #[test]
    fn reads_the_first_short_and_the_following_pages() {
        let start = json!({
            "replacementEndpoint": { "reelWatchEndpoint": { "videoId": "aaaaaaaaaaa" } },
            "sequenceContinuation": "page2"
        });
        assert_eq!(parse_page(&start), (vec!["aaaaaaaaaaa".to_string()], Some("page2".to_string())));

        let page = json!({
            "entries": [
                entry("bbbbbbbbbbb"),
                entry("bbbbbbbbbbb"),
                { "command": { "reelWatchEndpoint": { "videoId": "adadadadada", "adClientParams": { "isAd": true } } } },
                { "command": { "reelWatchEndpoint": {} } },
                entry("ccccccccccc")
            ],
            "continuationEndpoint": { "continuationCommand": { "token": "page3" } }
        });
        let (ids, next) = parse_page(&page);
        assert_eq!(ids, ["bbbbbbbbbbb", "ccccccccccc"]);
        assert_eq!(next.as_deref(), Some("page3"));
        assert_eq!(parse_page(&json!({})), (Vec::new(), None));
    }

    #[test]
    fn a_new_list_leaves_out_shorts_that_were_shown_before() {
        let mut feed = Feed::default();
        feed.add_page(&json!({ "entries": [entry("aaaaaaaaaaa"), entry("bbbbbbbbbbb")] }));
        assert_eq!(feed.next_id().as_deref(), Ok("aaaaaaaaaaa"));
        feed.restart(2, false);
        feed.add_page(&json!({ "entries": [entry("aaaaaaaaaaa"), entry("bbbbbbbbbbb"), entry("ccccccccccc")] }));
        assert_eq!(feed.next_id().as_deref(), Ok("ccccccccccc"));
    }

    #[test]
    fn prepares_only_as_many_shorts_as_needed() {
        let mut plan = Plan { wanted: 2, ..Plan::default() };
        assert!(matches!(plan.next_job(), Some(Job::Prepare { .. })));
        assert!(matches!(plan.next_job(), Some(Job::Prepare { .. })));
        assert!(plan.next_job().is_none());

        // One that cannot be played is replaced by another one.
        assert!(!plan.record_failure(false));
        assert!(plan.next_job().is_some());

        plan.revisit.push_back("earlier".into());
        assert!(matches!(plan.next_job(), Some(Job::Revisit(url)) if url == "earlier"));
    }

    #[test]
    fn stops_asking_when_nothing_works() {
        let mut plan = Plan { wanted: 3, ..Plan::default() };
        plan.next_job();
        assert!(plan.record_failure(true));
        assert!(plan.next_job().is_none());

        plan.wanted = 3;
        let gave_up = (0..MAX_FAILURES).map(|_| { plan.next_job(); plan.record_failure(false) }).collect::<Vec<_>>();
        assert_eq!(gave_up.iter().filter(|stopped| **stopped).count(), 1);
        assert!(gave_up[MAX_FAILURES - 1]);
    }

    /// Needs the internet: `cargo test live_shorts -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_shorts_are_ready_ahead() {
        let (tx, rx) = std::sync::mpsc::channel();
        let started = std::time::Instant::now();
        let loader = Loader::start(move |_, result| {
            let _ = tx.send(result);
        });
        loader.restart(AudioChoice::default());
        for idx in 0..12 {
            if idx >= AHEAD {
                loader.prepare(idx + 1, Vec::new());
            }
            let short = rx.recv_timeout(std::time::Duration::from_secs(40)).unwrap().unwrap();
            println!("{:>5.1} s  {} s  {} - {}", started.elapsed().as_secs_f32(), short.track.duration, short.track.title, short.track.uploader);
            assert!(!short.track.title.is_empty());
        }
    }
}
