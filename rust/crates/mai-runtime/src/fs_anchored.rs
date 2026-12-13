use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::RuntimeError;
use crate::failpoints;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdentity {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
}

#[derive(Debug, Clone, Default)]
pub struct AuthorizedRoots {
    pub source_roots: Vec<PathBuf>,
    pub organizer_roots: Vec<PathBuf>,
}

impl AuthorizedRoots {
    pub fn new(source_roots: Vec<PathBuf>, organizer_roots: Vec<PathBuf>) -> Self {
        Self {
            source_roots: source_roots
                .into_iter()
                .map(|p| lexical_normalize(&p))
                .collect(),
            organizer_roots: organizer_roots
                .into_iter()
                .map(|p| lexical_normalize(&p))
                .collect(),
        }
    }

    pub fn validate_source_path<'a>(
        &'a self,
        target: &Path,
    ) -> Result<(&'a Path, Vec<String>), RuntimeError> {
        match_in_roots(&self.source_roots, target)
    }

    pub fn validate_organizer_path<'a>(
        &'a self,
        target: &Path,
    ) -> Result<(&'a Path, Vec<String>), RuntimeError> {
        match_in_roots(&self.organizer_roots, target)
    }

    pub fn validate_any_path<'a>(
        &'a self,
        target: &Path,
    ) -> Result<(&'a Path, Vec<String>), RuntimeError> {
        if let Ok(found) = match_in_roots(&self.source_roots, target) {
            return Ok(found);
        }
        match_in_roots(&self.organizer_roots, target)
    }
}

pub fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

pub fn match_in_roots<'a>(
    roots: &'a [PathBuf],
    target: &Path,
) -> Result<(&'a Path, Vec<String>), RuntimeError> {
    if !target.is_absolute() {
        return Err(RuntimeError::PathTraversalOrSymlink);
    }
    // Reject any raw `.` or `..` component in target path
    for comp in target.components() {
        if matches!(comp, Component::ParentDir | Component::CurDir) {
            return Err(RuntimeError::PathTraversalOrSymlink);
        }
    }
    for root in roots {
        if !root.is_absolute() {
            continue;
        }
        if let Ok(rel) = target.strip_prefix(root) {
            let mut comps = Vec::new();
            for c in rel.components() {
                match c {
                    Component::Normal(s) => {
                        let s_str = s.to_str().ok_or(RuntimeError::PathTraversalOrSymlink)?;
                        comps.push(s_str.to_string());
                    }
                    _ => return Err(RuntimeError::PathTraversalOrSymlink),
                }
            }
            return Ok((root.as_path(), comps));
        }
    }
    Err(RuntimeError::ForbiddenRoot)
}

fn cstr(s: &str) -> Result<CString, RuntimeError> {
    CString::new(s).map_err(|_| RuntimeError::PathTraversalOrSymlink)
}

/// Verifies `dir_fd` is a directory owned by `geteuid()`, with `(st_mode & 0o022) == 0`
/// (no group/other write) and no POSIX ACL xattr granting write outside `ACL_USER_OBJ`.
pub fn verify_trusted_dir(dir_fd: RawFd) -> Result<(), RuntimeError> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(dir_fd, &mut st) } != 0 {
        return Err(RuntimeError::UntrustedDir);
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR {
        return Err(RuntimeError::PathTraversalOrSymlink);
    }
    let euid = unsafe { libc::geteuid() };
    if st.st_uid != euid {
        return Err(RuntimeError::UntrustedDir);
    }
    if (st.st_mode & 0o022) != 0 {
        return Err(RuntimeError::UntrustedDir);
    }

    for attr_name in [c"system.posix_acl_access", c"system.posix_acl_default"] {
        check_posix_acl_xattr(dir_fd, attr_name)?;
    }

    Ok(())
}

fn check_posix_acl_xattr(dir_fd: RawFd, attr_name: &CStr) -> Result<(), RuntimeError> {
    let mut buf = [0u8; 4096];
    let rc = unsafe {
        libc::fgetxattr(
            dir_fd,
            attr_name.as_ptr(),
            buf.as_mut_ptr() as *mut libc::c_void,
            buf.len(),
        )
    };
    if rc < 0 {
        return acl_decision(Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(0)));
    }
    acl_decision(Ok(&buf[..rc as usize]))
}

/// Pure decision on the result of reading a POSIX ACL xattr (testable without a filesystem).
/// Only a PROVEN absence of write grants passes (`ENODATA`: no ACL; `ENOTSUP`: no ACL support);
/// any other failure (EIO, ERANGE, EPERM, truncated or unknown format...) is INCONCLUSIVE and the
/// writer boundary cannot be proven, so the directory is refused.
pub(crate) fn acl_decision(read: Result<&[u8], i32>) -> Result<(), RuntimeError> {
    let buf = match read {
        Ok(b) => b,
        Err(errno) if errno == libc::ENODATA || errno == libc::ENOTSUP => return Ok(()),
        Err(_) => return Err(RuntimeError::UntrustedDir),
    };
    let len = buf.len();
    if len < 4 {
        return Err(RuntimeError::UntrustedDir);
    }
    let version = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if version != 2 {
        return Err(RuntimeError::UntrustedDir);
    }
    const ACL_USER_OBJ: u16 = 0x0001;
    const ACL_MASK: u16 = 0x0010;
    const ACL_WRITE: u16 = 0x0002;

    let mut pos = 4;
    while pos + 8 <= len {
        let tag = u16::from_le_bytes([buf[pos], buf[pos + 1]]);
        let perm = u16::from_le_bytes([buf[pos + 2], buf[pos + 3]]);
        if tag != ACL_USER_OBJ && tag != ACL_MASK && (perm & ACL_WRITE) != 0 {
            return Err(RuntimeError::UntrustedDir);
        }
        pos += 8;
    }
    if pos != len {
        return Err(RuntimeError::UntrustedDir); // trailing bytes: malformed entry
    }
    Ok(())
}

