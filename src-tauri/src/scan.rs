//! Virus scans: the antivirus on this PC, plus our own look at names and first bytes.
//! The texts here are keys: the window shows them in the user's language.

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const PROGRAMS: &[&str] = &["exe", "msi", "msix", "appx", "dll", "sys", "cpl", "ocx", "deb", "rpm", "appimage", "apk", "jar", "run"];
/// What Windows runs on a double click and almost never belongs in a download.
const TRAPS: &[&str] = &["scr", "pif", "com", "lnk", "hta", "vbs", "vbe", "jse", "wsf", "wsh", "scf", "reg", "url", "chm", "gadget", "msc", "application", "settingcontent-ms", "library-ms"];
const SCRIPTS: &[&str] = &["bat", "cmd", "ps1", "js", "sh", "command", "desktop"];
const ARCHIVES: &[&str] = &["zip", "rar", "7z", "tar", "gz", "xz", "bz2", "zst", "cab", "ace", "arj", "iso", "img", "vhd", "vhdx"];
const MEDIA: &[&str] = &["mkv", "mp4", "avi", "mov", "webm", "wmv", "m4v", "ts", "mp3", "flac", "wav", "ogg", "m4a", "aac", "opus"];
const DOCUMENTS: &[&str] = &["pdf", "epub", "mobi", "txt", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "rtf", "nfo", "srt", "sub", "jpg", "jpeg", "png", "gif", "webp", "svg", "bmp"];
/// Files at once: the antivirus answers in about a tenth of a second.
#[cfg(windows)]
const AT_ONCE: usize = 4;

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    Fine,
    /// Normal for some downloads: worth a scan.
    Check,
    High,
}

pub struct Target {
    /// The torrent, or None for a folder the user picked.
    pub id: Option<String>,
    pub name: String,
    pub root: PathBuf,
    /// None: everything in `root`.
    pub files: Option<Vec<PathBuf>>,
}

impl Target {
    /// Names a target, so a new scan replaces the old report.
    pub fn key(&self) -> String {
        self.id.clone().unwrap_or_else(|| self.root.to_string_lossy().into_owned())
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Finding {
    pub file: PathBuf,
    /// Inside the torrent or folder.
    pub name: String,
    pub threat: String,
    pub by: String,
    pub sha256: String,
    /// Found by the antivirus. Otherwise only suspicious.
    pub virus: bool,
    pub kept: bool,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Report {
    pub key: String,
    pub id: Option<String>,
    pub name: String,
    pub time: u64,
    pub files: usize,
    pub clean: usize,
    pub findings: Vec<Finding>,
    /// Why some files couldn't be scanned.
    pub problem: Option<String>,
}

fn ext(name: &str) -> String {
    name.rsplit_once('.').map_or(String::new(), |(_, e)| e.trim().to_lowercase())
}

/// More than half of it is video or music.
pub fn mostly_media<'a>(files: impl Iterator<Item = (&'a str, u64)>) -> bool {
    let (mut media, mut all) = (0u128, 0u128);
    for (name, size) in files {
        all += size as u128;
        media += if MEDIA.contains(&ext(name).as_str()) { size as u128 } else { 0 };
    }
    media * 2 > all
}

/// What a file name alone gives away.
pub fn name_risk(name: &str, in_media: bool) -> (Risk, &'static str) {
    // These turn text around: "gpj.exe" can be shown as "exe.jpg".
    if name.contains(['\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '\u{200e}', '\u{200f}']) {
        return (Risk::High, "Hidden characters disguise its real type");
    }
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let e = ext(name);
    let is = |list: &[&str]| list.contains(&e.as_str());
    let runs = is(PROGRAMS) || is(TRAPS) || is(SCRIPTS);
    let stem = &name[..name.len() - name.rsplit_once('.').map_or(0, |(_, e)| e.len() + 1)];
    if runs {
        let inner = ext(stem);
        if MEDIA.contains(&inner.as_str()) || DOCUMENTS.contains(&inner.as_str()) {
            return (Risk::High, "A program that pretends to be a video or document");
        }
        if stem.contains("     ") {
            return (Risk::High, "Spaces hide that it is a program");
        }
    }
    if is(TRAPS) {
        return (Risk::High, "A file type often used to spread viruses");
    }
    if runs && in_media {
        return (Risk::High, "A program in a video or music torrent");
    }
    if is(SCRIPTS) {
        return (Risk::Check, "A script: it can run commands on your PC");
    }
    if runs {
        return (Risk::Check, "A program: scan it before you open it");
    }
    if in_media && is(ARCHIVES) {
        return (Risk::Check, "An archive in a video or music torrent");
    }
    (Risk::Fine, "Nothing unusual")
}

/// What the first bytes give away, for a file whose name looked harmless.
fn content_risk(name: &str, head: &[u8]) -> Option<&'static str> {
    let e = ext(name);
    let e = e.as_str();
    let harmless = MEDIA.contains(&e) || DOCUMENTS.contains(&e) || ARCHIVES.contains(&e);
    // Text can start with "MZ" too: a real program has zeros or control bytes right after.
    let program = (head.starts_with(b"MZ") && head.iter().take(64).any(|b| *b == 0)) || head.starts_with(b"\x7fELF");
    let shortcut = head.starts_with(b"\x4c\0\0\0\x01\x14\x02\0");
    if harmless && (program || shortcut) {
        return Some("Its contents are a program, but its name says otherwise");
    }
    let locked_zip = head.starts_with(b"PK\x03\x04") && head.get(6).is_some_and(|flags| flags & 1 == 1);
    locked_zip.then_some("A password-protected archive: its contents can't be scanned")
}

/// All files in a folder. Links aren't followed.
fn walk(root: &Path, stop: &AtomicBool) -> Vec<PathBuf> {
    let (mut dirs, mut files) = (vec![root.to_owned()], vec![]);
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if stop.load(Relaxed) {
                return files;
            }
            match entry.file_type() {
                Ok(t) if t.is_dir() => dirs.push(entry.path()),
                Ok(t) if t.is_file() => files.push(entry.path()),
                _ => {}
            }
        }
    }
    files
}

