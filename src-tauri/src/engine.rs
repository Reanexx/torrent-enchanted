use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, Weak, atomic::{AtomicBool, Ordering::Relaxed}},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ConnectionOptions, DhtSessionConfig,
    ListenerMode, ListenerOptions, Magnet, ManagedTorrent, PeerConnectionOptions, Session,
    SessionOptions, SessionPersistenceConfig, TorrentStateLive, TorrentStatsState,
    api::TorrentIdOrHash,
    dht::DhtPersistenceConfig,
    limits::LimitsConfig,
    storage::{
        StorageFactoryExt, filesystem::FilesystemStorageFactory,
    },
    tuning,
};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
use url::Url;

use crate::{
    feed::{self, Feed},
    platform::{self, time_of_day},
    scan::Report,
};

mod scans;
pub use scans::{Ask, Preview, ScanState};
use scans::{Looked, Pick, Scans};

/// Error text the UI recognises: it asks the user, then retries with `use_existing`.
pub const EXISTS: &str = "files already exist";
const HISTORY: usize = 60;
const LOG_LINES: usize = 100;
/// The rate limiter refuses any block larger than one second's allowance (blocks are 16 KB).
const MIN_LIMIT: u32 = 32 * 1024;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub save_dir: PathBuf,
    /// Bytes per second, 0 is unlimited.
    pub down_limit: u32,
    pub up_limit: u32,
    /// The user's upload line in bytes per second, 0 if unknown. Only used to suggest a limit.
    pub upload_capacity: u32,
    pub peer_limit: usize,
    pub port: u16,
    pub language: String,
    /// "balanced", "speed", "light" or "custom". The UI fills in the values.
    pub profile: String,

    // Restart needed for these.
    pub upnp: bool,
    pub ipv6: bool,
    /// "auto", "tcp" or "utp".
    pub transport: String,
    pub connect_timeout: u64,
    pub peer_timeout: u64,
    pub request_window: usize,
    pub dht: bool,
    pub lsd: bool,
    pub trackers: bool,
    /// One URL per line, added to every torrent.
    pub extra_trackers: String,
    pub proxy: String,
    pub worker_threads: usize,
    pub concurrent_checks: usize,
    pub upload: bool,

    // Applied at once.
    pub pex: bool,
    pub sparse_files: bool,
    /// 0 is no limit.
    pub max_downloads: usize,
    /// Pause downloads when the save drive has less than this many MB free.
    pub min_free_mb: u64,
    /// Stop seeding at this upload/size ratio, 0 is never.
    pub seed_ratio: f64,
    /// Stop seeding after this many minutes, 0 is never.
    pub seed_minutes: u64,
    pub add_paused: bool,
    pub confirm_remove: bool,
    /// "both", "bytes" or "bits".
    pub units: String,
    pub start_with_windows: bool,
    /// "auto" (plain first, encrypted if refused), "prefer" or "require".
    pub encryption: String,
    pub notify: bool,
    pub close_to_tray: bool,
    pub check_updates: bool,
    /// Other limits between two times of day, in minutes after midnight.
    pub schedule: bool,
    pub schedule_from: u16,
    pub schedule_to: u16,
    pub schedule_down: u32,
    pub schedule_up: u32,
    /// Torrent files that appear in this folder are added. Empty is off.
    pub watch_dir: String,
    /// Labelled torrents go into a folder of their own inside `save_dir`.
    pub label_folders: bool,
    pub feeds: Vec<Feed>,
    /// Look for viruses when a download finishes.
    pub scan_finished: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            save_dir: PathBuf::new(),
            down_limit: 0,
            up_limit: 0,
            upload_capacity: 0,
            peer_limit: 300,
            port: 4240,
            language: "en".into(),
            profile: "balanced".into(),
            upnp: true,
            ipv6: true,
            transport: "auto".into(),
            connect_timeout: 5,
            peer_timeout: 60,
            request_window: 256,
            dht: true,
            lsd: true,
            trackers: true,
            extra_trackers: String::new(),
            proxy: String::new(),
            worker_threads: 0,
            concurrent_checks: 2,
            upload: true,
            pex: true,
            sparse_files: true,
            max_downloads: 5,
            min_free_mb: 1024,
            seed_ratio: 0.0,
            seed_minutes: 0,
            add_paused: false,
            confirm_remove: true,
            units: "both".into(),
            start_with_windows: false,
            encryption: "auto".into(),
            notify: true,
            close_to_tray: false,
            check_updates: true,
            schedule: false,
            schedule_from: 9 * 60,
            schedule_to: 18 * 60,
            schedule_down: 1_000_000,
            schedule_up: 100_000,
            watch_dir: String::new(),
            label_folders: false,
            feeds: vec![],
            scan_finished: true,
        }
    }
}

impl Settings {
    /// Keeps every value inside what the engine and the network can take.
    fn clamp(&mut self) {
        self.peer_limit = self.peer_limit.clamp(10, 2000);
        self.connect_timeout = self.connect_timeout.clamp(1, 60);
        self.peer_timeout = self.peer_timeout.clamp(10, 600);
        self.request_window = self.request_window.clamp(4, 1024);
        self.worker_threads = self.worker_threads.min(256);
        self.concurrent_checks = self.concurrent_checks.clamp(1, 16);
        self.max_downloads = self.max_downloads.min(100);
        self.seed_ratio = self.seed_ratio.clamp(0.0, 1000.0);
        if !["auto", "tcp", "utp"].contains(&self.transport.as_str()) {
            self.transport = "auto".into();
        }
        if !["auto", "prefer", "require"].contains(&self.encryption.as_str()) {
            self.encryption = "auto".into();
        }
        if !["en", "zh", "hi", "es", "ar", "fr", "tr"].contains(&self.language.as_str()) {
            self.language = "en".into();
        }
        self.schedule_from = self.schedule_from.min(24 * 60 - 1);
        self.schedule_to = self.schedule_to.min(24 * 60 - 1);
        self.feeds.retain(|f| !f.url.trim().is_empty());
        // 0 is a new random port at every start.
        if self.port != 0 && self.port < 1024 {
            self.port = 4240;
        }
    }

