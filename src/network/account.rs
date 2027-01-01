//! Signed-in YouTube account: session storage, library pages, and actions such as Like and Subscribe.
//!
//! The normal way to sign in is a code that the user approves in their browser (`tv_account`). When
//! YouTube offers no code, Google's own sign-in page runs in a separate window (`browser_login`), and a
//! cookies.txt file works too. Either one covers everything here, restricted videos included. Tunevia
//! never sees the password, and what it keeps is encrypted for the current Windows user.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::blocking::{Client, Response};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};

use super::tv_account;
use super::innertube::{collect_video_renderers, page_continuation_token, runs_text};
use crate::core::paths;
use crate::core::settings::TrackItem;

const ORIGIN: &str = "https://www.youtube.com";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";
const FALLBACK_CLIENT_VERSION: &str = "2.20261222.00.00";
const SESSION_FILE: &str = "account.dat";
const BROWSER_PROFILE_DIR: &str = "signin-browser";
/// An expired session is renewed through the browser at most this often.
const RENEW_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Returned by every call when YouTube no longer accepts the saved session.
pub const ERR_SIGNED_OUT: &str = "Your YouTube sign-in has expired. Please sign in again.";
pub const ERR_NOT_ALLOWED: &str = "YouTube does not allow this with your account.";
/// The last TV app that gets complete streams. Newer ones only get YouTube's own streaming protocol.
pub(super) const TV_PLAYER_VERSION: &str = "5.20260114";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Home,
    Subscriptions,
    WatchLater,
    Liked,
    History,
    Playlists,
    Channels,
}

impl Section {
    pub const ALL: [Section; 7] = [
        Section::Home,
        Section::Subscriptions,
        Section::WatchLater,
        Section::Liked,
        Section::History,
        Section::Playlists,
        Section::Channels,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Section::Home => "Home",
            Section::Subscriptions => "Subscriptions",
            Section::WatchLater => "Watch Later",
            Section::Liked => "Liked Videos",
            Section::History => "Watch History",
            Section::Playlists => "Your Playlists",
            Section::Channels => "Subscribed Channels",
        }
    }

    fn browse_id(self) -> &'static str {
        match self {
            Section::Home => "FEwhat_to_watch",
            Section::Subscriptions => "FEsubscriptions",
            Section::WatchLater => "VLWL",
            Section::Liked => "VLLL",
            Section::History => "FEhistory",
            Section::Playlists => "FEplaylist_aggregation",
            Section::Channels => "FEchannels",
        }
    }
}

/// What the My YouTube list shows: one of the sections, or something opened from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    Section(Section),
    Playlist { id: String, title: String },
    Channel { id: String, title: String },
}

#[derive(Debug, Clone)]
pub enum Entry {
    Video(TrackItem),
    Playlist { id: String, title: String, count: String },
    Channel { id: String, title: String },
}

/// The entries of one page and the token for the next page.
pub type PageResult = Result<(Vec<Entry>, Option<String>), String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rating {
    Like,
    Dislike,
    None,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Session {
    cookies: BTreeMap<String, String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    client_version: String,
    #[serde(default)]
    visitor_data: String,
    #[serde(default)]
    session_index: String,
    /// Set when the active YouTube channel is a brand channel of the Google account.
    #[serde(default)]
    page_id: String,
}

fn session_slot() -> &'static Mutex<Option<Arc<Session>>> {
    static SLOT: OnceLock<Mutex<Option<Arc<Session>>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(load_session().map(Arc::new)))
}

fn current_session() -> Option<Arc<Session>> {
    session_slot().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn session_path() -> PathBuf {
    paths::get_app_data_dir().join(SESSION_FILE)
}

/// Where the sign-in window keeps its browser data, apart from the user's normal browser.
fn browser_profile_dir() -> PathBuf {
    paths::get_app_data_dir().join(BROWSER_PROFILE_DIR)
}

#[cfg(windows)]
fn dpapi(data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let result = if encrypt {
            CryptProtectData(&input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        };
        if result.is_err() || output.pbData.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(output.pbData as *mut _));
        Some(bytes)
    }
}

#[cfg(not(windows))]
fn dpapi(_data: &[u8], _encrypt: bool) -> Option<Vec<u8>> {
    None
}

/// Reads a file that only the current Windows user can decrypt.
pub(super) fn read_sealed<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let plain = dpapi(&fs::read(path).ok()?, false)?;
    serde_json::from_slice(&plain).ok()
}

pub(super) fn write_sealed<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let plain = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    let sealed = dpapi(&plain, true).ok_or("Windows could not encrypt the YouTube session.")?;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, sealed).and_then(|_| fs::rename(&tmp, path)).map_err(|e| e.to_string())
}

