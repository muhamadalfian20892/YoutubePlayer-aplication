//! Lightweight local loopback HTTP/1.1 Range proxy for YouTube `googlevideo.com` audio.
//!
//! LibVLC issues open-ended `Range: bytes=0-` requests, which YouTube GVS throttles down to
//! ~25 KB/s on many tracks. This proxy translates LibVLC's byte-range requests into YouTube-native
//! bounded `&range=start-end` chunks (up to 1 MiB) over a persistent
//! keep-alive `reqwest::blocking::Client`, with a 4-entry (512 KiB max) RAM head cache plus a
//! bounded 4 MiB (16 x 256 KiB) sliding chunk cache shared by concurrent audio and video requests.
//!
//! Each connection downloads on its own thread into a bounded read-ahead buffer. YouTube drops
//! connections that are drained at playback speed, so a chunk is only requested once there is room
//! for all of it, and LibVLC keeps playing from the buffer while a dropped connection is retried.
//! When YouTube refuses a URL partway through, the proxy swaps in a fresh one for the same bytes.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use reqwest::blocking::{Client, Response};

pub const FIRST_CHUNK_BYTES: u64 = 256 * 1024;
pub const NEXT_CHUNK_BYTES: u64 = 1024 * 1024;
pub const RECENT_CHUNK_BYTES: usize = 256 * 1024;
pub const MAX_RECENT_CHUNKS: usize = 16;
pub const MAX_RECENT_CACHE_BYTES: usize = MAX_RECENT_CHUNKS * RECENT_CHUNK_BYTES;
pub const MAX_REGISTRATIONS: usize = 32;
pub const MAX_HEAD_CACHE_ENTRIES: usize = 4;
/// Enough to open the stream and start playing without delaying playback on slow connections.
pub const HEAD_PREFETCH_BYTES: u64 = 128 * 1024;
/// How much of a Short is loaded before it is played. About 16 seconds of sound are enough to start
/// at once and load the rest meanwhile, also on slow connections.
const PRELOAD_BYTES: u64 = 256 * 1024;
/// The Shorts ahead of the current one, the current one, and a few before it.
const MAX_PRELOADED_ENTRIES: usize = 16;
/// About two minutes of 128 kbps audio.
const READ_AHEAD_BYTES: usize = 2 * 1024 * 1024;
const MIN_PARTIAL_CACHE_BYTES: usize = 16 * 1024;
const MIN_UPSTREAM_CHUNK_BYTES: u64 = 16 * 1024;
const MAX_UPSTREAM_ATTEMPTS: u8 = 7;
const MAX_URL_REFRESHES: u8 = 2;
pub const UPSTREAM_RETRY_BUDGET: Duration = Duration::from_secs(25);
const UPSTREAM_REQUEST_TIMEOUT: Duration = Duration::from_secs(6);

/// Returns a new `(url, user_agent)` serving exactly the same bytes as the registered stream.
pub type RefreshFn = Arc<dyn Fn() -> Option<(String, String)> + Send + Sync>;

#[derive(Clone)]
struct RegisteredStream {
    token: String,
    /// The URL this stream was registered with, which also identifies it.
    upstream_url: String,
    /// The URL to request now: a redirect target or a refreshed URL when there is one.
    active_url: String,
    refresh: Option<RefreshFn>,
    content_length: u64,
    mime_type: String,
    user_agent: String,
}

#[derive(Default)]
struct StreamRegistry {
    entries: VecDeque<RegisteredStream>,
}

impl StreamRegistry {
    fn register(
        &mut self,
        next_id: &AtomicU64,
        upstream_url: String,
        content_length: u64,
        mime_type: String,
        user_agent: String,
        refresh: Option<RefreshFn>,
    ) -> (String, Option<String>) {
        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| e.upstream_url == upstream_url)
        {
            if let Some(mut existing) = self.entries.remove(pos) {
                existing.content_length = content_length;
                existing.mime_type = mime_type;
                existing.user_agent = user_agent;
                if refresh.is_some() {
                    existing.refresh = refresh;
                }
                let tok = existing.token.clone();
                self.entries.push_back(existing);
                return (tok, None);
            }
        }

        let evicted = if self.entries.len() >= MAX_REGISTRATIONS {
            self.entries.pop_front().map(|e| e.token)
        } else {
            None
        };

        let id = next_id.fetch_add(1, Ordering::Relaxed);
        let token = format!("s{}", id);
        self.entries.push_back(RegisteredStream {
            token: token.clone(),
            active_url: upstream_url.clone(),
            upstream_url,
            refresh,
            content_length,
            mime_type,
            user_agent,
        });
        (token, evicted)
    }

    fn get_and_touch(&mut self, token: &str) -> Option<RegisteredStream> {
        let pos = self.entries.iter().position(|e| e.token == token)?;
        let item = self.entries.remove(pos)?;
        let cloned = item.clone();
        self.entries.push_back(item);
        Some(cloned)
    }

    fn contains(&self, token: &str) -> bool {
        self.entries.iter().any(|e| e.token == token)
    }

    fn find_mut(&mut self, token: &str) -> Option<&mut RegisteredStream> {
        self.entries.iter_mut().find(|e| e.token == token)
    }

    fn remove(&mut self, token: &str) {
        self.entries.retain(|e| e.token != token);
    }
}

#[derive(Debug, Default)]
struct HeadCache {
    entries: VecDeque<(String, Arc<Vec<u8>>)>,
}

impl HeadCache {
    fn get(&self, token: &str) -> Option<Arc<Vec<u8>>> {
        self.entries
            .iter()
            .find(|(k, _)| k == token)
            .map(|(_, v)| Arc::clone(v))
    }

    fn insert(&mut self, token: String, bytes: Arc<Vec<u8>>) {
        self.insert_within(token, bytes, MAX_HEAD_CACHE_ENTRIES);
    }

    fn insert_within(&mut self, token: String, bytes: Arc<Vec<u8>>, max_entries: usize) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &token) {
            self.entries.remove(pos);
        }
        while self.entries.len() >= max_entries {
            self.entries.pop_front();
        }
        self.entries.push_back((token, bytes));
    }

    /// Keeps an entry longer than the ones that were not used since.
    fn touch(&mut self, token: &str) -> bool {
        let Some(entry) = self.entries.iter().position(|(k, _)| k == token).and_then(|pos| self.entries.remove(pos))
        else {
            return false;
        };
        self.entries.push_back(entry);
        true
    }

    fn remove(&mut self, token: &str) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == token) {
            self.entries.remove(pos);
        }
    }
}

