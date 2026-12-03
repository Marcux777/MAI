//! A0 — protected opening of catalogue databases (spec `rust-backend-migration.md` §A0, items 1–10;
//! matriz `rust-migration-closure.md` §3.1, AC-1, AC-3–AC-9, AC-13). This is the ONLY way any
//! binary opens a database: `mai_db::DbPool::open` and `mai_db::schema::open_and_init` demand the
//! [`CatalogLock`] built here.
//!
//! Order of an open (nothing is created before step 4 refuses or accepts):
//! 1. `MAI_DB_PATH` present and absolute (`db_path_required`, `db_path_not_absolute`; exit 2);
//! 2. every component opened with `openat2(RESOLVE_NO_SYMLINKS)` (`db_path_symlink`), the folder
//!    owned by the user and not group/other writable (`db_dir_insecure`);
//! 3. the file opened `O_RDONLY|O_NOFOLLOW|O_CLOEXEC` (`--create`: `O_CREAT|O_EXCL`, `0600`), regular,
//!    owned by the user, `nlink == 1` (`db_hardlinked`), not on NFS/SMB (`db_network_fs`), then
//!    `flock(LOCK_EX|LOCK_NB)` on that descriptor (`db_locked`, exit 3);
//! 4. inspection by COPY (the original is never opened by SQLite here) computes `needs`; with
//!    `needs` empty the open runs no DDL; otherwise `MAI_AUTHORIZE_DB_UPGRADE` must equal the token
//!    and `MAI_BACKUP_DIR` be valid (exit 4), and the verified backup + migration of item 6 run in
//!    SQLite's exclusive locking mode.
//!
//! Scope: STRUCTURAL protection only. Normal writes (import, edit, organize, review, social) and
//! the automatic ones (task recovery, organizer reconciliation, queue, watcher) are NOT gated here
//! while the user decision D15 is pending (§A0, item 11).

use std::ffi::CString;
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use mai_db::schema::{self, InitMode};
use mai_db::{CatalogLock, DbPool};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};

// ------------------------------------------------------------------------------------- errors

/// A refusal of the catalogue, reduced to a sanitized event (no path) and an exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogError {
    pub code: &'static str,
    pub exit_code: i32,
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code)
    }
}

impl std::error::Error for CatalogError {}

const fn e(code: &'static str, exit_code: i32) -> CatalogError {
    CatalogError { code, exit_code }
}

pub const DB_PATH_REQUIRED: CatalogError = e("db_path_required", 2);
pub const DB_PATH_NOT_ABSOLUTE: CatalogError = e("db_path_not_absolute", 2);
pub const DB_NOT_FOUND: CatalogError = e("db_not_found", 2);
pub const DB_ALREADY_EXISTS: CatalogError = e("db_already_exists", 2);
pub const DB_PATH_SYMLINK: CatalogError = e("db_path_symlink", 2);
pub const DB_HARDLINKED: CatalogError = e("db_hardlinked", 2);
pub const DB_DIR_INSECURE: CatalogError = e("db_dir_insecure", 2);
pub const DB_NETWORK_FS: CatalogError = e("db_network_fs", 2);
pub const DB_LOCKED: CatalogError = e("db_locked", 3);
pub const DB_UPGRADE_REQUIRES_AUTHORIZATION: CatalogError = e("db_upgrade_requires_authorization", 4);
pub const DB_IDENTITY_MISMATCH: CatalogError = e("db_identity_mismatch", 4);
pub const DB_BACKUP_DIR_IS_DB_DIR: CatalogError = e("db_backup_dir_is_db_dir", 4);
pub const DB_BACKUP_DIR_VOLATILE: CatalogError = e("db_backup_dir_volatile", 4);
pub const DB_BUSY: CatalogError = e("db_busy", 5);
pub const DB_HOT_JOURNAL: CatalogError = e("db_hot_journal", 5);
pub const DB_CHANGED_DURING_BACKUP: CatalogError = e("db_changed_during_backup", 5);
pub const DB_IDENTITY_CHANGED: CatalogError = e("db_identity_changed", 5);
pub const DB_OPEN_IN_PROCESS: CatalogError = e("db_open_in_process", 5);
pub const DB_INSPECTION_FAILED: CatalogError = e("db_inspection_failed", 5);
pub const DB_BACKUP_FAILED: CatalogError = e("db_backup_failed", 5);
pub const DB_MIGRATION_FAILED: CatalogError = e("db_migration_failed", 5);
pub const DB_SCHEMA_SQL_REFUSED: CatalogError = e("db_schema_sql_refused", 6);
pub const DB_OPEN_FAILED: CatalogError = e("db_open_failed", 5);

fn storage(err: mai_core::ports::PortError) -> CatalogError {
    match err {
        mai_core::ports::PortError::Conflict(msg) if msg == mai_db::catalog_lock::IDENTITY_CHANGED => {
            DB_IDENTITY_CHANGED
        }
        _ => DB_OPEN_FAILED,
    }
}

// ------------------------------------------------------------------------------- test hooks

