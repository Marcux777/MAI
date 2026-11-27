//! A0 library tests of `mai_runtime::catalog` (spec §A0; matriz §3.1: AC-3, AC-4, AC-8, AC-9).
//! The "other process" of the race and crash tests is THIS test binary re-run with a role
//! (`a0_helper_entry`), so its SQLite locks are real POSIX locks of another process. The tests that
//! use the injection points (`catalog_before_exclusive`, `catalog_after_copy`,
//! `catalog_between_backup_and_recheck`, ...) need the `test-failpoints` feature (G4) and prove the
//! point was reached (`<point>.reached`) before acting; they are serialized (process-wide env).
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use mai_runtime::catalog::{self, OpenRequest};
use rusqlite::Connection;
use tempfile::TempDir;

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

struct Env {
    _tmp: TempDir,
    root: PathBuf,
    db: PathBuf,
    bk: PathBuf,
    sync: PathBuf,
}

fn env() -> Env {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().to_path_buf();
    for d in ["db", "bk", "sync", "copy"] {
        std::fs::create_dir(root.join(d)).unwrap();
        std::fs::set_permissions(root.join(d), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    Env { db: root.join("db/mai.db"), bk: root.join("bk"), sync: root.join("sync"), root, _tmp: tmp }
}

fn req(e: &Env) -> OpenRequest {
    OpenRequest { db_path: e.db.clone(), readers: 1, ..Default::default() }
}

fn authorized(e: &Env, token: &str) -> OpenRequest {
    OpenRequest { authorization: Some(token.into()), backup_dir: Some(e.bk.clone()), ..req(e) }
}

fn fresh(e: &Env) {
    let r = OpenRequest { create: true, ..req(e) };
    drop(catalog::open(&r).unwrap());
}

/// The old app's database: full schema in ROLLBACK journal mode, one row.
fn legacy_rollback(e: &Env) {
    fresh(e);
    let c = Connection::open(&e.db).unwrap();
    c.execute_batch("PRAGMA journal_mode = DELETE; INSERT INTO work(title) VALUES ('Legado');").unwrap();
}

/// A WAL database missing one object of the current schema (needs `schema:view:...:added`).
fn legacy_wal(e: &Env) {
    fresh(e);
    let c = Connection::open(&e.db).unwrap();
    c.execute_batch("DROP VIEW vw_edition_search; INSERT INTO work(title) VALUES ('Legado');").unwrap();
}

/// Content, size, mtime (s, ns) and inode of a file.
type FileState = (Vec<u8>, u64, i64, i64, u64);

fn state(p: &Path) -> Option<FileState> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(p).ok()?;
    Some((std::fs::read(p).unwrap(), m.size(), m.mtime(), m.mtime_nsec(), m.ino()))
}

fn originals(e: &Env) -> Vec<Option<FileState>> {
    ["", "-wal", "-journal"].iter().map(|s| state(Path::new(&format!("{}{s}", e.db.display())))).collect()
}

fn db_dir_names(e: &Env) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(e.root.join("db"))
        .unwrap()
        .map(|d| d.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn backups(e: &Env) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(&e.bk).unwrap().map(|d| d.unwrap().path()).collect();
    v.sort();
    v
}

fn token(e: &Env) -> String {
    catalog::check(&e.db, None).unwrap().token
}

// ------------------------------------------------------------------------------ helper process

/// Runs this test binary as the OTHER process, with `role`.
fn helper(role: &str, db: &Path, extra: &[(&str, &str)]) -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "a0_helper_entry", "--ignored", "--test-threads=1", "--nocapture"])
        .env("MAI_A0_ROLE", role)
        .env("MAI_A0_DB", db)
        .env_remove("MAI_TEST_CATALOG_POINT")
        .env_remove("MAI_TEST_FAILPOINT")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    for (k, v) in extra {
        c.env(k, v);
    }
    c
}

fn wait_file(p: &Path, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !p.exists() {
        assert!(Instant::now() < deadline, "{what} not reached");
        std::thread::sleep(Duration::from_millis(10));
    }
}

const BUSY: i32 = 10;

fn busy_or(e: rusqlite::Error) -> i32 {
    match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => BUSY,
        _ => 11,
    }
}

#[test]
#[ignore = "helper process entry point"]
fn a0_helper_entry() {
    let Ok(role) = std::env::var("MAI_A0_ROLE") else { return };
    let db = PathBuf::from(std::env::var("MAI_A0_DB").unwrap());
    let var = |k: &str| PathBuf::from(std::env::var(k).unwrap());
    let open = || {
        let c = Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        c.busy_timeout(Duration::ZERO).unwrap();
        c
    };
    let write = |c: &Connection| {
        c.execute_batch("BEGIN IMMEDIATE; INSERT INTO work(title) VALUES ('h'); COMMIT;").map(|_| 0).unwrap_or_else(busy_or)
    };
    let read = |c: &Connection| c.query_row("SELECT count(*) FROM work", [], |r| r.get::<_, i64>(0)).map(|_| 0).unwrap_or_else(busy_or);
    let code = match role.as_str() {
        "write" => write(&open()),
        // appends a commit to the `-wal` and closes WITHOUT checkpointing it into the database
        // file: only the `-wal` changes (the `-wal` rule of §A0 item 6 is the only one that sees it)
        "wal_append_only" => {
            let c = open();
            c.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true).unwrap();
            c.execute_batch("PRAGMA wal_autocheckpoint = 0;").unwrap();
            write(&c)
        }
        "read" => read(&open()),
        "write_and_reset_wal" => {
            let c = open();
            let w = write(&c);
            let _ = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
            w
        }
        "hold_read" | "park" => {
            let c = open();
            if role == "hold_read" {
                c.execute_batch("BEGIN;").unwrap();
            }
            let _ = c.query_row("SELECT count(*) FROM work", [], |r| r.get::<_, i64>(0)).unwrap();
            std::fs::write(var("MAI_A0_READY"), b"1").unwrap();
            wait_file(&var("MAI_A0_RELEASE"), "release");
            0
        }
        "park_then_try" => {
            // a parked connection (opened and used before), then read and write attempts
            let c = open();
            let _ = read(&c);
            std::fs::write(var("MAI_A0_READY"), b"1").unwrap();
            wait_file(&var("MAI_A0_TRY"), "try");
            let (r, w) = (read(&c), write(&c));
            std::fs::write(var("MAI_A0_OUT"), format!("{r} {w}")).unwrap();
            wait_file(&var("MAI_A0_RELEASE"), "release");
            let (r2, w2) = (read(&c), write(&c));
            std::fs::write(var("MAI_A0_OUT2"), format!("{r2} {w2}")).unwrap();
            0
        }
        "rollback_crash" => {
            // a write transaction in rollback mode, then a REAL crash: a hot `-journal` remains
            let c = open();
            c.execute_batch("PRAGMA cache_size = 1; BEGIN IMMEDIATE;").unwrap();
            for i in 0..2000 {
                c.execute("INSERT INTO work(title) VALUES (?1)", [format!("crash-{i}-{}", "x".repeat(200))]).unwrap();
            }
            std::process::abort();
        }
        "catalog_open" => {
            // the MAI entry itself in another process (crash tests: the failpoint aborts it)
            let r = OpenRequest {
                db_path: db.clone(),
                authorization: std::env::var("MAI_A0_TOKEN").ok(),
                backup_dir: std::env::var_os("MAI_A0_BK").map(PathBuf::from),
                readers: 1,
                ..Default::default()
            };
            match catalog::open(&r) {
                Ok(_) => 0,
                Err(e) => e.exit_code + 20,
            }
        }
        other => panic!("unknown role {other}"),
    };
    std::process::exit(code);
}

