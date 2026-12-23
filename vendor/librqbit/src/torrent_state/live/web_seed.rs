//! Torrent Enchanted addition: web seeds (BEP 19). A plain web server that has the torrent's
//! files is one more source of pieces. Everything it sends goes through the same piece check
//! as data from peers. The server must support Range requests.

use std::{
    net::SocketAddr,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};

use anyhow::{Context, bail};
use bencode::BencodeValue;
use buffers::ByteBuf;
use bytes::BytesMut;
use librqbit_core::lengths::ValidPieceIndex;
use parking_lot::Mutex;
use peer_binary_protocol::Piece;
use tokio::time::timeout;
use tracing::{debug, debug_span};
use url::Url;

use super::{AtomicPeerCounters, TorrentStateLive, write_to_disk};
use crate::{
    piece_tracker::{AcquireRequest, AcquireResult},
};

/// Kept low on purpose: a web server isn't a swarm.
const MAX_SEEDS: usize = 4;
const CONNECTIONS: usize = 3;
/// Neighbouring pieces fetched with one request, so small pieces don't each cost a round trip.
const REQUEST_BYTES: u64 = 4 * 1024 * 1024;
const SILENCE: Duration = Duration::from_secs(30);
const MAX_BAD_PIECES: u32 = 2;

#[derive(Debug)]
pub struct WebSeed {
    pub url: Url,
    pub bytes: AtomicU64,
    /// Given up on, for example because the file isn't there. `error` says why.
    pub stopped: AtomicBool,
    error: Mutex<Option<String>>,
    bad_pieces: AtomicU32,
}

impl WebSeed {
    pub fn error(&self) -> Option<String> {
        self.error.lock().clone()
    }

    /// Trying again won't help.
    fn stop(&self, why: String) -> anyhow::Error {
        self.stopped.store(true, Relaxed);
        anyhow::anyhow!(why)
    }
}

/// The web seeds listed in a .torrent file.
pub fn web_seeds_in(torrent: &[u8]) -> Vec<String> {
    let Ok(BencodeValue::Dict(d)) = bencode::dyn_from_bytes::<ByteBuf>(torrent) else {
        return vec![];
    };
    let text = |v: &BencodeValue<ByteBuf<'_>>| match v {
        BencodeValue::Bytes(b) => std::str::from_utf8(b.as_ref()).ok().map(str::to_owned),
        _ => None,
    };
    match d.get(&ByteBuf(b"url-list")) {
        Some(BencodeValue::List(l)) => l.iter().filter_map(text).collect(),
        Some(one) => text(one).into_iter().collect(),
        None => vec![],
    }
}

/// Where a file is on the server: the address itself for a single file, else
/// address/torrent name/path. An address that ends with a slash is always a folder.
/// `file` is the path as the torrent has it, which may differ from the name on this drive.
fn file_url(base: &Url, name: &str, single: bool, file: &[String]) -> Option<Url> {
    if single && !base.path().ends_with('/') {
        return Some(base.clone());
    }
    let mut url = base.clone();
    {
        let mut path = url.path_segments_mut().ok()?;
        path.pop_if_empty();
        if !single {
            path.push(name);
        }
        path.extend(file);
    }
    Some(url)
}

impl TorrentStateLive {
    pub fn web_seeds(&self) -> Vec<Arc<WebSeed>> {
        self.web_seeds.lock().clone()
    }

    /// Does nothing when this run already has its web seeds.
    pub fn start_web_seeds(self: &Arc<Self>, urls: Vec<Url>) {
        let mut list = self.web_seeds.lock();
        if !list.is_empty() {
            return;
        }
        for (i, url) in urls.into_iter().filter(crate::may_ask).take(MAX_SEEDS).enumerate() {
            let seed = Arc::new(WebSeed {
                url,
                bytes: Default::default(),
                stopped: Default::default(),
                error: Default::default(),
                bad_pieces: Default::default(),
            });
            list.push(seed.clone());
            for c in 0..CONNECTIONS {
                // Piece owners are socket addresses. No real peer can have 0.0.0.0.
                let port = u16::try_from(i * CONNECTIONS + c + 1).unwrap();
                let owner = SocketAddr::from(([0, 0, 0, 0], port));
                let (state, seed) = (self.clone(), seed.clone());
                self.spawn(
                    debug_span!(parent: self.shared.span.clone(), "web_seed", url = %seed.url),
                    format!("[{}]web_seed", self.shared.id),
                    async move { state.run_web_seed(&seed, owner).await },
                );
            }
        }
    }