/// Test-only synchronisation points (`test-failpoints` builds; inert otherwise): with
/// `MAI_TEST_CATALOG_POINT=<point>` and `MAI_TEST_CATALOG_DIR=<dir>`, reaching `<point>` creates
/// `<dir>/<point>.reached` and waits (up to 60 s) for `<dir>/<point>.go`, so another process can
/// act exactly there and the test can prove the point was reached.
fn test_point(point: &str) {
    // `MAI_TEST_FAILPOINT=<point>` + `MAI_TEST_FAILPOINT_ACTION=abort|exit`: a REAL crash here
    // (crash tests of AC-4); without an action the injected error is ignored.
    let _ = crate::failpoints::check(point);
    #[cfg(feature = "test-failpoints")]
    {
        let (Ok(p), Ok(dir)) = (
            std::env::var("MAI_TEST_CATALOG_POINT"),
            std::env::var("MAI_TEST_CATALOG_DIR"),
        ) else {
            return;
        };
        if !p.split(',').any(|x| x == point) {
            return;
        }
        let dir = PathBuf::from(dir);
        let _ = std::fs::write(dir.join(format!("{point}.reached")), b"1");
        let deadline = Instant::now() + Duration::from_secs(60);
        while !dir.join(format!("{point}.go")).exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    #[cfg(not(feature = "test-failpoints"))]
    let _ = point;
}

/// `fstatfs` magic of the descriptor; test builds may inject one (`MAI_TEST_FSTATFS_<WHICH>`),
/// because a real NFS/SMB/tmpfs cannot be mounted by an unprivileged test.
fn fs_magic(fd: BorrowedFd<'_>, which: &str) -> Result<i64, CatalogError> {
    #[cfg(feature = "test-failpoints")]
    if let Ok(v) = std::env::var(format!("MAI_TEST_FSTATFS_{which}")) {
        if let Some(n) = v.strip_prefix("0x").and_then(|h| i64::from_str_radix(h, 16).ok()) {
            return Ok(n);
        }
    }
    let _ = which;
    let mut st = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `fd` is an open descriptor borrowed for the call; `st` is a writable `statfs` the
    // kernel fills on success.
    if unsafe { libc::fstatfs(fd.as_raw_fd(), st.as_mut_ptr()) } != 0 {
        return Err(DB_OPEN_FAILED);
    }
    // SAFETY: `fstatfs` returned 0, so `st` is initialized.
    #[allow(clippy::unnecessary_cast)] // `f_type` is not `i64` on every Linux target
    Ok(unsafe { st.assume_init() }.f_type as i64)
}

const NFS_SUPER_MAGIC: i64 = 0x6969;
const SMB_SUPER_MAGIC: i64 = 0x517B;
const CIFS_MAGIC_NUMBER: i64 = 0xFF53_4D42;
const SMB2_MAGIC_NUMBER: i64 = 0xFE53_4D42;
const TMPFS_MAGIC: i64 = 0x0102_1994;

fn is_network_fs(magic: i64) -> bool {
    matches!(magic, NFS_SUPER_MAGIC | SMB_SUPER_MAGIC | CIFS_MAGIC_NUMBER | SMB2_MAGIC_NUMBER)
}

// --------------------------------------------------------------------- path resolution (1–3)

/// Item 1: present and absolute, only normal components.
pub fn validate_db_path(path: &Path) -> Result<PathBuf, CatalogError> {
    if path.as_os_str().is_empty() {
        return Err(DB_PATH_REQUIRED);
    }
    if !path.is_absolute() {
        return Err(DB_PATH_NOT_ABSOLUTE);
    }
    let mut out = PathBuf::from("/");
    let mut normal = 0;
    for c in path.components() {
        match c {
            Component::RootDir => {}
            Component::Normal(n) => {
                out.push(n);
                normal += 1;
            }
            _ => return Err(DB_PATH_NOT_ABSOLUTE),
        }
    }
    if normal == 0 {
        return Err(DB_PATH_NOT_ABSOLUTE);
    }
    Ok(out)
}

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

const RESOLVE_NO_SYMLINKS: u64 = 0x04;

/// `openat2(dir, name, flags, mode, RESOLVE_NO_SYMLINKS)`; `Err(errno)`.
fn openat2(dir: RawFd, name: &str, flags: i32, mode: u32) -> Result<OwnedFd, i32> {
    let c = CString::new(name).map_err(|_| libc::EINVAL)?;
    let how = OpenHow { flags: (flags | libc::O_CLOEXEC) as u64, mode: mode as u64, resolve: RESOLVE_NO_SYMLINKS };
    // SAFETY: `c` is a NUL-terminated name and `how` a valid `open_how` of the size passed; both
    // outlive the syscall, which only reads them and returns a new descriptor or -1.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir,
            c.as_ptr(),
            &how as *const OpenHow,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO));
    }
    // SAFETY: the syscall returned a new descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

fn fstat(fd: BorrowedFd<'_>) -> Result<libc::stat, CatalogError> {
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `fd` is open for the call and `st` a writable `stat` buffer.
    if unsafe { libc::fstat(fd.as_raw_fd(), st.as_mut_ptr()) } != 0 {
        return Err(DB_OPEN_FAILED);
    }
    // SAFETY: `fstat` returned 0, so `st` is initialized.
    Ok(unsafe { st.assume_init() })
}

/// Item 3: owned by the user, not a link (opened with RESOLVE_NO_SYMLINKS), no group/other write.
fn check_private_dir(fd: BorrowedFd<'_>) -> Result<libc::stat, CatalogError> {
    let st = fstat(fd)?;
    // SAFETY: `getuid` takes no argument and cannot fail.
    let uid = unsafe { libc::getuid() };
    if st.st_mode & libc::S_IFMT != libc::S_IFDIR || st.st_uid != uid || st.st_mode & 0o022 != 0 {
        return Err(DB_DIR_INSECURE);
    }
    Ok(st)
}

fn map_resolve_errno(errno: i32) -> CatalogError {
    match errno {
        libc::ELOOP | libc::EXDEV => DB_PATH_SYMLINK,
        libc::ENOENT | libc::ENOTDIR => DB_NOT_FOUND,
        _ => DB_OPEN_FAILED,
    }
}

/// Opens every directory of `path` without following links; returns the parent fd and the name.
fn open_parent(path: &Path) -> Result<(OwnedFd, String), CatalogError> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(DB_PATH_NOT_ABSOLUTE)?
        .to_string();
    let root = openat2(libc::AT_FDCWD, "/", libc::O_PATH | libc::O_DIRECTORY, 0).map_err(map_resolve_errno)?;
    let mut cur = root;
    for c in path.parent().ok_or(DB_PATH_NOT_ABSOLUTE)?.components() {
        if let Component::Normal(n) = c {
            let n = n.to_str().ok_or(DB_PATH_NOT_ABSOLUTE)?;
            cur = match openat2(cur.as_raw_fd(), n, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW, 0) {
                Ok(fd) => fd,
                // a link answers ELOOP or ENOTDIR (O_DIRECTORY): tell it apart by `lstat`
                Err(errno) => {
                    let is_link = stat_at(cur.as_fd(), n)?.is_some_and(|st| st.st_mode & libc::S_IFMT == libc::S_IFLNK);
                    return Err(if is_link { DB_PATH_SYMLINK } else { map_resolve_errno(errno) });
                }
            };
        }
    }
    Ok((cur, name))
}

/// `fstatat(dir, name, AT_SYMLINK_NOFOLLOW)` (never opens): `None` when absent.
fn stat_at(dir: BorrowedFd<'_>, name: &str) -> Result<Option<libc::stat>, CatalogError> {
    let c = CString::new(name).map_err(|_| DB_OPEN_FAILED)?;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `dir` is open, `c` NUL-terminated and `st` writable for the call.
    let rc = unsafe { libc::fstatat(dir.as_raw_fd(), c.as_ptr(), st.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    if rc != 0 {
        return match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ENOENT) => Ok(None),
            _ => Err(DB_OPEN_FAILED),
        };
    }
    // SAFETY: `fstatat` returned 0, so `st` is initialized.
    Ok(Some(unsafe { st.assume_init() }))
}