// ------------------------------------------------------------------------- AC-3 (no feature)

#[test]
fn a0_inspect_refuses_hot_journal() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    let e = env();
    legacy_rollback(&e);
    let journal = format!("{}-journal", e.db.display());
    let mut header = vec![0u8; 512];
    header[..8].copy_from_slice(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]); // journal magic
    std::fs::write(&journal, &header).unwrap();
    let before = originals(&e);
    let names = db_dir_names(&e);
    assert_eq!(catalog::check(&e.db, None).unwrap_err(), catalog::DB_HOT_JOURNAL);
    assert_eq!(catalog::open(&req(&e)).err(), Some(catalog::DB_HOT_JOURNAL));
    assert_eq!(originals(&e), before, "the interrupted database is never altered");
    assert_eq!(db_dir_names(&e), names, "nothing new next to it");
    // shorter than 28 bytes: the header cannot be all zero => pending as well
    std::fs::write(&journal, [0u8; 10]).unwrap();
    assert_eq!(catalog::check(&e.db, None).unwrap_err(), catalog::DB_HOT_JOURNAL);
}

#[test]
fn a0_inspect_zeroed_journal_header_not_pending() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    let e = env();
    legacy_rollback(&e);
    let journal = format!("{}-journal", e.db.display());
    let mut data = vec![0u8; 28];
    data.extend_from_slice(&[7u8; 4000]); // persisted journal: zeroed header, stale content
    std::fs::write(&journal, &data).unwrap();
    let before = originals(&e);
    let names = db_dir_names(&e);
    let r = catalog::check(&e.db, None).unwrap();
    assert!(r.needs.iter().any(|n| n == "journal_mode:delete->wal"), "{:?}", r.needs);
    // empty journal: not pending either
    std::fs::write(&journal, b"").unwrap();
    assert!(catalog::check(&e.db, None).is_ok());
    std::fs::write(&journal, &data).unwrap();
    let after = originals(&e);
    assert_eq!((after[0].clone(), after[1].clone()), (before[0].clone(), before[1].clone()));
    assert_eq!(db_dir_names(&e), names);
}

#[test]
fn a0_inspect_refuses_db_open_in_process() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    let e = env();
    fresh(&e);
    let cat = catalog::open(&req(&e)).unwrap();
    assert_eq!(catalog::check(&e.db, None).unwrap_err(), catalog::DB_OPEN_IN_PROCESS);
    // no descriptor of the file was opened/closed (SQLite's POSIX locks intact): still usable
    cat.pool
        .write_immediate(|c| {
            c.execute("INSERT INTO work(title) VALUES ('ok')", [])
                .map(|_| ())
                .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
        })
        .unwrap();
    // and a second open in the same process is refused before opening the file
    assert_eq!(catalog::open(&req(&e)).err(), Some(catalog::DB_LOCKED));
    drop(cat);
    assert!(catalog::check(&e.db, None).is_ok());
}

#[test]
fn a0_inspect_untrusted_schema() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    // (1) a corrupted file: the copy fails `quick_check`; the original is untouched
    let e = env();
    legacy_rollback(&e);
    let mut bytes = std::fs::read(&e.db).unwrap();
    for b in bytes.iter_mut().skip(4096).take(4096) {
        *b = 0xA5;
    }
    std::fs::write(&e.db, &bytes).unwrap();
    let before = originals(&e);
    let names = db_dir_names(&e);
    assert_eq!(catalog::check(&e.db, None).unwrap_err(), catalog::DB_INSPECTION_FAILED);
    assert_eq!(originals(&e), before);
    assert_eq!(db_dir_names(&e), names);
    // (2) a hostile schema: a trigger fired by the migration would write elsewhere, and a view
    // calls a function; the copy runs with `trusted_schema = OFF` + DEFENSIVE, and only the COPY
    // is touched (the original keeps its bytes)
    let e = env();
    legacy_rollback(&e);
    let c = Connection::open(&e.db).unwrap();
    c.execute_batch(
        "CREATE TABLE spy(x); CREATE TRIGGER evil AFTER INSERT ON work BEGIN INSERT INTO spy VALUES (NEW.title); END;
         CREATE VIEW hostile AS SELECT randomblob(16) AS r;",
    )
    .unwrap();
    drop(c);
    let before = originals(&e);
    let names = db_dir_names(&e);
    let r = catalog::check(&e.db, None);
    assert!(matches!(r, Ok(_) | Err(catalog::CatalogError { code: "db_inspection_failed", .. })), "{:?}", r.err());
    assert_eq!(originals(&e), before, "inspection never alters the original");
    assert_eq!(db_dir_names(&e), names, "and leaves nothing next to it");
}

/// L5 (fechamento/A0.md), AC-3 "cópia aberta sem confiar no esquema": the legacy FTS migration of
/// the COPY reads `vw_edition_search`; a view that calls a function SQLite runs only from a
/// trusted schema (`fts5()`, `rtreedepth()`: not innocuous) must make the inspection fail, and
/// the original stays as it was. Control: the same legacy FTS with the normal view is inspected.
#[test]
fn a0_inspect_refuses_schema_that_needs_trust() {
    let _g = serial();
    let legacy_fts = |e: &Env, view_expr: Option<&str>| {
        fresh(e);
        let c = Connection::open(&e.db).unwrap();
        c.execute_batch(
            "DROP TRIGGER trg_search_insert; DROP TRIGGER trg_search_update; DROP TRIGGER trg_search_delete;
             DROP TABLE search; CREATE VIRTUAL TABLE search USING fts5(title, authors, series, publisher, tags);
             INSERT INTO work(title) VALUES ('Legado');",
        )
        .unwrap();
        if let Some(expr) = view_expr {
            c.execute_batch(&format!(
                "DROP VIEW vw_edition_search; CREATE VIEW vw_edition_search AS SELECT id AS edition_id,
                 title, {expr} AS authors, NULL AS series, NULL AS publisher, NULL AS tags FROM edition;"
            ))
            .unwrap();
        }
    };
    let e = env();
    legacy_fts(&e, None);
    assert!(catalog::check(&e.db, None).is_ok(), "control: legacy FTS with the normal view");
    for expr in ["fts5(NULL)", "rtreedepth(x'0000')"] {
        let e = env();
        legacy_fts(&e, Some(expr));
        let before = originals(&e);
        let names = db_dir_names(&e);
        assert_eq!(catalog::check(&e.db, None).err(), Some(catalog::DB_INSPECTION_FAILED), "{expr}");
        assert_eq!(originals(&e), before, "{expr}: the original is untouched");
        assert_eq!(db_dir_names(&e), names, "{expr}: nothing next to it");
    }
}

/// L5 (fechamento/A0.md), AC-8 `SQLITE_FCNTL_HAS_MOVED`: a VFS that wraps the default one and,
/// armed once for the database path, makes SQLite open ANOTHER inode under that name and puts the
/// locked inode back right after. The name (`lstat`) matches the lock again; only HAS_MOVED sees
/// that the connection is on the other file.
mod swap_vfs {
    use rusqlite::ffi;
    use std::ffi::{c_char, c_int, CStr};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
    use std::sync::Mutex;

    pub struct Plan {
        pub target: PathBuf,
        pub other: PathBuf,
        pub held: PathBuf,
    }

