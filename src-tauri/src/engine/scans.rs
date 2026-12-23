//! Virus scans of torrents and folders, and the look at a torrent before it's downloaded.

use super::*;
use crate::scan::{self, Finding, Report, Risk, Target};

const REPORTS: usize = 100;

#[derive(Default)]
pub(super) struct Scans {
    waiting: VecDeque<Target>,
    running: Option<Running>,
    pub(super) working: bool,
}

#[derive(Serialize, Clone)]
struct Running {
    key: String,
    name: String,
    file: String,
    done: usize,
    total: usize,
}

#[derive(Serialize)]
pub struct ScanState {
    antivirus: Option<&'static str>,
    running: Option<Running>,
    waiting: usize,
    reports: Vec<Report>,
}

/// Something the user has to decide.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Ask {
    Threat { key: String, name: String, finding: Finding },
    /// Only the risky files are here, and they were scanned.
    Rest { id: String, name: String, clean: bool },
}

#[derive(Serialize)]
pub struct CheckedFile {
    index: usize,
    name: String,
    size: u64,
    risk: Risk,
    why: &'static str,
}

#[derive(Serialize)]
pub struct Preview {
    name: String,
    size: u64,
    files: Vec<CheckedFile>,
}

/// A torrent that was looked at but not added, so its magnet link isn't looked up twice.
#[derive(Clone)]
pub(super) struct Looked {
    source: String,
    torrent: Vec<u8>,
    peers: Vec<SocketAddr>,
}

/// Which files of a checked torrent to download now, and which after the first are scanned.
#[derive(Default)]
pub(super) struct Pick {
    pub files: Vec<usize>,
    pub rest: Option<Vec<usize>>,
    pub peers: Vec<SocketAddr>,
    pub web_seeds: Vec<String>,
}

impl Engine {
    /// Reads a torrent's file list without adding it.
    pub async fn check(&self, source: &str) -> Result<Preview> {
        let source = source.trim();
        let torrent = if is_magnet(source) {
            Magnet::parse(source).context("this isn't a valid magnet link")?;
            AddTorrent::from_url(source)
        } else if source.starts_with("http://") || source.starts_with("https://") {
            AddTorrent::from_url(source)
        } else {
            AddTorrent::from_local_filename(source)?
        };
        let list = AddTorrentOptions { list_only: true, ..Default::default() };
        let look = self.session.add_torrent(torrent, Some(list));
        let AddTorrentResponse::ListOnly(info) = tokio::time::timeout(Duration::from_secs(120), look)
            .await
            .context("no peer sent the file list in time")??
        else {
            bail!("this torrent is already in your list");
        };
        if self.get(&info.info_hash.as_string()).is_ok() {
            bail!("this torrent is already in your list");
        }
        let files: Vec<_> = info
            .info
            .iter_file_details_ext()
            .enumerate()
            .filter(|(_, f)| !f.details.attrs().padding)
            .map(|(i, f)| (i, f.details.filename.to_pathbuf().to_string_lossy().into_owned(), f.details.len))
            .collect();
        let in_media = scan::mostly_media(files.iter().map(|(_, name, size)| (name.as_str(), *size)));
        let preview = Preview {
            name: info.info.name_or_else(|| info.info_hash.as_string()).into_owned(),
            size: files.iter().map(|f| f.2).sum(),
            files: files
                .into_iter()
                .map(|(index, name, size)| {
                    let (risk, why) = scan::name_risk(&name, in_media);
                    CheckedFile { index, name, size, risk, why }
                })
                .collect(),
        };
        *self.looked.lock().unwrap() = Some(Looked {
            source: source.to_owned(),
            torrent: info.torrent_bytes.to_vec(),
            peers: info.seen_peers,
        });
        Ok(preview)
    }

    /// Adds the torrent that was just checked, with only some of its files.
    pub async fn add_checked(
        &self,
        source: &str,
        save_dir: PathBuf,
        label: String,
        use_existing: bool,
        files: Vec<usize>,
        rest: Option<Vec<usize>>,
    ) -> Result<String> {
        if files.is_empty() {
            bail!("keep at least one file selected");
        }
        let looked = self.looked.lock().unwrap().clone();
        let looked = looked.filter(|l| l.source == source.trim()).context("check the torrent again")?;
        let save_dir = self.folder_for(save_dir, &label)?;
        let pick = Pick {
            files,
            rest,
            peers: looked.peers,
            web_seeds: magnet_web_seeds(&looked.source),
        };
        self.start_torrent(AddTorrent::from_bytes(looked.torrent), &save_dir, Some(label), use_existing, Some(pick))
            .await
    }

    /// The finished files of a torrent.
    fn target(&self, id: &str) -> Result<Target> {
        let t = self.get(id)?;
        let (progress, root) = (t.stats().file_progress, t.output_folder().to_owned());
        let only = t.only_files();
        let files: Vec<PathBuf> = t.with_metadata(|m| {
            let all = m.file_infos.iter().enumerate().filter(|(i, f)| {
                let wanted = only.as_ref().is_none_or(|o| o.contains(i));
                wanted && !f.attrs.padding && f.len > 0 && progress.get(*i) == Some(&f.len)
            });
            all.map(|(_, f)| root.join(&f.relative_filename)).collect()
        })?;
        if files.is_empty() {
            bail!("no file is finished yet");
        }
        let name = t.name().unwrap_or_else(|| id.to_owned());
        Ok(Target { id: Some(id.to_owned()), name, root, files: Some(files) })
    }

