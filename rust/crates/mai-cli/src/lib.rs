//! Composition root of the Rust binaries.
//!
//! Process exclusion (A0, §A0 item 2): every binary holds `flock(LOCK_EX)` on the DATABASE FILE
//! for its whole life (`mai_runtime::catalog`), so with `mai-api` running any other entry on the
//! same database is refused (`db_locked`, exit 3), read-only commands included; only
//! `mai-init-db --check` works (inspection by copy, no lock). Use the API routes instead.

use mai_api::{
    auth::{is_loopback_addrs, AuthState},
    config::ApiConfig,
    security::BrowserBoundary,
    state::AppState,
};
use mai_core::ports::{FileExtractor, MetadataProvider};
use mai_db::DbPool;
use mai_runtime::{OperationLock, TaskQueueConfig, TaskQueueRuntime, WatcherManager};
use std::{
    sync::{atomic::AtomicUsize, Arc},
    time::Duration,
};

pub mod listen_fd;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// A0: every binary opens its database ONLY here, through `mai_runtime::catalog` (§A0): no
/// implicit path, nothing created (only `mai-init-db --create` creates), lock on the database
/// file before SQLite opens it, structural changes only with `MAI_AUTHORIZE_DB_UPGRADE` and a
/// verified backup in `MAI_BACKUP_DIR`. A refusal is a [`mai_runtime::catalog::CatalogError`]
/// (sanitized event and exit code, see [`finish`]).
pub fn pool(cfg: &ApiConfig) -> Result<Arc<DbPool>, Error> {
    let req = mai_runtime::catalog::OpenRequest::from_env(cfg.db_path.clone());
    let catalog = mai_runtime::catalog::open(&req)?;
    if catalog.backup.is_some() {
        log_event("INFO", "db_backup_verified");
        log_event("INFO", "db_upgraded");
    }
    Ok(catalog.pool)
}

pub fn providers() -> Vec<Arc<dyn MetadataProvider>> {
    let cfg = mai_providers::ProviderConfig::from_env();
    vec![
        Arc::new(cfg.openlibrary()),
        Arc::new(cfg.google_books()),
        Arc::new(cfg.bookbrainz()),
    ]
}

pub async fn serve(cfg: ApiConfig) -> Result<(), Error> {
    let listener = tokio::net::TcpListener::bind((cfg.api_host.as_str(), cfg.api_port)).await?;
    serve_on(cfg, listener).await
}