struct Resolved {
    path: PathBuf,
    dir: OwnedFd,
    name: String,
    fd: OwnedFd,
    dev: u64,
    ino: u64,
}

/// `in_process`: the error when this process already has that file open by SQLite. Checked
/// BEFORE opening it: closing any other descriptor of the file would drop SQLite's POSIX locks
/// (AC-9), so such a descriptor is never opened (and, after a rename race, never closed).
fn resolve(path: &Path, create: bool, in_process: CatalogError) -> Result<Resolved, CatalogError> {
    let path = validate_db_path(path)?;
    let (dir, name) = open_parent(&path)?;
    check_private_dir(dir.as_fd())?;
    if let Some(st) = stat_at(dir.as_fd(), &name)? {
        if open_in_this_process(st.st_dev, st.st_ino) {
            return Err(in_process);
        }
        // M3: a FIFO, device or socket is refused before any `open` (opening a FIFO would block);
        // a link is left to `openat2` (`db_path_symlink`)
        let kind = st.st_mode & libc::S_IFMT;
        if !create && kind != libc::S_IFREG && kind != libc::S_IFLNK {
            return Err(DB_HARDLINKED);
        }
    }
    // P1: `--create` next to a `-wal`, `-shm` or `-journal` (any type, by `fstatat`, never opened)
    // is refused BEFORE anything is created: SQLite would replay or delete that leftover
    if create {
        for suffix in SIDE_SUFFIXES {
            if stat_at(dir.as_fd(), &side_name(&name, suffix))?.is_some() {
                return Err(DB_ALREADY_EXISTS);
            }
        }
    }
    let fd = if create {
        openat2(dir.as_raw_fd(), &name, libc::O_CREAT | libc::O_EXCL | libc::O_RDWR | libc::O_NOFOLLOW, 0o600)
            .map_err(|errno| match errno {
                libc::EEXIST => DB_ALREADY_EXISTS,
                other => map_resolve_errno(other),
            })?
    } else {
        // `O_NONBLOCK`: a FIFO swapped in after the `stat` above still cannot block the open (M3)
        openat2(dir.as_raw_fd(), &name, libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK, 0).map_err(map_resolve_errno)?
    };
    let st = fstat(fd.as_fd())?;
    if open_in_this_process(st.st_dev, st.st_ino) {
        std::mem::forget(fd); // never close it: that would release SQLite's POSIX locks (AC-9)
        return Err(in_process);
    }
    // SAFETY: `getuid` takes no argument and cannot fail.
    let uid = unsafe { libc::getuid() };
    // §A0 item 2: regular file, owned by the user, `nlink == 1` (else `db_hardlinked`)
    if st.st_mode & libc::S_IFMT != libc::S_IFREG || st.st_uid != uid || st.st_nlink != 1 {
        return Err(DB_HARDLINKED);
    }
    if is_network_fs(fs_magic(fd.as_fd(), "DB")?) {
        return Err(DB_NETWORK_FS);
    }
    Ok(Resolved { path, dir, name, fd, dev: st.st_dev, ino: st.st_ino })
}

fn take_flock(fd: BorrowedFd<'_>) -> Result<(), CatalogError> {
    // SAFETY: `flock` on a descriptor open for the call; no memory is passed.
    if unsafe { libc::flock(fd.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EWOULDBLOCK) => DB_LOCKED,
            _ => DB_OPEN_FAILED,
        });
    }
    Ok(())
}

// ------------------------------------------------------------------- catalogues of this process

/// Catalogues open by SQLite in this process: `(dev, ino)` plus a `Weak` used ONLY for
/// `strong_count`. Never `upgrade`d: a temporary strong reference taken here could keep a lock
/// (and its descriptor) alive for an instant after its owner dropped it, and another process
/// would then meet the database still locked.
static OPEN_IN_PROCESS: Mutex<Vec<(u64, u64, Weak<CatalogLock>)>> = Mutex::new(Vec::new());

fn register(lock: &Arc<CatalogLock>) {
    let mut v = OPEN_IN_PROCESS.lock().unwrap_or_else(|p| p.into_inner());
    v.retain(|(_, _, w)| w.strong_count() > 0);
    let (dev, ino) = lock.dev_ino();
    v.push((dev, ino, Arc::downgrade(lock)));
}

fn open_in_this_process(dev: u64, ino: u64) -> bool {
    let v = OPEN_IN_PROCESS.lock().unwrap_or_else(|p| p.into_inner());
    v.iter().any(|(d, i, w)| (*d, *i) == (dev, ino) && w.strong_count() > 0)
}

// --------------------------------------------------------------------- identity and snapshot

/// State of a side file (`-wal`, `-journal`) by `stat`: absent, or size and `mtime_ns`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideFile {
    Absent,
    Present { size: u64, mtime_ns: i128 },
}

impl SideFile {
    fn from_stat(st: Option<libc::stat>) -> Self {
        match st {
            None => SideFile::Absent,
            Some(st) => SideFile::Present { size: st.st_size as u64, mtime_ns: mtime_ns(&st) },
        }
    }

    fn token(&self) -> String {
        match self {
            SideFile::Absent => "-".into(),
            SideFile::Present { size, mtime_ns } => format!("{size}.{mtime_ns}"),
        }
    }
}

fn mtime_ns(st: &libc::stat) -> i128 {
    st.st_mtime as i128 * 1_000_000_000 + st.st_mtime_nsec as i128
}

/// Identity of §A0 item 4, measured before SQLite opens the original.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i128,
    pub sha16: String,
    pub wal: SideFile,
    pub journal: SideFile,
}

impl Identity {
    pub fn token_part(&self) -> String {
        format!(
            "{}.{}.{}.{}.{}.w{}.j{}",
            self.dev, self.ino, self.size, self.mtime_ns, self.sha16, self.wal.token(), self.journal.token()
        )
    }
}

fn hex16(digest: &[u8]) -> String {
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn hex_full(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads the whole file of `fd` by `pread` from offset 0 (never closes it), feeding `sink`.
fn pread_all(fd: BorrowedFd<'_>, mut sink: impl FnMut(&[u8]) -> Result<(), CatalogError>) -> Result<u64, CatalogError> {
    let mut buf = vec![0u8; 1 << 20];
    let mut off: i64 = 0;
    loop {
        // SAFETY: `buf` is writable for `buf.len()` bytes and `fd` is open for the call.
        let n = unsafe { libc::pread(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), off) };
        if n < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(DB_INSPECTION_FAILED);
        }
        if n == 0 {
            return Ok(off as u64);
        }
        sink(&buf[..n as usize])?;
        off += n as i64;
    }
}