fn load_session() -> Option<Session> {
    read_sealed::<Session>(&session_path()).filter(|s| has_login_cookies(&s.cookies))
}

fn store_session(session: Session) -> Result<(), String> {
    // Publish under the lock, so an older session can never overwrite a newer file.
    let mut slot = session_slot().lock().unwrap_or_else(|e| e.into_inner());
    write_sealed(&session_path(), &session)?;
    *slot = Some(Arc::new(session));
    Ok(())
}

pub fn is_signed_in() -> bool {
    tv_account::is_signed_in() || has_browser_session()
}

/// Whether the sign-in can also be handed to yt-dlp, which only works with cookies.
pub fn has_browser_session() -> bool {
    current_session().is_some()
}

pub fn account_name() -> String {
    if tv_account::is_signed_in() {
        return tv_account::account_name();
    }
    current_session().map(|s| s.name.clone()).unwrap_or_default()
}

/// Forgets the account on this computer, including what the sign-in window remembers.
pub fn sign_out() {
    tv_account::sign_out();
    *session_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
    let _ = fs::remove_file(session_path());
    std::thread::spawn(|| {
        // The browser process may hold its files for a moment after the window closes.
        for _ in 0..10 {
            let dir = browser_profile_dir();
            if !dir.exists() || fs::remove_dir_all(&dir).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

pub fn has_login_cookies(cookies: &BTreeMap<String, String>) -> bool {
    (cookies.contains_key("SAPISID") || cookies.contains_key("__Secure-3PAPISID"))
        && (cookies.contains_key("SID") || cookies.contains_key("__Secure-3PSID"))
}

/// Reads the youtube.com cookies from a Netscape `cookies.txt` export.
pub fn parse_cookies_txt(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim_end_matches('\r');
            let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
            if line.starts_with('#') {
                return None;
            }
            let mut fields = line.split('\t');
            let domain = fields.next()?.trim_start_matches('.');
            if domain != "youtube.com" && domain != "www.youtube.com" {
                return None;
            }
            let name = fields.nth(4)?;
            let value = fields.next()?;
            (!name.is_empty()).then(|| (name.to_string(), value.to_string()))
        })
        .collect()
}

pub(super) fn client() -> Result<&'static Client, String> {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(20))
        .user_agent(UA)
        // Cookies are attached by hand, so never follow a redirect to another site with them.
        .redirect(Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    Ok(CLIENT.get_or_init(|| client))
}

pub(super) fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn cookie_header(cookies: &BTreeMap<String, String>) -> String {
    cookies.iter().map(|(k, v)| format!("{}={}", k, v)).collect::<Vec<_>>().join("; ")
}

/// The same `Authorization` value youtube.com computes in the browser.
fn authorization(cookies: &BTreeMap<String, String>, now: u64) -> String {
    let fallback = cookies.get("SAPISID").or_else(|| cookies.get("__Secure-3PAPISID"));
    [
        ("SAPISIDHASH", fallback),
        ("SAPISID1PHASH", cookies.get("__Secure-1PAPISID")),
        ("SAPISID3PHASH", cookies.get("__Secure-3PAPISID")),
    ]
    .into_iter()
    .filter_map(|(scheme, sid)| {
        let digest = Sha1::digest(format!("{} {} {}", now, sid?, ORIGIN).as_bytes());
        let hex: String = digest.iter().map(|b| format!("{:02x}", b)).collect();
        Some(format!("{} {}_{}", scheme, now, hex))
    })
    .collect::<Vec<_>>()
    .join(" ")
}

/// Applies `Set-Cookie` headers. Google renews some cookies regularly, and the session ends without them.
fn merge_set_cookies<'a>(
    cookies: &mut BTreeMap<String, String>,
    headers: impl Iterator<Item = &'a str>,
) -> bool {
    let mut changed = false;
    for header in headers {
        let pair = header.split(';').next().unwrap_or("");
        let Some((name, value)) = pair.split_once('=') else { continue };
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() || value.is_empty() || value == "EXPIRED" {
            continue;
        }
        if cookies.get(name).map(String::as_str) != Some(value) {
            cookies.insert(name.to_string(), value.to_string());
            changed = true;
        }
    }
    changed
}

fn response_cookies(resp: &Response) -> Vec<String> {
    resp.headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(str::to_string)
        .collect()
}

/// Saves renewed cookies, unless the user signed out or switched accounts meanwhile.
fn remember_renewed_cookies(used: &Session, headers: &[String]) {
    let Some(latest) = current_session() else { return };
    if latest.cookies.get("SAPISID") != used.cookies.get("SAPISID")
        || latest.cookies.get("__Secure-3PAPISID") != used.cookies.get("__Secure-3PAPISID")
    {
        return;
    }
    let mut next = (*latest).clone();
    if merge_set_cookies(&mut next.cookies, headers.iter().map(String::as_str)) {
        let _ = store_session(next);
    }
}

fn ytcfg_value(html: &str, key: &str) -> Option<String> {
    let marker = format!("\"{}\":", key);
    html.match_indices(&marker).find_map(|(at, _)| {
        // The value may contain escapes, so let the JSON parser find where it ends.
        let value = serde_json::Deserializer::from_str(&html[at + marker.len()..])
            .into_iter::<Value>()
            .next()?
            .ok()?;
        match value {
            Value::String(s) if !s.is_empty() => Some(s),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    })
}

/// What the user has to do next during a sign-in.
pub enum SignInStep<'a> {
    /// Approve this code on the given page, in the user's normal browser.
    Approve { code: &'a str, page: &'a str },
    /// Sign in through the separate window, because YouTube gave no code.
    Window,
}

/// Signs in with an account from the user's normal browser. Blocks until the user is done.
pub fn sign_in_with_google(on_step: impl Fn(SignInStep)) -> Result<String, String> {
    match tv_account::sign_in(|code, page| on_step(SignInStep::Approve { code, page })) {
        Err(e) if e == tv_account::ERR_UNAVAILABLE => {
            on_step(SignInStep::Window);
            sign_in_with_browser()
        }
        result => result,
    }
}

/// Signs in with Google's own page in a separate browser window. Blocks until the user is done.
fn sign_in_with_browser() -> Result<String, String> {
    sign_in_with_cookies(super::browser_login::sign_in(&browser_profile_dir())?)
}

/// Signs in with a `cookies.txt` file exported from a browser.
pub fn sign_in_with_file(path: &std::path::Path) -> Result<String, String> {
    let text = fs::read(path).map_err(|e| e.to_string())?;
    let name = sign_in_with_cookies(parse_cookies_txt(&String::from_utf8_lossy(&text)))?;
    // A profile left from another sign-in could renew the wrong account later.
    let _ = fs::remove_dir_all(browser_profile_dir());
    Ok(name)
}

/// Checks the cookies against youtube.com and saves them as the signed-in account.
fn sign_in_with_cookies(cookies: BTreeMap<String, String>) -> Result<String, String> {
    if !has_login_cookies(&cookies) {
        return Err("These cookies do not contain a signed-in YouTube session.".to_string());
    }
    let mut session = Session { cookies, ..Default::default() };
    let resp = client()?
        .get(format!("{}/", ORIGIN))
        .header("Cookie", cookie_header(&session.cookies))
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .map_err(|e| format!("Could not reach YouTube: {}", e.without_url()))?;
    let renewed = response_cookies(&resp);
    let html = resp.text().map_err(|e| e.without_url().to_string())?;
    merge_set_cookies(&mut session.cookies, renewed.iter().map(String::as_str));
    if ytcfg_value(&html, "LOGGED_IN").as_deref() != Some("true") {
        return Err("YouTube did not accept this sign-in. Please try again.".to_string());
    }
    session.client_version = ytcfg_value(&html, "INNERTUBE_CLIENT_VERSION").unwrap_or_default();
    session.visitor_data = ytcfg_value(&html, "VISITOR_DATA").unwrap_or_default();
    session.session_index = ytcfg_value(&html, "SESSION_INDEX").unwrap_or_default();
    session.page_id = ytcfg_value(&html, "DELEGATED_SESSION_ID").unwrap_or_default();

    if let Ok(menu) = post(&session, "account/account_menu", json!({})) {
        session.name = parse_account_name(&menu).unwrap_or_default();
    }
    if session.name.is_empty() {
        session.name = "YouTube".to_string();
    }
    let name = session.name.clone();
    store_session(session)?;
    Ok(name)
}

fn parse_account_name(menu: &Value) -> Option<String> {
    let header = find_key(menu, "activeAccountHeaderRenderer")?;
    ["accountName", "channelHandle", "email"]
        .iter()
        .map(|key| runs_text(header.get(*key).unwrap_or(&Value::Null)))
        .find(|name| !name.is_empty())
}

pub(super) fn find_key<'a>(val: &'a Value, key: &str) -> Option<&'a Value> {
    match val {
        Value::Object(map) => map.get(key).or_else(|| map.values().find_map(|v| find_key(v, key))),
        Value::Array(items) => items.iter().find_map(|v| find_key(v, key)),
        _ => None,
    }
}

