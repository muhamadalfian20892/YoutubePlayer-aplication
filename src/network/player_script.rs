//! Opens the stream addresses YouTube gives to signed-in accounts.
//!
//! Those addresses only work after YouTube's own player script has converted two of their values. The
//! script runs in a hidden window of the browser that is already installed (every Windows 10 and 11 has
//! Edge), so nobody has to install Node.js. That window has no network access and never sees the
//! account. The functions inside the script are found with the solver of the yt-dlp project
//! (<https://github.com/yt-dlp/ejs>), which is updated from its releases when YouTube changes too much.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use regex::Regex;
use reqwest::blocking::Client;
use reqwest::Url;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::browser::{find_browser, Hidden};
use crate::core::constants::{APP_NAME, APP_VERSION};

const SOLVER_VERSION: &str = "0.9.0";
const SOLVER_LIB: &str = include_str!("solver/yt.solver.lib.min.js");
const SOLVER_CORE: &str = include_str!("solver/yt.solver.core.min.js");
const SOLVER_RELEASE: &str = "https://api.github.com/repos/yt-dlp/ejs/releases/latest";
/// Gives the solver the two libraries it asks for, the way yt-dlp does.
const SOLVER_GLUE: &str = "\nfunction require(name) { return (lib?.lib ?? lib)[name]; }\n";
const WORKER_MAIN: &str = r#"
onmessage = (event) => {
    let result;
    try { result = jsc.default(event.data); } catch (e) { result = { type: "error", error: String(e) }; }
    postMessage(result);
};"#;
/// How long the address of the current player script is remembered.
const PLAYER_TTL: Duration = Duration::from_secs(3600);

const ERR_NO_BROWSER: &str = "Microsoft Edge, Google Chrome, or Brave is needed to play this video.";
const ERR_BROWSER: &str = "The browser that prepares this video did not start. Please try again.";
const ERR_SOLVE: &str = "YouTube changed its player, and Tunevia cannot open this video yet. Please try again later.";

/// Whether the video itself is fine and only preparing it failed here.
pub fn is_own_error(error: &str) -> bool {
    [ERR_NO_BROWSER, ERR_BROWSER, ERR_SOLVE].contains(&error)
}

const FORMAT_LISTS: [&str; 2] = ["/streamingData/adaptiveFormats", "/streamingData/formats"];

fn script_dir() -> PathBuf {
    crate::core::paths::get_app_data_dir().join("player")
}

fn client() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .user_agent(format!("{APP_NAME}/{APP_VERSION}"))
        .build()
        .map_err(|e| e.to_string())
}

fn download(client: &Client, url: &str) -> Result<String, String> {
    client
        .get(url)
        .send()
        .and_then(|resp| resp.error_for_status())
        .and_then(|resp| resp.text())
        .map_err(|e| format!("Could not reach YouTube: {}", e.without_url()))
}