fn sha_of_fd(fd: BorrowedFd<'_>) -> Result<Vec<u8>, CatalogError> {
    let mut h = Sha256::new();
    pread_all(fd, |b| {
        h.update(b);
        Ok(())
    })?;
    Ok(h.finalize().to_vec())
}

fn side_name(name: &str, suffix: &str) -> String {
    format!("{name}{suffix}")
}

/// Full snapshot (identity + SHA-256 of `-wal`/`-journal` when present) used by the inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    identity: Identity,
    wal_sha: Option<Vec<u8>>,
    journal_sha: Option<Vec<u8>>,
}

/// Opens `-wal`/`-journal` for reading. M3: only a regular file is ever opened or read: a FIFO,
/// device or socket is refused (`db_inspection_failed`) by `fstatat` before the open, and the open
/// itself is `O_NONBLOCK` (a FIFO swapped in meanwhile cannot block it) and checked by `fstat`.
fn open_side(dir: BorrowedFd<'_>, name: &str) -> Result<Option<OwnedFd>, CatalogError> {
    let regular = |mode: libc::mode_t| mode & libc::S_IFMT == libc::S_IFREG;
    if let Some(st) = stat_at(dir, name)? {
        if !regular(st.st_mode) && st.st_mode & libc::S_IFMT != libc::S_IFLNK {
            return Err(DB_INSPECTION_FAILED);
        }
    }
    match openat2(dir.as_raw_fd(), name, libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK, 0) {
        Ok(fd) if regular(fstat(fd.as_fd())?.st_mode) => Ok(Some(fd)),
        Ok(_) => Err(DB_INSPECTION_FAILED),
        Err(libc::ENOENT) => Ok(None),
        Err(libc::ELOOP) => Err(DB_PATH_SYMLINK),
        Err(_) => Err(DB_INSPECTION_FAILED),
    }
}

fn snapshot(db: BorrowedFd<'_>, dir: BorrowedFd<'_>, name: &str, with_side_sha: bool) -> Result<Snapshot, CatalogError> {
    let st = fstat(db)?;
    let sha = sha_of_fd(db)?;
    let wal_name = side_name(name, "-wal");
    let journal_name = side_name(name, "-journal");
    let wal = SideFile::from_stat(stat_at(dir, &wal_name)?);
    let journal = SideFile::from_stat(stat_at(dir, &journal_name)?);
    let side_sha = |n: &str| -> Result<Option<Vec<u8>>, CatalogError> {
        if !with_side_sha {
            return Ok(None);
        }
        match open_side(dir, n)? {
            Some(fd) => Ok(Some(sha_of_fd(fd.as_fd())?)),
            None => Ok(None),
        }
    };
    Ok(Snapshot {
        identity: Identity {
            dev: st.st_dev,
            ino: st.st_ino,
            size: st.st_size as u64,
            mtime_ns: mtime_ns(&st),
            sha16: hex16(&sha),
            wal,
            journal,
        },
        wal_sha: side_sha(&wal_name)?,
        journal_sha: side_sha(&journal_name)?,
    })
}

/// Item 5: a `-journal` is pending when non-empty, unless its first 28 bytes are all zero.
fn journal_pending(dir: BorrowedFd<'_>, name: &str) -> Result<bool, CatalogError> {
    let jname = side_name(name, "-journal");
    let Some(st) = stat_at(dir, &jname)? else {
        return Ok(false);
    };
    if st.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Ok(true);
    }
    if st.st_size == 0 {
        return Ok(false);
    }
    let Some(fd) = open_side(dir, &jname)? else {
        return Ok(false);
    };
    let mut head = [0u8; 28];
    // SAFETY: `head` is writable for 28 bytes and `fd` is open for the call.
    let n = unsafe { libc::pread(fd.as_raw_fd(), head.as_mut_ptr().cast(), head.len(), 0) };
    if n < 0 {
        return Err(DB_INSPECTION_FAILED);
    }
    // shorter than 28 bytes: the header cannot be "all zero" => pending (the conservative side)
    Ok((n as usize) < head.len() || head.iter().any(|b| *b != 0))
}

// ------------------------------------------------------------------------- inspection (item 5)

/// Version of the target schema (part of the token): changes whenever `schema.sql` does.
pub fn target_schema_version() -> String {
    let mut h = Sha256::new();
    h.update(b"mai-schema/a0/1\n");
    h.update(schema::SCHEMA_SQL.as_bytes());
    format!("sv1-{}", hex16(&h.finalize()))
}

/// The report of `mai-init-db --check` (no titles, no path).
#[derive(Debug, Clone)]
pub struct Inspection {
    pub identity: Identity,
    pub needs: Vec<String>,
    pub counts: Vec<(String, i64)>,
    pub token: String,
}

pub fn make_token(version: &str, needs: &[String], identity: &Identity) -> String {
    let mut h = Sha256::new();
    for n in needs {
        h.update(n.as_bytes());
        h.update(b"\n");
    }
    format!("{version}:{}:{}", hex16(&h.finalize()), identity.token_part())
}

/// `sqlite_master` rows (type, name, sql), `user_version` and `journal_mode`.
type Structure = (Vec<(String, String, String)>, i64, String);

fn structure(conn: &Connection) -> Result<Structure, CatalogError> {
    let mut stmt = conn
        .prepare("SELECT type, name, COALESCE(sql, '') FROM sqlite_master ORDER BY type, name")
        .map_err(|_| DB_INSPECTION_FAILED)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
        .map_err(|_| DB_INSPECTION_FAILED)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| DB_INSPECTION_FAILED)?;
    let uv: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|_| DB_INSPECTION_FAILED)?;
    let jm = schema::current_journal_mode(conn).map_err(|_| DB_INSPECTION_FAILED)?;
    Ok((rows, uv, jm))
}