    /// Scans these torrents, or all of them when none is given.
    pub fn scan(self: &Arc<Self>, ids: Vec<String>) -> Result<()> {
        let all = ids.is_empty();
        let ids = if all {
            self.session.with_torrents(|ts| ts.map(|(_, t)| t.info_hash().as_string()).collect())
        } else {
            ids
        };
        let (targets, problems): (Vec<_>, Vec<_>) = ids.iter().map(|id| self.target(id)).partition(Result::is_ok);
        if targets.is_empty() {
            return Err(problems.into_iter().find_map(Result::err).filter(|_| !all).unwrap_or_else(|| anyhow::anyhow!("no file is finished yet")));
        }
        self.enqueue(targets.into_iter().flatten());
        Ok(())
    }

    pub fn scan_folder(self: &Arc<Self>, folder: PathBuf) -> Result<()> {
        if !folder.is_absolute() || !folder.is_dir() {
            bail!("folder not found");
        }
        let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
        self.enqueue([Target { id: None, name, root: folder, files: None }]);
        Ok(())
    }

    fn enqueue(self: &Arc<Self>, targets: impl IntoIterator<Item = Target>) {
        let mut state = self.lock();
        for t in targets {
            let key = t.key();
            state.scans.waiting.retain(|w| w.key() != key);
            state.scans.waiting.push_back(t);
        }
        if !std::mem::replace(&mut state.scans.working, true) {
            let engine = self.clone();
            tokio::task::spawn_blocking(move || engine.work());
        }
    }

    /// Scans what waits, one after the other.
    fn work(&self) {
        loop {
            let target = {
                let mut state = self.lock();
                state.scans.running = None;
                // Under the lock, so a stop can't fall between two scans.
                let stopped = self.scan_stop.swap(false, Relaxed);
                if stopped {
                    state.scans.waiting.clear();
                }
                let Some(t) = state.scans.waiting.pop_front() else {
                    state.scans.working = false;
                    return;
                };
                state.scans.running = Some(Running { key: t.key(), name: t.name.clone(), file: String::new(), done: 0, total: 0 });
                t
            };
            let report = scan::scan(&target, &self.scan_stop, |done, total, file| {
                if let Some(r) = &mut self.lock().scans.running {
                    let file = file.strip_prefix(&target.root).unwrap_or(file).to_string_lossy().into_owned();
                    (r.done, r.total, r.file) = (done.max(r.done), total, file);
                }
            });
            if let Some(report) = report {
                self.report(report);
            }
        }
    }

    pub(super) fn report(&self, mut report: Report) {
        report.time = now();
        let virus = report.findings.iter().any(|f| f.virus);
        let found = !report.findings.is_empty();
        let id = report.id.clone().filter(|id| self.get(id).is_ok());
        if virus && let Some(id) = &id {
            // Not shared with others while the user decides.
            if let Err(e) = tokio::runtime::Handle::current().block_on(self.pause(id)) {
                eprintln!("can't pause {id}: {e:#}");
            }
        }
        let name = report.name.clone();
        let mut waits = false;
        {
            let mut state = self.lock();
            if let Some(m) = id.and_then(|id| state.saved.torrents.get_mut(&id)) {
                m.log(match (&report.problem, virus, found) {
                    (_, true, _) => "Scan: a threat was found",
                    (_, _, true) => "Scan: a suspicious file was found",
                    (Some(_), ..) => "Scan: some files couldn't be scanned",
                    _ => "Scan: clean",
                });
                m.rest_scanned = m.rest.is_some();
                waits = m.rest_scanned;
            }
            let old = &mut state.saved.reports;
            // What the user decided to keep stays decided, as long as the file is the same.
            if let Some(before) = old.iter().find(|r| r.key == report.key) {
                for f in &mut report.findings {
                    f.kept = !f.sha256.is_empty() && before.findings.iter().any(|b| b.kept && b.file == f.file && b.sha256 == f.sha256);
                }
            }
            old.retain(|r| r.key != report.key);
            old.insert(0, report);
            old.truncate(REPORTS);
            self.save(&state);
        }
        if virus {
            self.tell(Event::Threat(name));
        } else if found {
            self.tell(Event::Suspicious(name));
        } else if waits {
            self.tell(Event::Scanned(name));
        }
    }

    pub fn stop_scan(&self) {
        let state = self.lock();
        if state.scans.working {
            self.scan_stop.store(true, Relaxed);
        }
    }

    pub fn scans(&self) -> ScanState {
        let state = self.lock();
        ScanState {
            antivirus: scan::antivirus(),
            running: state.scans.running.clone(),
            waiting: state.scans.waiting.len(),
            reports: state.saved.reports.clone(),
        }
    }

