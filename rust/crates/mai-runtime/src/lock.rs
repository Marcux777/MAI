use std::sync::Arc;

use tokio::sync::{Mutex, OwnedMutexGuard};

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
