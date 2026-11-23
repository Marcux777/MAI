use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::Arc;

use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::error::RuntimeError;

/// Exclusive cross-process lock acquired on `<db_dir>/.mai-worker.lock` via `flock(LOCK_EX | LOCK_NB)`.
pub struct InstanceFlock {
    _file: File,
}

impl InstanceFlock {
    pub fn try_acquire(lock_path: &Path) -> Result<Self, RuntimeError> {
        if let Some(parent) = lock_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|_| RuntimeError::Io)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(lock_path)
            .map_err(|_| RuntimeError::Io)?;

        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
                return Err(RuntimeError::WorkerLockHeld);
            }
            return Err(RuntimeError::Io);
        }
        Ok(Self { _file: file })
    }
}

/// Shared intra-process exclusive lock between Organizer (`apply`/`rollback`) and Ingestion (`scan`/`upload`/`watcher`).
#[derive(Clone, Default)]
pub struct OperationLock {
    inner: Arc<Mutex<()>>,
}

impl OperationLock {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(())),
        }
    }

    pub async fn acquire(&self) -> OwnedMutexGuard<()> {
        Arc::clone(&self.inner).lock_owned().await
    }

    pub fn acquire_blocking(&self) -> OwnedMutexGuard<()> {
        Arc::clone(&self.inner).blocking_lock_owned()
    }
}