    async fn run_web_seed(&self, seed: &WebSeed, owner: SocketAddr) -> crate::Result<()> {
        let mut wait = 10;
        while !seed.stopped.load(Relaxed) {
            let new_pieces = self.new_pieces_notify.notified();
            let pieces = self.reserve_for_web_seed(owner)?;
            if pieces.is_empty() {
                let _ = timeout(Duration::from_secs(5), new_pieces).await;
                continue;
            }
            let result = self.fetch_from_web_seed(seed, owner, &pieces).await;
            // After a success nothing is left to release, unless a peer took a piece over.
            if self
                .lock_write("web seed release")
                .get_pieces_mut()?
                .release_pieces_owned_by(owner)
                > 0
            {
                self.new_pieces_notify.notify_waiters();
            }
            match result {
                Ok(()) => {
                    *seed.error.lock() = None;
                    wait = 10;
                }
                Err(e) => {
                    debug!("web seed: {e:#}");
                    *seed.error.lock() = Some(format!("{e:#}"));
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                    wait = (wait * 2).min(600);
                }
            }
        }
        Ok(())
    }

    /// The next piece this torrent wants, plus wanted pieces of the same priority right after it.
    fn reserve_for_web_seed(&self, owner: SocketAddr) -> crate::Result<Vec<ValidPieceIndex>> {
        let mut g = self.lock_write("web seed reserve");
        let availability = self.piece_availability.read();
        let ranks = self.piece_ranks.read();
        let super::TorrentStateLocked {
            pieces,
            file_priorities,
            ..
        } = &mut **g;
        let pieces = pieces.as_mut().ok_or(crate::Error::ChunkTrackerEmpty)?;
        let AcquireResult::Reserved(first) = pieces.acquire_piece(AcquireRequest {
            peer: owner,
            peer_avg_time: None,
            priority_pieces: self.streams.iter_next_pieces(&self.lengths),
            file_priorities,
            file_infos: &self.metadata.file_infos,
            availability: &availability,
            ranks: &ranks,
            peer_has_piece: |_| true,
            can_steal: |_| false,
        }) else {
            return Ok(vec![]);
        };
        let mut run = vec![first];
        let mut bytes = self.lengths.piece_length(first) as u64;
        let rank = |p: ValidPieceIndex| ranks.get(p.get() as usize);
        while bytes < REQUEST_BYTES
            && let Some(next) = self.lengths.validate_piece_index(run[run.len() - 1].get() + 1)
            && rank(next) == rank(first)
            && pieces.try_reserve(next, owner)
        {
            bytes += self.lengths.piece_length(next) as u64;
            run.push(next);
        }
        Ok(run)
    }