/// The YouTube app that a request claims to come from.
struct App<'a> {
    name: &'a str,
    id: &'a str,
    version: &'a str,
    user_agent: &'a str,
}

fn post(session: &Session, endpoint: &str, payload: Value) -> Result<Value, String> {
    let version = if session.client_version.is_empty() {
        FALLBACK_CLIENT_VERSION
    } else {
        &session.client_version
    };
    post_as(session, &App { name: "WEB", id: "1", version, user_agent: UA }, endpoint, payload)
}

fn post_as(session: &Session, app: &App, endpoint: &str, mut payload: Value) -> Result<Value, String> {
    let version = app.version;
    payload["context"] = json!({
        "client": {
            "clientName": app.name,
            "clientVersion": version,
            "hl": "en",
            "visitorData": session.visitor_data
        }
    });
    let index = if session.session_index.is_empty() { "0" } else { &session.session_index };
    let mut req = client()?
        .post(format!("{}/youtubei/v1/{}?prettyPrint=false", ORIGIN, endpoint))
        .header("Cookie", cookie_header(&session.cookies))
        .header("Authorization", authorization(&session.cookies, unix_now()))
        .header("Origin", ORIGIN)
        .header("X-Origin", ORIGIN)
        .header("X-Goog-AuthUser", index)
        .header("User-Agent", app.user_agent)
        .header("X-Youtube-Client-Name", app.id)
        .header("X-Youtube-Client-Version", version);
    if !session.visitor_data.is_empty() {
        req = req.header("X-Goog-Visitor-Id", &session.visitor_data);
    }
    if !session.page_id.is_empty() {
        req = req.header("X-Goog-PageId", &session.page_id);
    }
    let resp = req
        .json(&payload)
        .send()
        .map_err(|e| format!("Could not reach YouTube: {}", e.without_url()))?;
    let status = resp.status();
    remember_renewed_cookies(session, &response_cookies(&resp));
    if status.as_u16() == 401 {
        return Err(ERR_SIGNED_OUT.to_string());
    }
    // The sign-in itself is fine here, for example when a playlist belongs to someone else.
    if status.as_u16() == 403 {
        return Err(ERR_NOT_ALLOWED.to_string());
    }
    if !status.is_success() {
        return Err(format!("YouTube returned an error ({}).", status.as_u16()));
    }
    let val = resp.json::<Value>().map_err(|e| e.without_url().to_string())?;
    if reports_signed_out(&val) {
        return Err(ERR_SIGNED_OUT.to_string());
    }
    Ok(val)
}