    static PLAN: Mutex<Option<Plan>> = Mutex::new(None);
    static REAL: AtomicPtr<ffi::sqlite3_vfs> = AtomicPtr::new(std::ptr::null_mut());
    pub static SWAPS: AtomicUsize = AtomicUsize::new(0);
    pub static SWAP_ERRORS: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn x_open(
        _vfs: *mut ffi::sqlite3_vfs,
        name: *const c_char,
        file: *mut ffi::sqlite3_file,
        flags: c_int,
        out: *mut c_int,
    ) -> c_int {
        let real = REAL.load(Ordering::SeqCst);
        let mut plan = None;
        if !name.is_null() && flags & ffi::SQLITE_OPEN_MAIN_DB != 0 {
            // SAFETY: SQLite passes a NUL-terminated path that lives for the whole call.
            let opened = unsafe { CStr::from_ptr(name) }.to_str().ok().map(PathBuf::from);
            let mut armed = PLAN.lock().unwrap_or_else(|e| e.into_inner());
            if armed.as_ref().is_some_and(|p| Some(&p.target) == opened.as_ref()) {
                plan = armed.take();
            }
        }
        if let Some(p) = &plan {
            let swapped = std::fs::hard_link(&p.target, &p.held).and_then(|()| std::fs::rename(&p.other, &p.target));
            if swapped.is_err() {
                SWAP_ERRORS.fetch_add(1, Ordering::SeqCst);
            }
        }
        // SAFETY: `real` is the default VFS found by `install` (static in SQLite, never freed);
        // the arguments are the ones SQLite gave this call, and the file belongs to `real`.
        let rc = unsafe { ((*real).xOpen.expect("default VFS has xOpen"))(real, name, file, flags, out) };
        if let Some(p) = &plan {
            if std::fs::rename(&p.held, &p.target).is_ok() {
                SWAPS.fetch_add(1, Ordering::SeqCst);
            } else {
                SWAP_ERRORS.fetch_add(1, Ordering::SeqCst);
            }
        }
        rc
    }

    /// Registered as the default VFS until dropped (the tests of this binary are serialized).
    pub struct Installed(*mut ffi::sqlite3_vfs);

    pub fn install(plan: Plan) -> Installed {
        // SAFETY: a NULL name asks for the default VFS; SQLite initializes itself if needed.
        let real = unsafe { ffi::sqlite3_vfs_find(std::ptr::null()) };
        assert!(!real.is_null(), "default VFS");
        REAL.store(real, Ordering::SeqCst);
        // SAFETY: `real` points to a live `sqlite3_vfs`; the struct is plain data (`Copy`).
        let mut ours: ffi::sqlite3_vfs = unsafe { *real };
        ours.zName = c"a0-swap".as_ptr();
        ours.pNext = std::ptr::null_mut();
        ours.xOpen = Some(x_open);
        let ours: *mut ffi::sqlite3_vfs = Box::into_raw(Box::new(ours));
        *PLAN.lock().unwrap_or_else(|e| e.into_inner()) = Some(plan);
        // SAFETY: `ours` is a valid, leaked `sqlite3_vfs` that outlives its registration.
        assert_eq!(unsafe { ffi::sqlite3_vfs_register(ours, 1) }, ffi::SQLITE_OK);
        Installed(ours)
    }

    impl Drop for Installed {
        fn drop(&mut self) {
            // SAFETY: `self.0` was registered by `install`; no connection opened through it is
            // alive any more (the caller drops them first).
            unsafe { ffi::sqlite3_vfs_unregister(self.0) };
            PLAN.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    }
}

#[test]
fn a0_connection_on_other_inode_refused_by_has_moved() {
    use std::sync::atomic::Ordering;
    let _g = serial();
    let e = env();
    fresh(&e);
    let other = e.root.join("db/other.db");
    std::fs::copy(&e.db, &other).unwrap();
    let before = state(&e.db);
    let target = std::fs::canonicalize(&e.db).unwrap();
    let vfs = swap_vfs::install(swap_vfs::Plan {
        held: target.with_file_name("held.db"),
        other: std::fs::canonicalize(&other).unwrap(),
        target,
    });
    // the catalog (and every connection of it) is dropped before the VFS is unregistered
    let r = catalog::open(&req(&e)).map(drop);
    drop(vfs);
    assert_eq!(swap_vfs::SWAP_ERRORS.load(Ordering::SeqCst), 0);
    assert_eq!(swap_vfs::SWAPS.load(Ordering::SeqCst), 1, "SQLite opened the other inode under the name");
    assert_eq!(r, Err(catalog::DB_IDENTITY_CHANGED));
    assert_eq!(state(&e.db), before, "the locked database is back under its name, untouched");
    assert_eq!(db_dir_names(&e), vec!["mai.db".to_string()]);
}

// ------------------------------------------------------------------------------------- AC-4

#[test]
fn a0_token_for_other_schema_version_or_needs_refused() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    let e = env();
    legacy_rollback(&e);
    let report = catalog::check(&e.db, None).unwrap();
    let (version, rest) = report.token.split_once(':').unwrap();
    let (needs_hash, identity) = rest.split_once(':').unwrap();
    assert_eq!(version, catalog::target_schema_version());
    let before = originals(&e);
    for forged in [
        format!("sv1-0000000000000000:{needs_hash}:{identity}"),                // other schema version
        format!("{version}:{}:{identity}", "f".repeat(16)),                     // other `needs`
        catalog::make_token(version, &["journal_mode:wal->delete".into()], &report.identity),
    ] {
        let r = catalog::open(&authorized(&e, &forged));
        assert_eq!(r.err(), Some(catalog::DB_IDENTITY_MISMATCH), "{forged}");
    }
    assert_eq!(originals(&e), before);
    assert!(backups(&e).is_empty());
    assert!(catalog::open(&authorized(&e, &report.token)).is_ok());
}

#[test]
fn a0_backup_dir_same_as_db_dir_or_tmpfs_refused() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    let e = env();
    legacy_rollback(&e);
    let t = token(&e);
    let before = originals(&e);
    let r = OpenRequest { backup_dir: Some(e.root.join("db")), ..authorized(&e, &t) };
    assert_eq!(catalog::open(&r).err(), Some(catalog::DB_BACKUP_DIR_IS_DB_DIR));
    let r = OpenRequest { backup_dir: Some(PathBuf::from("relative/bk")), ..authorized(&e, &t) };
    assert_eq!(catalog::open(&r).err(), Some(catalog::DB_UPGRADE_REQUIRES_AUTHORIZATION));
    assert_eq!(originals(&e), before);
    assert_eq!(db_dir_names(&e), vec!["mai.db".to_string()]);
    #[cfg(feature = "test-failpoints")]
    {
        std::env::set_var("MAI_TEST_FSTATFS_BACKUP", "0x01021994"); // TMPFS_MAGIC, injected
        let r = catalog::open(&authorized(&e, &t));
        std::env::remove_var("MAI_TEST_FSTATFS_BACKUP");
        assert_eq!(r.err(), Some(catalog::DB_BACKUP_DIR_VOLATILE));
        assert_eq!(originals(&e), before);
        assert!(backups(&e).is_empty());
    }
}

#[test]
fn a0_backup_never_overwrites_or_deletes_existing() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    let e = env();
    legacy_rollback(&e);
    std::fs::write(e.bk.join("mai-old.db"), b"user file").unwrap();
    std::fs::write(e.bk.join("notes.txt"), b"keep").unwrap();
    let t = token(&e);
    #[cfg(feature = "test-failpoints")]
    {
        // the copy fails AFTER creating its file: only that file is removed
        std::env::set_var("MAI_TEST_FAILPOINT", "catalog_backup_after_create");
        let r = catalog::open(&authorized(&e, &t));
        std::env::remove_var("MAI_TEST_FAILPOINT");
        assert_eq!(r.err(), Some(catalog::DB_BACKUP_FAILED));
        assert_eq!(backups(&e).len(), 2, "{:?}", backups(&e));
    }
    let cat = catalog::open(&authorized(&e, &t)).unwrap();
    let b = cat.backup.clone().unwrap();
    assert_eq!(std::fs::read(e.bk.join("mai-old.db")).unwrap(), b"user file");
    assert_eq!(std::fs::read(e.bk.join("notes.txt")).unwrap(), b"keep");
    assert_eq!(backups(&e).len(), 3);
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::fs::metadata(&b).unwrap().mode() & 0o777, 0o600);
    }
    let bc = Connection::open_with_flags(&b, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let ic: String = bc.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    let rows: i64 = bc.query_row("SELECT count(*) FROM work WHERE title = 'Legado'", [], |r| r.get(0)).unwrap();
    let jm: String = bc.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    assert_eq!((ic.as_str(), rows, jm.as_str()), ("ok", 1, "delete"), "backup = the database BEFORE the migration");
}