fn sha256(file: &Path) -> String {
    let hash = || -> std::io::Result<String> {
        let (mut f, mut h, mut buf) = (File::open(file)?, Sha256::new(), vec![0; 1 << 16]);
        loop {
            match f.read(&mut buf)? {
                0 => return Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect()),
                n => h.update(&buf[..n]),
            }
        }
    };
    hash().unwrap_or_default()
}

/// Scans a target. None when it was stopped. `progress` gets files done, all files and a name.
pub fn scan(target: &Target, stop: &AtomicBool, progress: impl Fn(usize, usize, &Path) + Sync) -> Option<Report> {
    let files = target.files.clone().unwrap_or_else(|| walk(&target.root, stop));
    let total = files.len();
    let relative = |f: &Path| f.strip_prefix(&target.root).unwrap_or(f).to_string_lossy().into_owned();
    let sizes: Vec<(String, u64)> = files.iter().map(|f| (relative(f), f.metadata().map_or(0, |m| m.len()))).collect();
    // A folder is a mix of things: only a torrent says what it is.
    let in_media = target.id.is_some() && mostly_media(sizes.iter().map(|(n, s)| (n.as_str(), *s)));
    let answers = antivirus_scan(&files, stop, &|done, file| progress(done, total, file));
    if stop.load(Relaxed) {
        return None;
    }
    let mut report = Report {
        key: target.key(),
        id: target.id.clone(),
        name: target.name.clone(),
        files: total,
        ..Default::default()
    };
    for ((file, (name, _)), answer) in files.iter().zip(&sizes).zip(answers) {
        let mut head = vec![];
        let opened = File::open(file).and_then(|f| f.take(512).read_to_end(&mut head));
        // ERROR_VIRUS_INFECTED, ERROR_VIRUS_DELETED: the antivirus stepped in first.
        let blocked = cfg!(windows) && matches!(opened.as_ref().err().and_then(|e| e.raw_os_error()), Some(225 | 226));
        let virus = match answer {
            Ok(Some(found)) => Some(found),
            _ if blocked => Some("Blocked by the antivirus on this PC".into()),
            Ok(None) => None,
            Err(why) => {
                report.problem.get_or_insert(why);
                None
            }
        };
        let (risk, why) = name_risk(name, in_media);
        let own = (risk == Risk::High).then_some(why).or_else(|| content_risk(name, &head));
        let is_virus = virus.is_some();
        if let Some(threat) = virus.or(own.map(String::from)) {
            report.findings.push(Finding {
                file: file.clone(),
                name: name.clone(),
                threat,
                by: if is_virus { antivirus().unwrap_or("Antivirus") } else { "Torrent Enchanted" }.into(),
                sha256: sha256(file),
                virus: is_virus,
                kept: false,
            });
        } else {
            report.clean += 1;
        }
    }
    if report.problem.is_some() {
        // Without the antivirus "clean" would be a guess.
        report.clean = 0;
    }
    Some(report)
}

