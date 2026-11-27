//! Runtime: watcher, ingestion, task queue and organizer.
//!
//! Known limits of the organizer recovery (Organizer.tla correspondence, F0 evidence only):
//! - Recovery that itself fails for ONE op (identity refused, UNIQUE(path) conflict, I/O error,
//!   even a storage error of that op) never aborts the process: it becomes a sanitized
//!   `organizer_reconcile_blocked` event, the op stays as it was (`moving`/`rolling_back`) and its
//!   manifest stays NON-TERMINAL (or `failed`), never `rolled_back`, with the ingestion no longer
//!   excluded (a documented extension of the model). `soften` (organizer.rs) deliberately absorbs
//!   `RuntimeError::Storage` too: a per-op constraint violation is reported as `Storage` and must
//!   not stop the boot (N11); a REAL database outage still surfaces, because the very next
//!   `get_manifest(..)?`/settle step of the same pass propagates it. Only an injected crash
//!   (tests) propagates from `soften`.
//! - An op that fails in the apply after displacing its occupant gets the occupant GIVEN BACK to
//!   dst in the same reconciliation (exact `FailOpSafe`). Only if that give-back cannot be proven
//!   or done does the op stay `failed` with the occupant in `.mai.keep` and its links kept (an
//!   EXTENSION of the model): `apply` may retry it, and `rollback` restores the occupant itself
//!   (safety net) and never closes `rolled_back` while an occupant is left in `.mai.keep` or a
//!   link is unreconciled. A crash between the disk rename and the catalogue update of that
//!   give-back is repaired by a DB-only, idempotent step (boot and the start of every
//!   `apply`/`rollback`). All `.mai.keep` returns pin the file identity `(dev, ino)` + SHA-256
//!   from the descriptor to the `renameat2`; a catalogued occupant without stored SHA is refused.
//! - The error of ONE op during `boot_reconcile` or the reconciliation at the start of
//!   `apply`/`rollback` (e.g. a `.keep` edited by the user: SHA or inode differs) never aborts
//!   the process nor the other ops/manifests: the op stays as it is (`rolling_back`/`moving`,
//!   resumable), a sanitized `organizer_reconcile_blocked` event (ids + code, no path) is logged
//!   and the manifest stays non-terminal or `failed`, never `rolled_back`. Fixing the file and
//!   running `rollback`/`apply` again resumes it. Occupants WITHOUT a catalogue record are
//!   returned too (identity pinned by inode only: there is no stored SHA to compare).
//! - Crashes are simulated with `abort`/`_exit` only; SIGKILL and power loss (fsync durability)
//!   were not tested and are outside the model.
//! - Resuming after a boot reconcile depends on a user action (new `apply`/`rollback`).
//! - Ops not selected by `apply --status` are closed as `skipped` (`not_selected`).
//! - A manifest with `reverted`/`rolling_back` ops cannot be applied again; re-run `preview`.

pub mod catalog;
pub mod disk_delete;
pub mod error;
pub mod failpoints;
pub mod fs_anchored;
pub mod ingest;
pub mod lock;
pub mod organizer;
pub mod protection;
pub mod queue;
pub mod watcher;

pub use error::RuntimeError;
pub use fs_anchored::{
    open_regular_in_roots, unlink_catalogued_in_roots, unlink_verified_in_roots,
    verify_trusted_dir, AuthorizedRoots, FileIdentity, StagedUploadFile,
};
pub use lock::OperationLock;
pub use queue::{TaskQueueConfig, TaskQueueRuntime};
pub use watcher::WatcherManager;