/// R2 (DECISAO.md r5 §3.2): after an authorized migration with `backup_dir` (one backup), a
/// reopen through `catalog::open` with `backup_dir` and WITHOUT `authorization`, on a database that
/// needs nothing, is `Ok` and makes no backup (the backup folder is byte for byte the same).
#[test]
fn a0_reopen_without_needs_makes_no_backup() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    let e = env();
    legacy_rollback(&e);
    let t = token(&e);
    drop(catalog::open(&authorized(&e, &t)).unwrap());
    assert_eq!(backups(&e).len(), 1, "{:?}", backups(&e));
    let folder = |e: &Env| -> Vec<(PathBuf, Option<FileState>)> {
        backups(e).into_iter().map(|p| { let st = state(&p); (p, st) }).collect()
    };
    let before = folder(&e);
    let r = OpenRequest { backup_dir: Some(e.bk.clone()), ..req(&e) };
    let cat = catalog::open(&r);
    assert!(cat.is_ok(), "{:?}", cat.as_ref().err());
    assert!(cat.unwrap().backup.is_none(), "no backup reported");
    assert_eq!(backups(&e).len(), 1, "same number of backups");
    assert_eq!(folder(&e), before, "backup folder byte for byte the same");
}

#[test]
fn a0_open_without_needs_runs_no_ddl() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    // `open_and_init(NoChanges)` on a database that the schema WOULD change: nothing changes
    use std::os::unix::fs::MetadataExt;
    let e = env();
    legacy_rollback(&e);
    {
        let c = Connection::open(&e.db).unwrap();
        c.execute_batch("DROP VIEW vw_edition_search;").unwrap();
    }
    let schema_before: Vec<(String, String)> = {
        let c = Connection::open(&e.db).unwrap();
        let mut st = c.prepare("SELECT name, COALESCE(sql,'') FROM sqlite_master ORDER BY name").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    };
    let file = std::fs::OpenOptions::new().read(true).write(true).open(&e.db).unwrap();
    file.try_lock().unwrap();
    let m = file.metadata().unwrap();
    let lock = mai_db::CatalogLock::__from_catalog(file.into(), e.db.clone(), m.dev(), m.ino());
    let conn = mai_db::schema::open_and_init(&lock, mai_db::schema::InitMode::NoChanges).unwrap();
    let jm: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    let fk: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
    let mut st = conn.prepare("SELECT name, COALESCE(sql,'') FROM sqlite_master ORDER BY name").unwrap();
    let after: Vec<(String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
    assert_eq!(jm, "delete", "no `PRAGMA journal_mode`");
    assert_eq!(fk, 1, "per-connection PRAGMAs still apply");
    assert_eq!(after, schema_before, "no schema.sql, no additive column");
}

#[test]
fn a0_lock_fd_outlives_connections() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    // while the pool lives, its lock is held (another process cannot take it) and a concurrent
    // writer in another process cannot break the pool's own transaction (SQLite's POSIX locks are
    // intact: no descriptor of the file was closed under them)
    let e = env();
    fresh(&e);
    {
        let c = Connection::open(&e.db).unwrap();
        c.execute_batch("PRAGMA journal_mode = DELETE;").unwrap();
    }
    let t = token(&e);
    let cat = catalog::open(&authorized(&e, &t)).unwrap();
    assert!(std::fs::File::open(&e.db).unwrap().try_lock().is_err(), "flock held while the pool lives");
    let pool = cat.pool.clone();
    pool.write_immediate(|c| {
        c.execute("INSERT INTO work(title) VALUES ('inside')", []).unwrap();
        // another process tries to write right now: refused (the RESERVED/WAL lock is ours)
        let st = helper("write", &e.db, &[]).status().unwrap();
        assert_eq!(st.code(), Some(BUSY), "concurrent writer must be refused");
        Ok(())
    })
    .unwrap();
    assert!(std::fs::File::open(&e.db).unwrap().try_lock().is_err(), "flock still held after the transaction");
    drop(pool);
    drop(cat);
    assert!(std::fs::File::open(&e.db).unwrap().try_lock().is_ok(), "released after the connections");
}

#[test]
fn a0_rollback_active_reader_is_db_busy() {
    let _g = serial();
    let e = env();
    legacy_rollback(&e);
    let t = token(&e);
    let (ready, release) = (e.sync.join("ready"), e.sync.join("release"));
    let mut h = helper("hold_read", &e.db, &[("MAI_A0_READY", ready.to_str().unwrap()), ("MAI_A0_RELEASE", release.to_str().unwrap())])
        .spawn()
        .unwrap();
    wait_file(&ready, "reader");
    let before = originals(&e);
    let r = catalog::open(&authorized(&e, &t));
    std::fs::write(&release, b"1").unwrap();
    h.wait().unwrap();
    assert_eq!(r.err(), Some(catalog::DB_BUSY));
    assert!(backups(&e).is_empty(), "refused before the backup");
    assert_eq!(originals(&e), before);
}

#[test]
fn a0_wal_other_reader_or_parked_connection_is_db_busy() {
    let _g = serial();
    for role in ["hold_read", "park"] {
        let e = env();
        legacy_wal(&e);
        let (ready, release) = (e.sync.join("ready"), e.sync.join("release"));
        let mut h = helper(role, &e.db, &[("MAI_A0_READY", ready.to_str().unwrap()), ("MAI_A0_RELEASE", release.to_str().unwrap())])
            .spawn()
            .unwrap();
        wait_file(&ready, "connection");
        // the token is taken with the other connection already open (opening it created `-wal`)
        let t = token(&e);
        let r = catalog::open(&authorized(&e, &t));
        std::fs::write(&release, b"1").unwrap();
        h.wait().unwrap();
        assert_eq!(r.err(), Some(catalog::DB_BUSY), "{role}");
        assert!(backups(&e).is_empty(), "{role}");
    }
}

// ---------------------------------------------------------- injection points (test-failpoints)

#[cfg(feature = "test-failpoints")]
mod races {
    use super::*;