/// An expired session still gets a normal page back, only without the account in it.
fn reports_signed_out(val: &Value) -> bool {
    val.pointer("/responseContext/mainAppWebResponseContext/loggedOut").and_then(Value::as_bool) == Some(true)
}

pub(super) fn call(endpoint: &str, payload: Value) -> Result<Value, String> {
    if tv_account::is_signed_in() {
        return tv_account::call(endpoint, &payload);
    }
    call_with_cookies(endpoint, payload)
}

fn call_with_cookies(endpoint: &str, payload: Value) -> Result<Value, String> {
    with_cookies(|session| post(session, endpoint, payload.clone()))
}

/// Runs a request, and runs it again when an expired session could be renewed.
fn with_cookies(request: impl Fn(&Session) -> Result<Value, String>) -> Result<Value, String> {
    let session = current_session().ok_or("Sign in to your YouTube account first.")?;
    match request(&session) {
        Err(e) if e == ERR_SIGNED_OUT => {
            renew_session(&session)?;
            let session = current_session().ok_or(ERR_SIGNED_OUT)?;
            request(&session)
        }
        result => result,
    }
}

fn call_tv_app(version: &str, endpoint: &str, payload: Value) -> Result<Value, String> {
    if tv_account::is_signed_in() {
        return tv_account::call_as(version, endpoint, &payload);
    }
    let app = App { name: "TVHTML5", id: "7", version, user_agent: tv_account::TV_UA };
    with_cookies(|session| post_as(session, &app, endpoint, payload.clone()))
}

/// Asks for a video with the account. Its streams still have to be unlocked by `player_script`, whose
/// player has the version number `timestamp`.
pub(super) fn request_video(video_id: &str, timestamp: u64) -> Result<Value, String> {
    let val = ask_for_video(video_id, timestamp)?;
    let asks_to_sign_in = val.pointer("/playabilityStatus/status").and_then(Value::as_str) == Some("LOGIN_REQUIRED");
    if !asks_to_sign_in || tv_account::is_signed_in() {
        return Ok(val);
    }
    // With cookies, the TV app does not say that they have expired. This request does, and renews them.
    call_with_cookies("account/account_menu", json!({}))?;
    ask_for_video(video_id, timestamp)
}

