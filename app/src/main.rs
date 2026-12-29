//! The desktop window and tray icon around the engine. The window is destroyed when it closes to the
//! tray, and WebView2 with it: while streaming in the background only this process remains.
#![windows_subsystem = "windows"]

use std::fs::{File, OpenOptions};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use replay_core::{Engine, sys};
use serde_json::Value;
use tauri::ipc::Response;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder};

type Eng<'a> = State<'a, Arc<Engine>>;

// `async` keeps them off the window's thread: a slow audio device must not freeze it.
#[tauri::command(async)]
fn snapshot(e: Eng) -> Value {
    e.snapshot()
}

/// Width and height (u32 LE each), then RGBA; empty when there is no new picture.
#[tauri::command(async)]
fn preview(e: Eng) -> Response {
    Response::new(e.preview().map_or(Vec::new(), |(px, w, h)| [&w.to_le_bytes()[..], &h.to_le_bytes(), &px].concat()))
}

#[tauri::command(async)]
fn devices(e: Eng) -> Value {
    e.devices()
}

#[tauri::command(async)]
fn update(e: Eng, patch: Value) -> Result<(), String> {
    e.update_settings(patch).map(|_| ())
}

#[tauri::command(async)]
fn command(e: Eng, cmd: Value) {
    e.command(cmd);
}

#[tauri::command(async)]
fn answer(e: Eng, id: u64, allow: bool) {
    e.answer_pairing(id, allow);
}

#[tauri::command(async)]
fn new_code(e: Eng) {
    e.new_code();
}

#[tauri::command(async)]
fn disconnect(e: Eng) {
    e.disconnect();
}

#[tauri::command(async)]
fn qr(e: Eng) -> Result<String, String> {
    Engine::qr_svg(&e.pairing_url().ok_or("no network")?.0)
}

#[tauri::command(async)]
fn set_autostart(on: bool) -> Result<(), String> {
    sys::set_autostart(on)
}

/// Lists or unlists the camera for this Windows user, without administrator rights: for the portable
/// version. The installer does it for everyone.
#[tauri::command(async)]
fn register_camera(app: AppHandle, on: bool) -> Result<(), String> {
    let dir = app.path().resource_dir().map_err(|e| e.to_string())?.join("native");
    let windows = std::env::var("SystemRoot").unwrap_or("C:\\Windows".into());
    for (folder, arch) in [("System32", "x64"), ("SysWOW64", "x86")] {
        let mut c = Command::new(Path::new(&windows).join(folder).join("regsvr32.exe"));
        c.arg("/s");
        if !on {
            c.arg("/u");
        }
        let ok = c.args(["/n", "/i:user"]).arg(plain(&dir.join(arch).join("replay_vcam.dll"))).status().map_err(|e| e.to_string())?;
        if !ok.success() {
            return Err(format!("Windows did not register the {arch} camera ({ok})."));
        }
    }
    Ok(())
}

/// Tauri's paths start with \\?\, which regsvr32 does not take.
fn plain(p: &Path) -> String {
    let s = p.display().to_string();
    s.strip_prefix(r"\\?\").map_or(s.clone(), str::to_owned)
}

/// Opens one of a fixed list of places; the page cannot ask for anything else.
#[tauri::command(async)]
fn open(app: AppHandle, what: &str) -> Result<(), String> {
    const NO_WINDOW: u32 = 0x0800_0000;
    let mut c = match what {
        "vbcable" => {
            let mut c = Command::new("explorer.exe");
            c.arg("https://vb-audio.com/Cable/");
            c
        }
        "logs" => {
            let mut c = Command::new("explorer.exe");
            c.arg(plain(&app.path().app_local_data_dir().map_err(|e| e.to_string())?));
            c
        }
        "sound" => {
            let mut c = Command::new("control.exe");
            c.arg("mmsys.cpl");
            c
        }
        _ => return Err("unknown place".into()),
    };
    c.creation_flags(NO_WINDOW).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn quit(app: AppHandle) {
    app.exit(0);
}

fn show_window(app: &AppHandle) {
    let app = app.clone();
    let on_main = app.clone();
    let _ = on_main.run_on_main_thread(move || {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            return;
        }
        let w = WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
            .title("PocketCam Bridge")
            .inner_size(1080.0, 760.0)
            .min_inner_size(760.0, 520.0)
            // This window shows only the page inside the program, so its browser engine gets no names resolved
            // and no background traffic. WebView2's host process can still contact Microsoft by itself (PRIVACY.md).
            // The first line is wry's default.
            .additional_browser_args(concat!(
                "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
                " --disable-background-networking --disable-component-update --disable-domain-reliability --disable-sync --no-pings",
                " --host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE tauri.localhost, EXCLUDE ipc.localhost\"",
            ))
            // Nothing in the window goes anywhere but the app's own page.
            .on_navigation(|u| u.host_str() == Some("tauri.localhost") || u.scheme() == "tauri")
            .build();
        if let Err(e) = w {
            tracing::error!("window: {e}");
        }
    });
}

/// shortcut: rotated only at start, add rotation while running if a log ever grows large.
fn start_log(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("log.txt");
    if path.metadata().is_ok_and(|m| m.len() > 1_000_000) {
        std::fs::rename(&path, dir.join("log.old.txt"))?;
    }
    let file: File = OpenOptions::new().create(true).append(true).open(path)?;
    use tracing_subscriber::{Layer, filter::Targets, layer::SubscriberExt, util::SubscriberInitExt};
    // Libraries only when something is wrong: their details name addresses and keys nobody needs here.
    let filter = Targets::new().with_default(tracing::Level::WARN).with_target("replay_core", tracing::Level::INFO).with_target("pocketcam_bridge", tracing::Level::INFO);
    tracing_subscriber::registry().with(tracing_subscriber::fmt::layer().with_ansi(false).with_writer(Mutex::new(file)).with_filter(filter)).init();
    Ok(())
}

fn main() {
    let hidden = std::env::args().any(|a| a == "--hidden");
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show_window(app)))
        .invoke_handler(tauri::generate_handler![
            snapshot, preview, devices, update, command, answer, new_code, disconnect, qr, set_autostart, register_camera, open, quit
        ])
        .setup(move |app| {
            let mut dir = app.path().app_local_data_dir()?;
            if replay_core::net::local_only() {
                dir.push("test"); // tests must not touch the user's settings
            }
            if let Err(e) = start_log(&dir) {
                eprintln!("no log: {e}");
            }
            let handle = app.handle().clone();
            let engine = tauri::async_runtime::block_on(Engine::start(&dir, move || show_window(&handle)))?;
            app.manage(engine);

            let menu = Menu::with_items(app, &[
                &MenuItem::with_id(app, "show", "Open PocketCam Bridge", true, None::<&str>)?,
                &MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?,
            ])?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().ok_or("no icon")?.clone())
                .tooltip("PocketCam Bridge")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| if e.id() == "quit" { app.exit(0) } else { show_window(app) })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        show_window(tray.app_handle());
                    }
                })
                .build(app)?;
            if !hidden {
                show_window(app.handle());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the app starts");
    app.run(|app, event| match event {
        // The last window closed. Without an exit code it was the user closing it, not Quit.
        RunEvent::ExitRequested { code: None, api, .. } if app.state::<Arc<Engine>>().settings().close_to_tray => api.prevent_exit(),
        RunEvent::Exit => app.state::<Arc<Engine>>().shutdown(),
        _ => {}
    });
}
