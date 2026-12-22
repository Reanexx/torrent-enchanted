//! Torrent Enchanted addition: how each tracker answered last, for the UI.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use librqbit_core::hash_id::Id20;
use url::Url;

#[derive(Clone, Debug)]
pub struct Status {
    /// Peers in the last good answer, or what went wrong.
    pub result: Result<usize, String>,
    pub at: Instant,
    /// When it's asked again, if known.
    pub next: Option<Instant>,
}

type Table = HashMap<Id20, HashMap<Url, Status>>;
static TABLE: LazyLock<Mutex<Table>> = LazyLock::new(Default::default);

fn table() -> MutexGuard<'static, Table> {
    TABLE.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn report(torrent: Id20, url: &Url, result: Result<usize, String>, next: Option<Duration>) {
    let at = Instant::now();
    let status = Status {
        result,
        at,
        next: next.map(|n| at + n),
    };
    table().entry(torrent).or_default().insert(url.clone(), status);
}

pub fn of(torrent: Id20) -> HashMap<Url, Status> {
    table().get(&torrent).cloned().unwrap_or_default()
}

pub fn forget(torrent: Id20) {
    table().remove(&torrent);
}