/// S-E: the root is established WITHOUT following any symlink along the whole absolute chain
/// (every component is opened with `O_NOFOLLOW | O_DIRECTORY` relative to its parent, starting at
/// `/`), so a symlinked ancestor can no longer redirect the root to another tree whose final
/// directory happens to pass the owner/permission check. Refused when the chain contains a link,
/// a `..`/`.` component, or the writer boundary of the final directory cannot be proven.
pub fn open_trusted_root_dir(root: &Path) -> Result<OwnedFd, RuntimeError> {
    let cur = open_dir_nofollow_chain(root)?;
    verify_trusted_dir(cur.as_raw_fd())?;
    Ok(cur)
}

/// Opens an absolute directory following NO symlink in any component (no trust check).
pub fn open_dir_nofollow_chain(root: &Path) -> Result<OwnedFd, RuntimeError> {
    use std::path::Component;
    if !root.is_absolute() {
        return Err(RuntimeError::PathTraversalOrSymlink);
    }
    let mut cur = open_filesystem_root()?;
    for comp in root.components() {
        match comp {
            Component::RootDir => {}
            Component::Normal(name) => {
                let name = name.to_str().ok_or(RuntimeError::PathTraversalOrSymlink)?;
                let c_name = cstr(name)?;
                cur = openat_dir_nofollow(cur.as_raw_fd(), &c_name)
                    .map_err(|_| RuntimeError::PathTraversalOrSymlink)?;
            }
            _ => return Err(RuntimeError::PathTraversalOrSymlink),
        }
    }
    Ok(cur)
}

/// S-E: like [`open_dir_nofollow_chain`], but a MISSING component is created with `mkdirat` on
/// the descriptor of its already-opened parent (never through the raw path). A symlink or a
/// non-directory anywhere in the chain is refused BEFORE anything is created below it.
pub fn ensure_dir_nofollow_chain(dir: &Path) -> Result<OwnedFd, RuntimeError> {
    use std::path::Component;
    if !dir.is_absolute() {
        return Err(RuntimeError::PathTraversalOrSymlink);
    }
    let mut cur = open_filesystem_root()?;
    for comp in dir.components() {
        match comp {
            Component::RootDir => {}
            Component::Normal(name) => {
                let name = name.to_str().ok_or(RuntimeError::PathTraversalOrSymlink)?;
                let c_name = cstr(name)?;
                cur = match openat_dir_nofollow(cur.as_raw_fd(), &c_name) {
                    Ok(fd) => fd,
                    Err(RuntimeError::NotFound) => {
                        if unsafe { libc::mkdirat(cur.as_raw_fd(), c_name.as_ptr(), 0o755) } != 0
                            && std::io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST)
                        {
                            return Err(RuntimeError::Io);
                        }
                        openat_dir_nofollow(cur.as_raw_fd(), &c_name)?
                    }
                    Err(e) => return Err(e),
                };
            }
            _ => return Err(RuntimeError::PathTraversalOrSymlink),
        }
    }
    Ok(cur)
}

/// Lists a directory through its descriptor (not through a name): the entries are those of the
/// validated inode even if the name is swapped meanwhile. Returns `(name, is_dir, is_regular)`;
/// symlinks and special files are reported as neither.
pub fn list_dir_fd(dir_fd: RawFd) -> Result<Vec<(String, bool, bool)>, RuntimeError> {
    let proc_path = format!("/proc/self/fd/{dir_fd}");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&proc_path)
        .map_err(|_| RuntimeError::Io)?
        .flatten()
    {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let c_name = cstr(&name)?;
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(dir_fd, c_name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) }
            != 0
        {
            continue;
        }
        let kind = st.st_mode & libc::S_IFMT;
        out.push((name, kind == libc::S_IFDIR, kind == libc::S_IFREG));
    }
    Ok(out)
}

pub fn open_subdir_nofollow(dir_fd: RawFd, name: &str) -> Result<OwnedFd, RuntimeError> {
    openat_dir_nofollow(dir_fd, &cstr(name)?)
}

