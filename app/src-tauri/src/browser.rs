//! Browser integration over native messaging.
//!
//! The browser starts this same executable as the "native host" (it passes the caller's
//! extension origin as an argument). The host reads one message, drops the download request into
//! an inbox file and launches `HyperLoad --add-file <file>`; the single-instance plugin forwards
//! that to the running app, or the app starts and picks it up itself.

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const HOST_NAME: &str = "com.hyperload.host";
/// Extension IDs allowed to talk to the app. The first is fixed by the public key in
/// extension/manifest.json (manual installs); the stores assign their own IDs on first upload.
/// ponytail: add the Chrome Web Store and Edge Add-ons IDs here once the listings exist.
pub const CHROME_EXTENSION_IDS: &[&str] = &[
    "lbbeafdcmjenimeobhbplpbkchopgmio", // manual install / GitHub release zip
];
pub const FIREFOX_EXTENSION_ID: &str = "hyperload@hyperload.app";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// Registry roots each browser reads native-messaging hosts from (HKCU, no admin needed).
const CHROMIUM_KEYS: &[(&str, &str)] = &[
    ("Chrome", r"Software\Google\Chrome\NativeMessagingHosts"),
    ("Edge", r"Software\Microsoft\Edge\NativeMessagingHosts"),
    ("Brave", r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts"),
    ("Vivaldi", r"Software\Vivaldi\NativeMessagingHosts"),
    ("Chromium", r"Software\Chromium\NativeMessagingHosts"),
];
const FIREFOX_KEY: (&str, &str) = ("Firefox", r"Software\Mozilla\NativeMessagingHosts");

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

#[derive(serde::Serialize)]
pub struct BrowserStatus {
    pub browser: &'static str,
    pub registered: bool,
}

fn reg(args: &[&str]) -> bool {
    Command::new("reg").args(args).creation_flags(CREATE_NO_WINDOW).output().is_ok_and(|o| o.status.success())
}

/// Write the host manifests and point every browser at them. Safe to run on every start.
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
    chrome["allowed_origins"] = CHROME_EXTENSION_IDS.iter().map(|id| format!("chrome-extension://{id}/")).collect();
    let mut firefox = base;
    firefox["allowed_extensions"] = json!([FIREFOX_EXTENSION_ID]);
    let chrome_path = dir.join("host-chromium.json");
    let firefox_path = dir.join("host-firefox.json");
    std::fs::write(&chrome_path, serde_json::to_vec_pretty(&chrome).unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&firefox_path, serde_json::to_vec_pretty(&firefox).unwrap()).map_err(|e| e.to_string())?;

    let all = CHROMIUM_KEYS.iter().map(|k| (k, &chrome_path)).chain([(&FIREFOX_KEY, &firefox_path)]);
    for ((browser, root), manifest) in all {
        let key = format!(r"HKCU\{root}\{HOST_NAME}");
        if !reg(&["add", &key, "/ve", "/t", "REG_SZ", "/d", &manifest.to_string_lossy(), "/f"]) {
            return Err(format!("could not register with {browser}"));
        }
    }
    Ok(())
}

pub fn unregister() {
    for (_, root) in CHROMIUM_KEYS.iter().chain([&FIREFOX_KEY]) {
        reg(&["delete", &format!(r"HKCU\{root}\{HOST_NAME}"), "/f"]);
    }
}

pub fn status() -> Vec<BrowserStatus> {
    CHROMIUM_KEYS
        .iter()
        .chain([&FIREFOX_KEY])
        .map(|(browser, root)| BrowserStatus { browser, registered: reg(&["query", &format!(r"HKCU\{root}\{HOST_NAME}"), "/ve"]) })
        .collect()
}
