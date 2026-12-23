# Torrent Enchanted

A fast, quiet torrent app for Windows and Linux, written in Rust: a [Tauri](https://tauri.app) window around the [librqbit](https://github.com/ikatson/rqbit) engine. No ads, no account, no tracking.

**[Download](https://github.com/Reanexx/torrent-enchanted/releases/latest)**

| File | For |
|---|---|
| `x64-setup.exe` | Windows 10 and 11. The usual choice, no admin rights needed |
| `windows-x64-portable.zip` | Windows without installing: unzip and run. Settings stay in its own folder |
| `x64_en-US.msi` | Windows, for all users of the PC |
| `amd64.AppImage` | Any recent Linux, without installing: make it executable and run |
| `amd64.deb` | Debian, Ubuntu, Mint |
| `x86_64.rpm` | Fedora, openSUSE |

The files with `arm64` or `aarch64` in the name are for ARM computers. Nothing is code-signed, so Windows SmartScreen warns the first time.

The portable app needs Microsoft's WebView2, which Windows 11 and up-to-date Windows 10 already have. It doesn't open magnet links from the browser on its own, and it can't run at the same time as the installed app.

## What it does

- Magnet links and torrent files, DHT, peer exchange, local discovery, TCP and uTP
- Web seeds, encrypted connections, UPnP and NAT-PMP
- Play a video or song while it downloads, in your own player
- Priority for torrents and for single files, download queue, seeding goals
- Speed limits, also by time of day
- RSS feeds with word filters, a watched folder, a folder per label
- Virus scan with the antivirus on your PC (Microsoft Defender, or ClamAV on Linux), plus a look at risky files before anything is downloaded
- Status of every tracker, live diagnostics and likely causes of low speed
- System tray, notifications, turning the PC off when done
- English, Chinese, Hindi, Spanish, Arabic, French and Turkish

The app contacts GitHub once at start to see if there's a newer version. You can turn that off in Settings.

## Speed

Measured with the tests in this repository on 23 December 2026: 1 GB, every piece checked against its hash, none failed.

| Test | Runs | Typical |
|---|---|---|
| From 8 seeds at once, 16 MB pieces | 732, 720, 728 MB/s | **728 MB/s** (5.8 Gbps) |
| From 1 seed, 1 MB pieces | 235, 212, 212, 216 MB/s | **214 MB/s** (1.7 Gbps) |
| From 1 seed, encrypted connections only | 171, 168, 168 MB/s | **168 MB/s** (1.3 Gbps) |

Read these numbers for what they are. The seeds and the download run on the same PC (Ryzen 7 9700X, 32 GB of memory, WD Green SN3000 SSD, Windows 11), so they show what the app itself can handle, without a network in between. Your real speed depends on your connection, the seeds and your drive. Other torrent apps weren't measured.

Try it on your own PC:

```powershell
$env:TE_TEST_MB = 1024
cargo test --manifest-path src-tauri/Cargo.toml many_seeds -- --nocapture
cargo test --manifest-path src-tauri/Cargo.toml two_engines -- --nocapture
$env:TE_ENCRYPTION = "require"   # then run two_engines again for encrypted connections
```

## Build it yourself

You need [Rust](https://rustup.rs), [Node.js](https://nodejs.org) and the [Tauri requirements](https://tauri.app/start/prerequisites/) for your system.

```powershell
npm install
npm run dev       # the real app
npm run preview   # UI only with fake torrents, http://localhost:5178 (?stress, ?empty, ?live, ?off)
npm test          # includes downloads between engines on your own PC; prints the speed
npm run build     # app and packages for the system you're on
```

GitHub Actions tests and builds every package (`.github/workflows/build.yml`). Pushing a tag like `v0.2.0` makes a draft release with them.


| Where | What |
|---|---|
| `src-tauri/src/scan.rs` | Virus scans: runs the antivirus, checks names and first bytes. |
| `src-tauri/src/engine.rs` | Torrents, settings, history, feeds, watched folder. No UI code. |
| `src-tauri/src/main.rs` | Window, tray, notifications, commands the UI can call |
| `src-tauri/src/platform.rs` | What Windows and Linux do differently |
| `src-tauri/src/watch.rs` | Playing a file while it downloads |
| `src-tauri/src/feed.rs` | Reading RSS and Atom |
| `src-tauri/src/natpmp.rs` | Opening the port with NAT-PMP |
| `ui/` | The interface: plain HTML, CSS and JS |
| `dev/` | Browser preview with fake torrents |
| `vendor/` | Changed copies of three rqbit libraries, see below |

## Contributing

Bug reports and pull requests are welcome. Please run `npm test` first, and check UI changes with `npm run preview` and `?stress`, which has very long names and numbers.

Known gaps: no BitTorrent v2-only torrents, no control from a phone, no macOS version.

## License

[Apache License 2.0](LICENSE).

`vendor/librqbit`, `vendor/tracker-comms` and `vendor/core` are librqbit, librqbit-tracker-comms and librqbit-core 9.1.0 by Igor Katson and the rqbit contributors, also under Apache 2.0. Changed here: rarest-first piece picking and file priorities (`piece_tracker.rs`), encryption (`mse.rs`), web seeds (`web_seed.rs`), run-time switches and counters (`tuning.rs`), tracker status (`status.rs`), safe file names and size checks (`core/src/torrent_metainfo.rs`), keeping torrents out of the home network (`net_guard.rs`), and the code that connects them.

Only download and share what you have the right to.