fn diff_needs(before: &Structure, after: &Structure) -> Vec<String> {
    use std::collections::BTreeMap;
    let key = |v: &Vec<(String, String, String)>| -> BTreeMap<(String, String), String> {
        v.iter().map(|(t, n, s)| ((t.clone(), n.clone()), s.clone())).collect()
    };
    let (b, a) = (key(&before.0), key(&after.0));
    let mut needs = Vec::new();
    for ((t, n), sql) in &a {
        match b.get(&(t.clone(), n.clone())) {
            None => needs.push(format!("schema:{t}:{n}:added")),
            Some(old) if old != sql => needs.push(format!("schema:{t}:{n}:changed")),
            _ => {}
        }
    }
    for (t, n) in b.keys() {
        if !a.contains_key(&(t.clone(), n.clone())) {
            needs.push(format!("schema:{t}:{n}:removed"));
        }
    }
    if before.1 != after.1 {
        needs.push(format!("user_version:{}->{}", before.1, after.1));
    }
    if before.2 != after.2 {
        needs.push(format!("journal_mode:{}->{}", before.2, after.2));
    }
    needs.sort();
    needs
}

const INSPECTION_TIME_LIMIT: Duration = Duration::from_secs(120);

/// Opens the COPY without trusting its schema and migrates it to compute `needs`.
/// `needs` and the row counts of the inspection report.
type CopyFindings = (Vec<String>, Vec<(String, i64)>);

fn needs_from_copy(copy: &Path) -> Result<CopyFindings, CatalogError> {
    let conn = Connection::open_with_flags(copy, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW)
        .map_err(|_| DB_INSPECTION_FAILED)?;
    conn.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
        .map_err(|_| DB_INSPECTION_FAILED)?;
    conn.execute_batch("PRAGMA trusted_schema = OFF;").map_err(|_| DB_INSPECTION_FAILED)?;
    let deadline = Instant::now() + INSPECTION_TIME_LIMIT;
    conn.progress_handler(10_000, Some(move || Instant::now() > deadline));
    let qc: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|_| DB_INSPECTION_FAILED)?;
    if qc != "ok" {
        return Err(DB_INSPECTION_FAILED);
    }
    let before = structure(&conn)?;
    let mut counts = Vec::new();
    for table in ["work", "edition", "file", "collection"] {
        if before.0.iter().any(|(t, n, _)| t == "table" && n == table) {
            let c: i64 = conn
                .query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |r| r.get(0))
                .map_err(|_| DB_INSPECTION_FAILED)?;
            counts.push((table.to_string(), c));
        }
    }
    schema::apply_migrations(&conn).map_err(|_| DB_INSPECTION_FAILED)?;
    let after = structure(&conn)?;
    Ok((diff_needs(&before, &after), counts))
}

/// Private (`0700`) folder for the inspection copy: in `TMPDIR`, or, when that is unusable, in
/// `XDG_RUNTIME_DIR` (the copy never goes next to the database: AC-3).
fn private_tmpdir() -> Result<tempfile::TempDir, CatalogError> {
    use std::os::unix::fs::PermissionsExt;
    let make = |dir: Option<std::ffi::OsString>| {
        let mut b = tempfile::Builder::new();
        b.prefix("mai-inspect-").permissions(std::fs::Permissions::from_mode(0o700));
        match dir {
            Some(d) => b.tempdir_in(d),
            None => b.tempdir(),
        }
    };
    make(None)
        .or_else(|_| match std::env::var_os("XDG_RUNTIME_DIR").filter(|d| Path::new(d).is_absolute()) {
            Some(d) => make(Some(d)),
            None => Err(std::io::Error::other("no private temporary folder")),
        })
        .map_err(|_| DB_INSPECTION_FAILED)
}

fn copy_fd_to(fd: BorrowedFd<'_>, dest: &Path) -> Result<(), CatalogError> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dest)
        .map_err(|_| DB_INSPECTION_FAILED)?;
    pread_all(fd, |b| out.write_all(b).map_err(|_| DB_INSPECTION_FAILED))?;
    out.sync_all().map_err(|_| DB_INSPECTION_FAILED)
}

/// Item 5 over an already opened (and, in `open`, locked) descriptor.
fn inspect_fd(
    db: BorrowedFd<'_>,
    dir: BorrowedFd<'_>,
    name: &str,
    external_sql_sha: Option<&str>,
) -> Result<Inspection, CatalogError> {
    for _attempt in 0..3 {
        if journal_pending(dir, name)? {
            return Err(DB_HOT_JOURNAL);
        }
        let tmp = private_tmpdir()?;
        let before = snapshot(db, dir, name, true)?;
        let copy = tmp.path().join("copy.db");
        copy_fd_to(db, &copy)?;
        if let Some(wal) = open_side(dir, &side_name(name, "-wal"))? {
            copy_fd_to(wal.as_fd(), &tmp.path().join("copy.db-wal"))?;
        }
        test_point("catalog_after_copy");
        let after = snapshot(db, dir, name, true)?;
        if before != after {
            continue; // something changed while copying: discard the copy and retry
        }
        let (mut needs, counts) = needs_from_copy(&copy)?;
        if let Some(sha) = external_sql_sha {
            needs.push(format!("sql_externo:{sha}"));
            needs.sort();
        }
        let token = make_token(&target_schema_version(), &needs, &before.identity);
        return Ok(Inspection { identity: before.identity, needs, counts, token });
    }
    Err(DB_BUSY)
}

/// `mai-init-db --check`: inspection by copy WITHOUT taking the lock (works with `mai-api` up).
pub fn check(db_path: &Path, external_sql: Option<&[u8]>) -> Result<Inspection, CatalogError> {
    let r = resolve(db_path, false, DB_OPEN_IN_PROCESS)?;
    let sha = external_sql.map(|s| hex_full(&Sha256::digest(s)));
    inspect_fd(r.fd.as_fd(), r.dir.as_fd(), &r.name, sha.as_deref())
}

// ------------------------------------------------------------------- authorization and backup

/// What an entry asks for (built from the environment by the binaries).
#[derive(Debug, Clone, Default)]
pub struct OpenRequest {
    pub db_path: PathBuf,
    pub create: bool,
    pub external_sql: Option<Vec<u8>>,
    pub authorization: Option<String>,
    pub backup_dir: Option<PathBuf>,
    pub readers: usize,
}

impl OpenRequest {
    /// `MAI_AUTHORIZE_DB_UPGRADE` and `MAI_BACKUP_DIR` from the process environment.
    pub fn from_env(db_path: PathBuf) -> Self {
        Self {
            db_path,
            authorization: std::env::var("MAI_AUTHORIZE_DB_UPGRADE").ok().filter(|s| !s.is_empty()),
            backup_dir: std::env::var_os("MAI_BACKUP_DIR").filter(|s| !s.is_empty()).map(PathBuf::from),
            readers: 4,
            ..Default::default()
        }
    }
}