#[derive(Debug, Clone)]
struct CachedChunk {
    token: String,
    start: u64,
    data: Arc<Vec<u8>>,
}

/// Bounded 4 MiB (up to 16 x 256 KiB chunks) LRU cache keyed by stream token and byte offset.
#[derive(Debug, Default)]
struct RecentChunkCache {
    chunks: VecDeque<CachedChunk>,
    total_bytes: usize,
}

impl RecentChunkCache {
    fn get_covering(&mut self, token: &str, pos: u64) -> Option<(Arc<Vec<u8>>, usize)> {
        let best_idx = self
            .chunks
            .iter()
            .enumerate()
            .filter_map(|(idx, c)| {
                let end = c.start.saturating_add(c.data.len() as u64);
                if c.token == token && c.start <= pos && pos < end {
                    Some((idx, end - pos))
                } else {
                    None
                }
            })
            .max_by_key(|&(_, rem)| rem)
            .map(|(idx, _)| idx)?;

        let item = self.chunks.remove(best_idx)?;
        let offset = (pos - item.start) as usize;
        let data = Arc::clone(&item.data);
        self.chunks.push_back(item);
        Some((data, offset))
    }

    fn next_cached_start_after(&self, token: &str, pos: u64) -> Option<u64> {
        self.chunks
            .iter()
            .filter(|c| c.token == token && c.start > pos)
            .map(|c| c.start)
            .min()
    }

    fn insert(&mut self, token: &str, start: u64, data: Vec<u8>) {
        let len = data.len();
        if len == 0 || len > RECENT_CHUNK_BYTES {
            return;
        }
        let new_end = start.saturating_add(len as u64);
        let mut idx = 0;
        while idx < self.chunks.len() {
            let c_start = self.chunks[idx].start;
            let c_end = c_start.saturating_add(self.chunks[idx].data.len() as u64);
            if self.chunks[idx].token == token
                && (c_start == start || (c_start >= start && c_end <= new_end))
            {
                if let Some(removed) = self.chunks.remove(idx) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.data.len());
                }
            } else {
                idx += 1;
            }
        }
        while self.chunks.len() >= MAX_RECENT_CHUNKS
            || self.total_bytes.saturating_add(len) > MAX_RECENT_CACHE_BYTES
        {
            if let Some(evicted) = self.chunks.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.data.len());
            } else {
                break;
            }
        }
        self.total_bytes += len;
        self.chunks.push_back(CachedChunk {
            token: token.to_string(),
            start,
            data: Arc::new(data),
        });
    }

    fn remove(&mut self, token: &str) {
        self.chunks.retain(|chunk| chunk.token != token);
        self.total_bytes = self.chunks.iter().map(|chunk| chunk.data.len()).sum();
    }
}

struct ProxyState {
    port: u16,
    next_id: AtomicU64,
    registry: Mutex<StreamRegistry>,
    head_cache: Mutex<HeadCache>,
    preloaded: Mutex<HeadCache>,
    recent_cache: Mutex<RecentChunkCache>,
    refresh_lock: Mutex<()>,
    client: Client,
}

struct ReadAheadInner {
    pieces: VecDeque<Vec<u8>>,
    queued: usize,
    consumed: u64,
    finished: bool,
    closed: bool,
}

/// Bounded buffer between the thread downloading from YouTube and the one writing to LibVLC.
struct ReadAhead {
    inner: Mutex<ReadAheadInner>,
    cond: Condvar,
}

