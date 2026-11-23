use std::sync::atomic::AtomicUsize;
use std::sync::Arc;

use mai_core::ports::{FileExtractor, MetadataProvider};
use mai_db::DbPool;
use mai_runtime::{AuthorizedRoots, OperationLock, TaskQueueRuntime, WatcherManager};
use tokio::sync::Semaphore;

use crate::auth::AuthState;
use crate::config::ApiConfig;
use crate::security::BrowserBoundary;

#[derive(Clone)]
pub struct AppState {
    pub cfg: ApiConfig,
    pub pool: Arc<DbPool>,
    pub roots: AuthorizedRoots,
    pub op_lock: OperationLock,
    pub watcher: Option<WatcherManager>,
    pub task_queue: Arc<TaskQueueRuntime>,
    pub extractor: Arc<dyn FileExtractor>,
    pub providers: Vec<Arc<dyn MetadataProvider>>,
    pub auth: Arc<AuthState>,
    pub boundary: Arc<BrowserBoundary>,
    pub upload_semaphore: Arc<Semaphore>,
    pub ws_connections: Arc<AtomicUsize>,
    /// Lock guard of the upload staging directory obtained at boot; `None` = uploads refused.
    pub staging: Option<Arc<mai_runtime::fs_anchored::StagingDirLock>>,
}