/// An open, locked catalogue. The lock lives inside the pool (dropped after its connections).
pub struct LockedCatalog {
    pub pool: Arc<DbPool>,
    pub backup: Option<PathBuf>,
}

struct BackupDir {
    path: PathBuf,
    fd: OwnedFd,
}

fn validate_backup_dir(dir: &Path, db_dir: BorrowedFd<'_>) -> Result<BackupDir, CatalogError> {
    if !dir.is_absolute() {
        return Err(DB_UPGRADE_REQUIRES_AUTHORIZATION);
    }
    let mut norm = PathBuf::from("/");
    let mut cur = openat2(libc::AT_FDCWD, "/", libc::O_PATH | libc::O_DIRECTORY, 0).map_err(map_resolve_errno)?;
    // M1 (matriz AC-4, "fora da pasta do banco"): the folder itself or ANY folder above it (each
    // opened without following links, so these are its real ancestors) is the database folder
    let db_st = fstat(db_dir)?;
    let is_db_dir = |fd: BorrowedFd<'_>| fstat(fd).map(|st| (st.st_dev, st.st_ino) == (db_st.st_dev, db_st.st_ino));
    let mut in_db_dir = is_db_dir(cur.as_fd())?;
    for c in dir.components() {
        match c {
            Component::RootDir => {}
            Component::Normal(n) => {
                let n = n.to_str().ok_or(DB_DIR_INSECURE)?;
                norm.push(n);
                cur = openat2(cur.as_raw_fd(), n, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW, 0)
                    .map_err(|errno| match errno {
                        libc::ELOOP | libc::EXDEV => DB_PATH_SYMLINK,
                        _ => DB_DIR_INSECURE,
                    })?;
                in_db_dir |= is_db_dir(cur.as_fd())?;
            }
            _ => return Err(DB_DIR_INSECURE),
        }
    }
    check_private_dir(cur.as_fd())?;
    if in_db_dir {
        return Err(DB_BACKUP_DIR_IS_DB_DIR);
    }
    if fs_magic(cur.as_fd(), "BACKUP")? == TMPFS_MAGIC {
        return Err(DB_BACKUP_DIR_VOLATILE);
    }
    Ok(BackupDir { path: norm, fd: cur })
}

/// Item 6, `-wal` rule included: `fstat` of the locked descriptor and `stat` of `-journal` equal
/// to the token measurement; a `-wal` that existed keeps size and `mtime_ns`; one that did not
/// may only exist now with size 0. Never opens nor reads the database files.
fn recheck(lock: &CatalogLock, dir: BorrowedFd<'_>, name: &str, id: &Identity) -> Result<(), CatalogError> {
    let st = fstat(lock.fd())?;
    let same_db = st.st_dev == id.dev && st.st_ino == id.ino && st.st_size as u64 == id.size && mtime_ns(&st) == id.mtime_ns;
    let journal = SideFile::from_stat(stat_at(dir, &side_name(name, "-journal"))?);
    let wal = SideFile::from_stat(stat_at(dir, &side_name(name, "-wal"))?);
    let wal_ok = match (id.wal, wal) {
        (SideFile::Present { .. }, now) => now == id.wal,
        (SideFile::Absent, SideFile::Absent) => true,
        (SideFile::Absent, SideFile::Present { size, .. }) => size == 0,
    };
    if same_db && journal == id.journal && wal_ok {
        Ok(())
    } else {
        Err(DB_CHANGED_DURING_BACKUP)
    }
}

fn data_version(conn: &Connection) -> Result<i64, CatalogError> {
    conn.query_row("PRAGMA data_version", [], |r| r.get(0)).map_err(|_| DB_MIGRATION_FAILED)
}

fn utc_stamp() -> String {
    chrono::Utc::now().format("%Y%m%dT%H%M%S%.6fZ").to_string()
}

/// Creates `<dir>/<stem>-<UTC>-<16 hex>.db` (`O_CREAT|O_EXCL|O_NOFOLLOW`, `0600`) and makes it a
/// verified online backup of `src` (same connection). Failure removes ONLY the file it created.
fn verified_backup(src: &Connection, backup: &BackupDir, stem: &str) -> Result<PathBuf, CatalogError> {
    let rand = uuid::Uuid::new_v4().simple().to_string();
    let name = format!("{stem}-{}-{}.db", utc_stamp(), &rand[..16]);
    let bfd = openat2(backup.fd.as_raw_fd(), &name, libc::O_CREAT | libc::O_EXCL | libc::O_RDWR | libc::O_NOFOLLOW, 0o600)
        .map_err(|_| DB_BACKUP_FAILED)?;
    let bst = fstat(bfd.as_fd())?;
    let path = backup.path.join(&name);
    let result = (|| -> Result<(), CatalogError> {
        let mut dst = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW)
            .map_err(|_| DB_BACKUP_FAILED)?;
        let m = std::fs::symlink_metadata(&path).map_err(|_| DB_BACKUP_FAILED)?;
        if (m.dev(), m.ino()) != (bst.st_dev, bst.st_ino) {
            return Err(DB_BACKUP_FAILED);
        }
        crate::failpoints::check("catalog_backup_after_create").map_err(|_| DB_BACKUP_FAILED)?;
        {
            let b = rusqlite::backup::Backup::new(src, &mut dst).map_err(|_| DB_BACKUP_FAILED)?;
            b.run_to_completion(256, Duration::from_millis(0), None).map_err(|_| DB_BACKUP_FAILED)?;
        }
        // a single self-contained file: no `-wal`/`-shm` left next to the backup
        dst.execute_batch("PRAGMA journal_mode = DELETE;").map_err(|_| DB_BACKUP_FAILED)?;
        drop(dst);
        // SAFETY: fsync of descriptors open for the call.
        if unsafe { libc::fsync(bfd.as_raw_fd()) } != 0 || unsafe { libc::fsync(backup.fd.as_raw_fd()) } != 0 {
            return Err(DB_BACKUP_FAILED);
        }
        let check = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW)
            .map_err(|_| DB_BACKUP_FAILED)?;
        #[allow(unused_mut)]
        let mut ic: String = check.query_row("PRAGMA integrity_check", [], |r| r.get(0)).map_err(|_| DB_BACKUP_FAILED)?;
        // T3 (DECISAO.md r5 §3.3), `test-failpoints` only: forces the result of the integrity check
        // to differ from `ok` (a real corruption cannot be produced by the online backup API)
        if crate::failpoints::check("catalog_backup_integrity_result").is_err() {
            ic = String::from("integrity_check_forced_failure");
        }
        if ic != "ok" {
            return Err(DB_BACKUP_FAILED);
        }
        Ok(())
    })();
    if let Err(err) = result {
        // only the file THIS call created (same inode), by name in the backup directory
        if let Ok(m) = std::fs::symlink_metadata(&path) {
            if (m.dev(), m.ino()) == (bst.st_dev, bst.st_ino) {
                unlink_at(backup.fd.as_fd(), &name);
            }
        }
        return Err(err);
    }
    Ok(path)
}