fn write_atomic(path: &Path, text: &str) {
    let tmp = path.with_extension("tmp");
    if path.parent().is_some_and(|dir| fs::create_dir_all(dir).is_ok()) && fs::write(&tmp, text).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

/// YouTube's player script. Analysing it takes most of the time, so the result is kept on disk.
struct Player {
    id: String,
    /// The version number that a request has to name to get addresses for this script.
    timestamp: u64,
    code: String,
    analysed: bool,
}

impl Player {
    fn current() -> Result<Self, String> {
        let id = current_player_id()?;
        let saved = fs::read_to_string(Self::path(&id)).ok();
        match saved.as_deref().and_then(parse_saved_player) {
            Some((timestamp, code)) => Ok(Self { id, timestamp, code: code.to_string(), analysed: true }),
            None => Self::download(id),
        }
    }

    fn download(id: String) -> Result<Self, String> {
        let url = format!("https://www.youtube.com/s/player/{id}/player_ias_tcl.vflset/en_US/base.js");
        let code = download(&client()?, &url)?;
        let timestamp = find_timestamp(&code).ok_or(ERR_SOLVE)?;
        Ok(Self { id, timestamp, code, analysed: false })
    }

    fn path(id: &str) -> PathBuf {
        script_dir().join(format!("{id}.js"))
    }

    fn save_analysed(&self, code: &str) {
        let path = Self::path(&self.id);
        write_atomic(&path, &format!("//{}\n{code}", self.timestamp));
        // Older players are not used again.
        for entry in fs::read_dir(script_dir()).into_iter().flatten().flatten() {
            let old = entry.path();
            if old != path && old.file_stem().and_then(|s| s.to_str()).is_some_and(is_player_id) {
                let _ = fs::remove_file(old);
            }
        }
    }
}

fn is_player_id(text: &str) -> bool {
    text.len() == 8 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn current_player_id() -> Result<String, String> {
    static LAST: Mutex<Option<(Instant, String)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((found, id)) = last.as_ref() {
        if found.elapsed() < PLAYER_TTL {
            return Ok(id.clone());
        }
    }
    let page = download(&client()?, "https://www.youtube.com/iframe_api")?;
    let id = find_player_id(&page).ok_or(ERR_SOLVE)?;
    *last = Some((Instant::now(), id.clone()));
    Ok(id)
}

fn find_player_id(page: &str) -> Option<String> {
    let found = Regex::new(r"player\\?/([0-9a-f]{8})\\?/").ok()?.captures(page)?;
    Some(found[1].to_string())
}

fn find_timestamp(code: &str) -> Option<u64> {
    let found = Regex::new(r#"(?:signatureTimestamp|sts)[:=]"?(\d{5,})"#).ok()?.captures(code)?;
    found[1].parse().ok()
}

fn parse_saved_player(text: &str) -> Option<(u64, &str)> {
    let (first, code) = text.strip_prefix("//")?.split_once('\n')?;
    Some((first.trim().parse().ok()?, code)).filter(|(_, code)| !code.is_empty())
}

/// A newer solver applies to this version of Tunevia only, because the next one may bring its own.
fn updated_solver_path() -> PathBuf {
    script_dir().join(format!("solver-after-{SOLVER_VERSION}.js"))
}

fn solver() -> String {
    fs::read_to_string(updated_solver_path())
        .ok()
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| [SOLVER_LIB, SOLVER_GLUE, SOLVER_CORE].concat())
}

/// Gets the newest solver when it is not the one that just failed.
fn update_solver(failed: &str) -> Option<String> {
    let client = client().ok()?;
    let release: Value = serde_json::from_str(&download(&client, SOLVER_RELEASE).ok()?).ok()?;
    let part = |name: &str| {
        let (url, digest) = find_asset(&release, name)?;
        let text = download(&client, &url).ok()?;
        let actual: String = Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        (actual == digest).then_some(text)
    };
    let text = [&part("yt.solver.lib.min.js")?, SOLVER_GLUE, &part("yt.solver.core.min.js")?].concat();
    if text == failed {
        return None;
    }
    write_atomic(&updated_solver_path(), &text);
    Some(text)
}

fn find_asset(release: &Value, name: &str) -> Option<(String, String)> {
    let asset = release.get("assets")?.as_array()?.iter().find(|a| a["name"] == name)?;
    let url = asset.get("browser_download_url")?.as_str()?;
    let digest = asset.get("digest")?.as_str()?.strip_prefix("sha256:")?;
    url.starts_with("https://github.com/yt-dlp/ejs/").then(|| (url.to_string(), digest.to_ascii_lowercase()))
}

/// A stream address that the player script still has to convert.
#[derive(Debug, PartialEq)]
struct Locked {
    url: String,
    speed: Option<String>,
    /// The signature, and the name it gets in the address.
    signature: Option<(String, String)>,
}

fn parse_locked(format: &Value) -> Option<Locked> {
    let text = |key: &str| format.get(key).and_then(Value::as_str);
    let (url, signature) = match text("signatureCipher").or_else(|| text("cipher")) {
        Some(cipher) => {
            let fields = Url::parse(&format!("https://youtube.com/?{cipher}")).ok()?;
            let field = |key: &str| fields.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned());
            let name = field("sp").unwrap_or_else(|| "signature".to_string());
            (field("url")?, Some((field("s")?, name)))
        }
        None => (text("url")?.to_string(), None),
    };
    let parsed = Url::parse(&url).ok()?;
    let speed = parsed.query_pairs().find(|(k, _)| k == "n").map(|(_, v)| v.into_owned());
    Some(Locked { url, speed, signature })
}

/// The converted values, by the value that YouTube sent.
#[derive(Default)]
struct Solved {
    speed: BTreeMap<String, String>,
    signature: BTreeMap<String, String>,
}

impl Solved {
    fn unlock(&self, locked: &Locked) -> Option<String> {
        let mut url = Url::parse(&locked.url).ok()?;
        if let Some(speed) = &locked.speed {
            let solved = self.speed.get(speed)?;
            let query: Vec<String> = url
                .query()?
                .split('&')
                .map(|part| if part.starts_with("n=") { format!("n={solved}") } else { part.to_string() })
                .collect();
            url.set_query(Some(&query.join("&")));
        }
        if let Some((signature, name)) = &locked.signature {
            url.query_pairs_mut().append_pair(name, self.signature.get(signature)?);
        }
        Some(url.into())
    }
}

/// Requests a video with `request`, which gets the player version to name, and makes its streams usable.
pub fn unlocked(request: impl FnOnce(u64) -> Result<Value, String>) -> Result<Value, String> {
    // One hidden browser at a time is enough, and the second video then finds the analysed player.
    // Closing the browser takes about a second, which only matters to the next one.
    static CLOSING: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
    let mut closing = CLOSING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(previous) = closing.take() {
        let _ = previous.join();
    }

    // Starting the browser takes as long as asking YouTube, so both happen at the same time. The scope
    // waits for it even after an error, because the next video uses the same browser profile.
    std::thread::scope(|scope| {
        let calculator = scope.spawn(Calculator::start);
        let mut player = Player::current()?;
        let mut val = request(player.timestamp)?;
        let locked = find_locked(&val);
        if locked.iter().any(|l| l.speed.is_some() || l.signature.is_some()) {
            let mut calculator = calculator.join().map_err(|_| ERR_BROWSER)??;
            let solved = solve(&mut calculator, &mut player, &locked)?;
            unlock_formats(&mut val, &solved);
            *closing = Some(std::thread::spawn(move || drop(calculator)));
        }
        Ok(val)
    })
}

fn find_locked(val: &Value) -> Vec<Locked> {
    FORMAT_LISTS
        .iter()
        .filter_map(|list| val.pointer(list).and_then(Value::as_array))
        .flatten()
        .filter_map(parse_locked)
        .collect()
}

fn unlock_formats(val: &mut Value, solved: &Solved) {
    for list in FORMAT_LISTS {
        for format in val.pointer_mut(list).and_then(Value::as_array_mut).into_iter().flatten() {
            let url = parse_locked(format).and_then(|l| solved.unlock(&l));
            if let (Some(url), Some(fields)) = (url, format.as_object_mut()) {
                fields.remove("signatureCipher");
                fields.remove("cipher");
                fields.insert("url".to_string(), json!(url));
            }
        }
    }
}

fn solve(calculator: &mut Calculator, player: &mut Player, locked: &[Locked]) -> Result<Solved, String> {
    let scripts = solver();
    match run_solver(calculator, &scripts, player, locked) {
        Err(e) if e == ERR_SOLVE => {}
        result => return result,
    }
    let newer = update_solver(&scripts);
    if player.analysed {
        *player = Player::download(player.id.clone())?;
    } else if newer.is_none() {
        return Err(ERR_SOLVE.to_string());
    }
    run_solver(calculator, newer.as_deref().unwrap_or(&scripts), player, locked)
}

fn run_solver(
    calculator: &mut Calculator,
    scripts: &str,
    player: &Player,
    locked: &[Locked],
) -> Result<Solved, String> {
    let speeds: BTreeSet<&str> = locked.iter().filter_map(|l| l.speed.as_deref()).collect();
    let signatures: BTreeSet<&str> =
        locked.iter().filter_map(|l| l.signature.as_ref()).map(|(value, _)| value.as_str()).collect();
    let mut input = json!({ "requests": [
        { "type": "n", "challenges": speeds },
        { "type": "sig", "challenges": signatures }
    ] });
    if player.analysed {
        input["type"] = json!("preprocessed");
        input["preprocessed_player"] = json!(player.code);
    } else {
        input["type"] = json!("player");
        input["player"] = json!(player.code);
        input["output_preprocessed"] = json!(true);
    }
    let result = calculator.run(&[scripts, WORKER_MAIN].concat(), &input).ok_or(ERR_BROWSER)?;
    let solved = parse_solved(&result).ok_or(ERR_SOLVE)?;
    if let Some(analysed) = result.get("preprocessed_player").and_then(Value::as_str) {
        player.save_analysed(analysed);
    }
    Ok(solved)
}

/// A hidden browser with one empty page that can calculate, but cannot reach the network.
struct Calculator {
    browser: Hidden,
    page: String,
}

impl Calculator {
    fn start() -> Result<Self, String> {
        let exe = find_browser().ok_or(ERR_NO_BROWSER)?;
        Self::open(&exe).ok_or_else(|| ERR_BROWSER.to_string())
    }

    fn open(exe: &Path) -> Option<Self> {
        let profile = script_dir().join("browser");
        fs::create_dir_all(&profile).ok()?;
        let mut browser = Hidden::start(
            exe,
            &profile,
            &[
                "--disable-gpu",
                "--disable-extensions",
                "--disable-sync",
                "--disable-background-networking",
                "--disable-component-update",
                "--host-resolver-rules=MAP * ~NOTFOUND",
                "about:blank",
            ],
        )?;
        let id = Self::first_page(&mut browser)?;
        let attached = browser.call("Target.attachToTarget", json!({ "targetId": id, "flatten": true }), None).ok()?;
        let page = attached.get("sessionId")?.as_str()?.to_string();
        Some(Self { browser, page })
    }

    /// Uses the page the browser starts with, because opening another one takes a second or two.
    fn first_page(browser: &mut Hidden) -> Option<Value> {
        for _ in 0..20 {
            let targets = browser.call("Target.getTargets", json!({}), None).ok()?;
            let page = targets.get("targetInfos")?.as_array()?.iter().find(|t| t["type"] == "page");
            if let Some(page) = page {
                return page.get("targetId").cloned();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let created = browser.call("Target.createTarget", json!({ "url": "about:blank" }), None).ok()?;
        created.get("targetId").cloned()
    }

    /// Runs the script in a worker and returns what it posts back.
    fn run(&mut self, script: &str, input: &Value) -> Option<Value> {
        let expression = format!(
            r#"new Promise((done) => {{
                const worker = new Worker(URL.createObjectURL(new Blob([{}])));
                const finish = (result) => {{ worker.terminate(); done(result); }};
                worker.onerror = (e) => finish({{ type: "error", error: e.message }});
                worker.onmessage = (e) => finish(e.data);
                worker.postMessage({});
            }})"#,
            json!(script),
            input
        );
        let options = json!({ "expression": expression, "awaitPromise": true, "returnByValue": true });
        let mut answer = self.browser.call("Runtime.evaluate", options, Some(&self.page)).ok()?;
        answer.pointer_mut("/result/value").map(Value::take)
    }
}

