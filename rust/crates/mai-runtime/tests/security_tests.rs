//! Security findings S-A (staged upload vs watcher) and S-B (catalogued physical delete).
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use mai_runtime::error::RuntimeError;
use mai_runtime::fs_anchored::{unlink_catalogued_in_roots, AuthorizedRoots, StagedUploadFile};
use mai_runtime::watcher::WatcherManager;
use sha2::{Digest, Sha256};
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


fn trusted_dir(parent: &Path, name: &str) -> PathBuf {
    let p = parent.join(name);
    fs::create_dir_all(&p).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn s_a_partial_upload_is_invisible_to_the_watcher_until_published() {
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let dir = trusted_dir(tmp.path(), "uploads");
    let roots = AuthorizedRoots::new(vec![dir.clone()], vec![]);
    let seen: Arc<std::sync::Mutex<Vec<PathBuf>>> = Arc::default();
    let count = Arc::new(AtomicUsize::new(0));
    let (s2, c2) = (Arc::clone(&seen), Arc::clone(&count));

    let rt = tokio::runtime::Runtime::new().unwrap();
    let _enter = rt.enter();
    let watcher = WatcherManager::new(
        Duration::from_millis(100),
        Arc::new(move |p: PathBuf| {
            c2.fetch_add(1, Ordering::SeqCst);
            s2.lock().unwrap().push(p);
        }),
        None,
    );
    assert!(watcher.start(std::slice::from_ref(&dir), &roots).unwrap());

    // Partial upload under the hidden `.part` name: never reaches the watcher callback.
    let mut staged = StagedUploadFile::create_in_root(&dir, ".mai-upload-abc.part").unwrap();
    staged.write_all(b"PK partial").unwrap();
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(
        count.load(Ordering::SeqCst),
        0,
        "partial must not be ingested"
    );

    // Complete + synced + published atomically: now (and only now) a supported name exists.
    staged.write_all(b" and the rest").unwrap();
    staged.sync_all().unwrap();
    staged.publish("final_book.epub").unwrap();
    assert!(!dir.join(".mai-upload-abc.part").exists());
    assert_eq!(
        fs::read(dir.join("final_book.epub")).unwrap(),
        b"PK partial and the rest"
    );
    std::thread::sleep(Duration::from_millis(700));
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|p| p.ends_with("final_book.epub")),
        "only the published name may be seen: {:?}",
        seen.lock().unwrap()
    );
    staged.persist();

    // RENAME_NOREPLACE: an existing final name is never overwritten, and cleanup removes only
    // the upload's own inode.
    fs::write(dir.join("taken.epub"), b"other").unwrap();
    let mut s2 = StagedUploadFile::create_in_root(&dir, ".mai-upload-def.part").unwrap();
    s2.write_all(b"x").unwrap();
    assert!(matches!(
        s2.publish("taken.epub"),
        Err(RuntimeError::AlreadyExists)
    ));
    drop(s2);
    assert!(
        !dir.join(".mai-upload-def.part").exists(),
        "partial removed on error"
    );
    assert_eq!(fs::read(dir.join("taken.epub")).unwrap(), b"other");
    watcher.stop();
}