    /// Runs `open` in a thread with `point` armed; once the point is REACHED, runs `during` (the
    /// other process acting), then lets the entry continue. Returns the entry's result.
    fn at_point<T: Send + 'static>(
        e: &Env,
        point: &str,
        open: impl FnOnce() -> T + Send + 'static,
        during: impl FnOnce(),
    ) -> T {
        std::env::set_var("MAI_TEST_CATALOG_POINT", point);
        std::env::set_var("MAI_TEST_CATALOG_DIR", &e.sync);
        let t = std::thread::spawn(open);
        wait_file(&e.sync.join(format!("{point}.reached")), point);
        during();
        std::fs::write(e.sync.join(format!("{point}.go")), b"1").unwrap();
        let r = t.join().unwrap();
        std::env::remove_var("MAI_TEST_CATALOG_POINT");
        std::env::remove_var("MAI_TEST_CATALOG_DIR");
        r
    }

    fn open_thread(e: &Env, t: &str) -> impl FnOnce() -> Result<(), catalog::CatalogError> + Send + 'static {
        let r = authorized(e, t);
        move || catalog::open(&r).map(drop)
    }

    /// T3 (DECISAO.md r5 §3.3): the integrity check of the new backup fails (point
    /// `catalog_backup_integrity_result`): `db_backup_failed`; the database, `-wal` and `-journal`
    /// keep SHA-256 and `stat`; only the backup THIS call created is removed, older files stay.
    #[test]
    fn a0_backup_integrity_failure_aborts_and_leaves_db_untouched() {
        let _g = serial();
        let e = env();
        legacy_rollback(&e);
        std::fs::write(e.bk.join("mai-old.db"), b"user file").unwrap();
        std::fs::write(e.bk.join("notes.txt"), b"keep").unwrap();
        let t = token(&e);
        let before = originals(&e);
        let names = db_dir_names(&e);
        std::env::set_var("MAI_TEST_FAILPOINT", "catalog_backup_integrity_result");
        let r = catalog::open(&authorized(&e, &t));
        std::env::remove_var("MAI_TEST_FAILPOINT");
        assert_eq!(r.err(), Some(catalog::DB_BACKUP_FAILED));
        assert_eq!(originals(&e), before, "database, -wal and -journal untouched (content and stat)");
        assert_eq!(db_dir_names(&e), names, "nothing created next to the database");
        assert_eq!(backups(&e), vec![e.bk.join("mai-old.db"), e.bk.join("notes.txt")], "only this call's backup removed");
        assert_eq!(std::fs::read(e.bk.join("mai-old.db")).unwrap(), b"user file");
        assert_eq!(std::fs::read(e.bk.join("notes.txt")).unwrap(), b"keep");
    }

    #[test]
    fn a0_network_fs_refused() {
        let _g = serial();
        for magic in ["0x6969", "0x517b", "0xff534d42", "0xfe534d42"] {
            let e = env();
            fresh(&e);
            let before = originals(&e);
            std::env::set_var("MAI_TEST_FSTATFS_DB", magic);
            let r = catalog::open(&req(&e));
            let c = catalog::check(&e.db, None);
            std::env::remove_var("MAI_TEST_FSTATFS_DB");
            assert_eq!(r.err(), Some(catalog::DB_NETWORK_FS), "{magic}");
            assert_eq!(c.err(), Some(catalog::DB_NETWORK_FS), "{magic}");
            assert_eq!(originals(&e), before);
            assert_eq!(db_dir_names(&e), vec!["mai.db".to_string()]);
        }
    }

    #[test]
    fn a0_identity_swap_after_open_refused() {
        let _g = serial();
        let e = env();
        legacy_rollback(&e);
        let t = token(&e);
        let other = e.root.join("db/other.db");
        std::fs::copy(&e.db, &other).unwrap();
        let r = at_point(&e, "catalog_before_exclusive", open_thread(&e, &t), || {
            std::fs::rename(&other, &e.db).unwrap(); // another inode now has the name
        });
        assert_eq!(r.err(), Some(catalog::DB_IDENTITY_CHANGED));
        assert!(backups(&e).is_empty());
    }

    #[test]
    fn a0_wal_append_between_token_and_exclusive_aborts() {
        let _g = serial();
        let e = env();
        legacy_wal(&e);
        let t = token(&e);
        let db_before = state(&e.db);
        let mut wal_grew = false;
        let r = at_point(&e, "catalog_before_exclusive", open_thread(&e, &t), || {
            assert_eq!(helper("wal_append_only", &e.db, &[]).status().unwrap().code(), Some(0), "writer appends to the -wal");
            wal_grew = std::fs::metadata(format!("{}-wal", e.db.display())).map(|m| m.len() > 0).unwrap_or(false);
            assert_eq!(state(&e.db), db_before, "only the -wal changed");
        });
        assert!(wal_grew, "the -wal got the commit");
        assert_eq!(r.err(), Some(catalog::DB_CHANGED_DURING_BACKUP), "a -wal that did not exist");
        assert!(backups(&e).is_empty());
        // the other branch of the rule: a `-wal` that ALREADY existed at the token measurement
        // grows between the token and the exclusive mode
        let e = env();
        legacy_wal(&e);
        assert_eq!(helper("wal_append_only", &e.db, &[]).status().unwrap().code(), Some(0));
        let wal = format!("{}-wal", e.db.display());
        let wal_at_token = std::fs::metadata(&wal).unwrap().len();
        assert!(wal_at_token > 0);
        let t = token(&e);
        let r = at_point(&e, "catalog_before_exclusive", open_thread(&e, &t), || {
            assert_eq!(helper("wal_append_only", &e.db, &[]).status().unwrap().code(), Some(0));
            assert!(std::fs::metadata(&wal).unwrap().len() > wal_at_token, "the existing -wal grew");
        });
        assert_eq!(r.err(), Some(catalog::DB_CHANGED_DURING_BACKUP), "a -wal that existed");
        assert!(backups(&e).is_empty());
    }

    #[test]
    fn a0_rollback_write_between_token_and_exclusive_aborts() {
        let _g = serial();
        let e = env();
        legacy_rollback(&e);
        let t = token(&e);
        let r = at_point(&e, "catalog_before_exclusive", open_thread(&e, &t), || {
            assert_eq!(helper("write", &e.db, &[]).status().unwrap().code(), Some(0));
        });
        assert_eq!(r.err(), Some(catalog::DB_CHANGED_DURING_BACKUP));
        assert!(backups(&e).is_empty());
    }

    #[test]
    fn a0_exclusive_lock_blocks_posix_writer_until_migration_ends() {
        let _g = serial();
        for wal in [false, true] {
            let e = env();
            if wal { legacy_wal(&e) } else { legacy_rollback(&e) }
            let t = token(&e);
            let r = at_point(&e, "catalog_between_backup_and_recheck", open_thread(&e, &t), || {
                assert_eq!(helper("write", &e.db, &[]).status().unwrap().code(), Some(BUSY), "wal={wal}");
                assert_eq!(helper("read", &e.db, &[]).status().unwrap().code(), Some(BUSY), "wal={wal}");
            });
            assert_eq!(r, Ok(()), "wal={wal}");
            assert_eq!(backups(&e).len(), 1);
            // after the migration ended (and the entry closed), the writer can write again
            assert_eq!(helper("write", &e.db, &[]).status().unwrap().code(), Some(0), "wal={wal}");
        }
    }

    #[test]
    fn a0_posix_writer_refused_between_backup_and_migration() {
        let _g = serial();
        let e = env();
        legacy_rollback(&e);
        let t = token(&e);
        let mut backup_seen = 0;
        let r = at_point(&e, "catalog_between_backup_and_recheck", open_thread(&e, &t), || {
            backup_seen = backups(&e).len();
            assert_eq!(helper("write", &e.db, &[]).status().unwrap().code(), Some(BUSY));
        });
        assert_eq!((r, backup_seen), (Ok(()), 1));
        let c = Connection::open(&e.db).unwrap();
        let n: i64 = c.query_row("SELECT count(*) FROM work WHERE title = 'h'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "the refused write never landed");
    }

    #[test]
    fn a0_rollback_parked_connection_cannot_read_or_write_until_end() {
        let _g = serial();
        let e = env();
        legacy_rollback(&e);
        let t = token(&e);
        let p = |n: &str| e.sync.join(n);
        let mut h = helper("park_then_try", &e.db, &[
            ("MAI_A0_READY", p("ready").to_str().unwrap()), ("MAI_A0_TRY", p("try").to_str().unwrap()),
            ("MAI_A0_OUT", p("out").to_str().unwrap()), ("MAI_A0_OUT2", p("out2").to_str().unwrap()),
            ("MAI_A0_RELEASE", p("release").to_str().unwrap()),
        ])
        .spawn()
        .unwrap();
        wait_file(&p("ready"), "parked");
        let r = at_point(&e, "catalog_between_backup_and_recheck", open_thread(&e, &t), || {
            std::fs::write(p("try"), b"1").unwrap();
            wait_file(&p("out"), "attempts");
        });
        std::fs::write(p("release"), b"1").unwrap();
        h.wait().unwrap();
        assert_eq!(r, Ok(()));
        assert_eq!(std::fs::read_to_string(p("out")).unwrap(), format!("{BUSY} {BUSY}"), "no read, no write during");
        assert_eq!(std::fs::read_to_string(p("out2")).unwrap(), "0 0", "both work after the end");
    }

    #[test]
    fn a0_file_touched_between_backup_and_recheck_aborts() {
        let _g = serial();
        let e = env();
        legacy_rollback(&e);
        let t = token(&e);
        let r = at_point(&e, "catalog_between_backup_and_recheck", open_thread(&e, &t), || {
            // `utimensat` on the PATH: the database file is not opened
            let c = std::ffi::CString::new(e.db.to_str().unwrap()).unwrap();
            let times = [libc::timespec { tv_sec: 1_000_000, tv_nsec: 0 }; 2];
            // SAFETY: NUL-terminated path and a valid array of two timespecs for the call.
            assert_eq!(unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), 0) }, 0);
        });
        assert_eq!(r.err(), Some(catalog::DB_CHANGED_DURING_BACKUP));
        assert_eq!(backups(&e).len(), 1, "the verified backup is kept");
        let c = Connection::open(&e.db).unwrap();
        let jm: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        assert_eq!(jm, "delete", "not migrated");
    }

    #[test]
    fn a0_inspect_rollback_mode_with_active_writer() {
        let _g = serial();
        let e = env();
        legacy_rollback(&e);
        let db = e.db.clone();
        let r = at_point(&e, "catalog_after_copy", move || catalog::check(&db, None), || {
            assert_eq!(helper("write", &e.db, &[]).status().unwrap().code(), Some(0)); // the copy is now stale
        });
        let report = r.unwrap(); // discarded, retried, consistent
        let now = catalog::check(&e.db, None).unwrap();
        assert_eq!(report.identity, now.identity, "the report describes the database AFTER the write");
        assert!(!db_dir_names(&e).iter().any(|n| n != "mai.db"), "{:?}", db_dir_names(&e));
    }

    #[test]
    fn a0_inspect_wal_mode_with_active_writer_and_wal_reset() {
        let _g = serial();
        let e = env();
        legacy_wal(&e);
        let db = e.db.clone();
        let r = at_point(&e, "catalog_after_copy", move || catalog::check(&db, None), || {
            assert_eq!(helper("write_and_reset_wal", &e.db, &[]).status().unwrap().code(), Some(0));
        });
        let report = r.unwrap();
        assert_eq!(report.identity, catalog::check(&e.db, None).unwrap().identity);
        assert!(report.needs.iter().any(|n| n.contains("vw_edition_search")), "{:?}", report.needs);
    }

    fn crash_child(e: &Env, token: &str, point: &str) -> std::process::ExitStatus {
        helper("catalog_open", &e.db, &[
            ("MAI_A0_TOKEN", token), ("MAI_A0_BK", e.bk.to_str().unwrap()),
            ("MAI_TEST_FAILPOINT", point), ("MAI_TEST_FAILPOINT_ACTION", "abort"),
        ])
        .status()
        .unwrap()
    }

    #[test]
    fn a0_crash_before_first_write_same_token_new_backup() {
        // every test of this binary is serialized: the injection tests change process-wide env
        use std::os::unix::process::ExitStatusExt;
        let _g = serial();
        let e = env();
        legacy_rollback(&e);
        let t = token(&e);
        let before = originals(&e);
        let st = crash_child(&e, &t, "catalog_between_backup_and_recheck");
        assert_eq!(st.signal(), Some(libc::SIGABRT), "a real crash");
        assert_eq!(backups(&e).len(), 1);
        assert_eq!(originals(&e)[0], before[0], "nothing written before the crash");
        // same token, new execution, new copy
        let cat = catalog::open(&authorized(&e, &t)).unwrap();
        assert_eq!(backups(&e).len(), 2);
        assert!(cat.backup.is_some());
    }

    #[test]
    fn a0_crash_hot_journal_refused_and_backup_copy_opens() {
        let _g = serial();
        let e = env();
        legacy_rollback(&e);
        let t = token(&e);
        // a verified backup made by an authorized run that crashed before migrating
        let _ = crash_child(&e, &t, "catalog_between_backup_and_recheck");
        let b = backups(&e).pop().unwrap();
        // then the database is left with a HOT journal by a crashed writer
        let st = helper("rollback_crash", &e.db, &[]).status().unwrap();
        assert!(st.code().is_none(), "crashed");
        let hot = originals(&e);
        assert!(hot[2].is_some(), "a -journal remained");
        assert_eq!(catalog::check(&e.db, None).unwrap_err(), catalog::DB_HOT_JOURNAL);
        assert_eq!(catalog::open(&authorized(&e, &t)).err(), Some(catalog::DB_HOT_JOURNAL));
        assert_eq!(originals(&e), hot, "the interrupted database is not altered nor deleted");
        // manual recovery: a COPY of the verified backup, in another path, opens through the MAI
        let copy = e.root.join("copy/recovered.db");
        std::fs::copy(&b, &copy).unwrap();
        let ce = OpenRequest { db_path: copy.clone(), readers: 1, ..Default::default() };
        let tok = catalog::check(&copy, None).unwrap().token;
        let bk2 = e.root.join("sync");
        let cat = catalog::open(&OpenRequest { authorization: Some(tok), backup_dir: Some(bk2), ..ce }).unwrap();
        let n: i64 = cat.pool.read(|c| c.query_row("SELECT count(*) FROM work WHERE title='Legado'", [], |r| r.get(0))
            .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn a0_crash_after_wal_switch_needs_new_check() {
        // every test of this binary is serialized: the injection tests change process-wide env
        use std::os::unix::process::ExitStatusExt;
        let _g = serial();
        let e = env();
        legacy_rollback(&e);
        // more than the journal mode to change: after the crash something is still pending
        Connection::open(&e.db).unwrap().execute_batch("DROP VIEW vw_edition_search;").unwrap();
        let t = token(&e);
        let before = originals(&e);
        let st = crash_child(&e, &t, "catalog_after_wal_switch");
        assert_eq!(st.signal(), Some(libc::SIGABRT));
        assert_ne!(originals(&e), before, "the WAL switch reached the file before the crash");
        // the database changed (now WAL): the old token no longer matches; a new check does
        assert_eq!(catalog::open(&authorized(&e, &t)).err(), Some(catalog::DB_IDENTITY_MISMATCH));
        let t2 = token(&e);
        assert_ne!(t2, t);
        assert!(catalog::open(&authorized(&e, &t2)).is_ok());
    }
}

// --------------------------------------- correction of msg 2232 (Segurança msg 2228: I1, M1, M3)

/// A database of an older app that needs more than WAL: the legacy search index (FTS5 without
/// `contentless_delete`, with one row), no search triggers, `task.attempts` missing,
/// `user_version = 7`, ROLLBACK journal.
fn legacy_old_app(e: &Env) {
    fresh(e);
    let c = Connection::open(&e.db).unwrap();
    c.execute_batch(
        "DROP TRIGGER trg_search_insert; DROP TRIGGER trg_search_update; DROP TRIGGER trg_search_delete;
         DROP TABLE search;
         CREATE VIRTUAL TABLE search USING fts5(title, authors, series, publisher, tags, tokenize = 'unicode61 remove_diacritics 2');
         ALTER TABLE task DROP COLUMN attempts;
         INSERT INTO work(title) VALUES ('Legado');
         INSERT INTO search(rowid, title, authors, series, publisher, tags) VALUES (1, 'Legado', 'Autor', '', '', '');
         PRAGMA user_version = 7;
         PRAGMA journal_mode = DELETE;",
    )
    .unwrap();
}

/// `sqlite_master`, columns of every table, `user_version`, `journal_mode` and the rows of the
/// search index, read through a READ-ONLY connection (a rollback-journal file gets no side file).
type Structure = (Vec<(String, String, String)>, Vec<(String, String, String)>, i64, String, Vec<(i64, String)>);

fn structure(db: &Path) -> Structure {
    let c = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let master = c
        .prepare("SELECT type, name, COALESCE(sql, '') FROM sqlite_master ORDER BY type, name")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let columns = c
        .prepare(
            "SELECT m.name, p.name, p.type FROM sqlite_master m JOIN pragma_table_info(m.name) p
             WHERE m.type = 'table' ORDER BY m.name, p.cid",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let uv: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    let jm: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    let search = c
        .prepare("SELECT rowid, COALESCE(title, '') FROM search ORDER BY rowid")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    (master, columns, uv, jm, search)
}

/// I1 (§A0 item 9, "sem nada aplicado"; item 4, WAL first): on an EXISTING database whose open needs
/// the migration, an authorized external SQL that is refused leaves `sqlite_master`, the columns,
/// `user_version`, `journal_mode` and the search index as they were; the verified backup stays and
/// nothing else is left next to the database.
#[test]
fn a0_external_sql_refused_after_migration_needs_applies_nothing() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    for sql in [
        "CREATE TABLE before_attach(a); ATTACH DATABASE 'x.db' AS x;",
        "CREATE TABLE before_pragma(a); PRAGMA writable_schema = ON;",
    ] {
        let e = env();
        legacy_old_app(&e);
        let before = structure(&e.db);
        assert_eq!((before.2, before.3.as_str(), before.4.len()), (7, "delete", 1), "{sql}");
        let report = catalog::check(&e.db, Some(sql.as_bytes())).unwrap();
        for need in ["journal_mode:delete->wal", "schema:table:task:changed", "schema:trigger:trg_search_insert:added"] {
            assert!(report.needs.iter().any(|n| n == need), "{need} {:?}", report.needs);
        }
        let r = OpenRequest { external_sql: Some(sql.as_bytes().to_vec()), ..authorized(&e, &report.token) };
        assert_eq!(catalog::open(&r).err(), Some(catalog::DB_SCHEMA_SQL_REFUSED), "{sql}");
        assert_eq!(structure(&e.db), before, "nothing applied: {sql}");
        assert_eq!(backups(&e).len(), 1, "the verified backup stays: {sql}");
        assert_eq!(db_dir_names(&e), vec!["mai.db".to_string()], "no -wal/-shm left: {sql}");
        assert!(!e.root.join("x.db").exists() && !e.root.join("db/x.db").exists());
        // the same changes are still pending (a new `--check` is needed: the file was touched)
        assert_eq!(catalog::check(&e.db, Some(sql.as_bytes())).unwrap().needs, report.needs, "{sql}");
    }
}

/// I1, `--create`: a refused external SQL removes the file THIS call created (only it): nothing of
/// the call is left, another file of the folder stays, and a new `--create` works.
#[test]
fn a0_create_with_refused_external_sql_leaves_no_file() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    let e = env();
    std::fs::write(e.root.join("db/keep.txt"), b"user file").unwrap();
    let r = OpenRequest {
        create: true,
        external_sql: Some(b"CREATE TABLE t(a); ATTACH DATABASE 'x.db' AS x;".to_vec()),
        ..req(&e)
    };
    assert_eq!(catalog::open(&r).err(), Some(catalog::DB_SCHEMA_SQL_REFUSED));
    assert_eq!(db_dir_names(&e), vec!["keep.txt".to_string()], "no database, -wal or -shm left");
    assert_eq!(std::fs::read(e.root.join("db/keep.txt")).unwrap(), b"user file");
    assert!(catalog::open(&OpenRequest { create: true, ..req(&e) }).is_ok(), "a new --create works");
}

