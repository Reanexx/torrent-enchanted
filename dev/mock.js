// Stands in for the Rust side so the UI can be opened in a browser (npm run preview).
// ?stress = long names and big numbers, ?lang=ar = Arabic (any language code), ?empty = no torrents.
const q = new URLSearchParams(location.search);
const row = (id, name, kind, label, size, done, status, down = 0, up = 0, eta = null, seeds = 0, peers = 0) =>
  ({ id, name, kind, label, size, done, status, down, up, eta, seeds, peers, added: 100 - +id, error: null, avg: down * 0.9, priority: 0 });
let rows = [
  row("1", "Ubuntu 24.04.4 LTS", "ISO", "Linux", 6.2e9, 4.22e9, "downloading", 18.4e6, 620e3, 110, 128, 32),
  row("2", "Fedora Workstation 43", "ISO", "Linux", 2.5e9, 0.78e9, "downloading", 5.2e6, 184e3, 332, 84, 16),
  row("3", "Sintel · 4K", "Video", "Media", 4.1e9, 4.1e9, "seeding", 0, 1.3e6, null, 46, 11),
  row("4", "Blender 4.5 LTS", "Archive", "Tools", 354e6, 354e6, "stopped"),
  row("5", "LibreOffice 25.8", "Installer", "Tools", 289e6, 35e6, "paused"),
];
if (q.has("stress")) {
  rows[0].name = "An.Extremely.Long.Torrent.Name.That.Keeps.Going.2160p.UHD.HDR10.TrueHD.7.1.x265-SOMEGROUPNAME.mkv";
  Object.assign(rows[0], { size: 1.234e13, done: 1.1e13, down: 1.1e9, up: 999e6, eta: 8e6, seeds: 1999, peers: 1888, label: "A very long label that someone typed" });
  Object.assign(rows[1], { status: "metadata", size: 0, down: 0 });
  Object.assign(rows[2], { status: "error", error: "error opening \"D:\\Very\\Long\\Path\\To\\A\\File.mkv\" in read/write mode: Access is denied. (os error 5)" });
  rows[3].status = "checking";
  for (let i = 6; i < 40; i++) rows.push(row(String(i), `linux-distro-${i}.0.1-amd64.iso`, "ISO", i % 2 ? "Linux" : `Label ${i}`, 1e9, i * 2e7, "paused"));
}
if (q.has("empty")) rows = [];
const history = [7, 14, 10, 28, 22, 38, 34, 68, 52, 56, 32, 46, 62, 48, 74, 67, 63, 82, 72, 98, 80, 88, 72, 86, 81, 99].map((v) => v * 1.85e5);
const stretched = Array.from({ length: 60 }, (_, i) => { const x = (i / 59) * 25, a = Math.floor(x); return history[a] + (history[Math.min(25, a + 1)] - history[a]) * (x - a); });
const defaults = {
  save_dir: "C:\\Users\\me\\Downloads\\Torrents", down_limit: 0, up_limit: 0, upload_capacity: 0, peer_limit: 300, port: 4240, language: "en", profile: "balanced",
  upnp: true, ipv6: true, transport: "auto", connect_timeout: 5, peer_timeout: 60, request_window: 256, dht: true, lsd: true, trackers: true, extra_trackers: "",
  proxy: "", worker_threads: 0, concurrent_checks: 2, upload: true, pex: true, sparse_files: true, max_downloads: 5, min_free_mb: 1024,
  seed_ratio: 0, seed_minutes: 0, add_paused: false, confirm_remove: true, units: "both", start_with_windows: false,
  encryption: "auto", notify: true, close_to_tray: false, check_updates: true, schedule: false, schedule_from: 540, schedule_to: 1080, schedule_down: 1e6, schedule_up: 1e5,
  scan_finished: true, watch_dir: "", label_folders: false, feeds: [],
};
let settings = { ...defaults, language: q.get("lang") ?? "en" };
if (q.has("stress")) settings.feeds = [{ url: `https://example.org/${"very-long-".repeat(20)}feed.xml`, words: "ubuntu amd64 -beta ".repeat(8), label: "A very long label that someone typed" }, { url: "https://example.org/b", words: "", label: "" }];
let shutdown = q.has("off") ? "counting" : "off";
let restart = false, change = null;
const big = q.has("stress") ? 1e4 : 1;
const long = q.has("stress") ? "A.very.long.folder.name.".repeat(8) : "";
const finding = (name, threat, virus) => ({ file: `C:\\${name}`, name: long + name, threat, by: virus ? "Microsoft Defender" : "Torrent Enchanted", sha256: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08", virus, kept: false });
const report = (key, name, files, findings, problem = null) => ({ key, id: key, name, time: 1766000000, files, clean: files - findings.length, findings, problem });
let scanning = 0, reports = q.has("empty") ? [] : [
  report("1", long + "Photo tools collection", 50 * big, [finding("setup.exe", "Trojan:Win32/Example", true)]),
  report("2", "Holiday clips", 12, [finding("clip.mp4.exe", "A program that pretends to be a video or document", false)]),
  report("3", "Ubuntu 24.04.4 LTS", 1, []),
  report("4", "Old backup", 4, [], "Microsoft Defender couldn't scan it. It may be turned off, or another antivirus is in charge"),
];
const file = (index, name, size, risk, why) => ({ index, name: long + name, size, risk, why });
const settle = ({ key, file }, change) => reports.filter((r) => r.key === key).forEach((r) => change(r, r.findings.find((f) => f.file === file)));
const fns = {
  scans: () => {
    if (scanning && (scanning += 1.5) > 50) scanning = 0;
    return { antivirus: q.has("noav") ? null : "Microsoft Defender", waiting: scanning ? 2 : 0, reports: structuredClone(reports), running: scanning ? { key: "3", name: long + "Sintel · 4K", file: long + "extras/scene.mkv", done: Math.floor(scanning), total: 50 } : null };
  },
  scan_torrents: () => { scanning = 1; }, scan_folder: () => { scanning = 1; }, stop_scan: () => { scanning = 0; }, clear_scans: () => { reports = reports.filter((r) => r.findings.length); },
  keep_finding: (a) => settle(a, (r, f) => { f.kept = true; }), delete_finding: (a) => settle(a, (r, f) => { r.findings = r.findings.filter((x) => x !== f); }),
  show_finding: () => {}, download_rest: () => {}, add_checked: () => "1",
  check_torrent: async ({ source }) => {
    await new Promise((done) => setTimeout(done, 400));
    if (source.includes("bad")) throw "no peer sent the file list in time";
    const files = [1, 2, 3, 4].map((i) => file(i, `Episode ${i}.mkv`, 1e9 * big, "fine", "Nothing unusual"));
    if (!source.includes("fine")) files.push(file(5, "Episode 5.mkv.exe", 4.1e6, "high", "A program that pretends to be a video or document"), file(6, "Subtitles.zip", 9e5, "check", "An archive in a video or music torrent"));
    return { name: long + "Holiday series", size: files.reduce((a, f) => a + f.size, 0), files };
  },
  poll: ({ selected }) => {
    if (q.has("live")) { stretched.shift(); stretched.push(6e6 + Math.random() * 13e6); }
    const sum = (k) => rows.reduce((a, r) => a + r[k], 0);
    return {
      rows: structuredClone(rows), down: sum("down"), down_avg: sum("down") * 0.9, disk_full: false, restart_needed: restart, up: sum("up"), peers: 48, dht: true, free: 128e9, save_dir: settings.save_dir, opened: [], shutdown, scheduled: settings.schedule, scanning: scanning > 0, found: reports.flatMap((r) => r.findings).filter((f) => !f.kept).length,
      ask: q.has("threat") && reports[0] ? { kind: "threat", key: "1", name: rows[0].name, finding: reports[0].findings[0] } : q.has("rest") ? { kind: "rest", id: "1", name: rows[0].name, clean: true } : null,
      details: rows.some((r) => r.id === selected) ? {
        file_name: selected === "1" && !q.has("stress") ? "ubuntu-24.04.4-desktop-amd64.iso" : rows.find((r) => r.id === selected).name, folder: settings.save_dir, uploaded: 1.69e8, history: [...stretched],
        files: [{ index: 0, name: "ubuntu-24.04.4-desktop-amd64.iso", size: 6.2e9, done: 4.2e9, included: true, priority: 1, media: false }, { index: 2, name: "A film with a long name.2160p.HDR.mkv", size: 3e9, done: 1e9, included: true, priority: 0, media: true }, { index: 1, name: `extras\\${"long-".repeat(40)}name.txt`, size: 1e3, done: 0, included: false, priority: -1, media: false }],
        peers: Array.from({ length: 9 }, (_, i) => ({ addr: i % 3 ? `203.0.113.${i}:51413` : `[2001:db8:85a3:1234:5678:8a2e:370:733${i}]:51413`, client: i % 2 ? "qBittorrent/5.1.2" : null, kind: i % 4 ? "TCP" : "uTP", down: Date.now() * (i + 1) * 100, up: 0 })),
        trackers: [{ url: "https://torrent.ubuntu.com/announce", peers: 148, error: null, ago: 300, next: 1500 }, { url: `https://ipv6.torrent.ubuntu.com/${"a1b2".repeat(30)}/announce`, peers: null, error: "timed out", ago: 60, next: 90 }, { url: "udp://tracker.example.org:1337/announce", peers: null, error: null, ago: null, next: null }],
        web_seeds: [{ url: "https://releases.ubuntu.com/24.04/ubuntu-24.04.4-desktop-amd64.iso", bytes: 8.1e8, error: null, stopped: false }, { url: "https://old.example.org/ubuntu.iso", bytes: 0, error: "the server answered 404", stopped: true }],
        log: [{ time: 1766000000, text: "Added" }, { time: 1766000060, text: "Downloading" }, { time: 1766000090, text: "Error: files already exist" }],
      } : null,
    };
  },
  add: ({ source, label }) => {
    if (source.includes("exists")) throw "files already exist";
    if (source.includes("bad")) throw "this isn't a valid magnet link";
    const id = String(Math.random());
    rows.push({ ...row("0", source, "Magnet", label, 0, 0, "metadata"), id, added: 200 });
    return id;
  },
  resume: ({ id }) => { rows.find((r) => r.id === id).status = "downloading"; },
  pause: ({ id }) => { Object.assign(rows.find((r) => r.id === id), { status: "paused", down: 0, up: 0 }); },
  remove: ({ id }) => { rows = rows.filter((r) => r.id !== id); },
  set_label: ({ id, label }) => { rows.find((r) => r.id === id).label = label; },
  settings: () => structuredClone(settings),
  default_settings: () => structuredClone(defaults),
  set_settings: (a) => {
    const what = Object.keys(a.settings).filter((k) => a.settings[k] !== settings[k]);
    if (what.length) change = { what, before: 9.8e6 * big, after: 11.2e6 * big };
    restart ||= what.some((k) => ["port", "peer_limit", "transport", "dht"].includes(k));
    settings = a.settings;
  },
  diagnostics: () => ({
    down: 23.6e6 * big, down_avg: 22.1e6 * big, up: 2.1e6 * big, up_avg: 1.9e6 * big, downloaded: 41.2e9 * big, uploaded: 3.3e9 * big,
    disk_write: 22.8e6 * big, disk_busy: 0.31, disk_errors: 0, hash_rate: 24e6 * big, hash_busy: 0.12, hash_fails: 2 * big,
    peers: { live: 84 * big, connecting: 12, queued: 230 * big, dead: 41, seen: 367 * big, seeds: 52 * big, tcp: 52 * big, utp: 32 * big, steals: 17, incoming: q.has("closed") ? 0 : 9, errors: 3 },
    tcp: { attempts: 412 * big, successes: 260 * big, errors: 152 * big }, utp: { attempts: 120, successes: 70, errors: 50 },
    dht_nodes: 310, port: settings.port, free: 128e9, active: 2, queued: 1, disk_full: false, restart_needed: restart, change, encrypted: 12, nat_pmp: 0, down_limit: settings.down_limit, feeds: Object.fromEntries(settings.feeds.map((f, i) => [f.url, { checked: 1766000000, items: 40, error: i ? "can't reach it" : null }])), torrent: null, torrent_avg: 0,
  }),
  options: () => ({ priority: 0, down_limit: 0, up_limit: 0, manual_start: false }),
  set_options: () => {}, restart: () => location.reload(),
  set_file_priority: () => {}, watch: () => {}, quit: () => {}, open_download_page: () => {}, check_update: () => "0.3.0",
  set_shutdown: ({ on }) => { shutdown = on ? "armed" : "off"; },
  magnet: () => "magnet:?xt=urn:btih:…", show_files: () => {}, select_files: () => {},
};
const nothing = new Proxy({}, { get: () => async () => {} });
window.__TAURI__ = {
  core: { invoke: async (name, args) => fns[name](args) },
  window: { getCurrentWindow: () => nothing }, webview: { getCurrentWebview: () => nothing },
  dialog: { open: async () => null }, app: { getVersion: async () => "0.1.0" },
};