fn open_filesystem_root() -> Result<OwnedFd, RuntimeError> {
    let fd = unsafe {
        libc::open(
            c"/".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(RuntimeError::Io);
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Anchored traversal of relative directory components under `root_fd`,
/// using `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)` where available,
/// with `verify_trusted_dir` enforced on every directory traversed.
pub fn open_dir_anchored(
    root: &Path,
    rel_dirs: &[String],
    create_missing: bool,
) -> Result<OwnedFd, RuntimeError> {
    let mut cur = open_trusted_root_dir(root)?;
    for comp in rel_dirs {
        let c_comp = cstr(comp)?;
        let next = match try_openat2_dir(cur.as_raw_fd(), &c_comp) {
            Ok(fd) => fd,
            Err(OpenAt2Err::NotFound) if create_missing => {
                if unsafe { libc::mkdirat(cur.as_raw_fd(), c_comp.as_ptr(), 0o755) } != 0 {
                    let err = std::io::Error::last_os_error();
                    if err.raw_os_error() != Some(libc::EEXIST) {
                        return Err(RuntimeError::Io);
                    }
                }
                openat_dir_nofollow(cur.as_raw_fd(), &c_comp)?
            }
            Err(OpenAt2Err::Unsupported) => match openat_dir_nofollow(cur.as_raw_fd(), &c_comp) {
                Ok(fd) => fd,
                Err(RuntimeError::NotFound) if create_missing => {
                    if unsafe { libc::mkdirat(cur.as_raw_fd(), c_comp.as_ptr(), 0o755) } != 0 {
                        let err = std::io::Error::last_os_error();
                        if err.raw_os_error() != Some(libc::EEXIST) {
                            return Err(RuntimeError::Io);
                        }
                    }
                    openat_dir_nofollow(cur.as_raw_fd(), &c_comp)?
                }
                Err(e) => return Err(e),
            },
            Err(OpenAt2Err::NotFound) => return Err(RuntimeError::NotFound),
            Err(OpenAt2Err::SymlinkOrBoundary) => return Err(RuntimeError::PathTraversalOrSymlink),
            Err(OpenAt2Err::Io) => return Err(RuntimeError::Io),
        };
        verify_trusted_dir(next.as_raw_fd())?;
        cur = next;
    }
    Ok(cur)
}

enum OpenAt2Err {
    Unsupported,
    NotFound,
    SymlinkOrBoundary,
    Io,
}

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

const RESOLVE_BENEATH: u64 = 0x08;
const RESOLVE_NO_SYMLINKS: u64 = 0x04;

fn try_openat2_dir(dir_fd: RawFd, name: &CStr) -> Result<OwnedFd, OpenAt2Err> {
    let how = OpenHow {
        flags: (libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) as u64,
        mode: 0,
        resolve: RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS,
    };
    let rc = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir_fd,
            name.as_ptr(),
            &how as *const OpenHow,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if rc >= 0 {
        return Ok(unsafe { OwnedFd::from_raw_fd(rc as RawFd) });
    }
    let err = std::io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::ENOSYS) => Err(OpenAt2Err::Unsupported),
        Some(libc::ENOENT) => Err(OpenAt2Err::NotFound),
        Some(libc::ELOOP) | Some(libc::EXDEV) | Some(libc::ENOTDIR) => {
            Err(OpenAt2Err::SymlinkOrBoundary)
        }
        _ => Err(OpenAt2Err::Io),
    }
}

fn openat_dir_nofollow(dir_fd: RawFd, name: &CStr) -> Result<OwnedFd, RuntimeError> {
    let fd = unsafe {
        libc::openat(
            dir_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::ENOENT) => Err(RuntimeError::NotFound),
            Some(libc::ELOOP) | Some(libc::ENOTDIR) => Err(RuntimeError::PathTraversalOrSymlink),
            _ => Err(RuntimeError::Io),
        };
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub fn fstat_regular(fd: RawFd) -> Result<FileIdentity, RuntimeError> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(RuntimeError::Io);
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err(RuntimeError::PathTraversalOrSymlink);
    }
    Ok(FileIdentity {
        dev: st.st_dev as u64,
        ino: st.st_ino as u64,
        size: st.st_size.max(0) as u64,
    })
}

pub fn fstatat_regular_nofollow(dir_fd: RawFd, name: &str) -> Result<FileIdentity, RuntimeError> {
    let c_name = cstr(name)?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatat(dir_fd, c_name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        let err = std::io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::ENOENT) => Err(RuntimeError::NotFound),
            _ => Err(RuntimeError::Io),
        };
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err(RuntimeError::PathTraversalOrSymlink);
    }
    Ok(FileIdentity {
        dev: st.st_dev as u64,
        ino: st.st_ino as u64,
        size: st.st_size.max(0) as u64,
    })
}

pub fn openat_regular_readonly(
    dir_fd: RawFd,
    name: &str,
) -> Result<(File, FileIdentity), RuntimeError> {
    let c_name = cstr(name)?;
    let fd = unsafe {
        libc::openat(
            dir_fd,
            c_name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::ENOENT) => Err(RuntimeError::NotFound),
            Some(libc::ELOOP) => Err(RuntimeError::PathTraversalOrSymlink),
            _ => Err(RuntimeError::Io),
        };
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let ident = fstat_regular(file.as_raw_fd())?;
    Ok((file, ident))
}

pub fn open_regular_in_roots(
    roots: &[PathBuf],
    target: &Path,
) -> Result<(File, FileIdentity), RuntimeError> {
    let (root, comps) = match_in_roots(roots, target)?;
    let (file_name, dir_comps) = comps
        .split_last()
        .ok_or(RuntimeError::PathTraversalOrSymlink)?;
    let dir_fd = open_dir_anchored(root, dir_comps, false)?;
    openat_regular_readonly(dir_fd.as_raw_fd(), file_name)
}

