use std::collections::HashSet;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use mai_core::domain::{OrganizeManifestRecord, OrganizeOpRecord};
use mai_core::namer::{build_context, render_destination, SAFE_TEMPLATE};
use mai_core::ports::OrganizeStore;
use mai_db::organize::{NewOrganizeOp, SqliteOrganizeStore};
use mai_db::DbPool;
use uuid::Uuid;

use crate::error::RuntimeError;
use crate::failpoints;
use crate::fs_anchored::{
    compute_sha256_anchored, compute_sha256_file, copy_fd_to_tmp_verified, create_exclusive_tmp,
    fstatat_regular_nofollow, lexical_normalize, open_dir_anchored, openat_regular_readonly,
    renameat2_noreplace, try_same_fs_noreplace, unlinkat_verified, AuthorizedRoots, SameFsMove,
};
use crate::lock::OperationLock;
use crate::watcher::WatcherManager;

#[derive(Debug, Clone, Default)]
pub struct PreviewSummary {
    pub manifest_id: i64,
    pub planned: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, Default)]
pub struct ApplySummary {
    pub done: usize,
    pub failed: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, Default)]
pub struct RollbackSummary {
    pub reverted: usize,
    pub failed: usize,
}

pub fn preview_manifest(
    pool: &DbPool,
    roots: &AuthorizedRoots,
    root: &Path,
    template: Option<&str>,
    edition_ids: Option<&[i64]>,
) -> Result<
    (
        OrganizeManifestRecord,
        Vec<OrganizeOpRecord>,
        PreviewSummary,
    ),
    RuntimeError,
> {
    let norm_root = open_preview_root(roots, root, true)?;
    let effective_template = template.filter(|t| !t.is_empty()).unwrap_or(SAFE_TEMPLATE);
    let ops = compute_preview(pool, &norm_root, effective_template, edition_ids)?;
    let planned = ops.iter().filter(|op| op.status == "planned").count();
    let skipped = ops.len() - planned;
    let root_str = norm_root.to_string_lossy();
    let store = SqliteOrganizeStore::new(pool);
    let (manifest, created_ops) = store.create_manifest_with_ops(effective_template, &root_str, &ops)?;
    let summary = PreviewSummary { manifest_id: manifest.id, planned, skipped };
    Ok((manifest, created_ops, summary))
}

/// Calcula a mesma prévia do manifesto, sem criar diretório nem gravar no catálogo.
pub fn preview_paths(
    pool: &DbPool,
    roots: &AuthorizedRoots,
    root: &Path,
    template: &str,
) -> Result<Vec<NewOrganizeOp>, RuntimeError> {
    let norm_root = open_preview_root(roots, root, false)?;
    compute_preview(pool, &norm_root, template, None)
}

fn open_preview_root(roots: &AuthorizedRoots, root: &Path, create: bool) -> Result<PathBuf, RuntimeError> {
    let norm_root = lexical_normalize(root);
    let (auth_root, rel_root) = roots.validate_organizer_path(&norm_root)?;
    let _ = open_dir_anchored(auth_root, &rel_root, create)?;
    Ok(norm_root)
}

fn compute_preview(
    pool: &DbPool,
    norm_root: &Path,
    effective_template: &str,
    edition_ids: Option<&[i64]>,
) -> Result<Vec<NewOrganizeOp>, RuntimeError> {
    let store = SqliteOrganizeStore::new(pool);
    let files = store.list_files_for_preview(edition_ids)?;

    let mut ops = Vec::with_capacity(files.len());
    let mut planned_dsts: HashSet<PathBuf> = HashSet::new();

    for file in files {
        let src_path = PathBuf::from(&file.path);
        let ctx = build_context(
            file.edition_title.as_deref(),
            file.work_title.as_deref(),
            &file.path,
            file.ext.as_deref(),
            file.edition_format.as_deref(),
            file.pub_year,
            &file.authors,
            &file.identifiers,
        );

        let (status, reason, dst_path) = match render_destination(effective_template, &ctx) {
            Err(e) => (
                "skipped".to_string(),
                Some(e.to_string()),
                file.path.clone(),
            ),
            Ok(rel) => {
                let dst_full = lexical_normalize(&norm_root.join(&rel));
                if dst_full == lexical_normalize(&src_path) {
                    (
                        "skipped".to_string(),
                        Some("already_in_place".to_string()),
                        dst_full.to_string_lossy().into_owned(),
                    )
                } else if !planned_dsts.insert(dst_full.clone()) {
                    (
                        "skipped".to_string(),
                        Some("duplicate_destination_in_manifest".to_string()),
                        dst_full.to_string_lossy().into_owned(),
                    )
                } else {
                    (
                        "planned".to_string(),
                        None,
                        dst_full.to_string_lossy().into_owned(),
                    )
                }
            }
        };

        ops.push(NewOrganizeOp {
            edition_id: file.edition_id,
            src_path: file.path,
            dst_path,
            reason,
            status,
            src_sha256: file.sha256,
        });
    }

    Ok(ops)
}

fn split_parent_and_name(path: &Path) -> Result<(PathBuf, String), RuntimeError> {
    let parent = path
        .parent()
        .ok_or(RuntimeError::PathTraversalOrSymlink)?
        .to_path_buf();
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(RuntimeError::PathTraversalOrSymlink)?
        .to_string();
    Ok((parent, name))
}

/// Idempotent boot reconciliation (`BootReconcileApply` and `BootReconcileRollback`)
/// implementing Revision 8 §2.2 REQ11 (including mandatory non-null `4b` triple check).
pub fn boot_reconcile(
    pool: &DbPool,
    roots: &AuthorizedRoots,
    watcher: Option<&WatcherManager>,
) -> Result<usize, RuntimeError> {
    let store = SqliteOrganizeStore::new(pool);
    // N7: DB-only repair of interrupted `.mai.keep` returns, before anything else.
    for m in store.list_manifests_by_status(&["applying", "rolling_back", "failed"])? {
        reconcile_displaced_db_manifest(&store, roots, m.id)?;
    }
    let manifests = store.list_manifests_by_status(&["applying", "rolling_back"])?;
    let mut reconciled_manifests = 0usize;

    for manifest in manifests {
        let Some((manifest, ops)) = store.get_manifest(manifest.id)? else {
            continue;
        };
        let mut _pause_guard = watcher.map(|w| w.pause_for_operation(roots.clone()));
        if let Some(ref mut g) = _pause_guard {
            if manifest.watcher_state.as_deref() == Some("running") {
                g.also_restore_if(true);
            }
        }

        if manifest.status == "applying" {
            for op in &ops {
                if op.status == "moving" {
                    soften(op, reconcile_applying_op(&store, roots, op))?;
                }
            }
            // Refresh ops to compute the manifest status. Only states of `ManifestStates` are
            // written: planned ops left over keep the manifest `applying` (BootReconcileResumeApply:
            // `apply_manifest` resumes it); `failed` requires at least one failed op.
            if let Some((_, updated_ops)) = store.get_manifest(manifest.id)? {
                let final_status = settle_apply_status(&updated_ops);
                if final_status != "applying" {
                    store.set_manifest_status(manifest.id, final_status, None)?;
                }
            }
            reconciled_manifests += 1;
        } else if manifest.status == "rolling_back" {
            for op in &ops {
                if op.status == "rolling_back" {
                    soften(op, reconcile_rolling_back_op(&store, roots, op))?;
                }
            }
            if let Some((_, updated_ops)) = store.get_manifest(manifest.id)? {
                let final_status = settle_rollback_status(&updated_ops);
                if final_status != "rolling_back" {
                    store.set_manifest_status(manifest.id, final_status, None)?;
                }
            }
            reconciled_manifests += 1;
        }
    }
    Ok(reconciled_manifests)
}