impl ReadAhead {
    fn new() -> Self {
        Self {
            inner: Mutex::new(ReadAheadInner {
                pieces: VecDeque::new(),
                queued: 0,
                consumed: 0,
                finished: false,
                closed: false,
            }),
            cond: Condvar::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ReadAheadInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits until `len` more bytes fit. Returns `false` once the client has gone away.
    fn wait_for_room(&self, len: usize) -> bool {
        let mut inner = self.lock();
        loop {
            if inner.closed {
                return false;
            }
            // LibVLC opens short-lived connections while probing and seeking, so only read far
            // ahead once a connection is really being played.
            let limit = if inner.consumed >= FIRST_CHUNK_BYTES {
                READ_AHEAD_BYTES
            } else {
                FIRST_CHUNK_BYTES as usize
            };
            if inner.queued == 0 || inner.queued + len <= limit {
                return true;
            }
            inner = self.cond.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn push(&self, piece: Vec<u8>) -> bool {
        let mut inner = self.lock();
        if inner.closed {
            return false;
        }
        inner.queued += piece.len();
        inner.pieces.push_back(piece);
        self.cond.notify_all();
        true
    }

    /// Returns the next piece, or `None` when the download has ended and the buffer is empty.
    fn pop(&self) -> Option<Vec<u8>> {
        let mut inner = self.lock();
        loop {
            if let Some(piece) = inner.pieces.pop_front() {
                inner.queued -= piece.len();
                inner.consumed += piece.len() as u64;
                self.cond.notify_all();
                return Some(piece);
            }
            if inner.finished {
                return None;
            }
            inner = self.cond.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn finish(&self) {
        self.lock().finished = true;
        self.cond.notify_all();
    }

    fn close(&self) {
        let mut inner = self.lock();
        inner.closed = true;
        inner.pieces.clear();
        inner.queued = 0;
        self.cond.notify_all();
    }
}

impl ProxyState {
    fn get_stream(&self, token: &str) -> Option<RegisteredStream> {
        self.registry
            .lock()
            .ok()
            .and_then(|mut reg| reg.get_and_touch(token))
    }

    /// Current URL and User-Agent for `reg`, which another connection may have refreshed.
    fn active_source(&self, reg: &RegisteredStream) -> (String, String) {
        self.registry
            .lock()
            .ok()
            .and_then(|mut registry| {
                registry
                    .find_mut(&reg.token)
                    .map(|e| (e.active_url.clone(), e.user_agent.clone()))
            })
            .unwrap_or_else(|| (reg.active_url.clone(), reg.user_agent.clone()))
    }

    fn set_active_url(&self, token: &str, url: String) {
        if let Ok(mut registry) = self.registry.lock() {
            if let Some(entry) = registry.find_mut(token) {
                entry.active_url = url;
            }
        }
    }

    /// Keeps using the server YouTube redirected to instead of being redirected for every chunk.
    fn remember_redirect(&self, token: &str, requested: &str, resp: &Response) {
        let requested_host = reqwest::Url::parse(requested)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned));
        if requested_host.as_deref() != resp.url().host_str() {
            self.set_active_url(token, resp.url().to_string());
        }
    }

    /// Replaces `failed_url` after YouTube refused it or it stopped responding. Goes back to the
    /// registered URL when the failure came from a redirect target, else resolves a new URL.
    fn replace_failed_url(&self, reg: &RegisteredStream, failed_url: &str) -> bool {
        // Paired connections often fail together. Only the first one has to resolve a new URL.
        let _refreshing = self.refresh_lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.active_source(reg).0 != failed_url {
            return true;
        }
        let redirected = {
            let Ok(mut registry) = self.registry.lock() else {
                return false;
            };
            let Some(entry) = registry.find_mut(&reg.token) else {
                return false;
            };
            let redirected = is_redirect_of(failed_url, &entry.upstream_url);
            if redirected {
                entry.active_url = entry.upstream_url.clone();
            }
            redirected
        };
        if redirected {
            return true;
        }
        let Some((url, user_agent)) = reg.refresh.as_ref().and_then(|refresh| refresh()) else {
            return false;
        };
        if let Ok(mut registry) = self.registry.lock() {
            if let Some(entry) = registry.find_mut(&reg.token) {
                entry.active_url = url;
                entry.user_agent = user_agent;
                return true;
            }
        }
        false
    }

    /// Copies buffered bytes starting at `pos`, if any, without going past `end`.
    fn cached_bytes(&self, token: &str, pos: u64, end: u64) -> Option<Vec<u8>> {
        let preloaded = self.preloaded().get(token);
        for start in preloaded.into_iter().chain(self.head_cache_get(token)) {
            if pos < start.len() as u64 {
                let slice_end = (end + 1).min(start.len() as u64) as usize;
                return Some(start[pos as usize..slice_end].to_vec());
            }
        }
        let (chunk, offset) = self.recent_cache_get(token, pos)?;
        let take = ((chunk.len() - offset) as u64).min(end - pos + 1) as usize;
        Some(chunk[offset..offset + take].to_vec())
    }

    fn preloaded(&self) -> std::sync::MutexGuard<'_, HeadCache> {
        self.preloaded.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn head_cache_get(&self, token: &str) -> Option<Arc<Vec<u8>>> {
        self.head_cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(token))
    }

    fn head_cache_insert(&self, token: String, bytes: Arc<Vec<u8>>) {
        if let Ok(mut cache) = self.head_cache.lock() {
            cache.insert(token, bytes);
        }
    }

    fn recent_cache_get(&self, token: &str, pos: u64) -> Option<(Arc<Vec<u8>>, usize)> {
        self.recent_cache
            .lock()
            .ok()
            .and_then(|mut cache| cache.get_covering(token, pos))
    }

    fn recent_cache_next_start(&self, token: &str, pos: u64) -> Option<u64> {
        self.recent_cache
            .lock()
            .ok()
            .and_then(|cache| cache.next_cached_start_after(token, pos))
    }

    fn recent_cache_insert(&self, token: &str, start: u64, data: Vec<u8>) {
        if let Ok(mut cache) = self.recent_cache.lock() {
            cache.insert(token, start, data);
        }
    }
}

static PROXY_STATE: OnceLock<Arc<ProxyState>> = OnceLock::new();

fn ensure_proxy() -> Result<&'static Arc<ProxyState>, String> {
    if let Some(state) = PROXY_STATE.get() {
        return Ok(state);
    }

    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Failed to bind local stream proxy: {}", e))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to query stream proxy port: {}", e))?
        .port();
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(UPSTREAM_REQUEST_TIMEOUT)
        .pool_max_idle_per_host(4)
        .build()
        .map_err(|e| format!("Failed to build stream proxy HTTP client: {}", e))?;

    let state = Arc::new(ProxyState {
        port,
        next_id: AtomicU64::new(1),
        registry: Mutex::new(StreamRegistry::default()),
        head_cache: Mutex::new(HeadCache::default()),
        preloaded: Mutex::new(HeadCache::default()),
        recent_cache: Mutex::new(RecentChunkCache::default()),
        refresh_lock: Mutex::new(()),
        client,
    });

    if PROXY_STATE.set(Arc::clone(&state)).is_ok() {
        let accept_state = Arc::clone(&state);
        let _ = std::thread::Builder::new()
            .name("stream-proxy-accept".to_string())
            .spawn(move || {
                for incoming in listener.incoming() {
                    let Ok(stream) = incoming else {
                        continue;
                    };
                    let conn_state = Arc::clone(&accept_state);
                    std::thread::spawn(move || {
                        handle_connection(stream, conn_state);
                    });
                }
            });
    }

    PROXY_STATE
        .get()
        .ok_or_else(|| "Stream proxy failed to initialize".to_string())
}

/// The HTTP client used for stream downloads. Checking a stream with it leaves a warm connection.
pub fn upstream_client() -> Option<&'static Client> {
    ensure_proxy().ok().map(|state| &state.client)
}

/// Returns true if `url` is a direct `googlevideo.com/videoplayback` stream with a known byte size.
pub fn is_proxyable_youtube_stream(url: &str, content_length: Option<u64>) -> bool {
    let Some(len) = content_length else {
        return false;
    };
    if len == 0 {
        return false;
    }
    let low = url.to_ascii_lowercase();
    (low.starts_with("https://") || low.starts_with("http://"))
        && low.contains("googlevideo.com")
        && low.contains("/videoplayback")
}