    /// Settings that only take effect when the engine starts again.
    fn needs_restart(&self, old: &Settings) -> bool {
        let key = |s: &Settings| {
            (
                s.port,
                s.upnp,
                s.ipv6,
                s.transport.clone(),
                s.connect_timeout,
                s.peer_timeout,
                s.request_window,
                s.peer_limit,
                (s.dht, s.lsd, s.trackers, s.upload),
                s.extra_trackers.clone(),
                s.proxy.clone(),
                (s.worker_threads, s.concurrent_checks),
            )
        };
        key(self) != key(old)
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct LogLine {
    time: u64,
    text: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Meta {
    label: String,
    added: u64,
    /// Upload total over all runs: the engine's own counter restarts with every resume.
    uploaded: u64,
    finished: bool,
    log: Vec<LogLine>,
    /// The user stopped seeding: stays paused across restarts until they resume it.
    seeding_stopped: bool,
    /// Startup preference, apart from the current state: don't start when the app opens.
    manual_start: bool,
    /// Paused by the download queue rather than by the user.
    queued: bool,
    /// -1 low, 0 normal, 1 high.
    priority: i8,
    /// Bytes per second, 0 is no limit of its own.
    down_limit: u32,
    up_limit: u32,
    seeded_secs: u64,
    /// By file index: -1 low, 1 high. Normal files aren't listed.
    file_priority: BTreeMap<usize, i8>,
    /// From the magnet link; a .torrent file keeps its own.
    web_seeds: Vec<String>,
    /// Files to offer once the risky ones, downloaded first, are scanned.
    rest: Option<Vec<usize>>,
    rest_scanned: bool,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct TorrentOptions {
    pub priority: i8,
    pub down_limit: u32,
    pub up_limit: u32,
    pub manual_start: bool,
}

impl Meta {
    fn log(&mut self, text: impl Into<String>) {
        self.log.push(LogLine {
            time: now(),
            text: text.into(),
        });
        if self.log.len() > LOG_LINES {
            self.log.remove(0);
        }
    }
}

/// A magnet link whose file list hasn't been received from peers yet.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Pending {
    magnet: String,
    name: String,
    save_dir: PathBuf,
    paused: bool,
    error: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Saved {
    settings: Settings,
    torrents: HashMap<String, Meta>,
    pending: BTreeMap<String, Pending>,
    /// Feed address to the ids of items already dealt with.
    feeds_seen: HashMap<String, Vec<String>>,
    /// Virus scans, newest first.
    reports: Vec<Report>,
}

#[derive(Default)]
struct Live {
    /// The run that already got its file priorities and web seeds: every resume is a new one.
    prepared: Weak<TorrentStateLive>,
    kind: &'static str,
    file_name: String,
    status: &'static str,
    uploaded: u64,
    history: VecDeque<u64>,
}

#[derive(Default)]
struct State {
    saved: Saved,
    live: HashMap<String, Live>,
    lookups: HashMap<String, JoinHandle<()>>,
    ticks: u64,
    /// Once a second, over the last minute: network download, disk writes and hashing.
    down: VecDeque<u64>,
    up: VecDeque<u64>,
    disk: VecDeque<(u64, u64)>,
    hash: VecDeque<(u64, u64)>,
    /// The counters at the last tick, to turn totals into per-second values.
    counters: [u64; 4],
    disk_full: bool,
    restart_needed: bool,
    change: Option<Change>,
    shutdown: Shutdown,
    /// A download finished since shutting down was switched on.
    finished_one: bool,
    feeds: HashMap<String, FeedStatus>,
    scans: Scans,
}

/// Turning the PC off when the downloads are done. Never saved: it's for this time only.
#[derive(Serialize, Clone, Copy, Default, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Shutdown {
    #[default]
    Off,
    Armed,
    /// The PC is counting down.
    Counting,
}

#[derive(Serialize, Clone, Default)]
pub struct FeedStatus {
    checked: u64,
    items: usize,
    error: Option<String>,
}

/// What the window side has to act on.
pub enum Event {
    Finished(String),
    Added(String),
    Failed(String),
    /// Virus scans, by torrent or folder name: a virus, something odd, or risky files that are clean.
    Threat(String),
    Suspicious(String),
    Scanned(String),
    ShutDown,
}

/// Before-and-after speed for the last settings change.
#[derive(Serialize, Clone)]
pub struct Change {
    what: Vec<String>,
    before: u64,
    after: Option<u64>,
    #[serde(skip)]
    tick: u64,
}

/// Seconds the before and after averages cover.
const COMPARE: usize = 30;

fn push<T>(list: &mut VecDeque<T>, value: T) {
    if list.len() == HISTORY {
        list.pop_front();
    }
    list.push_back(value);
}

/// Average of the last `n` seconds.
fn avg(list: &VecDeque<u64>, n: usize) -> u64 {
    let n = n.min(list.len()).max(1);
    list.iter().rev().take(n).sum::<u64>() / n as u64
}

enum Action {
    Pause(String),
    Resume(String),
    Scan(String),
    Tell(Event),
}

/// Which unfinished torrents the queue should pause and which it should start.
/// Each entry is (id, priority, added, running). Highest priority first, then oldest.
fn plan_queue(mut list: Vec<(String, i8, u64, bool)>, max: usize) -> (Vec<String>, Vec<String>) {
    let max = if max == 0 { list.len() } else { max };
    list.sort_by_key(|(_, priority, added, _)| (std::cmp::Reverse(*priority), *added));
    let mut pause = vec![];
    let mut start = vec![];
    for (i, (id, _, _, running)) in list.into_iter().enumerate() {
        match (i < max, running) {
            (true, false) => start.push(id),
            (false, true) => pause.push(id),
            _ => {}
        }
    }
    (pause, start)
}

#[derive(Serialize, Default)]
pub struct Connects {
    attempts: u64,
    successes: u64,
    errors: u64,
}

#[derive(Serialize, Default)]
pub struct PeerCounts {
    live: u32,
    connecting: u32,
    queued: u32,
    dead: u32,
    seen: u32,
    seeds: u32,
    tcp: u32,
    utp: u32,
    /// Blocks taken over from a slower peer.
    steals: u32,
    /// Connections peers opened to us: proof the port is reachable.
    incoming: u32,
    errors: u32,
}

#[derive(Serialize, Default)]
pub struct Diagnostics {
    down: u64,
    down_avg: u64,
    up: u64,
    up_avg: u64,
    downloaded: u64,
    uploaded: u64,
    disk_write: u64,
    /// Share of the last 5 seconds spent writing; above 1 means writes overlap.
    disk_busy: f64,
    disk_errors: u64,
    hash_rate: u64,
    hash_busy: f64,
    hash_fails: u64,
    peers: PeerCounts,
    tcp: Connects,
    utp: Connects,
    dht_nodes: usize,
    port: u16,
    free: Option<u64>,
    active: usize,
    queued: usize,
    disk_full: bool,
    restart_needed: bool,
    change: Option<Change>,
    /// In force now: the schedule can change it.
    down_limit: u32,
    encrypted: u64,
    nat_pmp: u16,
    feeds: HashMap<String, FeedStatus>,
    /// The same counts for the selected torrent.
    torrent: Option<PeerCounts>,
    torrent_avg: u64,
}

fn count_peers(t: &ManagedTorrent, into: &mut PeerCounts) {
    let Some(live) = t.live() else { return };
    let s = t.stats();
    if let Some(l) = &s.live {
        let p = &l.snapshot.peer_stats;
        into.live += p.live;
        into.connecting += p.connecting;
        into.queued += p.queued;
        into.dead += p.dead;
        into.seen += p.seen;
        into.seeds += p.live_seeders;
        into.tcp += p.live_tcp;
        into.utp += p.live_utp;
        into.steals += p.steals;
    }
    for p in live.per_peer_stats_snapshot(Default::default()).peers.values() {
        into.incoming += p.counters.incoming_connections;
        into.errors += p.counters.errors;
    }
}

#[derive(Serialize, Default)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub status: &'static str,
    pub size: u64,
    pub done: u64,
    pub down: u64,
    pub up: u64,
    pub eta: Option<u64>,
    pub seeds: u32,
    pub peers: u32,
    pub label: String,
    pub kind: &'static str,
    pub added: u64,
    pub error: Option<String>,
    /// Download speed over the last 10 seconds.
    pub avg: u64,
    pub priority: i8,
}

#[derive(Serialize)]
pub struct Snapshot {
    pub rows: Vec<Row>,
    pub down: u64,
    pub down_avg: u64,
    pub up: u64,
    pub disk_full: bool,
    pub restart_needed: bool,
    pub peers: u32,
    pub dht: bool,
    pub free: Option<u64>,
    pub save_dir: PathBuf,
    pub shutdown: Shutdown,
    /// The scheduled limits are on right now.
    pub scheduled: bool,
    /// A virus or the rest of a checked torrent: the user has to decide.
    pub ask: Option<Ask>,
    pub scanning: bool,
    /// Found files the user hasn't decided about.
    pub found: usize,
}

#[derive(Serialize)]
pub struct FileRow {
    index: usize,
    name: String,
    size: u64,
    done: u64,
    included: bool,
    priority: i8,
    /// Can be watched while it downloads.
    media: bool,
}

/// Times are in seconds from now.
#[derive(Serialize, Default)]
pub struct TrackerRow {
    url: String,
    peers: Option<usize>,
    error: Option<String>,
    ago: Option<u64>,
    next: Option<u64>,
}

#[derive(Serialize)]
pub struct WebSeedRow {
    url: String,
    bytes: u64,
    error: Option<String>,
    stopped: bool,
}

#[derive(Serialize)]
pub struct PeerRow {
    addr: String,
    client: Option<String>,
    kind: String,
    down: u64,
    up: u64,
}

#[derive(Serialize, Default)]
pub struct Details {
    file_name: String,
    folder: PathBuf,
    uploaded: u64,
    files: Vec<FileRow>,
    peers: Vec<PeerRow>,
    trackers: Vec<TrackerRow>,
    web_seeds: Vec<WebSeedRow>,
    log: Vec<LogLine>,
    history: Vec<u64>,
}

pub struct Engine {
    session: Arc<Session>,
    /// The session's own output folder. Only used to work out a torrent's sub-folder.
    root: PathBuf,
    state_file: PathBuf,
    state: Mutex<State>,
    events: OnceLock<Box<dyn Fn(Event) + Send + Sync>>,
    player: tokio::sync::OnceCell<Url>,
    scan_stop: AtomicBool,
    looked: Mutex<Option<Looked>>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn bps(v: u32) -> Option<NonZeroU32> {
    NonZeroU32::new(v).map(|v| v.max(NonZeroU32::new(MIN_LIMIT).unwrap()))
}

/// Whether the scheduled limits count at this time. The same time twice is the whole day.
fn scheduled(s: &Settings, time: u16) -> bool {
    let (from, to) = (s.schedule_from, s.schedule_to);
    s.schedule
        && if from < to {
            (from..to).contains(&time)
        } else {
            time >= from || time < to
        }
}

fn limits(s: &Settings, time: u16) -> LimitsConfig {
    let (down, up) = if scheduled(s, time) {
        (s.schedule_down, s.schedule_up)
    } else {
        (s.down_limit, s.up_limit)
    };
    LimitsConfig {
        upload_bps: bps(up),
        download_bps: bps(down),
    }
}

/// Labels become folder names here, so nothing in them may lead out of `save_dir`.
fn label_folder(label: &str) -> Option<String> {
    let clean = label.trim_matches([' ', '.']);
    (!clean.is_empty()).then(|| librqbit_core::torrent_metainfo::safe_name(clean))
}

/// The engine's state plus what only this app knows: a stopped seed or a queued download.
fn status(stats: &librqbit::TorrentStats, meta: Option<&Meta>) -> &'static str {
    let paused = matches!(stats.state, TorrentStatsState::Paused);
    match meta {
        Some(m) if paused && stats.finished && m.seeding_stopped => "stopped",
        Some(m) if paused && !stats.finished && m.queued => "queued",
        _ => status_of(stats.state, stats.finished),
    }
}

fn kind_of(file: &str) -> &'static str {
    let ext = file.rsplit_once('.').map_or("", |(_, e)| e).to_lowercase();
    match ext.as_str() {
        "iso" | "img" | "dmg" | "vhd" | "vhdx" => "ISO",
        "mkv" | "mp4" | "avi" | "mov" | "webm" | "wmv" | "m4v" | "ts" => "Video",
        "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" => "Audio",
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" | "zst" => "Archive",
        "exe" | "msi" | "msix" | "deb" | "rpm" | "appimage" | "apk" => "Installer",
        "pdf" | "epub" | "txt" | "doc" | "docx" | "mobi" => "Document",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "svg" => "Images",
        _ => "Files",
    }
}

fn status_of(state: TorrentStatsState, finished: bool) -> &'static str {
    match (state, finished) {
        (TorrentStatsState::Initializing { .. }, _) => "checking",
        (TorrentStatsState::Live, false) => "downloading",
        (TorrentStatsState::Live, true) => "seeding",
        (TorrentStatsState::Paused, false) => "paused",
        (TorrentStatsState::Paused, true) => "completed",
        (TorrentStatsState::Error, _) => "error",
    }
}

fn is_magnet(source: &str) -> bool {
    source
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("magnet:"))
        || (source.len() == 40 && source.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Free bytes on the drive that holds `path`, which may not exist yet.
fn free_space(path: &Path) -> Option<u64> {
    platform::free_space(path.ancestors().find(|p| p.is_dir())?)
}

fn load_state(file: &Path) -> Result<Saved> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).or_else(|_| {
            // Keep the unreadable file so nothing is lost for good; start clean.
            std::fs::rename(file, file.with_extension("broken.json"))?;
            Ok(Saved::default())
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Saved::default()),
        Err(e) => Err(e).with_context(|| format!("can't read {}", file.display())),
    }
}

