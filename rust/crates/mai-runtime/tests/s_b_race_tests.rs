//! S-B (hardening round): an EXTERNAL process swaps the directory entry while MAI deletes a
//! catalogued file. The identity of the delete is the `(dev, ino)` of the descriptor that was
//! hashed, never the content: a substitute (same or different SHA) must never be unlinked.
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use mai_runtime::fs_anchored::unlink_catalogued_in_roots;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn setup() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let root = tmp.path().join("lib");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    (tmp, root)
}

/// Atomic swap of two names (what an external sync client / editor can do at any time).
fn exchange(a: &Path, b: &Path) -> bool {
    let ca = CString::new(a.as_os_str().as_bytes()).unwrap();
    let cb = CString::new(b.as_os_str().as_bytes()).unwrap();
    unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            ca.as_ptr(),
            libc::AT_FDCWD,
            cb.as_ptr(),
            libc::RENAME_EXCHANGE,
        ) == 0
    }
}

fn nlink(f: &fs::File) -> u64 {
    f.metadata().unwrap().nlink()
}

/// No hidden quarantine entry may be left behind by a completed call.
fn leftovers(root: &Path) -> Vec<String> {
    fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".mai-delete-"))
        .collect()
}

struct RaceStats {
    attempts: usize,
    deleted_original: usize,
    refused: usize,
    substitute_deleted: usize,
}

/// One external thread exchanges `book.epub` <-> `alt.epub` in a tight loop while MAI deletes
/// `book.epub` (catalogue SHA = original content). Counts how often the SUBSTITUTE inode lost
/// its last link (= was deleted by MAI).
fn race(substitute: &[u8], attempts: usize) -> RaceStats {
    let (_tmp, root) = setup();
    let roots = vec![root.clone()];
    let book = root.join("book.epub");
    let alt = root.join("alt.epub");
    let mut st = RaceStats {
        attempts,
        deleted_original: 0,
        refused: 0,
        substitute_deleted: 0,
    };
    for _ in 0..attempts {
        fs::write(&book, b"ORIGINAL-CONTENT").unwrap();
        fs::write(&alt, substitute).unwrap();
        let orig = fs::File::open(&book).unwrap();
        let subst = fs::File::open(&alt).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let swaps = Arc::new(AtomicUsize::new(0));
        let (s2, w2, b2, a2) = (Arc::clone(&stop), Arc::clone(&swaps), book.clone(), alt.clone());
        let swapper = std::thread::spawn(move || {
            while !s2.load(Ordering::Relaxed) {
                if exchange(&b2, &a2) {
                    w2.fetch_add(1, Ordering::Relaxed);
                }
            }
        });
        // let the swapper start before the delete
        while swaps.load(Ordering::Relaxed) < 2 {
            std::hint::spin_loop();
        }
        let r = unlink_catalogued_in_roots(&roots, &book, Some(&sha(b"ORIGINAL-CONTENT")));
        stop.store(true, Ordering::Relaxed);
        swapper.join().unwrap();
        if nlink(&subst) == 0 {
            st.substitute_deleted += 1;
        }
        match r {
            Ok(()) => st.deleted_original += usize::from(nlink(&orig) == 0),
            Err(_) => st.refused += 1,
        }
        assert!(leftovers(&root).is_empty(), "quarantine leftovers");
        for p in [&book, &alt] {
            let _ = fs::remove_file(p);
        }
    }
    st
}

fn report(label: &str, st: &RaceStats) {
    eprintln!(
        "[S-B race] {label}: attempts={} deleted_original={} refused={} substitute_deleted={}",
        st.attempts, st.deleted_original, st.refused, st.substitute_deleted
    );
}

#[test]
fn s_b_external_swapper_with_different_content_never_loses_the_substitute() {
    let st = race(b"DIFFERENT-CONTENT-SUBSTITUTE", 3000);
    report("different SHA", &st);
    assert_eq!(st.substitute_deleted, 0, "a substitute was deleted");
}