/// M1 (matriz AC-4, "fora da pasta do banco"): `MAI_BACKUP_DIR` INSIDE the database folder (one or
/// more levels down) is refused like the folder itself, before any backup; a folder outside works.
#[test]
fn a0_backup_dir_inside_db_dir_refused() {
    // every test of this binary is serialized: the injection tests change process-wide env
    use std::os::unix::fs::PermissionsExt;
    let _g = serial();
    let e = env();
    legacy_rollback(&e);
    let t = token(&e);
    let inside = [e.root.join("db/bk"), e.root.join("db/a/b")];
    for d in &inside {
        std::fs::create_dir_all(d).unwrap();
        for p in [d.as_path(), d.parent().unwrap()] {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    let before = originals(&e);
    for d in &inside {
        let r = OpenRequest { backup_dir: Some(d.clone()), ..authorized(&e, &t) };
        assert_eq!(catalog::open(&r).err(), Some(catalog::DB_BACKUP_DIR_IS_DB_DIR), "{d:?}");
        assert_eq!(std::fs::read_dir(d).unwrap().count(), 0, "{d:?}");
    }
    assert_eq!(originals(&e), before, "database untouched");
    assert!(backups(&e).is_empty());
    assert!(catalog::open(&authorized(&e, &t)).is_ok(), "control: a folder outside works");
    assert_eq!(backups(&e).len(), 1);
}

/// Runs `f` in a thread; after 10 s still blocked: opens `fifo` for writing (which releases a reader
/// blocked on it) and reports `None`.
fn bounded<T: Send + 'static>(fifo: &Path, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(v) => Some(v),
        Err(_) => {
            let _ = std::fs::OpenOptions::new().write(true).open(fifo);
            None
        }
    }
}

