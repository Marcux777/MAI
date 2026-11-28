use std::collections::BTreeMap;
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use mai_core::domain::{Candidate, ExtractedMetadata, LocalMetadata};
use mai_core::ports::{FileExtractor, MetadataProvider, PortError, TaskStore};
use mai_db::tasks::SqliteTaskStore;
use mai_db::DbPool;
use mai_runtime::error::RuntimeError;
use mai_runtime::fs_anchored::{
    open_regular_in_roots, open_trusted_root_dir, unlink_verified_in_roots, verify_trusted_dir,
    AuthorizedRoots, StagedUploadFile,
};
use mai_runtime::ingest::ingest_file_blocking;
use mai_runtime::lock::OperationLock;
use mai_runtime::queue::{TaskQueueConfig, TaskQueueRuntime, TASK_KIND_IMPORT_SCAN};
use mai_runtime::watcher::WatcherManager;
use tempfile::TempDir;

/// A0: every pool comes from `mai_runtime::catalog` (lock on the file, `--create` semantics for a
/// new file, no implicit structural change).
fn open_pool(path: &std::path::Path, readers: usize) -> std::sync::Arc<mai_db::DbPool> {
    let req = mai_runtime::catalog::OpenRequest {
        db_path: path.to_path_buf(),
        create: !path.exists(),
        readers,
        ..Default::default()
    };
    mai_runtime::catalog::open(&req)
        .unwrap_or_else(|e| panic!("catalog open: {e}"))
        .pool
}


struct MockExtractor {
    title: String,
    authors: Vec<String>,
}

impl FileExtractor for MockExtractor {
    fn extract(&self, _path: &str) -> Result<ExtractedMetadata, PortError> {
        Ok(ExtractedMetadata {
            title: Some(self.title.clone()),
            authors: self.authors.clone(),
            identifiers: vec!["9780131103627".to_string()],
            language: Some("en".to_string()),
            year: Some(1988),
            pages: Some(272),
            format: Some("epub".to_string()),
            drm: false,
        })
    }
}

struct MockProvider {
    title: String,
    authors: Vec<String>,
}

impl MetadataProvider for MockProvider {
    fn name(&self) -> &'static str {
        "mock"
    }

    fn search(&self, _local: &LocalMetadata) -> Result<Vec<Candidate>, PortError> {
        let mut ids = BTreeMap::new();
        ids.insert("isbn_13".to_string(), "9780131103627".to_string());
        Ok(vec![Candidate {
            source: "mock".to_string(),
            title: Some(self.title.clone()),
            authors: self.authors.clone(),
            year: Some(1988),
            publisher: Some("Prentice Hall".to_string()),
            language: Some("en".to_string()),
            ids,
            cover_url: None,
            pages: Some(272),
            author_ids: BTreeMap::new(),
            categories: vec!["Computer Science".to_string()],
            series: None,
            series_position: None,
            payload_json: Some("{}".to_string()),
        }])
    }
}

fn setup_db() -> (TempDir, Arc<DbPool>) {
    let dir = TempDir::new().expect("tempdir");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let db_path = dir.path().join("test.db");
    let pool = open_pool(&db_path, 2);
    (dir, pool)
}

fn make_trusted_subdir(parent: &Path, name: &str) -> PathBuf {
    let p = parent.join(name);
    fs::create_dir_all(&p).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn test_verify_trusted_dir_and_authorized_roots_boundaries() {
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();

    let safe_dir = make_trusted_subdir(tmp.path(), "safe");
    let fd = open_trusted_root_dir(&safe_dir).expect("safe 0755 dir should pass");
    verify_trusted_dir(fd.as_raw_fd()).expect("verify_trusted_dir on safe fd");
    drop(fd);

    let world_writable = make_trusted_subdir(tmp.path(), "world_writable");
    fs::set_permissions(&world_writable, fs::Permissions::from_mode(0o777)).unwrap();
    let err = open_trusted_root_dir(&world_writable).unwrap_err();
    assert!(matches!(err, RuntimeError::UntrustedDir));

    let group_writable = make_trusted_subdir(tmp.path(), "group_writable");
    fs::set_permissions(&group_writable, fs::Permissions::from_mode(0o770)).unwrap();
    let err = open_trusted_root_dir(&group_writable).unwrap_err();
    assert!(matches!(err, RuntimeError::UntrustedDir));

    let link_root = tmp.path().join("symlink_root");
    symlink(&safe_dir, &link_root).unwrap();
    let err = open_trusted_root_dir(&link_root).unwrap_err();
    assert!(matches!(err, RuntimeError::PathTraversalOrSymlink));

    // AuthorizedRoots separates source vs organizer roots
    let src_root = make_trusted_subdir(tmp.path(), "source");
    let org_root = make_trusted_subdir(tmp.path(), "organizer");
    let roots = AuthorizedRoots::new(vec![src_root.clone()], vec![org_root.clone()]);

    assert!(roots
        .validate_source_path(&src_root.join("book.epub"))
        .is_ok());
    assert!(matches!(
        roots.validate_source_path(&org_root.join("book.epub")),
        Err(RuntimeError::ForbiddenRoot)
    ));
    assert!(roots
        .validate_organizer_path(&org_root.join("Author/book.epub"))
        .is_ok());
    assert!(matches!(
        roots.validate_organizer_path(&src_root.join("Author/book.epub")),
        Err(RuntimeError::ForbiddenRoot)
    ));
    assert!(matches!(
        roots.validate_source_path(&src_root.join("../escape.epub")),
        Err(RuntimeError::PathTraversalOrSymlink)
    ));
}

#[test]
fn test_staged_upload_raii_cleanup_and_verified_unlink() {
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let src_root = make_trusted_subdir(tmp.path(), "uploads");
    let roots = vec![src_root.clone()];

    // Drop without persist -> removed automatically
    let dropped_path = src_root.join("dropped.epub");
    {
        let mut staged = StagedUploadFile::create_in_root(&src_root, "dropped.epub").unwrap();
        staged.write_all(b"partial upload").unwrap();
        assert!(dropped_path.exists());
    }
    assert!(!dropped_path.exists());

    // Persist -> kept on disk, readable via open_regular_in_roots, removable via unlink_verified_in_roots
    let mut staged = StagedUploadFile::create_in_root(&src_root, "kept.epub").unwrap();
    staged.write_all(b"complete epub bytes").unwrap();
    staged.sync_all().unwrap();
    staged.persist();
    let kept_path = src_root.join("kept.epub");
    assert!(kept_path.exists());

    let (_f, ident) = open_regular_in_roots(&roots, &kept_path).unwrap();
    assert!(ident.ino > 0);
    unlink_verified_in_roots(&roots, &kept_path).unwrap();
    assert!(!kept_path.exists());
}

#[test]
fn test_ingest_and_deduplication_and_watcher_lifecycle() {
    let (tmp, pool) = setup_db();
    let src_root = make_trusted_subdir(tmp.path(), "inbox");
    let org_root = make_trusted_subdir(tmp.path(), "library");
    let roots = AuthorizedRoots::new(vec![src_root.clone()], vec![org_root]);
    let op_lock = OperationLock::new();

    let book_path = src_root.join("c_programming.epub");
    fs::write(&book_path, b"fake epub payload 12345").unwrap();

    let extractor = MockExtractor {
        title: "The C Programming Language".to_string(),
        authors: vec!["Brian Kernighan".to_string()],
    };
    let provider = MockProvider {
        title: "The C Programming Language".to_string(),
        authors: vec!["Brian Kernighan".to_string()],
    };

    let first = ingest_file_blocking(
        &pool,
        &roots,
        &op_lock,
        &extractor,
        &[&provider],
        &book_path,
        None,
    )
    .expect("first ingest");
    assert!(!first.deduplicated);
    assert!(first.auto_accepted);

    let second = ingest_file_blocking(
        &pool,
        &roots,
        &op_lock,
        &extractor,
        &[&provider],
        &book_path,
        None,
    )
    .expect("second ingest");
    assert!(second.deduplicated);
    assert_eq!(first.file_id, second.file_id);
    assert_eq!(first.edition_id, second.edition_id);

    let copy = src_root.join("duplicate.epub");
    fs::write(&copy, b"fake epub payload 12345").unwrap();
    let copied = ingest_file_blocking(
        &pool,
        &roots,
        &op_lock,
        &extractor,
        &[&provider],
        &copy,
        None,
    )
    .unwrap();
    assert_eq!(first.file_id, copied.file_id);
    let stored_path = || {
        pool.read(|conn| {
            conn.query_row("SELECT path FROM file WHERE id=?1", [first.file_id], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
        })
        .unwrap()
    };
    assert_eq!(stored_path(), book_path.to_str().unwrap());
    fs::remove_file(&book_path).unwrap();
    ingest_file_blocking(
        &pool,
        &roots,
        &op_lock,
        &extractor,
        &[&provider],
        &copy,
        None,
    )
    .unwrap();
    assert_eq!(stored_path(), copy.to_str().unwrap());
    let third = src_root.join("third.epub");
    fs::write(&third, b"fake epub payload 12345").unwrap();
    fs::remove_file(&copy).unwrap();
    let outside = tmp.path().join("outside.epub");
    fs::write(&outside, b"preserved external").unwrap();
    std::os::unix::fs::symlink(&outside, &copy).unwrap();
    assert!(ingest_file_blocking(
        &pool,
        &roots,
        &op_lock,
        &extractor,
        &[&provider],
        &third,
        None
    )
    .is_err());
    assert_eq!(stored_path(), copy.to_str().unwrap());
    assert_eq!(fs::read(&outside).unwrap(), b"preserved external");

    // Watcher lifecycle under tokio runtime
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let watcher = WatcherManager::new(Duration::from_millis(20), Arc::new(|_p| {}), None);
        assert!(!watcher.is_running());
        let started = watcher
            .start(std::slice::from_ref(&src_root), &roots)
            .unwrap();
        if started {
            assert!(watcher.is_running());
            let guard = watcher.pause_for_operation(roots.clone());
            assert!(!watcher.is_running());
            drop(guard);
            assert!(watcher.is_running());
            watcher.stop();
            assert!(!watcher.is_running());
        }
    });
}

