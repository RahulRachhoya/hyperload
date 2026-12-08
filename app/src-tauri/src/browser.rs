//! Browser integration over native messaging.
//!
//! The browser starts this same executable as the "native host" (it passes the caller's
//! extension origin as an argument). The host reads one message, drops a download request into
//! an inbox file and launches `HyperLoad --add-file <file>`; the single-instance plugin forwards
//! that to the running app, or the app starts and picks it up itself.
//!
//! The installer runs `HyperLoad --register` (and `--unregister` on uninstall) so browsers know
//! the host before the app is first opened.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const HOST_NAME: &str = "com.hyperload.host";
/// Fixed by the public key in extension/manifest.json: the copy bundled with the app.
const BUNDLED_EXTENSION_ID: &str = "lbbeafdcmjenimeobhbplpbkchopgmio";
/// IDs the stores assign on first upload. ponytail: fill in once the listings are live
/// (see STORE.md); everything below switches from manual setup to store installs by itself.
pub const CHROME_WEB_STORE_ID: &str = "";
pub const EDGE_ADDONS_ID: &str = "";
const FIREFOX_STORE_URL: &str = ""; // e.g. https://addons.mozilla.org/firefox/addon/hyperload/
pub const FIREFOX_EXTENSION_ID: &str = "hyperload@hyperload.app";

const CHROME_UPDATE_URL: &str = "https://clients2.google.com/service/update2/crx";
const EDGE_UPDATE_URL: &str = "https://edge.microsoft.com/extensionwebstorebase/v1/crx";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

#[derive(Clone, Copy, PartialEq)]
enum Store {
    Chrome,
    Edge,
    Firefox,
}

struct Browser {
    name: &'static str,
    /// Executable name under "App Paths"; empty when not detected.
    exe: &'static str,
    /// HKCU key the browser reads native-messaging hosts from; None if it shares another's.
    host_key: Option<&'static str>,
    /// HKCU key for store extensions offered to the user on next start ("external extensions").
    external_key: Option<&'static str>,
    extensions_page: &'static str,
    store: Store,
}