fn ask_for_video(video_id: &str, timestamp: u64) -> Result<Value, String> {
    call_tv_app(
        TV_PLAYER_VERSION,
        "player",
        json!({
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
            "playbackContext": { "contentPlaybackContext": {
                "html5Preference": "HTML5_PREF_WANTS",
                "signatureTimestamp": timestamp
            } }
        }),
    )
}

/// Title and channel of a video, which the TV player leaves out.
pub(super) fn video_details(video_id: &str) -> Option<(String, String)> {
    let val = call_tv_app(tv_account::FALLBACK_CLIENT_VERSION, "next", json!({ "videoId": video_id })).ok()?;
    parse_video_details(&val)
}

fn parse_video_details(val: &Value) -> Option<(String, String)> {
    let video = find_key(val, "videoMetadataRenderer")?;
    let title = runs_text(video.get("title")?);
    let owner = find_key(video, "videoOwnerRenderer").and_then(|o| o.get("title")).map(runs_text).unwrap_or_default();
    (!title.is_empty()).then_some((title, owner))
}

/// Checks that the sign-in still works and returns it as a yt-dlp option. It is meant for yt-dlp's
/// standard input only, so the cookies are never written to disk or visible in the process list.
pub fn yt_dlp_login() -> Result<String, String> {
    call_with_cookies("account/account_menu", json!({}))?;
    let session = current_session().ok_or(ERR_SIGNED_OUT)?;
    Ok(yt_dlp_login_option(&session.cookies))
}

fn yt_dlp_login_option(cookies: &BTreeMap<String, String>) -> String {
    let usable: BTreeMap<String, String> = cookies
        .iter()
        .filter(|(name, value)| !name.chars().chain(value.chars()).any(|c| c.is_control() || c == ';'))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let header = cookie_header(&usable).replace('\\', "\\\\").replace('"', "\\\"");
    format!("--add-headers \"Cookie:{}\"\n", header)
}

/// Gets fresh cookies from the sign-in profile, so an expired session rarely needs a new sign-in.
fn renew_session(expired: &Arc<Session>) -> Result<(), String> {
    static LAST_ATTEMPT: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST_ATTEMPT.lock().unwrap_or_else(|e| e.into_inner());
    // Another request may have renewed the session while this one waited.
    let latest = current_session().ok_or(ERR_SIGNED_OUT)?;
    if latest.cookies != expired.cookies {
        return Ok(());
    }
    if last.is_some_and(|at| at.elapsed() < RENEW_INTERVAL) {
        return Err(ERR_SIGNED_OUT.to_string());
    }
    *last = Some(Instant::now());
    let cookies = super::browser_login::renew(&browser_profile_dir()).map_err(|_| ERR_SIGNED_OUT)?;
    if !is_signed_in() {
        return Err(ERR_SIGNED_OUT.to_string());
    }
    sign_in_with_cookies(cookies).map(|_| ()).map_err(|_| ERR_SIGNED_OUT.to_string())
}

/// Loads one page of a view. Pass the returned token back in to get the next page.
pub fn load_view(view: &View, continuation: Option<&str>) -> PageResult {
    let tv = tv_account::is_signed_in();
    let channel_page = match view {
        View::Channel { id, .. } => tv_account::channel_page(id),
        _ => None,
    };
    if let (View::Channel { id, .. }, None) = (view, &channel_page) {
        let (items, next) = super::innertube::fetch_channel_videos_paged(id, continuation)?;
        return Ok((items.into_iter().map(Entry::Video).collect(), next));
    }
    let payload = match (continuation, view) {
        (Some(token), _) => json!({ "continuation": token }),
        // The TV app has no page for channels. Its Subscriptions page lists them.
        (None, View::Section(Section::Channels)) if tv => json!({ "browseId": Section::Subscriptions.browse_id() }),
        (None, View::Section(section)) => json!({ "browseId": section.browse_id() }),
        (None, View::Playlist { id, .. }) => json!({ "browseId": format!("VL{}", id) }),
        (None, View::Channel { .. }) => channel_page.unwrap_or_default(),
    };
    let val = call("browse", payload)?;
    if tv {
        return Ok(match view {
            View::Section(Section::Playlists) => (tv_account::parse_playlists(&val), tv_account::next_page(&val)),
            View::Section(Section::Channels) => (tv_account::parse_channels(&val), None),
            _ => {
                let videos = tv_account::parse_videos(&val).into_iter().map(Entry::Video).collect();
                (videos, tv_account::next_page(&val))
            }
        });
    }
    let entries = match view {
        View::Section(Section::Playlists) => parse_playlists(&val),
        View::Section(Section::Channels) => parse_channels(&val),
        _ => {
            let mut tracks = Vec::new();
            collect_video_renderers(&val, &mut tracks);
            tracks.into_iter().map(Entry::Video).collect()
        }
    };
    let is_playlist = matches!(
        view,
        View::Playlist { .. } | View::Section(Section::WatchLater) | View::Section(Section::Liked)
    );
    Ok((entries, page_continuation_token(&val, is_playlist)))
}