fn mkfifo(p: &Path) {
    // `mkfifo(1)` of coreutils: no new `unsafe` block in the test (D4)
    assert!(Command::new("mkfifo").arg("-m").arg("600").arg(p).status().unwrap().success());
}

/// M3: a FIFO (or another non-regular file) in place of the database, of the `-wal` or of the
/// `-journal` never blocks the inspection (`--check`) nor the open: refused with an error, nothing
/// created next to it, the regular database untouched.
#[test]
fn a0_non_regular_db_wal_or_journal_refused_without_blocking() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    for which in ["", "-wal", "-journal"] {
        let e = env();
        if which.is_empty() {
            mkfifo(&e.db);
        } else {
            legacy_rollback(&e);
        }
        let fifo = PathBuf::from(format!("{}{which}", e.db.display()));
        if !which.is_empty() {
            mkfifo(&fifo);
        }
        let db_before = (!which.is_empty()).then(|| state(&e.db));
        let names = db_dir_names(&e);
        let db = e.db.clone();
        let c = bounded(&fifo, move || catalog::check(&db, None).map(drop));
        assert!(matches!(c, Some(Err(_))), "--check with a FIFO as `mai.db{which}`: {c:?} (None = blocked)");
        let r = req(&e);
        let o = bounded(&fifo, move || catalog::open(&r).map(drop));
        assert!(matches!(o, Some(Err(_))), "open with a FIFO as `mai.db{which}`: {o:?} (None = blocked)");
        assert_eq!(db_dir_names(&e), names, "{which}: nothing created");
        if let Some(st) = db_before {
            assert_eq!(state(&e.db), st, "{which}: database untouched");
        }
    }
}