/// Manifest status after an apply pass, restricted to the model's `ManifestStates`:
/// `applying` while any op is still `planned`/`moving` (resumable), else `failed` if some op
/// failed (`ManifestConsistency`: failed => exists failed op), else `applied`.
fn settle_apply_status(ops: &[OrganizeOpRecord]) -> &'static str {
    if ops
        .iter()
        .any(|o| matches!(o.status.as_str(), "planned" | "moving"))
    {
        "applying"
    } else if ops.iter().any(|o| o.status == "failed") {
        "failed"
    } else {
        "applied"
    }
}

/// Sanitized organizer event (ids and a stable code only: NO paths, REQ15).
fn log_organizer_event(event: &str, op: &OrganizeOpRecord, code: &str) {
    eprintln!(
        "{}",
        serde_json::json!({
            "level": "WARN",
            "event": event,
            "manifest_id": op.manifest_id,
            "op_id": op.id,
            "code": code,
        })
    );
}

/// N11: the error of ONE op must not stop the process (boot) nor the other ops/manifests: it is
/// logged (`organizer_reconcile_blocked`, no path) and the op stays as it is (a `rolling_back`/
/// `moving` op is resumable; BootReconcile* `ELSE UNCHANGED`). Only an injected crash propagates.
/// `RuntimeError::Storage` is absorbed ON PURPOSE: a per-op constraint violation (e.g. UNIQUE(path))
/// is reported as `Storage` and must not stop the boot; a real database outage still propagates
/// from the `get_manifest(..)?`/`settle_*` reads that follow in the same pass.
/// `Ok(true)` = the step succeeded, `Ok(false)` = the op is blocked.
fn soften(op: &OrganizeOpRecord, res: Result<(), RuntimeError>) -> Result<bool, RuntimeError> {
    match res {
        Ok(()) => Ok(true),
        Err(e @ RuntimeError::InjectedCrash(_)) => Err(e),
        Err(e) => {
            log_organizer_event("organizer_reconcile_blocked", op, e.sanitized_code());
            Ok(false)
        }
    }
}

/// An op whose own ROLLBACK failed (`failed` with a `rollback_*` error).
fn is_rollback_failed(op: &OrganizeOpRecord) -> bool {
    op.status == "failed"
        && op
            .error
            .as_deref()
            .is_some_and(|e| e.starts_with("rollback_"))
}

/// Manifest status after a rollback pass (ManifestStates only), depending only on what the
/// rollback touched (FinishRollback accepts ops `failed` by the apply; Python service.py:224
/// counts only the rollback's own failures): `rolling_back` while an op is `rolling_back`/`done`
/// (resumable), `failed` only if some op failed in the ROLLBACK, else `rolled_back`.
fn settle_rollback_status(ops: &[OrganizeOpRecord]) -> &'static str {
    if ops
        .iter()
        .any(|o| matches!(o.status.as_str(), "rolling_back" | "done"))
    {
        "rolling_back"
    } else if ops
        .iter()
        .any(|o| is_rollback_failed(o) || (o.status == "failed" && o.displaced_keep_path.is_some()))
    {
        // A `failed` op that still carries links has an occupant not yet proven back in dst.
        "failed"
    } else {
        "rolled_back"
    }
}

/// Expected SHA-256 of the displaced occupant for the identity proof of a `.mai.keep` return.
/// Uncatalogued occupant (no `displaced_file_id`): `None` (only the inode is pinned). Catalogued
/// occupant with a NULL stored SHA: error (the catalogue claims it but cannot prove it), so the
/// caller fails WITHOUT moving anything and keeps the links.
fn occupant_expected_sha(
    store: &SqliteOrganizeStore<'_>,
    op: &OrganizeOpRecord,
) -> Result<Option<String>, RuntimeError> {
    let Some(dfid) = op.displaced_file_id else {
        return Ok(None);
    };
    let (_, sha) = store
        .get_file_path_and_sha(dfid)?
        .ok_or(RuntimeError::NotFound)?;
    sha.map(Some)
        .ok_or(RuntimeError::UnexpectedConcurrentInodeChange)
}

/// N8 (spec Bloq. 4 rev. 5): moves `.mai.keep` -> dst pinning the file identity from the opened
/// descriptor to the `renameat2`: open (fd + `(dev, ino)`), hash THROUGH that fd, compare with the
/// expected SHA, and right before the rename `fstatat` again; any change aborts with
/// `UnexpectedConcurrentInodeChange` and nothing is moved.
fn move_keep_pinned(
    kdir_fd: std::os::fd::RawFd,
    kname: &str,
    ddir_fd: std::os::fd::RawFd,
    dname: &str,
    expected_sha: Option<&str>,
) -> Result<(), RuntimeError> {
    let (mut file, ident) = openat_regular_readonly(kdir_fd, kname)?;
    let actual = compute_sha256_file(&mut file)?;
    if expected_sha.is_some_and(|expected| expected != actual) {
        return Err(RuntimeError::UnexpectedConcurrentInodeChange);
    }
    failpoints::check("organize_keep_before_rename")?;
    let cur = fstatat_regular_nofollow(kdir_fd, kname)?;
    if cur.dev != ident.dev || cur.ino != ident.ino {
        return Err(RuntimeError::UnexpectedConcurrentInodeChange);
    }
    renameat2_noreplace(kdir_fd, kname, ddir_fd, dname)
}

/// FailOpSafe exactly (N6): gives the displaced occupant back to dst when it sits in `.mai.keep`
/// and dst is empty. Anchored (no symlinks), `RENAME_NOREPLACE`, identity pinned (N8), then
/// `file.path` goes back to dst. The disk rename and the DB update are separate steps (R2); a crash
/// between them is repaired by `reconcile_displaced_db` (N7).
/// `Ok(true)` restored, `Ok(false)` nothing to restore (no link, keep absent, or dst occupied);
/// `Err` means it could not be proven/done: the caller must keep the links.
fn restore_displaced_to_dst(
    store: &SqliteOrganizeStore<'_>,
    roots: &AuthorizedRoots,
    op: &OrganizeOpRecord,
) -> Result<bool, RuntimeError> {
    let Some(keep_str) = op.displaced_keep_path.as_deref() else {
        return Ok(false);
    };
    failpoints::check("organize_restore_displaced_before_rename")?;
    let keep = Path::new(keep_str);
    let dst = Path::new(&op.dst_path);
    let (kroot, kcomps) = roots.validate_organizer_path(keep)?;
    let (kname, kdirs) = kcomps
        .split_last()
        .ok_or(RuntimeError::PathTraversalOrSymlink)?;
    let kdir = open_dir_anchored(kroot, kdirs, false)?;
    match fstatat_regular_nofollow(kdir.as_raw_fd(), kname) {
        Ok(_) => {}
        Err(RuntimeError::NotFound) => return Ok(false),
        Err(e) => return Err(e),
    }
    let (droot, dcomps) = roots.validate_organizer_path(dst)?;
    let (dname, ddirs) = dcomps
        .split_last()
        .ok_or(RuntimeError::PathTraversalOrSymlink)?;
    // keep and dst live in the same directory: use ONE anchored fd for both.
    let ddir_own = if keep.parent() == dst.parent() {
        None
    } else {
        Some(open_dir_anchored(droot, ddirs, false)?)
    };
    let ddir_fd = ddir_own
        .as_ref()
        .map_or(kdir.as_raw_fd(), |d| d.as_raw_fd());
    match fstatat_regular_nofollow(ddir_fd, dname) {
        Err(RuntimeError::NotFound) => {}
        Ok(_) => return Ok(false),
        Err(e) => return Err(e),
    }
    // Catalogue proof: the displaced file is catalogued AT the keep path with a stored SHA.
    let expected = occupant_expected_sha(store, op)?;
    if let Some(dfid) = op.displaced_file_id {
        let (path, _) = store
            .get_file_path_and_sha(dfid)?
            .ok_or(RuntimeError::NotFound)?;
        if path != keep_str {
            return Err(RuntimeError::UnexpectedConcurrentInodeChange);
        }
    }
    move_keep_pinned(kdir.as_raw_fd(), kname, ddir_fd, dname, expected.as_deref())?;
    failpoints::check("organize_restore_after_rename_before_db")?;
    if let Some(dfid) = op.displaced_file_id {
        store.commit_displaced_db(dfid, &op.dst_path)?;
    }
    failpoints::check("organize_restore_after_db")?;
    Ok(true)
}

