//! The endless Shorts feed.
//!
//! [`Loader`] keeps some Shorts ready ahead of the one that is playing: found, resolved, and with
//! the beginning of their sound in memory. Scrolling to one of them starts it without asking YouTube
//! first. One thread reads the feed, and others prepare what it finds.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use serde_json::{json, Value};

use super::ytdlp::{self, ResolvedStream};
use super::{account, innertube, stream_proxy};
use crate::core::settings::TrackItem;

/// How many Shorts are prepared ahead of the one that is playing.
pub const AHEAD: usize = 8;
/// Several are prepared at once, so scrolling quickly does not run out of them.
const WORKERS: usize = 3;
/// The next page of the feed is requested when fewer Shorts than this are waiting.
const MIN_WAITING: usize = 8;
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
    signed_in: bool,
    /// Set when YouTube has no Shorts for the account, so the general feed is used instead.
    general_only: bool,
    next_page: Option<String>,
    waiting: VecDeque<String>,
    seen: HashSet<String>,
    repeated_pages: usize,
    /// Why no more Shorts can be found. Cleared when the user asks for more.
    error: Option<String>,
}

/// One request to the feed.
struct PageRequest {
    personal: bool,
    endpoint: &'static str,
    payload: Value,
}

impl PageRequest {
    fn send(self) -> Result<Value, String> {
        if self.personal {
            account::call(self.endpoint, self.payload)
        } else {
            innertube::web_request(self.endpoint, self.payload)
        }
    }
}

impl Feed {
    /// Starts over, but still leaves out what was shown before.
    fn restart(&mut self, signed_in: bool) {
        let seen = std::mem::take(&mut self.seen);
        *self = Self { signed_in, seen, ..Self::default() };
    }

    fn needs_page(&self) -> bool {
        self.error.is_none() && self.waiting.len() < MIN_WAITING
    }

    fn next_request(&mut self) -> PageRequest {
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
        PageRequest { personal: self.signed_in && !self.general_only, endpoint, payload }
    }

    fn add_page(&mut self, personal: bool, page: Result<Value, String>) {
        let (ids, next) = match page {
            Ok(val) => parse_page(&val),
            Err(_) if personal => (Vec::new(), None),
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        if personal && ids.is_empty() && next.is_none() {
            self.general_only = true;
            return;
        }
        self.next_page = next;
        let before = self.waiting.len();
        for id in ids {
            if self.seen.insert(id.clone()) {
                self.waiting.push_back(id);
            }
        }
        if self.waiting.len() > before {
            self.repeated_pages = 0;
        } else {
            self.repeated_pages += 1;
            if self.repeated_pages >= MAX_REPEATED_PAGES {
                self.repeated_pages = 0;
                self.error = Some(ERR_NO_SHORTS.to_string());
            }
        }
    }
}

#[derive(Default)]
struct Plan {
    /// 0 until the first list is requested.
    generation: u64,
    audio: AudioChoice,
    feed: Feed,
    /// How many Shorts of this generation should exist, and how many are ready or being prepared.
    wanted: usize,
    started: usize,
    failures: usize,
    /// Streams of earlier Shorts that should be back in memory.
    revisit: VecDeque<String>,
    closed: bool,
}

enum Job {
    Prepare { id: String, audio: AudioChoice },
    Revisit(String),
    Report(String),
}

impl Plan {
    fn restart(&mut self, audio: AudioChoice) -> u64 {
        let signed_in = self.feed.signed_in;
        self.feed.restart(signed_in);
        self.generation += 1;
        self.audio = audio;
        self.wanted = AHEAD;
        self.started = 0;
        self.failures = 0;
        self.revisit.clear();
        self.generation
    }

    fn next_job(&mut self) -> Option<Job> {
        if let Some(url) = self.revisit.pop_front() {
            return Some(Job::Revisit(url));
        }
        if self.started >= self.wanted {
            return None;
        }
        if let Some(id) = self.feed.waiting.pop_front() {
            self.started += 1;
            return Some(Job::Prepare { id, audio: self.audio.clone() });
        }
        let error = self.feed.error.clone()?;
        // Waits until the user asks for more.
        self.wanted = self.started;
        Some(Job::Report(error))
    }