pub fn compute_sha256_file(file: &mut File) -> Result<String, RuntimeError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|_| RuntimeError::Io)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn compute_sha256_anchored(roots: &[PathBuf], target: &Path) -> Result<String, RuntimeError> {
    let (mut file, _) = open_regular_in_roots(roots, target)?;
    compute_sha256_file(&mut file)
}

pub fn renameat2_noreplace(
    src_dir_fd: RawFd,
    src_name: &str,
    dst_dir_fd: RawFd,
    dst_name: &str,
) -> Result<(), RuntimeError> {
    let c_src = cstr(src_name)?;
    let c_dst = cstr(dst_name)?;

    if failpoints::should_force_exdev() && src_dir_fd != dst_dir_fd {
        return Err(RuntimeError::Io);
    }

    let errno = if failpoints::should_force_rename_unsupported() {
        Some(libc::ENOSYS)
    } else {
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                src_dir_fd,
                c_src.as_ptr(),
                dst_dir_fd,
                c_dst.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        std::io::Error::last_os_error().raw_os_error()
    };
    match errno {
        Some(libc::EEXIST) => Err(RuntimeError::AlreadyExists),
        Some(libc::EXDEV) => Err(RuntimeError::Io), // caller handles EXDEV explicitly via renameat2_noreplace_raw
        Some(libc::ENOSYS) | Some(libc::EINVAL) => {
            // Portable fallback: linkat(flags=0) + unlinkat(src)
            if unsafe { libc::linkat(src_dir_fd, c_src.as_ptr(), dst_dir_fd, c_dst.as_ptr(), 0) }
                != 0
            {
                let lerr = std::io::Error::last_os_error();
                if lerr.raw_os_error() == Some(libc::EEXIST) {
                    return Err(RuntimeError::AlreadyExists);
                }
                return Err(RuntimeError::Io);
            }
            if unsafe { libc::unlinkat(src_dir_fd, c_src.as_ptr(), 0) } != 0 {
                return Err(RuntimeError::Io);
            }
            Ok(())
        }
        _ => Err(RuntimeError::Io),
    }
}

/// S-B: `renameat2(RENAME_NOREPLACE)` with NO fallback. Where the kernel/filesystem cannot do it
/// atomically (`ENOSYS`/`EINVAL`) nothing is touched and `AtomicRenameUnavailable` is returned
/// (the generic helper's `linkat` + `unlinkat` fallback would remove the original NAME before the
/// moved entry could be checked).
pub fn renameat2_noreplace_atomic(
    src_dir_fd: RawFd,
    src_name: &str,
    dst_dir_fd: RawFd,
    dst_name: &str,
) -> Result<(), RuntimeError> {
    let c_src = cstr(src_name)?;
    let c_dst = cstr(dst_name)?;
    if failpoints::should_force_rename_unsupported() {
        return Err(RuntimeError::AtomicRenameUnavailable);
    }
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            src_dir_fd,
            c_src.as_ptr(),
            dst_dir_fd,
            c_dst.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        return Ok(());
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::EEXIST) => Err(RuntimeError::AlreadyExists),
        Some(libc::ENOSYS) | Some(libc::EINVAL) => Err(RuntimeError::AtomicRenameUnavailable),
        _ => Err(RuntimeError::Io),
    }
}

pub enum SameFsMove {
    Moved,
    Exdev,
}

pub fn try_same_fs_noreplace(
    src_dir_fd: RawFd,
    src_name: &str,
    dst_dir_fd: RawFd,
    dst_name: &str,
    expected_src: FileIdentity,
) -> Result<SameFsMove, RuntimeError> {
    if failpoints::should_force_exdev() {
        return Ok(SameFsMove::Exdev);
    }
    let current = fstatat_regular_nofollow(src_dir_fd, src_name)?;
    if current.dev != expected_src.dev || current.ino != expected_src.ino {
        return Err(RuntimeError::UnexpectedConcurrentInodeChange);
    }

    let c_src = cstr(src_name)?;
    let c_dst = cstr(dst_name)?;
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            src_dir_fd,
            c_src.as_ptr(),
            dst_dir_fd,
            c_dst.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        return Ok(SameFsMove::Moved);
    }
    let err = std::io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::EXDEV) => Ok(SameFsMove::Exdev),
        Some(libc::EEXIST) => Err(RuntimeError::AlreadyExists),
        Some(libc::ENOSYS) | Some(libc::EINVAL) => {
            if unsafe { libc::linkat(src_dir_fd, c_src.as_ptr(), dst_dir_fd, c_dst.as_ptr(), 0) }
                != 0
            {
                let lerr = std::io::Error::last_os_error();
                return match lerr.raw_os_error() {
                    Some(libc::EXDEV) => Ok(SameFsMove::Exdev),
                    Some(libc::EEXIST) => Err(RuntimeError::AlreadyExists),
                    _ => Err(RuntimeError::Io),
                };
            }
            let post = fstatat_regular_nofollow(src_dir_fd, src_name)?;
            if post.dev != expected_src.dev || post.ino != expected_src.ino {
                return Err(RuntimeError::UnexpectedConcurrentInodeChange);
            }
            if unsafe { libc::unlinkat(src_dir_fd, c_src.as_ptr(), 0) } != 0 {
                return Err(RuntimeError::Io);
            }
            Ok(SameFsMove::Moved)
        }
        _ => Err(RuntimeError::Io),
    }
}