/// Same SHA, distinct inode: the content does not identify the file; `(dev, ino)` of the hashed
/// descriptor does. With a pure content check both inodes "match", so whichever one is at the
/// name when the hashed fd was opened is the ONLY one that may disappear: we therefore require
/// that at most one inode is gone, and that a successful call removed exactly one.
#[test]
fn s_b_external_swapper_with_same_content_deletes_at_most_the_hashed_inode() {
    let (_tmp, root) = setup();
    let roots = vec![root.clone()];
    let book = root.join("book.epub");
    let alt = root.join("alt.epub");
    let (mut ok, mut refused) = (0, 0);
    for _ in 0..2000 {
        fs::write(&book, b"SAME").unwrap();
        fs::write(&alt, b"SAME").unwrap();
        let a = fs::File::open(&book).unwrap();
        let b = fs::File::open(&alt).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (s2, b2, a2) = (Arc::clone(&stop), book.clone(), alt.clone());
        let swapper = std::thread::spawn(move || {
            while !s2.load(Ordering::Relaxed) {
                exchange(&b2, &a2);
            }
        });
        let r = unlink_catalogued_in_roots(&roots, &book, Some(&sha(b"SAME")));
        stop.store(true, Ordering::Relaxed);
        swapper.join().unwrap();
        let gone = usize::from(nlink(&a) == 0) + usize::from(nlink(&b) == 0);
        match r {
            Ok(()) => {
                ok += 1;
                assert_eq!(gone, 1, "a successful delete removes exactly one inode");
            }
            Err(_) => {
                refused += 1;
                assert_eq!(gone, 0, "a refused delete removes nothing");
            }
        }
        assert!(leftovers(&root).is_empty());
        let _ = fs::remove_file(&book);
        let _ = fs::remove_file(&alt);
    }
    eprintln!("[S-B race] same SHA: attempts=2000 ok={ok} refused={refused}");
}

/// Deterministic version of the window: the swap happens exactly AFTER MAI verified the identity
/// (hash of the fd + `(dev, ino)`) and BEFORE the destructive step. Requires `test-failpoints`.
#[cfg(feature = "test-failpoints")]
mod deterministic {
    use super::*;
    use mai_runtime::error::RuntimeError;
    use mai_runtime::failpoints::set_thread_hook;

    fn swap_after_verification(substitute: &[u8]) {
        let (_tmp, root) = setup();
        let roots = vec![root.clone()];
        let book = root.join("book.epub");
        let alt = root.join("alt.epub");
        fs::write(&book, b"ORIGINAL").unwrap();
        fs::write(&alt, substitute).unwrap();
        let orig = fs::File::open(&book).unwrap();
        let subst = fs::File::open(&alt).unwrap();
        let (b2, a2) = (book.clone(), alt.clone());
        let _hook = set_thread_hook("delete_identity_verified", move || {
            assert!(exchange(&b2, &a2));
        });
        let r = unlink_catalogued_in_roots(&roots, &book, Some(&sha(b"ORIGINAL")));
        assert!(
            matches!(r, Err(RuntimeError::IdentityMismatch)),
            "swapped entry must be refused: {r:?}"
        );
        assert_eq!(nlink(&subst), 1, "substitute must survive");
        assert_eq!(nlink(&orig), 1, "original is not deleted when refused");
        // the substitute is back under the original name, the original under `alt.epub`
        assert_eq!(fs::read(&book).unwrap(), substitute);
        assert_eq!(fs::read(&alt).unwrap(), b"ORIGINAL");
        assert!(leftovers(&root).is_empty());
    }

    #[test]
    fn s_b_swap_after_verification_with_different_content_is_refused_and_restored() {
        swap_after_verification(b"OTHER CONTENT");
    }

    #[test]
    fn s_b_swap_after_verification_with_same_content_is_refused_and_restored() {
        swap_after_verification(b"ORIGINAL");
    }