    /// Records a Short that could not be prepared. Returns whether to stop and report it.
    fn record_failure(&mut self) -> bool {
        self.started = self.started.saturating_sub(1);
        self.failures += 1;
        let give_up = self.failures >= MAX_FAILURES;
        if give_up {
            self.failures = 0;
            self.wanted = self.started;
        }
        give_up
    }
}

struct Shared {
    plan: Mutex<Plan>,
    wake: Condvar,
}

impl Shared {
    fn plan(&self) -> MutexGuard<'_, Plan> {
        self.plan.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits until `pick` finds something to do. `None` means that the loader was closed.
    fn wait_for<T>(&self, mut pick: impl FnMut(&mut Plan) -> Option<T>) -> Option<T> {
        let mut plan = self.plan();
        loop {
            if plan.closed {
                return None;
            }
            if let Some(found) = pick(&mut plan) {
                return Some(found);
            }
            plan = self.wake.wait(plan).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Reads the feed, so that there are always some Shorts to prepare.
fn read_feed(shared: &Shared) {
    while shared.wait_for(|plan| (plan.generation > 0 && plan.feed.needs_page()).then_some(())).is_some() {
        let signed_in = account::is_signed_in();
        let (generation, request) = {
            let mut plan = shared.plan();
            if plan.feed.signed_in != signed_in {
                plan.feed.restart(signed_in);
            }
            (plan.generation, plan.feed.next_request())
        };
        let personal = request.personal;
        let page = request.send();
        let mut plan = shared.plan();
        if plan.generation == generation {
            plan.feed.add_page(personal, page);
        }
        drop(plan);
        shared.wake.notify_all();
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
    while let Some((generation, job)) = shared.wait_for(|plan| plan.next_job().map(|job| (plan.generation, job))) {
        // Another Short may have been taken out of the feed.
        shared.wake.notify_all();
        let (id, audio) = match job {
            Job::Revisit(url) => {
                stream_proxy::preload(&url);
                continue;
            }
            Job::Report(error) => {
                on_result(generation, Err(error));
                continue;
            }
            Job::Prepare { id, audio } => (id, audio),
        };
        let short = prepare(&id, &audio);
        let report = {
            let mut plan = shared.plan();
            if plan.generation != generation {
                continue;
            }
            match short {
                Some(short) => {
                    plan.failures = 0;
                    Some(Ok(short))
                }
                None => plan.record_failure().then(|| Err(ERR_NO_SHORTS.to_string())),
            }
        };
        if let Some(result) = report {
            on_result(generation, result);
        }
        shared.wake.notify_all();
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
        });
        let on_result = Arc::new(on_result);
        let feed = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name("tunevia-shorts-feed".to_string())
            .spawn(move || read_feed(&feed));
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
        let generation = self.shared.plan().restart(audio);
        self.shared.wake.notify_all();
        generation
    }

    /// Uses another audio choice for the Shorts that are not prepared yet.
    pub fn set_audio(&self, audio: AudioChoice) {
        self.shared.plan().audio = audio;
    }

    /// Makes sure that `total` Shorts exist, and that the given earlier streams are in memory.
    pub fn prepare(&self, total: usize, revisit: Vec<String>) {
        let mut plan = self.shared.plan();
        plan.wanted = plan.wanted.max(total);
        plan.revisit = revisit.into();
        plan.feed.error = None;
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

    fn page(ids: &[&str], next: Option<&str>) -> Result<Value, String> {
        Ok(json!({
            "entries": ids.iter().map(|id| entry(id)).collect::<Vec<_>>(),
            "sequenceContinuation": next
        }))
    }

    #[test]
    fn a_new_list_leaves_out_shorts_that_were_shown_before() {
        let mut feed = Feed::default();
        feed.add_page(false, page(&["aaaaaaaaaaa", "bbbbbbbbbbb"], None));
        assert_eq!(feed.waiting, ["aaaaaaaaaaa", "bbbbbbbbbbb"]);
        feed.restart(false);
        feed.add_page(false, page(&["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"], None));
        assert_eq!(feed.waiting, ["ccccccccccc"]);
    }

    #[test]
    fn uses_the_general_feed_when_the_account_has_none() {
        let mut feed = Feed { signed_in: true, ..Feed::default() };
        assert!(feed.next_request().personal);
        feed.add_page(true, page(&["aaaaaaaaaaa"], Some("page2")));
        let request = feed.next_request();
        assert!(request.personal);
        assert_eq!(request.payload["sequenceParams"], "page2");
        feed.add_page(true, Err("offline".to_string()));
        assert!(feed.error.is_none());
        assert!(!feed.next_request().personal);
        feed.add_page(false, Err("offline".to_string()));
        assert_eq!(feed.error.as_deref(), Some("offline"));
        assert!(!feed.needs_page());
    }

    #[test]
    fn stops_reading_a_feed_that_only_repeats_itself() {
        let mut feed = Feed::default();
        feed.add_page(false, page(&["aaaaaaaaaaa"], Some("next")));
        for _ in 0..MAX_REPEATED_PAGES {
            assert!(feed.needs_page());
            feed.add_page(false, page(&["aaaaaaaaaaa"], Some("next")));
        }
        assert!(!feed.needs_page());
    }

    #[test]
    fn prepares_only_as_many_shorts_as_needed() {
        let mut plan = Plan { wanted: 2, ..Plan::default() };
        assert!(plan.next_job().is_none());
        plan.feed.add_page(false, page(&["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"], None));
        assert!(matches!(plan.next_job(), Some(Job::Prepare { id, .. }) if id == "aaaaaaaaaaa"));
        assert!(matches!(plan.next_job(), Some(Job::Prepare { id, .. }) if id == "bbbbbbbbbbb"));
        assert!(plan.next_job().is_none());

        // One that cannot be played is replaced by another one.
        assert!(!plan.record_failure());
        assert!(matches!(plan.next_job(), Some(Job::Prepare { id, .. }) if id == "ccccccccccc"));

        plan.revisit.push_back("earlier".into());
        assert!(matches!(plan.next_job(), Some(Job::Revisit(url)) if url == "earlier"));
    }

    #[test]
    fn reports_a_problem_once_and_after_the_remaining_shorts() {
        let mut plan = Plan { wanted: 3, ..Plan::default() };
        plan.feed.add_page(false, page(&["aaaaaaaaaaa"], None));
        plan.feed.add_page(false, Err("offline".to_string()));
        assert!(matches!(plan.next_job(), Some(Job::Prepare { .. })));
        assert!(matches!(plan.next_job(), Some(Job::Report(error)) if error == "offline"));
        assert!(plan.next_job().is_none());

        plan.wanted = 20;
        let gave_up = (0..MAX_FAILURES).filter(|_| {
            plan.started += 1;
            plan.record_failure()
        });
        assert_eq!(gave_up.count(), 1);
        assert_eq!(plan.wanted, plan.started);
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