pub fn unlinkat_verified(
    dir_fd: RawFd,
    name: &str,
    expected_dev: u64,
    expected_ino: u64,
) -> Result<(), RuntimeError> {
    let st = fstatat_regular_nofollow(dir_fd, name)?;
    if st.dev != expected_dev || st.ino != expected_ino {
        return Err(RuntimeError::UnexpectedConcurrentInodeChange);
    }
    let c_name = cstr(name)?;
    if unsafe { libc::unlinkat(dir_fd, c_name.as_ptr(), 0) } != 0 {
        return Err(RuntimeError::Io);
    }
    Ok(())
}

pub fn unlink_verified_in_roots(roots: &[PathBuf], target: &Path) -> Result<(), RuntimeError> {
    let (root, comps) = match_in_roots(roots, target)?;
    let (file_name, dir_comps) = comps
        .split_last()
        .ok_or(RuntimeError::PathTraversalOrSymlink)?;
    let dir_fd = open_dir_anchored(root, dir_comps, false)?;
    let st = fstatat_regular_nofollow(dir_fd.as_raw_fd(), file_name)?;
    unlinkat_verified(dir_fd.as_raw_fd(), file_name, st.dev, st.ino)
}

/// Prefix of the hidden quarantine name used by [`unlink_catalogued_in_roots`]; the extension is
/// not a supported ebook one, so the watcher and the scanners ignore it.
pub const DELETE_QUARANTINE_PREFIX: &str = ".mai-delete-";

/// S-B: physical delete of a CATALOGUED file. Anchored in the configured roots (no `..`, no
/// symlinks), the file is opened (fd + `(dev, ino)`), its SHA-256 is computed through that fd and
/// compared with the catalogue (`expected_sha`; `None` = identity not provable => refused).
///
/// `unlinkat` takes a NAME, not an inode, so checking `(dev, ino)` and then unlinking the name
/// leaves a window in which another process can swap the entry. Closed by quarantine: the entry
/// is first moved atomically (`renameat2(RENAME_NOREPLACE)`, same anchored directory) to a fresh
/// hidden name; whatever was moved is then checked against the hashed fd (`dev`, `ino`, size).
/// Only a match is unlinked (from the quarantine name). A mismatch is moved back to the original
/// name with `RENAME_NOREPLACE` (if that name was re-occupied meanwhile it stays under the
/// quarantine name: never overwritten, never deleted) and the call returns `IdentityMismatch`.
///
/// Residual limit: between the check of the quarantine name and its `unlinkat`, a process that
/// deliberately targets that fresh random name can still replace it (rename over it). Swapping
/// the catalogued name itself can no longer redirect the delete.
pub fn unlink_catalogued_in_roots(
    roots: &[PathBuf],
    target: &Path,
    expected_sha: Option<&str>,
) -> Result<(), RuntimeError> {
    let (root, comps) = match_in_roots(roots, target)?;
    let (file_name, dir_comps) = comps
        .split_last()
        .ok_or(RuntimeError::PathTraversalOrSymlink)?;
    let dir_fd = open_dir_anchored(root, dir_comps, false)?;
    let dir = dir_fd.as_raw_fd();
    let (mut file, ident) = openat_regular_readonly(dir, file_name)?;
    let Some(expected) = expected_sha else {
        return Err(RuntimeError::IdentityMismatch);
    };
    if compute_sha256_file(&mut file)? != expected {
        return Err(RuntimeError::IdentityMismatch);
    }
    let hashed = fstat_regular(file.as_raw_fd())?;
    failpoints::check("delete_identity_verified")?;

    let quarantine = format!(
        "{DELETE_QUARANTINE_PREFIX}{}.del",
        uuid::Uuid::new_v4().simple()
    );
    renameat2_noreplace_atomic(dir, file_name, dir, &quarantine)?;
    let moved = fstatat_regular_nofollow(dir, &quarantine);
    let same = matches!(&moved, Ok(m) if m.dev == ident.dev && m.ino == ident.ino && m.size == hashed.size)
        && hashed.size == ident.size;
    if !same {
        failpoints::check("delete_quarantine_restore")?;
        // Not the hashed inode (or not provable): give the entry back, never overwrite.
        let _ = renameat2_noreplace_atomic(dir, &quarantine, dir, file_name);
        return Err(RuntimeError::IdentityMismatch);
    }
    failpoints::check("delete_after_quarantine")?;
    let c_q = cstr(&quarantine)?;
    if unsafe { libc::unlinkat(dir, c_q.as_ptr(), 0) } != 0 {
        let _ = renameat2_noreplace_atomic(dir, &quarantine, dir, file_name);
        return Err(RuntimeError::Io);
    }
    Ok(())
}