/// Serves on `listener` (bound by `serve`, or the inherited one of N16.3): the REQ14 listener
/// classification and the `api_listening` port come from its real local address.
pub async fn serve_on(mut cfg: ApiConfig, listener: tokio::net::TcpListener) -> Result<(), Error> {
    let addr = listener.local_addr()?;
    cfg.api_port = addr.port();
    let auth = Arc::new(AuthState::from_boot(&cfg, &[addr])?);
    let boundary = Arc::new(BrowserBoundary {
        effective_scheme: if cfg.behind_tls_proxy {
            "https"
        } else {
            "http"
        },
        is_loopback: is_loopback_addrs(&[addr]) && !cfg.behind_tls_proxy,
        bound_ports: [addr.port()].into_iter().collect(),
        allowed_hosts: cfg.allowed_hosts.clone(),
        cors_origins: cfg.cors_origins.clone(),
    });
    let pool = pool(&cfg)?;
    let roots = cfg.build_authorized_roots();
    let op_lock = OperationLock::default();
    let extractor: Arc<dyn FileExtractor> = Arc::new(mai_extract::LocalFileExtractor::new(
        mai_extract::ExtractConfig::from_env(),
    ));
    let providers = providers();
    let (p, r, l, e, ps) = (
        pool.clone(),
        roots.clone(),
        op_lock.clone(),
        extractor.clone(),
        providers.clone(),
    );
    let watcher = WatcherManager::new(
        Duration::from_millis(250),
        Arc::new(move |path| {
            let refs: Vec<&dyn MetadataProvider> = ps.iter().map(|p| p.as_ref()).collect();
            if mai_runtime::ingest::ingest_file_blocking(&p, &r, &l, e.as_ref(), &refs, &path, None)
                .is_err()
            {
                // Sanitized: no path or OS error text in the log (REQ15).
                log_event("WARN", "watcher_ingest_failed");
            }
        }),
        None,
    );
    let queue = Arc::new(
        TaskQueueRuntime::start(
            pool.clone(),
            roots.clone(),
            op_lock.clone(),
            Some(watcher.clone()),
            extractor.clone(),
            providers.clone(),
            TaskQueueConfig {
                max_attempts: cfg.task_max_attempts,
                ..Default::default()
            },
        )?,
    );
    // Boot order: `TaskQueueRuntime::start` ran `boot_reconcile` above while the watcher had no
    // paths, so no `watcher_state` is restored there; the watcher is started here from the
    // process configuration (MAI_WATCH_PATHS / MAI_DISABLE_WATCHER), which prevails.
    // S-A: orphan partials left by a kill are removed only when NO other live API shares the
    // staging directory (exclusive flock on it; the instance lock is per database directory). The
    // shared lock is then held for the whole process life (`staging_lock`, kept in the state).
    let _ = mai_runtime::fs_anchored::ensure_dir_nofollow_chain(&cfg.upload_dir);
    // Without the guard uploads FAIL CLOSED (the guard is the only way to stage a partial).
    let staging_lock = match mai_runtime::fs_anchored::lock_staging_dir_and_clean(
        &roots.source_roots,
        &cfg.upload_dir,
    ) {
        Ok((lock, cleaned)) => {
            match cleaned {
                Some(0) => {}
                Some(_) => log_event("INFO", "orphan_upload_parts_removed"),
                None => log_event("INFO", "orphan_upload_parts_cleanup_skipped_shared_staging"),
            }
            Some(Arc::new(lock))
        }
        Err(_) => {
            log_event("WARN", "orphan_upload_parts_cleanup_failed");
            log_event("WARN", "uploads_disabled_staging_unavailable");
            None
        }
    };
    if !cfg.disable_watcher && !cfg.watch_paths.is_empty() {
        watcher.start(&cfg.watch_paths, &roots)?;
    }
    let state = AppState {
        cfg,
        pool,
        roots,
        op_lock,
        watcher: Some(watcher),
        task_queue: queue,
        extractor,
        providers,
        auth,
        boundary,
        upload_semaphore: Arc::new(tokio::sync::Semaphore::new(4)),
        ws_connections: Arc::new(AtomicUsize::new(0)),
        staging: staging_lock,
    };
    eprintln!("{}", listening_event(addr.port()));
    axum::serve(listener, mai_api::router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

/// N16.1: `api_listening` carries the port ACTUALLY bound (with `--port 0` the kernel picks an
/// ephemeral one), so a supervising process (the Qt `ManagedBackend`) can learn it from the child.
/// Only the number: no host, path or secret (spec rev. 12, N16.1).
pub fn listening_event(port: u16) -> serde_json::Value {
    serde_json::json!({"level": "INFO", "event": "api_listening", "port": port})
}

/// N16.4: protects the process (non-dumpable, `RLIMIT_CORE` 0/0) and, with
/// `MAI_MANAGED_PARENT_PID` in the REAL environment (read before any `.env`), ties its life to
/// that parent. Any failure exits at once (`process_protection_failed` / `parent_gone`).
pub fn protect_process_or_exit() {
    use mai_runtime::protection::{bind_to_managed_parent, protect_process, ProtectionError};
    let result = protect_process().and_then(|()| match std::env::var("MAI_MANAGED_PARENT_PID") {
        Ok(declared) => bind_to_managed_parent(&declared),
        Err(std::env::VarError::NotPresent) => Ok(()),
        Err(std::env::VarError::NotUnicode(_)) => Err(ProtectionError::ParentGone),
    });
    if let Err(e) = result {
        log_event("ERROR", e.event());
        std::process::exit(1);
    }
}

pub fn log_event(level: &str, event: &str) {
    eprintln!("{}", serde_json::json!({"level": level, "event": event}));
}

/// M6 (spec §A0 item 4): keys a `.env` never provides. The authorization of a structural change
/// and its backup folder count only from the environment of the process.
const PROCESS_ENV_ONLY: [&str; 2] = ["MAI_AUTHORIZE_DB_UPGRADE", "MAI_BACKUP_DIR"];

/// Loads `.env` of the current folder without overriding the process environment (as
/// `dotenvy::from_path`), except the keys of [`PROCESS_ENV_ONLY`], which are ignored
/// (`dotenv_key_ignored`). An invalid `.env` sets nothing (`invalid_dotenv`).
pub fn bootstrap() -> Result<(), Error> {
    let bytes = match std::fs::read(".env") {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return Err("invalid_dotenv".into()),
    };
    // N2: a leading UTF-8 BOM is dropped, as `dotenvy::from_path` does
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let entries: Vec<(String, String)> =
        dotenvy::Iter::new(body).collect::<Result<_, _>>().map_err(|_| "invalid_dotenv")?;
    log_event("INFO", "process_started");
    let mut ignored = false;
    for (key, value) in entries {
        if PROCESS_ENV_ONLY.contains(&key.as_str()) {
            ignored = true;
        } else if std::env::var_os(&key).is_none() {
            std::env::set_var(key, value);
        }
    }
    if ignored {
        log_event("WARN", "dotenv_key_ignored");
    }
    Ok(())
}

pub fn finish(result: Result<(), Error>) {
    match result {
        Ok(()) => log_event("INFO", "process_completed"),
        Err(err) if err.downcast_ref::<mai_runtime::catalog::CatalogError>().is_some() => {
            let c = *err.downcast_ref::<mai_runtime::catalog::CatalogError>().expect("checked");
            log_event("ERROR", c.code);
            std::process::exit(c.exit_code);
        }
        Err(_) => {
            log_event("ERROR", "operation_failed");
            std::process::exit(1);
        }
    }
}

pub fn absolute_path(path: std::path::PathBuf) -> Result<std::path::PathBuf, Error> {
    Ok(if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    })
}

#[cfg(test)]
mod listening_event_tests {
    #[test]
    fn api_listening_reports_only_level_event_and_port() {
        let ev = super::listening_event(43123);
        assert_eq!(
            ev,
            serde_json::json!({"level": "INFO", "event": "api_listening", "port": 43123})
        );
        assert_eq!(ev.as_object().map(|o| o.len()), Some(3));
    }
}
