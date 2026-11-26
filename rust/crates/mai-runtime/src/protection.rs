//! N16.4 (spec rev. 13, REQ16): self-protection of the `mai-api` process. Called by the binary at
//! boot, before any thread, `.env` or file is touched.
//!
//! - Non-dumpable (`PR_SET_DUMPABLE 0`): other processes of the same UID can no longer read
//!   `/proc/<pid>/{environ,mem,fd}` (the token lives in the environment). `execve` resets this
//!   flag, so the child sets it itself (the Qt cannot do it for the child).
//! - `RLIMIT_CORE` 0/0: no core dump with the token in it.
//! - Managed mode (`MAI_MANAGED_PARENT_PID`): `PR_SET_PDEATHSIG(SIGKILL)`, so the child dies with
//!   the Qt that started it; checked against `getppid()` AFTER arming (a parent that died before
//!   the `prctl` is caught there). Any mismatch or unusable value fails closed.
//!
//! The process' own `/proc/self/fd` stays accessible (same thread group), which is why the
//! pinned-source alias points there (N16.5).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectionError {
    /// `prctl`/`setrlimit` refused: the process cannot be protected.
    Unprotectable,
    /// The managing parent is not (or no longer) the declared one, or the declaration is unusable.
    ParentGone,
}

impl ProtectionError {
    /// Sanitized log event (no pid, no value).
    pub fn event(self) -> &'static str {
        match self {
            ProtectionError::Unprotectable => "process_protection_failed",
            ProtectionError::ParentGone => "parent_gone",
        }
    }
}

/// Tests only (`test-failpoints` build): makes the syscall right before it count as FAILED, so the
/// fail-closed exit (`process_protection_failed`) can be exercised; `prctl`/`setrlimit` cannot be
/// made to fail for real by an unprivileged test. Inert (always `false`) in production builds.
fn injected_failure(point: &str) -> bool {
    crate::failpoints::check(point).is_err()
}

/// Non-dumpable + `RLIMIT_CORE` 0/0. Idempotent.
pub fn protect_process() -> Result<(), ProtectionError> {
    // SAFETY: `prctl(PR_SET_DUMPABLE, 0)` only takes integer arguments and touches no memory of
    // this process.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0 as libc::c_ulong, 0, 0, 0) } != 0
        || injected_failure("protect_dumpable")
    {
        return Err(ProtectionError::Unprotectable);
    }
    let zero = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `zero` is a fully initialized `rlimit` that outlives the call; the kernel only reads it.
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &zero) } != 0
        || injected_failure("protect_core_limit")
    {
        return Err(ProtectionError::Unprotectable);
    }
    Ok(())
}

/// Managed mode: dies with the declared parent (`declared` = value of `MAI_MANAGED_PARENT_PID`).
pub fn bind_to_managed_parent(declared: &str) -> Result<(), ProtectionError> {
    let expected: libc::pid_t = declared
        .parse()
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or(ProtectionError::ParentGone)?;
    // SAFETY: `prctl(PR_SET_PDEATHSIG, SIGKILL)` only takes integer arguments.
    if unsafe {
        libc::prctl(
            libc::PR_SET_PDEATHSIG,
            libc::SIGKILL as libc::c_ulong,
            0,
            0,
            0,
        )
    } != 0
        || injected_failure("protect_pdeathsig")
    {
        return Err(ProtectionError::Unprotectable);
    }
    // SAFETY: `getppid` has no arguments, cannot fail and touches no memory.
    if unsafe { libc::getppid() } != expected {
        return Err(ProtectionError::ParentGone);
    }
    Ok(())
}

/// `PR_GET_DUMPABLE` of this process (for tests and diagnostics).
pub fn is_dumpable() -> bool {
    // SAFETY: `prctl(PR_GET_DUMPABLE)` only returns an integer.
    unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0 as libc::c_ulong, 0, 0, 0) != 0 }
}

/// Soft and hard `RLIMIT_CORE` of this process (for tests and diagnostics).
pub fn core_limit() -> Option<(libc::rlim_t, libc::rlim_t)> {
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `lim` is a valid, writable `rlimit` that outlives the call.
    (unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut lim) } == 0)
        .then_some((lim.rlim_cur, lim.rlim_max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusable_parent_declarations_fail_closed_before_arming() {
        for bad in ["", "0", "-5", "abc", "12x", " 7"] {
            assert_eq!(
                bind_to_managed_parent(bad),
                Err(ProtectionError::ParentGone),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn events_are_sanitized_names() {
        assert_eq!(ProtectionError::ParentGone.event(), "parent_gone");
        assert_eq!(
            ProtectionError::Unprotectable.event(),
            "process_protection_failed"
        );
    }
}
