//! S-E (hardening round): when the validated source cannot be pinned (alias unavailable), the
//! ingestion FAILS CLOSED: nothing is extracted from the name and nothing is persisted.
//! Own test binary (single test) because it changes `TMPDIR` for the whole process.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use mai_runtime::error::RuntimeError;
use mai_runtime::fs_anchored::AuthorizedRoots;
use mai_runtime::ingest::ingest_file_blocking;
use mai_runtime::lock::OperationLock;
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


struct CountingExtractor(Arc<AtomicUsize>);

impl mai_core::ports::FileExtractor for CountingExtractor {
    fn extract(
        &self,
        path: &str,
    ) -> Result<mai_core::domain::ExtractedMetadata, mai_core::ports::PortError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let text =
            fs::read_to_string(path).map_err(|e| mai_core::ports::PortError::Io(e.to_string()))?;
        Ok(mai_core::domain::ExtractedMetadata {
            title: Some(text),
            authors: vec![],
            identifiers: vec![],
            language: None,
            year: None,
            pages: None,
            format: Some("epub".into()),
            drm: false,
        })
    }
}

fn rows(pool: &mai_db::DbPool) -> i64 {
    pool.read(|c| {
        c.query_row("SELECT COUNT(*) FROM file", [], |r| r.get(0))
            .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
    })
    .unwrap()
}

#[test]
fn s_e_unpinnable_source_is_refused_and_nothing_is_persisted() {
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let inbox = tmp.path().join("inbox");
    fs::create_dir(&inbox).unwrap();
    fs::set_permissions(&inbox, fs::Permissions::from_mode(0o755)).unwrap();
    let roots = AuthorizedRoots::new(vec![inbox.clone()], vec![]);
    let pool = open_pool(tmp.path().join("t.db").as_ref(), 2);
    let book = inbox.join("book.epub");
    fs::write(&book, "ORIGINAL").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let ex = CountingExtractor(Arc::clone(&calls));
    let lock = OperationLock::new();

    // (1) TMPDIR does not exist
    let missing = tmp.path().join("no-such-tmp");
    // (2) TMPDIR exists but is read-only
    let ro = tmp.path().join("ro-tmp");
    fs::create_dir(&ro).unwrap();
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o555)).unwrap();

    for bad in [&missing, &ro] {
        std::env::set_var("TMPDIR", bad);
        let r = ingest_file_blocking(&pool, &roots, &lock, &ex, &[], &book, None);
        assert!(
            matches!(r, Err(RuntimeError::SourcePinUnavailable)),
            "{bad:?}: {r:?}"
        );
        assert_eq!(
            r.unwrap_err().to_string(),
            "E_SOURCE_PIN_UNAVAILABLE",
            "error carries no path"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0, "nothing extracted by name");
        assert_eq!(rows(&pool), 0, "nothing persisted");
    }
    assert_eq!(fs::read_dir(&ro).unwrap().count(), 0);

    // control: a usable TMPDIR pins the source and the ingestion succeeds
    let good = tmp.path().join("tmp-ok");
    fs::create_dir(&good).unwrap();
    std::env::set_var("TMPDIR", &good);
    ingest_file_blocking(&pool, &roots, &lock, &ex, &[], &book, None).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(rows(&pool), 1);
    assert_eq!(fs::read_dir(&good).unwrap().count(), 0, "alias cleaned up");
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o755)).unwrap();
}