    /// `pieces` are neighbours, so together they are one range of the torrent.
    async fn fetch_from_web_seed(
        &self,
        seed: &WebSeed,
        owner: SocketAddr,
        pieces: &[ValidPieceIndex],
    ) -> anyhow::Result<()> {
        let session = self.shared.session.upgrade().context("session is dead")?;
        let client = session.public_client.clone();
        let start = self.lengths.piece_offset(pieces[0]);
        let size: u64 = pieces.iter().map(|p| self.lengths.piece_length(*p) as u64).sum();
        let wanted = start..start + size;
        let files = &self.metadata.file_infos;
        let name = self.metadata.info.name().map(|n| n.into_owned()).unwrap_or_default();

        let counters = AtomicPeerCounters::default();
        // Collected: a lazy iterator held across the awaits below doesn't compile as a task.
        let mut chunks = vec![];
        for p in pieces {
            chunks.extend(self.lengths.iter_chunk_infos(*p));
        }
        let mut chunks = chunks.into_iter().peekable();
        let mut buf = BytesMut::new();
        for (f, details) in files.iter().zip(self.metadata.info.iter_file_details()) {
            let part: Range<u64> = wanted.start.max(f.offset_in_torrent)
                ..wanted.end.min(f.offset_in_torrent + f.len);
            if part.is_empty() {
                continue;
            }
            let mut left = part.end - part.start;
            let mut response = None;
            if !f.attrs.padding {
                let from = part.start - f.offset_in_torrent;
                let url = file_url(&seed.url, &name, files.len() == 1, &details.filename.to_vec()).context("bad address")?;
                let request = client
                    .get(url)
                    .header("Range", format!("bytes={from}-{}", from + left - 1))
                    .header("Accept-Encoding", "identity");
                let r = timeout(SILENCE, request.send()).await.context("no answer")??;
                match r.status().as_u16() {
                    206 => {}
                    // The whole file is what we asked for anyway.
                    200 if left == f.len => {}
                    200 => return Err(seed.stop("the server doesn't support Range requests".into())),
                    code @ (401 | 403 | 404 | 410 | 416) => {
                        return Err(seed.stop(format!("the server answered {code}")));
                    }
                    code => bail!("the server answered {code}"),
                }
                response = Some(r);
            }
            while left > 0 {
                let before = buf.len();
                match &mut response {
                    // Padding between files is zeros and never on the server.
                    None => buf.resize(before + left.min(16384) as usize, 0),
                    Some(r) => {
                        let data = timeout(SILENCE, r.chunk()).await.context("no data")??;
                        let data = data.context("the server closed the connection early")?;
                        buf.extend_from_slice(&data[..data.len().min(left as usize)]);
                    }
                }
                left -= (buf.len() - before) as u64;
                while let Some(chunk) = chunks.next_if(|c| buf.len() >= c.size as usize) {
                    let size = chunk.size.try_into()?;
                    self.ratelimits.prepare_for_download(size).await?;
                    session.ratelimits.prepare_for_download(size).await?;
                    let data = buf.split_to(chunk.size as usize);
                    let bytes = chunk.size as u64;
                    seed.bytes.fetch_add(bytes, Relaxed);
                    self.stats.fetched_bytes.fetch_add(bytes, Relaxed);
                    self.session_stats.counters.fetched_bytes.fetch_add(bytes, Relaxed);
                    let piece = Piece::from_data(chunk.piece_index.get(), chunk.offset, &data);
                    self.shared
                        .spawner
                        .block_in_place_with_semaphore(|| {
                            write_to_disk(self, owner, &counters, &piece, &chunk)
                        })
                        .await
                        .map_err(|e| {
                            if seed.bad_pieces.fetch_add(1, Relaxed) + 1 >= MAX_BAD_PIECES {
                                seed.stop("the server's file doesn't match the torrent".into())
                            } else {
                                e
                            }
                        })?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_lists() {
        let file = |name: &str| -> Vec<String> { name.split('/').map(Into::into).collect() };
        let url = |base: &str, single, f: &str| {
            file_url(&base.parse().unwrap(), "My Files", single, &file(f)).unwrap().to_string()
        };
        assert_eq!(url("http://a.b/x.iso", true, "y.iso"), "http://a.b/x.iso");
        assert_eq!(url("http://a.b/d/", true, "y #1.iso"), "http://a.b/d/y%20%231.iso");
        assert_eq!(url("http://a.b/d", false, "s/y.iso"), "http://a.b/d/My%20Files/s/y.iso");
        assert_eq!(url("http://a.b/d/", true, "a: b"), "http://a.b/d/a:%20b");

        assert_eq!(web_seeds_in(b"d8:url-list3:abce"), ["abc"]);
        assert_eq!(web_seeds_in(b"d8:url-listl1:a1:bee"), ["a", "b"]);
        assert!(web_seeds_in(b"d1:a1:be").is_empty());
    }
}