/// Runs a program to its end, or kills it when the scan is stopped.
fn run(command: &mut Command, stop: &AtomicBool) -> Result<(Option<i32>, String), String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().ok_or("no output")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = vec![];
        let _ = out.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let code = loop {
        if stop.load(Relaxed) {
            let _ = child.kill();
        }
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(e.to_string()),
        }
    };
    Ok((code, reader.join().unwrap_or_default()))
}

#[cfg(windows)]
fn defender() -> PathBuf {
    let programs = std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into());
    PathBuf::from(programs).join(r"Windows Defender\MpCmdRun.exe")
}

/// The antivirus this PC has that we can ask.
#[cfg(windows)]
pub fn antivirus() -> Option<&'static str> {
    defender().is_file().then_some("Microsoft Defender")
}

#[cfg(windows)]
fn antivirus_scan(files: &[PathBuf], stop: &AtomicBool, progress: &(dyn Fn(usize, &Path) + Sync)) -> Vec<Result<Option<String>, String>> {
    use std::{os::windows::process::CommandExt, sync::{Mutex, atomic::AtomicUsize}};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let answers = Mutex::new(vec![Err("this file wasn't scanned".to_owned()); files.len()]);
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|threads| {
        for _ in 0..AT_ONCE.min(files.len()) {
            threads.spawn(|| {
                while let Some((i, file)) = { let i = next.fetch_add(1, Relaxed); files.get(i).map(|f| (i, f)) } {
                    if stop.load(Relaxed) {
                        return;
                    }
                    progress(done.load(Relaxed), file);
                    let mut c = Command::new(defender());
                    // It can't find paths with "/", hence absolute().
                    // Only looks: what happens to the file is the user's choice.
                    c.args(["-Scan", "-ScanType", "3", "-DisableRemediation", "-File"]).arg(std::path::absolute(file).unwrap_or_else(|_| file.clone())).creation_flags(CREATE_NO_WINDOW);
                    let answer = run(&mut c, stop).and_then(|(code, out)| read_defender(code, &out));
                    answers.lock().unwrap()[i] = answer;
                    progress(done.fetch_add(1, Relaxed) + 1, file);
                }
            });
        }
    });
    answers.into_inner().unwrap()
}

/// Defender ends with 0 when a file is clean. 2 is a threat, but also "couldn't scan".
#[cfg(any(windows, test))]
fn read_defender(code: Option<i32>, out: &str) -> Result<Option<String>, String> {
    let threat = out.lines().find_map(|l| Some(l.strip_prefix("Threat ")?.split_once(':')?.1.trim().to_owned()));
    match (threat, code) {
        (Some(name), _) => Ok(Some(name)),
        (None, Some(0)) => Ok(None),
        _ => Err("Microsoft Defender couldn't scan it. It may be turned off, or another antivirus is in charge".into()),
    }
}

#[cfg(target_os = "linux")]
pub fn antivirus() -> Option<&'static str> {
    ["/usr/bin/clamscan", "/usr/local/bin/clamscan"].iter().any(|p| Path::new(p).is_file()).then_some("ClamAV")
}

/// ClamAV takes long to start, so it gets all files at once.
#[cfg(target_os = "linux")]
fn antivirus_scan(files: &[PathBuf], stop: &AtomicBool, progress: &(dyn Fn(usize, &Path) + Sync)) -> Vec<Result<Option<String>, String>> {
    let all = |why: &str| vec![Err(why.to_owned()); files.len()];
    let Some(first) = files.first() else { return vec![] };
    if antivirus().is_none() {
        return all("no antivirus was found. Install ClamAV to scan contents");
    }
    progress(0, first);
    let mut c = Command::new("clamscan");
    if std::env::var_os("APPIMAGE").is_some() {
        c.env_remove("LD_LIBRARY_PATH"); // the AppImage's own libraries would break it
    }
    // shortcut: as arguments, about 2 MB fits. Use --file-list when folders with more matter.
    c.args(["--no-summary", "--infected", "--stdout", "--"]).args(files);
    match run(&mut c, stop) {
        Ok((Some(0 | 1), out)) => files.iter().map(|f| Ok(read_clamav(f, &out))).collect(),
        Ok(_) => all("ClamAV couldn't scan it. Its virus list may be missing. Run freshclam"),
        Err(e) => all(&e),
    }
}