/// Rewrites or appends YouTube's native `&range=start-end` query parameter without duplicating it.
pub fn with_range_param(url: &str, start: u64, end: u64) -> String {
    let range_param = format!("range={}-{}", start, end);
    let Some((base, query)) = url.split_once('?') else {
        return format!("{}?{}", url, range_param);
    };
    let mut kept: Vec<&str> = query
        .split('&')
        .filter(|part| !part.is_empty() && !part.starts_with("range="))
        .collect();
    kept.push(&range_param);
    format!("{}?{}", base, kept.join("&"))
}

/// Parses an HTTP `Range: bytes=...` header value against `total_len` into an inclusive `(start, end)` range.
pub fn parse_http_range(header: &str, total_len: u64) -> Option<(u64, u64)> {
    if total_len == 0 {
        return None;
    }
    let trimmed = header.trim();
    let Some(prefix) = trimmed.get(..6) else {
        return None;
    };
    if !prefix.eq_ignore_ascii_case("bytes=") {
        return None;
    }
    let first_spec = trimmed.get(6..)?.split(',').next()?.trim();
    let (start_str, end_str) = first_spec.split_once('-')?;
    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        // Suffix byte-range: `bytes=-N` means the last N bytes.
        let suffix_len = end_str.parse::<u64>().ok()?;
        if suffix_len == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix_len);
        return Some((start, total_len - 1));
    }

    let start = start_str.parse::<u64>().ok()?;
    if start >= total_len {
        return None;
    }

    let end = if end_str.is_empty() {
        total_len - 1
    } else {
        let parsed = end_str.parse::<u64>().ok()?;
        parsed.min(total_len - 1)
    };

    if start > end {
        return None;
    }
    Some((start, end))
}

/// A redirect keeps the signature of the original URL, while a refreshed URL has its own.
fn is_redirect_of(url: &str, original: &str) -> bool {
    fn signature(url: &str) -> Option<&str> {
        let (_, query) = url.split_once('?')?;
        query.split('&').find(|part| part.starts_with("sig=") || part.starts_with("lsig="))
    }
    url != original
        && match (signature(url), signature(original)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
}

fn extension_for_mime(mime: &str) -> &'static str {
    let low = mime.to_ascii_lowercase();
    if low.starts_with("video/mp4") {
        "mp4"
    } else if low.contains("mp4") || low.contains("aac") || low.contains("m4a") {
        "m4a"
    } else if low.contains("webm") || low.contains("opus") {
        "webm"
    } else {
        "bin"
    }
}

