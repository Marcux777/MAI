use std::io::Read;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use tempfile::TempDir;

const MAX_PIPE_BYTES: u64 = 8 * 1024 * 1024;

pub fn command_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if is_executable_file(&candidate) {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
}

/// C4/C5 (Security, rev. 13 and fix14 review): set up in the forked helper, before `execve`:
/// - `PR_SET_PDEATHSIG(SIGKILL)`, then `getppid()` checked against this process: the helper never
///   outlives `mai-api` (not even a SIGKILL of it), and a parent that died before the `prctl`
///   aborts the spawn. NOTE (VSDD O1): the death signal is tied to the THREAD that forked the
///   helper, not to the `mai-api` process: it fires when that thread exits. This is correct here
///   because `run_helper` is called and waits for the helper to the end (`try_wait` loop below) on
///   that same thread, so the thread outlives the helper; spawning a helper from a short-lived
///   thread that returns before the helper ends would kill it early;
/// - every descriptor from 3 up is made close-on-exec (`close_range(3, ~0, CLOSE_RANGE_CLOEXEC)`),
///   including any inherited by `mai-api` or opened without `O_CLOEXEC`; THEN close-on-exec is
///   cleared on `inherit_fd` only (the pinned source). The helper gets 0, 1, 2 and that one.
fn harden_helper(cmd: &mut Command, inherit_fd: Option<i32>) {
    use std::os::unix::process::CommandExt;
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: the closure runs in the forked child between `fork` and `execve`. It only makes the
    // async-signal-safe syscalls `prctl`, `getppid`, `close_range` (raw `syscall`) and `fcntl`,
    // allocates nothing and touches no shared state; `last_os_error`/`from_raw_os_error` only
    // build an error value from `errno`. `close_range` with `CLOSE_RANGE_CLOEXEC` closes nothing:
    // it only flags the descriptors, so the error pipe of `Command` (already close-on-exec) and
    // the stdio already in place on 0-2 are untouched. A kernel without it fails the spawn.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            if libc::syscall(
                libc::SYS_close_range,
                3 as libc::c_uint,
                libc::c_uint::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            if let Some(fd) = inherit_fd {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

/// C4: the pinned source descriptor could not be handed to a helper. The extraction fails closed
/// (`E_SOURCE_PIN_UNAVAILABLE`); the helper never reads the source by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourcePinUnavailable;

/// C5: private (0700) directory for the rendered page images, whatever the umask.
pub(crate) fn private_tempdir() -> std::io::Result<TempDir> {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .prefix("mai-ocr-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
}

/// N16.5: the ONLY variables a helper receives (`env_clear` + this list, when present). No `MAI_*`
/// (API token, credentials) ever reaches `pdftotext`/`pdftoppm`/`tesseract`.
pub const HELPER_ENV_ALLOWLIST: [&str; 7] = [
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "TESSDATA_PREFIX",
    "OMP_THREAD_LIMIT",
];

/// Runs a helper with a closed environment, stdin on `/dev/null` and only fds 0, 1, 2 plus,
/// when given, the pinned `source` (typed: kept open under the SAME number, so the helper's own
/// `/proc/self/fd/<n>` alias resolves to it; N16.5/C4). `Ok(None)`: the helper failed or timed
/// out. `Err`: `source` could not be handed over (fail closed).
pub fn run_command_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
    source: Option<BorrowedFd<'_>>,
) -> Result<Option<String>, SourcePinUnavailable> {
    run_helper(program, args, timeout, source.map(|fd| fd.as_raw_fd()))
}

fn run_helper(
    program: &str,
    args: &[&str],
    timeout: Duration,
    inherit_fd: Option<i32>,
) -> Result<Option<String>, SourcePinUnavailable> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in HELPER_ENV_ALLOWLIST {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    harden_helper(&mut cmd, inherit_fd);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(_) if inherit_fd.is_some() => return Err(SourcePinUnavailable),
        Err(_) => return Ok(None),
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let stdout_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(out) = stdout {
            let _ = out.take(MAX_PIPE_BYTES).read_to_end(&mut buf);
        }
        buf
    });

    let stderr_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(err) = stderr {
            let _ = err.take(MAX_PIPE_BYTES).read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };

    let out_bytes = stdout_handle.join().unwrap_or_default();
    let _ = stderr_handle.join();

    Ok(success.then(|| String::from_utf8_lossy(&out_bytes).into_owned()))
}

/// `source`: the pinned descriptor behind `path` (`None` for an unpinned path).
pub fn run_pdftotext(
    path: &Path,
    max_pages: usize,
    timeout: Duration,
    source: Option<BorrowedFd<'_>>,
) -> Result<Option<String>, SourcePinUnavailable> {
    if !command_exists("pdftotext") {
        return Ok(None);
    }
    let last_page = max_pages.max(1).to_string();
    let Some(path_str) = path.to_str() else {
        return Ok(None);
    };
    run_command_with_timeout(
        "pdftotext",
        &["-f", "1", "-l", &last_page, path_str, "-"],
        timeout,
        source,
    )
}

