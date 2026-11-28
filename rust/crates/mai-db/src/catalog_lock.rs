//! A0 (spec `rust-backend-migration.md` §A0, item 2; matriz AC-8): proof that the database file is
//! locked. `DbPool::open` and `schema::open_and_init` accept nothing else, so no code in the
//! workspace opens a catalogue database without the lock of `mai_runtime::catalog`.
//!
//! Rust cannot restrict a constructor to another crate, so the only constructor is the
//! `#[doc(hidden)]` [`CatalogLock::__from_catalog`]. It is called only by `mai_runtime::catalog`
//! (and by tests that take a real `flock` themselves); a guard test greps the workspace for it.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use mai_core::ports::PortError;
use rusqlite::Connection;

/// Error text of the identity checks (mapped to the `db_identity_changed` event by the catalog).
pub const IDENTITY_CHANGED: &str = "db_identity_changed";

/// The locked descriptor of the database file (`flock(LOCK_EX)` held) plus its identity. Dropping
/// it releases the lock; owners keep it alive until every connection on the file is closed (AC-9).
#[derive(Debug)]
pub struct CatalogLock {
    fd: OwnedFd,
    path: PathBuf,
    dev: u64,
    ino: u64,
}

impl CatalogLock {
    /// For `mai_runtime::catalog` only: `fd` MUST be the descriptor of the regular file at the
    /// absolute `path`, with `flock(LOCK_EX)` already held, and `dev`/`ino` its `fstat` identity.
    #[doc(hidden)]
    pub fn __from_catalog(fd: OwnedFd, path: PathBuf, dev: u64, ino: u64) -> Self {
        Self { fd, path, dev, ino }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn dev_ino(&self) -> (u64, u64) {
        (self.dev, self.ino)
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// AC-8: after SQLite opened `conn` by the real path, and before any write:
    /// `SQLITE_FCNTL_HAS_MOVED` is 0 and `lstat` of the path (the file is not opened) has the
    /// `dev`/`ino` of the locked descriptor.
    pub fn verify_connection(&self, conn: &Connection) -> Result<(), PortError> {
        let mut moved: std::os::raw::c_int = -1;
        // SAFETY: `conn.handle()` is the live `sqlite3*` of `conn`, which outlives the call; the
        // schema name is a NUL-terminated literal and `moved` is a valid `int` the call writes.
        let rc = unsafe {
            rusqlite::ffi::sqlite3_file_control(
                conn.handle(),
                c"main".as_ptr(),
                rusqlite::ffi::SQLITE_FCNTL_HAS_MOVED,
                (&mut moved as *mut std::os::raw::c_int).cast(),
            )
        };
        if rc != rusqlite::ffi::SQLITE_OK || moved != 0 {
            return Err(PortError::Conflict(IDENTITY_CHANGED.into()));
        }
        self.verify_path_identity()
    }

    /// `lstat` of the path (never opens it) has the identity of the locked descriptor.
    pub fn verify_path_identity(&self) -> Result<(), PortError> {
        match std::fs::symlink_metadata(&self.path) {
            Ok(m) if m.file_type().is_file() && m.dev() == self.dev && m.ino() == self.ino => Ok(()),
            _ => Err(PortError::Conflict(IDENTITY_CHANGED.into())),
        }
    }
}