/// Extracts the registration token from a local stream proxy URL (`http://127.0.0.1:<port>/stream/<token>.m4a`).
pub fn extract_token_from_proxy_url(url: &str) -> Option<String> {
    if !url.starts_with("http://127.0.0.1:") {
        return None;
    }
    let after = url.split_once("/stream/")?.1;
    let path_part = after.split(['?', '/']).next()?;
    let token = path_part.split('.').next()?.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

/// Returns true if `url` points to a currently registered token in this process's local stream proxy.
pub fn is_proxy_url_registered(url: &str) -> bool {
    let Some(token) = extract_token_from_proxy_url(url) else {
        return false;
    };
    let Some(state) = PROXY_STATE.get() else {
        return false;
    };
    state
        .registry
        .lock()
        .map(|reg| reg.contains(&token))
        .unwrap_or(false)
}

/// Registers a YouTube audio stream with the local proxy and returns its local loopback URL.
pub fn register_stream(
    upstream_url: String,
    content_length: u64,
    mime_type: String,
    user_agent: String,
) -> Result<String, String> {
    register_stream_with_refresh(upstream_url, content_length, mime_type, user_agent, None)
}

/// Like [`register_stream`], with a callback that resolves a new URL when YouTube refuses this one.
pub fn register_stream_with_refresh(
    upstream_url: String,
    content_length: u64,
    mime_type: String,
    user_agent: String,
    refresh: Option<RefreshFn>,
) -> Result<String, String> {
    if content_length == 0 {
        return Err("Cannot register stream with zero content length".to_string());
    }
    let state = ensure_proxy()?;
    let ext = extension_for_mime(&mime_type);
    let (token, evicted) = {
        let mut reg = state
            .registry
            .lock()
            .map_err(|_| "Stream registry lock poisoned".to_string())?;
        reg.register(
            &state.next_id,
            upstream_url,
            content_length,
            mime_type,
            user_agent,
            refresh,
        )
    };
    if let Some(old_tok) = evicted {
        if let Ok(mut cache) = state.head_cache.lock() {
            cache.remove(&old_tok);
        }
        state.preloaded().remove(&old_tok);
        if let Ok(mut recent) = state.recent_cache.lock() {
            recent.remove(&old_tok);
        }
    }
    Ok(format!(
        "http://127.0.0.1:{}/stream/{}.{}",
        state.port, token, ext
    ))
}

/// Forgets a stream that turned out not to be playable.
pub fn unregister_stream(url: &str) {
    let (Some(token), Some(state)) = (extract_token_from_proxy_url(url), PROXY_STATE.get()) else {
        return;
    };
    if let Ok(mut registry) = state.registry.lock() {
        registry.remove(&token);
    }
    if let Ok(mut cache) = state.head_cache.lock() {
        cache.remove(&token);
    }
}

/// Pre-fetches only the first 128 KiB into the bounded RAM head cache.
pub fn prewarm_head(token: &str) -> bool {
    let Some(state) = PROXY_STATE.get() else {
        return false;
    };
    if state.head_cache_get(token).is_some() {
        return true;
    }
    let Some(stream) = state.get_stream(token) else {
        return false;
    };
    if stream.content_length == 0 {
        return false;
    }

    let end = (stream.content_length - 1).min(HEAD_PREFETCH_BYTES - 1);
    let (url, user_agent) = state.active_source(&stream);
    let Ok(resp) = state
        .client
        .get(with_range_param(&url, 0, end))
        .header("User-Agent", user_agent)
        .send()
    else {
        return false;
    };
    if !matches!(resp.status().as_u16(), 200 | 206) {
        return false;
    }
    state.remember_redirect(token, &url, &resp);

    let mut bytes = Vec::with_capacity((end + 1) as usize);
    // A dropped connection can still leave enough to start playing.
    let _ = resp.take(end + 1).read_to_end(&mut bytes);
    if bytes.is_empty() {
        return false;
    }
    state.head_cache_insert(stream.token, Arc::new(bytes));
    true
}

/// Loads the start of a stream into memory, which for a Short is usually all of it. Returns whether
/// it can start without waiting for YouTube.
pub fn preload(url: &str) -> bool {
    const ATTEMPTS: u8 = 4;
    let (Some(state), Some(token)) = (PROXY_STATE.get(), extract_token_from_proxy_url(url)) else {
        return false;
    };
    if state.preloaded().touch(&token) {
        return true;
    }
    let Some(stream) = state.get_stream(&token).filter(|stream| stream.content_length > 0) else {
        return false;
    };
    let wanted = stream.content_length.min(PRELOAD_BYTES);
    let mut bytes = state.head_cache_get(&token).map(|head| head.to_vec()).unwrap_or_default();
    let mut failures = 0;
    while (bytes.len() as u64) < wanted && failures < ATTEMPTS {
        let pos = bytes.len() as u64;
        let end = wanted.min(pos + NEXT_CHUNK_BYTES) - 1;
        let (url, user_agent) = state.active_source(&stream);
        let resp = state.client.get(with_range_param(&url, pos, end)).header("User-Agent", user_agent).send();
        if let Ok(resp) = resp.and_then(Response::error_for_status) {
            state.remember_redirect(&token, &url, &resp);
            // What arrived before an interruption is kept.
            let _ = resp.take(end - pos + 1).read_to_end(&mut bytes);
        }
        if (bytes.len() as u64) <= end {
            failures += 1;
        }
    }
    if (bytes.len() as u64) < wanted.min(HEAD_PREFETCH_BYTES) {
        return false;
    }
    state.preloaded().insert_within(token, Arc::new(bytes), MAX_PRELOADED_ENTRIES);
    true
}

pub fn is_preloaded(url: &str) -> bool {
    let (Some(state), Some(token)) = (PROXY_STATE.get(), extract_token_from_proxy_url(url)) else {
        return false;
    };
    state.preloaded().get(&token).is_some()
}

fn write_simple_error(stream: &mut TcpStream, status: &str, extra_header: Option<&str>) {
    let extra = extra_header.unwrap_or("");
    let resp = format!(
        "HTTP/1.1 {}\r\n{}Content-Length: 0\r\nConnection: close\r\n\r\n",
        status, extra
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn handle_connection(mut stream: TcpStream, state: Arc<ProxyState>) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    // No write timeout: LibVLC stops reading while paused, and a closed socket still ends the write.

    let (method, path, range_header) = {
        let mut reader = BufReader::new(&stream);
        let mut req_line = String::new();
        if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = req_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path = parts.next().unwrap_or("").to_string();

        let mut range_hdr: Option<String> = None;
        for _ in 0..64 {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap_or(0);
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("range") {
                    range_hdr = Some(v.trim().to_string());
                }
            }
        }
        (method, path, range_hdr)
    };

    let is_head = if method.eq_ignore_ascii_case("HEAD") {
        true
    } else if method.eq_ignore_ascii_case("GET") {
        false
    } else {
        write_simple_error(&mut stream, "405 Method Not Allowed", None);
        return;
    };

    let token = path
        .strip_prefix("/stream/")
        .and_then(|s| s.split(['?', '/']).next())
        .and_then(|s| s.split('.').next())
        .unwrap_or("");
    if token.is_empty() {
        write_simple_error(&mut stream, "404 Not Found", None);
        return;
    }

    let Some(reg) = state.get_stream(token) else {
        write_simple_error(&mut stream, "404 Not Found", None);
        return;
    };

    let total_len = reg.content_length;
    let (is_partial, start, end) = if let Some(ref rh) = range_header {
        match parse_http_range(rh, total_len) {
            Some((s, e)) => (true, s, e),
            None => {
                let extra = format!("Content-Range: bytes */{}\r\n", total_len);
                write_simple_error(&mut stream, "416 Range Not Satisfiable", Some(&extra));
                return;
            }
        }
    } else {
        (false, 0, total_len - 1)
    };

    let content_len = end - start + 1;
    let headers = if is_partial {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            reg.mime_type, start, end, total_len, content_len
        )
    } else {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            reg.mime_type, content_len
        )
    };

    if stream.write_all(headers.as_bytes()).is_err() {
        return;
    }
    let _ = stream.flush();
    if is_head {
        return;
    }

    let buffer = Arc::new(ReadAhead::new());
    let fetch_buffer = Arc::clone(&buffer);
    let fetcher = std::thread::Builder::new()
        .name("stream-proxy-fetch".to_string())
        .spawn(move || {
            fetch_range(&state, &reg, start, end, &fetch_buffer);
            fetch_buffer.finish();
        });
    if fetcher.is_err() {
        return;
    }
    while let Some(piece) = buffer.pop() {
        if stream.write_all(&piece).is_err() {
            buffer.close();
            return;
        }
    }
    let _ = stream.flush();
}