const BROWSERS: &[Browser] = &[
    Browser {
        name: "Chrome",
        exe: "chrome.exe",
        host_key: Some(r"Software\Google\Chrome\NativeMessagingHosts"),
        external_key: Some(r"Software\Google\Chrome\Extensions"),
        extensions_page: "chrome://extensions",
        store: Store::Chrome,
    },
    Browser {
        name: "Edge",
        exe: "msedge.exe",
        host_key: Some(r"Software\Microsoft\Edge\NativeMessagingHosts"),
        external_key: Some(r"Software\Microsoft\Edge\Extensions"),
        extensions_page: "edge://extensions",
        store: Store::Edge,
    },
    Browser {
        name: "Brave",
        exe: "brave.exe",
        host_key: Some(r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts"),
        external_key: Some(r"Software\BraveSoftware\Brave-Browser\Extensions"),
        extensions_page: "brave://extensions",
        store: Store::Chrome,
    },
    Browser {
        name: "Vivaldi",
        exe: "vivaldi.exe",
        host_key: Some(r"Software\Vivaldi\NativeMessagingHosts"),
        external_key: None,
        extensions_page: "vivaldi://extensions",
        store: Store::Chrome,
    },
    // Opera reads Chrome's native-messaging key.
    Browser { name: "Opera", exe: "opera.exe", host_key: None, external_key: None, extensions_page: "opera://extensions", store: Store::Chrome },
    Browser {
        name: "Chromium",
        exe: "",
        host_key: Some(r"Software\Chromium\NativeMessagingHosts"),
        external_key: None,
        extensions_page: "chrome://extensions",
        store: Store::Chrome,
    },
    Browser {
        name: "Firefox",
        exe: "firefox.exe",
        host_key: Some(r"Software\Mozilla\NativeMessagingHosts"),
        external_key: None,
        extensions_page: "about:debugging#/runtime/this-firefox",
        store: Store::Firefox,
    },
];

fn store_url(store: Store) -> Option<String> {
    match store {
        Store::Chrome if !CHROME_WEB_STORE_ID.is_empty() => Some(format!("https://chromewebstore.google.com/detail/{CHROME_WEB_STORE_ID}")),
        Store::Edge if !EDGE_ADDONS_ID.is_empty() => Some(format!("https://microsoftedge.microsoft.com/addons/detail/{EDGE_ADDONS_ID}")),
        Store::Firefox if !FIREFOX_STORE_URL.is_empty() => Some(FIREFOX_STORE_URL.into()),
        _ => None,
    }
}

pub fn data_dir() -> PathBuf {
    // Not "HyperLoad": the per-user installer puts the program files there.
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("app.hyperload.desktop")
}

/// Browsers launch hosts as `exe chrome-extension://<id>/ ...` or `exe <manifest> <extension id>`.
pub fn is_host_invocation(args: &[String]) -> bool {
    args.iter().skip(1).any(|a| a.starts_with("chrome-extension://") || a == FIREFOX_EXTENSION_ID)
}

/// Native host mode: one message in, one reply out, exit.
pub fn run_host() {
    let reply = match read_message() {
        Ok(msg) => handle(&msg).unwrap_or_else(|e| json!({ "ok": false, "error": e })),
        Err(e) => json!({ "ok": false, "error": e }),
    };
    let body = reply.to_string().into_bytes();
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(&(body.len() as u32).to_le_bytes());
    let _ = out.write_all(&body);
    let _ = out.flush();
}

fn read_message() -> Result<Value, String> {
    let mut stdin = std::io::stdin().lock();
    let mut len = [0u8; 4];
    stdin.read_exact(&mut len).map_err(|e| e.to_string())?;
    let len = u32::from_le_bytes(len) as usize;
    if len > 1 << 20 {
        return Err("message too large".into());
    }
    let mut buf = vec![0u8; len];
    stdin.read_exact(&mut buf).map_err(|e| e.to_string())?;
    serde_json::from_slice(&buf).map_err(|e| e.to_string())
}

fn handle(msg: &Value) -> Result<Value, String> {
    if let Some(browser) = msg["browser"].as_str() {
        mark_connected(browser);
    }
    match msg["type"].as_str() {
        Some("ping") => Ok(json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") })),
        Some("show") => {
            launch(&["--show"])?;
            Ok(json!({ "ok": true }))
        }
        Some("download") => {
            let url = msg["url"].as_str().unwrap_or_default();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err("only http and https downloads can be handed over".into());
            }
            let inbox = data_dir().join("inbox");
            std::fs::create_dir_all(&inbox).map_err(|e| e.to_string())?;
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
            let file = inbox.join(format!("{nanos}-{}.json", std::process::id()));
            std::fs::write(&file, msg.to_string()).map_err(|e| e.to_string())?;
            launch(&["--add-file", &file.to_string_lossy()])?;
            Ok(json!({ "ok": true }))
        }
        _ => Err("unknown request".into()),
    }
}

fn connected_path() -> PathBuf {
    data_dir().join("extensions-connected.json")
}

/// Which browsers the extension has talked to us from (name -> unix time).
fn connected() -> BTreeMap<String, u64> {
    std::fs::read_to_string(connected_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn mark_connected(browser: &str) {
    let name = BROWSERS.iter().find(|b| b.name.eq_ignore_ascii_case(browser)).map_or("Chromium", |b| b.name);
    let mut seen = connected();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    seen.insert(name.into(), now);
    // ponytail: two browsers pinging in the same instant can lose one entry; the next ping restores it.
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(connected_path(), serde_json::to_vec(&seen).unwrap_or_default());
}

/// Start the app detached. Browsers may put hosts in a job that dies with them, so ask to
/// break away first and fall back if the job does not allow it.
fn launch(args: &[&str]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Command::new(&exe)
        .args(args)
        .creation_flags(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
        .or_else(|_| Command::new(&exe).args(args).creation_flags(DETACHED_PROCESS).spawn())
        .map(|_| ())
        .map_err(|e| format!("could not start HyperLoad: {e}"))
}

/// A download request that the host left in the inbox. The file is deleted once read.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    pub url: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub referrer: String,
    #[serde(default)]
    pub cookies: String,
    #[serde(default)]
    pub user_agent: String,
}

pub fn take_handoff(path: &Path) -> Result<Handoff, String> {
    // Only accept files from our own inbox.
    let inbox = data_dir().join("inbox");
    let path = path.canonicalize().map_err(|e| e.to_string())?;
    if !path.starts_with(inbox.canonicalize().map_err(|e| e.to_string())?) {
        return Err("ignoring hand-off file outside the HyperLoad inbox".into());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&path);
    serde_json::from_str(&text?).map_err(|e| e.to_string())
}

fn reg(args: &[&str]) -> Option<String> {
    let out = Command::new("reg").args(args).creation_flags(CREATE_NO_WINDOW).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Where a browser is installed, from the "App Paths" registration its installer writes.
fn browser_exe(exe: &str) -> Option<PathBuf> {
    if exe.is_empty() {
        return None;
    }
    ["HKCU", "HKLM"].iter().find_map(|hive| {
        let out = reg(&["query", &format!(r"{hive}\Software\Microsoft\Windows\CurrentVersion\App Paths\{exe}"), "/ve"])?;
        let path = out.lines().find_map(|l| l.split("REG_SZ").nth(1))?.trim().trim_matches('"');
        let path = PathBuf::from(path);
        path.exists().then_some(path)
    })
}

/// Write the host manifests, point every browser at them and offer the store extension where
/// one exists. Safe to run on every start.
pub fn register() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let base = json!({
        "name": HOST_NAME,
        "description": "HyperLoad download manager",
        "path": exe,
        "type": "stdio",
    });
    let mut chrome = base.clone();
    chrome["allowed_origins"] = [BUNDLED_EXTENSION_ID, CHROME_WEB_STORE_ID, EDGE_ADDONS_ID]
        .iter()
        .filter(|id| !id.is_empty())
        .map(|id| format!("chrome-extension://{id}/"))
        .collect();
    let mut firefox = base;
    firefox["allowed_extensions"] = json!([FIREFOX_EXTENSION_ID]);
    let chrome_path = dir.join("host-chromium.json");
    let firefox_path = dir.join("host-firefox.json");
    std::fs::write(&chrome_path, serde_json::to_vec_pretty(&chrome).unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&firefox_path, serde_json::to_vec_pretty(&firefox).unwrap()).map_err(|e| e.to_string())?;

    for b in BROWSERS {
        if let Some(root) = b.host_key {
            let manifest = if b.store == Store::Firefox { &firefox_path } else { &chrome_path };
            let key = format!(r"HKCU\{root}\{HOST_NAME}");
            reg(&["add", &key, "/ve", "/t", "REG_SZ", "/d", &manifest.to_string_lossy(), "/f"])
                .ok_or_else(|| format!("could not register with {}", b.name))?;
        }
        // The browser asks the user to enable a store extension listed here on its next start.
        let store = match b.store {
            Store::Chrome => Some((CHROME_WEB_STORE_ID, CHROME_UPDATE_URL)),
            Store::Edge => Some((EDGE_ADDONS_ID, EDGE_UPDATE_URL)),
            Store::Firefox => None,
        };
        if let (Some(root), Some((id, update))) = (b.external_key, store)
            && !id.is_empty()
        {
            reg(&["add", &format!(r"HKCU\{root}\{id}"), "/v", "update_url", "/t", "REG_SZ", "/d", update, "/f"]);
        }
    }
    Ok(())
}

pub fn unregister() {
    for b in BROWSERS {
        if let Some(root) = b.host_key {
            reg(&["delete", &format!(r"HKCU\{root}\{HOST_NAME}"), "/f"]);
        }
        if let Some(root) = b.external_key {
            for id in [CHROME_WEB_STORE_ID, EDGE_ADDONS_ID].into_iter().filter(|id| !id.is_empty()) {
                reg(&["delete", &format!(r"HKCU\{root}\{id}"), "/f"]);
            }
        }
    }
}

#[derive(serde::Serialize)]
pub struct BrowserStatus {
    pub browser: &'static str,
    pub installed: bool,
    pub registered: bool,
    /// The extension has talked to the app from this browser.
    pub connected: bool,
    /// Setup goes through the browser's store (false: load the bundled copy by hand).
    pub store: bool,
}

pub fn status() -> Vec<BrowserStatus> {
    let seen = connected();
    let host_key = |b: &Browser| b.host_key.or(Some(r"Software\Google\Chrome\NativeMessagingHosts"));
    BROWSERS
        .iter()
        .map(|b| BrowserStatus {
            browser: b.name,
            installed: browser_exe(b.exe).is_some(),
            registered: host_key(b).is_some_and(|root| reg(&["query", &format!(r"HKCU\{root}\{HOST_NAME}"), "/ve"]).is_some()),
            connected: seen.contains_key(b.name),
            store: store_url(b.store).is_some(),
        })
        .collect()
}

/// Help the user add the extension: open the store listing in that browser, or, before the
/// listing exists, its extensions page plus the bundled extension folder.
pub fn open_setup(name: &str, extension_dir: &Path) -> Result<&'static str, String> {
    let b = BROWSERS.iter().find(|b| b.name == name).ok_or("unknown browser")?;
    let exe = browser_exe(b.exe).ok_or_else(|| format!("{name} is not installed"))?;
    if let Some(url) = store_url(b.store) {
        Command::new(exe).arg(url).spawn().map_err(|e| e.to_string())?;
        return Ok("store");
    }
    Command::new(exe).arg(b.extensions_page).spawn().map_err(|e| e.to_string())?;
    Command::new("explorer").arg(extension_dir).spawn().map_err(|e| e.to_string())?;
    Ok("manual")
}
