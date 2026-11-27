//! Benchmark (ignored by default): physical delete of a ~1 GB catalogued file while an ingestion
//! and an organizer apply run concurrently. The SHA-256 of the delete runs inside the
//! `OperationLock`, so it measures how long the other operations wait.
//! Run: `MAI_BENCH_DIR=<disk dir> cargo test --release -p mai-runtime --test bench_delete_lock -- --ignored --nocapture`
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use mai_runtime::disk_delete::{delete_catalogued_locked, DeleteCandidate};
use mai_runtime::fs_anchored::{compute_sha256_file, AuthorizedRoots};
use mai_runtime::ingest::ingest_file_blocking;
use mai_runtime::lock::OperationLock;
use mai_runtime::organizer::apply_manifest;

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


struct TitleExtractor;

impl mai_core::ports::FileExtractor for TitleExtractor {
    fn extract(
        &self,
        path: &str,
    ) -> Result<mai_core::domain::ExtractedMetadata, mai_core::ports::PortError> {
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

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[test]
#[ignore]
fn bench_delete_1gb_with_concurrent_ingest_and_organize() {
    let base = std::env::var_os("MAI_BENCH_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let tmp = tempfile::TempDir::new_in(&base).unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let root = tmp.path().join("lib");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    let roots = AuthorizedRoots::new(vec![root.clone()], vec![]);
    let pool = open_pool(tmp.path().join("b.db").as_ref(), 4);
    let lock = OperationLock::new();

    let big = root.join("big.pdf");
    {
        let mut f = fs::File::create(&big).unwrap();
        let chunk: Vec<u8> = (0..(1 << 20)).map(|i| (i % 251) as u8).collect();
        for _ in 0..1024 {
            f.write_all(&chunk).unwrap();
        }
        f.sync_all().unwrap();
    }
    let t = Instant::now();
    let sha = compute_sha256_file(&mut fs::File::open(&big).unwrap()).unwrap();
    let hash_only = t.elapsed();

    let ingest_once = |name: &str| {
        let p = root.join(name);
        fs::write(&p, name).unwrap();
        let t = Instant::now();
        ingest_file_blocking(&pool, &roots, &lock, &TitleExtractor, &[], &p, None).unwrap();
        t.elapsed()
    };
    let organize_once = || {
        let t = Instant::now();
        // real organizer entry point; manifest 999999 does not exist => returns right after the
        // lock is obtained, so the elapsed time is the wait for the lock plus a lookup.
        let _ = apply_manifest(&pool, &roots, &lock, None, 999_999, None);
        t.elapsed()
    };

    // baseline (no delete running)
    let base_ingest = ingest_once("base.epub");
    let base_org = organize_once();

    let cand = DeleteCandidate {
        path: big.to_string_lossy().into_owned(),
        sha256: Some(sha),
    };
    let (ingest_lat, org_lat, delete_total) = std::thread::scope(|s| {
        let roots_vec = vec![root.clone()];
        let lock_d = lock.clone();
        let d = s.spawn(move || {
            let t = Instant::now();
            let (_, r) =
                delete_catalogued_locked(&lock_d, &roots_vec, true, || Ok::<_, ()>(((), vec![cand])))
                    .unwrap();
            assert!(r[0].1.is_ok());
            t.elapsed()
        });
        std::thread::sleep(Duration::from_millis(50)); // the delete holds the lock by now
        let i = s.spawn(|| ingest_once("during.epub"));
        let o = s.spawn(organize_once);
        (i.join().unwrap(), o.join().unwrap(), d.join().unwrap())
    });
    assert!(!big.exists());
    eprintln!(
        "[bench] file=1 GiB hash_only={:.0}ms delete_total(lock held)={:.0}ms | ingest baseline={:.1}ms during_delete={:.0}ms | organize_apply baseline={:.2}ms during_delete={:.0}ms",
        ms(hash_only),
        ms(delete_total),
        ms(base_ingest),
        ms(ingest_lat),
        ms(base_org),
        ms(org_lat)
    );
}