/// Downloads `start..=end` into `out`, resuming at the first missing byte after every failure.
/// Returns early when the client goes away or the upstream cannot be recovered.
fn fetch_range(state: &ProxyState, reg: &RegisteredStream, start: u64, end: u64, out: &ReadAhead) {
    let mut pos = start;
    let mut chunk_bytes = FIRST_CHUNK_BYTES;
    while pos <= end {
        if let Some(cached) = state.cached_bytes(&reg.token, pos, end) {
            let len = cached.len();
            if !out.wait_for_room(len) || !out.push(cached) {
                return;
            }
            pos += len as u64;
            continue;
        }

        let mut chunk_end = pos.saturating_add(chunk_bytes - 1).min(end);
        if let Some(next_cached) = state.recent_cache_next_start(&reg.token, pos) {
            if next_cached > pos && next_cached <= chunk_end {
                chunk_end = next_cached - 1;
            }
        }
        if !out.wait_for_room((chunk_end - pos + 1) as usize) {
            return;
        }

        let started = Instant::now();
        let mut attempt = 0u8;
        let mut refreshes = 0u8;
        let copied = loop {
            if attempt > 0 {
                let delay = Duration::from_millis(250 << (attempt - 1).min(3));
                if attempt >= MAX_UPSTREAM_ATTEMPTS
                    || started.elapsed().saturating_add(delay) >= UPSTREAM_RETRY_BUDGET
                {
                    return;
                }
                std::thread::sleep(delay);
                // Smaller requests give a slow or intermittent connection a shorter span to fill.
                chunk_bytes = ((chunk_end - pos + 1) / 4).max(MIN_UPSTREAM_CHUNK_BYTES);
                chunk_end = chunk_end.min(pos.saturating_add(chunk_bytes - 1));
            }
            let remaining = UPSTREAM_RETRY_BUDGET.saturating_sub(started.elapsed());
            if remaining.is_zero() || !out.wait_for_room(0) {
                return;
            }

            let (url, user_agent) = state.active_source(reg);
            let resp = state
                .client
                .get(with_range_param(&url, pos, chunk_end))
                .timeout(remaining.min(UPSTREAM_REQUEST_TIMEOUT))
                .header("User-Agent", user_agent)
                .send();
            match resp.as_ref().map(|r| r.status().as_u16()) {
                Ok(200 | 206) => {}
                Ok(401 | 403 | 404 | 410) => {
                    if refreshes >= MAX_URL_REFRESHES || !state.replace_failed_url(reg, &url) {
                        return;
                    }
                    refreshes += 1;
                    continue;
                }
                Ok(status) if status < 500 && !matches!(status, 408 | 429) => return,
                _ => {
                    attempt += 1;
                    // YouTube sometimes stops answering one URL altogether while a new one works.
                    if attempt == 2 && refreshes < MAX_URL_REFRESHES {
                        refreshes += 1;
                        let _ = state.replace_failed_url(reg, &url);
                    }
                    continue;
                }
            }
            let Ok(resp) = resp else { return };
            state.remember_redirect(&reg.token, &url, &resp);

            match read_chunk(state, reg, resp, pos, chunk_end, out) {
                Some(0) => attempt += 1,
                Some(copied) => break copied,
                None => return,
            }
        };

        let expected = chunk_end - pos + 1;
        pos += copied;
        if copied < expected {
            // Ask for what fits in one request, so slow connections stop running into the timeout.
            chunk_bytes = copied.clamp(MIN_UPSTREAM_CHUNK_BYTES, NEXT_CHUNK_BYTES);
        } else if attempt == 0
            && expected == chunk_bytes
            && started.elapsed() < UPSTREAM_REQUEST_TIMEOUT / 2
        {
            chunk_bytes = (chunk_bytes * 2).min(NEXT_CHUNK_BYTES);
        }
    }
}