impl Engine {
    pub async fn start(data_dir: PathBuf, default_save_dir: PathBuf) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&data_dir)?;
        let state_file = data_dir.join("state.json");
        let mut saved = load_state(&state_file)?;
        if saved.settings.save_dir.as_os_str().is_empty() {
            saved.settings.save_dir = default_save_dir;
        }
        if let Err(e) = keep_stopped(&data_dir, &saved) {
            eprintln!("can't mark stopped torrents: {e:#}");
        }
        // Tests stay on this PC: no DHT and no router changes.
        let session = open_session(&data_dir, &saved.settings, !cfg!(test)).await?;
        let engine = Arc::new(Self {
            session,
            root: data_dir,
            state_file,
            state: Mutex::new(State {
                saved,
                ..Default::default()
            }),
            events: OnceLock::new(),
            player: Default::default(),
            scan_stop: AtomicBool::new(false),
            looked: Mutex::new(None),
        });
        let waiting: Vec<String> = engine
            .lock()
            .saved
            .pending
            .iter()
            .filter(|(_, p)| !p.paused && p.error.is_none())
            .map(|(id, _)| id.clone())
            .collect();
        for id in waiting {
            engine.look_up(id, false);
        }
        let weak = Arc::downgrade(&engine);
        tokio::spawn(async move {
            while let Some(engine) = weak.upgrade() {
                for action in engine.tick() {
                    let result = match &action {
                        Action::Pause(id) => engine.pause_now(id).await,
                        Action::Resume(id) => engine.resume_now(id).await,
                        Action::Scan(id) => engine.scan(vec![id.clone()]),
                        Action::Tell(_) => Ok(()),
                    };
                    if let Action::Tell(event) = action {
                        engine.tell(event);
                    }
                    if let Err(e) = result {
                        eprintln!("queue: {e:#}");
                    }
                }
                drop(engine);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        let settings = engine.settings();
        if !cfg!(test)
            && settings.upnp
            && let Some(addr) = engine.session.listen_addr()
        {
            tokio::spawn(crate::natpmp::keep_open(addr.port()));
        }
        if !cfg!(test) {
            tokio::spawn(automate(Arc::downgrade(&engine)));
        }
        Ok(engine)
    }

    /// Who hears about finished downloads and the like. Only the first call counts.
    pub fn on_event(&self, f: impl Fn(Event) + Send + Sync + 'static) {
        let _ = self.events.set(Box::new(f));
    }

    fn tell(&self, event: Event) {
        if let Some(f) = self.events.get() {
            f(event);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, state: &State) {
        let write = || -> Result<()> {
            let tmp = self.state_file.with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(&state.saved)?)?;
            std::fs::rename(&tmp, &self.state_file)?;
            Ok(())
        };
        if let Err(e) = write() {
            eprintln!("can't save state: {e:#}");
        }
    }

    pub async fn stop(&self) {
        self.stop_scan();
        {
            let mut state = self.lock();
            for (_, task) in state.lookups.drain() {
                task.abort();
            }
        }
        let _ = self.tick();
        self.save(&self.lock());
        self.session.stop().await;
    }

    /// Once a second: speed history, upload totals, log lines for status changes, and the
    /// queue, seeding goals and disk space. Returns what to pause and start.
    fn tick(&self) -> Vec<Action> {
        let mut guard = self.lock();
        let state = &mut *guard;
        let settings = state.saved.settings.clone();
        let mut changed = false;
        let mut actions = vec![];
        let mut queue = vec![];
        let mut busy = false;
        let want = limits(&settings, time_of_day());
        let have = &self.session.ratelimits;
        if have.get_download_bps() != want.download_bps {
            have.set_download_bps(want.download_bps);
        }
        if have.get_upload_bps() != want.upload_bps {
            have.set_upload_bps(want.upload_bps);
        }
        let (mut down, mut up) = (0, 0);
        let torrents: Vec<_> = self
            .session
            .with_torrents(|all| all.map(|(_, t)| t.clone()).collect());
        for t in &torrents {
            let id = t.info_hash().as_string();
            let stats = t.stats();
            let meta = state.saved.torrents.entry(id.clone()).or_default();
            let status = status(&stats, Some(meta));
            let live = state.live.entry(id.clone()).or_insert_with(|| describe(t));

            if stats.live.is_some() {
                let new = stats.uploaded_bytes.checked_sub(live.uploaded);
                meta.uploaded += new.unwrap_or(stats.uploaded_bytes);
            }
            live.uploaded = stats.uploaded_bytes;

            let (speed, up_speed) = stats.live.as_ref().map_or((0, 0), |l| {
                (l.download_speed.as_bytes(), l.upload_speed.as_bytes())
            });
            let speed = if stats.finished { 0 } else { speed };
            push(&mut live.history, speed);
            down += speed;
            up += up_speed;

            if let Some(l) = t.live() {
                // Rebuilt on every resume, so checked each second. Set only on a change:
                // a new limiter starts with a fresh allowance.
                let r = l.ratelimits();
                if r.get_download_bps() != bps(meta.down_limit) {
                    r.set_download_bps(bps(meta.down_limit));
                }
                if r.get_upload_bps() != bps(meta.up_limit) {
                    r.set_upload_bps(bps(meta.up_limit));
                }
                if !live.prepared.ptr_eq(&Arc::downgrade(&l)) {
                    live.prepared = Arc::downgrade(&l);
                    if !meta.file_priority.is_empty() {
                        l.set_file_priorities(|i| meta.file_priority.get(&i).copied().unwrap_or(0));
                    }
                    if !stats.finished {
                        l.start_web_seeds(web_seeds(t, meta));
                    }
                }
            }

            if stats.finished && !meta.finished && status != "checking" {
                meta.finished = true;
                meta.log("Download finished");
                state.finished_one = true;
                actions.push(Action::Tell(Event::Finished(live.file_name.clone())));
                if meta.rest.is_some() {
                    actions.push(Action::Pause(id.clone())); // not shared before it's scanned
                }
                if settings.scan_finished || meta.rest.is_some() {
                    actions.push(Action::Scan(id.clone()));
                    busy = true;
                }
                changed = true;
            }
            if status == "seeding" {
                meta.seeded_secs += 1;
                let ratio = settings.seed_ratio > 0.0
                    && meta.uploaded as f64 >= settings.seed_ratio * stats.total_bytes as f64;
                let time =
                    settings.seed_minutes > 0 && meta.seeded_secs >= settings.seed_minutes * 60;
                if ratio || time {
                    meta.seeding_stopped = true;
                    meta.log("Seeding goal reached");
                    actions.push(Action::Pause(id.clone()));
                    changed = true;
                }
            }
            let running = status == "downloading";
            busy |= running || matches!(status, "queued" | "checking");
            if running || status == "queued" {
                queue.push((id.clone(), meta.priority, meta.added, running));
            }
            if live.status != status {
                // Coming back paused after a restart isn't news.
                let restored = matches!(live.status, "" | "checking")
                    && matches!(status, "paused" | "completed" | "stopped" | "queued");
                if (!live.status.is_empty() || status == "error") && !restored {
                    meta.log(match status {
                        "checking" => "Checking files".into(),
                        "downloading" => "Downloading".into(),
                        "seeding" => "Seeding".into(),
                        "stopped" => "Seeding stopped".into(),
                        "queued" => "Queued".into(),
                        "error" => format!("Error: {}", stats.error.as_deref().unwrap_or("?")),
                        _ => "Paused".to_string(),
                    });
                    changed = true;
                }
                live.status = status;
            }
        }

        // Pause every download, not just queue them, when the drive is nearly full.
        if state.ticks.is_multiple_of(5) {
            let low = free_space(&settings.save_dir)
                .is_some_and(|free| free < settings.min_free_mb * 1024 * 1024);
            state.disk_full = low && settings.min_free_mb > 0;
        }
        if state.disk_full {
            for (id, ..) in queue.iter().filter(|q| q.3) {
                if let Some(m) = state.saved.torrents.get_mut(id) {
                    m.log("Paused: the disk is almost full");
                }
                actions.push(Action::Pause(id.clone()));
                changed = true;
            }
        } else if state.ticks.is_multiple_of(2) {
            let (pause, start) = plan_queue(queue, settings.max_downloads);
            for (id, queued) in pause.iter().map(|id| (id, true)).chain(start.iter().map(|id| (id, false))) {
                if let Some(m) = state.saved.torrents.get_mut(id) {
                    m.queued = queued;
                }
                actions.push(if queued {
                    Action::Pause(id.clone())
                } else {
                    Action::Resume(id.clone())
                });
                changed = true;
            }
        }

        busy |= state.scans.working;
        busy |= state.saved.pending.values().any(|p| !p.paused && p.error.is_none());
        if state.shutdown == Shutdown::Armed && state.finished_one && !busy && !state.disk_full {
            state.shutdown = Shutdown::Counting;
            actions.push(Action::Tell(Event::ShutDown));
        }

        let now = [
            crate::disk::WRITTEN.load(Relaxed),
            crate::disk::WRITE_NANOS.load(Relaxed),
            tuning::HASH_BYTES.load(Relaxed),
            tuning::HASH_NANOS.load(Relaxed),
        ];
        let d: Vec<u64> = (0..4).map(|i| now[i].saturating_sub(state.counters[i])).collect();
        state.counters = now;
        push(&mut state.disk, (d[0], d[1]));
        push(&mut state.hash, (d[2], d[3]));
        push(&mut state.down, down);
        push(&mut state.up, up);

        state.ticks += 1;
        if let Some(c) = &mut state.change
            && c.after.is_none()
            && state.ticks >= c.tick + COMPARE as u64
        {
            c.after = Some(avg(&state.down, COMPARE));
        }
        if changed || state.ticks.is_multiple_of(30) {
            self.save(state);
        }
        actions
    }

    pub fn snapshot(&self) -> Snapshot {
        let state = self.lock();
        let mut rows: Vec<Row> = self.session.with_torrents(|torrents| {
            torrents
                .map(|(_, t)| {
                    let id = t.info_hash().as_string();
                    let stats = t.stats();
                    let meta = state.saved.torrents.get(&id);
                    let status = status(&stats, meta);
                    let live = state.live.get(&id);
                    let mut row = Row {
                        name: t.name().unwrap_or_else(|| id.clone()),
                        status,
                        size: stats.total_bytes,
                        done: stats.progress_bytes,
                        label: meta.map(|m| m.label.clone()).unwrap_or_default(),
                        added: meta.map_or(0, |m| m.added),
                        kind: live.map_or("Files", |l| l.kind),
                        avg: live.map_or(0, |l| avg(&l.history, 10)),
                        priority: meta.map_or(0, |m| m.priority),
                        error: stats.error,
                        id,
                        ..Default::default()
                    };
                    if let Some(live) = &stats.live {
                        let peers = &live.snapshot.peer_stats;
                        row.up = live.upload_speed.as_bytes();
                        row.seeds = peers.live_seeders;
                        row.peers = peers.live.saturating_sub(peers.live_seeders);
                        if !stats.finished {
                            row.down = live.download_speed.as_bytes();
                            // The 10-second average: the instant speed jumps too much for a time.
                            row.eta = (row.size - row.done.min(row.size)).checked_div(row.avg);
                        }
                    }
                    row
                })
                .collect()
        });
        let waiting = state
            .saved
            .pending
            .iter()
            .filter(|(id, _)| self.get(id).is_err());
        rows.extend(waiting.map(|(id, p)| {
            let meta = state.saved.torrents.get(id);
            Row {
                id: id.clone(),
                name: p.name.clone(),
                status: match p {
                    _ if p.error.is_some() => "error",
                    _ if p.paused => "paused",
                    _ => "metadata",
                },
                label: meta.map(|m| m.label.clone()).unwrap_or_default(),
                added: meta.map_or(0, |m| m.added),
                kind: "Magnet",
                error: p.error.clone(),
                ..Default::default()
            }
        }));
        let total = self.session.stats_snapshot();
        Snapshot {
            down: rows.iter().map(|r| r.down).sum(),
            down_avg: avg(&state.down, 10),
            up: rows.iter().map(|r| r.up).sum(),
            disk_full: state.disk_full,
            restart_needed: state.restart_needed,
            peers: total.peers.live,
            dht: self.session.get_dht().is_some_and(|d| {
                let s = d.stats();
                s.routing_table_size + s.routing_table_size_v6 > 0
            }),
            free: free_space(&state.saved.settings.save_dir),
            save_dir: state.saved.settings.save_dir.clone(),
            shutdown: state.shutdown,
            scheduled: scheduled(&state.saved.settings, time_of_day()),
            ask: self.ask(&state),
            scanning: state.scans.working,
            found: state.saved.reports.iter().flat_map(|r| &r.findings).filter(|f| !f.kept).count(),
            rows,
        }
    }

    pub fn details(&self, id: &str) -> Result<Details> {
        let state = self.lock();
        let meta = state.saved.torrents.get(id).cloned().unwrap_or_default();
        let mut d = Details {
            uploaded: meta.uploaded,
            log: meta.log.clone(),
            ..Default::default()
        };
        if let Some(p) = state.saved.pending.get(id) {
            d.file_name = p.magnet.clone();
            d.folder = p.save_dir.clone();
            d.trackers = Magnet::parse(&p.magnet)
                .map(|m| m.trackers)
                .unwrap_or_default()
                .into_iter()
                .map(|url| TrackerRow { url, ..Default::default() })
                .collect();
            return Ok(d);
        }
        if let Some(live) = state.live.get(id) {
            d.file_name = live.file_name.clone();
            d.history = live.history.iter().copied().collect();
        }
        drop(state);

        let t = self.get(id)?;
        let progress = t.stats().file_progress;
        let only = t.only_files();
        d.folder = t.output_folder().to_owned();
        d.files = t.with_metadata(|m| {
            m.file_infos
                .iter()
                .enumerate()
                .filter(|(_, f)| !f.attrs.padding)
                .map(|(i, f)| FileRow {
                    index: i,
                    name: f.relative_filename.to_string_lossy().into_owned(),
                    size: f.len,
                    done: progress.get(i).copied().unwrap_or(0),
                    included: only.as_ref().is_none_or(|o| o.contains(&i)),
                    priority: meta.file_priority.get(&i).copied().unwrap_or(0),
                    media: is_media(&f.relative_filename),
                })
                .collect()
        })?;
        let status = librqbit::tracker_status::of(t.info_hash());
        d.trackers = t
            .shared()
            .trackers
            .iter()
            .map(|url| {
                let s = status.get(url);
                TrackerRow {
                    url: url.to_string(),
                    peers: s.and_then(|s| s.result.as_ref().ok().copied()),
                    error: s.and_then(|s| s.result.as_ref().err().cloned()),
                    ago: s.map(|s| s.at.elapsed().as_secs()),
                    next: s.and_then(|s| s.next).map(|n| n.saturating_duration_since(Instant::now()).as_secs()),
                }
            })
            .collect();
        d.trackers.sort_by(|a, b| a.url.cmp(&b.url));
        if let Some(live) = t.live() {
            let row = |s: &Arc<librqbit::WebSeed>| WebSeedRow {
                url: s.url.to_string(),
                bytes: s.bytes.load(Relaxed),
                error: s.error(),
                stopped: s.stopped.load(Relaxed),
            };
            d.web_seeds = live.web_seeds().iter().map(row).collect();
            d.peers = live
                .per_peer_stats_snapshot(Default::default())
                .peers
                .into_iter()
                .map(|(addr, p)| PeerRow {
                    addr,
                    client: p.client_name,
                    kind: p.conn_kind.map(|k| k.to_string()).unwrap_or_default(),
                    down: p.counters.fetched_bytes,
                    up: p.counters.uploaded_bytes,
                })
                .collect();
        }
        Ok(d)
    }

    pub fn get(&self, id: &str) -> Result<Arc<ManagedTorrent>> {
        self.session
            .get(TorrentIdOrHash::parse(id)?)
            .context("torrent not found")
    }

    fn folder_for(&self, mut save_dir: PathBuf, label: &str) -> Result<PathBuf> {
        if !save_dir.is_absolute() {
            bail!("choose a folder to save to");
        }
        let settings = &self.lock().saved.settings;
        // Only from the usual folder: one the user picked for this torrent is final.
        if settings.label_folders
            && save_dir == settings.save_dir
            && let Some(folder) = label_folder(label)
        {
            save_dir.push(folder);
        }
        Ok(save_dir)
    }

    /// `source` is a magnet link, an info hash, an http(s) link or a path to a .torrent file.
    pub async fn add(
        self: &Arc<Self>,
        source: &str,
        save_dir: PathBuf,
        label: String,
        use_existing: bool,
    ) -> Result<String> {
        let source = source.trim();
        let save_dir = self.folder_for(save_dir, &label)?;
        if !is_magnet(source) {
            let torrent = if source.starts_with("http://") || source.starts_with("https://") {
                AddTorrent::from_url(source)
            } else {
                AddTorrent::from_local_filename(source)?
            };
            return self
                .start_torrent(torrent, &save_dir, Some(label), use_existing, None)
                .await;
        }

        let magnet = Magnet::parse(source).context("this isn't a valid magnet link")?;
        let hash = magnet
            .as_id20()
            .context("this magnet link has no BitTorrent v1 hash")?;
        let id = hash.as_string();
        {
            let mut state = self.lock();
            if state.saved.pending.contains_key(&id) || self.get(&id).is_ok() {
                bail!("this torrent is already in your list");
            }
            let pending = Pending {
                magnet: source.to_owned(),
                name: magnet.name.unwrap_or_else(|| id.clone()),
                save_dir,
                ..Default::default()
            };
            state.saved.pending.insert(id.clone(), pending);
            let mut meta = Meta {
                label,
                added: now(),
                web_seeds: magnet_web_seeds(source),
                ..Default::default()
            };
            meta.log("Added. Looking for peers");
            state.saved.torrents.insert(id.clone(), meta);
            self.save(&state);
        }
        self.look_up(id.clone(), use_existing);
        Ok(id)
    }

    /// Fetch a magnet's file list from peers in the background, then start it.
    fn look_up(self: &Arc<Self>, id: String, use_existing: bool) {
        let mut state = self.lock();
        let Some(p) = state.saved.pending.get_mut(&id) else {
            return;
        };
        p.paused = false;
        p.error = None;
        let (magnet, save_dir) = (p.magnet.clone(), p.save_dir.clone());
        let engine = self.clone();
        let key = id.clone();
        let task = tokio::spawn(async move {
            let result = engine
                .start_torrent(AddTorrent::from_url(magnet), &save_dir, None, use_existing, None)
                .await;
            let mut state = engine.lock();
            match result {
                Ok(_) => {
                    state.saved.pending.remove(&key);
                }
                Err(e) => {
                    let text = format!("{e:#}");
                    if let Some(p) = state.saved.pending.get_mut(&key) {
                        p.error = Some(text.clone());
                    }
                    if let Some(m) = state.saved.torrents.get_mut(&key) {
                        m.log(format!("Error: {text}"));
                    }
                }
            }
            engine.save(&state);
        });
        if let Some(old) = state.lookups.insert(id, task) {
            old.abort();
        }
    }

    async fn start_torrent(
        &self,
        torrent: AddTorrent<'_>,
        save_dir: &Path,
        label: Option<String>,
        use_existing: bool,
        pick: Option<Pick>,
    ) -> Result<String> {
        // List first: the final folder and any file clash depend on what's inside.
        let list = AddTorrentOptions {
            list_only: true,
            ..Default::default()
        };
        let AddTorrentResponse::ListOnly(info) =
            self.session.add_torrent(torrent, Some(list)).await?
        else {
            bail!("unexpected engine response");
        };
        let id = info.info_hash.as_string();
        if self.get(&id).is_ok() {
            bail!("this torrent is already in your list");
        }
        let folder = save_dir.join(info.output_folder.strip_prefix(&self.root)?);
        if !use_existing
            && info
                .info
                .iter_file_details()
                .any(|f| folder.join(f.filename.to_pathbuf()).exists())
        {
            bail!(EXISTS);
        }
        let (peer_limit, add_paused, only, peers) = {
            let mut state = self.lock();
            let meta = state.saved.torrents.entry(id.clone()).or_default();
            if let Some(label) = label {
                *meta = Meta {
                    label,
                    added: now(),
                    ..Default::default()
                };
                meta.log("Added");
            }
            let (only, mut peers) = (info.only_files, info.seen_peers);
            let only = match pick {
                Some(p) => {
                    (meta.rest, meta.web_seeds) = (p.rest, p.web_seeds);
                    peers.extend(p.peers);
                    Some(p.files)
                }
                None => only,
            };
            let s = &state.saved.settings;
            (s.peer_limit, s.add_paused, only, peers)
        };
        let options = AddTorrentOptions {
            // Safe: clashes were refused above, or the user agreed to check and reuse them.
            overwrite: true,
            output_folder: Some(
                folder
                    .to_str()
                    .context("unsupported folder name")?
                    .to_owned(),
            ),
            only_files: only,
            initial_peers: Some(peers),
            peer_limit: Some(peer_limit),
            paused: add_paused,
            ..Default::default()
        };
        let added = self
            .session
            .add_torrent(AddTorrent::from_bytes(info.torrent_bytes), Some(options))
            .await;
        if added.is_err() {
            let mut state = self.lock();
            if !state.saved.pending.contains_key(&id) {
                state.saved.torrents.remove(&id);
            }
        }
        added?;
        self.save(&self.lock());
        Ok(id)
    }

    pub async fn resume(self: &Arc<Self>, id: &str) -> Result<()> {
        let pending = self.lock().saved.pending.get(id).cloned();
        if let Some(p) = pending {
            if p.paused || p.error.is_some() {
                self.look_up(id.to_owned(), p.error.as_deref() == Some(EXISTS));
            }
            return Ok(());
        }
        {
            let mut state = self.lock();
            if let Some(m) = state.saved.torrents.get_mut(id) {
                m.queued = false;
                if std::mem::take(&mut m.seeding_stopped) {
                    m.log("Seeding resumed");
                }
                self.save(&state);
            }
        }
        self.resume_now(id).await
    }

    async fn resume_now(&self, id: &str) -> Result<()> {
        let t = self.get(id)?;
        match t.stats().state {
            TorrentStatsState::Paused | TorrentStatsState::Error => self.session.unpause(&t).await,
            _ => Ok(()),
        }
    }

    pub async fn pause(&self, id: &str) -> Result<()> {
        {
            let mut state = self.lock();
            if let Some(p) = state.saved.pending.get_mut(id) {
                p.paused = true;
                if let Some(task) = state.lookups.remove(id) {
                    task.abort();
                }
                self.save(&state);
                return Ok(());
            }
            // Saved before the engine pauses, so a crash in between still keeps it stopped.
            let finished = self.get(id).is_ok_and(|t| t.stats().finished);
            if let Some(m) = state.saved.torrents.get_mut(id) {
                m.queued = false;
                m.seeding_stopped = finished;
                self.save(&state);
            }
        }
        self.pause_now(id).await
    }

    async fn pause_now(&self, id: &str) -> Result<()> {
        let t = self.get(id)?;
        if t.is_paused() {
            Ok(())
        } else {
            self.session.pause(&t).await
        }
    }

    pub async fn remove(&self, id: &str, delete_files: bool) -> Result<()> {
        let was_pending = {
            let mut state = self.lock();
            if let Some(task) = state.lookups.remove(id) {
                task.abort();
            }
            state.saved.pending.remove(id).is_some()
        };
        let result = match self.get(id) {
            Ok(_) => {
                self.session
                    .delete(TorrentIdOrHash::parse(id)?, delete_files)
                    .await
            }
            Err(_) if was_pending => Ok(()),
            Err(e) => Err(e),
        };
        let mut state = self.lock();
        if self.get(id).is_err() {
            state.saved.torrents.remove(id);
            state.live.remove(id);
            if let Ok(hash) = id.parse() {
                librqbit::tracker_status::forget(hash);
            }
        }
        self.save(&state);
        result
    }

    pub fn set_label(&self, id: &str, label: String) {
        let mut state = self.lock();
        if let Some(m) = state.saved.torrents.get_mut(id) {
            m.label = label;
            self.save(&state);
        }
    }

    pub async fn select_files(&self, id: &str, files: Vec<usize>) -> Result<()> {
        if files.is_empty() {
            bail!("keep at least one file selected");
        }
        let t = self.get(id)?;
        self.session
            .update_only_files(&t, &files.into_iter().collect())
            .await
    }

    /// -1 low, 0 normal, 1 high. Takes effect on the next piece.
    pub fn set_file_priority(&self, id: &str, file: usize, priority: i8) -> Result<()> {
        let t = self.get(id)?;
        let mut state = self.lock();
        let m = state.saved.torrents.get_mut(id).context("torrent not found")?;
        match priority.clamp(-1, 1) {
            0 => m.file_priority.remove(&file),
            p => m.file_priority.insert(file, p),
        };
        if let Some(live) = t.live() {
            live.set_file_priorities(|i| m.file_priority.get(&i).copied().unwrap_or(0));
        }
        self.save(&state);
        Ok(())
    }

    /// What to open to watch or listen to a file: the file itself once it's complete, else a
    /// playlist that points the user's player at our own small server.
    pub async fn watch(self: &Arc<Self>, id: &str, file: usize) -> Result<PathBuf> {
        let t = self.get(id)?;
        let (name, len) = t.with_metadata(|m| {
            let f = m.file_infos.get(file);
            f.map(|f| (f.relative_filename.clone(), f.len))
        })?
        .context("file not found")?;
        if !is_media(&name) {
            bail!("this isn't a video or a song");
        }
        let stats = t.stats();
        if stats.file_progress.get(file) == Some(&len) {
            return Ok(t.output_folder().join(name));
        }
        if t.is_paused() {
            bail!("resume the download first");
        }
        if t.only_files().is_some_and(|only| !only.contains(&file)) {
            bail!("this file isn't selected for download");
        }
        let base = self.player.get_or_try_init(|| crate::watch::start(self)).await?;
        let title = name.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut url = base.clone();
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("bad address"))?
            .extend([id, &file.to_string(), &title]);
        let list = self.root.join("watch.m3u8");
        std::fs::write(&list, format!("#EXTM3U\n#EXTINF:-1,{title}\n{url}\n"))?;
        Ok(list)
    }

    /// Returns true when the PC was already counting down and has to be told to stop.
    pub fn set_shutdown(&self, on: bool) -> bool {
        let mut state = self.lock();
        let counting = state.shutdown == Shutdown::Counting;
        if on != (state.shutdown != Shutdown::Off) {
            state.shutdown = if on { Shutdown::Armed } else { Shutdown::Off };
            state.finished_one = false;
        }
        counting && !on
    }

    /// The version on the download page, if it's newer than this one.
    pub async fn newer_version(&self) -> Result<Option<String>> {
        let get = self
            .session
            .http_client()
            .get(LATEST)
            .header("User-Agent", "Torrent-Enchanted")
            .send();
        let r = tokio::time::timeout(Duration::from_secs(20), get).await??;
        if r.status().as_u16() == 404 {
            return Ok(None); // nothing released yet
        }
        let release: serde_json::Value = serde_json::from_slice(&r.error_for_status()?.bytes().await?)?;
        let tag = release["tag_name"].as_str().unwrap_or_default();
        Ok(is_newer(tag, env!("CARGO_PKG_VERSION")).then(|| tag.trim_start_matches('v').to_owned()))
    }

    /// Add the torrent files waiting in the watched folder. `tried` keeps one that can't be
    /// added or renamed from being tried over and over.
    async fn check_folder(self: &Arc<Self>, tried: &mut HashMap<PathBuf, SystemTime>) {
        let s = self.settings();
        if s.watch_dir.is_empty() {
            return;
        }
        // Off the async threads: the folder may be on a sleeping or network drive.
        let found = tokio::task::spawn_blocking(move || {
            let files = std::fs::read_dir(&s.watch_dir).into_iter().flatten().flatten();
            files
                .filter_map(|f| Some((f.path(), f.metadata().ok()?.modified().ok()?)))
                .filter(|(p, _)| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent")))
                // Still being written.
                .filter(|(_, t)| t.elapsed().is_ok_and(|age| age > Duration::from_secs(2)))
                .collect::<Vec<_>>()
        });
        for (path, time) in found.await.unwrap_or_default() {
            if tried.insert(path.clone(), time) == Some(time) {
                continue;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let Some(source) = path.to_str() else { continue };
            match self.add(source, usual_folder(self), String::new(), false).await {
                Ok(_) => self.tell(Event::Added(name)),
                Err(e) if e.to_string().contains("already in your list") => {}
                Err(e) => {
                    self.tell(Event::Failed(format!("{name}: {e:#}")));
                    continue;
                }
            }
            let _ = std::fs::rename(&path, path.with_extension("torrent.added"));
        }
    }

    /// New items that fit a feed's words are added. What a feed holds when it's first read
    /// counts as old, so adding a feed doesn't start a hundred downloads.
    async fn check_feed(self: &Arc<Self>, f: &Feed) {
        let result = feed::fetch(self.session.http_client(), &f.url).await;
        let mut status = FeedStatus {
            checked: now(),
            ..Default::default()
        };
        match result {
            Err(e) => status.error = Some(format!("{e:#}")),
            Ok(items) => {
                status.items = items.len();
                let known = self.lock().saved.feeds_seen.get(&f.url).cloned();
                let first = known.is_none();
                let mut seen = known.unwrap_or_default();
                for item in &items {
                    if seen.contains(&item.id) {
                        continue;
                    }
                    if !first && feed::wanted(&f.words, &item.title) {
                        match self.add(&item.link, usual_folder(self), f.label.clone(), false).await {
                            Ok(_) => self.tell(Event::Added(item.title.clone())),
                            Err(e) if e.to_string().contains("already in your list") => {}
                            Err(e) => {
                                let text = format!("{}: {e:#}", item.title);
                                status.error = Some(text.clone());
                                if e.to_string() != EXISTS {
                                    continue; // maybe the site is down: again next time
                                }
                                self.tell(Event::Failed(text));
                            }
                        }
                    }
                    seen.push(item.id.clone());
                }
                let extra = seen.len().saturating_sub(1000.max(items.len() * 2));
                seen.drain(..extra);
                let mut state = self.lock();
                state.saved.feeds_seen.insert(f.url.clone(), seen);
                self.save(&state);
            }
        }
        self.lock().feeds.insert(f.url.clone(), status);
    }

    pub fn magnet(&self, id: &str) -> Result<String> {
        if let Some(p) = self.lock().saved.pending.get(id) {
            return Ok(p.magnet.clone());
        }
        let t = self.get(id)?;
        let trackers = t.shared().trackers.iter().map(|u| u.to_string()).collect();
        let mut magnet = Magnet::from_id20(t.info_hash(), trackers, None);
        magnet.name = t.name();
        Ok(magnet.to_string())
    }

    /// What to show in Explorer: the file itself, or the folder of a multi-file torrent.
    pub fn location(&self, id: &str) -> Result<PathBuf> {
        if let Some(p) = self.lock().saved.pending.get(id) {
            return Ok(p.save_dir.clone());
        }
        let t = self.get(id)?;
        let folder = t.output_folder().to_owned();
        let single = t.with_metadata(|m| {
            (m.file_infos.len() == 1).then(|| m.file_infos[0].relative_filename.clone())
        })?;
        Ok(match single.map(|f| folder.join(f)) {
            Some(file) if file.exists() => file,
            _ => folder,
        })
    }

    pub fn settings(&self) -> Settings {
        self.lock().saved.settings.clone()
    }

    pub fn set_settings(&self, mut new: Settings) -> Result<()> {
        if !new.save_dir.is_absolute() {
            bail!("choose a folder to save to");
        }
        new.clamp();
        apply_now(&new);
        let mut state = self.lock();
        let old = std::mem::replace(&mut state.saved.settings, new.clone());
        state.restart_needed |= new.needs_restart(&old);
        let kept = |url: &String| new.feeds.iter().any(|f| f.url == *url);
        state.saved.feeds_seen.retain(|url, _| kept(url));
        state.feeds.retain(|url, _| kept(url));
        // Which fields changed, for the before-and-after note.
        let (Ok(serde_json::Value::Object(a)), Ok(serde_json::Value::Object(b))) =
            (serde_json::to_value(&old), serde_json::to_value(&new))
        else {
            bail!("can't compare settings");
        };
        let what: Vec<String> = b
            .iter()
            .filter(|(k, v)| a.get(*k) != Some(v) && !["language", "units", "confirm_remove", "notify", "close_to_tray", "check_updates", "watch_dir", "label_folders", "feeds", "start_with_windows", "scan_finished"].contains(&k.as_str()))
            .map(|(k, _)| k.clone())
            .collect();
        if !what.is_empty() {
            state.change = Some(Change {
                what,
                before: avg(&state.down, COMPARE),
                after: None,
                tick: state.ticks,
            });
        }
        self.save(&state);
        Ok(())
    }

    pub fn diagnostics(&self, selected: Option<&str>) -> Diagnostics {
        let state = self.lock();
        let total = self.session.stats_snapshot();
        let last = |list: &VecDeque<(u64, u64)>| {
            let n = list.len().clamp(1, 5);
            let (bytes, nanos) = list.iter().rev().take(n).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
            (bytes / n as u64, nanos as f64 / 1e9 / n as f64)
        };
        let (disk_write, disk_busy) = last(&state.disk);
        let (hash_rate, hash_busy) = last(&state.hash);
        let conn = |f: &librqbit::PerFamilySnapshot| Connects {
            attempts: f.v4.attempts + f.v6.attempts,
            successes: f.v4.successes + f.v6.successes,
            errors: f.v4.errors + f.v6.errors,
        };
        let mut d = Diagnostics {
            down: *state.down.back().unwrap_or(&0),
            down_avg: avg(&state.down, 10),
            up: *state.up.back().unwrap_or(&0),
            up_avg: avg(&state.up, 10),
            downloaded: total.counters.fetched_bytes,
            uploaded: total.counters.uploaded_bytes,
            disk_write,
            disk_busy,
            disk_errors: crate::disk::WRITE_ERRORS.load(Relaxed),
            hash_rate,
            hash_busy,
            hash_fails: tuning::HASH_FAILS.load(Relaxed),
            tcp: conn(&total.connections.tcp),
            utp: conn(&total.connections.utp),
            dht_nodes: self.session.get_dht().map_or(0, |d| {
                let s = d.stats();
                s.routing_table_size + s.routing_table_size_v6
            }),
            port: self.session.listen_addr().map_or(0, |a| a.port()),
            free: free_space(&state.saved.settings.save_dir),
            disk_full: state.disk_full,
            restart_needed: state.restart_needed,
            change: state.change.clone(),
            down_limit: self.session.ratelimits.get_download_bps().map_or(0, |b| b.get()),
            encrypted: tuning::ENCRYPTED.load(Relaxed),
            nat_pmp: crate::natpmp::OPEN_PORT.load(Relaxed),
            feeds: state.feeds.clone(),
            ..Default::default()
        };
        for (id, l) in &state.live {
            match l.status {
                "downloading" => d.active += 1,
                "queued" => d.queued += 1,
                _ => {}
            }
            if selected == Some(id.as_str()) {
                d.torrent_avg = avg(&l.history, 10);
            }
        }
        drop(state);
        let torrents: Vec<_> = self
            .session
            .with_torrents(|all| all.map(|(_, t)| t.clone()).collect());
        for t in &torrents {
            count_peers(t, &mut d.peers);
        }
        if let Some(t) = selected.and_then(|id| self.get(id).ok()) {
            let mut p = PeerCounts::default();
            count_peers(&t, &mut p);
            d.torrent = Some(p);
        }
        d
    }

    pub fn options(&self, id: &str) -> TorrentOptions {
        let state = self.lock();
        let m = state.saved.torrents.get(id).cloned().unwrap_or_default();
        TorrentOptions {
            priority: m.priority,
            down_limit: m.down_limit,
            up_limit: m.up_limit,
            manual_start: m.manual_start,
        }
    }

    pub fn set_options(&self, id: &str, o: TorrentOptions) -> Result<()> {
        let mut state = self.lock();
        let m = state.saved.torrents.get_mut(id).context("torrent not found")?;
        m.priority = o.priority.clamp(-1, 1);
        m.down_limit = o.down_limit;
        m.up_limit = o.up_limit;
        m.manual_start = o.manual_start;
        self.save(&state);
        Ok(())
    }
}

/// The user's usual folder.
fn usual_folder(engine: &Engine) -> PathBuf {
    engine.lock().saved.settings.save_dir.clone()
}

const LATEST: &str = "https://api.github.com/repos/Reanexx/torrent-enchanted/releases/latest";

fn is_newer(tag: &str, current: &str) -> bool {
    let parts = |v: &str| -> Vec<u32> {
        v.trim_start_matches('v').split('.').map_while(|p| p.parse().ok()).collect()
    };
    parts(tag) > parts(current)
}

fn is_media(name: &Path) -> bool {
    matches!(kind_of(&name.to_string_lossy()), "Video" | "Audio")
}

fn magnet_web_seeds(magnet: &str) -> Vec<String> {
    let Ok(url) = Url::parse(magnet) else {
        return vec![];
    };
    url.query_pairs().filter(|(k, _)| k == "ws").map(|(_, v)| v.into_owned()).collect()
}

fn web_seeds(t: &ManagedTorrent, meta: &Meta) -> Vec<Url> {
    let mut list = t
        .with_metadata(|m| librqbit::web_seeds_in(&m.torrent_bytes))
        .unwrap_or_default();
    list.extend(meta.web_seeds.iter().cloned());
    list.dedup();
    list.iter().filter_map(|s| Url::parse(s.trim()).ok()).filter(librqbit::may_ask).collect()
}

/// The watched folder every 5 seconds, feeds every 15 minutes and right after a change.
async fn automate(engine: Weak<Engine>) {
    let mut tried = HashMap::new();
    let mut feeds = vec![];
    for beat in 0u64.. {
        let Some(engine) = engine.upgrade() else { return };
        engine.check_folder(&mut tried).await;
        let now = engine.settings().feeds;
        for f in &now {
            if beat.is_multiple_of(180) || !feeds.contains(f) {
                engine.check_feed(f).await;
            }
        }
        feeds = now;
        drop(engine);
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

fn describe(t: &ManagedTorrent) -> Live {
    let file_name = t.name().unwrap_or_default();
    let largest = t
        .with_metadata(|m| {
            let f = m.file_infos.iter().max_by_key(|f| f.len);
            f.map(|f| f.relative_filename.to_string_lossy().into_owned())
        })
        .ok()
        .flatten();
    Live {
        kind: kind_of(largest.as_deref().unwrap_or(&file_name)),
        file_name,
        ..Default::default()
    }
}

/// Settings the engine reads while it runs.
fn apply_now(s: &Settings) {
    let encryption = match s.encryption.as_str() {
        "prefer" => 1,
        "require" => 2,
        _ => 0,
    };
    tuning::ENCRYPTION.store(encryption, Relaxed);
    tuning::PEX_DISABLED.store(!s.pex, Relaxed);
    tuning::SPARSE_DISABLED.store(!s.sparse_files, Relaxed);
}

/// Before the engine opens: torrents that must not run are marked paused in its own resume
/// file, so they can't send a single block before the app pauses them.
fn keep_stopped(data_dir: &Path, saved: &Saved) -> Result<()> {
    let file = data_dir.join("session").join("session.json");
    let bytes = match std::fs::read(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        read => read?,
    };
    let mut db: serde_json::Value = serde_json::from_slice(&bytes)?;
    let mut changed = false;
    if let Some(torrents) = db.get_mut("torrents").and_then(|t| t.as_object_mut()) {
        for t in torrents.values_mut() {
            let hash = t.get("info_hash").and_then(|h| h.as_str()).unwrap_or_default();
            let hold = saved
                .torrents
                .get(hash)
                .is_some_and(|m| m.seeding_stopped || m.manual_start || m.queued);
            if hold && t.get("is_paused") != Some(&true.into()) {
                t["is_paused"] = true.into();
                changed = true;
            }
        }
    }
    if changed {
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(&db)?)?;
        std::fs::rename(&tmp, &file)?;
    }
    Ok(())
}

async fn open_session(data_dir: &Path, settings: &Settings, online: bool) -> Result<Arc<Session>> {
    let v6 = |port| SocketAddr::from((Ipv6Addr::UNSPECIFIED, port));
    let v4 = |port| SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    apply_now(settings);
    let peer_opts = PeerConnectionOptions {
        connect_timeout: Some(Duration::from_secs(settings.connect_timeout)),
        read_write_timeout: Some(Duration::from_secs(settings.peer_timeout)),
        // 256 is 4 MB in flight per peer: enough for 40 MB/s from one peer 100 ms away.
        max_request_window: Some(settings.request_window),
        ..Default::default()
    };
    let mode = match settings.transport.as_str() {
        "tcp" => ListenerMode::TcpOnly,
        "utp" => ListenerMode::UtpOnly,
        _ => ListenerMode::TcpAndUtp,
    };
    let trackers: std::collections::HashSet<url::Url> = settings
        .extra_trackers
        .lines()
        .filter_map(|l| url::Url::parse(l.trim()).ok())
        .collect();
    let disk = crate::disk::Counting(FilesystemStorageFactory::default());
    // No piece cache on top: the system keeps fresh writes in memory anyway, and the engine's own
    // cache corrupts pieces once more are in progress than fit (see many_seeds_at_once).
    let storage = disk.boxed();
    let mut error = None;
    // The usual port, then any free one, then without IPv6.
    let first = if settings.ipv6 { v6(settings.port) } else { v4(settings.port) };
    for (addr, ipv4_only) in [(first, !settings.ipv6), (v6(0), !settings.ipv6), (v4(0), true)] {
        let options = SessionOptions {
            dht: (online && settings.dht).then(|| DhtSessionConfig {
                persistence: Some(DhtPersistenceConfig {
                    config_filename: Some(data_dir.join("dht.json")),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            fastresume: true,
            persistence: Some(SessionPersistenceConfig::Json {
                folder: Some(data_dir.join("session")),
            }),
            listen: Some(ListenerOptions {
                mode,
                listen_addr: addr,
                enable_upnp_port_forwarding: online && settings.upnp,
                ipv4_only,
                ..Default::default()
            }),
            connect: Some(ConnectionOptions {
                peer_opts: Some(peer_opts),
                enable_tcp: mode.tcp_enabled(),
                proxy_url: Some(settings.proxy.trim().to_owned()).filter(|p| !p.is_empty()),
                ..Default::default()
            }),
            runtime_worker_threads: match settings.worker_threads {
                0 => std::thread::available_parallelism().ok().map(|n| n.get()),
                n => Some(n),
            },
            concurrent_init_limit: Some(settings.concurrent_checks),
            default_storage_factory: Some(storage.clone_box()),
            disable_trackers: !settings.trackers,
            disable_local_service_discovery: !(online && settings.lsd),
            disable_upload: !settings.upload,
            trackers: trackers.clone(),
            ratelimits: limits(settings, time_of_day()),
            peer_limit: Some(settings.peer_limit),
            ipv4_only,
            client_name_and_version: Some(
                concat!("Torrent Enchanted ", env!("CARGO_PKG_VERSION")).into(),
            ),
            ..Default::default()
        };
        match Session::new_with_opts(data_dir.to_owned(), options).await {
            Ok(session) => return Ok(session),
            Err(e) => error = Some(e),
        }
    }
    Err(error.unwrap()).context("can't start the torrent engine")
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn wait_for(engine: &Engine, id: &str, status: &str) -> Row {
        for _ in 0..600 {
            let row = engine.snapshot().rows.into_iter().find(|r| r.id == id);
            if let Some(row) = row.filter(|r| r.status == status) {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let row = engine.snapshot().rows.into_iter().find(|r| r.id == id);
        let now = row.map(|r| (r.status, r.done, r.size, r.error));
        let d = serde_json::to_string(&engine.diagnostics(Some(id))).unwrap();
        panic!("never became {status}: {now:?} {d}");
    }

    /// A tracker that always answers with one peer: 127.0.0.1 and the port put in `port`.
    async fn tracker(port: Arc<std::sync::atomic::AtomicU16>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/announce", server.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = server.accept().await {
                let _ = socket.read(&mut [0; 4096]).await;
                let mut body = b"d8:intervali1800e5:peers6:\x7f\0\0\x01".to_vec();
                body.extend(
                    port.load(std::sync::atomic::Ordering::Relaxed)
                        .to_be_bytes(),
                );
                body.push(b'e');
                let head = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(&[head.as_bytes(), &body].concat()).await;
            }
        });
        url
    }

    #[test]
    fn kinds_and_magnets() {
        assert_eq!(kind_of("ubuntu-24.04.4-desktop-amd64.ISO"), "ISO");
        assert_eq!(kind_of("no extension"), "Files");
        assert!(is_magnet("MAGNET:?xt=urn:btih:x"));
        assert!(is_magnet(&"a".repeat(40)));
        assert!(!is_magnet("C:\\şarkı.torrent"));
    }

    #[test]
    fn queue_keeps_the_most_important() {
        let t = |id: &str, priority, added, running| (id.to_string(), priority, added, running);
        let list = vec![t("old", 0, 1, true), t("new", 0, 2, true), t("high", 1, 3, false)];
        assert_eq!(plan_queue(list.clone(), 2), (vec!["new".into()], vec!["high".into()]));
        assert_eq!(plan_queue(list.clone(), 0), (vec![], vec!["high".into()]));
        assert_eq!(plan_queue(list, 3).0, Vec::<String>::new());
    }

    #[test]
    fn settings_stay_in_bounds() {
        let mut s = Settings { peer_limit: 1, request_window: 0, transport: "x".into(), port: 80, ..Default::default() };
        s.clamp();
        assert_eq!((s.peer_limit, s.request_window, s.transport.as_str(), s.port), (10, 4, "auto", 4240));
        assert!(!s.needs_restart(&s.clone()));
        assert!(Settings { port: 5000, ..s.clone() }.needs_restart(&s));
        assert!(!Settings { max_downloads: 1, ..s.clone() }.needs_restart(&s));
    }

    #[test]
    fn schedule_and_labels() {
        let mut s = Settings { schedule: true, schedule_from: 540, schedule_to: 1080, ..Default::default() };
        assert_eq!([539, 540, 1079, 1080].map(|t| scheduled(&s, t)), [false, true, true, false]);
        (s.schedule_from, s.schedule_to) = (1320, 360); // over midnight
        assert_eq!([0, 359, 360, 1319, 1320].map(|t| scheduled(&s, t)), [true, true, false, false, true]);
        assert_eq!(limits(&s, 0).download_bps, bps(s.schedule_down));
        assert_eq!(limits(&s, 700).download_bps, None);

        assert_eq!(label_folder("Linux").unwrap(), "Linux");
        assert_eq!(label_folder(r"..\..\Windows").unwrap(), "_.._Windows");
        #[cfg(windows)]
        assert_eq!(label_folder("con.txt").unwrap(), "_con.txt");
        assert_eq!((label_folder(".."), label_folder("  ")), (None, None));

        assert!(is_newer("v0.10.0", "0.9.3") && !is_newer("v0.2.0", "0.2.0") && !is_newer("junk", "0.2.0"));
        assert_eq!(magnet_web_seeds("magnet:?xt=urn:btih:x&ws=http%3A%2F%2Fa.b%2Fc&ws=d"), ["http://a.b/c", "d"]);
    }

    #[test]
    fn broken_state_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state.json");
        std::fs::write(&file, "{oops").unwrap();
        assert!(load_state(&file).unwrap().torrents.is_empty());
        assert!(dir.path().join("state.broken.json").exists());
    }

    /// Needs the internet: cargo test -- --ignored. Finds a free film through DHT alone and
    /// fetches its file list, not the film.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn real_magnet_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let session = open_session(dir.path(), &Settings::default(), true)
            .await
            .unwrap();
        let started = Instant::now();
        let list = AddTorrentOptions {
            list_only: true,
            ..Default::default()
        };
        let magnet =
            AddTorrent::from_url("magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10");
        let found = tokio::time::timeout(
            Duration::from_secs(90),
            session.add_torrent(magnet, Some(list)),
        );
        let AddTorrentResponse::ListOnly(info) = found.await.unwrap().unwrap() else {
            panic!()
        };
        println!(
            "{:?} in {:.1?}, {} peers seen",
            info.info.name(),
            started.elapsed(),
            info.seen_peers.len()
        );
    }

    /// Two engines on this PC: one seeds, the other downloads. Covers add, the file clash
    /// check, finishing, the data itself, restart, and delete. Prints the speed.
    #[tokio::test(flavor = "multi_thread")]
    async fn download_between_two_engines() {
        let mb: usize = std::env::var("TE_TEST_MB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(64);
        let dir = tempfile::tempdir().unwrap();
        let dirs = |n: &str| dir.path().join(n);
        std::fs::create_dir_all(dirs("seed")).unwrap();
        let mut seed = 1u64;
        let data: Vec<u8> = std::iter::repeat_with(|| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed.to_le_bytes()
        })
        .take(mb * 1024 * 1024 / 8)
        .flatten()
        .collect();
        let source = dirs("seed").join("data.iso");
        std::fs::write(&source, &data).unwrap();
        let port = Arc::new(std::sync::atomic::AtomicU16::new(1));
        let trackers = vec![tracker(port.clone()).await];
        let torrent = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                piece_length: Some(1 << 20),
                trackers,
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(4),
        )
        .await
        .unwrap();
        let file = dirs("data.torrent");
        std::fs::write(&file, torrent.as_bytes().unwrap()).unwrap();
        let file = file.to_str().unwrap();

        // Random ports: two engines on 4240 would each dial themselves.
        for name in ["a", "b"] {
            std::fs::create_dir_all(dirs(name)).unwrap();
            // TE_ENCRYPTION=require runs the same test over encrypted connections.
            let encryption = std::env::var("TE_ENCRYPTION").unwrap_or("auto".into());
            let state = format!(r#"{{"settings":{{"port":0,"encryption":"{encryption}"}}}}"#);
            std::fs::write(dirs(name).join("state.json"), state).unwrap();
        }
        let a = Engine::start(dirs("a"), dirs("seed")).await.unwrap();
        let clash = a
            .add(file, dirs("seed"), String::new(), false)
            .await
            .unwrap_err();
        assert_eq!(clash.to_string(), EXISTS);
        let id = a
            .add(file, dirs("seed"), String::new(), true)
            .await
            .unwrap();
        wait_for(&a, &id, "seeding").await;
        port.store(
            a.session.listen_addr().unwrap().port(),
            std::sync::atomic::Ordering::Relaxed,
        );

        let b = Engine::start(dirs("b"), dirs("out")).await.unwrap();
        let started = Instant::now();
        b.add(file, dirs("out"), "Linux".into(), false)
            .await
            .unwrap();
        assert!(
            b.add(file, dirs("out"), String::new(), false)
                .await
                .is_err()
        );
        wait_for(&b, &id, "seeding").await;
        let seconds = started.elapsed().as_secs_f64();
        println!(
            "{mb} MB in {seconds:.2} s = {:.0} MB/s",
            mb as f64 * 1.048576 / seconds
        );
        assert!(std::fs::read(dirs("out").join("data.iso")).unwrap() == data);

        // Stop seeding, then come back as if the engine's own pause never reached its disk.
        b.pause(&id).await.unwrap();
        wait_for(&b, &id, "stopped").await;
        b.stop().await;
        drop(b);
        let db = dirs("b").join("session").join("session.json");
        let text = std::fs::read_to_string(&db).unwrap();
        assert!(text.contains("\"is_paused\":true"));
        std::fs::write(&db, text.replace("\"is_paused\":true", "\"is_paused\":false")).unwrap();
        let b = Engine::start(dirs("b"), dirs("out")).await.unwrap();
        let row = wait_for(&b, &id, "stopped").await;
        assert_eq!((row.label.as_str(), row.done), ("Linux", row.size));
        assert!(b.get(&id).unwrap().is_paused());
        // Start seeding by hand, then stop again while the app stays open.
        b.resume(&id).await.unwrap();
        wait_for(&b, &id, "seeding").await;
        b.pause(&id).await.unwrap();
        wait_for(&b, &id, "stopped").await;
        let d = b.diagnostics(Some(&id));
        assert!(d.torrent.is_some() && d.hash_fails == 0);
        let required = std::env::var("TE_ENCRYPTION").is_ok_and(|e| e == "require");
        assert!(d.encrypted > 0 || !required);
        b.remove(&id, true).await.unwrap();
        assert!(!dirs("out").join("data.iso").exists());
        assert!(source.exists() && b.snapshot().rows.is_empty());

        // The same torrent again, this time from its magnet link.
        b.add(&a.magnet(&id).unwrap(), dirs("out"), String::new(), false)
            .await
            .unwrap();
        wait_for(&b, &id, "seeding").await;
        assert!(std::fs::read(dirs("out").join("data.iso")).unwrap() == data);
    }

    /// A plain web server as the only source: it answers Range requests from a folder.
    async fn web_server(root: PathBuf) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/files/", server.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = server.accept().await {
                let mut buf = [0; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let path = text.split(' ').nth(1).unwrap_or_default();
                let Ok(data) = std::fs::read(root.join(path.trim_start_matches("/files/"))) else {
                    let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    continue;
                };
                let range = text.split("bytes=").nth(1).unwrap().lines().next().unwrap().trim();
                let (from, to) = range.split_once('-').unwrap();
                let part = &data[from.parse().unwrap()..=to.parse().unwrap()];
                let head = format!("HTTP/1.1 206 Partial Content\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", part.len());
                let _ = socket.write_all(&[head.as_bytes(), part].concat()).await;
            }
        });
        url
    }

    /// No peers at all: everything comes from a web seed. One file is watched meanwhile, one
    /// is set to go first, and the drive's data must match at the end.
    #[tokio::test(flavor = "multi_thread")]
    async fn web_seed_watching_and_file_priority() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = tempfile::tempdir().unwrap();
        tuning::LOCAL_ADDRESSES.store(true, Relaxed);
        let dirs = |n: &str| dir.path().join(n);
        std::fs::create_dir_all(dirs("web/show")).unwrap();
        let bytes = |seed: u32, len: u32| -> Vec<u8> {
            (0..len).map(|i| (i.wrapping_mul(2654435761).wrapping_add(seed) >> 13) as u8).collect()
        };
        let files = [("a.bin", bytes(1, 3_000_000)), ("b.mkv", bytes(2, 30_000_001)), ("c.bin", bytes(3, 6_000_000))];
        for (name, data) in &files {
            std::fs::write(dirs("web/show").join(name), data).unwrap();
        }
        let torrent = librqbit::create_torrent(
            &dirs("web/show"),
            librqbit::CreateTorrentOptions { piece_length: Some(1 << 18), ..Default::default() },
            &librqbit::spawn_utils::BlockingSpawner::new(4),
        )
        .await
        .unwrap();
        let url = web_server(dirs("web")).await;
        let mut torrent = torrent.as_bytes().unwrap().to_vec();
        assert_eq!(torrent.pop(), Some(b'e'));
        torrent.extend(format!("8:url-list{}:{url}e", url.len()).bytes());
        std::fs::write(dirs("show.torrent"), torrent).unwrap();

        std::fs::create_dir_all(dirs("e")).unwrap();
        let state = r#"{"settings":{"port":0,"down_limit":6000000,"add_paused":true}}"#;
        std::fs::write(dirs("e").join("state.json"), state).unwrap();
        let e = Engine::start(dirs("e"), dirs("out")).await.unwrap();
        let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
        e.on_event(move |event| drop(tell.send(event)));
        let file = dirs("show.torrent");
        let id = e.add(file.to_str().unwrap(), dirs("out"), String::new(), false).await.unwrap();
        wait_for(&e, &id, "paused").await;
        let index = |name: &str| e.details(&id).unwrap().files.iter().find(|f| f.name == name).unwrap().index;
        let (a, b, c) = (index("a.bin"), index("b.mkv"), index("c.bin"));
        assert!(e.watch(&id, b).await.unwrap_err().to_string().contains("resume"));
        assert!(e.watch(&id, a).await.is_err());
        e.set_file_priority(&id, a, 1).unwrap();
        // Right after the watched end of b: reading on there must not pull this one in early.
        e.set_file_priority(&id, c, -1).unwrap();
        assert!(!e.set_shutdown(true));
        e.resume(&id).await.unwrap();

        // Like a player that jumps to the end of the film.
        let list = std::fs::read_to_string(e.watch(&id, b).await.unwrap()).unwrap();
        let url: Url = list.lines().last().unwrap().parse().unwrap();
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", url.port().unwrap())).await.unwrap();
        let ask = format!("GET {} HTTP/1.1\r\nHost: x\r\nRange: bytes=29900000-\r\nConnection: close\r\n\r\n", url.path());
        socket.write_all(ask.as_bytes()).await.unwrap();
        let mut got = vec![];
        tokio::time::timeout(Duration::from_secs(20), socket.read_to_end(&mut got)).await.unwrap().unwrap();
        assert!(got.starts_with(b"HTTP/1.1 206"));
        assert!(got.ends_with(&files[1].1[29_900_000..]));
        let done = |i: usize| e.details(&id).unwrap().files.iter().find(|f| f.index == i).unwrap().done;
        assert!(done(b) < 30_000_001, "the end came before the rest");

        // As long as b has more left than three connections ask for at once, c has to wait. It
        // may only have the piece it shares with the end of b.
        while done(b) < 17_000_000 {
            assert!(done(c) < 1 << 18, "the low file waits for the others");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(done(a), 3_000_000, "the high file finishes long before the others");
        wait_for(&e, &id, "seeding").await;
        for (name, data) in &files {
            assert!(std::fs::read(dirs("out").join("show").join(name)).unwrap() == *data, "{name}");
        }
        assert!(matches!(told.recv().await, Some(Event::Finished(_))));
        assert!(matches!(told.recv().await, Some(Event::ShutDown)));
        assert!(e.set_shutdown(false));
        e.stop().await;
    }

    /// Torrents made to break out of the folder or to crash the app.
    #[tokio::test(flavor = "multi_thread")]
    async fn hostile_torrents() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("e")).unwrap();
        let state = r#"{"settings":{"port":0,"add_paused":true}}"#;
        std::fs::write(dir.path().join("e/state.json"), state).unwrap();
        let e = Engine::start(dir.path().join("e"), dir.path().join("out")).await.unwrap();
        let text = |s: &str| format!("{}:{s}", s.len());
        let torrent = |name: &str, path: &[&str], len: u64, piece: u64, hashes: usize| {
            let path: String = path.iter().map(|p| text(p)).collect();
            let files = format!("ld6:lengthi{len}e4:pathl{path}eed6:lengthi1e4:pathl5:othereee");
            let pieces = text(&"h".repeat(20 * hashes));
            format!("d4:infod5:files{files}4:name{}12:piece lengthi{piece}e6:pieces{pieces}ee", text(name))
        };
        let add = async |bytes: String| {
            let file = dir.path().join("t.torrent");
            std::fs::write(&file, bytes).unwrap();
            e.add(file.to_str().unwrap(), dir.path().join("out"), String::new(), false).await
        };
        for (i, bad) in ["C:", "c:evil.bin", "D:", "a:stream", "NUL", "com1.txt", "x\u{1b}\n", " . ", "...", "ok. "].iter().enumerate() {
            let name = format!("evil-name-test-{i}.bin");
            let id = add(torrent(&format!("t{i}"), &[bad, &name], 9, 16384, 1)).await.unwrap();
            let files = e.details(&id).unwrap().files;
            let folder = e.location(&id).unwrap();
            assert!(folder.starts_with(dir.path().join("out")), "{folder:?}");
            wait_for(&e, &id, "paused").await;
            assert!(!Path::new(&name).exists(), "{bad:?} wrote outside the folder: {files:?}", files = files[0].name);
            let mut inside = std::fs::read_dir(&folder).unwrap().flatten().filter(|f| f.path().is_dir());
            assert!(inside.any(|f| f.path().join(&name).is_file()), "{bad:?} isn't in {folder:?}");
        }
        for name in ["C:", "C:evil", "..", "NUL", "a:b", "..\\up", "/etc"] {
            if let Ok(id) = add(torrent(name, &[&format!("n{}", name.len()), "f"], 9, 16384, 1)).await {
                let folder = e.location(&id).unwrap();
                assert!(folder.starts_with(dir.path().join("out")) && !folder.ends_with(".."), "{name:?}: {folder:?}");
                e.remove(&id, true).await.unwrap();
            }
        }
        let bad = [
            torrent("zero", &["a"], 9, 0, 1),
            torrent("huge", &["a"], 9, u32::MAX as u64, 1),
            torrent("overflow", &["a"], u64::MAX, 16384, 1),
            torrent("few", &["a"], 1 << 20, 16384, 1),
            torrent("none", &["a"], 9, 16384, 0),
            "d4:infod6:lengthi-5e4:name1:a12:piece lengthi16384e6:pieces0:ee".into(),
            "l".repeat(100_000),
            "99999999999999999999:x".into(),
        ];
        for t in bad {
            assert!(add(t.clone()).await.is_err(), "{}", t.escape_debug().to_string().get(..80).unwrap_or(&t));
        }
        e.stop().await;
    }

    /// Look first, get only the risky files, scan them, delete the bad one, then the rest.
    #[tokio::test(flavor = "multi_thread")]
    async fn risky_files_first() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = |n: &str| dir.path().join(n);
        let seed = dirs("seed/Holiday");
        std::fs::create_dir_all(&seed).unwrap();
        for n in ["a", "b", "out"] {
            std::fs::create_dir_all(dirs(n)).unwrap();
            std::fs::write(dirs(n).join("state.json"), r#"{"settings":{"port":0}}"#).unwrap();
        }
        std::fs::write(seed.join("film.mkv"), vec![7; 3 << 20]).unwrap();
        std::fs::write(seed.join("clip.mp4.exe"), vec![8; 200_000]).unwrap();
        std::fs::write(seed.join("extras.zip"), vec![9; 100_000]).unwrap();
        let port = Arc::new(std::sync::atomic::AtomicU16::new(1));
        let trackers = vec![tracker(port.clone()).await];
        let options = librqbit::CreateTorrentOptions { piece_length: Some(1 << 16), trackers, ..Default::default() };
        let torrent = librqbit::create_torrent(&seed, options, &librqbit::spawn_utils::BlockingSpawner::new(4)).await.unwrap();
        let file = dirs("t.torrent");
        std::fs::write(&file, torrent.as_bytes().unwrap()).unwrap();
        let file = file.to_str().unwrap();
        let a = Engine::start(dirs("a"), dirs("seed")).await.unwrap();
        let id = a.add(file, dirs("seed"), String::new(), true).await.unwrap();
        wait_for(&a, &id, "seeding").await;
        port.store(a.session.listen_addr().unwrap().port(), Relaxed);

        let b = Engine::start(dirs("b"), dirs("out")).await.unwrap();
        let look = serde_json::to_value(b.check(file).await.unwrap()).unwrap();
        assert!(b.snapshot().rows.is_empty() && std::fs::read_dir(dirs("out")).unwrap().count() == 1, "looking downloads nothing");
        let of = |risk: &str| -> Vec<usize> {
            let files = look["files"].as_array().unwrap().iter().filter(|f| f["risk"] == risk);
            files.map(|f| f["index"].as_u64().unwrap() as usize).collect()
        };
        assert_eq!((of("high").len(), of("check").len(), of("fine").len()), (1, 1, 1), "{look}");
        assert!(b.add_checked("other", dirs("out"), String::new(), false, vec![0], None).await.is_err());
        let first = [of("high"), of("check")].concat();
        b.add_checked(file, dirs("out"), String::new(), false, first, Some(of("fine"))).await.unwrap();

        let film = dirs("out/Holiday/film.mkv");
        let whole = |p: &Path| std::fs::read(p).is_ok_and(|d| d == vec![7; 3 << 20]);
        for i in 0.. {
            if matches!(b.snapshot().ask, Some(Ask::Rest { .. })) {
                break;
            }
            assert!(i < 300, "never scanned: {}", serde_json::to_string(&b.scans()).unwrap());
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(matches!(b.snapshot().ask, Some(Ask::Rest { clean: false, .. })), "the disguised program isn't clean");
        assert!(!whole(&film), "the rest waits");
        let report = b.scans();
        let report = serde_json::to_value(&report).unwrap();
        assert_eq!(report["reports"][0]["findings"].as_array().unwrap().len(), 1, "{report}");
        let bad = dirs("out/Holiday/clip.mp4.exe");
        assert!(bad.exists());
        assert!(b.delete_finding(&id, &film).await.is_err(), "only found files can be deleted");
        b.delete_finding(&id, &bad).await.unwrap();
        b.download_rest(&id, true).await.unwrap();
        wait_for(&b, &id, "seeding").await;
        assert!(whole(&film));
        assert!(std::fs::read(dirs("out/Holiday/extras.zip")).unwrap() == vec![9; 100_000]);
        // The engine may make an empty stand-in, but never the file itself.
        assert!(std::fs::read(&bad).map_or(true, |d| d != vec![8; 200_000]));
        assert_eq!(b.snapshot().found, 0);

        // A virus: the torrent stops sharing until the user decides, also after a new scan.
        let zip = dirs("out/Holiday/extras.zip");
        let bad_news = |file: &Path| Report {
            key: id.clone(),
            id: Some(id.clone()),
            findings: vec![crate::scan::Finding { file: file.into(), virus: true, sha256: "1".into(), ..Default::default() }],
            ..Default::default()
        };
        let found = async |file: &Path| {
            let (b, news) = (b.clone(), bad_news(file));
            tokio::task::spawn_blocking(move || b.report(news)).await.unwrap();
        };
        found(&zip).await;
        assert!(b.get(&id).unwrap().is_paused());
        assert!(matches!(b.snapshot().ask, Some(Ask::Threat { .. })));
        b.keep_finding(&id, &zip).unwrap();
        assert!(b.snapshot().ask.is_none() && b.snapshot().found == 0);
        found(&zip).await;
        assert!(b.snapshot().ask.is_none(), "kept stays kept");
        b.clear_scans();
        found(&zip).await;
        b.delete_finding(&id, &zip).await.unwrap();
        b.get(&id).unwrap().wait_until_initialized().await.unwrap(); // checked again after a file is deleted
        b.resume(&id).await.unwrap();
        wait_for(&b, &id, "seeding").await;
        assert!(whole(&film) && std::fs::read(&zip).map_or(true, |d| d != vec![9; 100_000]));
        b.scan(vec![]).unwrap();
        b.stop_scan();
        a.stop().await;
        b.stop().await;
    }

    /// The watched folder: a good file is added and renamed, a bad one is reported once.
    #[tokio::test(flavor = "multi_thread")]
    async fn watched_folder() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = |n: &str| dir.path().join(n);
        std::fs::create_dir_all(dirs("in")).unwrap();
        std::fs::create_dir_all(dirs("e")).unwrap();
        std::fs::write(dirs("x.bin"), [7; 50_000]).unwrap();
        let torrent = librqbit::create_torrent(
            &dirs("x.bin"),
            Default::default(),
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .unwrap();
        std::fs::write(dirs("in/good.torrent"), torrent.as_bytes().unwrap()).unwrap();
        std::fs::write(dirs("in/bad.torrent"), "nonsense").unwrap();
        std::fs::write(dirs("e/state.json"), r#"{"settings":{"port":0}}"#).unwrap();
        let e = Engine::start(dirs("e"), dirs("out")).await.unwrap();
        let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
        e.on_event(move |event| drop(tell.send(event)));
        e.set_settings(Settings { watch_dir: dirs("in").to_str().unwrap().into(), ..e.settings() }).unwrap();
        tokio::time::sleep(Duration::from_millis(2200)).await;
        let mut tried = HashMap::new();
        e.check_folder(&mut tried).await;
        e.check_folder(&mut tried).await;
        assert!(dirs("in/good.torrent.added").exists() && dirs("in/bad.torrent").exists());
        assert_eq!(e.snapshot().rows.len(), 1);
        let (mut added, mut failed) = (0, 0);
        while let Ok(event) = told.try_recv() {
            match event {
                Event::Added(_) => added += 1,
                Event::Failed(_) => failed += 1,
                _ => {}
            }
        }
        assert_eq!((added, failed), (1, 1));
        e.stop().await;
    }

    /// Eight seeds at once with big pieces, like a large game or film: many pieces are in
    /// progress together. Prints the speed; none may fail its check.
    #[tokio::test(flavor = "multi_thread")]
    async fn many_seeds_at_once() {
        let mb: usize = std::env::var("TE_TEST_MB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(256);
        let dir = tempfile::tempdir().unwrap();
        let dirs = |n: &str| dir.path().join(n);
        std::fs::create_dir_all(dirs("seed")).unwrap();
        let mut seed = 7u64;
        let data: Vec<u8> = std::iter::repeat_with(|| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed.to_le_bytes()
        })
        .take(mb * 1024 * 1024 / 8)
        .flatten()
        .collect();
        let source = dirs("seed").join("data.iso");
        std::fs::write(&source, &data).unwrap();
        let torrent = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                piece_length: Some(16 << 20),
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(4),
        )
        .await
        .unwrap()
        .as_bytes()
        .unwrap();
        let offline = Settings {
            port: 0,
            ..Default::default()
        };
        let mut seeds = vec![];
        for i in 0..8 {
            let session = open_session(&dirs(&format!("s{i}")), &offline, false)
                .await
                .unwrap();
            let options = AddTorrentOptions {
                overwrite: true,
                output_folder: Some(dirs("seed").to_str().unwrap().into()),
                ..Default::default()
            };
            let t = session
                .add_torrent(AddTorrent::from_bytes(torrent.clone()), Some(options))
                .await
                .unwrap()
                .into_handle()
                .unwrap();
            t.wait_until_completed().await.unwrap();
            seeds.push(session);
        }
        let peers = seeds
            .iter()
            .map(|s| SocketAddr::from((Ipv4Addr::LOCALHOST, s.listen_addr().unwrap().port())));
        let fails = tuning::HASH_FAILS.load(Relaxed);
        let session = open_session(&dirs("out"), &offline, false).await.unwrap();
        let started = Instant::now();
        let options = AddTorrentOptions {
            output_folder: Some(dirs("files").to_str().unwrap().into()),
            initial_peers: Some(peers.collect()),
            ..Default::default()
        };
        let t = session
            .add_torrent(AddTorrent::from_bytes(torrent), Some(options))
            .await
            .unwrap()
            .into_handle()
            .unwrap();
        let done = tokio::time::timeout(Duration::from_secs(120), t.wait_until_completed()).await;
        let failed = tuning::HASH_FAILS.load(Relaxed) - fails;
        println!(
            "{mb} MB from 8 seeds: {:.0} MB/s, {failed} pieces failed, finished: {}",
            mb as f64 * 1.048576 / started.elapsed().as_secs_f64(),
            done.is_ok()
        );
        assert!(done.is_ok() && failed == 0);
        assert!(std::fs::read(dirs("files").join("data.iso")).unwrap() == data);
    }
}