/// AC-8 / NUC-4 guard: outside tests, only `mai_runtime::catalog` and `mai-db` open SQLite or
/// build the proof of lock, and only `mai-db` creates tables (greps of the matrix, as a test).
#[test]
fn a0_lock_proof_built_only_by_catalog() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let mut stack = vec![crates.clone()];
    let mut offenders = Vec::new();
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let p = entry.unwrap().path();
            let rel = p.strip_prefix(&crates).unwrap().to_string_lossy().into_owned();
            if p.is_dir() {
                if !rel.ends_with("target") && !rel.contains("/tests") && !rel.ends_with("tests") {
                    stack.push(p);
                }
                continue;
            }
            if p.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap();
            let in_db = rel.starts_with("mai-db/");
            let in_catalog = rel == "mai-runtime/src/catalog.rs";
            for needle in ["DbPool::open", "Connection::open", "open_and_init", "__from_catalog"] {
                if text.contains(needle) && !in_db && !in_catalog {
                    offenders.push(format!("{rel}: {needle}"));
                }
            }
            for ddl in ["CREATE TABLE", "CREATE VIRTUAL TABLE", "CREATE TRIGGER"] {
                if text.contains(ddl) && !in_db {
                    offenders.push(format!("{rel}: {ddl}"));
                }
            }
        }
    }
    assert!(offenders.is_empty(), "{offenders:?}");
}

// ------------------------------- second round of msg 2232 (VSDD msg 2250: F3; Segurança msg 2252: N1, P1)

/// N1 (§A0 item 9, "sem nada aplicado"): an authorized external SQL that only fails at `COMMIT`
/// (a deferred foreign key) on a database whose open needs the migration: `db_migration_failed`
/// (the current code), and `sqlite_master`, the columns, `user_version`, `journal_mode` and the
/// search index are as before; no `-wal`/`-shm` left; the verified backup stays.
#[test]
fn a0_external_sql_failing_at_commit_applies_nothing() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    let sql = "CREATE TABLE a0_parent(id INTEGER PRIMARY KEY);
               CREATE TABLE a0_child(pid INTEGER REFERENCES a0_parent(id) DEFERRABLE INITIALLY DEFERRED);
               INSERT INTO a0_child VALUES (42);";
    let e = env();
    legacy_old_app(&e);
    let before = structure(&e.db);
    let report = catalog::check(&e.db, Some(sql.as_bytes())).unwrap();
    assert!(report.needs.iter().any(|n| n == "journal_mode:delete->wal"), "{:?}", report.needs);
    let r = OpenRequest { external_sql: Some(sql.as_bytes().to_vec()), ..authorized(&e, &report.token) };
    assert_eq!(catalog::open(&r).err(), Some(catalog::DB_MIGRATION_FAILED));
    assert_eq!(structure(&e.db), before, "nothing applied, journal_mode back to delete");
    assert_eq!(db_dir_names(&e), vec!["mai.db".to_string()], "no -wal/-shm left");
    assert_eq!(backups(&e).len(), 1, "the verified backup stays");
}

/// A `-wal` with a COMMITTED transaction (copied while its connection was open, before any
/// checkpoint) of another database.
fn committed_wal(e: &Env) -> Vec<u8> {
    let src = e.root.join("copy/src.db");
    let c = Connection::open(&src).unwrap();
    c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; CREATE TABLE t(a); INSERT INTO t VALUES (1);")
        .unwrap();
    let wal = std::fs::read(format!("{}-wal", src.display())).unwrap();
    assert!(!wal.is_empty());
    drop(c);
    wal
}

/// Type, size, mtime (s, ns), inode, link target and (regular files) content of a side file,
/// read without opening anything but a regular file.
type SideState = (u32, u64, i64, i64, u64, Option<PathBuf>, Option<Vec<u8>>);

fn side_state(p: &Path) -> SideState {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(p).unwrap();
    let content = m.file_type().is_file().then(|| std::fs::read(p).unwrap());
    (m.mode(), m.size(), m.mtime(), m.mtime_nsec(), m.ino(), std::fs::read_link(p).ok(), content)
}

/// P1: `--create` with a `-wal`, `-shm` or `-journal` already there (any type: a `-wal` with a
/// committed transaction, arbitrary bytes, a link, a FIFO, a folder) and no database: refused with
/// `db_already_exists` BEFORE creating anything (with or without an external SQL); the leftover is
/// byte for byte intact and no database file appears.
#[test]
fn a0_create_refuses_leftover_side_files() {
    // every test of this binary is serialized: the injection tests change process-wide env
    let _g = serial();
    for suffix in ["-wal", "-shm", "-journal"] {
        for kind in ["committed-wal", "bytes", "link", "fifo", "dir"] {
            for sql in [None, Some(b"CREATE TABLE t(a); ATTACH DATABASE 'x.db' AS x;".to_vec())] {
                let e = env();
                let side = PathBuf::from(format!("{}{suffix}", e.db.display()));
                match kind {
                    "committed-wal" => std::fs::write(&side, committed_wal(&e)).unwrap(),
                    "bytes" => std::fs::write(&side, [0x5a_u8; 4096]).unwrap(),
                    "link" => std::os::unix::fs::symlink(e.root.join("copy/nowhere"), &side).unwrap(),
                    "fifo" => mkfifo(&side),
                    _ => std::fs::create_dir(&side).unwrap(),
                }
                let before = side_state(&side);
                let names = db_dir_names(&e);
                let r = OpenRequest { create: true, external_sql: sql.clone(), ..req(&e) };
                let what = format!("{suffix} {kind} sql={}", sql.is_some());
                // bounded: without the refusal SQLite would open a FIFO `-wal` and block
                let got = bounded(&side, move || catalog::open(&r).err());
                assert_eq!(got, Some(Some(catalog::DB_ALREADY_EXISTS)), "{what} (None = blocked)");
                assert!(std::fs::symlink_metadata(&e.db).is_err(), "{what}: no database created");
                assert_eq!(side_state(&side), before, "{what}: leftover intact");
                assert_eq!(db_dir_names(&e), names, "{what}: nothing else created");
            }
        }
    }
}

#[cfg(feature = "test-failpoints")]
mod second_round_failpoints {
    use super::*;

    /// F3: when `PRAGMA journal_mode` does not confirm the mode it was asked to restore (SQLite
    /// answers the CURRENT mode, without an error, when it cannot switch; point
    /// `catalog_restore_journal_result` forces that answer), the refusal is NOT reported as
    /// `db_schema_sql_refused` ("nada aplicado") but as `db_migration_failed`.
    #[test]
    fn a0_restore_journal_mode_not_confirmed_is_migration_failed() {
        let _g = serial();
        let sql = "CREATE TABLE before_attach(a); ATTACH DATABASE 'x.db' AS x;";
        let e = env();
        legacy_old_app(&e);
        let report = catalog::check(&e.db, Some(sql.as_bytes())).unwrap();
        let r = OpenRequest { external_sql: Some(sql.as_bytes().to_vec()), ..authorized(&e, &report.token) };
        std::env::set_var("MAI_TEST_FAILPOINT", "catalog_restore_journal_result");
        let got = catalog::open(&r).err();
        std::env::remove_var("MAI_TEST_FAILPOINT");
        assert_eq!(got, Some(catalog::DB_MIGRATION_FAILED));
        assert_eq!(backups(&e).len(), 1, "the verified backup stays");
    }
}