fn parse_playlists(val: &Value) -> Vec<Entry> {
    fn walk(val: &Value, out: &mut Vec<Entry>) {
        match val {
            Value::Object(map) => {
                if let Some(entry) = map
                    .get("lockupViewModel")
                    .and_then(playlist_from_lockup)
                    .or_else(|| map.get("gridPlaylistRenderer").and_then(playlist_from_renderer))
                    .or_else(|| map.get("playlistRenderer").and_then(playlist_from_renderer))
                {
                    let known = out.iter().any(|e| matches!((e, &entry),
                        (Entry::Playlist { id: a, .. }, Entry::Playlist { id: b, .. }) if a == b));
                    if !known {
                        out.push(entry);
                    }
                    return;
                }
                map.values().for_each(|v| walk(v, out));
            }
            Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(val, &mut out);
    out
}

fn playlist_from_lockup(lockup: &Value) -> Option<Entry> {
    let kind = lockup.get("contentType").and_then(Value::as_str)?;
    if !matches!(kind, "LOCKUP_CONTENT_TYPE_PLAYLIST" | "LOCKUP_CONTENT_TYPE_ALBUM" | "LOCKUP_CONTENT_TYPE_PODCAST") {
        return None;
    }
    let id = lockup.get("contentId").and_then(Value::as_str)?.to_string();
    let title = lockup.pointer("/metadata/lockupMetadataViewModel/title/content").and_then(Value::as_str)?;
    let count = lockup
        .get("contentImage")
        .and_then(|image| find_key(image, "thumbnailBadgeViewModel"))
        .and_then(|badge| badge.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("");
    Some(Entry::Playlist { id, title: title.to_string(), count: count.to_string() })
}

fn playlist_from_renderer(renderer: &Value) -> Option<Entry> {
    let id = renderer.get("playlistId").and_then(Value::as_str)?.to_string();
    let title = runs_text(renderer.get("title")?);
    let count = ["videoCountText", "videoCountShortText"]
        .iter()
        .map(|key| runs_text(renderer.get(*key).unwrap_or(&Value::Null)))
        .find(|text| !text.is_empty())
        .unwrap_or_default();
    (!title.is_empty()).then_some(Entry::Playlist { id, title, count })
}

fn parse_channels(val: &Value) -> Vec<Entry> {
    fn walk(val: &Value, out: &mut Vec<Entry>) {
        match val {
            Value::Object(map) => {
                for key in ["channelRenderer", "gridChannelRenderer"] {
                    let Some(channel) = map.get(key) else { continue };
                    let Some(id) = channel.get("channelId").and_then(Value::as_str) else { continue };
                    let title = runs_text(channel.get("title").unwrap_or(&Value::Null));
                    let known = out.iter().any(|e| matches!(e, Entry::Channel { id: seen, .. } if seen == id));
                    if !title.is_empty() && !known {
                        out.push(Entry::Channel { id: id.to_string(), title });
                    }
                }
                map.values().for_each(|v| walk(v, out));
            }
            Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(val, &mut out);
    out
}

pub fn rate(video_id: &str, rating: Rating) -> Result<(), String> {
    let endpoint = match rating {
        Rating::Like => "like/like",
        Rating::Dislike => "like/dislike",
        Rating::None => "like/removelike",
    };
    call(endpoint, json!({ "target": { "videoId": video_id } })).map(|_| ())
}

/// Subscribes to or unsubscribes from the channel of a track.
pub fn set_subscribed(track: &TrackItem, video_id: &str, subscribed: bool) -> Result<(), String> {
    let channel_id = if track.channel_id.starts_with("UC") {
        track.channel_id.clone()
    } else {
        super::innertube::fetch_video_channel_id(video_id)?
    };
    let endpoint = if subscribed { "subscription/subscribe" } else { "subscription/unsubscribe" };
    call(endpoint, json!({ "channelIds": [channel_id] })).map(|_| ())
}

/// Adds a video to one of the user's playlists, or removes it. Watch Later has the ID `WL`.
pub fn edit_playlist(playlist_id: &str, video_id: &str, add: bool) -> Result<(), String> {
    let action = if add {
        json!({ "action": "ACTION_ADD_VIDEO", "addedVideoId": video_id })
    } else {
        json!({ "action": "ACTION_REMOVE_VIDEO_BY_VIDEO_ID", "removedVideoId": video_id })
    };
    let val = call("browse/edit_playlist", json!({ "playlistId": playlist_id, "actions": [action] }))?;
    match val.get("status").and_then(Value::as_str) {
        Some("STATUS_SUCCEEDED") | None => Ok(()),
        Some(_) => Err("YouTube could not change this playlist.".to_string()),
    }
}

/// Every playlist a video can be saved to, as (ID, title). Includes Watch Later.
pub fn playlists_to_save_to(video_id: &str) -> Result<Vec<(String, String)>, String> {
    let val = call(
        "playlist/get_add_to_playlist",
        json!({ "videoIds": [video_id], "excludeWatchLater": false }),
    )?;
    let found = parse_save_targets(&val);
    if !found.is_empty() {
        return Ok(found);
    }
    // YouTube changes this answer from time to time, so the library page is the second source.
    let (entries, _) = load_view(&View::Section(Section::Playlists), None)?;
    Ok(entries
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Playlist { id, title, .. } if id != "LL" => Some((id, title)),
            _ => None,
        })
        .collect())
}

fn parse_save_targets(val: &Value) -> Vec<(String, String)> {
    fn walk(val: &Value, out: &mut Vec<(String, String)>) {
        match val {
            Value::Object(map) => {
                if let Some(option) = map.get("playlistAddToOptionRenderer") {
                    if let Some(id) = option.get("playlistId").and_then(Value::as_str) {
                        out.push((id.to_string(), runs_text(option.get("title").unwrap_or(&Value::Null))));
                    }
                }
                map.values().for_each(|v| walk(v, out));
            }
            Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(val, &mut out);
    out
}

/// Adds a video to the account's watch history, the same way the website does when playback starts.
pub fn add_to_watch_history(video_id: &str) -> Result<(), String> {
    if tv_account::is_signed_in() {
        return tv_account::add_to_watch_history(video_id);
    }
    let session = current_session().ok_or("Sign in to your YouTube account first.")?;
    let val = post(&session, "player", json!({ "videoId": video_id }))?;
    let url = watch_history_url(&val)?;
    let resp = client()?
        .get(url)
        .header("Cookie", cookie_header(&session.cookies))
        .send()
        .map_err(|e| e.without_url().to_string())?;
    remember_renewed_cookies(&session, &response_cookies(&resp));
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("YouTube returned an error ({}).", resp.status().as_u16()))
    }
}

/// The link from a player answer that counts a video as watched.
pub(super) fn watch_history_url(val: &Value) -> Result<reqwest::Url, String> {
    let base = val
        .pointer("/playbackTracking/videostatsPlaybackUrl/baseUrl")
        .and_then(Value::as_str)
        .ok_or("YouTube did not provide a history link for this video.")?;
    let mut url = reqwest::Url::parse(base).map_err(|e| e.to_string())?;
    // The sign-in goes along with this request, so it may only go to YouTube itself.
    let host_ok = url.host_str().is_some_and(|h| h == "youtube.com" || h.ends_with(".youtube.com"));
    if url.scheme() != "https" || !host_ok {
        return Err("YouTube returned an unexpected history link.".to_string());
    }
    url.query_pairs_mut()
        .append_pair("ver", "2")
        .append_pair("cpn", &playback_nonce())
        .append_pair("cmt", "0");
    Ok(url)
}

fn playback_nonce() -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
    let mut rng = rand::thread_rng();
    (0..16).map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookies(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn reads_title_and_channel_from_the_tv_page() {
        let val = json!({ "contents": [{ "videoMetadataRenderer": {
            "title": { "runs": [{ "text": "Trailer" }] },
            "owner": { "videoOwnerRenderer": { "title": { "runs": [{ "text": "The Witcher" }] } } }
        } }] });
        assert_eq!(parse_video_details(&val), Some(("Trailer".to_string(), "The Witcher".to_string())));
        assert_eq!(parse_video_details(&json!({})), None);
    }

    #[test]
    fn yt_dlp_login_stays_one_quoted_option() {
        let cookies = BTreeMap::from([
            ("PREF".to_string(), "a\"b\\c".to_string()),
            ("SID".to_string(), "x\n--exec calc".to_string()),
        ]);
        assert_eq!(yt_dlp_login_option(&cookies), "--add-headers \"Cookie:PREF=a\\\"b\\\\c\"\n");
    }

    #[test]
    fn reads_only_youtube_cookies_from_a_cookies_txt_file() {
        let text = "# Netscape HTTP Cookie File\r\n\
            .youtube.com\tTRUE\t/\tTRUE\t1900000000\tSAPISID\tabc/def\r\n\
            #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1900000000\t__Secure-3PSID\tsecret\r\n\
            .google.com\tTRUE\t/\tTRUE\t1900000000\tSID\tother\r\n\
            .notyoutube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tother\r\n\
            broken line";
        let found = parse_cookies_txt(text);
        assert_eq!(found, cookies(&[("SAPISID", "abc/def"), ("__Secure-3PSID", "secret")]));
        assert!(has_login_cookies(&found));
        assert!(!has_login_cookies(&cookies(&[("PREF", "x"), ("SAPISID", "y")])));
    }

    #[test]
    fn signs_requests_like_the_website() {
        // sha1("1700000000 abc https://www.youtube.com")
        let header = authorization(&cookies(&[("SAPISID", "abc")]), 1_700_000_000);
        let expected = Sha1::digest(b"1700000000 abc https://www.youtube.com");
        let hex: String = expected.iter().map(|b| format!("{:02x}", b)).collect();
        assert_eq!(header, format!("SAPISIDHASH 1700000000_{}", hex));
        let all = authorization(
            &cookies(&[("SAPISID", "a"), ("__Secure-1PAPISID", "a"), ("__Secure-3PAPISID", "a")]),
            1,
        );
        assert!(all.contains("SAPISID1PHASH 1_") && all.contains("SAPISID3PHASH 1_"));
    }

    #[test]
    fn keeps_renewed_cookies_and_ignores_cleared_ones() {
        let mut jar = cookies(&[("SIDCC", "old"), ("SID", "keep")]);
        let changed = merge_set_cookies(
            &mut jar,
            ["SIDCC=new; Path=/; Secure", "SID=; Max-Age=0", "LOGIN_INFO=EXPIRED; Path=/"].into_iter(),
        );
        assert!(changed);
        assert_eq!(jar, cookies(&[("SIDCC", "new"), ("SID", "keep")]));
        assert!(!merge_set_cookies(&mut jar, ["SIDCC=new"].into_iter()));
    }

    #[test]
    fn reads_page_configuration_with_escapes() {
        let html = r#"ytcfg.set({"LOGGED_IN":true,"SESSION_INDEX":"1","VISITOR_DATA":"Cgt\u003d\u003d","DELEGATED_SESSION_ID":null});"#;
        assert_eq!(ytcfg_value(html, "LOGGED_IN").as_deref(), Some("true"));
        assert_eq!(ytcfg_value(html, "SESSION_INDEX").as_deref(), Some("1"));
        assert_eq!(ytcfg_value(html, "VISITOR_DATA").as_deref(), Some("Cgt=="));
        assert_eq!(ytcfg_value(html, "DELEGATED_SESSION_ID"), None);
    }

    #[test]
    fn lists_playlists_and_channels_in_old_and_new_layouts() {
        let val = json!({ "contents": [
            { "richItemRenderer": { "content": { "lockupViewModel": {
                "contentId": "PL1", "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST",
                "contentImage": { "overlays": [{ "thumbnailBadgeViewModel": { "text": "14 videos" } }] },
                "metadata": { "lockupMetadataViewModel": { "title": { "content": "Morning" } } }
            } } } },
            { "lockupViewModel": { "contentId": "dQw4w9WgXcQ", "contentType": "LOCKUP_CONTENT_TYPE_VIDEO",
                "metadata": { "lockupMetadataViewModel": { "title": { "content": "A video" } } } } },
            { "gridPlaylistRenderer": { "playlistId": "PL2", "title": { "simpleText": "Old" },
                "videoCountText": { "runs": [{ "text": "3" }, { "text": " videos" }] } } },
            { "channelRenderer": { "channelId": "UC1", "title": { "simpleText": "A channel" } } }
        ] });
        let lists = parse_playlists(&val);
        assert_eq!(lists.len(), 2);
        assert!(matches!(&lists[0], Entry::Playlist { id, title, count } if id == "PL1" && title == "Morning" && count == "14 videos"));
        assert!(matches!(&lists[1], Entry::Playlist { id, count, .. } if id == "PL2" && count == "3 videos"));
        let channels = parse_channels(&val);
        assert!(matches!(&channels[..], [Entry::Channel { id, title }] if id == "UC1" && title == "A channel"));
    }

    #[test]
    fn notices_an_expired_session() {
        let out = json!({ "responseContext": { "mainAppWebResponseContext": { "loggedOut": true } } });
        let fine = json!({ "responseContext": { "mainAppWebResponseContext": { "loggedOut": false } } });
        assert!(reports_signed_out(&out));
        assert!(!reports_signed_out(&fine));
    }

    #[cfg(windows)]
    #[test]
    fn encrypts_the_session_for_the_current_user() {
        let sealed = dpapi(b"cookie", true).expect("encrypt");
        assert_ne!(sealed, b"cookie");
        assert_eq!(dpapi(&sealed, false).as_deref(), Some(&b"cookie"[..]));
        assert_eq!(dpapi(b"not encrypted", false), None);
    }
}