pub fn ocr_pdf_pages(
    path: &Path,
    max_pages: usize,
    dpi: u32,
    lang: &str,
    timeout: Duration,
    source: Option<BorrowedFd<'_>>,
) -> Result<Vec<String>, SourcePinUnavailable> {
    if !command_exists("pdftoppm") || !command_exists("tesseract") {
        return Ok(Vec::new());
    }
    let Ok(tmp_dir) = private_tempdir() else {
        return Ok(Vec::new());
    };
    let Some(path_str) = path.to_str() else {
        return Ok(Vec::new());
    };
    let prefix = tmp_dir.path().join("page");
    let Some(prefix_str) = prefix.to_str() else {
        return Ok(Vec::new());
    };
    let dpi_str = dpi.max(72).to_string();
    let last_page = max_pages.max(1).to_string();

    let rendered = run_command_with_timeout(
        "pdftoppm",
        &["-png", "-r", &dpi_str, "-f", "1", "-l", &last_page, path_str, prefix_str],
        timeout,
        source,
    )?;
    if rendered.is_none() {
        return Ok(Vec::new());
    }

    let mut images: Vec<_> = std::fs::read_dir(tmp_dir.path())
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("png"))
        .collect();
    images.sort();

    let mut texts = Vec::new();
    for img in images {
        let Some(img_str) = img.to_str() else {
            continue;
        };
        let mut args = vec![img_str, "stdout"];
        if !lang.trim().is_empty() {
            args.push("-l");
            args.push(lang.trim());
        }
        args.push("--psm");
        args.push("6");
        // C4: tesseract reads the rendered image only: no descriptor (so never `Err`)
        if let Ok(Some(txt)) = run_command_with_timeout("tesseract", &args, timeout, None) {
            texts.push(txt);
        }
    }
    Ok(texts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_descriptor_that_cannot_be_handed_over_fails_closed() {
        // fd far above any open one: the `fcntl` in the child fails => spawn fails => Err
        let r = run_helper("/bin/true", &[], Duration::from_secs(5), Some(999_999));
        assert_eq!(r, Err(SourcePinUnavailable));
        // without a descriptor a failing spawn is only "no output"
        let r = run_helper("/nonexistent/helper", &[], Duration::from_secs(5), None);
        assert_eq!(r, Ok(None));
    }

    /// Descriptors open in a helper, as `ls -l /proc/self/fd` (no shell) reports them. `ls`'s own
    /// handle on the listed directory is excluded by its TARGET (`/proc/<pid>/fd`), never by number.
    fn helper_fds(source: Option<BorrowedFd<'_>>) -> std::collections::BTreeMap<String, String> {
        let out = run_command_with_timeout("ls", &["-l", "/proc/self/fd"], Duration::from_secs(5), source)
            .unwrap()
            .unwrap();
        out.lines()
            .filter_map(|l| l.split_once(" -> "))
            .map(|(left, target)| {
                (left.split_whitespace().last().unwrap_or("").to_string(), target.to_string())
            })
            .filter(|(_, target)| {
                let own = target
                    .strip_prefix("/proc/")
                    .and_then(|t| t.strip_suffix("/fd"))
                    .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()));
                !own
            })
            .collect()
    }

    fn numbers(fds: &std::collections::BTreeMap<String, String>) -> Vec<String> {
        fds.keys().cloned().collect()
    }

    fn sorted(v: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = v.iter().map(|s| s.to_string()).collect();
        out.sort();
        out
    }

    #[test]
    fn helper_gets_stdin_null_and_only_the_given_descriptor() {
        let file = tempfile::tempfile().unwrap();
        let fd = file.as_raw_fd().to_string();
        let fds = helper_fds(Some(std::os::fd::AsFd::as_fd(&file)));
        assert_eq!(numbers(&fds), sorted(&["0", "1", "2", fd.as_str()]), "{fds:?}");
        assert_eq!(fds["0"], "/dev/null", "{fds:?}");
        assert_eq!(numbers(&helper_fds(None)), sorted(&["0", "1", "2"]));
    }

    /// Security (fix14 review, condition 1): a descriptor of `mai-api` that is NOT close-on-exec
    /// (inherited from its parent, or opened by a library without `O_CLOEXEC`) never reaches a
    /// helper: only 0, 1, 2 and the pinned source.
    #[test]
    fn helper_never_inherits_other_inheritable_descriptors() {
        let pinned = tempfile::tempfile().unwrap();
        let extra_file = tempfile::tempfile().unwrap();
        let extra_socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        for fd in [extra_file.as_raw_fd(), extra_socket.as_raw_fd()] {
            // SAFETY: `fd` is open and owned by this test for the whole call; `F_SETFD 0` only
            // clears its close-on-exec flag (making it inheritable, the condition under test).
            assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, 0);
        }
        let n = pinned.as_raw_fd().to_string();
        let fds = helper_fds(Some(std::os::fd::AsFd::as_fd(&pinned)));
        assert_eq!(numbers(&fds), sorted(&["0", "1", "2", n.as_str()]), "{fds:?}");
        assert!(!fds.values().any(|t| t.starts_with("socket:")), "{fds:?}");
        assert_eq!(numbers(&helper_fds(None)), sorted(&["0", "1", "2"]));
        drop((extra_file, extra_socket));
    }
}