/// `true` only for the exact staging name of an upload: `.mai-upload-<32 lowercase hex>.part`.
pub fn is_upload_staging_name(name: &str) -> bool {
    name.strip_prefix(".mai-upload-")
        .and_then(|r| r.strip_suffix(".part"))
        .is_some_and(|h| h.len() == 32 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// Held for the whole life of an API process: a SHARED `flock` on the staging directory itself.
/// Uploads stage their partials THROUGH this guard ([`StagingDirLock::create_staged`]), i.e. in
/// exactly the directory that is locked; without a guard there is no staging at all.
pub struct StagingDirLock {
    dir_fd: OwnedFd,
}

impl StagingDirLock {
    /// Creates an exclusive staged file in the LOCKED directory (a duplicate of the locked
    /// descriptor travels with the file; the name is never re-resolved).
    pub fn create_staged(&self, file_name: &str) -> Result<StagedUploadFile, RuntimeError> {
        let dup = unsafe { libc::fcntl(self.dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if dup < 0 {
            return Err(RuntimeError::Io);
        }
        StagedUploadFile::create_in_dir_fd(unsafe { OwnedFd::from_raw_fd(dup) }, file_name)
    }
}

/// Boot cleanup (S-A, after a kill) made safe for instances that SHARE the staging directory but
/// not the database (the instance lock is per database directory):
/// - `flock(LOCK_EX | LOCK_NB)` on the anchored staging directory: obtained only if no other live
///   API holds it. Then (and only then) orphan partials are removed: regular files with the EXACT
///   staging name. Returns `Some(removed)`.
/// - Not obtained: another live instance may own partials there; nothing is touched (`None`).
///
/// In both cases the lock is then held SHARED for the process lifetime (the returned guard), so a
/// later booting instance cannot obtain the exclusive lock while this one may be uploading.
pub fn lock_staging_dir_and_clean(
    roots: &[PathBuf],
    dir: &Path,
) -> Result<(StagingDirLock, Option<usize>), RuntimeError> {
    failpoints::check("staging_lock_open")?;
    let (root, comps) = match_in_roots(roots, dir)?;
    let dir_fd = open_dir_anchored(root, &comps, false)?;
    let fd = dir_fd.as_raw_fd();
    let cleaned = if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        let mut removed = 0;
        let listed = list_dir_fd(fd)?;
        failpoints::check("staging_cleanup_listed")?;
        for (name, _is_dir, is_regular) in listed {
            if !is_regular || !is_upload_staging_name(&name) {
                continue;
            }
            // NB1: an entry that vanished between listing and stat is skipped, not fatal.
            let Ok(st) = fstatat_regular_nofollow(fd, &name) else {
                continue;
            };
            if unlinkat_verified(fd, &name, st.dev, st.ino).is_ok() {
                removed += 1;
            }
        }
        Some(removed)
    } else {
        None
    };
    // EX -> SH (or a fresh SH): blocks only while another instance is cleaning at its own boot.
    if unsafe { libc::flock(fd, libc::LOCK_SH) } != 0 {
        return Err(RuntimeError::Io);
    }
    Ok((StagingDirLock { dir_fd }, cleaned))
}

/// Anchored exclusive file writer with RAII/`Drop` cleanup for streaming uploads.
pub struct StagedUploadFile {
    dir_fd: OwnedFd,
    file_name: String,
    file: Option<File>,
    ident: FileIdentity,
    persisted: bool,
}

impl StagedUploadFile {
    pub fn create_in_root(root: &Path, file_name: &str) -> Result<Self, RuntimeError> {
        Self::create_in_dir_fd(open_dir_anchored(root, &[], true)?, file_name)
    }

    /// Exclusive creation in an already validated (and owned) directory descriptor.
    pub fn create_in_dir_fd(dir_fd: OwnedFd, file_name: &str) -> Result<Self, RuntimeError> {
        Self::create_with_mode(dir_fd, file_name, 0o644)
    }

    /// Private bibliography export, including during staging.
    pub fn create_private(dir_fd: OwnedFd, file_name: &str) -> Result<Self, RuntimeError> {
        Self::create_with_mode(dir_fd, file_name, 0o600)
    }

    fn create_with_mode(dir_fd: OwnedFd, file_name: &str, mode: libc::c_uint) -> Result<Self, RuntimeError> {
        let c_name = cstr(file_name)?;
        let fd = unsafe {
            libc::openat(
                dir_fd.as_raw_fd(),
                c_name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                mode,
            )
        };
        if fd < 0 {
            let err = std::io::Error::last_os_error();
            return match err.raw_os_error() {
                Some(libc::EEXIST) => Err(RuntimeError::AlreadyExists),
                Some(libc::ELOOP) => Err(RuntimeError::PathTraversalOrSymlink),
                _ => Err(RuntimeError::Io),
            };
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let ident = fstat_regular(file.as_raw_fd())?;
        Ok(Self {
            dir_fd,
            file_name: file_name.to_string(),
            file: Some(file),
            ident,
            persisted: false,
        })
    }

    pub fn write_all(&mut self, data: &[u8]) -> Result<(), RuntimeError> {
        let f = self.file.as_mut().ok_or(RuntimeError::Io)?;
        f.write_all(data).map_err(|_| RuntimeError::Io)
    }

    pub fn sync_all(&mut self) -> Result<(), RuntimeError> {
        let f = self.file.as_mut().ok_or(RuntimeError::Io)?;
        f.sync_all().map_err(|_| RuntimeError::Io)
    }

    pub fn identity(&self) -> FileIdentity {
        self.ident
    }

    /// S-A: makes the (complete, synced) staged file visible under `final_name` with an atomic,
    /// anchored `renameat2(RENAME_NOREPLACE)` in the same directory, after re-checking that the
    /// staged name still is this very inode. Until then the file lives under a name the watcher
    /// and the scanners ignore (`*.part`). On any error the staged file stays owned (Drop cleans).
    pub fn publish(&mut self, final_name: &str) -> Result<(), RuntimeError> {
        let cur = fstatat_regular_nofollow(self.dir_fd.as_raw_fd(), &self.file_name)?;
        if cur.dev != self.ident.dev || cur.ino != self.ident.ino {
            return Err(RuntimeError::UnexpectedConcurrentInodeChange);
        }
        renameat2_noreplace(
            self.dir_fd.as_raw_fd(),
            &self.file_name,
            self.dir_fd.as_raw_fd(),
            final_name,
        )?;
        self.file_name = final_name.to_string();
        Ok(())
    }

    pub fn persist(mut self) {
        self.persisted = true;
    }

    /// S-A: decides the fate of a PUBLISHED upload while `op_lock` is held: `keep()` is evaluated
    /// (e.g. "does the catalogue reference this path?") and, if false, the file is removed BEFORE
    /// the lock is released, so no concurrent ingestion (watcher/scan) can reference the entry
    /// between the decision and the removal. Returns `keep()`.
    pub fn settle_under_lock(
        self,
        op_lock: &crate::lock::OperationLock,
        keep: impl FnOnce() -> bool,
    ) -> bool {
        let _guard = op_lock.acquire_blocking();
        let kept = keep();
        if kept {
            self.persist();
        } else {
            drop(self);
        }
        kept
    }
}

impl Drop for StagedUploadFile {
    fn drop(&mut self) {
        if !self.persisted {
            let _ = self.file.take();
            let _ = failpoints::check("staged_upload_before_unlink");
            let _ = unlinkat_verified(
                self.dir_fd.as_raw_fd(),
                &self.file_name,
                self.ident.dev,
                self.ident.ino,
            );
        }
    }
}

pub fn create_exclusive_tmp(
    dir_fd: RawFd,
    tmp_name: &str,
) -> Result<(File, FileIdentity), RuntimeError> {
    create_exclusive_tmp_mode(dir_fd, tmp_name, 0o644)
}

/// Like [`create_exclusive_tmp`], but the file is CREATED with `mode` (still subject to the umask, which only
/// removes bits): no window with a wider mode followed by a `fchmod` (SPEC-UPD R6, n1).
pub fn create_exclusive_tmp_mode(
    dir_fd: RawFd,
    tmp_name: &str,
    mode: u32,
) -> Result<(File, FileIdentity), RuntimeError> {
    let c_name = cstr(tmp_name)?;
    // SAFETY: `c_name` is a valid NUL-terminated string that outlives the call; `dir_fd` is only read by the
    // kernel; `mode` is passed as the variadic `mode_t` argument that `O_CREAT` requires.
    let fd = unsafe {
        libc::openat(
            dir_fd,
            c_name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode as libc::c_uint,
        )
    };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::EEXIST) => Err(RuntimeError::AlreadyExists),
            Some(libc::ELOOP) => Err(RuntimeError::PathTraversalOrSymlink),
            _ => Err(RuntimeError::Io),
        };
    }
    // SAFETY: `fd` was just returned by a successful `openat`, so it is an open descriptor that nothing else owns.
    let file = unsafe { File::from_raw_fd(fd) };
    let ident = fstat_regular(file.as_raw_fd())?;
    Ok((file, ident))
}

/// SPEC-UPD R8: `linkat(flags = 0)`: a new name for the same inode, never replacing an existing one
/// (`EEXIST` -> `AlreadyExists`). A symlink at `src` is linked itself, not followed.
pub fn linkat_noreplace(
    src_dir_fd: RawFd,
    src_name: &str,
    dst_dir_fd: RawFd,
    dst_name: &str,
) -> Result<(), RuntimeError> {
    let c_src = cstr(src_name)?;
    let c_dst = cstr(dst_name)?;
    // SAFETY: both names are valid NUL-terminated strings that outlive the call; the descriptors are only read.
    let rc = unsafe { libc::linkat(src_dir_fd, c_src.as_ptr(), dst_dir_fd, c_dst.as_ptr(), 0) };
    if rc == 0 {
        return Ok(());
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::EEXIST) => Err(RuntimeError::AlreadyExists),
        Some(libc::ENOENT) => Err(RuntimeError::NotFound),
        _ => Err(RuntimeError::Io),
    }
}