fn parse_solved(result: &Value) -> Option<Solved> {
    if result.get("type")?.as_str()? != "result" {
        return None;
    }
    let mut answers = result.get("responses")?.as_array()?.iter().map(|answer| {
        if answer.get("type")?.as_str()? != "result" {
            return None;
        }
        let data = answer.get("data")?.as_object()?;
        data.iter()
            .map(|(from, to)| {
                // A script that YouTube did not run as expected returns the value with text around it.
                let to = to.as_str().filter(|to| !to.is_empty() && !to.ends_with(from.as_str()))?;
                Some((from.clone(), to.to_string()))
            })
            .collect::<Option<BTreeMap<_, _>>>()
    });
    Some(Solved { speed: answers.next()??, signature: answers.next()?? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_player_id_and_version() {
        let page = r"var scriptUrl = 'https:\/\/www.youtube.com\/s\/player\/e03ac44d\/www-widgetapi.vflset\/www-widgetapi.js';";
        assert_eq!(find_player_id(page).as_deref(), Some("e03ac44d"));
        assert_eq!(find_player_id("no player"), None);
        assert_eq!(find_timestamp("a={vis:1,signatureTimestamp:20802001,b:2}"), Some(20802001));
        assert_eq!(find_timestamp(r#"e.sts="20802""#), Some(20802));
        assert_eq!(find_timestamp("sts:c"), None);
        assert_eq!(parse_saved_player("//20802\nvar a;\n"), Some((20802, "var a;\n")));
        assert_eq!(parse_saved_player("//20802\n"), None);
        assert!(is_player_id("e03ac44d") && !is_player_id("solver-after-0.9.0"));
    }

    #[test]
    fn unlocks_an_address_with_both_values() {
        let format = json!({ "signatureCipher":
            "s=AB%3D&sp=sig&url=https://r1.googlevideo.com/videoplayback%3Fitag%3D140%26n%3Dslow%26lsig%3Dx%252By" });
        let locked = parse_locked(&format).expect("locked");
        assert_eq!(locked.speed.as_deref(), Some("slow"));
        assert_eq!(locked.signature, Some(("AB=".to_string(), "sig".to_string())));
        let solved = parse_solved(&json!({ "type": "result", "responses": [
            { "type": "result", "data": { "slow": "fast" } },
            { "type": "result", "data": { "AB=": "BA=" } }
        ] }))
        .expect("solved");
        assert_eq!(
            solved.unlock(&locked).as_deref(),
            Some("https://r1.googlevideo.com/videoplayback?itag=140&n=fast&lsig=x%2By&sig=BA%3D")
        );
        assert!(Solved::default().unlock(&locked).is_none());
    }

    #[test]
    fn rejects_answers_that_were_not_converted() {
        let answer = |n: Value| json!({ "type": "result", "responses": [n, { "type": "result", "data": {} }] });
        assert!(parse_solved(&answer(json!({ "type": "result", "data": { "abc": "x_abc" } }))).is_none());
        assert!(parse_solved(&answer(json!({ "type": "error", "error": "no function" }))).is_none());
        assert!(parse_solved(&json!({ "type": "error", "error": "syntax" })).is_none());
    }

    #[test]
    fn accepts_solver_updates_from_the_official_releases_only() {
        let release = |url: &str| json!({ "assets": [{ "name": "a.js", "browser_download_url": url, "digest": "sha256:AB" }] });
        let good = "https://github.com/yt-dlp/ejs/releases/download/1/a.js";
        assert_eq!(find_asset(&release(good), "a.js"), Some((good.to_string(), "ab".to_string())));
        assert_eq!(find_asset(&release("https://example.com/a.js"), "a.js"), None);
        assert_eq!(find_asset(&release(good), "b.js"), None);
    }
}
