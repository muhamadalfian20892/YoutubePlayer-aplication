//! Lightweight local loopback HTTP/1.1 Range proxy for YouTube `googlevideo.com` audio.
//!
//! LibVLC issues open-ended `Range: bytes=0-` requests, which YouTube GVS throttles down to
//! ~25 KB/s on many tracks. This proxy translates LibVLC's byte-range requests into YouTube-native
//! bounded `&range=start-end` chunks (up to 1 MiB) over a persistent
//! keep-alive `reqwest::blocking::Client`, with a 2-entry (512 KiB max) RAM head cache plus a
//! bounded 2 MiB (8 x 256 KiB) sliding chunk cache shared by concurrent audio and video requests.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use reqwest::blocking::Client;

pub const FIRST_CHUNK_BYTES: u64 = 256 * 1024;
pub const NEXT_CHUNK_BYTES: u64 = 1024 * 1024;
pub const RECENT_CHUNK_BYTES: usize = 256 * 1024;
pub const MAX_RECENT_CHUNKS: usize = 8;
pub const MAX_RECENT_CACHE_BYTES: usize = MAX_RECENT_CHUNKS * RECENT_CHUNK_BYTES;
pub const MAX_REGISTRATIONS: usize = 16;
pub const MAX_HEAD_CACHE_ENTRIES: usize = 2;
const MIN_PARTIAL_CACHE_BYTES: usize = 16 * 1024;
const MIN_UPSTREAM_CHUNK_BYTES: u64 = 16 * 1024;
const MAX_UPSTREAM_ATTEMPTS: u8 = 7;
pub const UPSTREAM_RETRY_BUDGET: Duration = Duration::from_secs(35);
const UPSTREAM_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone)]
struct RegisteredStream {
    token: String,
    upstream_url: String,
    content_length: u64,
    mime_type: String,
    user_agent: String,
}

#[derive(Debug, Default)]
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
            upstream_url,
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
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &token) {
            self.entries.remove(pos);
        }
        while self.entries.len() >= MAX_HEAD_CACHE_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back((token, bytes));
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

/// Bounded 2 MiB (up to 8 x 256 KiB chunks) LRU cache keyed by stream token and byte offset.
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
    recent_cache: Mutex<RecentChunkCache>,
    client: Client,
}

impl ProxyState {
    fn get_stream(&self, token: &str) -> Option<RegisteredStream> {
        self.registry
            .lock()
            .ok()
            .and_then(|mut reg| reg.get_and_touch(token))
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
        .connect_timeout(Duration::from_secs(5))
        .timeout(UPSTREAM_REQUEST_TIMEOUT)
        .pool_max_idle_per_host(4)
        .build()
        .map_err(|e| format!("Failed to build stream proxy HTTP client: {}", e))?;

    let state = Arc::new(ProxyState {
        port,
        next_id: AtomicU64::new(1),
        registry: Mutex::new(StreamRegistry::default()),
        head_cache: Mutex::new(HeadCache::default()),
        recent_cache: Mutex::new(RecentChunkCache::default()),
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
        )
    };
    if let Some(old_tok) = evicted {
        if let Ok(mut cache) = state.head_cache.lock() {
            cache.remove(&old_tok);
        }
        if let Ok(mut recent) = state.recent_cache.lock() {
            recent.remove(&old_tok);
        }
    }
    Ok(format!(
        "http://127.0.0.1:{}/stream/{}.{}",
        state.port, token, ext
    ))
}

/// Pre-fetches only the first 256 KiB (`&range=0-262143`) into the bounded 2-entry RAM head cache.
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

    let end = (stream.content_length - 1).min(FIRST_CHUNK_BYTES - 1);
    let range_url = with_range_param(&stream.upstream_url, 0, end);
    let Ok(resp) = state
        .client
        .get(&range_url)
        .header("User-Agent", &stream.user_agent)
        .send()
    else {
        return false;
    };
    let status = resp.status().as_u16();
    if status != 200 && status != 206 {
        return false;
    }