#[test]
fn s_b_catalogued_delete_checks_roots_symlinks_and_identity() {
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let root = trusted_dir(tmp.path(), "lib");
    let outside = tmp.path().join("outside.epub");
    fs::write(&outside, b"preserve").unwrap();
    let roots = vec![root.clone()];

    // normal: identity matches => deleted
    let f = root.join("a.epub");
    fs::write(&f, b"catalogued").unwrap();
    unlink_catalogued_in_roots(&roots, &f, Some(&sha(b"catalogued"))).unwrap();
    assert!(!f.exists());

    // NULL catalogue SHA: identity not provable => the file is PRESERVED
    fs::write(&f, b"legacy").unwrap();
    assert!(matches!(
        unlink_catalogued_in_roots(&roots, &f, None),
        Err(RuntimeError::IdentityMismatch)
    ));
    assert_eq!(fs::read(&f).unwrap(), b"legacy");
    fs::remove_file(&f).unwrap();

    // replaced file (different SHA): refused, intact
    fs::write(&f, b"replaced").unwrap();
    assert!(matches!(
        unlink_catalogued_in_roots(&roots, &f, Some(&sha(b"catalogued"))),
        Err(RuntimeError::IdentityMismatch)
    ));
    assert_eq!(fs::read(&f).unwrap(), b"replaced");
    fs::remove_file(&f).unwrap();

    // symlink: refused, target intact
    symlink(&outside, &f).unwrap();
    assert!(unlink_catalogued_in_roots(&roots, &f, Some(&sha(b"preserve"))).is_err());
    assert_eq!(fs::read(&outside).unwrap(), b"preserve");
    assert!(f.is_symlink());
    fs::remove_file(&f).unwrap();

    // outside the roots and '..'
    assert!(matches!(
        unlink_catalogued_in_roots(&roots, &outside, Some(&sha(b"preserve"))),
        Err(RuntimeError::ForbiddenRoot)
    ));
    let dotdot = root.join("..").join("outside.epub");
    assert!(matches!(
        unlink_catalogued_in_roots(&roots, &dotdot, Some(&sha(b"preserve"))),
        Err(RuntimeError::PathTraversalOrSymlink)
    ));
    assert_eq!(fs::read(&outside).unwrap(), b"preserve");

    // symlinked parent directory component
    let real = trusted_dir(tmp.path(), "real");
    fs::write(real.join("b.epub"), b"b").unwrap();
    symlink(&real, root.join("linkdir")).unwrap();
    assert!(
        unlink_catalogued_in_roots(&roots, &root.join("linkdir/b.epub"), Some(&sha(b"b"))).is_err()
    );
    assert!(real.join("b.epub").exists());
}

/// S-B: the catalogue commit and the unlinks run under the operation lock: while another MAI
/// operation holds it, neither the commit nor the unlink happens; a substitute that arrives
/// before the lock is obtained is preserved.
#[test]
fn s_b_delete_is_serialized_with_the_operation_lock_and_preserves_substitutes() {
    use mai_runtime::disk_delete::{delete_catalogued_locked, DeleteCandidate};
    use mai_runtime::lock::OperationLock;
    use std::sync::atomic::AtomicBool;

    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let root = trusted_dir(tmp.path(), "lib");
    let roots = vec![root.clone()];
    let book = root.join("book.epub");
    fs::write(&book, b"original").unwrap();
    let cand = DeleteCandidate {
        path: book.to_string_lossy().into_owned(),
        sha256: Some(sha(b"original")),
    };

    let lock = OperationLock::new();
    let committed = Arc::new(AtomicBool::new(false));
    let guard = lock.acquire_blocking(); // another MAI operation (organizer/ingest) is running
    let (l2, r2, c2, flag) = (
        lock.clone(),
        roots.clone(),
        cand.clone(),
        Arc::clone(&committed),
    );
    let handle = std::thread::spawn(move || {
        delete_catalogued_locked(&l2, &r2, true, || {
            flag.store(true, Ordering::SeqCst);
            Ok::<_, ()>(((), vec![c2]))
        })
    });
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !committed.load(Ordering::SeqCst),
        "commit must wait for the lock"
    );
    // the other operation reuses the name for a DIFFERENT regular file before releasing the lock
    fs::remove_file(&book).unwrap();
    fs::write(&book, b"another book reusing the name").unwrap();
    drop(guard);
    let (_, results) = handle.join().unwrap().unwrap();
    assert!(committed.load(Ordering::SeqCst));
    assert!(matches!(results[0].1, Err(RuntimeError::IdentityMismatch)));
    assert_eq!(fs::read(&book).unwrap(), b"another book reusing the name");

    // normal case under the lock: the original file is deleted
    fs::write(&book, b"original").unwrap();
    let (_, results) = delete_catalogued_locked(&lock, &roots, true, || {
        Ok::<_, ()>(((), vec![cand.clone()]))
    })
    .unwrap();
    assert!(results[0].1.is_ok() && !book.exists());
    // delete_disk=false never touches the disk
    fs::write(&book, b"original").unwrap();
    let (_, results) =
        delete_catalogued_locked(&lock, &roots, false, || Ok::<_, ()>(((), vec![cand]))).unwrap();
    assert!(results.is_empty() && book.exists());
}