#[cfg(any(target_os = "linux", test))]
fn read_clamav(file: &Path, out: &str) -> Option<String> {
    let start = format!("{}: ", file.display());
    // A threat name has no ": ", but another file's name may.
    let threats = out.lines().filter_map(|l| l.strip_prefix(&start)?.strip_suffix(" FOUND"));
    threats.filter(|t| !t.contains(": ")).map(String::from).next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_lie() {
        use Risk::*;
        for (name, media, risk) in [
            ("clip.mp4.exe", false, High), ("Invoice.pdf .scr", false, High), ("photo\u{202e}gpj.exe", false, High),
            ("film.mkv                    .exe", false, High), ("Readme.txt.lnk", false, High), ("codec.exe", true, High),
            ("song.VBS", false, High), ("setup.exe", false, Check), ("install.sh", false, Check), ("extras.zip", true, Check),
            ("extras.zip", false, Fine), ("film.2160p.mkv", true, Fine), ("ubuntu-24.04.4.iso", false, Fine), ("no extension", true, Fine), ("a.exe/film.mkv", true, Fine), ("in/clip.mp4.exe", false, High), ("", false, Fine), (".", false, Fine),
        ] {
            assert_eq!(name_risk(name, media).0, risk, "{name}");
        }
        assert!(mostly_media([("a.mkv", 9), ("b.exe", 1)].into_iter()));
        assert!(!mostly_media([("a.mkv", 1), ("b.iso", 9)].into_iter()));
    }

    #[test]
    fn contents_that_lie() {
        assert!(content_risk("film.mkv", b"MZ\x90\0\x03\0\0\0").is_some());
        assert!(content_risk("photo.jpg", b"\x7fELF\x02").is_some());
        assert!(content_risk("setup.exe", b"MZ\x90\0\x03\0\0\0").is_none());
        assert!(content_risk("notes.txt", b"MZ is how programs start").is_none());
        assert!(content_risk("a.zip", b"PK\x03\x04\x14\0\x01\0").is_some());
        assert!(content_risk("a.zip", b"PK\x03\x04\x14\0\0\0").is_none());
        assert!(content_risk("a.zip", b"PK").is_none());
    }

    #[test]
    fn antivirus_answers() {
        let found = "Scan starting...\r\nScanning C:\\a.exe found 1 threats.\r\n\r\n<==LIST OF DETECTED THREATS==>\r\n---- Threat information ----\r\nThreat                  : Virus:DOS/EICAR_Test_File\r\nResources               : 1 total\r\n    file                : C:\\a.exe\r\n";
        assert_eq!(read_defender(Some(2), found), Ok(Some("Virus:DOS/EICAR_Test_File".into())));
        assert_eq!(read_defender(Some(0), "Scanning C:\\a found no threats."), Ok(None));
        assert!(read_defender(Some(2), "CmdTool: Failed with hr = 0x80508023.").is_err());
        assert!(read_defender(None, "").is_err());
        let out = "/a b/x: y.exe: Win.Test.EICAR_HDB-1 FOUND\n";
        assert_eq!(read_clamav(Path::new("/a b/x: y.exe"), out), Some("Win.Test.EICAR_HDB-1".into()));
        assert_eq!(read_clamav(Path::new("/a b/x"), out), None);
    }

    /// With the real antivirus: TE_SCAN=<folder> cargo test real_antivirus -- --ignored --nocapture
    #[test]
    #[ignore = "needs a folder"]
    fn real_antivirus() {
        let root = PathBuf::from(std::env::var("TE_SCAN").unwrap());
        let target = Target { id: None, name: "real".into(), root, files: None };
        let started = std::time::Instant::now();
        let r = scan(&target, &AtomicBool::new(false), |_, _, _| {}).unwrap();
        println!("{} files, {} clean, {:?}, {:.1?}", r.files, r.clean, r.problem, started.elapsed());
        for f in r.findings {
            println!("{} | {} | {} | {}", f.name, f.threat, f.by, f.sha256);
        }
    }

    #[test]
    fn a_folder_is_scanned() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("in")).unwrap();
        std::fs::write(dir.path().join("in/good.txt"), "hello").unwrap();
        std::fs::write(dir.path().join("film.mkv"), b"MZ\x90\0\x03\0\0\0").unwrap();
        let target = Target { id: None, name: "x".into(), root: dir.path().into(), files: None };
        let last = std::sync::Mutex::new((0, 0));
        let r = scan(&target, &AtomicBool::new(false), |done, all, _| *last.lock().unwrap() = (done, all)).unwrap();
        assert_eq!((r.files, r.findings.len()), (2, 1));
        assert_eq!((r.findings[0].name.as_str(), r.findings[0].virus, r.findings[0].sha256.len()), ("film.mkv", false, 64));
        // Without an antivirus nothing is called clean.
        assert_eq!(r.clean, if r.problem.is_some() { 0 } else { 1 });
        assert!(scan(&target, &AtomicBool::new(true), |_, _, _| {}).is_none());
    }
}
