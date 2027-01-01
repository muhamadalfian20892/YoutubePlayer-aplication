//! Google sign-in with a code, the way a TV does it, and the account pages for that kind of sign-in.
//!
//! The user approves the code in their normal browser, where they only pick an account they already
//! use. YouTube accepts this sign-in for its TV pages and its TV player, which also plays the account's
//! restricted videos (see `player_script.rs`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::account::{self, Entry, ERR_NOT_ALLOWED, ERR_SIGNED_OUT};
use super::innertube::{linked_channel_id, runs_text};
use crate::core::settings::TrackItem;
use crate::core::utils::parse_duration_str;

const ORIGIN: &str = "https://www.youtube.com";
pub const TV_UA: &str = "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/Version";
pub const FALLBACK_CLIENT_VERSION: &str = "7.20261220.19.00";
const SCOPE: &str = "http://gdata.youtube.com https://www.googleapis.com/auth/youtube-paid-content";
const SESSION_FILE: &str = "account-tv.dat";
/// Marks a channel that YouTube only identifies by a page of its TV app.
const PAGE_PREFIX: &str = "page:";

/// A newer sign-in, or signing out, replaced this one.
pub const ERR_REPLACED: &str = "This sign-in was replaced by a newer one.";
/// YouTube offers no codes at the moment, so another way to sign in is needed.
pub const ERR_UNAVAILABLE: &str = "YouTube does not offer this kind of sign-in right now.";
const ERR_DENIED: &str = "Access was not allowed in the browser.";
const ERR_EXPIRED: &str = "The sign-in code has expired. Please try again.";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Session {
    refresh_token: String,
    client_id: String,
    client_secret: String,
    #[serde(default)]
    client_version: String,
    #[serde(default)]
    name: String,
    /// Set when the chosen YouTube channel is a brand channel of the Google account.
    #[serde(default)]
    page_id: String,
}

struct AccessToken {
    refresh_token: String,
    value: String,
    expires: Instant,
}

static ATTEMPT: AtomicU64 = AtomicU64::new(0);
static ACCESS: Mutex<Option<AccessToken>> = Mutex::new(None);

fn session_path() -> PathBuf {
    crate::core::paths::get_app_data_dir().join(SESSION_FILE)
}

fn session_slot() -> &'static Mutex<Option<Arc<Session>>> {
    static SLOT: OnceLock<Mutex<Option<Arc<Session>>>> = OnceLock::new();
    SLOT.get_or_init(|| {
        let saved = account::read_sealed::<Session>(&session_path()).filter(|s| !s.refresh_token.is_empty());
        Mutex::new(saved.map(Arc::new))
    })
}

