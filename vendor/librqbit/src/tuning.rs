//! Torrent Enchanted additions: process-wide switches and counters the app sets and reads.
//! shortcut: process-wide, not per session; fine for an app with one session, make them
//! SessionOptions fields if two sessions ever need different values.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};

/// Peer Exchange: when off, no PEX messages are sent and received ones are ignored.
pub static PEX_DISABLED: AtomicBool = AtomicBool::new(false);
/// Windows: mark new files sparse (fast start, may fragment) or let them take full space.
pub static SPARSE_DISABLED: AtomicBool = AtomicBool::new(false);
/// Time spent and bytes read verifying piece hashes since start, and downloaded pieces that
/// failed their check (so were fetched again).
pub static HASH_NANOS: AtomicU64 = AtomicU64::new(0);
pub static HASH_BYTES: AtomicU64 = AtomicU64::new(0);
pub static HASH_FAILS: AtomicU64 = AtomicU64::new(0);

/// Torrents may use web seeds and trackers in the home network. Only for tests.
pub static LOCAL_ADDRESSES: AtomicBool = AtomicBool::new(false);

/// 0: plain, and once more encrypted if a peer hangs up on that. 1: the other way round.
/// 2: encrypted connections only, both ways. Incoming encrypted ones are always accepted.
pub static ENCRYPTION: AtomicU8 = AtomicU8::new(0);
/// Connections that agreed on encryption since start.
pub static ENCRYPTED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn pex_on() -> bool {
    !PEX_DISABLED.load(Relaxed)
}
