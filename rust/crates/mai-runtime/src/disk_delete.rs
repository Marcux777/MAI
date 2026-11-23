//! S-B: physical deletes bound to the catalogue record that was just removed.
//!
//! The catalogue commit and the `unlinkat`s run under the SAME `OperationLock` the organizer and
//! the ingestion use, so no other MAI operation can reuse the path between the commit and the
//! unlink. Each candidate carries the SHA-256 the catalogue held; a file that is missing,
//! different, a symlink or outside the roots is PRESERVED (the entry stays on disk).
use std::path::{Path, PathBuf};

use crate::error::RuntimeError;
use crate::fs_anchored::unlink_catalogued_in_roots;
use crate::lock::OperationLock;

#[derive(Debug, Clone)]
pub struct DeleteCandidate {
    pub path: String,
    /// SHA-256 stored in the catalogue for that path; `None` = identity not provable.
    pub sha256: Option<String>,
}

/// Per-candidate result of the physical delete: `(path, Ok | refusal reason)`.
pub type DeleteResults = Vec<(String, Result<(), RuntimeError>)>;

/// Runs `commit` (the catalogue delete; must return the candidates it removed) and then, if
/// `delete_disk`, unlinks each candidate whose identity is proven. Blocking.
pub fn delete_catalogued_locked<T, E>(
    op_lock: &OperationLock,
    roots: &[PathBuf],
    delete_disk: bool,
    commit: impl FnOnce() -> Result<(T, Vec<DeleteCandidate>), E>,
) -> Result<(T, DeleteResults), E> {
    let _guard = op_lock.acquire_blocking();
    let (value, candidates) = commit()?;
    let _ = crate::failpoints::check("delete_after_commit_before_unlink");
    let mut results = Vec::new();
    if delete_disk {
        for c in candidates {
            let r = match c.sha256.as_deref() {
                Some(sha) => unlink_catalogued_in_roots(roots, Path::new(&c.path), Some(sha)),
                // No identity to prove: preserve the file.
                None => Err(RuntimeError::IdentityMismatch),
            };
            results.push((c.path, r));
        }
        let _ = crate::failpoints::check("delete_after_unlink");
    }
    Ok((value, results))
}