/// S-E: a symlink in a NON-final component of the root chain is refused (the old `O_NOFOLLOW`
/// on the last component alone let it redirect the root to another tree).
#[test]
fn s_e_root_chain_refuses_symlinked_ancestors() {
    use mai_runtime::fs_anchored::{open_dir_anchored, open_trusted_root_dir};
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let real = trusted_dir(tmp.path(), "real");
    trusted_dir(&real, "lib");
    symlink(&real, tmp.path().join("ancestor_link")).unwrap();

    assert!(open_trusted_root_dir(&real.join("lib")).is_ok());
    let via_link = tmp.path().join("ancestor_link").join("lib");
    assert!(matches!(
        open_trusted_root_dir(&via_link),
        Err(RuntimeError::PathTraversalOrSymlink)
    ));
    assert!(open_dir_anchored(&via_link, &[], false).is_err());
    // `..` and relative roots are refused as well
    assert!(open_trusted_root_dir(&real.join("lib").join("..").join("lib")).is_err());
    assert!(open_trusted_root_dir(Path::new("relative/lib")).is_err());
    // the AuthorizedRoots validators keep working for the real chain
    let roots = AuthorizedRoots::new(vec![real.join("lib")], vec![]);
    assert!(roots
        .validate_source_path(&real.join("lib").join("a.epub"))
        .is_ok());
}

// ----------------------------------------------------------------------------------------------
// S-E: enumeration anchored; extraction reads the validated inode; identity checked at persist.
// ----------------------------------------------------------------------------------------------