    let cap = (end + 1) as usize;
    let mut bytes = Vec::with_capacity(cap);
    if resp.take(FIRST_CHUNK_BYTES).read_to_end(&mut bytes).is_err() || bytes.is_empty() {
        return false;
    }
    state.head_cache_insert(stream.token, Arc::new(bytes));
    true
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

fn trace(line: std::fmt::Arguments<'_>) {
    if let Some(path) = std::env::var_os("TUNEVIA_TEST_PROXY_LOG") {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{:?} {}", std::time::SystemTime::now(), line);
        }
    }
}

fn handle_connection(mut stream: TcpStream, state: Arc<ProxyState>) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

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

    trace(format_args!("{} {} request {}-{} of {}", token, method, start, end, total_len));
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

    let mut pos = start;
    let mut buf = [0u8; 32 * 1024];
    let mut upstream_chunk_bytes = FIRST_CHUNK_BYTES;
    while pos <= end {
        // Fast path 1: serve initial bytes immediately from the bounded 2-entry RAM head cache.
        if let Some(head) = state.head_cache_get(&reg.token) {
            let cached_len = head.len() as u64;
            if pos < cached_len {
                let slice_end = (end + 1).min(cached_len) as usize;
                let slice_start = pos as usize;
                if stream.write_all(&head[slice_start..slice_end]).is_err() {
                    return;
                }
                let _ = stream.flush();
                pos = slice_end as u64;
                continue;
            }
        }

        // Fast path 2: serve recent seek/playback bytes from the bounded 2 MiB RAM cache.
        if let Some((chunk, offset)) = state.recent_cache_get(&reg.token, pos) {
            let avail = (chunk.len() - offset) as u64;
            let take = avail.min(end - pos + 1) as usize;
            if stream.write_all(&chunk[offset..offset + take]).is_err() {
                return;
            }
            let _ = stream.flush();
            pos += take as u64;
            continue;
        }

        let mut chunk_end = pos.saturating_add(upstream_chunk_bytes - 1).min(end);
        if let Some(next_cached) = state.recent_cache_next_start(&reg.token, pos) {
            if next_cached > pos && next_cached <= chunk_end {
                chunk_end = next_cached - 1;
            }
        }
        let mut fetched_ok = false;
        let started = Instant::now();
        for attempt in 0..MAX_UPSTREAM_ATTEMPTS {
            if attempt > 0 {
                let delay = Duration::from_millis(250 << (attempt - 1).min(3));
                if started.elapsed().saturating_add(delay) >= UPSTREAM_RETRY_BUDGET {
                    break;
                }
                std::thread::sleep(delay);
                // Smaller requests give a slow or intermittent connection a shorter span to fill.
                upstream_chunk_bytes = ((chunk_end - pos + 1) / 4).max(MIN_UPSTREAM_CHUNK_BYTES);
                chunk_end = chunk_end.min(pos.saturating_add(upstream_chunk_bytes - 1));
            }
            let remaining = UPSTREAM_RETRY_BUDGET.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                break;
            }
            let expected = chunk_end - pos + 1;
            let range_url = with_range_param(&reg.upstream_url, pos, chunk_end);
            let resp = state
                .client
                .get(&range_url)
                .timeout(remaining.min(UPSTREAM_REQUEST_TIMEOUT))
                .header("User-Agent", &reg.user_agent)
                .send();
            trace(format_args!("{} upstream {}-{} #{} {:?} in {:?}", token, pos, chunk_end, attempt, resp.as_ref().map(|r| (r.status().as_u16(), r.content_length())).map_err(|e| (e.is_timeout(), e.is_connect())), started.elapsed()));
            let mut resp = match resp {
                Ok(r) if r.status().as_u16() == 200 || r.status().as_u16() == 206 => r,
                Ok(r) if !r.status().is_server_error()
                    && !matches!(r.status().as_u16(), 408 | 429) => return,
                _ => continue,
            };

            let capture_head = pos == 0
                && attempt == 0
                && expected <= FIRST_CHUNK_BYTES
                && (expected >= 64 * 1024 || expected == total_len);
            let mut head_capture = if capture_head {
                Some(Vec::with_capacity(expected as usize))
            } else {
                None
            };

            let mut cache_chunk_start = pos;
            let mut cache_acc: Vec<u8> = Vec::with_capacity(
                (expected as usize).min(RECENT_CHUNK_BYTES),
            );

            let mut copied: u64 = 0;
            let mut upstream_err = false;
            while copied < expected {
                let want = ((expected - copied) as usize).min(buf.len());
                match resp.read(&mut buf[..want]) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Some(ref mut cap) = head_capture {
                            cap.extend_from_slice(&buf[..n]);
                        }
                        let mut slice = &buf[..n];
                        while !slice.is_empty() {
                            let space = RECENT_CHUNK_BYTES - cache_acc.len();
                            let take = space.min(slice.len());
                            cache_acc.extend_from_slice(&slice[..take]);
                            slice = &slice[take..];
                            if cache_acc.len() == RECENT_CHUNK_BYTES {
                                let completed = std::mem::replace(
                                    &mut cache_acc,
                                    Vec::with_capacity(RECENT_CHUNK_BYTES),
                                );
                                state.recent_cache_insert(&reg.token, cache_chunk_start, completed);
                                cache_chunk_start += RECENT_CHUNK_BYTES as u64;
                            }
                        }
                        if stream.write_all(&buf[..n]).is_err() {
                            // Save any substantial partial chunk already fetched before client closed socket.
                            if cache_acc.len() >= MIN_PARTIAL_CACHE_BYTES {
                                state.recent_cache_insert(&reg.token, cache_chunk_start, cache_acc);
                            }
                            return;
                        }
                        copied += n as u64;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        upstream_err = true;
                        break;
                    }
                }
            }

            if !cache_acc.is_empty() && (!upstream_err || cache_acc.len() >= MIN_PARTIAL_CACHE_BYTES)
            {
                state.recent_cache_insert(&reg.token, cache_chunk_start, cache_acc);
            }

            if let Some(cap) = head_capture {
                if !cap.is_empty() && copied == expected {
                    state.head_cache_insert(reg.token.clone(), Arc::new(cap));
                }
            }

            trace(format_args!("{} completed {} of {} at {}", token, copied, expected, pos));
            if copied > 0 {
                pos += copied;
                if copied < expected {
                    // Resume at the first unsent byte while keeping the VLC response open.
                    upstream_chunk_bytes = (copied * 2).clamp(MIN_UPSTREAM_CHUNK_BYTES, NEXT_CHUNK_BYTES);
                } else if attempt == 0 && expected == upstream_chunk_bytes
                    && started.elapsed() < UPSTREAM_REQUEST_TIMEOUT / 2
                {
                    upstream_chunk_bytes = (upstream_chunk_bytes * 2).min(NEXT_CHUNK_BYTES);
                }
                fetched_ok = true;
                break;
            }
        }

        if !fetched_ok {
            return;
        }
    }
    let _ = stream.flush();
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
    fn head_cache_evicts_oldest_beyond_two_entries() {
        let mut cache = HeadCache::default();
        cache.insert("s1".to_string(), Arc::new(vec![1u8; 4]));
        cache.insert("s2".to_string(), Arc::new(vec![2u8; 4]));
        assert!(cache.get("s1").is_some());
        assert!(cache.get("s2").is_some());

        cache.insert("s3".to_string(), Arc::new(vec![3u8; 4]));
        assert!(cache.get("s1").is_none());
        assert_eq!(cache.get("s2").unwrap().as_slice(), &[2u8; 4]);
        assert_eq!(cache.get("s3").unwrap().as_slice(), &[3u8; 4]);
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
        );
        assert_eq!(tok, "s17");
        assert_eq!(evicted.as_deref(), Some("s2"));
        assert!(reg.contains("s1"));
        assert!(!reg.contains("s2"));
        assert!(reg.contains("s17"));
    }

    #[test]
    fn recent_chunk_cache_serves_sliding_ranges_and_enforces_2mib_cap() {
        let mut cache = RecentChunkCache::default();
        for i in 0..10u64 {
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
