#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod disk;
mod engine;
mod feed;
mod natpmp;
mod platform;
mod scan;
mod watch;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use engine::{Details, Preview, ScanState, Diagnostics, Engine, Event, Settings, Snapshot, TorrentOptions};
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
        let wanted = args.into_iter().skip(1).filter_map(|a| {
            // Linux hands files over as file:// addresses.
            let file = url::Url::parse(&a).ok().filter(|u| u.scheme() == "file");
            let a = match file.and_then(|u| u.to_file_path().ok()) {
                Some(path) => path.to_str()?.to_owned(),
                None => a,
            };
            let low = a.to_lowercase();
            (low.starts_with("magnet:") || low.ends_with(".torrent")).then_some(a)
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

/// Show a torrent's files in the file manager, or the download folder when no id is given.
#[tauri::command(async)]
fn show_files(app: State<App>, id: Option<String>) -> Res<()> {
    let engine = app.engine()?;
    let path = match id {
        Some(id) => engine.location(&id).map_err(text)?,
        None => engine.settings().save_dir,
    };
    if path.is_file() {
        return platform::reveal(&path);
    }
    std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    platform::open(path)
}

#[tauri::command(async)]
fn settings(app: State<App>) -> Res<Settings> {
    Ok(app.engine()?.settings())
}

#[tauri::command(async)]
fn set_settings(app: State<App>, handle: AppHandle, settings: Settings) -> Res<()> {
    let engine = app.engine()?;
    if settings.start_with_windows != engine.settings().start_with_windows {
        platform::start_at_login(settings.start_with_windows)?;
    }
    engine.set_settings(settings).map_err(text)?;
    let _ = tray_menu(&handle); // may be in a new language
    Ok(())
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
    platform::open(path)
}

#[tauri::command(async)]
fn set_shutdown(app: State<App>, on: bool) -> Res<()> {
    if app.engine()?.set_shutdown(on) {
        platform::cancel_shut_down()?;
    }
    Ok(())
}

#[tauri::command]
async fn check_update(app: State<'_, App>) -> Res<Option<String>> {
    app.engine()?.newer_version().await.map_err(text)
}

/// The file list of a torrent that isn't added yet, with what looks risky.
#[tauri::command]
async fn check_torrent(app: State<'_, App>, source: String) -> Res<Preview> {
    app.engine()?.check(&source).await.map_err(text)
}

#[tauri::command]
async fn add_checked(
    app: State<'_, App>,
    source: String,
    save_dir: PathBuf,
    label: String,
    use_existing: bool,
    files: Vec<usize>,
    rest: Option<Vec<usize>>,
) -> Res<String> {
    app.engine()?.add_checked(&source, save_dir, label, use_existing, files, rest).await.map_err(text)
}

#[tauri::command]
async fn download_rest(app: State<'_, App>, id: String, yes: bool) -> Res<()> {
    app.engine()?.download_rest(&id, yes).await.map_err(text)
}

#[tauri::command(async)]
fn scans(app: State<App>) -> Res<ScanState> {
    Ok(app.engine()?.scans())
}

/// No ids: everything that's downloaded.
#[tauri::command]
async fn scan_torrents(app: State<'_, App>, ids: Vec<String>) -> Res<()> {
    app.engine()?.scan(ids).map_err(text)
}

#[tauri::command]
async fn scan_folder(app: State<'_, App>, folder: PathBuf) -> Res<()> {
    app.engine()?.scan_folder(folder).map_err(text)
}

#[tauri::command(async)]
fn stop_scan(app: State<App>) -> Res<()> {
    app.engine()?.stop_scan();
    Ok(())
}

#[tauri::command(async)]
fn clear_scans(app: State<App>) -> Res<()> {
    app.engine()?.clear_scans();
    Ok(())
}

#[tauri::command(async)]
fn keep_finding(app: State<App>, key: String, file: PathBuf) -> Res<()> {
    app.engine()?.keep_finding(&key, &file).map_err(text)
}

#[tauri::command]
async fn delete_finding(app: State<'_, App>, key: String, file: PathBuf) -> Res<()> {
    app.engine()?.delete_finding(&key, &file).await.map_err(text)
}

#[tauri::command(async)]
fn show_finding(app: State<App>, key: String, file: PathBuf) -> Res<()> {
    platform::reveal(&app.engine()?.finding_path(&key, &file).map_err(text)?)
}

#[tauri::command(async)]
fn open_download_page() -> Res<()> {
    platform::open("https://github.com/Reanexx/torrent-enchanted/releases/latest")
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

/// A text in the user's language, from the same files as the window.
fn say(handle: &AppHandle, english: &str) -> String {
    let language = handle.state::<App>().engine().map(|e| e.settings().language);
    let file = match language.as_deref() {
        Ok("zh") => include_str!("../../ui/lang/zh.json"),
        Ok("hi") => include_str!("../../ui/lang/hi.json"),
        Ok("es") => include_str!("../../ui/lang/es.json"),
        Ok("ar") => include_str!("../../ui/lang/ar.json"),
        Ok("fr") => include_str!("../../ui/lang/fr.json"),
        Ok("tr") => include_str!("../../ui/lang/tr.json"),
        _ => "{}",
    };
    let words: HashMap<String, String> = serde_json::from_str(file).unwrap_or_default();
    words.get(english).cloned().unwrap_or(english.into())
}

fn on_event(handle: &AppHandle, event: Event) {
    let (title, body) = match event {
        Event::Finished(name) => ("Download finished", name),
        Event::Added(name) => ("Download added", name),
        Event::Threat(name) => ("Threat found", name),
        Event::Suspicious(name) => ("Suspicious file found", name),
        Event::Scanned(name) => ("The risky files are scanned", name),
        Event::Failed(why) => ("Couldn't add a torrent", why),
        Event::ShutDown => {
            // A minute to change your mind: the app shows a Cancel button.
            let note = "Torrent Enchanted: the downloads are done.";
            if let Err(e) = platform::shut_down(note) {
                eprintln!("can't shut down: {e}");
            }
            return show_window(handle);
        }
    };
    let on = handle.state::<App>().engine().is_ok_and(|e| e.settings().notify);
    if on && let Err(e) = handle.notification().builder().title(say(handle, title)).body(body).show() {
        eprintln!("can't notify: {e}");
    }
}

fn tray(app: &tauri::App) -> tauri::Result<()> {
    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Torrent Enchanted")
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
    tray.build(app)?;
    tray_menu(app.handle())
}

fn tray_menu(handle: &AppHandle) -> tauri::Result<()> {
    let item = |id, name| MenuItem::with_id(handle, id, say(handle, name), true, None::<&str>);
    let menu = Menu::with_items(handle, &[&item("open", "Open Torrent Enchanted")?, &item("exit", "Exit")?])?;
    handle.tray_by_id("main").map_or(Ok(()), |tray| tray.set_menu(Some(menu)))
}

/// Goes through the normal exit, so the engine saves before the app starts again.
#[tauri::command]
fn restart(handle: AppHandle) {
    handle.request_restart();
}

fn start_engine(handle: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let path = handle.path();
        let data = platform::portable_data().map_or_else(|| path.app_data_dir(), Ok);
        // Some Linux systems don't say where downloads go.
        let downloads = path.download_dir().or_else(|_| path.home_dir().map(|h| h.join("Downloads")));
        let engine = match (data, downloads) {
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
        let _ = tray_menu(&handle); // the language is known now
    });
}

fn main() {
    #[cfg(windows)]
    if let Some(data) = platform::portable_data() {
        // SAFETY: no other thread runs yet.
        unsafe { std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", data.join("webview")) };
    }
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
            check_torrent,
            add_checked,
            download_rest,
            scans,
            scan_torrents,
            scan_folder,
            stop_scan,
            clear_scans,
            keep_finding,
            delete_finding,
            show_finding,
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