#[test]
fn s_e_scan_is_anchored_and_never_follows_links() {
    use mai_runtime::ingest::scan_directory_in_roots;
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let root = trusted_dir(tmp.path(), "inbox");
    let secret = trusted_dir(tmp.path(), "secret");
    fs::write(secret.join("stolen.epub"), b"x").unwrap();
    fs::write(root.join("ok.epub"), b"ok").unwrap();
    trusted_dir(&root, "sub");
    fs::write(root.join("sub/deep.pdf"), b"deep").unwrap();
    symlink(&secret, root.join("linkdir")).unwrap(); // directory symlink to another tree
    symlink(secret.join("stolen.epub"), root.join("linkfile.epub")).unwrap();
    let roots = AuthorizedRoots::new(vec![root.clone()], vec![]);

    let found = scan_directory_in_roots(&roots, &root).unwrap();
    let names: Vec<String> = found
        .iter()
        .map(|p| {
            p.strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        names,
        vec!["ok.epub".to_string(), "sub/deep.pdf".to_string()]
    );

    // an ancestor symlink in the root chain is refused outright
    let alias = tmp.path().join("alias");
    symlink(&root, &alias).unwrap();
    let roots_alias = AuthorizedRoots::new(vec![alias.clone()], vec![]);
    assert!(scan_directory_in_roots(&roots_alias, &alias).is_err());
}

struct ReadingExtractor {
    before_read: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
    read: std::sync::Arc<std::sync::Mutex<String>>,
}

impl mai_core::ports::FileExtractor for ReadingExtractor {
    fn extract(
        &self,
        path: &str,
    ) -> Result<mai_core::domain::ExtractedMetadata, mai_core::ports::PortError> {
        if let Some(f) = self.before_read.lock().unwrap().take() {
            f(); // the name is swapped AFTER the hash was computed on the validated descriptor
        }
        let text =
            fs::read_to_string(path).map_err(|e| mai_core::ports::PortError::Io(e.to_string()))?;
        *self.read.lock().unwrap() = text.clone();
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

#[test]
fn s_e_extraction_reads_the_validated_inode_and_swap_is_not_persisted() {
    use mai_runtime::ingest::ingest_file_blocking;
    use mai_runtime::lock::OperationLock;
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let inbox = trusted_dir(tmp.path(), "inbox");
    let roots = AuthorizedRoots::new(vec![inbox.clone()], vec![]);
    let pool = open_pool(tmp.path().join("t.db").as_ref(), 2);
    let book = inbox.join("book.epub");
    fs::write(&book, "ORIGINAL").unwrap();

    let swap_target = book.clone();
    let seen_title = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let extractor = ReadingExtractor {
        before_read: std::sync::Mutex::new(Some(Box::new(move || {
            fs::remove_file(&swap_target).unwrap();
            fs::write(&swap_target, "SWAPPED-OTHER-FILE").unwrap();
        }))),
        read: std::sync::Arc::clone(&seen_title),
    };
    let r = ingest_file_blocking(
        &pool,
        &roots,
        &OperationLock::new(),
        &extractor,
        &[],
        &book,
        None,
    );
    // The extractor read the ORIGINAL inode (pinned) even though the name was swapped, and the
    // swapped name is never persisted as if it were what was hashed.
    assert!(
        matches!(r, Err(RuntimeError::UnexpectedConcurrentInodeChange)),
        "{r:?}"
    );
    let rows: i64 = pool
        .read(|c| {
            c.query_row("SELECT COUNT(*) FROM file", [], |r| r.get(0))
                .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
        })
        .unwrap();
    assert_eq!(rows, 0, "nothing may be recorded for a swapped source");
    assert_eq!(
        *seen_title.lock().unwrap(),
        "ORIGINAL",
        "extraction must read the hashed inode"
    );

    // control: without a swap the same ingestion succeeds and records the ORIGINAL content title
    fs::write(&book, "ORIGINAL").unwrap();
    let ok = ReadingExtractor {
        before_read: std::sync::Mutex::new(None),
        read: Default::default(),
    };
    let out =
        ingest_file_blocking(&pool, &roots, &OperationLock::new(), &ok, &[], &book, None).unwrap();
    let title: String = pool
        .read(|c| {
            c.query_row(
                "SELECT title FROM edition WHERE id = ?1",
                [out.edition_id],
                |r| r.get(0),
            )
            .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
        })
        .unwrap();
    assert_eq!(title, "ORIGINAL");
}

// ----------------------------------------------------------------------------------------------
// Final round (Security review of candidate 10).
// ----------------------------------------------------------------------------------------------

/// S-A: on the error/dedup branches the published upload is removed while the operation lock is
/// STILL held. A concurrent ingestion (watcher/scan) waiting on the lock must never catalogue an
/// entry that is unlinked right after. The unlink is delayed by a test hook to make the old order
/// (lock released, then `Drop`) observable deterministically.
#[cfg(feature = "test-failpoints")]
#[test]
fn s_a_discard_of_a_published_upload_happens_under_the_operation_lock() {
    use mai_runtime::failpoints::set_thread_hook;
    use mai_runtime::ingest::ingest_file_blocking;
    use mai_runtime::lock::OperationLock;
    use std::sync::atomic::AtomicBool;

    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let dir = trusted_dir(tmp.path(), "uploads");
    let roots = AuthorizedRoots::new(vec![dir.clone()], vec![]);
    let pool = open_pool(tmp.path().join("t.db").as_ref(), 2);
    let lock = OperationLock::new();

    let mut staged =
        StagedUploadFile::create_in_root(&dir, ".mai-upload-0123456789abcdef0123456789abcdef.part")
            .unwrap();
    staged.write_all(b"PUBLISHED").unwrap();
    staged.sync_all().unwrap();
    staged.publish("book.epub").unwrap();
    let target = dir.join("book.epub");

    let waiting = Arc::new(AtomicBool::new(false));
    let (p2, r2, l2, t2, w2) = (
        Arc::clone(&pool),
        roots.clone(),
        lock.clone(),
        target.clone(),
        Arc::clone(&waiting),
    );
    let _slow_unlink = set_thread_hook("staged_upload_before_unlink", || {
        std::thread::sleep(Duration::from_millis(400));
    });
    let mut concurrent = None;
    let kept = staged.settle_under_lock(&lock, || {
        // born with the operation lock already held: it can only catalogue after the release,
        // whatever the scheduling
        concurrent = Some(std::thread::spawn(move || {
            let ex = ReadingExtractor {
                before_read: std::sync::Mutex::new(None),
                read: Default::default(),
            };
            w2.store(true, Ordering::SeqCst);
            ingest_file_blocking(&p2, &r2, &l2, &ex, &[], &t2, None)
        }));
        while !waiting.load(Ordering::SeqCst) {
            std::hint::spin_loop();
        }
        std::thread::sleep(Duration::from_millis(150)); // the ingestion is blocked on the lock
        false // error/dedup branch: not referenced => discard
    });
    assert!(!kept);
    let ingest = concurrent
        .expect("spawned while the lock was held")
        .join()
        .unwrap();
    assert!(!target.exists());
    let paths: Vec<String> = pool
        .read(|c| {
            let mut st = c
                .prepare("SELECT path FROM file")
                .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))?;
            let rows = st
                .query_map([], |r| r.get(0))
                .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))?;
            Ok(rows.flatten().collect())
        })
        .unwrap();
    assert!(
        paths.iter().all(|p| Path::new(p).exists()),
        "a catalogued entry was unlinked after the lock was released: {paths:?} ({ingest:?})"
    );
    assert!(ingest.is_err(), "the concurrent ingestion must find nothing: {ingest:?}");
}

