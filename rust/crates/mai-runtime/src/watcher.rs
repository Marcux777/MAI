use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use mai_core::domain::RuntimeStatusSnapshot;

use crate::error::RuntimeError;
use crate::fs_anchored::AuthorizedRoots;

pub const SUPPORTED_EXTENSIONS: &[&str] = &["epub", "pdf", "mobi", "azw", "azw3"];

pub fn is_supported_ebook_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if name.contains(".mai.tmp.") || name.contains(".mai.keep.") {
        return false;
    }
    path.extension()
        .and_then(|s| s.to_str())
        .map(|ext| SUPPORTED_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn watcher_disabled_by_env() -> bool {
    std::env::var("MAI_DISABLE_WATCHER").as_deref() == Ok("1")
        || std::env::var("DISABLE_WATCHER").as_deref() == Ok("1")
}

pub type IngestCallback = Arc<dyn Fn(PathBuf) + Send + Sync>;

struct WatcherInner {
    running: bool,
    watched_paths: Vec<PathBuf>,
    watcher: Option<RecommendedWatcher>,
    task_handle: Option<JoinHandle<()>>,
    debounce: Duration,
    on_file: IngestCallback,
    status_tx: Option<broadcast::Sender<RuntimeStatusSnapshot>>,
}

#[derive(Clone)]
pub struct WatcherManager {
    inner: Arc<Mutex<WatcherInner>>,
}

impl WatcherManager {
    pub fn new(
        debounce: Duration,
        on_file: IngestCallback,
        status_tx: Option<broadcast::Sender<RuntimeStatusSnapshot>>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(WatcherInner {
                running: false,
                watched_paths: Vec::new(),
                watcher: None,
                task_handle: None,
                debounce,
                on_file,
                status_tx,
            })),
        }
    }

    pub fn is_running(&self) -> bool {
        self.inner.lock().map(|g| g.running).unwrap_or(false)
    }

    pub fn status_str(&self) -> &'static str {
        if self.is_running() {
            "running"
        } else {
            "stopped"
        }
    }

    pub fn start(&self, paths: &[PathBuf], roots: &AuthorizedRoots) -> Result<bool, RuntimeError> {
        if watcher_disabled_by_env() || paths.is_empty() {
            return Ok(false);
        }

        for p in paths {
            roots.validate_source_path(p)?;
        }

        let mut guard = self.inner.lock().map_err(|_| RuntimeError::Storage)?;
        if guard.running {
            return Ok(false);
        }

        let (tx, mut rx) = mpsc::unbounded_channel::<PathBuf>();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(ev) = res {
                let interested = matches!(
                    ev.kind,
                    EventKind::Create(_) | EventKind::Modify(notify::event::ModifyKind::Data(_))
                );
                if !interested {
                    return;
                }
                for path in ev.paths {
                    if is_supported_ebook_path(&path) {
                        let _ = tx.send(path);
                    }
                }
            }
        })
        .map_err(|_| RuntimeError::Io)?;

        for path in paths {
            watcher
                .watch(path, RecursiveMode::Recursive)
                .map_err(|_| RuntimeError::Io)?;
        }

        let debounce = guard.debounce;
        let on_file = Arc::clone(&guard.on_file);
        let handle = tokio::spawn(async move {
            let mut pending: HashMap<PathBuf, Instant> = HashMap::new();
            let mut tick = tokio::time::interval(Duration::from_millis(50));
            loop {
                tokio::select! {
                    maybe_path = rx.recv() => {
                        match maybe_path {
                            Some(p) => {
                                pending.insert(p, Instant::now());
                            }
                            None => break,
                        }
                    }
                    _ = tick.tick() => {
                        let now = Instant::now();
                        let ready: Vec<PathBuf> = pending
                            .iter()
                            .filter(|(_, ts)| now.duration_since(**ts) >= debounce)
                            .map(|(p, _)| p.clone())
                            .collect();
                        for p in ready {
                            pending.remove(&p);
                            let cb = Arc::clone(&on_file);
                            let _ = tokio::task::spawn_blocking(move || cb(p)).await;
                        }
                    }
                }
            }
        });

        guard.watcher = Some(watcher);
        guard.task_handle = Some(handle);
        guard.watched_paths = paths.to_vec();
        guard.running = true;

        if let Some(ref stx) = guard.status_tx {
            let _ = stx.send(RuntimeStatusSnapshot {
                watcher: "running".to_string(),
                queue: 0,
                running: 0,
                last_ingest: None,
                event: Some("watcher_started".to_string()),
            });
        }
        Ok(true)
    }

    pub fn stop(&self) -> bool {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(_) => return false,
        };
        if !guard.running {
            return false;
        }
        guard.watcher.take();
        if let Some(h) = guard.task_handle.take() {
            h.abort();
        }
        guard.running = false;
        if let Some(ref stx) = guard.status_tx {
            let _ = stx.send(RuntimeStatusSnapshot {
                watcher: "stopped".to_string(),
                queue: 0,
                running: 0,
                last_ingest: None,
                event: Some("watcher_stopped".to_string()),
            });
        }
        true
    }

    /// Pauses the watcher and returns a RAII guard that restarts it on Drop when `should_restore` is true.
    pub fn pause_for_operation(&self, roots: AuthorizedRoots) -> WatcherPauseGuard {
        let was_running = self.stop();
        let paths = self
            .inner
            .lock()
            .map(|g| g.watched_paths.clone())
            .unwrap_or_default();
        WatcherPauseGuard {
            manager: self.clone(),
            roots,
            paths,
            should_restore: was_running,
        }
    }
}

pub struct WatcherPauseGuard {
    manager: WatcherManager,
    roots: AuthorizedRoots,
    paths: Vec<PathBuf>,
    pub should_restore: bool,
}

impl WatcherPauseGuard {
    pub fn also_restore_if(&mut self, condition: bool) {
        if condition {
            self.should_restore = true;
        }
    }
}

impl Drop for WatcherPauseGuard {
    fn drop(&mut self) {
        if self.should_restore && !self.paths.is_empty() {
            let _ = self.manager.start(&self.paths, &self.roots);
        }
    }
}