/// Moves one response body into `out` and the RAM caches. Returns the number of bytes received,
/// or `None` when the client went away.
fn read_chunk(
    state: &ProxyState,
    reg: &RegisteredStream,
    mut resp: Response,
    start: u64,
    end: u64,
    out: &ReadAhead,
) -> Option<u64> {
    let expected = end - start + 1;
    let mut head = (start == 0 && (expected >= 64 * 1024 || expected == reg.content_length))
        .then(|| Vec::with_capacity(expected as usize));
    let mut cache_start = start;
    let mut cache_acc: Vec<u8> = Vec::with_capacity((expected as usize).min(RECENT_CHUNK_BYTES));
    let mut buf = [0u8; 32 * 1024];
    let mut copied = 0u64;
    let mut interrupted = false;
    let mut client_open = true;

    while copied < expected && client_open {
        let want = ((expected - copied) as usize).min(buf.len());
        let n = match resp.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                interrupted = true;
                break;
            }
        };
        copied += n as u64;
        if let Some(head) = head.as_mut() {
            head.extend_from_slice(&buf[..n]);
        }
        let mut rest = &buf[..n];
        while !rest.is_empty() {
            let take = (RECENT_CHUNK_BYTES - cache_acc.len()).min(rest.len());
            cache_acc.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if cache_acc.len() == RECENT_CHUNK_BYTES {
                let completed =
                    std::mem::replace(&mut cache_acc, Vec::with_capacity(RECENT_CHUNK_BYTES));
                state.recent_cache_insert(&reg.token, cache_start, completed);
                cache_start += RECENT_CHUNK_BYTES as u64;
            }
        }
        client_open = out.push(buf[..n].to_vec());
    }

    // Keep any substantial part that was already fetched when the connection dropped or closed.
    let complete = client_open && !interrupted;
    if !cache_acc.is_empty() && (complete || cache_acc.len() >= MIN_PARTIAL_CACHE_BYTES) {
        state.recent_cache_insert(&reg.token, cache_start, cache_acc);
    }
    if copied == expected {
        if let Some(head) = head {
            state.head_cache_insert(reg.token.clone(), Arc::new(head));
        }
    }
    client_open.then_some(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_a_video_seek_with_a_smaller_range() {
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream_url = format!("http://{}/video", upstream.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let start = FIRST_CHUNK_BYTES;
            let quarter = FIRST_CHUNK_BYTES / 4;
            for (offset, requested, body_len) in [
                (start, FIRST_CHUNK_BYTES, 0),
                (start, quarter, quarter),
                (start + quarter, quarter, quarter),
                (start + quarter * 2, quarter * 2, quarter * 2),
            ] {
                let (mut socket, _) = upstream.accept().unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let end = offset + requested - 1;
                assert!(line.starts_with(&format!("GET /video?range={offset}-{end} ")));
                while line != "\r\n" {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                }
                let status = if body_len == 0 { "503 Service Unavailable" } else { "200 OK" };
                write!(socket, "HTTP/1.1 {status}\r\nContent-Length: {body_len}\r\nConnection: close\r\n\r\n").unwrap();
                socket.write_all(&vec![42; body_len as usize]).unwrap();
            }
        });
        let local = register_stream(upstream_url, FIRST_CHUNK_BYTES * 2, "video/mp4".into(), "test".into()).unwrap();
        let body = Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap()
            .get(local).header("Range", format!("bytes={FIRST_CHUNK_BYTES}-")).send().unwrap()
            .error_for_status().unwrap().bytes().unwrap();
        assert_eq!(body.as_ref(), vec![42; FIRST_CHUNK_BYTES as usize]);
        server.join().unwrap();
    }

    #[test]
    fn resumes_the_same_response_after_transient_errors_and_a_truncated_body() {
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream_url = format!("http://{}/audio", upstream.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (range, response) in [
                ("0-11", "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                ("0-11", "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                ("0-11", "HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\nabcd"),
                ("4-11", "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                ("4-11", "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                ("4-11", "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                ("4-11", "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                ("4-11", "HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nefghijkl"),
            ] {
                let (mut socket, _) = upstream.accept().unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut first_line = String::new();
                reader.read_line(&mut first_line).unwrap();
                assert!(first_line.starts_with(&format!("GET /audio?range={range} ")), "{first_line}");
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                socket.write_all(response.as_bytes()).unwrap();
            }
        });
        let local = register_stream(upstream_url, 12, "audio/mp4".into(), "test".into()).unwrap();
        let response = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(12))
            .build().unwrap()
            .get(local).send().unwrap().error_for_status().unwrap();
        assert_eq!(response.bytes().unwrap().as_ref(), b"abcdefghijkl");
        server.join().unwrap();
    }

    /// Serves `respond(request_line)` as a complete HTTP response for every connection.
    fn serve(respond: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let respond = Arc::new(respond);
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(mut socket) = socket else { continue };
                let respond = Arc::clone(&respond);
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(socket.try_clone().unwrap());
                    let mut request = String::new();
                    reader.read_line(&mut request).unwrap();
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                        line.clear();
                    }
                    let _ = socket.write_all(&respond(&request));
                });
            }
        });
        address
    }

    fn requested_range(request: &str) -> (usize, usize) {
        let range = request.split("range=").nth(1).unwrap();
        let (start, end) = range.split([' ', '&']).next().unwrap().split_once('-').unwrap();
        (start.parse().unwrap(), end.parse().unwrap())
    }

    fn ok_response(body: &[u8]) -> Vec<u8> {
        let mut response =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())
                .into_bytes();
        response.extend_from_slice(body);
        response
    }

    fn sample_bytes(len: usize) -> Arc<Vec<u8>> {
        Arc::new((0..len).map(|i| (i / 7 % 251) as u8).collect())
    }

    fn get(url: &str) -> Vec<u8> {
        Client::builder().no_proxy().timeout(Duration::from_secs(20)).build().unwrap()
            .get(url).send().unwrap().error_for_status().unwrap().bytes().unwrap().to_vec()
    }

    #[test]
    fn swaps_in_a_fresh_url_when_youtube_refuses_the_rest_of_the_stream() {
        let data = sample_bytes(3 * 1024 * 1024);
        let served = Arc::clone(&data);
        // Mirrors sessions that YouTube only lets read about the first minute.
        let host = serve(move |request| {
            let (start, end) = requested_range(request);
            if request.contains("sig=old") && end >= 1_000_000 {
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
            } else {
                ok_response(&served[start..=end])
            }
        });
        let refreshes = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&refreshes);
        let fresh = format!("http://{host}/audio?sig=new");
        let local = register_stream_with_refresh(
            format!("http://{host}/audio?sig=old"),
            data.len() as u64,
            "audio/mp4".into(),
            "test".into(),
            Some(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                Some((fresh.clone(), "test".into()))
            })),
        )
        .unwrap();
        assert!(get(&local) == *data);
        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn keeps_using_the_server_a_stream_was_redirected_to() {
        let data = sample_bytes(2 * 1024 * 1024);
        let served = Arc::clone(&data);
        let target = serve(move |request| {
            let (start, end) = requested_range(request);
            ok_response(&served[start..=end])
        });
        let target_port = target.rsplit(':').next().unwrap().to_string();
        let redirects = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&redirects);
        let origin = serve(move |request| {
            counter.fetch_add(1, Ordering::SeqCst);
            let path = request.split(' ').nth(1).unwrap();
            format!("HTTP/1.1 302 Found\r\nLocation: http://localhost:{target_port}{path}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
        });
        let local = register_stream(
            format!("http://{origin}/audio?sig=a"), data.len() as u64, "audio/mp4".into(), "test".into(),
        ).unwrap();
        assert!(get(&local) == *data);
        assert_eq!(redirects.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn downloads_ahead_of_a_client_that_reads_at_playback_speed() {
        let data = sample_bytes(3 * 1024 * 1024);
        let served = Arc::clone(&data);
        let furthest = Arc::new(AtomicU64::new(0));
        let seen = Arc::clone(&furthest);
        let host = serve(move |request| {
            let (start, end) = requested_range(request);
            seen.fetch_max(end as u64, Ordering::SeqCst);
            ok_response(&served[start..=end])
        });
        let local = register_stream(
            format!("http://{host}/slow"), data.len() as u64, "audio/mp4".into(), "test".into(),
        ).unwrap();
        let mut response = Client::builder().no_proxy().timeout(Duration::from_secs(20)).build().unwrap()
            .get(&local).send().unwrap();
        let mut played = vec![0; 512 * 1024];
        response.read_exact(&mut played).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while furthest.load(Ordering::SeqCst) < 1_500_000 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(furthest.load(Ordering::SeqCst) >= 1_500_000);
        response.read_to_end(&mut played).unwrap();
        assert!(played == *data);
    }

    #[test]
    fn recognizes_redirects_by_their_signature() {
        let original = "https://rr1---sn-a.googlevideo.com/videoplayback?itag=140&sig=abc";
        assert!(is_redirect_of(
            "https://rr5---sn-b.googlevideo.com/videoplayback?itag=140&sig=abc&cms_redirect=yes",
            original
        ));
        assert!(!is_redirect_of(original, original));
        assert!(!is_redirect_of("https://rr1---sn-a.googlevideo.com/videoplayback?itag=140&sig=new", original));
    }

    #[test]
    fn parses_valid_and_invalid_http_ranges() {
        assert_eq!(parse_http_range("bytes=0-", 1000), Some((0, 999)));
        assert_eq!(parse_http_range("bytes=128-", 1000), Some((128, 999)));
        assert_eq!(parse_http_range("bytes=0-16383", 1000), Some((0, 999)));
        assert_eq!(parse_http_range("bytes=100-250", 1000), Some((100, 250)));
        assert_eq!(parse_http_range("BYTES=10-20, 30-40", 1000), Some((10, 20)));
        assert_eq!(parse_http_range("bytes=-200", 1000), Some((800, 999)));
        assert_eq!(parse_http_range("bytes=-5000", 1000), Some((0, 999)));

        assert_eq!(parse_http_range("bytes=-0", 1000), None);
        assert_eq!(parse_http_range("bytes=1000-", 1000), None);
        assert_eq!(parse_http_range("bytes=300-200", 1000), None);
        assert_eq!(parse_http_range("items=0-10", 1000), None);
        assert_eq!(parse_http_range("bytes=0-10", 0), None);
    }

    #[test]
    fn rewrites_and_appends_youtube_range_param() {
        assert_eq!(
            with_range_param(
                "https://rr1.googlevideo.com/videoplayback?expire=123&itag=140",
                0,
                262_143
            ),
            "https://rr1.googlevideo.com/videoplayback?expire=123&itag=140&range=0-262143"
        );
        assert_eq!(
            with_range_param(
                "https://rr1.googlevideo.com/videoplayback?expire=123&range=0-16383&itag=140",
                262_144,
                1_310_719
            ),
            "https://rr1.googlevideo.com/videoplayback?expire=123&itag=140&range=262144-1310719"
        );
        assert_eq!(
            with_range_param("https://example.invalid/audio", 0, 16_383),
            "https://example.invalid/audio?range=0-16383"
        );
    }

    #[test]
    fn a_used_entry_outlives_unused_ones() {
        let mut cache = HeadCache::default();
        for token in ["a", "b"] {
            cache.insert_within(token.to_string(), Arc::new(vec![1]), 2);
        }
        assert!(cache.touch("a"));
        cache.insert_within("c".to_string(), Arc::new(vec![1]), 2);
        assert!(cache.get("a").is_some() && cache.get("b").is_none());
        assert!(!cache.touch("b"));
    }

    #[test]
    fn head_cache_evicts_oldest_beyond_its_limit() {
        let mut cache = HeadCache::default();
        for i in 0..=MAX_HEAD_CACHE_ENTRIES {
            cache.insert(format!("s{i}"), Arc::new(vec![i as u8; 4]));
        }
        assert!(cache.get("s0").is_none());
        for i in 1..=MAX_HEAD_CACHE_ENTRIES {
            assert_eq!(cache.get(&format!("s{i}")).unwrap().as_slice(), &[i as u8; 4]);
        }
    }

    #[test]
    fn detects_proxyable_urls_and_extracts_tokens() {
        assert!(is_proxyable_youtube_stream(
            "https://rr2---sn-abc.googlevideo.com/videoplayback?itag=140",
            Some(4_905_628)
        ));
        assert!(!is_proxyable_youtube_stream(
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/foo.m3u8",
            Some(4_905_628)
        ));
        assert!(!is_proxyable_youtube_stream(
            "https://rr2---sn-abc.googlevideo.com/videoplayback?itag=140",
            None
        ));
        assert_eq!(
            extract_token_from_proxy_url("http://127.0.0.1:54321/stream/s7.m4a"),
            Some("s7".to_string())
        );
        assert_eq!(
            extract_token_from_proxy_url("https://rr1.googlevideo.com/videoplayback"),
            None
        );
    }

    #[test]
    fn registry_evicts_oldest_beyond_cap_and_touches_active() {
        let next_id = AtomicU64::new(1);
        let mut reg = StreamRegistry::default();
        for i in 0..MAX_REGISTRATIONS {
            let (_, evicted) = reg.register(
                &next_id,
                format!("https://rr1.googlevideo.com/videoplayback?id={}", i),
                1000,
                "audio/mp4".to_string(),
                "UA".to_string(),
                None,
            );
            assert!(evicted.is_none());
        }
        // Touch s1 so s2 becomes the oldest entry.
        assert!(reg.get_and_touch("s1").is_some());

        let (tok, evicted) = reg.register(
            &next_id,
            "https://rr1.googlevideo.com/videoplayback?id=new".to_string(),
            1000,
            "audio/mp4".to_string(),
            "UA".to_string(),
            None,
        );
        let newest = format!("s{}", MAX_REGISTRATIONS + 1);
        assert_eq!(tok, newest);
        assert_eq!(evicted.as_deref(), Some("s2"));
        assert!(reg.contains("s1"));
        assert!(!reg.contains("s2"));
        assert!(reg.contains(&newest));
    }

    #[test]
    fn recent_chunk_cache_serves_sliding_ranges_and_enforces_its_cap() {
        let mut cache = RecentChunkCache::default();
        for i in 0..MAX_RECENT_CHUNKS as u64 + 2 {
            let start = i * RECENT_CHUNK_BYTES as u64;
            cache.insert("s1", start, vec![i as u8; RECENT_CHUNK_BYTES]);
        }
        assert_eq!(cache.chunks.len(), MAX_RECENT_CHUNKS);
        assert_eq!(cache.total_bytes, MAX_RECENT_CACHE_BYTES);
        assert!(cache.get_covering("s1", 0).is_none());
        assert!(cache.get_covering("s1", RECENT_CHUNK_BYTES as u64).is_none());

        // Chunk 2 starts at 2 * 256 KiB and should be present with exact byte offset.
        let seek_pos = 2 * RECENT_CHUNK_BYTES as u64 + 1234;
        let (chunk, off) = cache.get_covering("s1", seek_pos).expect("chunk 2 hit");
        assert_eq!(off, 1234);
        assert_eq!(chunk[off], 2u8);

        // Next cached gap boundary lookup.
        assert_eq!(
            cache.next_cached_start_after("s1", 100),
            Some(2 * RECENT_CHUNK_BYTES as u64)
        );

        // The paired audio stream must not erase the video stream's cached bytes.
        cache.insert("s2", 0, vec![9u8; 4096]);
        assert!(cache.get_covering("s1", seek_pos).is_some());
        let (s2_chunk, s2_off) = cache.get_covering("s2", 100).expect("s2 hit");
        assert_eq!(s2_off, 100);
        assert_eq!(s2_chunk[100], 9u8);
        assert!(cache.get_covering("s1", 100).is_none());
        assert!(cache.total_bytes <= MAX_RECENT_CACHE_BYTES);
        cache.remove("s1");
        assert!(cache.get_covering("s1", seek_pos).is_none());
        assert!(cache.get_covering("s2", 100).is_some());
        assert_eq!(cache.total_bytes, 4096);
    }
}