/// SPEC-UPD R8: `renameat`: atomically puts `src` under `dst`, replacing whatever `dst` was (the old inode
/// stays alive for anyone who has it open or linked).
pub fn renameat_replace(
    src_dir_fd: RawFd,
    src_name: &str,
    dst_dir_fd: RawFd,
    dst_name: &str,
) -> Result<(), RuntimeError> {
    let c_src = cstr(src_name)?;
    let c_dst = cstr(dst_name)?;
    // SAFETY: both names are valid NUL-terminated strings that outlive the call; the descriptors are only read.
    let rc = unsafe { libc::renameat(src_dir_fd, c_src.as_ptr(), dst_dir_fd, c_dst.as_ptr()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(RuntimeError::Io)
    }
}

/// `fsync` of a directory descriptor: makes a `rename` or `unlink` in it durable.
pub fn fsync_dir_fd(dir_fd: RawFd) -> Result<(), RuntimeError> {
    // SAFETY: `fsync` only reads the descriptor number; the caller keeps the descriptor open for the call.
    if unsafe { libc::fsync(dir_fd) } == 0 {
        Ok(())
    } else {
        Err(RuntimeError::Io)
    }
}

/// SPEC-UPD R5: is one directory of an ancestor chain trustworthy, given its owner and mode (`st_mode`, with or
/// without the type bits) and the effective uid? Owner must be that user or root, and nobody else may write to
/// it. The only exception is a root directory with the sticky bit (like `/tmp`), where others cannot rename or
/// remove entries they do not own. A user-owned sticky directory is NOT an exception: it is theirs to loosen.
pub fn chain_entry_trusted(uid: u32, mode: u32, euid: u32) -> bool {
    let perms = mode & 0o7777;
    if uid != euid && uid != 0 {
        return false;
    }
    if perms & 0o022 == 0 {
        return true;
    }
    uid == 0 && perms & 0o1000 != 0
}

fn check_chain_entry(fd: RawFd, euid: u32) -> Result<(), RuntimeError> {
    // SAFETY: `st` is a plain-old-data struct that `fstat` fully initializes before we read it; `fd` is open.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is an open descriptor owned by the caller and `st` is a valid, writable `stat`.
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(RuntimeError::Io);
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR {
        return Err(RuntimeError::PathTraversalOrSymlink);
    }
    if chain_entry_trusted(st.st_uid, st.st_mode, euid) {
        Ok(())
    } else {
        Err(RuntimeError::UntrustedDir)
    }
}

/// SPEC-UPD R5/B2: opens an absolute directory without following any symlink and checks EVERY component, from
/// `/` down, with `fstat` on the descriptor that was just opened (never by name): owner and write permission by
/// [`chain_entry_trusted`]. The last directory also passes [`verify_trusted_dir`] (owner = the effective user,
/// no write by group or others, no write ACL). Every descriptor is `O_CLOEXEC`. `.` and `..` are refused.
pub fn open_trusted_chain(path: &Path) -> Result<OwnedFd, RuntimeError> {
    use std::os::unix::ffi::OsStrExt;
    if !path.is_absolute() {
        return Err(RuntimeError::PathTraversalOrSymlink);
    }
    // `Path::components` drops a `.` in the middle: look at the raw segments.
    if path.as_os_str().as_bytes().split(|b| *b == b'/').any(|s| s == b"." || s == b"..") {
        return Err(RuntimeError::PathTraversalOrSymlink);
    }
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    let mut cur = open_filesystem_root()?;
    check_chain_entry(cur.as_raw_fd(), euid)?;
    for comp in path.components() {
        match comp {
            Component::RootDir => {}
            Component::Normal(name) => {
                let name = name.to_str().ok_or(RuntimeError::PathTraversalOrSymlink)?;
                cur = openat_dir_nofollow(cur.as_raw_fd(), &cstr(name)?)?;
                check_chain_entry(cur.as_raw_fd(), euid)?;
            }
            _ => return Err(RuntimeError::PathTraversalOrSymlink),
        }
    }
    verify_trusted_dir(cur.as_raw_fd())?;
    Ok(cur)
}

pub fn copy_fd_to_tmp_verified(
    src_file: &mut File,
    dst_file: &mut File,
    expected_sha256: Option<&str>,
) -> Result<String, RuntimeError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = src_file.read(&mut buf).map_err(|_| RuntimeError::Io)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        dst_file
            .write_all(&buf[..n])
            .map_err(|_| RuntimeError::Io)?;
    }
    dst_file.sync_all().map_err(|_| RuntimeError::Io)?;
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if let Some(expected) = expected_sha256 {
        if digest != expected {
            return Err(RuntimeError::UnexpectedConcurrentInodeChange);
        }
    }
    Ok(digest)
}

