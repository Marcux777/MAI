use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use mai_core::domain::{RuntimeStatusSnapshot, TaskRecord};
use mai_core::ports::{FileExtractor, MetadataProvider, TaskStore};
use mai_db::tasks::SqliteTaskStore;
use mai_db::DbPool;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{broadcast, Notify};
use tokio::task::JoinHandle;

use crate::error::RuntimeError;
use crate::fs_anchored::AuthorizedRoots;
use crate::ingest::{ingest_file_blocking, scan_directory_in_roots};
use crate::lock::{InstanceFlock, OperationLock};
use crate::organizer::{apply_manifest, boot_reconcile, rollback_manifest};
use crate::watcher::WatcherManager;

pub const TASK_KIND_IMPORT_SCAN: &str = "import_scan";
pub const TASK_KIND_ORGANIZE_APPLY: &str = "organize_apply";
pub const TASK_KIND_ORGANIZE_ROLLBACK: &str = "organize_rollback";

pub struct TaskQueueConfig {
    pub max_attempts: i32,
    pub heartbeat_interval: Duration,
}

impl Default for TaskQueueConfig {
    fn default() -> Self {
        let max_attempts = std::env::var("MAI_TASK_MAX_ATTEMPTS")
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(3);
        Self {
            max_attempts,
            heartbeat_interval: Duration::from_secs(2),
        }
    }
}

pub struct TaskQueueRuntime {
    pool: Arc<DbPool>,
    roots: AuthorizedRoots,
    op_lock: OperationLock,
    watcher: Option<WatcherManager>,
    extractor: Arc<dyn FileExtractor>,
    providers: Vec<Arc<dyn MetadataProvider>>,
    status_tx: broadcast::Sender<RuntimeStatusSnapshot>,
    notify: Arc<Notify>,
    _flock: InstanceFlock,
    worker_handle: Option<JoinHandle<()>>,
    heartbeat_handle: Option<JoinHandle<()>>,
}

#[derive(Deserialize)]
struct ScanPayload {
    #[serde(default)]
    paths: Vec<String>,
}

#[derive(Deserialize)]
struct OrganizePayload {
    manifest_id: i64,
    #[serde(default)]
    statuses: Option<Vec<String>>,
}

impl TaskQueueRuntime {
    pub fn start(
        pool: Arc<DbPool>,
        roots: AuthorizedRoots,
        op_lock: OperationLock,
        watcher: Option<WatcherManager>,
        extractor: Arc<dyn FileExtractor>,
        providers: Vec<Arc<dyn MetadataProvider>>,
        cfg: TaskQueueConfig,
    ) -> Result<Self, RuntimeError> {
        let lock_path = pool
            .db_path()
            .parent()
            .map(|p| p.join(".mai-worker.lock"))
            .unwrap_or_else(|| PathBuf::from(".mai-worker.lock"));
        let flock = InstanceFlock::try_acquire(&lock_path)?;

        // Boot recovery for tasks and organizer manifests before starting worker loop
        let store = SqliteTaskStore::new(&pool);
        store.boot_recover(cfg.max_attempts)?;
        let _ = boot_reconcile(&pool, &roots, watcher.as_ref())?;

        let (status_tx, _) = broadcast::channel(64);
        let notify = Arc::new(Notify::new());

        let mut rt = Self {
            pool: Arc::clone(&pool),
            roots,
            op_lock,
            watcher,
            extractor,
            providers,
            status_tx,
            notify,
            _flock: flock,
            worker_handle: None,
            heartbeat_handle: None,
        };

        rt.spawn_worker();
        rt.spawn_heartbeat(cfg.heartbeat_interval);
        Ok(rt)
    }

    pub fn subscribe_status(&self) -> broadcast::Receiver<RuntimeStatusSnapshot> {
        self.status_tx.subscribe()
    }

    pub fn status_sender(&self) -> broadcast::Sender<RuntimeStatusSnapshot> {
        self.status_tx.clone()
    }