/// DB-only, idempotent reconciliation of a `.mai.keep` return that was interrupted between the
/// disk rename and the catalogue update (N7; mirror of Step 1 of `BootReconcileApply`): for a
/// `failed` op with links whose `.mai.keep` is provably absent and whose dst holds a file with the
/// occupant's stored SHA-256, set the occupant's `file.path` to dst and clear the links (neutral
/// reason when the previous one was a `rollback_*`). Touches no file.
fn reconcile_displaced_db(
    store: &SqliteOrganizeStore<'_>,
    roots: &AuthorizedRoots,
    op: &OrganizeOpRecord,
) -> Result<bool, RuntimeError> {
    if op.status != "failed" {
        return Ok(false);
    }
    let Some(keep_str) = op.displaced_keep_path.as_deref() else {
        return Ok(false);
    };
    if occupant_displaced(roots, op) {
        return Ok(false); // keep still there (or not provably absent)
    }
    let reason = match op.error.as_deref() {
        Some(e) if !e.starts_with("rollback_") => e.to_string(),
        _ => "occupant_restored_after_apply_failure".to_string(),
    };
    let Some(dfid) = op.displaced_file_id else {
        // N9: UNCATALOGUED occupant: nothing to update in the catalogue. `.keep` provably absent
        // and a file present at dst (and it is not the book itself) => it is back; clear the
        // links. Both absent => keep the link (settle rule iii).
        if book_is_at_dst(roots, op)
            || compute_sha256_anchored(&roots.organizer_roots, Path::new(&op.dst_path)).is_err()
        {
            return Ok(false);
        }
        store.mark_op_failed(op.id, &reason)?;
        return Ok(true);
    };
    let Some((path, Some(sha))) = store.get_file_path_and_sha(dfid)? else {
        return Ok(false);
    };
    let Ok(dst_sha) = compute_sha256_anchored(&roots.organizer_roots, Path::new(&op.dst_path))
    else {
        return Ok(false);
    };
    if dst_sha != sha {
        return Ok(false);
    }
    if path == keep_str {
        store.commit_displaced_db(dfid, &op.dst_path)?;
    } else if path != op.dst_path {
        return Ok(false);
    }
    store.mark_op_failed(op.id, &reason)?;
    Ok(true)
}

/// Runs the DB-only reconciliation for every op of a manifest. An error in one op is logged and
/// skipped (N11). If it cleared the last pending link of a manifest left `failed` by a rollback
/// (some op `reverted`, none open), the status is recomputed (O2).
fn reconcile_displaced_db_manifest(
    store: &SqliteOrganizeStore<'_>,
    roots: &AuthorizedRoots,
    manifest_id: i64,
) -> Result<(), RuntimeError> {
    let Some((manifest, ops)) = store.get_manifest(manifest_id)? else {
        return Ok(());
    };
    let mut changed = false;
    for op in &ops {
        match reconcile_displaced_db(store, roots, op) {
            Ok(c) => changed |= c,
            Err(e @ RuntimeError::InjectedCrash(_)) => return Err(e),
            Err(e) => log_organizer_event("organizer_reconcile_blocked", op, e.sanitized_code()),
        }
    }
    if changed && manifest.status == "failed" {
        if let Some((_, fresh)) = store.get_manifest(manifest_id)? {
            let rolled = fresh.iter().any(|o| o.status == "reverted");
            let open = fresh.iter().any(|o| {
                matches!(
                    o.status.as_str(),
                    "done" | "rolling_back" | "planned" | "moving"
                )
            });
            if rolled && !open {
                let status = settle_rollback_status(&fresh);
                if status != "failed" {
                    store.set_manifest_status(manifest_id, status, None)?;
                }
            }
        }
    }
    Ok(())
}

/// True when the book itself (not an occupant) is at dst, i.e. a rollback-failed op: those keep
/// the regular rollback path. Decided by the stored SHA-256 of the op.
fn book_is_at_dst(roots: &AuthorizedRoots, op: &OrganizeOpRecord) -> bool {
    match (
        compute_sha256_anchored(&roots.organizer_roots, Path::new(&op.dst_path)),
        op.src_sha256.as_deref(),
    ) {
        (Ok(actual), Some(expected)) => actual == expected,
        (Err(RuntimeError::NotFound), _) => false,
        (Err(e), _) => {
            // O3: unreadable dst is treated as "not the book" (safe side) but is recorded.
            log_organizer_event("organizer_dst_unreadable", op, e.sanitized_code());
            false
        }
        _ => false,
    }
}

/// True unless the displaced occupant is provably still at dst: a link whose `.mai.keep` file
/// exists (or cannot be proven absent) means the occupant is out of place and the links must be
/// kept (FailOpSafe requires the occupant at dst or no occupant).
fn occupant_displaced(roots: &AuthorizedRoots, op: &OrganizeOpRecord) -> bool {
    let Some(keep) = op.displaced_keep_path.as_deref() else {
        return false;
    };
    let Ok((root, comps)) = roots.validate_organizer_path(Path::new(keep)) else {
        return true;
    };
    let Some((name, dirs)) = comps.split_last() else {
        return true;
    };
    match open_dir_anchored(root, dirs, false) {
        Ok(dir) => !matches!(
            fstatat_regular_nofollow(dir.as_raw_fd(), name),
            Err(RuntimeError::NotFound)
        ),
        Err(RuntimeError::NotFound) => false,
        Err(e) => {
            log_organizer_event("organizer_keep_unreadable", op, e.sanitized_code());
            true
        }
    }
}

fn reload_op(
    store: &SqliteOrganizeStore<'_>,
    manifest_id: i64,
    op_id: i64,
) -> Result<OrganizeOpRecord, RuntimeError> {
    store
        .get_manifest(manifest_id)?
        .and_then(|(_, ops)| ops.into_iter().find(|o| o.id == op_id))
        .ok_or(RuntimeError::NotFound)
}