#[cfg(test)]
mod acl_tests {
    use super::acl_decision;
    use crate::error::RuntimeError;

    fn acl(entries: &[(u16, u16)]) -> Vec<u8> {
        let mut v = 2u32.to_le_bytes().to_vec();
        for (tag, perm) in entries {
            v.extend(tag.to_le_bytes());
            v.extend(perm.to_le_bytes());
            v.extend(0u32.to_le_bytes());
        }
        v
    }

    #[test]
    fn only_proven_absence_of_write_grants_passes() {
        assert!(acl_decision(Err(libc::ENODATA)).is_ok());
        assert!(acl_decision(Err(libc::ENOTSUP)).is_ok());
        for errno in [libc::EIO, libc::ERANGE, libc::EPERM, libc::EACCES, 0] {
            assert!(
                matches!(acl_decision(Err(errno)), Err(RuntimeError::UntrustedDir)),
                "errno {errno} is inconclusive and must refuse"
            );
        }
        assert!(acl_decision(Ok(&acl(&[(1, 6), (4, 4), (0x10, 6), (0x20, 4)]))).is_ok());
        assert!(
            acl_decision(Ok(&acl(&[(1, 6), (2, 2)]))).is_err(),
            "named user with write"
        );
        assert!(
            acl_decision(Ok(&[2, 0, 0, 0, 1])).is_err(),
            "truncated entry"
        );
        assert!(acl_decision(Ok(&[1, 0, 0, 0])).is_err(), "unknown version");
        assert!(acl_decision(Ok(&[])).is_err());
    }
}