    /// Restoration cannot overwrite: if the original name was re-occupied meanwhile, the
    /// substitute stays under the quarantine name (nothing is deleted, nothing overwritten).
    #[test]
    fn s_b_restore_never_overwrites_a_reoccupied_name() {
        let (_tmp, root) = setup();
        let roots = vec![root.clone()];
        let book = root.join("book.epub");
        fs::write(&book, b"ORIGINAL").unwrap();
        let orig = fs::File::open(&book).unwrap();
        let (b2, r2) = (book.clone(), root.clone());
        let _hook = set_thread_hook("delete_identity_verified", move || {
            fs::rename(&b2, r2.join("moved-away.epub")).unwrap();
            fs::write(&b2, b"SUBSTITUTE").unwrap();
        });
        let b3 = book.clone();
        let _hook2 = set_thread_hook("delete_quarantine_restore", move || {
            fs::write(b3.with_file_name("book.epub"), b"THIRD").unwrap();
        });
        let r = unlink_catalogued_in_roots(&roots, &book, Some(&sha(b"ORIGINAL")));
        assert!(matches!(r, Err(RuntimeError::IdentityMismatch)), "{r:?}");
        assert_eq!(nlink(&orig), 1);
        assert_eq!(fs::read(&book).unwrap(), b"THIRD");
        let left = leftovers(&root);
        assert_eq!(left.len(), 1, "substitute kept under the quarantine name");
        assert_eq!(fs::read(root.join(&left[0])).unwrap(), b"SUBSTITUTE");
    }

    /// Final round (Security, c10): the quarantine REQUIRES an atomic rename. Where
    /// `renameat2(RENAME_NOREPLACE)` is unavailable (`ENOSYS`/`EINVAL`, forced here), the generic
    /// helper's `linkat` + `unlinkat` fallback would remove the ORIGINAL name before the moved
    /// entry is checked. Now nothing is touched and a sanitized error is returned.
    #[test]
    fn s_b_quarantine_without_atomic_rename_preserves_the_entry() {
        use mai_runtime::failpoints::set_force_rename_unsupported;
        let (_tmp, root) = setup();
        let roots = vec![root.clone()];
        let book = root.join("book.epub");
        let alt = root.join("alt.epub");
        fs::write(&book, b"ORIGINAL").unwrap();
        fs::write(&alt, b"SUBSTITUTE").unwrap();
        let orig = fs::File::open(&book).unwrap();
        let subst = fs::File::open(&alt).unwrap();
        let _unsupported = set_force_rename_unsupported(true);
        // an external swap lands right after the identity check (same point as above)
        let (b2, a2) = (book.clone(), alt.clone());
        let _hook = set_thread_hook("delete_identity_verified", move || {
            assert!(exchange(&b2, &a2));
        });
        let r = unlink_catalogued_in_roots(&roots, &book, Some(&sha(b"ORIGINAL")));
        assert!(
            matches!(r, Err(RuntimeError::AtomicRenameUnavailable)),
            "{r:?}"
        );
        assert_eq!(r.unwrap_err().to_string(), "E_ATOMIC_RENAME_UNAVAILABLE");
        assert_eq!(nlink(&subst), 1, "substitute must survive");
        assert_eq!(nlink(&orig), 1, "nothing deleted without atomic rename");
        assert_eq!(fs::read(&book).unwrap(), b"SUBSTITUTE", "entry left in place");
        assert!(leftovers(&root).is_empty());

        // without a swap the entry is ALSO preserved (no non-atomic delete path at all)
        drop(_hook);
        fs::write(root.join("c.epub"), b"C").unwrap();
        let r = unlink_catalogued_in_roots(&roots, &root.join("c.epub"), Some(&sha(b"C")));
        assert!(matches!(r, Err(RuntimeError::AtomicRenameUnavailable)));
        assert_eq!(fs::read(root.join("c.epub")).unwrap(), b"C");

        // the supported path keeps working once the rename is available again
        drop(_unsupported);
        unlink_catalogued_in_roots(&roots, &root.join("c.epub"), Some(&sha(b"C"))).unwrap();
        assert!(!root.join("c.epub").exists());
    }
}