/// Step 0 of `BootReconcileApply` (4b): only `unlinkat` when ALL THREE fields
/// (`staging_tmp_path`, `staging_tmp_dev`, `staging_tmp_ino`) are non-null AND match
/// the authorized directory + `(st_dev, st_ino)` + `S_ISREG`. Otherwise preserve physical file.
fn cleanup_verified_staging_tmp(
    store: &SqliteOrganizeStore<'_>,
    roots: &AuthorizedRoots,
    op: &OrganizeOpRecord,
) -> Result<(), RuntimeError> {
    if !matches!(op.status.as_str(), "moving" | "rolling_back" | "failed") {
        return Ok(());
    }
    let has_any = op.staging_tmp_path.is_some()
        || op.staging_tmp_dev.is_some()
        || op.staging_tmp_ino.is_some();
    if !has_any {
        return Ok(());
    }

    if let (Some(tmp_path_str), Some(dev), Some(ino)) = (
        op.staging_tmp_path.as_deref(),
        op.staging_tmp_dev,
        op.staging_tmp_ino,
    ) {
        let tmp_path = Path::new(tmp_path_str);
        // S-F: the staging directory is the one the operation direction expects: the destination
        // directory for an apply (`moving`), the SOURCE directory for a rollback
        // (`rolling_back`; it may be in a source root disjoint from the organizer roots). A `failed`
        // op may carry either. Anything else is preserved, and the exact (path, dev, ino) triple is
        // required in the expected directory.
        let dst_parent = Path::new(&op.dst_path).parent();
        let src_parent = Path::new(&op.src_path).parent();
        let expected_ok = match op.status.as_str() {
            "moving" => tmp_path.parent() == dst_parent,
            "rolling_back" => tmp_path.parent() == src_parent,
            _ => tmp_path.parent() == dst_parent || tmp_path.parent() == src_parent,
        };
        if expected_ok {
            if let Ok((auth_root, comps)) = roots.validate_any_path(tmp_path) {
                if let Some((tmp_name, dir_comps)) = comps.split_last() {
                    if let Ok(dir_fd) = open_dir_anchored(auth_root, dir_comps, false) {
                        if let Ok(st) = fstatat_regular_nofollow(dir_fd.as_raw_fd(), tmp_name) {
                            if st.dev == dev as u64 && st.ino == ino as u64 {
                                let _ = unlinkat_verified(
                                    dir_fd.as_raw_fd(),
                                    tmp_name,
                                    dev as u64,
                                    ino as u64,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    // Always clear logical reference; physical file was preserved if any field was NULL or mismatched
    store.clear_op_staging_tmp(op.id)?;
    Ok(())
}

fn reconcile_applying_op(
    store: &SqliteOrganizeStore<'_>,
    roots: &AuthorizedRoots,
    op: &OrganizeOpRecord,
) -> Result<(), RuntimeError> {
    cleanup_verified_staging_tmp(store, roots, op)?;

    // Step 1: Commit displaced DB if .mai.keep exists and displaced_file_id still points to dst
    if let (Some(dfid), Some(keep_path)) = (op.displaced_file_id, op.displaced_keep_path.as_deref())
    {
        if let Ok((auth_root, comps)) = roots.validate_organizer_path(Path::new(keep_path)) {
            if let Some((kname, kdirs)) = comps.split_last() {
                if let Ok(kdir) = open_dir_anchored(auth_root, kdirs, false) {
                    if fstatat_regular_nofollow(kdir.as_raw_fd(), kname).is_ok() {
                        if let Some(cur_path) = store.get_file_path_by_id(dfid)? {
                            if cur_path == op.dst_path {
                                store.commit_displaced_db(dfid, keep_path)?;
                            }
                        }
                    }
                }
            }
        }
    }

    let src = Path::new(&op.src_path);
    let dst = Path::new(&op.dst_path);

    let src_hash = compute_sha256_anchored(&roots.source_roots, src)
        .or_else(|_| compute_sha256_anchored(&roots.organizer_roots, src))
        .ok();
    let dst_hash = compute_sha256_anchored(&roots.organizer_roots, dst).ok();

    match (src_hash, dst_hash) {
        (Some(sh), Some(dh)) => {
            if Some(sh.as_str()) == op.src_sha256.as_deref() && sh == dh {
                // Step 2: crash post-EXDEV copy/move; unlink src cleanly then commit done
                let (auth_root, comps) = roots.validate_any_path(src)?;
                let (sname, sdirs) = comps
                    .split_last()
                    .ok_or(RuntimeError::PathTraversalOrSymlink)?;
                let sdir = open_dir_anchored(auth_root, sdirs, false)?;
                let st = fstatat_regular_nofollow(sdir.as_raw_fd(), sname)?;
                unlinkat_verified(sdir.as_raw_fd(), sname, st.dev, st.ino)?;
                store.commit_op_done(op.id, op.edition_id, &op.src_path, &op.dst_path, &dh)?;
            } else if Some(sh.as_str()) == op.src_sha256.as_deref() {
                // BootReconcileApply fall-through: src is the book and dst is a different file
                // (the occupant was not displaced yet): nothing moved, back to `planned`.
                store.mark_op_planned(op.id)?;
            } else {
                store.mark_op_failed_keep_links(op.id, "crash_conflict_both_present")?;
            }
        }
        (None, Some(dh)) => {
            if op
                .src_sha256
                .as_deref()
                .is_none_or(|expected| expected == dh)
            {
                store.commit_op_done(op.id, op.edition_id, &op.src_path, &op.dst_path, &dh)?;
            } else {
                store.mark_op_failed_keep_links(op.id, "crash_conflict_dst_hash_mismatch")?;
            }
        }
        (Some(_), None) => {
            store.mark_op_planned(op.id)?;
        }
        (None, None) => {
            store.mark_op_failed_keep_links(op.id, "src_and_dst_missing_after_crash")?;
        }
    }

    Ok(())
}

fn reconcile_rolling_back_op(
    store: &SqliteOrganizeStore<'_>,
    roots: &AuthorizedRoots,
    op: &OrganizeOpRecord,
) -> Result<(), RuntimeError> {
    cleanup_verified_staging_tmp(store, roots, op)?;

    let src = Path::new(&op.src_path);
    let dst = Path::new(&op.dst_path);
    let src_present = compute_sha256_anchored(&roots.source_roots, src)
        .or_else(|_| compute_sha256_anchored(&roots.organizer_roots, src))
        .ok();
    let dst_present = compute_sha256_anchored(&roots.organizer_roots, dst).ok();

    // Both copies of the book (EXDEV: tmp renamed to src, dst not unlinked yet): finish the unlink.
    let mut dst_present = dst_present;
    if src_present.is_some()
        && op.src_sha256.is_some()
        && dst_present.as_deref() == op.src_sha256.as_deref()
        && src_present.as_deref() == op.src_sha256.as_deref()
    {
        let (droot, dcomps) = roots.validate_organizer_path(dst)?;
        let (dname, ddirs) = dcomps
            .split_last()
            .ok_or(RuntimeError::PathTraversalOrSymlink)?;
        let ddir = open_dir_anchored(droot, ddirs, false)?;
        let st = fstatat_regular_nofollow(ddir.as_raw_fd(), dname)?;
        unlinkat_verified(ddir.as_raw_fd(), dname, st.dev, st.ino)?;
        dst_present = None;
    }

    if src_present.is_some() && dst_present.as_deref() != op.src_sha256.as_deref() {
        // RestoreDisplacedFromKeep, with or without a catalogue record (N10): the `.keep` is given
        // back BEFORE `commit_op_reverted` clears the links, whenever it is not provably absent.
        if let Some(keep_path) = op.displaced_keep_path.as_deref() {
            if occupant_displaced(roots, op) {
                if dst_present.is_some() {
                    // O1: dst holds another file: never confirm; keep the links.
                    store
                        .mark_op_failed_keep_links(op.id, "rollback_dst_occupied_by_other_file")?;
                    return Ok(());
                }
                let keep = Path::new(keep_path);
                let (kroot, kcomps) = roots.validate_organizer_path(keep)?;
                let (kname, kdirs) = kcomps
                    .split_last()
                    .ok_or(RuntimeError::PathTraversalOrSymlink)?;
                let kdir = open_dir_anchored(kroot, kdirs, false)?;
                let (droot, dcomps) = roots.validate_organizer_path(dst)?;
                let (dname, ddirs) = dcomps
                    .split_last()
                    .ok_or(RuntimeError::PathTraversalOrSymlink)?;
                let ddir = open_dir_anchored(droot, ddirs, false)?;
                // N8: identity pinned; on mismatch nothing moves, links stay, op stays rolling_back.
                let expected = occupant_expected_sha(store, op)?;
                move_keep_pinned(
                    kdir.as_raw_fd(),
                    kname,
                    ddir.as_raw_fd(),
                    dname,
                    expected.as_deref(),
                )?;
            }
        }
        store.commit_op_reverted(
            op.id,
            op.edition_id,
            &op.src_path,
            &op.dst_path,
            op.displaced_file_id,
        )?;
    } else if src_present.is_none() && dst_present.is_some() {
        // BootReconcileRollback `ELSE UNCHANGED`: the file was never moved back (or the EXDEV
        // copy failed). Keep `rolling_back` WITH the displaced links; the rollback is resumed.
    } else if src_present.is_some() {
        // src exists but is not the book while dst holds it (or both hashes unrelated):
        // never overwrite; keep the links for manual recovery.
        store.mark_op_failed_keep_links(op.id, "rollback_src_occupied_by_other_file")?;
    } else {
        // Neither copy exists: nothing can be proven. Keep the links for manual recovery.
        store.mark_op_failed_keep_links(op.id, "rollback_src_and_dst_missing")?;
    }

    Ok(())
}

/// Classification of a failed single-op step (O1): only `Safe` allows `mark_op_failed`
/// (`FailOpSafe`: disk provably intact). `Unsettled` leaves the op `moving`/`rolling_back` and the
/// manifest `applying`/`rolling_back` so `boot_reconcile`/resume can finish it; `Crash` is injected.
#[derive(Debug)]
enum OpFailure {
    Safe(RuntimeError),
    Unsettled(RuntimeError),
    Crash(RuntimeError),
}

impl OpFailure {
    fn safe(e: RuntimeError) -> Self {
        match e {
            RuntimeError::InjectedCrash(_) => Self::Crash(e),
            e => Self::Safe(e),
        }
    }

    fn touched(e: RuntimeError) -> Self {
        match e {
            RuntimeError::InjectedCrash(_) => Self::Crash(e),
            e => Self::Unsettled(e),
        }
    }
}

pub fn apply_manifest(
    pool: &DbPool,
    roots: &AuthorizedRoots,
    op_lock: &OperationLock,
    watcher: Option<&WatcherManager>,
    manifest_id: i64,
    statuses: Option<&[&str]>,
) -> Result<ApplySummary, RuntimeError> {
    let _op_guard = op_lock.acquire_blocking();
    let store = SqliteOrganizeStore::new(pool);
    reconcile_displaced_db_manifest(&store, roots, manifest_id)?;

    let (manifest, ops) = store
        .get_manifest(manifest_id)?
        .ok_or(RuntimeError::NotFound)?;

    // StartApply precondition (Organizer.tla): only `preview` or `failed`; `applying` is the
    // resume of an interrupted apply (BootReconcileResumeApply).
    let resuming = manifest.status == "applying";
    if !matches!(manifest.status.as_str(), "preview" | "failed" | "applying") {
        return Err(RuntimeError::InvalidInput);
    }
    // A manifest that was (partly) rolled back cannot be re-applied: it would close `applied`
    // with `reverted` ops (ManifestConsistency). Re-preview instead.
    if ops
        .iter()
        .any(|o| matches!(o.status.as_str(), "reverted" | "rolling_back"))
    {
        return Err(RuntimeError::InvalidInput);
    }

    // Revalidate manifest.root against authorized organizer_roots
    let (auth_mroot, rel_mroot) = roots.validate_organizer_path(Path::new(&manifest.root))?;
    let _ = open_dir_anchored(auth_mroot, &rel_mroot, true)?;

    let mut pause_guard = watcher.map(|w| w.pause_for_operation(roots.clone()));
    if resuming && manifest.watcher_state.as_deref() == Some("running") {
        if let Some(g) = pause_guard.as_mut() {
            g.also_restore_if(true);
        }
    }
    if resuming {
        // Keep the `watcher_state` saved by the interrupted run.
        store.set_manifest_status(manifest_id, "applying", None)?;
    } else {
        let watcher_state = if pause_guard.as_ref().is_some_and(|g| g.should_restore) {
            "running"
        } else {
            "stopped"
        };
        store.set_manifest_status(manifest_id, "applying", Some(watcher_state))?;
    }
    failpoints::check("organize_after_start_apply")?;

    let allowed: Vec<&str> = statuses
        .map(|s| s.to_vec())
        .unwrap_or_else(|| vec!["planned", "failed"]);
    let mut summary = ApplySummary::default();

    for op in ops {
        if op.status == "skipped" {
            summary.skipped += 1;
            continue;
        }
        let mut op = op;
        if is_rollback_failed(&op) {
            continue; // retried by `rollback`, never selected by `apply` (N5)
        }
        if op.status == "moving" {
            // BootReconcileApply for an op left in flight by a previous run.
            if !soften(&op, reconcile_applying_op(&store, roots, &op))? {
                summary.failed += 1; // blocked: the op stays `moving`, the manifest `applying`
                continue;
            }
            op = reload_op(&store, manifest_id, op.id)?;
            match op.status.as_str() {
                "done" => {
                    summary.done += 1;
                    continue;
                }
                "failed" => {
                    summary.failed += 1;
                    continue;
                }
                "planned" => {}
                _ => continue,
            }
        } else if !allowed.contains(&op.status.as_str()) {
            if op.status == "planned" {
                // Not selected by `--status`: closed as `skipped` so the manifest can reach a
                // terminal state (Python leaves them `planned` and still reports `applied`).
                store.mark_op_skipped(op.id, "not_selected")?;
                summary.skipped += 1;
            }
            continue;
        }

        match apply_single_op(&store, roots, &op) {
            Ok(true) => summary.done += 1,
            Ok(false) => summary.skipped += 1,
            Err(OpFailure::Crash(e)) => return Err(e),
            Err(OpFailure::Unsettled(e)) => {
                // Crash + BootReconcileApply done here, under the lock and before the watcher is
                // restored, so no ingestion can run against a half-applied batch (N2).
                let cur = reload_op(&store, manifest_id, op.id)?;
                if cur.status == "moving"
                    && !soften(&cur, reconcile_applying_op(&store, roots, &cur))?
                {
                    summary.failed += 1; // blocked: stays `moving` (resumable), manifest `applying`
                    continue;
                }
                match reload_op(&store, manifest_id, op.id)?.status.as_str() {
                    "done" => summary.done += 1,
                    "planned" => {
                        // Disk intact but the occupant may sit in `.mai.keep`: give it back
                        // (FailOpSafe exact); if that cannot be done keep the links (N6).
                        let fresh = reload_op(&store, manifest_id, op.id)?;
                        let restored = restore_displaced_to_dst(&store, roots, &fresh).is_ok();
                        if restored && !occupant_displaced(roots, &fresh) {
                            store.mark_op_failed(op.id, e.organize_reason())?;
                        } else {
                            store.mark_op_failed_keep_links(op.id, e.organize_reason())?;
                        }
                        summary.failed += 1;
                    }
                    _ => summary.failed += 1,
                }
            }
            Err(OpFailure::Safe(err)) => {
                // Links are cleared only if the occupant is provably still at dst (N5).
                let cur = reload_op(&store, manifest_id, op.id)?;
                if occupant_displaced(roots, &cur) {
                    let _ = store.mark_op_failed_keep_links(op.id, err.organize_reason());
                } else {
                    let _ = store.mark_op_failed(op.id, err.organize_reason());
                }
                summary.failed += 1;
            }
        }
    }

    let (_, final_ops) = store
        .get_manifest(manifest_id)?
        .ok_or(RuntimeError::NotFound)?;
    let final_status = settle_apply_status(&final_ops);
    if final_status != "applying" {
        store.set_manifest_status(manifest_id, final_status, None)?;
    }
    drop(pause_guard);
    Ok(summary)
}

fn apply_single_op(
    store: &SqliteOrganizeStore<'_>,
    roots: &AuthorizedRoots,
    op: &OrganizeOpRecord,
) -> Result<bool, OpFailure> {
    let src = Path::new(&op.src_path);
    let dst = Path::new(&op.dst_path);
    let pre = OpFailure::safe;
    if store.touches_original(&op.src_path, &op.dst_path).map_err(|e| pre(e.into()))? {
        return Err(pre(RuntimeError::ForbiddenRoot));
    }

    let (src_auth_root, src_comps) = roots.validate_any_path(src).map_err(pre)?;
    let (src_name, src_dir_comps) = src_comps
        .split_last()
        .ok_or(RuntimeError::PathTraversalOrSymlink)
        .map_err(pre)?;
    let src_dir_fd = open_dir_anchored(src_auth_root, src_dir_comps, false).map_err(pre)?;
    let (mut src_file, src_ident) =
        openat_regular_readonly(src_dir_fd.as_raw_fd(), src_name).map_err(pre)?;
    let computed_src_sha = compute_sha256_file(&mut src_file).map_err(pre)?;

    let (dst_auth_root, dst_comps) = roots.validate_organizer_path(dst).map_err(pre)?;
    let (dst_name, dst_dir_comps) = dst_comps
        .split_last()
        .ok_or(RuntimeError::PathTraversalOrSymlink)
        .map_err(pre)?;
    let dst_dir_fd = open_dir_anchored(dst_auth_root, dst_dir_comps, true).map_err(pre)?;

    // Check if destination already exists
    let mut displaced_fid: Option<i64> = op.displaced_file_id;
    let mut displaced_keep: Option<String> = op.displaced_keep_path.clone();
    let mut need_displace_fs = false;
    let mut dst_ident_before = None;
    if let Ok(dst_ident) = fstatat_regular_nofollow(dst_dir_fd.as_raw_fd(), dst_name) {
        let dst_sha = compute_sha256_anchored(&roots.organizer_roots, dst).map_err(pre)?;
        if dst_sha == computed_src_sha {
            store
                .mark_op_skipped(op.id, "duplicate_destination")
                .map_err(|e| pre(e.into()))?;
            return Ok(false);
        }
        if let Some((fid, _, _)) = store
            .find_file_by_path(&op.dst_path)
            .map_err(|e| pre(e.into()))?
        {
            displaced_fid = Some(fid);
        }
        displaced_keep = Some(format!("{}.mai.keep.{}", op.dst_path, op.id));
        need_displace_fs = true;
        dst_ident_before = Some(dst_ident);
    }

    // Step 1: MarkMoving. A failure here leaves the op untouched (still planned/failed).
    store
        .mark_op_moving(op.id, displaced_fid, displaced_keep.as_deref())
        .map_err(|e| pre(e.into()))?;

    // From here on the disk may change: errors are only `Safe` if the disk is provably intact.
    let mut tmp_created = false;
    let steps = apply_moving_steps(
        store,
        op,
        &MovingCtx {
            src_file: &src_file,
            src_dir_fd: src_dir_fd.as_raw_fd(),
            src_name,
            src_ident,
            dst_dir_fd: dst_dir_fd.as_raw_fd(),
            dst_name,
            dst,
            computed_src_sha: &computed_src_sha,
            displaced_fid,
            displaced_keep: displaced_keep.as_deref(),
            need_displace_fs,
        },
        &mut tmp_created,
    );
    match steps {
        Ok(()) => Ok(true),
        Err(RuntimeError::InjectedCrash(p)) => {
            Err(OpFailure::Crash(RuntimeError::InjectedCrash(p)))
        }
        Err(e) => {
            let intact = !tmp_created
                && fstatat_regular_nofollow(src_dir_fd.as_raw_fd(), src_name)
                    .is_ok_and(|s| s.dev == src_ident.dev && s.ino == src_ident.ino)
                && match (need_displace_fs, dst_ident_before) {
                    (true, Some(before)) => {
                        fstatat_regular_nofollow(dst_dir_fd.as_raw_fd(), dst_name)
                            .is_ok_and(|s| s.dev == before.dev && s.ino == before.ino)
                            && displaced_keep.as_deref().is_some_and(|k| {
                                split_parent_and_name(Path::new(k)).is_ok_and(|(_, kn)| {
                                    matches!(
                                        fstatat_regular_nofollow(dst_dir_fd.as_raw_fd(), &kn),
                                        Err(RuntimeError::NotFound)
                                    )
                                })
                            })
                    }
                    _ => matches!(
                        fstatat_regular_nofollow(dst_dir_fd.as_raw_fd(), dst_name),
                        Err(RuntimeError::NotFound)
                    ),
                };
            if intact {
                Err(OpFailure::Safe(e))
            } else {
                Err(OpFailure::touched(e))
            }
        }
    }
}

struct MovingCtx<'a> {
    /// S-E: the already validated (opened + hashed) source; the EXDEV copy reads THIS descriptor.
    src_file: &'a std::fs::File,
    src_dir_fd: std::os::fd::RawFd,
    src_name: &'a str,
    src_ident: crate::fs_anchored::FileIdentity,
    dst_dir_fd: std::os::fd::RawFd,
    dst_name: &'a str,
    dst: &'a Path,
    computed_src_sha: &'a str,
    displaced_fid: Option<i64>,
    displaced_keep: Option<&'a str>,
    need_displace_fs: bool,
}

fn apply_moving_steps(
    store: &SqliteOrganizeStore<'_>,
    op: &OrganizeOpRecord,
    c: &MovingCtx<'_>,
    tmp_created: &mut bool,
) -> Result<(), RuntimeError> {
    let (src_dir_fd, src_name, src_ident) = (c.src_dir_fd, c.src_name, c.src_ident);
    let (dst_dir_fd, dst_name, dst) = (c.dst_dir_fd, c.dst_name, c.dst);
    let computed_src_sha = c.computed_src_sha;
    failpoints::check("organize_after_mark_moving")?;

    // Step 2a & 2b: DisplaceDstToKeepFs -> CommitDisplacedDb
    if c.need_displace_fs {
        if let Some(keep_path_str) = c.displaced_keep {
            let (_, keep_name) = split_parent_and_name(Path::new(keep_path_str))?;
            renameat2_noreplace(dst_dir_fd, dst_name, dst_dir_fd, &keep_name)?;
            failpoints::check("organize_after_displace_fs")?;

            if let Some(dfid) = c.displaced_fid {
                store.commit_displaced_db(dfid, keep_path_str)?;
                failpoints::check("organize_after_displace_db")?;
            }
        }
    }

    // Step 3: MoveDirect or EXDEV
    match try_same_fs_noreplace(src_dir_fd, src_name, dst_dir_fd, dst_name, src_ident)? {
        SameFsMove::Moved => {
            failpoints::check("organize_after_move_before_commit")?;
        }
        SameFsMove::Exdev => {
            let (dst_parent, _) = split_parent_and_name(dst)?;
            let tmp_name = format!(
                ".{dst_name}.mai.tmp.{}.{}.{}",
                op.manifest_id,
                op.id,
                Uuid::new_v4().simple()
            );
            let tmp_full = dst_parent.join(&tmp_name);
            let tmp_full_str = tmp_full.to_string_lossy().into_owned();

            // Persist staging_tmp_path BEFORE O_CREAT | O_EXCL
            store.set_op_staging_tmp_path(op.id, &tmp_full_str)?;
            *tmp_created = true;

            let (mut tmp_file, tmp_ident) = create_exclusive_tmp(dst_dir_fd, &tmp_name)?;
            failpoints::check("organize_after_tmp_path_pre_inode")?;

            // Persist staging_tmp_dev and staging_tmp_ino immediately before copying
            store.set_op_staging_tmp_identity(op.id, tmp_ident.dev as i64, tmp_ident.ino as i64)?;

            // S-E: copy from the validated descriptor, not from a reopened name.
            let mut validated_src = c.src_file.try_clone().map_err(|_| RuntimeError::Io)?;
            std::io::Seek::seek(&mut validated_src, std::io::SeekFrom::Start(0))
                .map_err(|_| RuntimeError::Io)?;
            copy_fd_to_tmp_verified(&mut validated_src, &mut tmp_file, Some(computed_src_sha))?;
            drop(tmp_file);
            failpoints::check("organize_after_exdev_copy_tmp")?;

            // Validate tmp identity before renameat2
            let cur_tmp = fstatat_regular_nofollow(dst_dir_fd, &tmp_name)?;
            if cur_tmp.dev != tmp_ident.dev || cur_tmp.ino != tmp_ident.ino {
                return Err(RuntimeError::UnexpectedConcurrentInodeChange);
            }

            renameat2_noreplace(dst_dir_fd, &tmp_name, dst_dir_fd, dst_name)?;
            failpoints::check("organize_after_exdev_move_dst")?;

            unlinkat_verified(src_dir_fd, src_name, src_ident.dev, src_ident.ino)?;
            failpoints::check("organize_after_move_before_commit")?;
        }
    }

    // Step 4: CommitOpDone
    store.commit_op_done(
        op.id,
        op.edition_id,
        &op.src_path,
        &op.dst_path,
        computed_src_sha,
    )?;
    failpoints::check("organize_after_commit_op_done")?;
    Ok(())
}

pub fn rollback_manifest(
    pool: &DbPool,
    roots: &AuthorizedRoots,
    op_lock: &OperationLock,
    watcher: Option<&WatcherManager>,
    manifest_id: i64,
) -> Result<RollbackSummary, RuntimeError> {
    let _op_guard = op_lock.acquire_blocking();
    let store = SqliteOrganizeStore::new(pool);
    reconcile_displaced_db_manifest(&store, roots, manifest_id)?;

    let (manifest, ops) = store
        .get_manifest(manifest_id)?
        .ok_or(RuntimeError::NotFound)?;

    // StartRollback precondition (Organizer.tla): `applied` or `failed`; `rolling_back` resumes.
    if !matches!(
        manifest.status.as_str(),
        "applied" | "failed" | "rolling_back"
    ) {
        return Err(RuntimeError::InvalidInput);
    }
    let rollbackable = |o: &OrganizeOpRecord| {
        o.status == "done"
            || (o.status == "failed"
                && o.error
                    .as_deref()
                    .is_some_and(|e| e.starts_with("rollback_")))
            || (o.status == "failed" && o.displaced_keep_path.is_some())
    };
    if manifest.status != "rolling_back" && !ops.iter().any(rollbackable) {
        return Err(RuntimeError::InvalidInput); // StartRollback: exists op `done`
    }
    let (auth_mroot, rel_mroot) = roots.validate_organizer_path(Path::new(&manifest.root))?;
    let _ = open_dir_anchored(auth_mroot, &rel_mroot, false)?;

    let mut pause_guard = watcher.map(|w| w.pause_for_operation(roots.clone()));
    if let Some(ref mut g) = pause_guard {
        if manifest.watcher_state.as_deref() == Some("running") {
            g.also_restore_if(true);
        }
    }

    store.set_manifest_status(manifest_id, "rolling_back", None)?;
    let mut summary = RollbackSummary::default();

    for op in ops {
        let mut op = op;
        let mut resume = false;
        // Safety net (N6): an op that failed in the apply with the occupant still in `.mai.keep`
        // and dst empty gets its occupant back; the manifest never closes `rolled_back` otherwise.
        if op.status == "failed"
            && op.displaced_keep_path.is_some()
            && !book_is_at_dst(roots, &op)
            && occupant_displaced(roots, &op)
        {
            match restore_displaced_to_dst(&store, roots, &op) {
                Ok(_) if !occupant_displaced(roots, &op) => {
                    // Neutral reason: a previous `rollback_*` error must not keep the manifest `failed`.
                    store.mark_op_failed(op.id, "occupant_restored_after_apply_failure")?;
                }
                _ => {
                    store.mark_op_failed_keep_links(op.id, "rollback_restore_displaced_failed")?;
                    summary.failed += 1;
                }
            }
            continue;
        }
        if op.status == "rolling_back" {
            if !soften(&op, reconcile_rolling_back_op(&store, roots, &op))? {
                summary.failed += 1; // blocked: stays `rolling_back`, manifest `rolling_back`
                continue;
            }
            op = reload_op(&store, manifest_id, op.id)?;
            match op.status.as_str() {
                "reverted" => {
                    summary.reverted += 1;
                    continue;
                }
                "failed" => {
                    summary.failed += 1;
                    continue;
                }
                // File still at dst: resume the rollback of this op (model: ELSE UNCHANGED).
                "rolling_back" => resume = true,
                _ => continue,
            }
        } else if op.status != "done"
            && !(op.status == "failed"
                && op
                    .error
                    .as_deref()
                    .is_some_and(|e| e.starts_with("rollback_")))
        {
            continue;
        }
        match rollback_single_op(&store, roots, &op, resume) {
            Ok(()) => summary.reverted += 1,
            Err(OpFailure::Crash(e)) => return Err(e),
            Err(OpFailure::Unsettled(_)) => {
                // Crash + BootReconcileRollback in place, under the lock (N2).
                let cur = reload_op(&store, manifest_id, op.id)?;
                if cur.status == "rolling_back"
                    && !soften(&cur, reconcile_rolling_back_op(&store, roots, &cur))?
                {
                    summary.failed += 1; // blocked: stays `rolling_back` (resumable)
                    continue;
                }
                let fresh = reload_op(&store, manifest_id, op.id)?;
                match fresh.status.as_str() {
                    "reverted" => summary.reverted += 1,
                    "rolling_back" => {
                        // Not returned to src: record it, keep the links; a later rollback retries.
                        store.mark_op_failed_keep_links(op.id, "rollback_unsettled")?;
                        summary.failed += 1;
                    }
                    _ => summary.failed += 1,
                }
            }
            Err(OpFailure::Safe(err)) => {
                let reason = format!("rollback_{}", err.organize_reason());
                let _ = store.mark_op_failed_keep_links(op.id, &reason);
                summary.failed += 1;
            }
        }
    }

    let (_, final_ops) = store
        .get_manifest(manifest_id)?
        .ok_or(RuntimeError::NotFound)?;
    store.set_manifest_status(manifest_id, settle_rollback_status(&final_ops), None)?;
    drop(pause_guard);
    Ok(summary)
}

fn rollback_single_op(
    store: &SqliteOrganizeStore<'_>,
    roots: &AuthorizedRoots,
    op: &OrganizeOpRecord,
    resume: bool,
) -> Result<(), OpFailure> {
    let pre = OpFailure::safe;
    if store.touches_original(&op.src_path, &op.dst_path).map_err(|e| pre(e.into()))? {
        return Err(pre(RuntimeError::ForbiddenRoot));
    }
    let src = Path::new(&op.src_path);
    let dst = Path::new(&op.dst_path);

    let (dst_auth_root, dst_comps) = roots.validate_organizer_path(dst).map_err(pre)?;
    let (dst_name, dst_dir_comps) = dst_comps
        .split_last()
        .ok_or(RuntimeError::PathTraversalOrSymlink)
        .map_err(pre)?;
    let dst_dir_fd = open_dir_anchored(dst_auth_root, dst_dir_comps, false).map_err(pre)?;
    let (dst_file, dst_ident) =
        openat_regular_readonly(dst_dir_fd.as_raw_fd(), dst_name).map_err(pre)?;

    let (src_auth_root, src_comps) = roots.validate_any_path(src).map_err(pre)?;
    let (src_name, src_dir_comps) = src_comps
        .split_last()
        .ok_or(RuntimeError::PathTraversalOrSymlink)
        .map_err(pre)?;
    let src_dir_fd = open_dir_anchored(src_auth_root, src_dir_comps, true).map_err(pre)?;

    // Never overwrite existing src_path
    if fstatat_regular_nofollow(src_dir_fd.as_raw_fd(), src_name).is_ok() {
        return Err(OpFailure::Safe(RuntimeError::AlreadyExists));
    }

    if !resume {
        store
            .mark_op_rolling_back(op.id)
            .map_err(|e| pre(e.into()))?;
    }
    // After this point the disk may change: any non-injected error stays `Unsettled`.
    rollback_moving_steps(
        store,
        roots,
        op,
        &dst_file,
        dst_dir_fd.as_raw_fd(),
        dst_name,
        dst_ident,
        src_dir_fd.as_raw_fd(),
        src_name,
    )
    .map_err(OpFailure::touched)
}

#[allow(clippy::too_many_arguments)]
fn rollback_moving_steps(
    store: &SqliteOrganizeStore<'_>,
    roots: &AuthorizedRoots,
    op: &OrganizeOpRecord,
    dst_file: &std::fs::File,
    dst_dir_raw: std::os::fd::RawFd,
    dst_name: &str,
    dst_ident: crate::fs_anchored::FileIdentity,
    src_dir_raw: std::os::fd::RawFd,
    src_name: &str,
) -> Result<(), RuntimeError> {
    let src = Path::new(&op.src_path);
    failpoints::check("organize_rollback_after_mark_rolling_back")?;

    // MoveBackToSrc (dst -> src)
    match try_same_fs_noreplace(dst_dir_raw, dst_name, src_dir_raw, src_name, dst_ident)? {
        SameFsMove::Moved => {}
        SameFsMove::Exdev => {
            let (src_parent, _) = split_parent_and_name(src)?;
            let tmp_name = format!(
                ".{src_name}.mai.tmp.{}.{}.{}",
                op.manifest_id,
                op.id,
                Uuid::new_v4().simple()
            );
            let tmp_full = src_parent.join(&tmp_name);
            store.set_op_staging_tmp_path(op.id, &tmp_full.to_string_lossy())?;
            let (mut tmp_file, tmp_ident) = create_exclusive_tmp(src_dir_raw, &tmp_name)?;
            store.set_op_staging_tmp_identity(op.id, tmp_ident.dev as i64, tmp_ident.ino as i64)?;
            // S-E: copy from the validated descriptor opened before the move, not a reopened name.
            let mut validated_dst = dst_file.try_clone().map_err(|_| RuntimeError::Io)?;
            std::io::Seek::seek(&mut validated_dst, std::io::SeekFrom::Start(0))
                .map_err(|_| RuntimeError::Io)?;
            copy_fd_to_tmp_verified(&mut validated_dst, &mut tmp_file, op.src_sha256.as_deref())?;
            drop(tmp_file);
            failpoints::check("organize_rollback_after_exdev_copy_tmp")?;
            renameat2_noreplace(src_dir_raw, &tmp_name, src_dir_raw, src_name)?;
            unlinkat_verified(dst_dir_raw, dst_name, dst_ident.dev, dst_ident.ino)?;
        }
    }
    failpoints::check("organize_rollback_after_move_src")?;

    // RestoreDisplacedFromKeep
    if let Some(ref keep_path_str) = op.displaced_keep_path {
        let keep = Path::new(keep_path_str);
        let (kroot, kcomps) = roots.validate_organizer_path(keep)?;
        let (kname, kdirs) = kcomps
            .split_last()
            .ok_or(RuntimeError::PathTraversalOrSymlink)?;
        let kdir = open_dir_anchored(kroot, kdirs, false)?;
        match fstatat_regular_nofollow(kdir.as_raw_fd(), kname) {
            Ok(_) => {
                let expected = occupant_expected_sha(store, op)?;
                move_keep_pinned(
                    kdir.as_raw_fd(),
                    kname,
                    dst_dir_raw,
                    dst_name,
                    expected.as_deref(),
                )?;
            }
            // Only a PROVEN absence lets `commit_op_reverted` clear the links.
            Err(RuntimeError::NotFound) => {}
            Err(e) => return Err(e),
        }
        failpoints::check("organize_rollback_after_restore_keep")?;
    }

    failpoints::check("organize_before_commit_reverted")?;
    store.commit_op_reverted(
        op.id,
        op.edition_id,
        &op.src_path,
        &op.dst_path,
        op.displaced_file_id,
    )?;

    Ok(())
}

// Re-export match_in_roots for caller convenience
pub use crate::fs_anchored::match_in_roots as validate_path_in_roots;