    pub fn enqueue(
        &self,
        kind: &str,
        payload_json: Option<&str>,
    ) -> Result<TaskRecord, RuntimeError> {
        let store = SqliteTaskStore::new(&self.pool);
        let rec = store.enqueue(kind, payload_json)?;
        self.notify.notify_one();
        self.emit_status(Some("task_enqueued"));
        Ok(rec)
    }

    fn emit_status(&self, event: Option<&str>) {
        let store = SqliteTaskStore::new(&self.pool);
        let (queue, running) = store.counts().unwrap_or((0, 0));
        let watcher = self
            .watcher
            .as_ref()
            .map(|w| w.status_str().to_string())
            .unwrap_or_else(|| "stopped".to_string());
        let _ = self.status_tx.send(RuntimeStatusSnapshot {
            watcher,
            queue,
            running,
            last_ingest: None,
            event: event.map(|s| s.to_string()),
        });
    }

    fn spawn_heartbeat(&mut self, interval: Duration) {
        let pool = Arc::clone(&self.pool);
        let watcher = self.watcher.clone();
        let stx = self.status_tx.clone();
        self.heartbeat_handle = Some(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            loop {
                ticker.tick().await;
                let store = SqliteTaskStore::new(&pool);
                let (queue, running) = store.counts().unwrap_or((0, 0));
                let w_status = watcher
                    .as_ref()
                    .map(|w| w.status_str().to_string())
                    .unwrap_or_else(|| "stopped".to_string());
                let _ = stx.send(RuntimeStatusSnapshot {
                    watcher: w_status,
                    queue,
                    running,
                    last_ingest: None,
                    event: None,
                });
            }
        }));
    }

    fn spawn_worker(&mut self) {
        let pool = Arc::clone(&self.pool);
        let roots = self.roots.clone();
        let op_lock = self.op_lock.clone();
        let watcher = self.watcher.clone();
        let extractor = Arc::clone(&self.extractor);
        let providers = self.providers.clone();
        let stx = self.status_tx.clone();
        let notify = Arc::clone(&self.notify);

        self.worker_handle = Some(tokio::spawn(async move {
            loop {
                let pool_c = Arc::clone(&pool);
                let claimed = tokio::task::spawn_blocking(move || {
                    let store = SqliteTaskStore::new(&pool_c);
                    store.claim_next()
                })
                .await;

                match claimed {
                    Ok(Ok(Some(task))) => {
                        let pool_exec = Arc::clone(&pool);
                        let roots_exec = roots.clone();
                        let lock_exec = op_lock.clone();
                        let watcher_exec = watcher.clone();
                        let ext_exec = Arc::clone(&extractor);
                        let prov_exec = providers.clone();
                        let stx_exec = stx.clone();

                        let _ = tokio::task::spawn_blocking(move || {
                            execute_claimed_task(
                                &pool_exec,
                                &roots_exec,
                                &lock_exec,
                                watcher_exec.as_ref(),
                                ext_exec.as_ref(),
                                &prov_exec,
                                &stx_exec,
                                &task,
                            );
                        })
                        .await;
                    }
                    _ => {
                        tokio::select! {
                            _ = notify.notified() => {}
                            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                        }
                    }
                }
            }
        }));
    }

    /// Stops the worker loop (Ctrl-C path). Only SIGINT is handled by the composition; SIGTERM
    /// takes the crash path on purpose: the `running` task is requeued by `boot_recover` on the
    /// next start (TaskQueue.tla `Crash` + `BootRecover`), and the flock dies with the process.
    /// Aborting the handle does not interrupt a running `spawn_blocking` job; the flock is
    /// released when the runtime is dropped.
    pub fn shutdown(mut self) {
        if let Some(h) = self.worker_handle.take() {
            h.abort();
        }
        if let Some(h) = self.heartbeat_handle.take() {
            h.abort();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_claimed_task(
    pool: &DbPool,
    roots: &AuthorizedRoots,
    op_lock: &OperationLock,
    watcher: Option<&WatcherManager>,
    extractor: &dyn FileExtractor,
    providers: &[Arc<dyn MetadataProvider>],
    status_tx: &broadcast::Sender<RuntimeStatusSnapshot>,
    task: &TaskRecord,
) {
    let store = SqliteTaskStore::new(pool);
    let payload_str = task.payload_json.as_deref().unwrap_or("{}");
    // Test-only point: the task is `running` in the DB and the worker is alive (a real
    // `abort`/`_exit` here leaves it `running` for `boot_recover`).
    let _ = crate::failpoints::check("queue_task_running");

    let res: Result<String, RuntimeError> = (|| -> Result<String, RuntimeError> {
        match task.kind.as_str() {
            TASK_KIND_IMPORT_SCAN => {
                let parsed: ScanPayload =
                    serde_json::from_str(payload_str).map_err(|_| RuntimeError::InvalidInput)?;
                let prov_refs: Vec<&dyn MetadataProvider> =
                    providers.iter().map(|p| p.as_ref()).collect();
                let mut total = 0usize;
                let mut ok = 0usize;
                let mut failed = 0usize;
                for raw in &parsed.paths {
                    let files = scan_directory_in_roots(roots, Path::new(raw))?;
                    total += files.len();
                    for f in files {
                        match ingest_file_blocking(
                            pool,
                            roots,
                            op_lock,
                            extractor,
                            &prov_refs,
                            &f,
                            Some(status_tx),
                        ) {
                            Ok(_) => ok += 1,
                            Err(_) => failed += 1,
                        }
                    }
                }
                Ok(
                    json!({ "summary": { "total": total, "ok": ok, "failed": failed } })
                        .to_string(),
                )
            }
            TASK_KIND_ORGANIZE_APPLY => {
                let parsed: OrganizePayload =
                    serde_json::from_str(payload_str).map_err(|_| RuntimeError::InvalidInput)?;
                let statuses_owned = parsed.statuses;
                let status_refs: Option<Vec<&str>> = statuses_owned
                    .as_ref()
                    .map(|v| v.iter().map(String::as_str).collect());
                let summary = apply_manifest(
                    pool,
                    roots,
                    op_lock,
                    watcher,
                    parsed.manifest_id,
                    status_refs.as_deref(),
                )?;
                Ok(json!({
                    "manifest_id": parsed.manifest_id,
                    "summary": { "done": summary.done, "failed": summary.failed, "skipped": summary.skipped }
                })
                .to_string())
            }
            TASK_KIND_ORGANIZE_ROLLBACK => {
                let parsed: OrganizePayload =
                    serde_json::from_str(payload_str).map_err(|_| RuntimeError::InvalidInput)?;
                let summary = rollback_manifest(pool, roots, op_lock, watcher, parsed.manifest_id)?;
                Ok(json!({
                    "manifest_id": parsed.manifest_id,
                    "summary": { "reverted": summary.reverted, "failed": summary.failed }
                })
                .to_string())
            }
            _ => Err(RuntimeError::InvalidInput),
        }
    })();

    match res {
        Ok(result_json) => {
            let _ = store.complete(task.id, "done", Some(&result_json));
        }
        Err(err) => {
            // Never leak raw OS paths or internal error strings in task.result_json (REQ10)
            let sanitized = json!({
                "error": "task_execution_failed",
                "code": err.sanitized_code()
            })
            .to_string();
            let _ = store.complete(task.id, "failed", Some(&sanitized));
        }
    }

    let (queue, running) = store.counts().unwrap_or((0, 0));
    let w_status = watcher
        .map(|w| w.status_str().to_string())
        .unwrap_or_else(|| "stopped".to_string());
    let _ = status_tx.send(RuntimeStatusSnapshot {
        watcher: w_status,
        queue,
        running,
        last_ingest: None,
        event: Some("task_finished".to_string()),
    });
}
