mod browser;

pub use browser::{is_host_invocation, register as register_browsers, run_host, unregister as unregister_browsers};

use hyperload_engine::iface::NetIf;
use hyperload_engine::store::{Download, Segment};
use hyperload_engine::{AddOptions, Config, Engine};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

type Res<T> = Result<T, String>;

/// `{:#}` makes anyhow print its cause chain on one line ("context: cause").
fn err(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    /// "system", "light" or "dark"; the window applies it.
    theme: String,
    download_dir: String,
    workers: usize,
    max_active: usize,
    browser_integration: bool,
    show_on_browser_download: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let downloads = std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Downloads")).unwrap_or_else(|| ".".into());
        Settings {
            theme: "system".into(),
            download_dir: downloads.to_string_lossy().into(),
            workers: 4,
            max_active: 5,
            browser_integration: true,
            show_on_browser_download: true,
        }
    }
}

fn load_settings(engine: &Engine) -> Settings {
    engine
        .store()
        .setting("app")
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

#[tauri::command]
fn list_downloads(engine: State<Engine>) -> Res<Vec<Download>> {
    engine.store().list().map_err(err)
}

#[tauri::command]
fn download_segments(engine: State<Engine>, id: i64) -> Res<Vec<Segment>> {
    engine.store().segments(id).map_err(err)
}

#[tauri::command]
async fn add_download(engine: State<'_, Engine>, url: String, dir: Option<String>) -> Res<i64> {
    let dir = dir.filter(|d| !d.trim().is_empty()).unwrap_or_else(|| load_settings(&engine).download_dir);
    engine.add(url.trim(), &PathBuf::from(dir)).await.map_err(err)
}

#[tauri::command]
async fn pause_download(engine: State<'_, Engine>, id: i64) -> Res<()> {
    engine.pause(id).await.map_err(err)
}

#[tauri::command]
fn resume_download(engine: State<Engine>, id: i64) -> Res<()> {
    engine.start(id).map_err(err)
}

#[tauri::command]
async fn cancel_download(engine: State<'_, Engine>, id: i64) -> Res<()> {
    engine.cancel(id).await.map_err(err)
}

#[tauri::command]
async fn remove_download(engine: State<'_, Engine>, id: i64, delete_file: bool) -> Res<()> {
    engine.remove(id, delete_file).await.map_err(err)
}

#[tauri::command]
fn interfaces(engine: State<Engine>) -> Res<Vec<NetIf>> {
    engine.interfaces().map_err(err)
}

#[tauri::command]
fn set_interface_enabled(engine: State<Engine>, id: String, enabled: bool) -> Res<NetIf> {
    engine.set_interface_enabled(&id, enabled).map_err(err)
}

#[tauri::command]
fn get_settings(engine: State<Engine>) -> Settings {
    load_settings(&engine)
}

#[tauri::command]
fn save_settings(engine: State<Engine>, settings: Settings) -> Res<Settings> {
    engine.set_limits(settings.workers, settings.max_active);
    let (workers, max_active) = engine.limits();
    let settings = Settings { workers, max_active, ..settings };
    engine.store().set_setting("app", &serde_json::to_string(&settings).map_err(err)?).map_err(err)?;
    if settings.browser_integration {
        browser::register()?;
    } else {
        browser::unregister();
    }
    Ok(settings)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Integration {
    browsers: Vec<browser::BrowserStatus>,
    extension_dir: String,
}

/// The extension copy shipped with the app (in development, the one in the repository).
fn extension_dir(app: &AppHandle) -> PathBuf {
    let bundled = app.path().resource_dir().ok().map(|d| d.join("extension"));
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../extension");
    let dir = bundled.filter(|d| d.join("manifest.json").exists()).unwrap_or(dev);
    let dir = dir.canonicalize().unwrap_or(dir);
    PathBuf::from(dir.to_string_lossy().trim_start_matches(r"\\?\"))
}

#[tauri::command]
fn browser_integration(app: AppHandle) -> Integration {
    Integration { browsers: browser::status(), extension_dir: extension_dir(&app).to_string_lossy().into() }
}

/// "store" when the store listing opened; "manual" when the extensions page and the bundled
/// folder opened instead.
#[tauri::command]
fn setup_extension(app: AppHandle, browser: String) -> Res<&'static str> {
    browser::open_setup(&browser, &extension_dir(&app))
}

fn show_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Act on `--show` and `--add-file <inbox file>` (from the browser host or a second launch).
fn handle_args(app: &AppHandle, args: &[String]) {
    if args.iter().any(|a| a == "--show") {
        show_window(app);
    }
    let Some(file) = args.iter().position(|a| a == "--add-file").and_then(|i| args.get(i + 1)) else { return };
    let handoff = match browser::take_handoff(&PathBuf::from(file)) {
        Ok(h) => h,
        Err(e) => {
            let _ = app.emit("toast", format!("Browser hand-off failed: {e}"));
            return;
        }
    };
    let engine = app.state::<Engine>().inner().clone();
    let settings = load_settings(&engine);
    if settings.show_on_browser_download {
        show_window(app);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let headers = [("Cookie", &handoff.cookies), ("Referer", &handoff.referrer), ("User-Agent", &handoff.user_agent)]
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        let filename = std::path::Path::new(&handoff.filename).file_name().map(|n| n.to_string_lossy().into_owned());
        let opts = AddOptions { filename, headers };
        let msg = match engine.add_with(&handoff.url, &PathBuf::from(&settings.download_dir), opts).await {
            Ok(_) => "Download received from your browser".to_string(),
            Err(e) => format!("Could not start the browser download: {}", err(e)),
        };
        let _ = app.emit("toast", msg);
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let db = browser::data_dir().join("hyperload.db");
    let engine = Engine::new(&db, Config::default()).expect("could not open the HyperLoad database");
    let settings = load_settings(&engine);
    engine.set_limits(settings.workers, settings.max_active);
    if settings.browser_integration {
        let _ = browser::register(); // keeps the host path current if the app moved
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            show_window(app);
            handle_args(app, &args);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(engine.clone())
        .setup(move |app| {
            // Stream engine events to the window.
            let handle = app.handle().clone();
            let mut rx = engine.subscribe();
            tauri::async_runtime::spawn(async move {
                use tokio::sync::broadcast::error::RecvError;
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = handle.emit("engine", ev);
                        }
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            let show = MenuItem::with_id(app, "show", "Open HyperLoad", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().cloned().expect("bundled icon"))
                .tooltip("HyperLoad")
                .menu(&Menu::with_items(app, &[&show, &quit])?)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "show" => show_window(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        show_window(tray.app_handle());
                    }
                })
                .build(app)?;

            let args: Vec<String> = std::env::args().collect();
            handle_args(app.handle(), &args);
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window keeps downloads running in the tray.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            list_downloads,
            download_segments,
            add_download,
            pause_download,
            resume_download,
            cancel_download,
            remove_download,
            interfaces,
            set_interface_enabled,
            get_settings,
            save_settings,
            browser_integration,
            setup_extension,
        ])
        .run(tauri::generate_context!())
        .expect("error while running HyperLoad");
}