#[test]
fn test_boot_recover_tla_correspondence() {
    let (_tmp, pool) = setup_db();

    // boot_recover TLA+ correspondence: running -> pending (< max_attempts) or failed (>= max_attempts)
    let store = SqliteTaskStore::new(&pool);
    let t1 = store
        .enqueue(TASK_KIND_IMPORT_SCAN, Some(r#"{"paths":[]}"#))
        .unwrap();
    let t2 = store
        .enqueue(TASK_KIND_IMPORT_SCAN, Some(r#"{"paths":[]}"#))
        .unwrap();
    let _c1 = store.claim_next().unwrap().unwrap();
    let _c2 = store.claim_next().unwrap().unwrap();
    // Bump t2 attempts to 3 (max_attempts = 3)
    pool.write_immediate(|conn| {
        conn.execute("UPDATE task SET attempts = 3 WHERE id = ?1", [t2.id])
            .unwrap();
        Ok(())
    })
    .unwrap();

    let recovered = store.boot_recover(3).unwrap();
    assert_eq!(recovered, 2);

    let r1 = store.get_task(t1.id).unwrap().unwrap();
    let r2 = store.get_task(t2.id).unwrap().unwrap();
    assert_eq!(r1.status, "pending");
    assert_eq!(r1.attempts, 1);
    assert_eq!(r2.status, "failed");
    assert_eq!(r2.attempts, 3);
}

#[test]
fn test_task_queue_runtime_sanitizes_errors_and_no_path_leak() {
    let (tmp, pool) = setup_db();
    let src_root = make_trusted_subdir(tmp.path(), "inbox");
    let org_root = make_trusted_subdir(tmp.path(), "library");
    let forbidden_secret_dir = make_trusted_subdir(tmp.path(), "secret_private_dir_xyz");
    let roots = AuthorizedRoots::new(vec![src_root.clone()], vec![org_root]);
    let op_lock = OperationLock::new();

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let queue = TaskQueueRuntime::start(
            pool.clone(),
            roots,
            op_lock,
            None,
            Arc::new(MockExtractor {
                title: "Book".to_string(),
                authors: vec!["Author".to_string()],
            }),
            vec![],
            TaskQueueConfig {
                max_attempts: 3,
                heartbeat_interval: Duration::from_secs(5),
            },
        )
        .expect("start queue");

        let bad_payload = serde_json::json!({
            "paths": [forbidden_secret_dir.to_string_lossy()]
        })
        .to_string();
        let bad_task = queue
            .enqueue(TASK_KIND_IMPORT_SCAN, Some(&bad_payload))
            .unwrap();

        // Wait up to 3s for bad_task to finish
        let store = SqliteTaskStore::new(&pool);
        let mut finished = None;
        for _ in 0..60 {
            if let Some(t) = store.get_task(bad_task.id).unwrap() {
                if t.status == "failed" || t.status == "done" {
                    finished = Some(t);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let finished = finished.expect("task should finish");
        assert_eq!(finished.status, "failed");
        let res_json = finished.result_json.unwrap_or_default();
        assert!(res_json.contains("E_FORBIDDEN_ROOT"), "got: {res_json}");
        assert!(
            !res_json.contains("secret_private_dir_xyz"),
            "OS path leaked in result_json: {res_json}"
        );

        queue.shutdown();
    });
}

/// T4 (DECISAO.md r5 §3.3): concurrent claims through the PRODUCT `SqliteTaskStore::claim_next`,
/// from 8 `DbPool`s opened with the same catalog lock (each with its own writer), started together:
/// every task is claimed exactly once, no call fails, and `claim_next` leaves `attempts` alone.
#[test]
fn a0_queue_concurrent_claim_each_task_once() {
    let (_tmp, pool) = setup_db();
    let store = SqliteTaskStore::new(&pool);
    let mut expected: BTreeMap<i64, i32> = BTreeMap::new();
    for _ in 0..200 {
        let t = store
            .enqueue(TASK_KIND_IMPORT_SCAN, Some(r#"{"paths":[]}"#))
            .unwrap();
        expected.insert(t.id, t.attempts);
    }
    let pools: Vec<Arc<DbPool>> = (0..8)
        .map(|_| {
            Arc::new(
                DbPool::open(
                    Arc::clone(pool.catalog_lock()),
                    1,
                    mai_db::schema::InitMode::NoChanges,
                )
                .unwrap(),
            )
        })
        .collect();
    let barrier = Arc::new(std::sync::Barrier::new(pools.len()));
    let threads: Vec<_> = pools
        .into_iter()
        .map(|p| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || -> Result<Vec<i64>, PortError> {
                let s = SqliteTaskStore::new(&p);
                barrier.wait();
                let mut ids = Vec::new();
                while let Some(t) = s.claim_next()? {
                    ids.push(t.id);
                }
                Ok(ids)
            })
        })
        .collect();
    let mut claimed = Vec::new();
    for t in threads {
        let ids = t.join().unwrap();
        assert!(ids.is_ok(), "no claim may fail: {ids:?}");
        claimed.extend(ids.unwrap());
    }
    assert_eq!(claimed.len(), 200, "sum of the claims");
    let distinct: std::collections::BTreeSet<i64> = claimed.iter().copied().collect();
    assert_eq!(distinct.len(), 200, "each task claimed once");
    assert_eq!(
        distinct,
        expected.keys().copied().collect::<std::collections::BTreeSet<i64>>(),
        "the claimed ids are the enqueued ones"
    );
    for (id, attempts) in &expected {
        let t = store.get_task(*id).unwrap().unwrap();
        assert_eq!(t.status, "running", "task {id}");
        assert_eq!(t.attempts, *attempts, "claim_next does not touch attempts (task {id})");
    }
}

/// T4 (DECISAO r7 §3.3), candidate for the 1c: the race of the two-transaction mutant shows up in
/// most rounds but not in all of them, so the same frozen round runs 10 times (fresh database each).
#[test]
fn a0_queue_concurrent_claim_each_task_once_ten_rounds() {
    for _ in 0..10 {
        a0_queue_concurrent_claim_each_task_once();
    }
}

/// T5 helper: an extractor that blocks until the test opens its gate, announces every call and
/// counts the calls per file (the pinned alias is resolved to the real file).
struct GateExtractor {
    entered: std::sync::Mutex<std::sync::mpsc::Sender<String>>,
    gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    calls: std::sync::Mutex<BTreeMap<String, usize>>,
}

impl FileExtractor for GateExtractor {
    fn extract(&self, path: &str) -> Result<ExtractedMetadata, PortError> {
        let key = fs::canonicalize(path)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| path.to_string());
        *self.calls.lock().unwrap().entry(key.clone()).or_default() += 1;
        let _ = self.entered.lock().unwrap().send(key);
        let (open, cv) = &*self.gate;
        let mut open = open.lock().unwrap();
        while !*open {
            open = cv.wait(open).unwrap();
        }
        Ok(ExtractedMetadata {
            title: Some("Gate".to_string()),
            authors: vec!["Author".to_string()],
            identifiers: vec![],
            language: Some("en".to_string()),
            year: Some(2000),
            pages: Some(10),
            format: Some("epub".to_string()),
            drm: false,
        })
    }
}

type TaskRow = (i64, String, i64, Option<String>, Option<String>);

fn task_table(pool: &DbPool) -> Vec<TaskRow> {
    pool.read(|c| {
        let mut st = c
            .prepare("SELECT id, status, attempts, started_at, finished_at FROM task ORDER BY id")
            .map_err(|e| PortError::Storage(e.to_string()))?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .map_err(|e| PortError::Storage(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| PortError::Storage(e.to_string()))
    })
    .unwrap()
}

/// T5 (DECISAO.md r5 §3.3): one task queue per database in this process (guard keyed by the
/// `dev`/`ino` of the catalog lock, held by the struct, the loop and every running job).
#[test]
fn a0_queue_single_runtime_per_db_in_process() {
    let (tmp, pool) = setup_db();
    let src = make_trusted_subdir(tmp.path(), "inbox");
    let org = make_trusted_subdir(tmp.path(), "library");
    let roots = AuthorizedRoots::new(vec![src.clone()], vec![org]);
    let first = src.join("first.epub");
    fs::write(&first, b"first book of the gate test").unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let ext = Arc::new(GateExtractor {
        entered: std::sync::Mutex::new(tx),
        gate: Arc::clone(&gate),
        calls: std::sync::Mutex::new(BTreeMap::new()),
    });
    // another DbPool over the SAME catalog lock (same database, same process)
    let pool_b = Arc::new(
        DbPool::open(
            Arc::clone(pool.catalog_lock()),
            1,
            mai_db::schema::InitMode::NoChanges,
        )
        .unwrap(),
    );
    let start = |p: &Arc<DbPool>, r: &AuthorizedRoots| {
        TaskQueueRuntime::start(
            Arc::clone(p),
            r.clone(),
            OperationLock::new(),
            None,
            Arc::clone(&ext) as Arc<dyn FileExtractor>,
            vec![],
            TaskQueueConfig {
                max_attempts: 3,
                heartbeat_interval: Duration::from_secs(5),
            },
        )
    };
    // a failed assertion must not leave the job blocked in the extractor (the runtime's drop waits
    // for `spawn_blocking` jobs): the gate also opens when the test unwinds
    struct OpenOnDrop(Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>);
    impl Drop for OpenOnDrop {
        fn drop(&mut self) {
            let (open, cv) = &*self.0;
            *open.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cv.notify_all();
        }
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    // declared AFTER `rt`, so it is dropped (gate opened) BEFORE the runtime waits for its jobs
    let _open_on_drop = OpenOnDrop(Arc::clone(&gate));
    rt.block_on(async {
        let a = start(&pool, &roots).expect("queue A");
        let scan = serde_json::json!({ "paths": [src.to_string_lossy()] }).to_string();
        let task = a.enqueue(TASK_KIND_IMPORT_SCAN, Some(&scan)).unwrap();
        let entered = rx.recv_timeout(Duration::from_secs(30)).expect("queue A reached the extractor");
        let first_key = fs::canonicalize(&first).unwrap().display().to_string();
        assert_eq!(entered, first_key);
        let photo = task_table(&pool);
        let row = photo.iter().find(|r| r.0 == task.id).cloned().unwrap();
        assert_eq!(row.1, "running", "{photo:?}");

        // (a) a second queue on the same database is refused BEFORE boot_recover/reconcile
        let b = start(&pool_b, &roots);
        assert!(matches!(b, Err(RuntimeError::QueueAlreadyRunning)), "(a) {:?}", b.as_ref().err());
        assert_eq!(task_table(&pool), photo, "(a) the refusal changes nothing");

        // (d) control: a queue on ANOTHER database of this process starts meanwhile
        let (tmp2, pool2) = setup_db();
        let src2 = make_trusted_subdir(tmp2.path(), "inbox");
        let org2 = make_trusted_subdir(tmp2.path(), "library");
        let other = start(&pool2, &AuthorizedRoots::new(vec![src2], vec![org2]));
        assert!(other.is_ok(), "(d) {:?}", other.as_ref().err());
        other.unwrap().stop().await;

        // (b) A stops (loop and heartbeat gone) while its task still runs: still refused
        a.stop().await;
        let b = start(&pool_b, &roots);
        assert!(matches!(b, Err(RuntimeError::QueueAlreadyRunning)), "(b) {:?}", b.as_ref().err());
        assert_eq!(task_table(&pool), photo, "(b) the refusal changes nothing");

        // (c) the task ends: the guard is released; wait for that condition (no sleep), 10 s cap
        {
            let (open, cv) = &*gate;
            *open.lock().unwrap() = true;
            cv.notify_all();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let b = loop {
            match start(&pool_b, &roots) {
                Ok(q) => break q,
                Err(RuntimeError::QueueAlreadyRunning) => {
                    assert!(std::time::Instant::now() < deadline, "(c) guard never released");
                    tokio::task::yield_now().await;
                }
                Err(e) => panic!("(c) unexpected error {e:?}"),
            }
        };
        let original = SqliteTaskStore::new(&pool).get_task(task.id).unwrap().unwrap();
        assert_eq!(original.status, "done", "(c) the original task finished");
        assert_eq!(i64::from(original.attempts), row.2, "(c) not run again (attempts)");
        assert_eq!(
            ext.calls.lock().unwrap().get(&first_key).copied(),
            Some(1),
            "(c) the extractor ran once for that file"
        );
        // the new queue runs a new task to `done`
        let batch = make_trusted_subdir(&src, "batch2");
        fs::write(batch.join("second.epub"), b"second book of the gate test").unwrap();
        let scan2 = serde_json::json!({ "paths": [batch.to_string_lossy()] }).to_string();
        let t2 = b.enqueue(TASK_KIND_IMPORT_SCAN, Some(&scan2)).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let done = loop {
            let t = SqliteTaskStore::new(&pool).get_task(t2.id).unwrap().unwrap();
            if t.status == "done" || t.status == "failed" {
                break t;
            }
            assert!(std::time::Instant::now() < deadline, "(c) new task did not finish: {t:?}");
            tokio::task::yield_now().await;
        };
        assert_eq!(done.status, "done", "{done:?}");
        b.stop().await;
    });
}

#[cfg(feature = "test-failpoints")]
mod organizer_failpoint_tests {
    use super::*;
    use mai_core::ports::OrganizeStore;
    use mai_db::organize::SqliteOrganizeStore;
    use mai_runtime::failpoints::{set_force_exdev, set_thread_failpoint};
    use mai_runtime::organizer::{
        apply_manifest, boot_reconcile, preview_manifest, rollback_manifest,
    };

    fn seed_ingested_book(
        pool: &DbPool,
        roots: &AuthorizedRoots,
        op_lock: &OperationLock,
        src_path: &Path,
        bytes: &[u8],
        title: &str,
        author: &str,
    ) -> IngestedSeed {
        fs::write(src_path, bytes).unwrap();
        let extractor = MockExtractor {
            title: title.to_string(),
            authors: vec![author.to_string()],
        };
        let provider = MockProvider {
            title: title.to_string(),
            authors: vec![author.to_string()],
        };
        let out = ingest_file_blocking(
            pool,
            roots,
            op_lock,
            &extractor,
            &[&provider],
            src_path,
            None,
        )
        .unwrap();
        IngestedSeed {
            file_id: out.file_id,
            edition_id: out.edition_id,
        }
    }

    struct IngestedSeed {
        file_id: i64,
        edition_id: i64,
    }

    #[test]
    fn test_organizer_duplicate_destination_and_happy_apply_rollback() {
        let (tmp, pool) = setup_db();
        let src_root = make_trusted_subdir(tmp.path(), "src");
        let org_root = make_trusted_subdir(tmp.path(), "org");
        let roots = AuthorizedRoots::new(vec![src_root.clone()], vec![org_root.clone()]);
        let op_lock = OperationLock::new();

        let f1 = src_root.join("book1.epub");
        let f2 = src_root.join("book2.epub");
        let _s1 = seed_ingested_book(
            &pool,
            &roots,
            &op_lock,
            &f1,
            b"bytes-one",
            "Dune",
            "Frank Herbert",
        );
        let _s2 = seed_ingested_book(
            &pool,
            &roots,
            &op_lock,
            &f2,
            b"bytes-two",
            "Dune",
            "Frank Herbert",
        );

        let (manifest, ops, summary) =
            preview_manifest(&pool, &roots, &org_root, Some("{author}/{title}"), None).unwrap();
        assert_eq!(summary.planned, 1);
        assert_eq!(summary.skipped, 1);
        assert!(ops
            .iter()
            .any(|o| o.reason.as_deref() == Some("duplicate_destination_in_manifest")));

        let apply = apply_manifest(&pool, &roots, &op_lock, None, manifest.id, None).unwrap();
        assert_eq!(apply.done, 1);
        assert_eq!(apply.skipped, 1);
        assert!(!f1.exists());
        let expected_dst = PathBuf::from(&ops[0].dst_path);
        assert!(expected_dst.exists());

        let rb = rollback_manifest(&pool, &roots, &op_lock, None, manifest.id).unwrap();
        assert_eq!(rb.reverted, 1);
        assert!(f1.exists());
        assert!(!expected_dst.exists());
    }

    #[test]
    fn test_organizer_crash_after_mark_moving_boot_reconciles_back_to_planned() {
        let (tmp, pool) = setup_db();
        let src_root = make_trusted_subdir(tmp.path(), "src");
        let org_root = make_trusted_subdir(tmp.path(), "org");
        let roots = AuthorizedRoots::new(vec![src_root.clone()], vec![org_root.clone()]);
        let op_lock = OperationLock::new();

        let f1 = src_root.join("book.epub");
        let _s1 = seed_ingested_book(
            &pool,
            &roots,
            &op_lock,
            &f1,
            b"content-a",
            "Foundation",
            "Isaac Asimov",
        );
        let (manifest, _ops, _) =
            preview_manifest(&pool, &roots, &org_root, Some("{author}/{title}"), None).unwrap();

        {
            let _fp = set_thread_failpoint(Some("organize_after_mark_moving"));
            let err = apply_manifest(&pool, &roots, &op_lock, None, manifest.id, None).unwrap_err();
            assert!(matches!(err, RuntimeError::InjectedCrash(_)));
        }

        let fixed = boot_reconcile(&pool, &roots, None).unwrap();
        assert!(fixed >= 1);
        let store = SqliteOrganizeStore::new(&pool);
        let (m, ops) = store.get_manifest(manifest.id).unwrap().unwrap();
        // BootReconcileResumeApply: the manifest stays `applying` (a valid ManifestState) with
        // the reconciled op back to `planned`; it is never rewritten to `planned`.
        assert_eq!(m.status, "applying");
        assert_eq!(ops[0].status, "planned");
        assert!(f1.exists());
        assert_manifest_invariant(&store, manifest.id);
        let resumed = apply_manifest(&pool, &roots, &op_lock, None, manifest.id, None).unwrap();
        assert_eq!(resumed.done, 1);
        let (m, ops) = store.get_manifest(manifest.id).unwrap().unwrap();
        assert_eq!(
            (m.status.as_str(), ops[0].status.as_str()),
            ("applied", "done")
        );
        assert!(!f1.exists());
        assert_manifest_invariant(&store, manifest.id);
    }

    #[test]
    fn test_organizer_crash_after_displace_fs_and_displace_db_boot_reconciles() {
        let (tmp, pool) = setup_db();
        let src_root = make_trusted_subdir(tmp.path(), "src");
        let org_root = make_trusted_subdir(tmp.path(), "org");
        let roots = AuthorizedRoots::new(vec![src_root.clone()], vec![org_root.clone()]);
        let op_lock = OperationLock::new();

        let f1 = src_root.join("new_foundation.epub");
        let s1 = seed_ingested_book(
            &pool,
            &roots,
            &op_lock,
            &f1,
            b"new-foundation-bytes",
            "Foundation",
            "Isaac Asimov",
        );
        let (manifest, ops, _) = preview_manifest(
            &pool,
            &roots,
            &org_root,
            Some("{author}/{title}"),
            Some(&[s1.edition_id]),
        )
        .unwrap();

        // Seed existing occupant at the exact rendered dst_path
        let occupant_path = PathBuf::from(&ops[0].dst_path);
        fs::create_dir_all(occupant_path.parent().unwrap()).unwrap();
        fs::set_permissions(
            occupant_path.parent().unwrap(),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let occupant_roots = AuthorizedRoots::new(
            vec![src_root.clone(), org_root.clone()],
            vec![org_root.clone()],
        );
        let occupant = seed_ingested_book(
            &pool,
            &occupant_roots,
            &op_lock,
            &occupant_path,
            b"old-occupant-bytes",
            "Old Occupant",
            "Someone",
        );

        // Crash right after displacing occupant on FS (before DB displace)
        {
            let _fp = set_thread_failpoint(Some("organize_after_displace_fs"));
            let err = apply_manifest(&pool, &roots, &op_lock, None, manifest.id, None).unwrap_err();
            assert!(matches!(err, RuntimeError::InjectedCrash(_)));
        }
        assert!(!occupant_path.exists());
        boot_reconcile(&pool, &roots, None).unwrap();
        let store = SqliteOrganizeStore::new(&pool);
        let (_, ops_after_fs) = store.get_manifest(manifest.id).unwrap().unwrap();
        let keep_path = PathBuf::from(ops_after_fs[0].displaced_keep_path.as_ref().unwrap());
        assert!(keep_path.exists());
        assert_eq!(fs::read(&keep_path).unwrap(), b"old-occupant-bytes");
        assert_eq!(
            store
                .get_file_path_by_id(occupant.file_id)
                .unwrap()
                .as_deref(),
            Some(keep_path.to_string_lossy().as_ref())
        );

        // Now complete apply_manifest and rollback_manifest -> occupant is restored to occupant_path
        let apply_res = apply_manifest(&pool, &roots, &op_lock, None, manifest.id, None).unwrap();
        let (_, ops_debug) = store.get_manifest(manifest.id).unwrap().unwrap();
        assert_eq!(
            apply_res.done, 1,
            "apply_res={apply_res:?}, ops={ops_debug:?}"
        );
        assert!(occupant_path.exists());
        assert_eq!(fs::read(&occupant_path).unwrap(), b"new-foundation-bytes");
        rollback_manifest(&pool, &roots, &op_lock, None, manifest.id).unwrap();
        assert!(occupant_path.exists());
        assert_eq!(fs::read(&occupant_path).unwrap(), b"old-occupant-bytes");
        assert_eq!(
            store
                .get_file_path_by_id(occupant.file_id)
                .unwrap()
                .as_deref(),
            Some(occupant_path.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn test_organizer_exdev_tmp_pre_inode_preserves_file_while_verified_tmp_is_unlinked() {
        let (tmp, pool) = setup_db();
        let src_root = make_trusted_subdir(tmp.path(), "src");
        let org_root = make_trusted_subdir(tmp.path(), "org");
        let roots = AuthorizedRoots::new(vec![src_root.clone()], vec![org_root.clone()]);
        let op_lock = OperationLock::new();

        let f1 = src_root.join("exdev_book.epub");
        let _s1 = seed_ingested_book(
            &pool,
            &roots,
            &op_lock,
            &f1,
            b"exdev-bytes-1234",
            "Dune Messiah",
            "Frank Herbert",
        );
        let (manifest, _ops, _) =
            preview_manifest(&pool, &roots, &org_root, Some("{author}/{title}"), None).unwrap();

        // Case A: crash after staging_tmp_path is recorded, BEFORE staging_tmp_dev/ino are recorded.
        // Spec 4b: physical tmp file MUST BE PRESERVED!
        {
            let _exdev = set_force_exdev(true);
            let _fp = set_thread_failpoint(Some("organize_after_tmp_path_pre_inode"));
            let err = apply_manifest(&pool, &roots, &op_lock, None, manifest.id, None).unwrap_err();
            assert!(matches!(err, RuntimeError::InjectedCrash(_)));
        }
        let store = SqliteOrganizeStore::new(&pool);
        let (_, ops_before) = store.get_manifest(manifest.id).unwrap().unwrap();
        let tmp_path_a = PathBuf::from(ops_before[0].staging_tmp_path.as_ref().unwrap());
        assert!(tmp_path_a.exists());
        assert!(ops_before[0].staging_tmp_dev.is_none());
        assert!(ops_before[0].staging_tmp_ino.is_none());

        boot_reconcile(&pool, &roots, None).unwrap();
        assert!(
            tmp_path_a.exists(),
            "tmp file MUST be preserved when staging_tmp_dev/ino are NULL"
        );
        let (_, ops_after_a) = store.get_manifest(manifest.id).unwrap().unwrap();
        assert!(ops_after_a[0].staging_tmp_path.is_none());
        // Clean up preserved file from case A manually before case B
        fs::remove_file(&tmp_path_a).unwrap();

        // Case B: crash after all 3 staging fields (path, dev, ino) are recorded -> MUST unlink tmp file.
        {
            let _exdev = set_force_exdev(true);
            let _fp = set_thread_failpoint(Some("organize_after_exdev_copy_tmp"));
            let err = apply_manifest(&pool, &roots, &op_lock, None, manifest.id, None).unwrap_err();
            assert!(matches!(err, RuntimeError::InjectedCrash(_)));
        }
        let (_, ops_b) = store.get_manifest(manifest.id).unwrap().unwrap();
        let tmp_path_b = PathBuf::from(ops_b[0].staging_tmp_path.as_ref().unwrap());
        assert!(tmp_path_b.exists());
        assert!(ops_b[0].staging_tmp_dev.is_some());
        assert!(ops_b[0].staging_tmp_ino.is_some());

        boot_reconcile(&pool, &roots, None).unwrap();
        assert!(
            !tmp_path_b.exists(),
            "tmp file MUST be unlinked when path+dev+ino all match"
        );

        // Case C: crash after EXDEV move to dst (before commit_op_done) -> reconciled forward to done
        {
            let _exdev = set_force_exdev(true);
            let _fp = set_thread_failpoint(Some("organize_after_exdev_move_dst"));
            let err = apply_manifest(&pool, &roots, &op_lock, None, manifest.id, None).unwrap_err();
            assert!(matches!(err, RuntimeError::InjectedCrash(_)));
        }
        boot_reconcile(&pool, &roots, None).unwrap();
        let (m_c, ops_c) = store.get_manifest(manifest.id).unwrap().unwrap();
        assert_eq!(m_c.status, "applied");
        assert_eq!(ops_c[0].status, "done");
        assert!(!f1.exists());
        assert!(PathBuf::from(&ops_c[0].dst_path).exists());
    }

    #[test]
    fn test_organizer_rollback_crash_before_commit_reverted_reconciles() {
        let (tmp, pool) = setup_db();
        let src_root = make_trusted_subdir(tmp.path(), "src");
        let org_root = make_trusted_subdir(tmp.path(), "org");
        let roots = AuthorizedRoots::new(vec![src_root.clone()], vec![org_root.clone()]);
        let op_lock = OperationLock::new();

        let f1 = src_root.join("new_children.epub");
        let s1 = seed_ingested_book(
            &pool,
            &roots,
            &op_lock,
            &f1,
            b"new-children",
            "Children of Dune",
            "Frank Herbert",
        );

        let (manifest, ops, _) = preview_manifest(
            &pool,
            &roots,
            &org_root,
            Some("{author}/{title}"),
            Some(&[s1.edition_id]),
        )
        .unwrap();

        let occupant_path = PathBuf::from(&ops[0].dst_path);
        fs::create_dir_all(occupant_path.parent().unwrap()).unwrap();
        fs::set_permissions(
            occupant_path.parent().unwrap(),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let occupant_roots = AuthorizedRoots::new(
            vec![src_root.clone(), org_root.clone()],
            vec![org_root.clone()],
        );
        let occupant = seed_ingested_book(
            &pool,
            &occupant_roots,
            &op_lock,
            &occupant_path,
            b"old-children",
            "Old Children",
            "Someone",
        );
        apply_manifest(&pool, &roots, &op_lock, None, manifest.id, None).unwrap();

        {
            let _fp = set_thread_failpoint(Some("organize_before_commit_reverted"));
            let err = rollback_manifest(&pool, &roots, &op_lock, None, manifest.id).unwrap_err();
            assert!(matches!(err, RuntimeError::InjectedCrash(_)));
        }

        boot_reconcile(&pool, &roots, None).unwrap();
        let store = SqliteOrganizeStore::new(&pool);
        let (m, ops) = store.get_manifest(manifest.id).unwrap().unwrap();
        assert_eq!(m.status, "rolled_back");
        assert_eq!(ops[0].status, "reverted");
        assert!(f1.exists());
        assert!(occupant_path.exists());
        assert_eq!(fs::read(&occupant_path).unwrap(), b"old-children");
        assert_eq!(
            store
                .get_file_path_by_id(occupant.file_id)
                .unwrap()
                .as_deref(),
            Some(occupant_path.to_string_lossy().as_ref())
        );
    }

    // ---------------------------------------------------------------------------------------
    // Shared fixtures for the model/code correspondence harness (spec §3.2, O1/O2/O6)
    // ---------------------------------------------------------------------------------------

    /// `ManifestConsistency` (Organizer.tla) over real table state: only `ManifestStates`;
    /// `failed` => some failed op; `applied` => all ops done/skipped.
    fn assert_manifest_invariant(store: &SqliteOrganizeStore<'_>, manifest_id: i64) {
        let (m, ops) = store.get_manifest(manifest_id).unwrap().unwrap();
        assert!(
            [
                "preview",
                "applying",
                "applied",
                "rolling_back",
                "rolled_back",
                "failed"
            ]
            .contains(&m.status.as_str()),
            "manifest status outside ManifestStates: {}",
            m.status
        );
        if m.status == "failed" {
            assert!(
                ops.iter().any(|o| o.status == "failed"),
                "failed without failed op: {ops:?}"
            );
        }
        if m.status == "applied" {
            assert!(
                ops.iter()
                    .all(|o| matches!(o.status.as_str(), "done" | "skipped")),
                "applied with non-terminal ops: {ops:?}"
            );
        }
    }

    const NEW_BYTES: &[u8] = b"new-book-bytes";
    const OCC_BYTES: &[u8] = b"old-occupant-bytes";

    struct Scenario {
        _tmp: TempDir,
        db_path: PathBuf,
        // A0: one owner per database (the catalog lock on the file). The parent RELEASES its pool
        // before a child process opens the same database (`release`) and reopens it on demand
        // (`pool()`), instead of keeping it open while the child runs.
        pool_cell: std::sync::Mutex<Option<Arc<DbPool>>>,
        src_root: PathBuf,
        org_root: PathBuf,
        roots: AuthorizedRoots,
        op_lock: OperationLock,
        manifest_id: i64,
        src: PathBuf,
        dst: PathBuf,
        keep: PathBuf,
        occupant_file_id: Option<i64>,
        book_file_id: i64,
    }

    /// One book to move into `org/<author>/<title>`, optionally with a catalogued occupant at dst.
    fn scenario(with_occupant: bool) -> Scenario {
        let (tmp, pool) = setup_db();
        let src_root = make_trusted_subdir(tmp.path(), "src");
        let org_root = make_trusted_subdir(tmp.path(), "org");
        let roots = AuthorizedRoots::new(vec![src_root.clone()], vec![org_root.clone()]);
        let op_lock = OperationLock::new();
        let src = src_root.join("book.epub");
        let s1 = seed_ingested_book(
            &pool,
            &roots,
            &op_lock,
            &src,
            NEW_BYTES,
            "Foundation",
            "Isaac Asimov",
        );
        let (manifest, ops, _) = preview_manifest(
            &pool,
            &roots,
            &org_root,
            Some("{author}/{title}"),
            Some(&[s1.edition_id]),
        )
        .unwrap();
        let dst = PathBuf::from(&ops[0].dst_path);
        let mut occupant_file_id = None;
        if with_occupant {
            fs::create_dir_all(dst.parent().unwrap()).unwrap();
            fs::set_permissions(dst.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
            let occ_roots = AuthorizedRoots::new(
                vec![src_root.clone(), org_root.clone()],
                vec![org_root.clone()],
            );
            occupant_file_id = Some(
                seed_ingested_book(
                    &pool, &occ_roots, &op_lock, &dst, OCC_BYTES, "Old", "Someone",
                )
                .file_id,
            );
        }
        let keep = PathBuf::from(format!("{}.mai.keep.{}", dst.display(), ops[0].id));
        Scenario {
            db_path: tmp.path().join("test.db"),
            _tmp: tmp,
            pool_cell: std::sync::Mutex::new(Some(pool)),
            src_root,
            org_root,
            roots,
            op_lock,
            manifest_id: manifest.id,
            src,
            dst,
            keep,
            occupant_file_id,
            book_file_id: s1.file_id,
        }
    }

    fn file_path(pool: &DbPool, file_id: i64) -> String {
        SqliteOrganizeStore::new(pool)
            .get_file_path_by_id(file_id)
            .unwrap()
            .unwrap()
    }

    fn manifest_state(pool: &DbPool, id: i64) -> (String, Vec<String>) {
        let (m, ops) = SqliteOrganizeStore::new(pool)
            .get_manifest(id)
            .unwrap()
            .unwrap();
        (m.status, ops.into_iter().map(|o| o.status).collect())
    }

    fn no_tmp_leftovers(dir: &Path) {
        for entry in walk(dir) {
            assert!(
                !entry.to_string_lossy().contains(".mai.tmp."),
                "leftover tmp: {entry:?}"
            );
        }
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = vec![];
        if let Ok(rd) = fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    out.extend(walk(&p));
                } else {
                    out.push(p);
                }
            }
        }
        out
    }

    /// Final state of a fully applied scenario (no loss, DB agrees with disk, occupant kept).
    fn assert_applied_end_state(sc: &Scenario, pool: &DbPool) {
        let store = SqliteOrganizeStore::new(pool);
        assert_eq!(
            manifest_state(pool, sc.manifest_id),
            ("applied".into(), vec!["done".into()])
        );
        assert_manifest_invariant(&store, sc.manifest_id);
        assert!(!sc.src.exists());
        assert_eq!(fs::read(&sc.dst).unwrap(), NEW_BYTES);
        assert_eq!(file_path(pool, sc.book_file_id), sc.dst.to_string_lossy());
        if let Some(occ) = sc.occupant_file_id {
            assert_eq!(fs::read(&sc.keep).unwrap(), OCC_BYTES);
            assert_eq!(file_path(pool, occ), sc.keep.to_string_lossy());
        }
        no_tmp_leftovers(&sc.org_root);
    }

    // ------------------------------- O1: error after the disk was touched -----------------------

    /// Applies with a NON-injected I/O error armed at `point`; returns after the in-place
    /// reconciliation (N2): the manifest is already terminal when the lock is released.
    fn apply_with_io_error(
        sc: &Scenario,
        point: &str,
        exdev: bool,
    ) -> mai_runtime::organizer::ApplySummary {
        use mai_runtime::failpoints::set_thread_io_error;
        let _exdev = set_force_exdev(exdev);
        let _fp = set_thread_io_error(Some(point));
        apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap()
    }

    #[test]
    fn o1_non_injected_error_after_move_is_never_marked_failed() {
        let sc = scenario(false);
        let summary = apply_with_io_error(&sc, "organize_after_move_before_commit", false);
        // Disk already moved: never `failed`; reconciled forward to done under the lock.
        assert_eq!((summary.done, summary.failed), (1, 0));
        assert_applied_end_state(&sc, &sc.pool());
    }

    #[test]
    fn o1_error_after_displace_keeps_links_and_rollback_restores_occupant() {
        let sc = scenario(true);
        let summary = apply_with_io_error(&sc, "organize_after_displace_db", false);
        // N6 (option a): occupant already displaced, new book still at src: the in-place
        // reconciliation GIVES THE OCCUPANT BACK to dst (exact FailOpSafe) and clears the links.
        // Stronger than before: no occupant left in `.mai.keep`, no model extension.
        assert_eq!((summary.done, summary.failed), (0, 1));
        let (m, ops) = SqliteOrganizeStore::new(&sc.pool()).get_manifest(sc.manifest_id).unwrap().unwrap();
        assert_eq!(
            (m.status.as_str(), ops[0].status.as_str()),
            ("failed", "failed")
        );
        assert!(ops[0].displaced_file_id.is_none() && ops[0].displaced_keep_path.is_none());
        assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES);
        assert!(!sc.keep.exists());
        assert_eq!(
            file_path(&sc.pool(), sc.occupant_file_id.unwrap()),
            sc.dst.to_string_lossy()
        );
        assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);
        assert_manifest_invariant(&SqliteOrganizeStore::new(&sc.pool()), sc.manifest_id);
        // `failed` is a StartApply source: the retry displaces the occupant again and finishes.
        let retry =
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        assert_eq!((retry.done, retry.failed), (1, 0));
        assert_applied_end_state(&sc, &sc.pool());
        rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
        assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES);
        assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);
        assert_eq!(
            file_path(&sc.pool(), sc.occupant_file_id.unwrap()),
            sc.dst.to_string_lossy()
        );
    }

    #[test]
    fn o1_exdev_unlink_failure_after_tmp_rename_is_reconciled_not_failed() {
        let sc = scenario(false);
        // Fails right after renameat2(tmp -> dst), i.e. before unlinkat(src): both copies exist.
        let summary = apply_with_io_error(&sc, "organize_after_exdev_move_dst", true);
        assert_eq!((summary.done, summary.failed), (1, 0));
        assert_applied_end_state(&sc, &sc.pool());
    }

    #[test]
    fn o1_error_after_commit_op_done_keeps_done() {
        let sc = scenario(false);
        let summary = apply_with_io_error(&sc, "organize_after_commit_op_done", false);
        assert_eq!((summary.done, summary.failed), (1, 0));
        assert_applied_end_state(&sc, &sc.pool());
    }

    /// Unsettled state seen by a restart: a REAL process crash after the move leaves the op
    /// `moving` with the manifest `applying`; the boot reconcile finishes it.
    #[test]
    fn o1_crash_after_move_leaves_moving_until_boot_reconcile() {
        let sc = scenario(false);
        assert_really_died(
            spawn_child(
                &sc,
                "apply",
                Some(("organize_after_move_before_commit", "abort")),
                false,
            ),
            "abort",
        );
        let pool2 = sc.pool();
        let (m, ops) = manifest_state(&pool2, sc.manifest_id);
        assert_eq!((m.as_str(), ops[0].as_str()), ("applying", "moving"));
        boot_reconcile(&pool2, &sc.roots, None).unwrap();
        assert_applied_end_state(&sc, &pool2);
    }

    #[test]
    fn o1_error_with_disk_provably_intact_is_failed_safe_and_retryable() {
        use mai_runtime::failpoints::set_thread_io_error;
        let sc = scenario(true);
        {
            // After MarkMoving, before any disk change: FailOpSafe applies.
            let _fp = set_thread_io_error(Some("organize_after_mark_moving"));
            let summary =
                apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None)
                    .unwrap();
            assert_eq!(summary.failed, 1);
        }
        let (m, ops) = SqliteOrganizeStore::new(&sc.pool()).get_manifest(sc.manifest_id).unwrap().unwrap();
        assert_eq!(
            (m.status.as_str(), ops[0].status.as_str()),
            ("failed", "failed")
        );
        assert!(ops[0].displaced_file_id.is_none() && ops[0].displaced_keep_path.is_none());
        assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);
        assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES);
        assert_manifest_invariant(&SqliteOrganizeStore::new(&sc.pool()), sc.manifest_id);
        // `failed` is a valid StartApply source: the retry succeeds.
        apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        assert_applied_end_state(&sc, &sc.pool());
    }

    #[test]
    fn o1_rollback_error_after_move_back_is_reconciled_in_place() {
        use mai_runtime::failpoints::set_thread_io_error;
        let sc = scenario(true);
        apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        let summary = {
            let _fp = set_thread_io_error(Some("organize_rollback_after_move_src"));
            rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap()
        };
        assert_eq!((summary.reverted, summary.failed), (1, 0));
        assert_eq!(
            manifest_state(&sc.pool(), sc.manifest_id),
            ("rolled_back".into(), vec!["reverted".into()])
        );
        assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);
        assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES);
    }

    // ------------------------------- N1/N2 (re-review) -------------------------------------------

    /// N1: the process dies after `mark_op_rolling_back` and before the file returns to src
    /// (`BootReconcileRollback` ELSE UNCHANGED): boot keeps `rolling_back` WITH the displaced
    /// links; a new rollback resumes and ends `reverted` with the occupant restored.
    #[test]
    fn n1_real_crash_before_move_back_keeps_links_and_resumes_rollback() {
        for (point, action, exdev) in [
            ("organize_rollback_after_mark_rolling_back", "abort", false),
            ("organize_rollback_after_mark_rolling_back", "exit", true),
            ("organize_rollback_after_exdev_copy_tmp", "abort", true),
        ] {
            let sc = scenario(true);
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
            assert_really_died(
                spawn_child(&sc, "rollback", Some((point, action)), exdev),
                action,
            );

            let pool2 = sc.pool();
            boot_reconcile(&pool2, &sc.roots, None).unwrap();
            let store = SqliteOrganizeStore::new(&pool2);
            let (m, ops) = store.get_manifest(sc.manifest_id).unwrap().unwrap();
            assert_eq!(
                (m.status.as_str(), ops[0].status.as_str()),
                ("rolling_back", "rolling_back"),
                "{point}"
            );
            assert_eq!(
                ops[0].displaced_file_id, sc.occupant_file_id,
                "{point}: links kept"
            );
            assert_eq!(fs::read(&sc.dst).unwrap(), NEW_BYTES, "book still at dst");
            assert_eq!(
                fs::read(&sc.keep).unwrap(),
                OCC_BYTES,
                "occupant still at .mai.keep"
            );
            assert_manifest_invariant(&store, sc.manifest_id);

            let summary =
                rollback_manifest(&pool2, &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
            assert_eq!((summary.reverted, summary.failed), (1, 0), "{point}");
            assert_eq!(
                manifest_state(&pool2, sc.manifest_id),
                ("rolled_back".into(), vec!["reverted".into()])
            );
            assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);
            assert_eq!(
                fs::read(&sc.dst).unwrap(),
                OCC_BYTES,
                "{point}: occupant restored"
            );
            assert!(!sc.keep.exists());
            assert_eq!(
                file_path(&pool2, sc.occupant_file_id.unwrap()),
                sc.dst.to_string_lossy()
            );
            no_tmp_leftovers(&sc.org_root);
        }
    }

    /// N1 + N2: a non-crash I/O error before the file returns to src (also in the EXDEV copy)
    /// is reconciled under the lock: the op is `failed` WITH links (never silently skipped),
    /// the manifest is terminal (`failed`), and a retry completes the rollback.
    #[test]
    fn n1_io_error_before_move_back_is_terminal_with_links_and_retry_completes() {
        use mai_runtime::failpoints::set_thread_io_error;
        for (point, exdev) in [
            ("organize_rollback_after_mark_rolling_back", false),
            ("organize_rollback_after_exdev_copy_tmp", true),
        ] {
            let sc = scenario(true);
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
            let summary = {
                let _exdev = set_force_exdev(exdev);
                let _fp = set_thread_io_error(Some(point));
                rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap()
            };
            assert_eq!((summary.reverted, summary.failed), (0, 1), "{point}");
            let (m, ops) = SqliteOrganizeStore::new(&sc.pool()).get_manifest(sc.manifest_id).unwrap().unwrap();
            assert_eq!(
                (m.status.as_str(), ops[0].status.as_str()),
                ("failed", "failed")
            );
            assert_eq!(
                ops[0].displaced_file_id, sc.occupant_file_id,
                "{point}: links kept"
            );
            assert_eq!(fs::read(&sc.dst).unwrap(), NEW_BYTES);
            assert_manifest_invariant(&SqliteOrganizeStore::new(&sc.pool()), sc.manifest_id);
            no_tmp_leftovers(&sc.org_root);

            // A new rollback does not skip the op: it finishes it.
            let retry =
                rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
            assert_eq!((retry.reverted, retry.failed), (1, 0), "{point}");
            assert_eq!(
                manifest_state(&sc.pool(), sc.manifest_id),
                ("rolled_back".into(), vec!["reverted".into()])
            );
            assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);
            assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES, "{point}");
            assert_eq!(
                file_path(&sc.pool(), sc.occupant_file_id.unwrap()),
                sc.dst.to_string_lossy()
            );
        }
    }

    /// N2: an `Unsettled` error does not leave an unfinished batch behind when the lock is
    /// released (the ingestion/watcher can run again only in a terminal state).
    #[test]
    fn n2_unsettled_apply_error_leaves_terminal_manifest_without_crash() {
        let sc = scenario(true);
        let summary = apply_with_io_error(&sc, "organize_after_displace_db", false);
        assert_eq!(summary.failed, 1);
        let (m, ops) = manifest_state(&sc.pool(), sc.manifest_id);
        assert!(
            ["applied", "failed", "rolled_back", "preview"].contains(&m.as_str()),
            "non-terminal manifest after lock release: {m} {ops:?}"
        );
        assert!(
            !ops.iter().any(|s| s == "moving" || s == "planned"),
            "{ops:?}"
        );
    }

    /// N2: `--status` without `planned` reaches a valid terminal state (Python: `applied`, or
    /// `failed` when something failed) instead of `applying` forever.
    #[test]
    fn n2_status_filter_without_planned_reaches_terminal_state() {
        use mai_runtime::failpoints::set_thread_io_error;
        // `--status failed` on a manifest with a never-attempted planned op.
        let sc = scenario(false);
        let summary = apply_manifest(
            &sc.pool(),
            &sc.roots,
            &sc.op_lock,
            None,
            sc.manifest_id,
            Some(&["failed"]),
        )
        .unwrap();
        assert_eq!((summary.done, summary.skipped), (0, 1));
        let (m, ops) = SqliteOrganizeStore::new(&sc.pool()).get_manifest(sc.manifest_id).unwrap().unwrap();
        assert_eq!(
            (m.status.as_str(), ops[0].status.as_str()),
            ("applied", "skipped")
        );
        assert_eq!(ops[0].reason.as_deref(), Some("not_selected"));
        assert!(sc.src.exists() && !sc.dst.exists(), "nothing was moved");
        assert_manifest_invariant(&SqliteOrganizeStore::new(&sc.pool()), sc.manifest_id);

        // The useful case: retry only the failed ops after a failure.
        let sc = scenario(true);
        {
            let _fp = set_thread_io_error(Some("organize_after_mark_moving"));
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        }
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "failed");
        let summary = apply_manifest(
            &sc.pool(),
            &sc.roots,
            &sc.op_lock,
            None,
            sc.manifest_id,
            Some(&["failed"]),
        )
        .unwrap();
        assert_eq!(summary.done, 1);
        assert_applied_end_state(&sc, &sc.pool());
    }

    // ------------------------------- O2: transitions aligned to the model -------------------------

    #[test]
    fn o2_apply_and_rollback_validate_source_state_and_moving_op_is_not_skipped() {
        let sc = scenario(false);
        // StartRollback needs applied|failed.
        assert!(matches!(
            rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id),
            Err(RuntimeError::InvalidInput)
        ));
        // Crash after MarkMoving, then apply again WITHOUT boot: the moving op must be reconciled
        // to planned and then processed (it used to be skipped, ending `applied` with planned ops).
        {
            let _fp = set_thread_failpoint(Some("organize_after_mark_moving"));
            assert!(matches!(
                apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None),
                Err(RuntimeError::InjectedCrash(_))
            ));
        }
        let summary =
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        assert_eq!(summary.done, 1);
        assert_applied_end_state(&sc, &sc.pool());
        // StartApply precondition: an `applied` manifest cannot be applied again.
        assert!(matches!(
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None),
            Err(RuntimeError::InvalidInput)
        ));
        rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
        assert!(matches!(
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None),
            Err(RuntimeError::InvalidInput)
        ));
    }

    #[test]
    fn o2_boot_reconcile_never_writes_failed_without_a_failed_op() {
        let sc = scenario(false);
        {
            let _fp = set_thread_failpoint(Some("organize_after_mark_moving"));
            let _ = apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None);
        }
        // Planned op remains => manifest stays `applying`, never `failed`/`planned`.
        boot_reconcile(&sc.pool(), &sc.roots, None).unwrap();
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "applying");
        assert_manifest_invariant(&SqliteOrganizeStore::new(&sc.pool()), sc.manifest_id);
        // Now lose the file on both sides: the op becomes failed and the manifest `failed` with it.
        {
            let _fp = set_thread_failpoint(Some("organize_after_mark_moving"));
            let _ = apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None);
        }
        fs::remove_file(&sc.src).unwrap();
        boot_reconcile(&sc.pool(), &sc.roots, None).unwrap();
        assert_eq!(
            manifest_state(&sc.pool(), sc.manifest_id),
            ("failed".into(), vec!["failed".into()])
        );
        assert_manifest_invariant(&SqliteOrganizeStore::new(&sc.pool()), sc.manifest_id);
    }

    // ------------------------------- O6: watcher active / stopped at boot -------------------------

    fn watcher_for(src_root: &Path, roots: &AuthorizedRoots) -> WatcherManager {
        let w = WatcherManager::new(Duration::from_millis(50), Arc::new(|_p: PathBuf| {}), None);
        assert!(w.start(&[src_root.to_path_buf()], roots).unwrap());
        w
    }

    #[test]
    fn boot_reconcile_restores_watcher_only_when_it_was_running() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        // Active: the crashed apply saved watcher_state = running.
        let sc = scenario(false);
        let w = watcher_for(&sc.src_root, &sc.roots);
        {
            let _fp = set_thread_failpoint(Some("organize_after_mark_moving"));
            let _ = apply_manifest(
                &sc.pool(),
                &sc.roots,
                &sc.op_lock,
                Some(&w),
                sc.manifest_id,
                None,
            );
        }
        let (m, _) = SqliteOrganizeStore::new(&sc.pool())
            .get_manifest(sc.manifest_id)
            .unwrap()
            .unwrap();
        assert_eq!(m.watcher_state.as_deref(), Some("running"));
        w.stop(); // state seen right after a restart with known paths
        assert!(!w.is_running());
        boot_reconcile(&sc.pool(), &sc.roots, Some(&w)).unwrap();
        assert!(
            w.is_running(),
            "watcher_state=running must be restored by boot_reconcile"
        );
        w.stop();

        // Stopped: the watcher was already stopped when the apply started.
        let sc = scenario(false);
        let w = watcher_for(&sc.src_root, &sc.roots);
        w.stop();
        {
            let _fp = set_thread_failpoint(Some("organize_after_mark_moving"));
            let _ = apply_manifest(
                &sc.pool(),
                &sc.roots,
                &sc.op_lock,
                Some(&w),
                sc.manifest_id,
                None,
            );
        }
        let (m, _) = SqliteOrganizeStore::new(&sc.pool())
            .get_manifest(sc.manifest_id)
            .unwrap()
            .unwrap();
        assert_eq!(m.watcher_state.as_deref(), Some("stopped"));
        assert!(!w.is_running());
        boot_reconcile(&sc.pool(), &sc.roots, Some(&w)).unwrap();
        assert!(
            !w.is_running(),
            "a watcher that was stopped must stay stopped"
        );
        // Resume keeps the saved state (stopped) and does not start the watcher either.
        apply_manifest(
            &sc.pool(),
            &sc.roots,
            &sc.op_lock,
            Some(&w),
            sc.manifest_id,
            None,
        )
        .unwrap();
        assert!(!w.is_running());
        assert_applied_end_state(&sc, &sc.pool());
    }

    // ------------------------------- O6: real process crashes -------------------------------------

    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;

    /// Child-process entry point (spawned by the crash tests below; ignored in normal runs).
    /// Runs one organizer/queue operation; with `MAI_TEST_FAILPOINT` + `MAI_TEST_FAILPOINT_ACTION`
    /// = `abort`/`exit` the process dies for real (no Drop, no unwinding).
    #[test]
    #[ignore = "child process entry point"]
    fn child_entry() {
        let Ok(mode) = std::env::var("MAI_CHILD_MODE") else {
            return;
        };
        let var = |k: &str| std::env::var(k).unwrap();
        // A0 (NUC-2): a second owner of the database is refused by the catalog lock on the file
        // (`db_locked`), which replaced the `.mai-worker.lock` of the queue: same exit code 42.
        let pool = match mai_runtime::catalog::open(&mai_runtime::catalog::OpenRequest {
            db_path: PathBuf::from(var("MAI_CHILD_DB")),
            readers: 2,
            ..Default::default()
        }) {
            Ok(c) => c.pool,
            Err(e) if e == mai_runtime::catalog::DB_LOCKED => std::process::exit(42),
            Err(e) => panic!("catalog open: {e}"),
        };
        let src = PathBuf::from(var("MAI_CHILD_SRC"));
        let org = PathBuf::from(var("MAI_CHILD_ORG"));
        let roots = AuthorizedRoots::new(vec![src.clone()], vec![org.clone()]);
        let lock = OperationLock::new();
        let manifest_id = std::env::var("MAI_CHILD_MANIFEST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let ok = match mode.as_str() {
            "apply" => apply_manifest(&pool, &roots, &lock, None, manifest_id, None).is_ok(),
            "rollback" => rollback_manifest(&pool, &roots, &lock, None, manifest_id).is_ok(),
            "queue" => {
                let max_attempts: i32 = var("MAI_CHILD_MAX_ATTEMPTS").parse().unwrap();
                let rt = tokio::runtime::Runtime::new().unwrap();
                rt.block_on(async {
                    let queue = TaskQueueRuntime::start(
                        pool.clone(),
                        roots,
                        lock,
                        None,
                        Arc::new(MockExtractor {
                            title: "t".into(),
                            authors: vec![],
                        }),
                        vec![],
                        TaskQueueConfig {
                            max_attempts,
                            heartbeat_interval: Duration::from_secs(5),
                        },
                    );
                    match queue {
                        Err(_) => std::process::exit(43),
                        Ok(_q) => tokio::time::sleep(Duration::from_secs(8)).await,
                    }
                });
                true
            }
            "claimer" => {
                let go = PathBuf::from(var("MAI_CHILD_GO"));
                let out = PathBuf::from(var("MAI_CHILD_OUT"));
                while !go.exists() {
                    std::thread::sleep(Duration::from_millis(2));
                }
                let store = SqliteTaskStore::new(&pool);
                let mut ids = String::new();
                while let Some(t) = store.claim_next().unwrap() {
                    ids.push_str(&format!("{}\n", t.id));
                    store.complete(t.id, "done", Some("{}")).unwrap();
                }
                fs::write(out, ids).unwrap();
                true
            }
            other => panic!("unknown child mode {other}"),
        };
        std::process::exit(if ok { 0 } else { 3 });
    }

    impl Scenario {
        fn pool(&self) -> Arc<DbPool> {
            let mut g = self.pool_cell.lock().unwrap_or_else(|e| e.into_inner());
            if g.is_none() {
                *g = Some(open_pool(&self.db_path, 2));
            }
            g.clone().unwrap()
        }

        /// The parent gives up the database (it must be the only owner of the pool).
        fn release(&self) {
            let taken = self.pool_cell.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(p) = taken {
                assert_eq!(Arc::strong_count(&p), 1, "the parent still shares its pool");
            }
        }

        /// The parent gives up the database and starts `cmds`, which then compete for it.
        ///
        /// Closing the locked descriptor is not enough: a process created meanwhile by another
        /// test thread holds a copy of the descriptor table (with this `flock`) until its own
        /// `exec` ends, and a child that tried the lock then would get `db_locked`. So, with
        /// process creation stopped ([`SPAWN`]): release, wait on the lock itself until no copy is
        /// left, then start the children before process creation resumes.
        fn handoff(&self, cmds: &mut [&mut Command]) -> Vec<std::process::Child> {
            let _no_spawn = SPAWN.write().unwrap_or_else(|e| e.into_inner());
            self.release();
            let probe = fs::File::open(&self.db_path).unwrap();
            probe.lock().unwrap(); // returns once every copy of the released lock is closed
            drop(probe);
            cmds.iter_mut().map(|c| c.spawn().unwrap()).collect()
        }
    }

    /// Process creation in this test binary: shared while a process is being created, exclusive
    /// during [`Scenario::handoff`] (no new copy of a released lock can appear).
    static SPAWN: std::sync::RwLock<()> = std::sync::RwLock::new(());

    /// Starts a child while the parent keeps its database (or has none to give up).
    fn spawn_guarded(cmd: &mut Command) -> std::process::Child {
        let _spawning = SPAWN.read().unwrap_or_else(|e| e.into_inner());
        cmd.spawn().unwrap()
    }

    fn spawn_child(
        sc: &Scenario,
        mode: &str,
        failpoint: Option<(&str, &str)>,
        exdev: bool,
    ) -> std::process::ExitStatus {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "organizer_failpoint_tests::child_entry",
            "--ignored",
            "--test-threads=1",
        ])
        .env("MAI_CHILD_MODE", mode)
        .env("MAI_CHILD_DB", &sc.db_path)
        .env("MAI_CHILD_SRC", &sc.src_root)
        .env("MAI_CHILD_ORG", &sc.org_root)
        .env("MAI_CHILD_MANIFEST", sc.manifest_id.to_string())
        .env_remove("MAI_TEST_FAILPOINT")
        .env_remove("MAI_TEST_IO_ERROR");
        if let Some((point, action)) = failpoint {
            cmd.env("MAI_TEST_FAILPOINT", point)
                .env("MAI_TEST_FAILPOINT_ACTION", action);
        }
        if exdev {
            cmd.env("MAI_TEST_FORCE_EXDEV", "1");
        }
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        sc.handoff(&mut [&mut cmd]).remove(0).wait().unwrap()
    }

    /// Like `spawn_child` but also arms `MAI_TEST_IO_ERROR=<io_error>` in the child (non-crash
    /// error that triggers the failing path before the crash failpoint).
    fn spawn_child_io(
        sc: &Scenario,
        mode: &str,
        failpoint: (&str, &str),
        io_error: &str,
    ) -> std::process::ExitStatus {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "organizer_failpoint_tests::child_entry",
            "--ignored",
            "--test-threads=1",
        ])
        .env("MAI_CHILD_MODE", mode)
        .env("MAI_CHILD_DB", &sc.db_path)
        .env("MAI_CHILD_SRC", &sc.src_root)
        .env("MAI_CHILD_ORG", &sc.org_root)
        .env("MAI_CHILD_MANIFEST", sc.manifest_id.to_string())
        .env("MAI_TEST_FAILPOINT", failpoint.0)
        .env("MAI_TEST_FAILPOINT_ACTION", failpoint.1)
        .env("MAI_TEST_IO_ERROR", io_error)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
        sc.handoff(&mut [&mut cmd]).remove(0).wait().unwrap()
    }

    fn assert_really_died(status: std::process::ExitStatus, action: &str) {
        match action {
            "abort" => assert_eq!(
                status.signal(),
                Some(libc_sigabrt()),
                "child must die by SIGABRT, got {status:?}"
            ),
            _ => assert_eq!(
                status.code(),
                Some(86),
                "child must _exit(86), got {status:?}"
            ),
        }
    }

    fn libc_sigabrt() -> i32 {
        6
    }

    /// Apply crash rows of the §3.2 table: a real process dies at each point; a fresh process
    /// state (new pool) reconciles and the apply completes with no loss and DB == disk.
    #[test]
    fn real_process_crash_at_each_apply_failpoint_recovers() {
        let rows: &[(&str, bool, bool)] = &[
            // (failpoint, needs EXDEV, with occupant)
            ("organize_after_start_apply", false, true),
            ("organize_after_mark_moving", false, true),
            ("organize_after_displace_fs", false, true),
            ("organize_after_displace_db", false, true),
            ("organize_after_move_before_commit", false, true),
            ("organize_after_move_before_commit", true, true),
            ("organize_after_tmp_path_pre_inode", true, false),
            ("organize_after_exdev_copy_tmp", true, false),
            ("organize_after_exdev_move_dst", true, false),
            ("organize_after_commit_op_done", false, true),
        ];
        for (i, (point, exdev, occupant)) in rows.iter().enumerate() {
            // Alternate abort / _exit to cover both "no Drop" terminations.
            let action = if i % 2 == 0 { "abort" } else { "exit" };
            let sc = scenario(*occupant);
            let status = spawn_child(&sc, "apply", Some((point, action)), *exdev);
            assert_really_died(status, action);

            // New process view of the DB: reopen the file and reconcile.
            let pool2 = sc.pool();
            boot_reconcile(&pool2, &sc.roots, None).unwrap();
            let store = SqliteOrganizeStore::new(&pool2);
            assert_manifest_invariant(&store, sc.manifest_id);
            if manifest_state(&pool2, sc.manifest_id).0 == "applying" {
                apply_manifest(&pool2, &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
            }
            if *point == "organize_after_tmp_path_pre_inode" {
                // Spec 4b: with only the path recorded (no dev/ino) the physical tmp is PRESERVED.
                let tmps: Vec<_> = walk(&sc.org_root)
                    .into_iter()
                    .filter(|p| p.to_string_lossy().contains(".mai.tmp."))
                    .collect();
                assert_eq!(tmps.len(), 1, "unverified tmp must be preserved");
                fs::remove_file(&tmps[0]).unwrap();
            }
            assert_applied_end_state(&sc, &pool2);
            // The whole batch can still be rolled back to the original layout.
            rollback_manifest(&pool2, &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
            assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES, "row {point}");
            if *occupant {
                assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES, "row {point}");
                assert_eq!(
                    file_path(&pool2, sc.occupant_file_id.unwrap()),
                    sc.dst.to_string_lossy()
                );
            }
            assert_manifest_invariant(&store, sc.manifest_id);
        }
    }

    #[test]
    fn real_process_crash_at_each_rollback_failpoint_recovers() {
        for (i, point) in [
            "organize_rollback_after_move_src",
            "organize_rollback_after_restore_keep",
            "organize_before_commit_reverted",
        ]
        .iter()
        .enumerate()
        {
            let action = if i % 2 == 0 { "abort" } else { "exit" };
            let sc = scenario(true);
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
            let status = spawn_child(&sc, "rollback", Some((point, action)), false);
            assert_really_died(status, action);

            let pool2 = sc.pool();
            boot_reconcile(&pool2, &sc.roots, None).unwrap();
            let store = SqliteOrganizeStore::new(&pool2);
            assert_eq!(
                manifest_state(&pool2, sc.manifest_id),
                ("rolled_back".into(), vec!["reverted".into()]),
                "row {point}"
            );
            assert_manifest_invariant(&store, sc.manifest_id);
            assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES, "row {point}");
            assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES, "row {point}");
            assert!(!sc.keep.exists(), "row {point}");
            assert_eq!(
                file_path(&pool2, sc.occupant_file_id.unwrap()),
                sc.dst.to_string_lossy()
            );
            assert_eq!(file_path(&pool2, sc.book_file_id), sc.src.to_string_lossy());
        }
    }

    // ------------------------------- O6: TaskQueue with real processes -----------------------------

    fn queue_child(
        sc: &Scenario,
        max_attempts: i32,
        failpoint: Option<&str>,
    ) -> std::process::ExitStatus {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "organizer_failpoint_tests::child_entry",
            "--ignored",
            "--test-threads=1",
        ])
        .env("MAI_CHILD_MODE", "queue")
        .env("MAI_CHILD_DB", &sc.db_path)
        .env("MAI_CHILD_SRC", &sc.src_root)
        .env("MAI_CHILD_ORG", &sc.org_root)
        .env("MAI_CHILD_MAX_ATTEMPTS", max_attempts.to_string())
        .env_remove("MAI_TEST_FAILPOINT");
        if let Some(p) = failpoint {
            cmd.env("MAI_TEST_FAILPOINT", p)
                .env("MAI_TEST_FAILPOINT_ACTION", "abort");
        }
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        sc.handoff(&mut [&mut cmd]).remove(0).wait().unwrap()
    }

    #[test]
    fn real_process_death_during_task_requeues_then_bounds_attempts() {
        let sc = scenario(false);
        let task = SqliteTaskStore::new(&sc.pool())
            .enqueue(TASK_KIND_IMPORT_SCAN, Some(r#"{"paths":[]}"#))
            .unwrap();

        // Process 1 claims the task (really `running` in the DB) and dies inside the execution.
        assert_really_died(queue_child(&sc, 2, Some("queue_task_running")), "abort");
        let t = SqliteTaskStore::new(&sc.pool()).get_task(task.id).unwrap().unwrap();
        assert_eq!(
            (t.status.as_str(), t.attempts),
            ("running", 0),
            "no manual bump: died while running"
        );

        // Process 2 (restart): boot_recover requeues (attempts 1 < 2), claims, and dies again.
        assert_really_died(queue_child(&sc, 2, Some("queue_task_running")), "abort");
        let t = SqliteTaskStore::new(&sc.pool()).get_task(task.id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.attempts), ("running", 1));

        // Process 3: attempts (1) < 2 => requeued once more (attempts 2), dies once more.
        assert_really_died(queue_child(&sc, 2, Some("queue_task_running")), "abort");
        let t = SqliteTaskStore::new(&sc.pool()).get_task(task.id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.attempts), ("running", 2));

        // Next restart: attempts >= max => failed, never run again (BoundedAttempts).
        let status = queue_child(&sc, 2, None);
        assert_eq!(status.code(), Some(0));
        let t = SqliteTaskStore::new(&sc.pool()).get_task(task.id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.attempts), ("failed", 2));
        assert_eq!(
            t.result_json.as_deref(),
            Some("{\"error\":\"max_attempts_exceeded\"}")
        );
    }

    #[test]
    fn real_process_death_during_task_then_restart_completes_it() {
        let sc = scenario(false);
        let task = SqliteTaskStore::new(&sc.pool())
            .enqueue(TASK_KIND_IMPORT_SCAN, Some(r#"{"paths":[]}"#))
            .unwrap();
        assert_really_died(queue_child(&sc, 3, Some("queue_task_running")), "abort");
        assert_eq!(SqliteTaskStore::new(&sc.pool()).get_task(task.id).unwrap().unwrap().status, "running");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let _q = TaskQueueRuntime::start(
                sc.pool(),
                sc.roots.clone(),
                OperationLock::new(),
                None,
                Arc::new(MockExtractor {
                    title: "t".into(),
                    authors: vec![],
                }),
                vec![],
                TaskQueueConfig {
                    max_attempts: 3,
                    heartbeat_interval: Duration::from_secs(5),
                },
            )
            .unwrap();
            for _ in 0..100 {
                if SqliteTaskStore::new(&sc.pool()).get_task(task.id).unwrap().unwrap().status == "done" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
        let t = SqliteTaskStore::new(&sc.pool()).get_task(task.id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.attempts), ("done", 1));
    }

    #[test]
    fn two_processes_contend_for_the_queue_with_atomic_claim_and_flock() {
        let sc = scenario(false);
        const N: usize = 60;
        let mut all: Vec<i64> = (0..N)
            .map(|_| {
                SqliteTaskStore::new(&sc.pool())
                    .enqueue(TASK_KIND_IMPORT_SCAN, Some(r#"{"paths":[]}"#))
                    .unwrap()
                    .id
            })
            .collect();
        all.sort();
        let go = sc.src_root.join("go");
        let outs: Vec<PathBuf> = (0..2)
            .map(|i| sc.src_root.join(format!("claims{i}.txt")))
            .collect();
        let mut cmds: Vec<Command> = outs
            .iter()
            .map(|out| {
                let mut c = Command::new(std::env::current_exe().unwrap());
                c.args([
                    "--exact",
                    "organizer_failpoint_tests::child_entry",
                    "--ignored",
                    "--test-threads=1",
                ])
                .env("MAI_CHILD_MODE", "claimer")
                .env("MAI_CHILD_DB", &sc.db_path)
                .env("MAI_CHILD_SRC", &sc.src_root)
                .env("MAI_CHILD_ORG", &sc.org_root)
                .env("MAI_CHILD_GO", &go)
                .env("MAI_CHILD_OUT", out)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
                c
            })
            .collect();
        // the parent gives up the database before the children race for it
        let mut children = sc.handoff(&mut cmds.iter_mut().collect::<Vec<_>>());
        std::thread::sleep(Duration::from_millis(500)); // both children are polling for `go`
        fs::write(&go, b"").unwrap();
        // A0: only ONE process can own the database (catalog lock on the file): one claimer
        // gets it, the other is refused (`db_locked`, 42) before claiming anything.
        let mut codes: Vec<Option<i32>> = children.iter_mut().map(|c| c.wait().unwrap().code()).collect();
        codes.sort();
        assert_eq!(codes, vec![Some(0), Some(42)], "exactly one owner of the database");
        let mut claimed: Vec<i64> = outs
            .iter()
            .filter(|o| o.exists())
            .flat_map(|o| {
                fs::read_to_string(o)
                    .unwrap()
                    .lines()
                    .map(|l| l.parse::<i64>().unwrap())
                    .collect::<Vec<_>>()
            })
            .collect();
        claimed.sort();
        assert_eq!(
            claimed, all,
            "every task claimed exactly once across both processes (NoDoubleClaim)"
        );
        assert_eq!(SqliteTaskStore::new(&sc.pool()).counts().unwrap(), (0, 0));

        // The catalog lock excludes a second queue runtime in another process (NUC-2).
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let _owner = TaskQueueRuntime::start(
                sc.pool(),
                sc.roots.clone(),
                OperationLock::new(),
                None,
                Arc::new(MockExtractor {
                    title: "t".into(),
                    authors: vec![],
                }),
                vec![],
                TaskQueueConfig {
                    max_attempts: 3,
                    heartbeat_interval: Duration::from_secs(5),
                },
            )
            .unwrap();
            let status = tokio::task::spawn_blocking({
                let (db, src, org) = (sc.db_path.clone(), sc.src_root.clone(), sc.org_root.clone());
                move || {
                    spawn_guarded(
                        Command::new(std::env::current_exe().unwrap())
                            .args([
                                "--exact",
                                "organizer_failpoint_tests::child_entry",
                                "--ignored",
                                "--test-threads=1",
                            ])
                            .env("MAI_CHILD_MODE", "queue")
                            .env("MAI_CHILD_DB", db)
                            .env("MAI_CHILD_SRC", src)
                            .env("MAI_CHILD_ORG", org)
                            .env("MAI_CHILD_MAX_ATTEMPTS", "3")
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null()),
                    )
                    .wait()
                    .unwrap()
                }
            })
            .await
            .unwrap();
            assert_eq!(
                status.code(),
                Some(42),
                "second process must be refused by the catalog lock (db_locked)"
            );
        });
    }

    // ------------------------------- N4 / N5 (3rd review) ----------------------------------------

    struct Two {
        sc: Scenario,
        src2: PathBuf,
    }

    /// Two books in one manifest (no occupants): `sc` describes the first, `src2` the second.
    fn scenario_two() -> Two {
        scenario_two_with(false).0
    }

    /// With `occupant`, the SECOND book's dst holds a catalogued occupant; returns
    /// `(two, dst2, keep2, occupant_file_id)`.
    fn scenario_two_with(occupant: bool) -> (Two, PathBuf, PathBuf, Option<i64>) {
        let (tmp, pool) = setup_db();
        let src_root = make_trusted_subdir(tmp.path(), "src");
        let org_root = make_trusted_subdir(tmp.path(), "org");
        let roots = AuthorizedRoots::new(vec![src_root.clone()], vec![org_root.clone()]);
        let op_lock = OperationLock::new();
        let src = src_root.join("book.epub");
        let src2 = src_root.join("book2.epub");
        let s1 = seed_ingested_book(
            &pool,
            &roots,
            &op_lock,
            &src,
            NEW_BYTES,
            "Foundation",
            "Isaac Asimov",
        );
        let _s2 = seed_ingested_book(
            &pool,
            &roots,
            &op_lock,
            &src2,
            b"second-book",
            "Dune",
            "Frank Herbert",
        );
        let (manifest, ops, _) =
            preview_manifest(&pool, &roots, &org_root, Some("{author}/{title}"), None).unwrap();
        assert_eq!(ops.len(), 2);
        let first = ops
            .iter()
            .find(|o| o.src_path == src.to_string_lossy())
            .unwrap();
        let second = ops
            .iter()
            .find(|o| o.src_path == src2.to_string_lossy())
            .unwrap();
        let dst = PathBuf::from(&first.dst_path);
        let keep = PathBuf::from(format!("{}.mai.keep.{}", dst.display(), first.id));
        let dst2 = PathBuf::from(&second.dst_path);
        let keep2 = PathBuf::from(format!("{}.mai.keep.{}", dst2.display(), second.id));
        let mut occ2 = None;
        if occupant {
            fs::create_dir_all(dst2.parent().unwrap()).unwrap();
            fs::set_permissions(dst2.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
            let occ_roots = AuthorizedRoots::new(
                vec![src_root.clone(), org_root.clone()],
                vec![org_root.clone()],
            );
            occ2 = Some(
                seed_ingested_book(
                    &pool, &occ_roots, &op_lock, &dst2, OCC_BYTES, "Old", "Someone",
                )
                .file_id,
            );
        }
        (
            Two {
                src2,
                sc: Scenario {
                    db_path: tmp.path().join("test.db"),
                    _tmp: tmp,
                    pool_cell: std::sync::Mutex::new(Some(pool)),
                    src_root,
                    org_root,
                    roots,
                    op_lock,
                    manifest_id: manifest.id,
                    src,
                    dst,
                    keep,
                    occupant_file_id: None,
                    book_file_id: s1.file_id,
                },
            },
            dst2,
            keep2,
            occ2,
        )
    }

    fn op_statuses(pool: &DbPool, id: i64) -> Vec<String> {
        let mut v = manifest_state(pool, id).1;
        v.sort();
        v
    }

    /// Two ops, one `failed` by the apply and one `done`: a rollback of the `failed` manifest
    /// reverts the `done` op and closes `rolled_back` (FinishRollback; Python service.py:224).
    fn failed_apply_with_one_done(t: &Two) {
        use mai_runtime::failpoints::set_thread_io_error;
        let sc = &t.sc;
        let summary = {
            let _fp = set_thread_io_error(Some("organize_after_mark_moving"));
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap()
        };
        assert_eq!((summary.done, summary.failed), (1, 1));
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "failed");
        assert_eq!(
            op_statuses(&sc.pool(), sc.manifest_id),
            vec!["done", "failed"]
        );
    }

    #[test]
    fn n4_rollback_of_failed_manifest_closes_rolled_back_and_apply_is_refused() {
        let t = scenario_two();
        let sc = &t.sc;
        failed_apply_with_one_done(&t);
        let summary =
            rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
        assert_eq!((summary.reverted, summary.failed), (1, 0));
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "rolled_back");
        assert_eq!(
            op_statuses(&sc.pool(), sc.manifest_id),
            vec!["failed", "reverted"]
        );
        assert_manifest_invariant(&SqliteOrganizeStore::new(&sc.pool()), sc.manifest_id);
        // A later apply must not close `applied` over `reverted` ops.
        assert!(matches!(
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None),
            Err(RuntimeError::InvalidInput)
        ));
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "rolled_back");
    }

    #[test]
    fn n4_boot_path_settles_rolled_back_and_partial_rollback_failure_blocks_apply() {
        use mai_runtime::failpoints::set_thread_io_error;
        // Boot path: real crash right before commit_op_reverted on a manifest with a failed op.
        let t = scenario_two();
        let sc = &t.sc;
        failed_apply_with_one_done(&t);
        assert_really_died(
            spawn_child(
                sc,
                "rollback",
                Some(("organize_before_commit_reverted", "abort")),
                false,
            ),
            "abort",
        );
        let pool2 = sc.pool();
        boot_reconcile(&pool2, &sc.roots, None).unwrap();
        assert_eq!(manifest_state(&pool2, sc.manifest_id).0, "rolled_back");
        assert_eq!(
            op_statuses(&pool2, sc.manifest_id),
            vec!["failed", "reverted"]
        );
        assert_manifest_invariant(&SqliteOrganizeStore::new(&pool2), sc.manifest_id);

        // Rollback that fails on ONE of two done ops: manifest `failed` (rollback failure) with a
        // `reverted` op: apply is refused, a new rollback finishes the job.
        let t = scenario_two();
        let sc = &t.sc;
        apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        let summary = {
            let _fp = set_thread_io_error(Some("organize_rollback_after_mark_rolling_back"));
            rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap()
        };
        assert_eq!((summary.reverted, summary.failed), (1, 1));
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "failed");
        assert_eq!(
            op_statuses(&sc.pool(), sc.manifest_id),
            vec!["failed", "reverted"]
        );
        assert!(matches!(
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None),
            Err(RuntimeError::InvalidInput)
        ));
        let retry =
            rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
        assert_eq!((retry.reverted, retry.failed), (1, 0));
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "rolled_back");
        assert_eq!(
            op_statuses(&sc.pool(), sc.manifest_id),
            vec!["reverted", "reverted"]
        );
        assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);
        assert!(t.src2.exists());
    }

    /// N5 (i): rollback fails with the book still at dst and the occupant in `.mai.keep`;
    /// `apply` must not select that op nor clear its links; a new rollback restores the occupant.
    #[test]
    fn n5_apply_does_not_select_rollback_failed_op_and_rollback_restores_occupant() {
        use mai_runtime::failpoints::set_thread_io_error;
        let sc = scenario(true);
        apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        {
            let _fp = set_thread_io_error(Some("organize_rollback_after_mark_rolling_back"));
            rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
        }
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "failed");
        let summary =
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        assert_eq!((summary.done, summary.failed), (0, 0), "op not selected");
        let (m, ops) = SqliteOrganizeStore::new(&sc.pool()).get_manifest(sc.manifest_id).unwrap().unwrap();
        assert_eq!(
            (m.status.as_str(), ops[0].status.as_str()),
            ("failed", "failed")
        );
        assert!(ops[0].error.as_deref().unwrap().starts_with("rollback_"));
        assert_eq!(ops[0].displaced_file_id, sc.occupant_file_id, "links kept");
        assert_eq!(fs::read(&sc.keep).unwrap(), OCC_BYTES);
        let retry =
            rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
        assert_eq!((retry.reverted, retry.failed), (1, 0));
        assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES);
        assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);
        assert!(!sc.keep.exists());
        assert_eq!(
            file_path(&sc.pool(), sc.occupant_file_id.unwrap()),
            sc.dst.to_string_lossy()
        );
    }

    /// N5 (ii): apply fails midway with the occupant already displaced; the retry fails early
    /// (untrusted dst dir). The safe-failure path must keep the links; the next retry completes.
    #[test]
    fn n5_early_failure_with_displaced_occupant_keeps_links() {
        let sc = scenario(true);
        // The give-back (N6) also fails: occupant stays in `.keep` with its links kept.
        let summary = apply_with_io_error(
            &sc,
            "organize_after_displace_db,organize_restore_displaced_before_rename",
            false,
        );
        assert_eq!(summary.failed, 1);
        let parent = sc.dst.parent().unwrap().to_path_buf();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o777)).unwrap();
        let early =
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!((early.done, early.failed), (0, 1), "must fail early");
        let (_, ops) = SqliteOrganizeStore::new(&sc.pool()).get_manifest(sc.manifest_id).unwrap().unwrap();
        assert_eq!(ops[0].status, "failed");
        assert_eq!(
            ops[0].displaced_file_id, sc.occupant_file_id,
            "links preserved"
        );
        assert_eq!(
            ops[0].displaced_keep_path.as_deref(),
            Some(sc.keep.to_string_lossy().as_ref())
        );
        let retry =
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        assert_eq!((retry.done, retry.failed), (1, 0));
        assert_applied_end_state(&sc, &sc.pool());
        rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
        assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES);
        assert_eq!(
            file_path(&sc.pool(), sc.occupant_file_id.unwrap()),
            sc.dst.to_string_lossy()
        );
    }

    // ------------------------------- N6 (4th review) ---------------------------------------------

    /// N6: A `done`, B fails (non-crash I/O error) after displacing its occupant. The in-place
    /// reconciliation gives B's occupant back to dst, so the rollback ends `rolled_back` with the
    /// original layout and NO `.mai.keep` left.
    #[test]
    fn n6_two_ops_failed_op_occupant_is_back_in_dst_and_rollback_leaves_no_keep() {
        let point = "organize_after_displace_db";
        {
            let (t, dst2, keep2, occ2) = scenario_two_with(true);
            let sc = &t.sc;
            let summary = {
                let _exdev = set_force_exdev(false);
                let _fp = mai_runtime::failpoints::set_thread_io_error(Some(point));
                apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None)
                    .unwrap()
            };
            assert_eq!((summary.done, summary.failed), (1, 1), "{point}");
            // Right after the failure: exact FailOpSafe (occupant in dst, links cleared).
            assert_eq!(fs::read(&dst2).unwrap(), OCC_BYTES, "{point}");
            assert!(!keep2.exists(), "{point}");
            assert_eq!(file_path(&sc.pool(), occ2.unwrap()), dst2.to_string_lossy());
            let (_, ops) = SqliteOrganizeStore::new(&sc.pool()).get_manifest(sc.manifest_id).unwrap().unwrap();
            let failed = ops.iter().find(|o| o.status == "failed").unwrap();
            assert!(failed.displaced_keep_path.is_none() && failed.displaced_file_id.is_none());
            no_tmp_leftovers(&sc.org_root);

            let rb =
                rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
            assert_eq!((rb.reverted, rb.failed), (1, 0), "{point}");
            assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "rolled_back");
            assert_eq!(fs::read(&dst2).unwrap(), OCC_BYTES);
            assert_eq!(file_path(&sc.pool(), occ2.unwrap()), dst2.to_string_lossy());
            let leftovers: Vec<_> = walk(&sc.org_root)
                .into_iter()
                .filter(|p| p.to_string_lossy().contains(".mai.keep."))
                .collect();
            assert!(leftovers.is_empty(), "{point}: {leftovers:?}");
        }
    }

    /// N6 (2): same on the EXDEV path (tmp created after the displace, then the error).
    #[test]
    fn n6_exdev_path_occupant_is_back_in_dst_without_tmp_or_keep() {
        let sc = scenario(true);
        let summary = {
            let _exdev = set_force_exdev(true);
            let _fp =
                mai_runtime::failpoints::set_thread_io_error(Some("organize_after_exdev_copy_tmp"));
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap()
        };
        assert_eq!((summary.done, summary.failed), (0, 1));
        assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES);
        assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);
        assert!(!sc.keep.exists());
        assert_eq!(
            file_path(&sc.pool(), sc.occupant_file_id.unwrap()),
            sc.dst.to_string_lossy()
        );
        no_tmp_leftovers(&sc.org_root);
        let (_, ops) = SqliteOrganizeStore::new(&sc.pool()).get_manifest(sc.manifest_id).unwrap().unwrap();
        assert!(ops[0].displaced_keep_path.is_none() && ops[0].displaced_file_id.is_none());
        assert_manifest_invariant(&SqliteOrganizeStore::new(&sc.pool()), sc.manifest_id);
    }

    /// N6 (3): the give-back itself fails: the occupant stays in `.keep` with its links kept; the
    /// rollback restores it as a safety net and NEVER closes `rolled_back` with it in `.keep`.
    #[test]
    fn n6_restore_failure_keeps_links_and_rollback_never_closes_with_occupant_in_keep() {
        use mai_runtime::failpoints::set_thread_io_error;
        let (t, dst2, keep2, occ2) = scenario_two_with(true);
        let sc = &t.sc;
        let summary = {
            let _fp = set_thread_io_error(Some(
                "organize_after_displace_db,organize_restore_displaced_before_rename",
            ));
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap()
        };
        assert_eq!((summary.done, summary.failed), (1, 1));
        let (_, ops) = SqliteOrganizeStore::new(&sc.pool()).get_manifest(sc.manifest_id).unwrap().unwrap();
        let failed = ops.iter().find(|o| o.status == "failed").unwrap();
        assert_eq!(failed.displaced_file_id, occ2, "links kept");
        assert_eq!(fs::read(&keep2).unwrap(), OCC_BYTES);
        assert!(!dst2.exists());

        // Rollback whose safety-net restore ALSO fails: not `rolled_back`, links and keep intact.
        let rb = {
            let _fp = set_thread_io_error(Some("organize_restore_displaced_before_rename"));
            rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap()
        };
        assert_eq!((rb.reverted, rb.failed), (1, 1));
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "failed");
        assert_eq!(fs::read(&keep2).unwrap(), OCC_BYTES);
        assert_manifest_invariant(&SqliteOrganizeStore::new(&sc.pool()), sc.manifest_id);

        // Next rollback: the safety net gives the occupant back and the manifest closes.
        let rb = rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
        assert_eq!(rb.failed, 0);
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "rolled_back");
        assert_eq!(fs::read(&dst2).unwrap(), OCC_BYTES);
        assert!(!keep2.exists());
        assert_eq!(file_path(&sc.pool(), occ2.unwrap()), dst2.to_string_lossy());
    }

    // ------------------------------- N7 / N8 (5th review) ----------------------------------------

    fn rollback_failed_b(t: &Two, occ2: Option<i64>, keep2: &Path) {
        use mai_runtime::failpoints::set_thread_io_error;
        let sc = &t.sc;
        let summary = {
            let _fp = set_thread_io_error(Some(
                "organize_after_displace_db,organize_restore_displaced_before_rename",
            ));
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap()
        };
        assert_eq!((summary.done, summary.failed), (1, 1));
        assert_eq!(fs::read(keep2).unwrap(), OCC_BYTES);
        let (_, ops) = SqliteOrganizeStore::new(&sc.pool())
            .get_manifest(sc.manifest_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            ops.iter()
                .find(|o| o.status == "failed")
                .unwrap()
                .displaced_file_id,
            occ2
        );
    }

    fn assert_rolled_back_consistent(
        sc: &Scenario,
        pool: &DbPool,
        dst2: &Path,
        keep2: &Path,
        occ2: i64,
    ) {
        assert_eq!(manifest_state(pool, sc.manifest_id).0, "rolled_back");
        assert_eq!(fs::read(dst2).unwrap(), OCC_BYTES);
        assert!(!keep2.exists());
        // DB == disk: never a terminal manifest with an orphan `file.path`.
        assert_eq!(file_path(pool, occ2), dst2.to_string_lossy());
        let (_, ops) = SqliteOrganizeStore::new(pool)
            .get_manifest(sc.manifest_id)
            .unwrap()
            .unwrap();
        assert!(
            ops.iter().all(|o| o.displaced_keep_path.is_none()
                || o.status == "reverted"
                || o.status == "done"),
            "{ops:?}"
        );
        assert!(!ops.iter().any(|o| o
            .error
            .as_deref()
            .is_some_and(|e| e.starts_with("rollback_"))));
        assert_manifest_invariant(&SqliteOrganizeStore::new(pool), sc.manifest_id);
    }

    /// N7 (1): crash between the `.keep` rename and the catalogue update INSIDE the apply's
    /// in-place reconciliation: the next apply repairs it through the retained links.
    #[test]
    fn n7_apply_crash_between_rename_and_db_next_apply_repairs() {
        let sc = scenario(true);
        let status = spawn_child_io(
            &sc,
            "apply",
            ("organize_restore_after_rename_before_db", "abort"),
            "organize_after_displace_db",
        );
        assert_really_died(status, "abort");
        let pool2 = sc.pool();
        // The window: occupant already in dst, catalogue still points at `.keep`.
        assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES);
        assert_eq!(
            file_path(&pool2, sc.occupant_file_id.unwrap()),
            sc.keep.to_string_lossy()
        );
        boot_reconcile(&pool2, &sc.roots, None).unwrap();
        assert_eq!(manifest_state(&pool2, sc.manifest_id).0, "applying");
        apply_manifest(&pool2, &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        assert_applied_end_state(&sc, &pool2);
        rollback_manifest(&pool2, &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
        assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES);
        assert_eq!(
            file_path(&pool2, sc.occupant_file_id.unwrap()),
            sc.dst.to_string_lossy()
        );
    }

    /// N7 (2) and (3): real crashes inside the rollback safety net's give-back. Both a boot
    /// reconcile and the start of a new rollback repair the catalogue; the manifest never ends
    /// terminal with an orphan `file.path`.
    #[test]
    fn n7_rollback_crash_windows_are_repaired_by_boot_or_next_rollback() {
        for (point, via_boot) in [
            ("organize_restore_after_rename_before_db", true),
            ("organize_restore_after_rename_before_db", false),
            ("organize_restore_after_db", true),
            ("organize_restore_after_db", false),
        ] {
            let (t, dst2, keep2, occ2) = scenario_two_with(true);
            let sc = &t.sc;
            let occ2 = occ2.unwrap();
            rollback_failed_b(&t, Some(occ2), &keep2);
            if point == "organize_restore_after_db" {
                // B already carries `rollback_restore_displaced_failed` (N7 (3) precondition).
                use mai_runtime::failpoints::set_thread_io_error;
                let _fp = set_thread_io_error(Some("organize_restore_displaced_before_rename"));
                rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
            }
            assert_really_died(
                spawn_child(sc, "rollback", Some((point, "abort")), false),
                "abort",
            );
            let pool2 = sc.pool();
            assert_eq!(fs::read(&dst2).unwrap(), OCC_BYTES, "{point}");
            assert!(!keep2.exists());
            if via_boot {
                boot_reconcile(&pool2, &sc.roots, None).unwrap();
                // Boot alone already made DB == disk (manifest may still be resumable).
                assert_eq!(
                    file_path(&pool2, occ2),
                    dst2.to_string_lossy(),
                    "{point} boot"
                );
                if manifest_state(&pool2, sc.manifest_id).0 == "rolling_back" {
                    rollback_manifest(&pool2, &sc.roots, &sc.op_lock, None, sc.manifest_id)
                        .unwrap();
                }
            } else {
                // No boot: the start of the next rollback runs the DB-only reconciliation.
                let st = manifest_state(&pool2, sc.manifest_id).0;
                if st == "rolling_back" || st == "failed" {
                    rollback_manifest(&pool2, &sc.roots, &sc.op_lock, None, sc.manifest_id)
                        .unwrap();
                }
            }
            assert_rolled_back_consistent(sc, &pool2, &dst2, &keep2, occ2);
        }
    }

    /// N8: the give-back is refused (nothing moved, links kept) for a divergent SHA, a NULL SHA
    /// and a swapped inode, in the safety net (restore_displaced_to_dst).
    #[test]
    fn n8_restore_refuses_divergent_sha_null_sha_and_swapped_inode() {
        use mai_runtime::failpoints::set_thread_hook;
        for case in ["sha", "null_sha", "inode"] {
            let (t, dst2, keep2, occ2) = scenario_two_with(true);
            let sc = &t.sc;
            let occ2 = occ2.unwrap();
            rollback_failed_b(&t, Some(occ2), &keep2);
            let mut expect_bytes: &[u8] = OCC_BYTES;
            match case {
                "sha" => {
                    fs::write(&keep2, b"tampered").unwrap();
                    expect_bytes = b"tampered";
                }
                "null_sha" => {
                    sc.pool()
                        .write_immediate(|conn| {
                            conn.execute("UPDATE file SET sha256 = NULL WHERE id = ?1", [occ2])
                                .unwrap();
                            Ok(())
                        })
                        .unwrap();
                }
                _ => {}
            }
            let k = keep2.clone();
            let _hook = (case == "inode").then(|| {
                set_thread_hook("organize_keep_before_rename", move || {
                    // Same bytes, NEW inode: only the identity check can notice.
                    fs::remove_file(&k).unwrap();
                    fs::write(&k, OCC_BYTES).unwrap();
                })
            });
            let rb =
                rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
            assert_eq!(rb.failed, 1, "{case}");
            assert_eq!(
                manifest_state(&sc.pool(), sc.manifest_id).0,
                "failed",
                "{case}"
            );
            assert!(!dst2.exists(), "{case}: nothing may be moved");
            assert_eq!(fs::read(&keep2).unwrap(), expect_bytes, "{case}");
            assert_eq!(file_path(&sc.pool(), occ2), keep2.to_string_lossy(), "{case}");
            let (_, ops) = SqliteOrganizeStore::new(&sc.pool())
                .get_manifest(sc.manifest_id)
                .unwrap()
                .unwrap();
            let b = ops.iter().find(|o| o.status == "failed").unwrap();
            assert_eq!(b.displaced_file_id, Some(occ2), "{case}: links kept");
        }
    }

    /// N8: the other two returns (RestoreDisplacedFromKeep in rollback_moving_steps and the
    /// rolling_back reconciliation) pin the identity as well: a tampered `.keep` moves nothing,
    /// the links stay and the op stays `rolling_back`.
    #[test]
    fn n8_rollback_paths_refuse_tampered_keep() {
        use mai_runtime::failpoints::set_thread_hook;
        // (1) rollback_moving_steps: tampering between the hash and the rename.
        let sc = scenario(true);
        apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        let k = sc.keep.clone();
        let summary = {
            let _hook = set_thread_hook("organize_keep_before_rename", move || {
                fs::remove_file(&k).unwrap();
                fs::write(&k, b"tampered-other").unwrap();
            });
            rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap()
        };
        // N11: the pinned move aborts, the in-place reconciliation re-verifies the hash and is
        // blocked too: the op stays `rolling_back` (resumable) and the call returns Ok.
        assert_eq!((summary.reverted, summary.failed), (0, 1));
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "rolling_back");
        let (_, ops) = SqliteOrganizeStore::new(&sc.pool()).get_manifest(sc.manifest_id).unwrap().unwrap();
        assert_eq!(ops[0].status, "rolling_back");
        assert_eq!(ops[0].displaced_file_id, sc.occupant_file_id, "links kept");
        assert!(!sc.dst.exists(), "nothing moved into dst");
        assert_eq!(fs::read(&sc.keep).unwrap(), b"tampered-other");
        assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);

        // (2) reconcile_rolling_back_op (boot): crash after the book returned, then tamper.
        let sc = scenario(true);
        apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        assert_really_died(
            spawn_child(
                &sc,
                "rollback",
                Some(("organize_rollback_after_move_src", "abort")),
                false,
            ),
            "abort",
        );
        fs::write(&sc.keep, b"tampered-boot").unwrap();
        let pool2 = sc.pool();
        // N11: a tampered `.keep` blocks ONLY that op; the boot itself returns Ok.
        boot_reconcile(&pool2, &sc.roots, None).expect("boot must survive one bad op");
        assert_eq!(manifest_state(&pool2, sc.manifest_id).0, "rolling_back");
        let (_, ops) = SqliteOrganizeStore::new(&pool2)
            .get_manifest(sc.manifest_id)
            .unwrap()
            .unwrap();
        assert_eq!(ops[0].status, "rolling_back");
        assert_eq!(ops[0].displaced_file_id, sc.occupant_file_id);
        assert!(!sc.dst.exists());
        assert_eq!(fs::read(&sc.keep).unwrap(), b"tampered-boot");
    }

    /// N7 (iii): a pending link that cannot be reconciled (keep gone and dst empty: outside the
    /// model) keeps the manifest `failed`; `rolled_back` is never written with an open link.
    #[test]
    fn n7_rollback_does_not_close_while_a_link_is_unreconciled() {
        let (t, dst2, keep2, occ2) = scenario_two_with(true);
        let sc = &t.sc;
        rollback_failed_b(&t, occ2, &keep2);
        fs::remove_file(&keep2).unwrap(); // occupant vanished externally
        rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "failed");
        assert!(!dst2.exists());
        let (_, ops) = SqliteOrganizeStore::new(&sc.pool())
            .get_manifest(sc.manifest_id)
            .unwrap()
            .unwrap();
        assert!(ops
            .iter()
            .any(|o| o.status == "failed" && o.displaced_keep_path.is_some()));
    }

    // ------------------------------- N9 / N10 / N11 (6th review) ---------------------------------

    /// One book with an UNCATALOGUED occupant at dst (plain file, no `file` row).
    fn scenario_uncat() -> Scenario {
        let sc = scenario(false);
        fs::create_dir_all(sc.dst.parent().unwrap()).unwrap();
        fs::set_permissions(sc.dst.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(&sc.dst, OCC_BYTES).unwrap();
        sc
    }

    fn no_links(pool: &DbPool, manifest_id: i64) -> bool {
        let (_, ops) = SqliteOrganizeStore::new(pool)
            .get_manifest(manifest_id)
            .unwrap()
            .unwrap();
        ops.iter().all(|o| o.displaced_keep_path.is_none())
    }

    /// Uncatalogued occupant already in `.mai.keep`, the op `failed` WITH the link (the give-back
    /// failed once): the extension state from which the rollback safety net starts.
    fn uncat_failed_with_link() -> Scenario {
        use mai_runtime::failpoints::set_thread_io_error;
        let sc = scenario_uncat();
        let summary = {
            let _fp = set_thread_io_error(Some(
                "organize_after_displace_fs,organize_restore_displaced_before_rename",
            ));
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap()
        };
        assert_eq!(summary.failed, 1);
        assert_eq!(fs::read(&sc.keep).unwrap(), OCC_BYTES);
        assert!(!sc.dst.exists());
        let (_, ops) = SqliteOrganizeStore::new(&sc.pool())
            .get_manifest(sc.manifest_id)
            .unwrap()
            .unwrap();
        assert_eq!(ops[0].displaced_file_id, None, "uncatalogued");
        assert!(ops[0].displaced_keep_path.is_some());
        sc
    }

    /// N9: UNCATALOGUED occupant, both crash windows of the rollback safety net: `.keep` gone,
    /// occupant back in dst, op still `failed` with the link => the DB-only step clears it (boot
    /// and start of the next rollback); the manifest closes `rolled_back`, never `failed` forever.
    #[test]
    fn n9_uncatalogued_occupant_net_crash_windows_are_reconciled() {
        for (point, via_boot) in [
            ("organize_restore_after_rename_before_db", true),
            ("organize_restore_after_rename_before_db", false),
            ("organize_restore_after_db", true),
            ("organize_restore_after_db", false),
        ] {
            let sc = uncat_failed_with_link();
            assert_really_died(
                spawn_child(&sc, "rollback", Some((point, "abort")), false),
                "abort",
            );
            let pool2 = sc.pool();
            assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES, "{point}");
            assert!(!sc.keep.exists());
            if via_boot {
                boot_reconcile(&pool2, &sc.roots, None).unwrap();
                assert!(
                    no_links(&pool2, sc.manifest_id),
                    "{point}: boot clears the link"
                );
            }
            let st = manifest_state(&pool2, sc.manifest_id).0;
            if st == "rolling_back" || st == "failed" {
                rollback_manifest(&pool2, &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
            }
            assert_eq!(
                manifest_state(&pool2, sc.manifest_id).0,
                "rolled_back",
                "{point}"
            );
            assert!(no_links(&pool2, sc.manifest_id));
            assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES);
            assert_manifest_invariant(&SqliteOrganizeStore::new(&pool2), sc.manifest_id);
        }
        // Both absent (occupant vanished): the link is kept (rule iii), manifest not rolled_back.
        let sc = uncat_failed_with_link();
        fs::remove_file(&sc.keep).unwrap();
        rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap();
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "failed");
        assert!(!no_links(&sc.pool(), sc.manifest_id));
    }

    /// N10 (a): UNCATALOGUED occupant, real crash after the book returned to src, then boot: the
    /// `.keep` must be given back BEFORE `commit_op_reverted` clears the links.
    #[test]
    fn n10_uncatalogued_occupant_crash_after_move_src_boot_restores_keep() {
        let sc = scenario_uncat();
        apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        assert_eq!(fs::read(&sc.keep).unwrap(), OCC_BYTES);
        assert_really_died(
            spawn_child(
                &sc,
                "rollback",
                Some(("organize_rollback_after_move_src", "abort")),
                false,
            ),
            "abort",
        );
        let pool2 = sc.pool();
        boot_reconcile(&pool2, &sc.roots, None).unwrap();
        assert_eq!(
            manifest_state(&pool2, sc.manifest_id),
            ("rolled_back".into(), vec!["reverted".into()])
        );
        assert_eq!(
            fs::read(&sc.dst).unwrap(),
            OCC_BYTES,
            "occupant back in dst"
        );
        assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);
        assert!(!sc.keep.exists(), "no `.mai.keep` left");
    }

    /// N10 (b): UNCATALOGUED occupant, a plain I/O error in RestoreDisplacedFromKeep (no crash):
    /// the in-place reconciliation gives the `.keep` back before reverting.
    #[test]
    fn n10_uncatalogued_occupant_io_error_in_restore_is_reconciled_in_place() {
        use mai_runtime::failpoints::set_thread_io_error;
        let sc = scenario_uncat();
        apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        let summary = {
            let _fp = set_thread_io_error(Some("organize_keep_before_rename"));
            rollback_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id).unwrap()
        };
        assert_eq!((summary.reverted, summary.failed), (1, 0));
        assert_eq!(
            manifest_state(&sc.pool(), sc.manifest_id),
            ("rolled_back".into(), vec!["reverted".into()])
        );
        assert_eq!(fs::read(&sc.dst).unwrap(), OCC_BYTES);
        assert!(!sc.keep.exists());
        assert_eq!(fs::read(&sc.src).unwrap(), NEW_BYTES);
    }

    /// O1: `.keep` present but dst taken by ANOTHER file: the reconciliation does not confirm
    /// the revert; the op is `failed` with `rollback_*` and the links stay.
    #[test]
    fn o1opt_keep_present_and_dst_occupied_is_not_confirmed() {
        let sc = scenario_uncat();
        apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
        assert_really_died(
            spawn_child(
                &sc,
                "rollback",
                Some(("organize_rollback_after_move_src", "abort")),
                false,
            ),
            "abort",
        );
        fs::write(&sc.dst, b"someone-else").unwrap();
        let pool2 = sc.pool();
        boot_reconcile(&pool2, &sc.roots, None).unwrap();
        let (m, ops) = SqliteOrganizeStore::new(&pool2)
            .get_manifest(sc.manifest_id)
            .unwrap()
            .unwrap();
        assert_eq!(ops[0].status, "failed");
        assert!(ops[0].error.as_deref().unwrap().starts_with("rollback_"));
        assert!(ops[0].displaced_keep_path.is_some());
        assert_ne!(m.status, "rolled_back");
        assert_eq!(fs::read(&sc.keep).unwrap(), OCC_BYTES);
        assert_eq!(fs::read(&sc.dst).unwrap(), b"someone-else");
    }

    /// Two manifests in one DB: A (catalogued occupant) crashed in the middle of its rollback and
    /// its `.keep` was then tampered with (blocked); B crashed after `MarkMoving` (healthy).
    fn two_manifests_one_blocked() -> (Scenario, i64, PathBuf) {
        let (tmp, pool) = setup_db();
        let src_root = make_trusted_subdir(tmp.path(), "src");
        let org_root = make_trusted_subdir(tmp.path(), "org");
        let roots = AuthorizedRoots::new(vec![src_root.clone()], vec![org_root.clone()]);
        let op_lock = OperationLock::new();
        let src = src_root.join("book.epub");
        let src_b = src_root.join("book_b.epub");
        let a = seed_ingested_book(
            &pool,
            &roots,
            &op_lock,
            &src,
            NEW_BYTES,
            "Foundation",
            "Isaac Asimov",
        );
        let b = seed_ingested_book(
            &pool,
            &roots,
            &op_lock,
            &src_b,
            b"second",
            "Dune",
            "Frank Herbert",
        );
        let (ma, ops_a, _) = preview_manifest(
            &pool,
            &roots,
            &org_root,
            Some("{author}/{title}"),
            Some(&[a.edition_id]),
        )
        .unwrap();
        let dst = PathBuf::from(&ops_a[0].dst_path);
        fs::create_dir_all(dst.parent().unwrap()).unwrap();
        fs::set_permissions(dst.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
        let occ_roots = AuthorizedRoots::new(
            vec![src_root.clone(), org_root.clone()],
            vec![org_root.clone()],
        );
        let occ = seed_ingested_book(
            &pool, &occ_roots, &op_lock, &dst, OCC_BYTES, "Old", "Someone",
        );
        let keep = PathBuf::from(format!("{}.mai.keep.{}", dst.display(), ops_a[0].id));
        let (mb, _, _) = preview_manifest(
            &pool,
            &roots,
            &org_root,
            Some("{author}/{title}"),
            Some(&[b.edition_id]),
        )
        .unwrap();
        let sc = Scenario {
            db_path: tmp.path().join("test.db"),
            _tmp: tmp,
            pool_cell: std::sync::Mutex::new(Some(pool)),
            src_root,
            org_root,
            roots,
            op_lock,
            manifest_id: ma.id,
            src,
            dst,
            keep,
            occupant_file_id: Some(occ.file_id),
            book_file_id: a.file_id,
        };
        apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, ma.id, None).unwrap();
        assert_really_died(
            spawn_child(
                &sc,
                "rollback",
                Some(("organize_rollback_after_move_src", "abort")),
                false,
            ),
            "abort",
        );
        fs::write(&sc.keep, b"tampered").unwrap();
        // B: crash right after MarkMoving (in this process, injected crash).
        {
            let _fp = set_thread_failpoint(Some("organize_after_mark_moving"));
            assert!(matches!(
                apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, mb.id, None),
                Err(RuntimeError::InjectedCrash(_))
            ));
        }
        (sc, mb.id, src_b)
    }

    /// N11: a refused return (tampered `.keep`) blocks only that op: the boot returns Ok, the op
    /// stays `rolling_back`, the manifest is never `rolled_back`, and the NEXT manifest is still
    /// reconciled.
    #[test]
    fn n11_boot_survives_a_blocked_op_and_reconciles_other_manifests() {
        let (sc, mb, src_b) = two_manifests_one_blocked();
        boot_reconcile(&sc.pool(), &sc.roots, None).expect("boot must not abort");
        let (ma_state, ops_a) = manifest_state(&sc.pool(), sc.manifest_id);
        assert_eq!(
            (ma_state.as_str(), ops_a[0].as_str()),
            ("rolling_back", "rolling_back")
        );
        assert_eq!(fs::read(&sc.keep).unwrap(), b"tampered");
        assert!(!sc.dst.exists());
        // Healthy manifest B was reconciled after the blocked one.
        let (mb_state, ops_b) = manifest_state(&sc.pool(), mb);
        assert_eq!(
            (mb_state.as_str(), ops_b[0].as_str()),
            ("applying", "planned")
        );
        assert!(src_b.exists());
    }

    /// N11: the process (TaskQueueRuntime::start, i.e. mai-api) starts with a tampered `.keep`.
    #[test]
    fn n11_task_queue_start_survives_a_blocked_op() {
        let (sc, mb, _) = two_manifests_one_blocked();
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let q = TaskQueueRuntime::start(
                sc.pool(),
                sc.roots.clone(),
                OperationLock::new(),
                None,
                Arc::new(MockExtractor {
                    title: "t".into(),
                    authors: vec![],
                }),
                vec![],
                TaskQueueConfig {
                    max_attempts: 3,
                    heartbeat_interval: Duration::from_secs(5),
                },
            );
            assert!(
                q.is_ok(),
                "start must survive one blocked op: {:?}",
                q.err()
            );
        });
        assert_eq!(manifest_state(&sc.pool(), sc.manifest_id).0, "rolling_back");
        assert_eq!(manifest_state(&sc.pool(), mb).0, "applying");
    }

    // ------------------------------- S-E (security review) ----------------------------------------

    /// The EXDEV copy reads the validated descriptor, not a reopened name: swapping the source
    /// name between the hash and the copy neither corrupts the destination nor destroys the
    /// substitute (the verified `unlinkat` refuses it).
    #[test]
    fn s_e_exdev_copy_uses_the_validated_source_descriptor() {
        use mai_runtime::failpoints::set_thread_hook;
        let sc = scenario(false);
        let src = sc.src.clone();
        let summary = {
            let _exdev = set_force_exdev(true);
            let _hook = set_thread_hook("organize_after_tmp_path_pre_inode", move || {
                fs::remove_file(&src).unwrap();
                fs::write(&src, b"substitute-regular-file").unwrap();
            });
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap()
        };
        // The destination holds the ORIGINAL bytes (copied from the validated descriptor)...
        assert_eq!(fs::read(&sc.dst).unwrap(), NEW_BYTES);
        // ...and the substitute that took the source name was NOT unlinked.
        assert_eq!(fs::read(&sc.src).unwrap(), b"substitute-regular-file");
        assert_eq!(
            summary.done, 0,
            "an op that could not prove its source is never `done`"
        );
        assert_manifest_invariant(&SqliteOrganizeStore::new(&sc.pool()), sc.manifest_id);
        no_tmp_leftovers(&sc.org_root);
    }

    // ------------------------------- S-F (security review) ----------------------------------------

    /// Rollback EXDEV puts the staging temp in the SOURCE directory (a source root disjoint from
    /// the organizer roots). Recovery must find it there: full identity => unlinked; NULL or
    /// divergent identity => the physical file is preserved (the reference is cleared).
    #[test]
    fn s_f_rollback_tmp_in_disjoint_source_root_is_recovered_by_exact_identity() {
        for variant in ["full", "null_ino", "divergent_ino"] {
            let sc = scenario(true);
            assert!(
                !sc.org_root.starts_with(&sc.src_root) && !sc.src_root.starts_with(&sc.org_root)
            );
            apply_manifest(&sc.pool(), &sc.roots, &sc.op_lock, None, sc.manifest_id, None).unwrap();
            assert_really_died(
                spawn_child(
                    &sc,
                    "rollback",
                    Some(("organize_rollback_after_exdev_copy_tmp", "abort")),
                    true,
                ),
                "abort",
            );
            let pool2 = sc.pool();
            let (_, ops) = SqliteOrganizeStore::new(&pool2)
                .get_manifest(sc.manifest_id)
                .unwrap()
                .unwrap();
            let tmp_path = PathBuf::from(ops[0].staging_tmp_path.clone().unwrap());
            assert!(
                tmp_path.starts_with(&sc.src_root),
                "temp lives in the source root"
            );
            assert!(tmp_path.exists());
            match variant {
                "null_ino" => pool2
                    .write_immediate(|c| {
                        c.execute("UPDATE organize_op SET staging_tmp_ino = NULL", [])
                            .unwrap();
                        Ok(())
                    })
                    .unwrap(),
                "divergent_ino" => pool2
                    .write_immediate(|c| {
                        c.execute(
                            "UPDATE organize_op SET staging_tmp_ino = staging_tmp_ino + 1",
                            [],
                        )
                        .unwrap();
                        Ok(())
                    })
                    .unwrap(),
                _ => {}
            }
            boot_reconcile(&pool2, &sc.roots, None).unwrap();
            if variant == "full" {
                assert!(
                    !tmp_path.exists(),
                    "exact triple => the residual copy is removed"
                );
            } else {
                assert!(tmp_path.exists(), "{variant}: unproven temp is PRESERVED");
            }
            let (_, ops) = SqliteOrganizeStore::new(&pool2)
                .get_manifest(sc.manifest_id)
                .unwrap()
                .unwrap();
            assert!(
                ops[0].staging_tmp_path.is_none(),
                "{variant}: reference cleared"
            );
        }
    }

    /// C2/N11: a per-op STORAGE error (UNIQUE(path) conflict in the DB-only repair) does not abort
    /// the boot: the op stays `failed` with its links, the manifest is not `rolled_back`.
    #[test]
    fn c2_per_op_storage_error_is_absorbed_by_boot_and_keeps_the_links() {
        let sc = scenario(true);
        let summary = apply_with_io_error(
            &sc,
            "organize_after_displace_db,organize_restore_displaced_before_rename",
            false,
        );
        assert_eq!(summary.failed, 1);
        // The occupant is moved back by hand (crash window of the give-back) and the catalogue
        // already has ANOTHER row at the destination path => the DB-only repair hits UNIQUE(path).
        fs::rename(&sc.keep, &sc.dst).unwrap();
        let (dst, book) = (sc.dst.to_string_lossy().into_owned(), sc.book_file_id);
        sc.pool()
            .write_immediate(|c| {
                c.execute(
                    "UPDATE file SET path = ?1 WHERE id = ?2",
                    rusqlite::params![dst, book],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        boot_reconcile(&sc.pool(), &sc.roots, None).expect("a per-op storage error must not abort");
        let (m, ops) = SqliteOrganizeStore::new(&sc.pool())
            .get_manifest(sc.manifest_id)
            .unwrap()
            .unwrap();
        assert_eq!(ops[0].status, "failed");
        assert!(ops[0].displaced_keep_path.is_some(), "links kept");
        assert_ne!(m.status, "rolled_back");
    }
}
