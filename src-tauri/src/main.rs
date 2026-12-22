#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod disk;
mod engine;
mod feed;
mod natpmp;
mod watch;

use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex, OnceLock},
};

use engine::{Details, Diagnostics, Engine, Event, Settings, Snapshot, TorrentOptions};
use serde::Serialize;
use tauri::{
    AppHandle, Manager, RunEvent, State, WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_notification::NotificationExt;

type Res<T> = Result<T, String>;

/// Set once the engine is up, or with the reason it couldn't start.
#[derive(Default)]
struct App {
    engine: OnceLock<Res<Arc<Engine>>>,
    /// Torrent files and magnet links this app was opened with, until the UI collects them.
    opened: Mutex<Vec<String>>,
}

impl App {
    fn engine(&self) -> Res<Arc<Engine>> {
        self.engine
            .get()
            .cloned()
            .unwrap_or_else(|| Err("starting".into()))
    }

    fn open(&self, args: impl IntoIterator<Item = String>) {
        let wanted = args.into_iter().skip(1).filter(|a| {
            let a = a.to_lowercase();
            a.starts_with("magnet:") || a.ends_with(".torrent")
        });
        self.opened.lock().unwrap().extend(wanted);
    }
}

fn text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

#[derive(Serialize)]
struct Poll {
    #[serde(flatten)]
    snapshot: Snapshot,
    details: Option<Details>,
    opened: Vec<String>,
}

#[tauri::command(async)]
fn poll(app: State<App>, selected: Option<String>) -> Res<Poll> {
    let engine = app.engine()?;
    Ok(Poll {
        snapshot: engine.snapshot(),
        details: selected.and_then(|id| engine.details(&id).ok()),
        opened: std::mem::take(&mut *app.opened.lock().unwrap()),
    })
}

#[tauri::command]
async fn add(
    app: State<'_, App>,
    source: String,
    save_dir: PathBuf,
    label: String,
    use_existing: bool,
) -> Res<String> {
    app.engine()?
        .add(&source, save_dir, label, use_existing)
        .await
        .map_err(text)
}

#[tauri::command]
async fn resume(app: State<'_, App>, id: String) -> Res<()> {
    app.engine()?.resume(&id).await.map_err(text)
}

#[tauri::command]
async fn pause(app: State<'_, App>, id: String) -> Res<()> {
    app.engine()?.pause(&id).await.map_err(text)
}

#[tauri::command]
async fn remove(app: State<'_, App>, id: String, delete_files: bool) -> Res<()> {
    app.engine()?.remove(&id, delete_files).await.map_err(text)
}

#[tauri::command]
async fn select_files(app: State<'_, App>, id: String, files: Vec<usize>) -> Res<()> {
    app.engine()?.select_files(&id, files).await.map_err(text)
}

#[tauri::command(async)]
fn set_label(app: State<App>, id: String, label: String) -> Res<()> {
    app.engine()?.set_label(&id, label);
    Ok(())
}

#[tauri::command(async)]
fn magnet(app: State<App>, id: String) -> Res<String> {
    app.engine()?.magnet(&id).map_err(text)
}

/// Show a torrent's files in Explorer, or the download folder when no id is given.
#[tauri::command(async)]
fn show_files(app: State<App>, id: Option<String>) -> Res<()> {
    let engine = app.engine()?;
    let path = match id {
        Some(id) => engine.location(&id).map_err(text)?,
        None => engine.settings().save_dir,
    };
    let mut explorer = Command::new("explorer.exe");
    if path.is_file() {
        // Windows file names can't contain quotes, so this can't be broken out of.
        explorer.raw_arg(format!("/select,\"{}\"", path.display()));
    } else {
        std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
        explorer.arg(path);
    }
    explorer.spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn settings(app: State<App>) -> Res<Settings> {
    Ok(app.engine()?.settings())
}

#[tauri::command(async)]
fn set_settings(app: State<App>, settings: Settings) -> Res<()> {
    let engine = app.engine()?;
    if settings.start_with_windows != engine.settings().start_with_windows {
        start_with_windows(settings.start_with_windows)?;
    }
    engine.set_settings(settings).map_err(text)
}

/// The user's own Run key: no admin rights, and only for this Windows account.
fn start_with_windows(on: bool) -> Res<()> {
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let mut reg = Command::new("reg.exe");
    reg.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        reg.args(["add", key, "/v", "Torrent Enchanted", "/t", "REG_SZ", "/f", "/d"])
            .arg(format!("\"{}\"", exe.display()));
    } else {
        reg.args(["delete", key, "/v", "Torrent Enchanted", "/f"]);
    }
    let out = reg.output().map_err(|e| e.to_string())?;
    // Deleting a value that isn't there is fine.
    if out.status.success() || !on {
        Ok(())
    } else {
        Err("can't change the Windows startup list".into())
    }
}

#[tauri::command]
fn default_settings() -> Settings {
    Settings::default()
}

#[tauri::command(async)]
fn diagnostics(app: State<App>, selected: Option<String>) -> Res<Diagnostics> {
    Ok(app.engine()?.diagnostics(selected.as_deref()))
}

#[tauri::command(async)]
fn options(app: State<App>, id: String) -> Res<TorrentOptions> {
    Ok(app.engine()?.options(&id))
}

#[tauri::command(async)]
fn set_options(app: State<App>, id: String, options: TorrentOptions) -> Res<()> {
    app.engine()?.set_options(&id, options).map_err(text)
}

#[tauri::command(async)]
fn set_file_priority(app: State<App>, id: String, file: usize, priority: i8) -> Res<()> {
    app.engine()?.set_file_priority(&id, file, priority).map_err(text)
}

#[tauri::command]
async fn watch(app: State<'_, App>, id: String, file: usize) -> Res<()> {
    let path = app.engine()?.watch(&id, file).await.map_err(text)?;
    // Explorer opens it with the user's own player.
    let run = Command::new("explorer.exe").arg(path).spawn();
    run.map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn set_shutdown(app: State<App>, on: bool) -> Res<()> {
    if app.engine()?.set_shutdown(on) {
        shutdown_exe(&["/a"])?;
    }
    Ok(())
}

fn shutdown_exe(args: &[&str]) -> Res<()> {
    let mut c = Command::new("shutdown.exe");
    c.args(args).creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c.spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn check_update(app: State<'_, App>) -> Res<Option<String>> {
    app.engine()?.newer_version().await.map_err(text)
}

#[tauri::command(async)]
fn open_download_page() -> Res<()> {
    let page = "https://github.com/Reanexx/torrent-enchanted/releases/latest";
    let run = Command::new("explorer.exe").arg(page).spawn();
    run.map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
fn quit(handle: AppHandle) {
    handle.exit(0);
}

fn show_window(handle: &AppHandle) {
    if let Some(window) = handle.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn on_event(handle: &AppHandle, event: Event) {
    let (title, body) = match event {
        Event::Finished(name) => ("Download finished", name),
        Event::Added(name) => ("Download added", name),
        Event::Failed(why) => ("Couldn't add a torrent", why),
        Event::ShutDown => {
            // A minute to change your mind: the app shows a Cancel button.
            let note = "Torrent Enchanted: the downloads are done.";
            if let Err(e) = shutdown_exe(&["/s", "/t", "60", "/c", note]) {
                eprintln!("can't shut down: {e}");
            }
            return show_window(handle);
        }
    };
    let on = handle.state::<App>().engine().is_ok_and(|e| e.settings().notify);
    if on && let Err(e) = handle.notification().builder().title(title).body(body).show() {
        eprintln!("can't notify: {e}");
    }
}

fn tray(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Torrent Enchanted", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "exit", "Exit", true, None::<&str>)?;
    let mut tray = TrayIconBuilder::new()
        .tooltip("Torrent Enchanted")
        .menu(&Menu::with_items(app, &[&open, &exit])?)
        .show_menu_on_left_click(false)
        .on_menu_event(|handle, event| match event.id.as_ref() {
            "open" => show_window(handle),
            "exit" => handle.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app).map(|_| ())
}

/// Goes through the normal exit, so the engine saves before the app starts again.
#[tauri::command]
fn restart(handle: AppHandle) {
    handle.request_restart();
}

fn start_engine(handle: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let path = handle.path();
        let engine = match (path.app_data_dir(), path.download_dir()) {
            (Ok(data), Ok(downloads)) => Engine::start(data, downloads.join("Torrents"))
                .await
                .map_err(text),
            (Err(e), _) | (_, Err(e)) => Err(e.to_string()),
        };
        if let Ok(engine) = &engine {
            let handle = handle.clone();
            engine.on_event(move |event| on_event(&handle, event));
        }
        let _ = handle.state::<App>().engine.set(engine);
    });
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|handle, args, _| {
            handle.state::<App>().open(args);
            show_window(handle);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .manage(App::default())
        .setup(|app| {
            app.state::<App>().open(std::env::args());
            start_engine(app.handle().clone());
            if let Err(e) = tray(app) {
                eprintln!("can't show the tray icon: {e}");
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && let Ok(engine) = window.state::<App>().engine()
                && engine.settings().close_to_tray
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            poll,
            add,
            resume,
            pause,
            remove,
            select_files,
            set_label,
            magnet,
            show_files,
            settings,
            set_settings,
            default_settings,
            diagnostics,
            options,
            set_options,
            restart,
            set_file_priority,
            watch,
            set_shutdown,
            check_update,
            open_download_page,
            quit
        ])
        .build(tauri::generate_context!())
        .expect("can't start Torrent Enchanted")
        .run(|handle, event| {
            if let RunEvent::Exit = event
                && let Ok(engine) = handle.state::<App>().engine()
            {
                tauri::async_runtime::block_on(engine.stop());
            }
        });
}