/// `unlinkat(dir, name, 0)`; best effort (the callers already decided the file is theirs).
fn unlink_at(dir: BorrowedFd<'_>, name: &str) {
    if let Ok(c) = CString::new(name) {
        // SAFETY: `unlinkat` with an open directory descriptor and a NUL-terminated name.
        unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), 0) };
    }
}

const SIDE_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];

/// I1, `--create`: removes the database file THIS call created (same `dev`/`ino`) and the side files
/// that did not exist before the call (`side_before`) and are regular files of the user. Called
/// with every connection closed and the `flock` still held.
fn remove_created(dir: BorrowedFd<'_>, name: &str, dev: u64, ino: u64, side_before: &[bool; 3]) {
    // the owner of the file this call created is this process's user
    let Some(created) = stat_at(dir, name).ok().flatten().filter(|st| (st.st_dev, st.st_ino) == (dev, ino)) else {
        return;
    };
    unlink_at(dir, name);
    let uid = created.st_uid;
    for (suffix, existed) in SIDE_SUFFIXES.iter().zip(side_before) {
        let side = side_name(name, suffix);
        let ours = |st: &libc::stat| st.st_mode & libc::S_IFMT == libc::S_IFREG && st.st_uid == uid;
        if !existed && stat_at(dir, &side).ok().flatten().is_some_and(|st| ours(&st)) {
            unlink_at(dir, &side);
        }
    }
}

/// Item 9: the external SQL, inside ONE transaction opened by the entry, with no `ATTACH` and an
/// authorizer refusing `ATTACH`, `DETACH`, `TRANSACTION`, `SAVEPOINT` and every `PRAGMA` except
/// `foreign_keys` and `data_version`; the authorizer only lasts while the SQL runs (VSDD R2).
pub fn run_external_sql(conn: &Connection, sql: &str) -> Result<(), CatalogError> {
    conn.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_ATTACHED, 0);
    conn.authorizer(Some(external_sql_authorizer));
    let r = conn.execute_batch(sql);
    conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
    r.map_err(|_| DB_SCHEMA_SQL_REFUSED)
}

fn external_sql_authorizer(ctx: AuthContext<'_>) -> Authorization {
    match ctx.action {
        AuthAction::Attach { .. } | AuthAction::Detach { .. } | AuthAction::Transaction { .. } | AuthAction::Savepoint { .. } => {
            Authorization::Deny
        }
        AuthAction::Pragma { pragma_name, .. } => {
            if matches!(pragma_name.to_ascii_lowercase().as_str(), "foreign_keys" | "data_version") {
                Authorization::Allow
            } else {
                Authorization::Deny
            }
        }
        _ => Authorization::Allow,
    }
}

fn in_transaction(conn: &Connection, f: impl FnOnce() -> Result<(), CatalogError>) -> Result<(), CatalogError> {
    conn.execute_batch("BEGIN IMMEDIATE").map_err(|_| DB_MIGRATION_FAILED)?;
    match f() {
        // N1: a COMMIT that fails (a deferred foreign key, say) leaves the transaction open: roll
        // it back as well, so the caller finds the database as it was before the BEGIN
        Ok(()) => conn.execute_batch("COMMIT").map_err(|_| {
            let _ = conn.execute_batch("ROLLBACK");
            DB_MIGRATION_FAILED
        }),
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(err)
        }
    }
}

