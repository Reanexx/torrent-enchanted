//! Counts what really reaches the disk, so the UI can show disk speed apart from network speed.

use std::{
    io::IoSlice,
    path::Path,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Instant,
};

use librqbit::{
    ManagedTorrentShared, TorrentMetadata,
    storage::{BoxStorageFactory, StorageFactory, StorageFactoryExt, TorrentStorage},
};

pub static WRITTEN: AtomicU64 = AtomicU64::new(0);
pub static WRITE_NANOS: AtomicU64 = AtomicU64::new(0);
pub static WRITE_ERRORS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct Counting<U>(pub U);

impl<U: StorageFactory + Clone> StorageFactory for Counting<U> {
    type Storage = CountingStorage<U::Storage>;

    fn create(
        &self,
        shared: &ManagedTorrentShared,
        metadata: &TorrentMetadata,
    ) -> anyhow::Result<Self::Storage> {
        Ok(CountingStorage(self.0.create(shared, metadata)?))
    }

    fn is_type_id(&self, type_id: std::any::TypeId) -> bool {
        self.0.is_type_id(type_id)
    }

    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
}

pub struct CountingStorage<S>(S);

fn count<T>(bytes: usize, write: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    let start = Instant::now();
    let result = write();
    WRITE_NANOS.fetch_add(start.elapsed().as_nanos() as u64, Relaxed);
    match &result {
        Ok(_) => WRITTEN.fetch_add(bytes as u64, Relaxed),
        Err(_) => WRITE_ERRORS.fetch_add(1, Relaxed),
    };
    result
}

impl<S: TorrentStorage> TorrentStorage for CountingStorage<S> {
    fn init(
        &mut self,
        shared: &ManagedTorrentShared,
        metadata: &TorrentMetadata,
    ) -> anyhow::Result<()> {
        self.0.init(shared, metadata)
    }

    fn pread_exact(&self, file_id: usize, offset: u64, buf: &mut [u8]) -> anyhow::Result<()> {
        self.0.pread_exact(file_id, offset, buf)
    }

    fn pwrite_all(&self, file_id: usize, offset: u64, buf: &[u8]) -> anyhow::Result<()> {
        count(buf.len(), || self.0.pwrite_all(file_id, offset, buf))
    }

    fn pwrite_all_vectored(
        &self,
        file_id: usize,
        offset: u64,
        bufs: [IoSlice<'_>; 2],
    ) -> anyhow::Result<usize> {
        let len = bufs.iter().map(|b| b.len()).sum();
        count(len, || self.0.pwrite_all_vectored(file_id, offset, bufs))
    }

    fn remove_file(&self, file_id: usize, filename: &Path) -> anyhow::Result<()> {
        self.0.remove_file(file_id, filename)
    }

    fn remove_directory_if_empty(&self, path: &Path) -> anyhow::Result<()> {
        self.0.remove_directory_if_empty(path)
    }

    fn ensure_file_length(&self, file_id: usize, length: u64) -> anyhow::Result<()> {
        self.0.ensure_file_length(file_id, length)
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        Ok(Box::new(CountingStorage(self.0.take()?)))
    }

    fn on_piece_completed(
        &self,
        piece_index: librqbit_core::lengths::ValidPieceIndex,
    ) -> anyhow::Result<()> {
        self.0.on_piece_completed(piece_index)
    }
}