fn current_session() -> Option<Arc<Session>> {
    session_slot().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn is_signed_in() -> bool {
    current_session().is_some()
}

pub fn account_name() -> String {
    current_session().map(|s| s.name.clone()).unwrap_or_default()
}

/// Ends a sign-in that still waits for the browser.
pub fn cancel_sign_in() {
    ATTEMPT.fetch_add(1, Ordering::SeqCst);
}

pub fn sign_out() {
    cancel_sign_in();
    let old = session_slot().lock().unwrap_or_else(|e| e.into_inner()).take();
    *ACCESS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let _ = std::fs::remove_file(session_path());
    if let Some(old) = old {
        // Also ends the access on Google's side. Without a connection only the local copy goes.
        std::thread::spawn(move || {
            if let Ok(client) = account::client() {
                let _ = client.post(format!("{ORIGIN}/o/oauth2/revoke")).form(&[("token", &old.refresh_token)]).send();
            }
        });
    }
}

/// What YouTube's own TV page uses to ask for a code.
struct TvApp {
    client_id: String,
    client_secret: String,
    version: String,
}

fn fetch_tv_app() -> Result<TvApp, String> {
    let html = account::client()?
        .get(format!("{ORIGIN}/tv"))
        .header("User-Agent", TV_UA)
        .header("Referer", format!("{ORIGIN}/tv"))
        .send()
        .and_then(|resp| resp.text())
        .map_err(|e| format!("Could not reach YouTube: {}", e.without_url()))?;
    parse_tv_app(&html).ok_or_else(|| ERR_UNAVAILABLE.to_string())
}

fn parse_tv_app(html: &str) -> Option<TvApp> {
    let app = Regex::new(r#"clientId:"([^"]+\.apps\.googleusercontent\.com)",\w+:"([^"]+)""#).ok()?;
    let version = Regex::new(r#""INNERTUBE_CLIENT_VERSION":"([^"]+)""#).ok()?;
    let found = app.captures(html)?;
    Some(TvApp {
        client_id: found[1].to_string(),
        client_secret: found[2].to_string(),
        version: version.captures(html).map_or(FALLBACK_CLIENT_VERSION, |v| v.get(1).map_or("", |m| m.as_str())).to_string(),
    })
}

fn oauth(path: &str, body: &Value) -> Result<Value, String> {
    account::client()?
        .post(format!("{ORIGIN}/o/oauth2/{path}"))
        .header("User-Agent", TV_UA)
        .json(body)
        .send()
        .and_then(|resp| resp.json::<Value>())
        .map_err(|e| format!("Could not reach YouTube: {}", e.without_url()))
}

/// The page where the user approves the code, with the code already filled in.
fn approval_url(page: &str, code: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(page).ok()?;
    let host_ok = url.host_str().is_some_and(|host| {
        ["google.com", "youtube.com"].iter().any(|site| host == *site || host.ends_with(&format!(".{site}")))
    });
    if url.scheme() != "https" || !host_ok {
        return None;
    }
    url.query_pairs_mut().append_pair("user_code", code);
    Some(url.into())
}

/// Signs in through the user's normal browser. `on_code` gets the code and the page to open. Blocks
/// until the user has answered there, the code expires, or another sign-in replaces this one.
pub fn sign_in(on_code: impl Fn(&str, &str)) -> Result<String, String> {
    let attempt = ATTEMPT.fetch_add(1, Ordering::SeqCst) + 1;
    let replaced = || ATTEMPT.load(Ordering::SeqCst) != attempt;
    let app = fetch_tv_app()?;
    let answer = oauth(
        "device/code",
        &json!({ "client_id": app.client_id, "scope": SCOPE, "device_id": device_id(), "device_model": "ytlr::" }),
    )?;
    let text = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or("");
    let (device_code, user_code) = (text("device_code"), text("user_code"));
    let page = approval_url(text("verification_url"), user_code);
    let Some(page) = page.filter(|_| !device_code.is_empty() && !user_code.is_empty()) else {
        return Err(ERR_UNAVAILABLE.to_string());
    };
    if replaced() {
        return Err(ERR_REPLACED.to_string());
    }
    on_code(user_code, &page);

    let lifetime = answer.get("expires_in").and_then(Value::as_u64).unwrap_or(1800).min(3600);
    let deadline = Instant::now() + Duration::from_secs(lifetime);
    let mut interval = answer.get("interval").and_then(Value::as_u64).unwrap_or(5).clamp(3, 60);
    let tokens = loop {
        for _ in 0..interval * 4 {
            if replaced() {
                return Err(ERR_REPLACED.to_string());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if Instant::now() >= deadline {
            return Err(ERR_EXPIRED.to_string());
        }
        // A dropped connection must not end the sign-in while the user is still in the browser.
        let Ok(reply) = oauth(
            "token",
            &json!({
                "code": device_code,
                "client_id": app.client_id,
                "client_secret": app.client_secret,
                "grant_type": "http://oauth.net/grant_type/device/1.0"
            }),
        ) else {
            continue;
        };
        match reply.get("error").and_then(Value::as_str) {
            None => break reply,
            Some("authorization_pending") => {}
            Some("slow_down") => interval += 5,
            Some("access_denied") => return Err(ERR_DENIED.to_string()),
            Some("expired_token") => return Err(ERR_EXPIRED.to_string()),
            Some(_) => return Err(ERR_UNAVAILABLE.to_string()),
        }
    };

    let mut session = Session {
        refresh_token: tokens.get("refresh_token").and_then(Value::as_str).unwrap_or("").to_string(),
        client_id: app.client_id,
        client_secret: app.client_secret,
        client_version: app.version,
        name: "YouTube".to_string(),
        page_id: String::new(),
    };
    if session.refresh_token.is_empty() || !remember_access(&session, &tokens) {
        return Err(ERR_UNAVAILABLE.to_string());
    }
    let accounts = request(
        &session,
        "account/accounts_list",
        &json!({ "accountReadMask": { "returnOwner": true, "returnBrandAccounts": true, "returnPersonaAccounts": false } }),
    );
    match accounts {
        Ok(val) => {
            if let Some((name, page_id)) = parse_account(&val) {
                session.name = name;
                session.page_id = page_id;
            }
        }
        Err(e) if e == ERR_SIGNED_OUT => return Err("YouTube did not accept this sign-in. Please try again.".to_string()),
        Err(_) => {}
    }
    let mut slot = session_slot().lock().unwrap_or_else(|e| e.into_inner());
    if replaced() {
        return Err(ERR_REPLACED.to_string());
    }
    account::write_sealed(&session_path(), &session)?;
    let name = session.name.clone();
    *slot = Some(Arc::new(session));
    Ok(name)
}

fn device_id() -> String {
    use rand::Rng;
    format!("{:032x}", rand::thread_rng().gen::<u128>())
}

fn remember_access(session: &Session, tokens: &Value) -> bool {
    let Some(value) = tokens.get("access_token").and_then(Value::as_str) else {
        return false;
    };
    let lifetime = tokens.get("expires_in").and_then(Value::as_u64).unwrap_or(3600).min(86_400);
    *ACCESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(AccessToken {
        refresh_token: session.refresh_token.clone(),
        value: value.to_string(),
        expires: Instant::now() + Duration::from_secs(lifetime.saturating_sub(120)),
    });
    true
}

/// The short-lived token for requests. `rejected` is one that YouTube no longer accepts.
fn access_token(session: &Session, rejected: Option<&str>) -> Result<String, String> {
    // Held for the whole renewal, so several requests never renew at the same time.
    static RENEWING: Mutex<()> = Mutex::new(());
    let _guard = RENEWING.lock().unwrap_or_else(|e| e.into_inner());
    let cached = || {
        let access = ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        access
            .as_ref()
            .filter(|a| a.refresh_token == session.refresh_token && Instant::now() < a.expires)
            .map(|a| a.value.clone())
            .filter(|value| rejected != Some(value.as_str()))
    };
    if let Some(token) = cached() {
        return Ok(token);
    }
    let reply = oauth(
        "token",
        &json!({
            "refresh_token": session.refresh_token,
            "client_id": session.client_id,
            "client_secret": session.client_secret,
            "grant_type": "refresh_token"
        }),
    )?;
    if !remember_access(session, &reply) {
        return Err(match reply.get("error").and_then(Value::as_str) {
            Some("invalid_grant" | "invalid_client" | "unauthorized_client" | "deleted_client") => ERR_SIGNED_OUT,
            _ => "YouTube did not renew the sign-in. Please try again later.",
        }
        .to_string());
    }
    cached().ok_or_else(|| ERR_SIGNED_OUT.to_string())
}

fn request(session: &Session, endpoint: &str, payload: &Value) -> Result<Value, String> {
    let version = if session.client_version.is_empty() { FALLBACK_CLIENT_VERSION } else { &session.client_version };
    request_as(session, version, endpoint, payload)
}

fn request_as(session: &Session, version: &str, endpoint: &str, payload: &Value) -> Result<Value, String> {
    let mut body = payload.clone();
    body["context"] = json!({ "client": { "clientName": "TVHTML5", "clientVersion": version, "hl": "en" } });
    let mut rejected: Option<String> = None;
    loop {
        let token = access_token(session, rejected.as_deref())?;
        let mut req = account::client()?
            .post(format!("{ORIGIN}/youtubei/v1/{endpoint}?prettyPrint=false"))
            .header("User-Agent", TV_UA)
            .header("Authorization", format!("Bearer {token}"))
            .header("Referer", format!("{ORIGIN}/tv"))
            .header("X-Youtube-Client-Name", "7")
            .header("X-Youtube-Client-Version", version);
        if !session.page_id.is_empty() {
            req = req.header("X-Goog-PageId", &session.page_id);
        }
        let resp = req.json(&body).send().map_err(|e| format!("Could not reach YouTube: {}", e.without_url()))?;
        return match resp.status().as_u16() {
            401 if rejected.is_none() => {
                rejected = Some(token);
                continue;
            }
            401 => Err(ERR_SIGNED_OUT.to_string()),
            403 => Err(ERR_NOT_ALLOWED.to_string()),
            200..=299 => resp.json::<Value>().map_err(|e| e.without_url().to_string()),
            code => Err(format!("YouTube returned an error ({code}).")),
        };
    }
}

pub fn call(endpoint: &str, payload: &Value) -> Result<Value, String> {
    let session = current_session().ok_or(ERR_SIGNED_OUT)?;
    request(&session, endpoint, payload)
}

/// Like [`call`], but as a given version of the TV app.
pub fn call_as(version: &str, endpoint: &str, payload: &Value) -> Result<Value, String> {
    let session = current_session().ok_or(ERR_SIGNED_OUT)?;
    request_as(&session, version, endpoint, payload)
}

/// Adds a video to the account's watch history, the same way the TV app does when playback starts.
pub fn add_to_watch_history(video_id: &str) -> Result<(), String> {
    let session = current_session().ok_or(ERR_SIGNED_OUT)?;
    // Without a recent player version, counted in days, YouTube leaves the history links out.
    let version = (account::unix_now() / 86_400).saturating_sub(20);
    let val = request(
        &session,
        "player",
        &json!({
            "videoId": video_id,
            "playbackContext": { "contentPlaybackContext": { "signatureTimestamp": version } }
        }),
    )?;
    let url = account::watch_history_url(&val)?;
    let mut req = account::client()?
        .get(url)
        .header("User-Agent", TV_UA)
        .header("Authorization", format!("Bearer {}", access_token(&session, None)?));
    if !session.page_id.is_empty() {
        req = req.header("X-Goog-PageId", &session.page_id);
    }
    let status = req.send().map_err(|e| e.without_url().to_string())?.status();
    if status.is_success() {
        Ok(())
    } else {
        Err(format!("YouTube returned an error ({}).", status.as_u16()))
    }
}

/// Calls `visit` for every value stored under one of `keys`, in page order.
fn for_each_key<'a>(val: &'a Value, keys: &[&str], visit: &mut dyn FnMut(&str, &'a Value)) {
    match val {
        Value::Object(map) => {
            for (key, inner) in map {
                if keys.contains(&key.as_str()) {
                    visit(key, inner);
                } else {
                    for_each_key(inner, keys, visit);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| for_each_key(v, keys, visit)),
        _ => {}
    }
}

/// The name and brand channel ID of the account that was chosen in the browser.
fn parse_account(val: &Value) -> Option<(String, String)> {
    let mut items = Vec::new();
    for_each_key(val, &["accountItem", "accountItemRenderer"], &mut |_, item| items.push(item));
    let flag = |item: &&&Value, key: &str| item.get(key).and_then(Value::as_bool) == Some(true);
    let item = items
        .iter()
        .find(|item| flag(item, "isSelected"))
        .or_else(|| items.iter().find(|item| flag(item, "hasChannel")))
        .or_else(|| items.first())?;
    let name = ["accountName", "channelHandle", "accountByline"]
        .iter()
        .map(|key| runs_text(item.get(*key).unwrap_or(&Value::Null)))
        .find(|name| !name.is_empty())?;
    let page_id = account::find_key(item, "pageId").and_then(Value::as_str).unwrap_or("");
    Some((name, page_id.to_string()))
}

fn content_kind(val: &Value) -> &str {
    let kind = val.get("contentType").and_then(Value::as_str).unwrap_or("");
    kind.trim_start_matches("TILE_CONTENT_TYPE_").trim_start_matches("LOCKUP_CONTENT_TYPE_")
}

/// Title, first line below it, and the text on the thumbnail of a card.
fn card_texts(key: &str, card: &Value) -> (String, String, String) {
    if key == "lockupViewModel" {
        let text = |path: &str| card.pointer(path).and_then(Value::as_str).unwrap_or("").to_string();
        let badge = card.get("contentImage").and_then(|image| account::find_key(image, "thumbnailBadgeViewModel"));
        return (
            text("/metadata/lockupMetadataViewModel/title/content"),
            text("/metadata/lockupMetadataViewModel/metadata/contentMetadataViewModel/metadataRows/0/metadataParts/0/text/content"),
            badge.and_then(|b| b.get("text")).and_then(Value::as_str).unwrap_or("").to_string(),
        );
    }
    let text = |path: &str| card.pointer(path).map(runs_text).unwrap_or_default();
    let overlay = card.get("header").and_then(|h| account::find_key(h, "thumbnailOverlayTimeStatusRenderer"));
    (
        text("/metadata/tileMetadataRenderer/title"),
        text("/metadata/tileMetadataRenderer/lines/0/lineRenderer/items/0/lineItemRenderer/text"),
        overlay.and_then(|o| o.get("text")).map(runs_text).unwrap_or_default(),
    )
}

const CARDS: [&str; 2] = ["tileRenderer", "lockupViewModel"];

pub fn parse_videos(val: &Value) -> Vec<TrackItem> {
    let mut out: Vec<TrackItem> = Vec::new();
    for_each_key(val, &CARDS, &mut |key, card| {
        if !matches!(content_kind(card), "VIDEO" | "MUSIC") {
            return;
        }
        let id = card.get("contentId").and_then(Value::as_str).unwrap_or("");
        let (title, uploader, length) = card_texts(key, card);
        if id.is_empty() || title.is_empty() || out.iter().any(|t| t.id == id) {
            return;
        }
        let channel_id = linked_channel_id(card).unwrap_or("").to_string();
        out.push(TrackItem {
            id: id.to_string(),
            title,
            uploader,
            url: format!("{ORIGIN}/watch?v={id}"),
            duration: parse_duration_str(&length),
            duration_string: length,
            channel_url: if channel_id.is_empty() { String::new() } else { format!("{ORIGIN}/channel/{channel_id}") },
            channel_id,
            timestamp: String::new(),
            source: "youtube".to_string(),
        });
    });
    out
}

pub fn parse_playlists(val: &Value) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for_each_key(val, &CARDS, &mut |key, card| {
        if !matches!(content_kind(card), "PLAYLIST" | "ALBUM" | "PODCAST") {
            return;
        }
        let id = card.get("contentId").and_then(Value::as_str).unwrap_or("");
        let id = id.strip_prefix("VL").unwrap_or(id).to_string();
        let (title, _, count) = card_texts(key, card);
        let known = out.iter().any(|e| matches!(e, Entry::Playlist { id: seen, .. } if *seen == id));
        if !id.is_empty() && !title.is_empty() && !known {
            out.push(Entry::Playlist { id, title, count });
        }
    });
    out
}

/// The Subscriptions page has one tab for all videos, followed by one for every channel.
pub fn parse_channels(val: &Value) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for_each_key(val, &["tabRenderer", "expandableTabRenderer"], &mut |_, tab| {
        let title = tab.get("title").map(|t| t.as_str().map_or_else(|| runs_text(t), str::to_string)).unwrap_or_default();
        let Some(endpoint) = tab.pointer("/endpoint/browseEndpoint") else { return };
        let page = endpoint.get("browseId").and_then(Value::as_str).unwrap_or("");
        let params = endpoint.get("params").and_then(Value::as_str).unwrap_or("");
        let id = if page.starts_with("UC") {
            page.to_string()
        } else if !page.is_empty() && !params.is_empty() && tab.get("thumbnail").is_some() {
            format!("{PAGE_PREFIX}{page}:{params}")
        } else {
            return;
        };
        let known = out.iter().any(|e| matches!(e, Entry::Channel { id: seen, .. } if *seen == id));
        if !title.is_empty() && !known {
            out.push(Entry::Channel { id, title });
        }
    });
    out
}

/// The request for a channel that `parse_channels` could only identify by its page.
pub fn channel_page(id: &str) -> Option<Value> {
    let (page, params) = id.strip_prefix(PAGE_PREFIX)?.split_once(':')?;
    Some(json!({ "browseId": page, "params": params }))
}

/// The token for more of the whole page. Single shelves have tokens too, which only widen that shelf.
pub fn next_page(val: &Value) -> Option<String> {
    fn walk(val: &Value, in_shelves: bool) -> Option<String> {
        match val {
            Value::Object(map) => map
                .get("nextContinuationData")
                .and_then(|data| data.get("continuation"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    map.iter()
                        .filter(|(key, _)| in_shelves || key.as_str() != "shelfRenderer")
                        .filter(|(key, _)| !CARDS.contains(&key.as_str()))
                        .find_map(|(_, v)| walk(v, in_shelves))
                }),
            Value::Array(items) => items.iter().find_map(|v| walk(v, in_shelves)),
            _ => None,
        }
    }
    walk(val, false).or_else(|| walk(val, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(kind: &str, id: &str, title: &str, line: Value, length: &str) -> Value {
        json!({ "tileRenderer": {
            "contentId": id,
            "contentType": format!("TILE_CONTENT_TYPE_{kind}"),
            "header": { "tileHeaderRenderer": { "thumbnailOverlays": [
                { "thumbnailOverlayTimeStatusRenderer": { "text": { "simpleText": length } } }
            ] } },
            "metadata": { "tileMetadataRenderer": {
                "title": { "simpleText": title },
                "lines": [{ "lineRenderer": { "items": [{ "lineItemRenderer": { "text": line } }] } }]
            } }
        } })
    }

    #[test]
    fn reads_the_sign_in_details_from_the_tv_page() {
        let html = r#"x={clientId:"1-a.apps.googleusercontent.com",u:"first"},y={clientId:"2-b.apps.googleusercontent.com",u:"second"};{"INNERTUBE_CLIENT_VERSION":"7.1"}"#;
        let app = parse_tv_app(html).expect("app");
        assert_eq!((app.client_id.as_str(), app.client_secret.as_str()), ("1-a.apps.googleusercontent.com", "first"));
        assert_eq!(app.version, "7.1");
        assert!(parse_tv_app("nothing here").is_none());
    }

    #[test]
    fn only_opens_approval_pages_of_google() {
        assert_eq!(
            approval_url("https://www.google.com/device", "ABC-DEF").as_deref(),
            Some("https://www.google.com/device?user_code=ABC-DEF")
        );
        assert_eq!(approval_url("https://google.com.example.org/device", "A"), None);
        assert_eq!(approval_url("http://www.google.com/device", "A"), None);
    }

    #[test]
    fn reads_videos_and_playlists_from_tv_cards() {
        let channel = json!({ "runs": [{ "text": "Peso Pluma", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC1" } } }] });
        let page = json!({ "items": [
            tile("VIDEO", "aaaaaaaaaaa", "Song", channel, "3:55"),
            tile("SHORTS", "bbbbbbbbbbb", "Short", json!({}), ""),
            tile("PLAYLIST", "VLPL1", "Morning", json!({}), "14 videos"),
            { "lockupViewModel": {
                "contentId": "ccccccccccc", "contentType": "LOCKUP_CONTENT_TYPE_MUSIC",
                "contentImage": { "badges": [{ "thumbnailBadgeViewModel": { "text": "1:00:05" } }] },
                "metadata": { "lockupMetadataViewModel": { "title": { "content": "Mix" }, "metadata": {
                    "contentMetadataViewModel": { "metadataRows": [{ "metadataParts": [{ "text": { "content": "Label" } }] }] }
                } } }
            } }
        ] });
        let videos = parse_videos(&page);
        assert_eq!(videos.len(), 2);
        assert_eq!((videos[0].uploader.as_str(), videos[0].duration, videos[0].channel_id.as_str()), ("Peso Pluma", 235, "UC1"));
        assert_eq!((videos[1].uploader.as_str(), videos[1].duration), ("Label", 3605));
        let lists = parse_playlists(&page);
        assert!(matches!(&lists[..], [Entry::Playlist { id, title, count }] if id == "PL1" && title == "Morning" && count == "14 videos"));
    }

    #[test]
    fn lists_subscribed_channels_with_and_without_an_id() {
        let tab = |title: &str, page: &str, params: &str| json!({ "tabRenderer": {
            "title": title, "thumbnail": {}, "endpoint": { "browseEndpoint": { "browseId": page, "params": params } }
        } });
        let all = json!({ "tabRenderer": { "title": "All", "endpoint": { "browseEndpoint": { "browseId": "FEsubscriptions" } } } });
        let found = parse_channels(&json!({ "tabs": [all, tab("One", "UC1", ""), tab("Two", "FEsubscriptions", "abc")] }));
        assert!(matches!(&found[..], [Entry::Channel { id: a, .. }, Entry::Channel { id: b, title }]
            if a == "UC1" && b == "page:FEsubscriptions:abc" && title == "Two"));
        assert_eq!(channel_page("page:FEsubscriptions:abc"), Some(json!({ "browseId": "FEsubscriptions", "params": "abc" })));
        assert_eq!(channel_page("UC1"), None);
    }

    #[test]
    fn loads_more_of_the_page_before_more_of_one_shelf() {
        let token = |t: &str| json!([{ "nextContinuationData": { "continuation": t } }]);
        let shelf = json!({ "shelfRenderer": { "content": { "continuations": token("shelf") } } });
        let page = json!({ "sectionListRenderer": { "contents": [shelf], "continuations": token("page") } });
        assert_eq!(next_page(&page).as_deref(), Some("page"));
        assert_eq!(next_page(&json!({ "contents": [shelf] })).as_deref(), Some("shelf"));
        assert_eq!(next_page(&json!({ "contents": [] })), None);
    }

    #[test]
    fn uses_the_account_that_was_chosen() {
        let val = json!({ "contents": [
            { "accountItem": { "accountName": { "simpleText": "Main" }, "isSelected": false, "hasChannel": true } },
            { "accountItem": { "accountName": { "simpleText": "Band" }, "isSelected": true,
                "serviceEndpoint": { "supportedTokens": [{ "pageIdToken": { "pageId": "123" } }] } } }
        ] });
        assert_eq!(parse_account(&val), Some(("Band".to_string(), "123".to_string())));
        assert_eq!(parse_account(&json!({})), None);
    }
}