/// Item 6: exclusive mode, verified backup, rechecks, then the migration (WAL first).
fn migrate_with_backup(
    lock: &CatalogLock,
    dir: BorrowedFd<'_>,
    name: &str,
    id: &Identity,
    backup: &BackupDir,
    external_sql: Option<&str>,
) -> Result<PathBuf, CatalogError> {
    test_point("catalog_before_exclusive");
    let conn = schema::open_locked_connection(lock, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(storage)?;
    conn.busy_timeout(Duration::from_millis(0)).map_err(|_| DB_MIGRATION_FAILED)?;
    // BEFORE any other statement: the connection keeps the file lock until it is closed
    conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")
        .map_err(|_| DB_BUSY)?;
    let dv0 = data_version(&conn)?;
    recheck(lock, dir, name, id)?;
    let stem = Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or("mai");
    let backup_path = verified_backup(&conn, backup, stem)?;
    test_point("catalog_between_backup_and_recheck");
    recheck(lock, dir, name, id)?;
    if data_version(&conn)? != dv0 {
        return Err(DB_CHANGED_DURING_BACKUP);
    }
    schema::configure_connection(&conn).map_err(|_| DB_MIGRATION_FAILED)?;
    let journal_before = schema::current_journal_mode(&conn).map_err(|_| DB_MIGRATION_FAILED)?;
    // WAL first, before any other change (§A0, item 4)
    schema::enable_wal(&conn).map_err(|_| DB_MIGRATION_FAILED)?;
    test_point("catalog_after_wal_switch");
    // I1 (§A0 item 9, "sem nada aplicado"): the rest of the migration and the external SQL run in
    // ONE transaction; when it fails (a refused statement included) it is rolled back and the
    // journal mode goes back to what it was, so the structure is left as before (the backup stays)
    let migrated = in_transaction(&conn, || {
        schema::apply_structure(&conn).map_err(|_| DB_MIGRATION_FAILED)?;
        match external_sql {
            Some(sql) => run_external_sql(&conn, sql),
            None => Ok(()),
        }
    });
    if let Err(err) = migrated {
        restore_journal_mode(&conn, &journal_before)?;
        return Err(err);
    }
    drop(conn);
    Ok(backup_path)
}

/// Puts back the journal mode read before the WAL switch (only SQLite's own names are accepted).
/// F3: `PRAGMA journal_mode = <mode>` does not fail when SQLite cannot switch; it answers the mode
/// in force. Anything but `mode` in that answer is `db_migration_failed` (never "nada aplicado").
fn restore_journal_mode(conn: &Connection, mode: &str) -> Result<(), CatalogError> {
    match mode {
        "wal" => return Ok(()),
        "delete" | "truncate" | "persist" | "memory" | "off" => {}
        _ => return Err(DB_MIGRATION_FAILED),
    }
    #[allow(unused_mut)]
    let mut answered = conn
        .query_row(&format!("PRAGMA journal_mode = {mode}"), [], |r| r.get::<_, String>(0))
        .map_err(|_| DB_MIGRATION_FAILED)?
        .to_ascii_lowercase();
    // F3 test hook (`test-failpoints` only): SQLite answers the mode in force (as when it cannot switch)
    if crate::failpoints::check("catalog_restore_journal_result").is_err() {
        answered = String::from("wal");
    }
    if answered == mode {
        Ok(())
    } else {
        Err(DB_MIGRATION_FAILED)
    }
}

// ------------------------------------------------------------------------------------- open

/// The single entry point (§A0). See the module documentation for the order of the checks.
pub fn open(req: &OpenRequest) -> Result<LockedCatalog, CatalogError> {
    let r = resolve(&req.db_path, req.create, DB_LOCKED)?;
    take_flock(r.fd.as_fd())?;
    let sql = match &req.external_sql {
        Some(bytes) => Some(std::str::from_utf8(bytes).map_err(|_| DB_SCHEMA_SQL_REFUSED)?),
        None => None,
    };
    let readers = req.readers.max(1);
    let Resolved { path, dir, name, fd, dev, ino } = r;
    if req.create {
        // the file this very call created: no authorization, nothing to back up
        let mut side_before = [false; 3];
        for (existed, suffix) in side_before.iter_mut().zip(SIDE_SUFFIXES) {
            *existed = stat_at(dir.as_fd(), &side_name(&name, suffix))?.is_some();
        }
        let lock = Arc::new(CatalogLock::__from_catalog(fd, path, dev, ino));
        let pool = DbPool::open(Arc::clone(&lock), readers, InitMode::Fresh).map_err(storage)?;
        register(&lock);
        if let Some(sql) = sql {
            let ran = pool.write_immediate(|conn| {
                run_external_sql(conn, sql).map_err(|e| mai_core::ports::PortError::Conflict(e.code.into()))
            });
            if ran.is_err() {
                // I1 (§A0 item 9, "sem nada aplicado"): nothing of this call is left; the
                // connections close first, `lock` keeps the descriptor and the `flock` meanwhile
                drop(pool);
                remove_created(dir.as_fd(), &name, dev, ino, &side_before);
                return Err(DB_SCHEMA_SQL_REFUSED);
            }
        }
        return Ok(LockedCatalog { pool: Arc::new(pool), backup: None });
    }
    let sha = req.external_sql.as_deref().map(|s| hex_full(&Sha256::digest(s)));
    let inspection = inspect_fd(fd.as_fd(), dir.as_fd(), &name, sha.as_deref())?;
    // the locked descriptor itself becomes the proof (no duplicate that could be closed later)
    let lock = Arc::new(CatalogLock::__from_catalog(fd, path, dev, ino));
    let mut backup_path = None;
    if !inspection.needs.is_empty() {
        let Some(given) = req.authorization.as_deref() else {
            return Err(DB_UPGRADE_REQUIRES_AUTHORIZATION);
        };
        if given != inspection.token {
            return Err(DB_IDENTITY_MISMATCH);
        }
        let Some(bdir) = req.backup_dir.as_deref() else {
            return Err(DB_UPGRADE_REQUIRES_AUTHORIZATION);
        };
        let backup = validate_backup_dir(bdir, dir.as_fd())?;
        backup_path = Some(migrate_with_backup(&lock, dir.as_fd(), &name, &inspection.identity, &backup, sql)?);
    }
    let pool = DbPool::open(Arc::clone(&lock), readers, InitMode::NoChanges).map_err(storage)?;
    register(&lock);
    Ok(LockedCatalog { pool: Arc::new(pool), backup: backup_path })
}

// ------------------------------------------------------------------------- backup on demand

/// Backup on demand of an OPEN catalogue: the verified procedure of the migration (a new `0600`
/// file, outside the database folder, never on `tmpfs`, `integrity_check` on the result), read
/// through a read-only connection of its own. The catalogue itself is never written.
pub fn backup(pool: &DbPool, backup_dir: &Path) -> Result<PathBuf, CatalogError> {
    if !backup_dir.is_absolute() {
        return Err(DB_DIR_INSECURE);
    }
    let lock = pool.catalog_lock();
    let path = validate_db_path(lock.path())?;
    let (dir, name) = open_parent(&path)?;
    let backup = validate_backup_dir(backup_dir, dir.as_fd())?;
    let conn = schema::open_locked_connection(lock, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(storage)?;
    let stem = Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or("mai");
    verified_backup(&conn, &backup, stem)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_path_must_be_present_and_absolute() {
        assert_eq!(validate_db_path(Path::new("")), Err(DB_PATH_REQUIRED));
        assert_eq!(validate_db_path(Path::new("var/data/x.db")), Err(DB_PATH_NOT_ABSOLUTE));
        assert_eq!(validate_db_path(Path::new("/a/../b.db")), Err(DB_PATH_NOT_ABSOLUTE));
        assert_eq!(validate_db_path(Path::new("/")), Err(DB_PATH_NOT_ABSOLUTE));
        assert_eq!(validate_db_path(Path::new("/a/./b.db")).unwrap(), PathBuf::from("/a/b.db"));
    }

    #[test]
    fn token_binds_version_needs_and_identity() {
        let id = Identity {
            dev: 1, ino: 2, size: 3, mtime_ns: 4, sha16: "ab".into(),
            wal: SideFile::Absent, journal: SideFile::Present { size: 0, mtime_ns: 9 },
        };
        let needs = vec!["journal_mode:delete->wal".to_string()];
        let t = make_token("sv1-x", &needs, &id);
        assert_ne!(t, make_token("sv1-y", &needs, &id));
        assert_ne!(t, make_token("sv1-x", &[], &id));
        assert_ne!(t, make_token("sv1-x", &needs, &Identity { size: 5, ..id.clone() }));
        assert_eq!(t.split(':').count(), 3);
    }

    #[test]
    fn network_filesystems_are_recognised() {
        for m in [NFS_SUPER_MAGIC, SMB_SUPER_MAGIC, CIFS_MAGIC_NUMBER, SMB2_MAGIC_NUMBER] {
            assert!(is_network_fs(m));
        }
        assert!(!is_network_fs(0x9123_683E)); // btrfs
        assert!(!is_network_fs(TMPFS_MAGIC));
    }
}
