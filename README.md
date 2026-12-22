# Torrent Enchanted

A fast, quiet torrent app for Windows, written in Rust: a [Tauri](https://tauri.app) window around the [librqbit](https://github.com/ikatson/rqbit) engine. No ads, no account, no tracking.

**[Download the installer](https://github.com/Reanexx/torrent-enchanted/releases/latest)** (Windows 10 and 11). It isn't code-signed, so Windows SmartScreen warns the first time.

## What it does

- Magnet links and torrent files, DHT, peer exchange, local discovery, TCP and uTP
- Web seeds, encrypted connections, UPnP and NAT-PMP
- Play a video or song while it downloads, in your own player
- Priority for torrents and for single files, download queue, seeding goals
- Speed limits, also by time of day
- RSS feeds with word filters, a watched folder, a folder per label
- Status of every tracker, live diagnostics and likely causes of low speed
- System tray, Windows notifications, turning the PC off when done

The app contacts GitHub once at start to see if there's a newer version. You can turn that off in Settings.

## Build it yourself

You need [Rust](https://rustup.rs), [Node.js](https://nodejs.org) and the [Tauri requirements for Windows](https://tauri.app/start/prerequisites/#windows).

```powershell
npm install
npm run dev       # the real app
npm run preview   # UI only with fake torrents, http://localhost:5178 (?stress, ?empty, ?live, ?off)
npm test          # includes downloads between engines on your own PC; prints the speed
npm run build     # app and installer
```

Set `TE_ENCRYPTION=require` to run the download test over encrypted connections.

| Where | What |
|---|---|
| `src-tauri/src/engine.rs` | Torrents, settings, history, feeds, watched folder. No UI code. |
| `src-tauri/src/main.rs` | Window, tray, notifications, commands the UI can call |
| `src-tauri/src/watch.rs` | Playing a file while it downloads |
| `src-tauri/src/feed.rs` | Reading RSS and Atom |
| `src-tauri/src/natpmp.rs` | Opening the port with NAT-PMP |
| `ui/` | The interface: plain HTML, CSS and JS |
| `dev/` | Browser preview with fake torrents |
| `vendor/` | Changed copies of two rqbit libraries, see below |

## Contributing

Bug reports and pull requests are welcome. Please run `npm test` first, and check UI changes with `npm run preview` and `?stress`, which has very long names and numbers.

Known gaps: no BitTorrent v2-only torrents, no control from a phone yet, Windows only.

## License

[Apache License 2.0](LICENSE).

`vendor/librqbit` and `vendor/tracker-comms` are librqbit 9.1.0 and librqbit-tracker-comms 9.1.0 by Igor Katson and the rqbit contributors, also under Apache 2.0. Changed here: rarest-first piece picking and file priorities (`piece_tracker.rs`), encryption (`mse.rs`), web seeds (`web_seed.rs`), run-time switches and counters (`tuning.rs`), tracker status (`status.rs`), and the code that connects them.

Only download and share what you have the right to.