/// S-E: the upload directory is created by descriptor along a no-follow chain: a symlinked
/// ancestor is refused and NOTHING is created in the link target.
#[test]
fn s_e_upload_dir_creation_never_follows_a_symlinked_ancestor() {
    use mai_runtime::fs_anchored::ensure_dir_nofollow_chain;
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let real = trusted_dir(tmp.path(), "real");
    symlink(&real, tmp.path().join("link")).unwrap();
    let via_link = tmp.path().join("link").join("uploads").join("inbox");
    assert!(matches!(
        ensure_dir_nofollow_chain(&via_link),
        Err(RuntimeError::PathTraversalOrSymlink)
    ));
    assert_eq!(fs::read_dir(&real).unwrap().count(), 0, "nothing created");
    assert!(ensure_dir_nofollow_chain(Path::new("relative/x")).is_err());
    // a plain chain: missing components are created (and an existing one is reused)
    let plain = tmp.path().join("plain").join("a").join("b");
    ensure_dir_nofollow_chain(&plain).unwrap();
    assert!(plain.is_dir());
    ensure_dir_nofollow_chain(&plain).unwrap();
}

/// Boot cleanup with a staging directory SHARED by two APIs (different databases, so different
/// instance locks): only an instance that obtains the exclusive staging lock cleans, and a live
/// instance keeps a shared lock for its whole life.
#[test]
fn staging_dir_lock_cleans_only_without_another_live_instance() {
    use mai_runtime::fs_anchored::lock_staging_dir_and_clean;
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let dir = trusted_dir(tmp.path(), "uploads");
    let roots = vec![dir.clone()];
    let orphan = dir.join(".mai-upload-00000000000000000000000000000001.part");
    let active = dir.join(".mai-upload-00000000000000000000000000000002.part");
    fs::write(&orphan, b"left by a kill").unwrap();

    let (a, cleaned) = lock_staging_dir_and_clean(&roots, &dir).unwrap();
    assert_eq!(cleaned, Some(1));
    assert!(!orphan.exists());
    fs::write(&active, b"A is uploading").unwrap();

    let (b, cleaned) = lock_staging_dir_and_clean(&roots, &dir).unwrap();
    assert_eq!(cleaned, None, "B must not clean while A is alive");
    assert!(active.exists());
    drop(a); // A restarts while B is alive (and could be uploading)
    let (a2, cleaned) = lock_staging_dir_and_clean(&roots, &dir).unwrap();
    assert_eq!(cleaned, None, "A must not clean while B is alive");
    assert!(active.exists());

    drop(b);
    drop(a2);
    let (_c, cleaned) = lock_staging_dir_and_clean(&roots, &dir).unwrap();
    assert_eq!(cleaned, Some(1), "now it is a proven orphan");
    assert!(!active.exists());
}

/// NB1: a partial that vanishes between the directory listing and its `fstatat` is skipped; the
/// cleanup goes on with the other proven orphans instead of aborting.
#[cfg(feature = "test-failpoints")]
#[test]
fn staging_cleanup_skips_a_partial_that_vanished_after_listing() {
    use mai_runtime::failpoints::set_thread_hook;
    use mai_runtime::fs_anchored::lock_staging_dir_and_clean;
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let dir = trusted_dir(tmp.path(), "uploads");
    let gone = dir.join(".mai-upload-0000000000000000000000000000000a.part");
    let kept = dir.join(".mai-upload-0000000000000000000000000000000b.part");
    fs::write(&gone, b"1").unwrap();
    fs::write(&kept, b"2").unwrap();
    let g2 = gone.clone();
    let _hook = set_thread_hook("staging_cleanup_listed", move || fs::remove_file(&g2).unwrap());
    let (_lock, cleaned) = lock_staging_dir_and_clean(std::slice::from_ref(&dir), &dir).unwrap();
    assert_eq!(cleaned, Some(1));
    assert!(!kept.exists() && !gone.exists());
}