    pub fn clear_scans(&self) {
        let mut state = self.lock();
        // What still needs a decision stays.
        state.saved.reports.retain(|r| r.findings.iter().any(|f| !f.kept));
        self.save(&state);
    }

    /// The first thing the user has to decide.
    pub(super) fn ask(&self, state: &State) -> Option<Ask> {
        let threat = state.saved.reports.iter().find_map(|r| {
            let finding = r.findings.iter().find(|f| f.virus && !f.kept)?.clone();
            Some(Ask::Threat { key: r.key.clone(), name: r.name.clone(), finding })
        });
        threat.or_else(|| {
            state.saved.torrents.iter().filter(|(_, m)| m.rest_scanned).find_map(|(id, _)| {
                let report = state.saved.reports.iter().find(|r| r.key == *id);
                Some(Ask::Rest {
                    name: self.get(id).ok()?.name().unwrap_or_else(|| id.clone()),
                    id: id.clone(),
                    clean: report.is_some_and(|r| r.findings.is_empty() && r.problem.is_none()),
                })
            })
        })
    }

    /// Only files a scan found can be named here, so the window can't delete anything else.
    fn finding(&self, key: &str, file: &Path) -> Result<Report> {
        let state = self.lock();
        let report = state.saved.reports.iter().find(|r| r.key == key && r.findings.iter().any(|f| f.file == file));
        report.cloned().context("file not found")
    }

    pub fn finding_path(&self, key: &str, file: &Path) -> Result<PathBuf> {
        self.finding(key, file).map(|_| file.to_owned())
    }

    pub fn keep_finding(&self, key: &str, file: &Path) -> Result<()> {
        self.finding(key, file)?;
        let mut state = self.lock();
        for f in state.saved.reports.iter_mut().filter(|r| r.key == key).flat_map(|r| &mut r.findings) {
            f.kept |= f.file == file;
        }
        self.save(&state);
        Ok(())
    }

    /// Deletes a file a scan found. Its torrent stays paused and won't download it again.
    pub async fn delete_finding(&self, key: &str, file: &Path) -> Result<()> {
        let report = self.finding(key, file)?;
        let torrent = report.id.as_deref().and_then(|id| Some((id, self.get(id).ok()?)));
        if let Some((id, t)) = torrent {
            let folder = t.output_folder().to_owned();
            let index = t.with_metadata(|m| m.file_infos.iter().position(|f| folder.join(&f.relative_filename) == file))?;
            let count = t.with_metadata(|m| m.file_infos.len())?;
            let rest = self.lock().saved.torrents.get(id).and_then(|m| m.rest.clone());
            let mut keep: Vec<usize> = t.only_files().unwrap_or_else(|| (0..count).collect());
            keep.retain(|i| Some(*i) != index);
            if keep.is_empty() {
                keep = rest.clone().unwrap_or_default();
            }
            if keep.is_empty() {
                self.remove(id, true).await?;
            } else {
                // Added again without the file: that way its pieces are checked and known to be gone.
                let bytes = t.with_metadata(|m| m.torrent_bytes.clone())?;
                let hash = TorrentIdOrHash::parse(id)?;
                drop(t);
                self.session.delete(hash, false).await?;
                delete(file)?;
                let options = AddTorrentOptions {
                    overwrite: true,
                    output_folder: Some(folder.to_str().context("unsupported folder name")?.to_owned()),
                    only_files: Some(keep.clone()),
                    paused: true,
                    ..Default::default()
                };
                self.session.add_torrent(AddTorrent::from_bytes(bytes), Some(options)).await?;
                let mut state = self.lock();
                if let Some(m) = state.saved.torrents.get_mut(id) {
                    m.log("A file found by the scan was deleted");
                    if rest.as_ref() == Some(&keep) {
                        (m.rest, m.rest_scanned, m.finished) = (None, false, false);
                    }
                }
            }
        }
        delete(file)?;
        let mut state = self.lock();
        for r in state.saved.reports.iter_mut().filter(|r| r.key == key) {
            r.findings.retain(|f| f.file != file);
        }
        self.save(&state);
        Ok(())
    }

    /// The answer to `Ask::Rest`.
    pub async fn download_rest(self: &Arc<Self>, id: &str, yes: bool) -> Result<()> {
        let rest = {
            let mut state = self.lock();
            let m = state.saved.torrents.get_mut(id).context("torrent not found")?;
            m.rest_scanned = false;
            let rest = m.rest.take().filter(|_| yes);
            if rest.is_some() {
                (m.finished, m.seeding_stopped) = (false, false);
            }
            self.save(&state);
            rest
        };
        let Some(rest) = rest else { return Ok(()) };
        let t = self.get(id)?;
        t.wait_until_initialized().await?; // still checking right after a file was deleted
        let mut files = t.only_files().unwrap_or_default();
        files.extend(rest);
        self.select_files(id, files).await?;
        self.resume(id).await
    }
}

fn delete(file: &Path) -> Result<()> {
    match std::fs::remove_file(file) {
        // The antivirus may have been first.
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context("can't delete the file"),
        _ => Ok(()),
    }
}
