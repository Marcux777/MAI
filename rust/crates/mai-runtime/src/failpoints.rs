use crate::error::RuntimeError;

#[cfg(feature = "test-failpoints")]
mod inner {
    use std::cell::RefCell;

    use super::RuntimeError;

    type Hook = Vec<(String, Box<dyn FnOnce()>)>;

    thread_local! {
        static ACTIVE_FAILPOINT: RefCell<Option<String>> = const { RefCell::new(None) };
        static FORCE_EXDEV: RefCell<bool> = const { RefCell::new(false) };
        static FORCE_RENAME_UNSUPPORTED: RefCell<bool> = const { RefCell::new(false) };
        static ACTIVE_IO_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
        static HOOK: RefCell<Hook> = const { RefCell::new(Vec::new()) };
    }

    /// One-shot callback run (then cleared) the next time `check(point)` is reached in this
    /// thread; lets a test mutate the disk between a verification and the following syscall.
    pub struct HookGuard;

    impl Drop for HookGuard {
        fn drop(&mut self) {
            HOOK.with(|h| h.borrow_mut().clear());
        }
    }

    /// Several hooks (distinct points) may be armed at once; dropping any guard clears them all.
    pub fn set_thread_hook(point: &str, f: impl FnOnce() + 'static) -> HookGuard {
        HOOK.with(|h| h.borrow_mut().push((point.to_string(), Box::new(f))));
        HookGuard
    }

    /// Armed by `set_thread_io_error`; makes `check(point)` return a NON-injected error
    /// (`RuntimeError::Io`) once, to exercise real I/O failure paths after the disk was touched.
    pub struct IoErrorGuard;

    impl Drop for IoErrorGuard {
        fn drop(&mut self) {
            ACTIVE_IO_ERROR.with(|f| *f.borrow_mut() = None);
        }
    }

    pub fn set_thread_io_error(name: Option<&str>) -> IoErrorGuard {
        ACTIVE_IO_ERROR.with(|f| *f.borrow_mut() = name.map(|s| s.to_string()));
        IoErrorGuard
    }

    pub struct FailpointGuard;

    impl Drop for FailpointGuard {
        fn drop(&mut self) {
            ACTIVE_FAILPOINT.with(|f| *f.borrow_mut() = None);
        }
    }

    pub struct ExdevGuard;

    impl Drop for ExdevGuard {
        fn drop(&mut self) {
            FORCE_EXDEV.with(|f| *f.borrow_mut() = false);
        }
    }

    pub fn set_thread_failpoint(name: Option<&str>) -> FailpointGuard {
        ACTIVE_FAILPOINT.with(|f| *f.borrow_mut() = name.map(|s| s.to_string()));
        FailpointGuard
    }

    pub fn set_force_exdev(enabled: bool) -> ExdevGuard {
        FORCE_EXDEV.with(|f| *f.borrow_mut() = enabled);
        ExdevGuard
    }

    /// Simulates a kernel/filesystem where `renameat2(RENAME_NOREPLACE)` fails with `ENOSYS`.
    pub struct RenameUnsupportedGuard;

    impl Drop for RenameUnsupportedGuard {
        fn drop(&mut self) {
            FORCE_RENAME_UNSUPPORTED.with(|f| *f.borrow_mut() = false);
        }
    }

    pub fn set_force_rename_unsupported(enabled: bool) -> RenameUnsupportedGuard {
        FORCE_RENAME_UNSUPPORTED.with(|f| *f.borrow_mut() = enabled);
        RenameUnsupportedGuard
    }

    pub fn should_force_rename_unsupported() -> bool {
        FORCE_RENAME_UNSUPPORTED.with(|f| *f.borrow())
    }

    pub fn should_force_exdev() -> bool {
        FORCE_EXDEV.with(|f| *f.borrow()) || std::env::var_os("MAI_TEST_FORCE_EXDEV").is_some()
    }

    /// `MAI_TEST_FAILPOINT=<point>` hits the point in any thread of this process.
    /// `MAI_TEST_FAILPOINT_ACTION` selects what happens: unset/`err` returns `InjectedCrash`
    /// (unwinding with Drop); `abort` calls `abort()` and `exit` calls `_exit(86)`: both end the
    /// process for real, without running destructors (used by child-process crash tests).
    pub fn check(point: &str) -> Result<(), RuntimeError> {
        let hook = HOOK.with(|h| {
            let mut cur = h.borrow_mut();
            let idx = cur.iter().position(|(p, _)| p == point)?;
            Some(cur.remove(idx).1)
        });
        if let Some(f) = hook {
            f();
        }
        // `set_thread_io_error` accepts a comma-separated list; each point fires once.
        let io_hit = ACTIVE_IO_ERROR.with(|f| {
            let mut cur = f.borrow_mut();
            let Some(list) = cur.as_deref() else {
                return false;
            };
            if !list.split(',').any(|p| p == point) {
                return false;
            }
            let rest: Vec<&str> = list.split(',').filter(|p| *p != point).collect();
            *cur = if rest.is_empty() {
                None
            } else {
                Some(rest.join(","))
            };
            true
        });
        if io_hit {
            return Err(RuntimeError::Io);
        }
        // Process-wide non-crash error for child-process tests: `MAI_TEST_IO_ERROR=<point>`.
        if std::env::var("MAI_TEST_IO_ERROR").is_ok_and(|v| v == point) {
            return Err(RuntimeError::Io);
        }
        let local_hit = ACTIVE_FAILPOINT.with(|f| f.borrow().as_deref() == Some(point));
        if local_hit {
            ACTIVE_FAILPOINT.with(|f| *f.borrow_mut() = None);
            return Err(RuntimeError::InjectedCrash(point.to_string()));
        }
        if let Ok(env_val) = std::env::var("MAI_TEST_FAILPOINT") {
            if env_val == point {
                match std::env::var("MAI_TEST_FAILPOINT_ACTION").as_deref() {
                    Ok("abort") => std::process::abort(),
                    Ok("exit") => unsafe { libc::_exit(86) },
                    // `sleep:<ms>`: delays the point (every hit) and continues normally.
                    Ok(a) if a.starts_with("sleep:") => {
                        let ms = a[6..].parse().unwrap_or(0);
                        std::thread::sleep(std::time::Duration::from_millis(ms));
                        return Ok(());
                    }
                    _ => {}
                }
                return Err(RuntimeError::InjectedCrash(point.to_string()));
            }
        }
        Ok(())
    }
}

#[cfg(not(feature = "test-failpoints"))]
mod inner {
    use super::RuntimeError;

    pub fn should_force_exdev() -> bool {
        false
    }

    #[inline(always)]
    pub fn should_force_rename_unsupported() -> bool {
        false
    }

    #[inline(always)]
    pub fn check(_point: &str) -> Result<(), RuntimeError> {
        Ok(())
    }
}

pub use inner::*;
