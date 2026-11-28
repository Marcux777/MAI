//! A0 (spec `rust-backend-migration.md` §A0; matriz `rust-migration-closure.md` §3.1) for the five
//! current binaries: AC-7 (no implicit path), AC-8 (lock, link, hardlink) and AC-4 (structural
//! change only with the token and a verified backup), one set per binary (AC-1).
//!
//! Every database is synthetic, in a private folder under `TMPDIR` (E0: `$T/tmp`). A "legacy"
//! database is an EMPTY file the test creates itself (valid for SQLite, rollback journal, no
//! schema): opening it would change its structure, so it needs authorization. Nothing here can
//! reach a real database: the binaries run with `env_clear`, `HOME`/`TMPDIR`/`XDG_RUNTIME_DIR`
//! inside the folder and the current directory inside it too.
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const TOKEN: &str = "0b4d28c1a9e76f035b9cf48d06e2137a6f825ba1d3e940c86712fd0ab3594e6c";
static SEQ: AtomicUsize = AtomicUsize::new(0);

struct Run {
    root: PathBuf,
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Run {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "mai-a0-bins-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        for d in ["db", "up", "lib", "home", "tmp", "xdg", "bk", "src"] {
            mkdir_private(&root.join(d));
        }
        std::fs::write(root.join("src/books.csv"), "Book Id,Title,Author\n").unwrap();
        Self { root }
    }

    fn db(&self) -> PathBuf {
        self.root.join("db/mai.db")
    }
}

fn mkdir_private(p: &Path) {
    std::fs::create_dir_all(p).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn bin(name: &str) -> PathBuf {
    PathBuf::from(match name {
        "mai-api" => env!("CARGO_BIN_EXE_mai-api"),
        "mai-import" => env!("CARGO_BIN_EXE_mai-import"),
        "mai-init-db" => env!("CARGO_BIN_EXE_mai-init-db"),
        "mai-organize" => env!("CARGO_BIN_EXE_mai-organize"),
        "mai-social" => env!("CARGO_BIN_EXE_mai-social"),
        other => panic!("unknown binary {other}"),
    })
}

/// Recursive listing with type, size, mode and mtime of every entry (nothing is opened).
fn listing(dir: &Path) -> BTreeMap<PathBuf, (u32, u64, i64, i64)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let m = std::fs::symlink_metadata(&p).unwrap();
            // TMPDIR and XDG_RUNTIME_DIR host the private inspection copy (created and removed):
            // their own mtime may change; their CONTENT is still compared (nothing may be left)
            let scratch = m.file_type().is_dir() && matches!(p.file_name().and_then(|n| n.to_str()), Some("tmp" | "xdg"));
            let (mt, mn) = if scratch { (0, 0) } else { (m.mtime(), m.mtime_nsec()) };
            out.insert(p.clone(), (m.mode(), m.size(), mt, mn));
            if m.file_type().is_dir() {
                stack.push(p);
            }
        }
    }
    out
}

fn base_env(run: &Run, db: Option<&str>) -> Vec<(String, String)> {
    let r = |s: &str| run.root.join(s).display().to_string();
    let mut env = vec![
        ("PATH".to_string(), std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into())),
        ("HOME".to_string(), r("home")),
        ("TMPDIR".to_string(), r("tmp")),
        ("XDG_RUNTIME_DIR".to_string(), r("xdg")),
        ("MAI_UPLOAD_DIR".to_string(), r("up")),
        ("MAI_LIBRARY_DIR".to_string(), r("lib")),
        ("MAI_ALLOWED_SOURCE_ROOTS".to_string(), r("src")),
        ("MAI_DISABLE_WATCHER".to_string(), "1".into()),
        ("MAI_API_TOKEN".to_string(), TOKEN.into()),
        ("MAI_REQUIRE_AUTH_LOOPBACK".to_string(), "1".into()),
        ("MAI_PROVIDER_TIMEOUT".to_string(), "0.1".into()),
        ("MAI_OPENLIBRARY_BASE_URL".to_string(), "http://127.0.0.1:1".into()),
        ("MAI_GOOGLEBOOKS_BASE_URL".to_string(), "http://127.0.0.1:1".into()),
        ("MAI_BOOKBRAINZ_BASE_URL".to_string(), "http://127.0.0.1:1".into()),
    ];
    if let Some(db) = db {
        env.push(("MAI_DB_PATH".to_string(), db.to_string()));
    }
    env
}

fn args_for(name: &str, run: &Run) -> Vec<String> {
    let r = |s: &str| run.root.join(s).display().to_string();
    match name {
        "mai-api" => vec!["--host".into(), "127.0.0.1".into(), "--port".into(), "0".into()],
        "mai-import" => vec![r("src")],
        "mai-init-db" => vec![],
        "mai-organize" => vec!["preview".into(), "--root".into(), r("lib"), "--sample".into(), "0".into()],
        "mai-social" => {
            let csv = run.root.join("src/books.csv");
            vec!["goodreads".into(), "import".into(), csv.display().to_string(), "--dry-run".into()]
        }
        other => panic!("{other}"),
    }
}

/// Runs `name` (env cleared, cwd = the run folder). `mai-api` that reaches `api_listening` is
/// stopped with SIGINT. Returns the exit code and the sanitized events of stderr.
fn exec(name: &str, run: &Run, env: &[(String, String)], extra: &[(&str, &str)]) -> (i32, Vec<String>) {
    let mut cmd = Command::new(bin(name));
    cmd.args(args_for(name, run))
        .env_clear()
        .current_dir(&run.root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let ev = serde_json::from_str::<serde_json::Value>(&line)
                .ok()
                .and_then(|v| v.get("event").and_then(|e| e.as_str()).map(str::to_string))
                .unwrap_or_else(|| format!("unstructured:{line}"));
            if tx.send(ev).is_err() {
                break;
            }
        }
    });
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ev) => {
                let listening = ev == "api_listening";
                events.push(ev);
                if listening {
                    // SAFETY: `kill` on the pid of a child this test spawned and still owns.
                    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(_) => {}
        }
        assert!(Instant::now() < deadline, "{name} did not finish: {events:?}");
    }
    let status = child.wait().unwrap();
    (status.code().unwrap_or(-1), events)
}

fn create_db(run: &Run) {
    let db = run.db().display().to_string();
    let mut cmd = Command::new(bin("mai-init-db"));
    cmd.arg("--create").env_clear().current_dir(&run.root);
    for (k, v) in base_env(run, Some(&db)) {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// A database of the old app: the full schema in ROLLBACK journal mode, with one book row.
/// Opening it would switch it to WAL (`needs = [journal_mode:delete->wal]`): needs authorization.
/// Built through `mai_db` with a real `flock` (no new dependency).
fn legacy_db(run: &Run) {
    create_db(run);
    let file = std::fs::OpenOptions::new().read(true).write(true).open(run.db()).unwrap();
    file.try_lock().unwrap();
    let held = file.try_clone().unwrap();
    let m = file.metadata().unwrap();
    let lock = mai_db::CatalogLock::__from_catalog(file.into(), run.db(), m.dev(), m.ino());
    let conn = mai_db::schema::open_and_init(&lock, mai_db::schema::InitMode::NoChanges).unwrap();
    conn.execute_batch("PRAGMA journal_mode = DELETE; INSERT INTO work(title) VALUES ('Legado');")
        .unwrap();
    drop(conn);
    held.unlock().unwrap();
    drop(lock);
    for side in ["-wal", "-shm", "-journal"] {
        assert!(!run.root.join(format!("db/mai.db{side}")).exists(), "{side}");
    }
}

fn check(run: &Run) -> (Vec<String>, String) {
    let db = run.db().display().to_string();
    let mut cmd = Command::new(bin("mai-init-db"));
    cmd.arg("--check").env_clear().current_dir(&run.root);
    for (k, v) in base_env(run, Some(&db)) {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let needs = text.lines().filter_map(|l| l.strip_prefix("need ").map(str::to_string)).collect();
    let token = text.lines().find_map(|l| l.strip_prefix("token ")).unwrap().to_string();
    (needs, token)
}

fn sha_and_stat(p: &Path) -> (Vec<u8>, u64, i64, i64, u64) {
    let m = std::fs::symlink_metadata(p).unwrap();
    (std::fs::read(p).unwrap(), m.size(), m.mtime(), m.mtime_nsec(), m.ino())
}

// ----------------------------------------------------------------------------- AC-7 bodies

fn no_db_path(name: &str) {
    let run = Run::new();
    let before = listing(&run.root);
    let (code, events) = exec(name, &run, &base_env(&run, None), &[]);
    assert_eq!((code, events.last().cloned()), (2, Some("db_path_required".into())), "{events:?}");
    assert_eq!(listing(&run.root), before, "nothing created");
}

fn relative_db_path(name: &str) {
    let run = Run::new();
    let before = listing(&run.root);
    let (code, events) = exec(name, &run, &base_env(&run, Some("db/mai.db")), &[]);
    assert_eq!((code, events.last().cloned()), (2, Some("db_path_not_absolute".into())), "{events:?}");
    assert_eq!(listing(&run.root), before, "nothing created");
}

fn absent_db_never_created(name: &str) {
    let run = Run::new();
    let before = listing(&run.root);
    for db in [run.db(), run.root.join("missing-dir/mai.db")] {
        let (code, events) = exec(name, &run, &base_env(&run, Some(&db.display().to_string())), &[]);
        assert_eq!((code, events.last().cloned()), (2, Some("db_not_found".into())), "{events:?}");
    }
    assert_eq!(listing(&run.root), before, "nothing created (no folder, database, -wal, lock or backup)");
}

// ----------------------------------------------------------------------------- AC-8 bodies

fn lock_held_refuses_before_any_file(name: &str) {
    let run = Run::new();
    create_db(&run);
    let holder = std::fs::File::open(run.db()).unwrap();
    holder.try_lock().unwrap(); // flock(LOCK_EX) held by another open file description
    let before = listing(&run.root);
    let (code, events) = exec(name, &run, &base_env(&run, Some(&run.db().display().to_string())), &[]);
    assert_eq!((code, events.last().cloned()), (3, Some("db_locked".into())), "{events:?}");
    assert_eq!(listing(&run.root), before, "refused before any file (no -wal/-shm, no backup)");
    drop(holder);
}

fn symlink_path_refused(name: &str) {
    let run = Run::new();
    create_db(&run);
    std::os::unix::fs::symlink(run.root.join("db"), run.root.join("dirlink")).unwrap();
    std::os::unix::fs::symlink(run.db(), run.root.join("db/link.db")).unwrap();
    let before = listing(&run.root);
    for p in [run.root.join("dirlink/mai.db"), run.root.join("db/link.db")] {
        let (code, events) = exec(name, &run, &base_env(&run, Some(&p.display().to_string())), &[]);
        assert_eq!((code, events.last().cloned()), (2, Some("db_path_symlink".into())), "{p:?} {events:?}");
    }
    assert_eq!(listing(&run.root), before);
}

fn hardlink_refused(name: &str) {
    let run = Run::new();
    create_db(&run);
    std::fs::hard_link(run.db(), run.root.join("db/other-name.db")).unwrap();
    let before = listing(&run.root);
    let (code, events) = exec(name, &run, &base_env(&run, Some(&run.db().display().to_string())), &[]);
    assert_eq!((code, events.last().cloned()), (2, Some("db_hardlinked".into())), "{events:?}");
    assert_eq!(listing(&run.root), before);
}

// ----------------------------------------------------------------------------- AC-4 bodies

fn upgrade_without_authorization_refused(name: &str) {
    let run = Run::new();
    legacy_db(&run);
    let original = sha_and_stat(&run.db());
    let before = listing(&run.root);
    let db = run.db().display().to_string();
    let bk = run.root.join("bk").display().to_string();
    for extra in [vec![], vec![("MAI_BACKUP_DIR", bk.as_str())]] {
        let (code, events) = exec(name, &run, &base_env(&run, Some(&db)), &extra);
        assert_eq!((code, events.last().cloned()), (4, Some("db_upgrade_requires_authorization".into())), "{events:?}");
    }
    assert_eq!(sha_and_stat(&run.db()), original, "database untouched");
    assert_eq!(listing(&run.root), before, "nothing created");
}

fn upgrade_wrong_identity_refused(name: &str) {
    let run = Run::new();
    legacy_db(&run);
    let (_needs, token) = check(&run);
    // the database changed after `--check` (another mtime): the token no longer matches
    let f = std::fs::OpenOptions::new().write(true).open(run.db()).unwrap();
    f.set_modified(std::time::SystemTime::now() - Duration::from_secs(3600)).unwrap();
    drop(f);
    let original = sha_and_stat(&run.db());
    let before = listing(&run.root);
    let db = run.db().display().to_string();
    let bk = run.root.join("bk").display().to_string();
    let forged = format!("{}:{}", token.rsplit_once(':').unwrap().0, "1.2.0.0.0000000000000000.w-.j-");
    for t in [token.as_str(), forged.as_str()] {
        let (code, events) = exec(name, &run, &base_env(&run, Some(&db)), &[("MAI_AUTHORIZE_DB_UPGRADE", t), ("MAI_BACKUP_DIR", &bk)]);
        assert_eq!((code, events.last().cloned()), (4, Some("db_identity_mismatch".into())), "{events:?}");
    }
    assert_eq!(sha_and_stat(&run.db()), original);
    assert_eq!(listing(&run.root), before);
}

fn upgrade_with_authorization_backs_up_then_migrates(name: &str) {
    let run = Run::new();
    legacy_db(&run);
    let (needs, token) = check(&run);
    assert!(needs.iter().any(|n| n == "journal_mode:delete->wal"), "{needs:?}");
    let db = run.db().display().to_string();
    let bk = run.root.join("bk").display().to_string();
    let (code, events) = exec(name, &run, &base_env(&run, Some(&db)), &[("MAI_AUTHORIZE_DB_UPGRADE", &token), ("MAI_BACKUP_DIR", &bk)]);
    assert!(events.iter().any(|e| e == "db_backup_verified") && events.iter().any(|e| e == "db_upgraded"), "{events:?}");
    assert!(!events.iter().any(|e| e == "operation_failed" || e.starts_with("db_") && e.ends_with("refused")), "{events:?}");
    let _ = code; // the command itself may legitimately fail later (e.g. nothing to import)
    let backups: Vec<_> = std::fs::read_dir(run.root.join("bk")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(backups.len(), 1, "{backups:?}");
    let b = &backups[0];
    let name_ok = b.file_name().unwrap().to_str().unwrap();
    assert!(name_ok.starts_with("mai-") && name_ok.ends_with(".db"), "{name_ok}");
    assert_eq!(std::fs::metadata(b).unwrap().mode() & 0o777, 0o600);
    // no backup next to the database
    assert!(!std::fs::read_dir(run.root.join("db")).unwrap().any(|e| {
        let n = e.unwrap().file_name();
        n.to_string_lossy().contains(".bak")
    }));
    // migrated: nothing left to change, and the next open needs no authorization
    let (needs_after, _) = check(&run);
    assert_eq!(needs_after, Vec::<String>::new());
}

/// R2 (DECISAO.md r5 §3.2), by binary: after `upgrade_with_authorization_backs_up_then_migrates`,
/// the binary runs again in a NEW process with `MAI_BACKUP_DIR` set and WITHOUT
/// `MAI_AUTHORIZE_DB_UPGRADE`, on a database that needs nothing: `exit=0` and the backup folder
/// listing is the same (no new backup).
fn reopen_with_backup_dir_and_no_needs_makes_no_backup(name: &str) {
    let run = Run::new();
    legacy_db(&run);
    let (_needs, token) = check(&run);
    let db = run.db().display().to_string();
    let bk = run.root.join("bk").display().to_string();
    let (_code, events) = exec(name, &run, &base_env(&run, Some(&db)), &[("MAI_AUTHORIZE_DB_UPGRADE", &token), ("MAI_BACKUP_DIR", &bk)]);
    assert!(events.iter().any(|e| e == "db_backup_verified"), "{events:?}");
    let before = listing(&run.root.join("bk"));
    assert_eq!(before.len(), 1, "{before:?}");
    let (code, events) = if name == "mai-api" {
        // stopped only after a served request (`GET /health`): `exec` sends SIGINT at
        // `api_listening`, before the server's graceful Ctrl-C handler exists
        let mut env = base_env(&run, Some(&db));
        env.push(("MAI_BACKUP_DIR".to_string(), bk.clone()));
        let (status, code, events) = api_session(&run, &env, |port| http(port, "GET /health HTTP/1.1\r\n", b""));
        assert_eq!(status, 200, "{events:?}");
        (code, events)
    } else {
        exec(name, &run, &base_env(&run, Some(&db)), &[("MAI_BACKUP_DIR", &bk)])
    };
    assert_eq!(code, 0, "{events:?}");
    assert!(!events.iter().any(|e| e == "db_backup_verified" || e == "db_upgraded"), "{events:?}");
    assert_eq!(listing(&run.root.join("bk")), before, "same listing of the backup folder");
}

// ------------------------------------------------------------------------- T1 (AC-12, D15 = (a))

/// One-page PDF whose text the in-process reader finds (no helper needed).
fn t1_pdf() -> Vec<u8> {
    let content = b"BT /F1 18 Tf 72 700 Td (Livro T1 da A0) Tj ET";
    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        [format!("<< /Length {} >>\nstream\n", content.len()).into_bytes(), content.to_vec(), b"\nendstream".to_vec()].concat(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).into_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).into_bytes());
    for off in offsets {
        out.extend(format!("{off:010} 00000 n \n").into_bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).into_bytes());
    out
}

/// Schema (`sqlite_master`), `user_version`, `journal_mode` and one count, read AFTER the binary
/// exited (through `mai_db` with a real `flock`, like `legacy_db`). X1 (DECISAO.md r7): the query and
/// the connection are closed, then the lock is released explicitly through a clone of the descriptor
/// (a copy inherited by a process another test thread is creating would otherwise keep it), and only
/// then the `CatalogLock` is dropped.
fn db_facts(run: &Run, count_sql: &str) -> (Vec<(String, String)>, i64, String, i64) {
    let file = std::fs::OpenOptions::new().read(true).write(true).open(run.db()).unwrap();
    file.try_lock().unwrap();
    let held = file.try_clone().unwrap();
    let m = file.metadata().unwrap();
    let lock = mai_db::CatalogLock::__from_catalog(file.into(), run.db(), m.dev(), m.ino());
    let conn = mai_db::schema::open_and_init(&lock, mai_db::schema::InitMode::NoChanges).unwrap();
    let mut st = conn.prepare("SELECT name, COALESCE(sql, '') FROM sqlite_master ORDER BY name").unwrap();
    let schema: Vec<(String, String)> =
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
    drop(st);
    let uv: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    let jm: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    let n: i64 = conn.query_row(count_sql, [], |r| r.get(0)).unwrap();
    drop(conn);
    held.unlock().unwrap();
    drop(lock);
    (schema, uv, jm, n)
}

/// Every `*.db` file of the whole test tree (the database itself excluded): a backup would show.
fn other_db_files(run: &Run) -> Vec<PathBuf> {
    listing(&run.root)
        .into_keys()
        .filter(|p| p != &run.db() && p.extension().and_then(|e| e.to_str()) == Some("db"))
        .collect()
}

/// `mai-api` in a new process: waits for `api_listening`, makes ONE HTTP request (`request`, given
/// the port, returns the status) and only then stops it with SIGINT (the server is serving, so its
/// graceful Ctrl-C handler is armed). Returns (HTTP status, exit code, events).
fn api_session(run: &Run, env: &[(String, String)], request: impl FnOnce(u16) -> u16) -> (u16, i32, Vec<String>) {
    let mut cmd = Command::new(bin("mai-api"));
    cmd.args(args_for("mai-api", run)).env_clear().current_dir(&run.root)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let mut events = Vec::new();
    let port = loop {
        let line = lines.next().expect("mai-api ended before api_listening").unwrap();
        let v: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
        events.push(v.get("event").and_then(|e| e.as_str()).unwrap_or("unstructured").to_string());
        if v.get("event").and_then(|e| e.as_str()) == Some("api_listening") {
            break v["port"].as_u64().unwrap() as u16;
        }
    };
    let status = request(port);
    // graceful stop (SIGINT) through `kill(1)`: no new `unsafe` block in the test (D4)
    let sent = Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap();
    assert!(sent.success(), "SIGINT to mai-api");
    for line in lines.map_while(Result::ok) {
        let v: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
        events.push(v.get("event").and_then(|e| e.as_str()).unwrap_or("unstructured").to_string());
    }
    let code = child.wait().unwrap().code().unwrap_or(-1);
    (status, code, events)
}

/// One raw HTTP/1.1 request to the local `mai-api` (no HTTP client in this crate); returns the status.
fn http(port: u16, head: &str, body: &[u8]) -> u16 {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    write!(s, "{head}Host: 127.0.0.1:{port}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
    s.write_all(body).unwrap();
    let mut resp = Vec::new();
    s.read_to_end(&mut resp).unwrap();
    String::from_utf8_lossy(&resp).split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// `mai-api` uploads `t1.pdf` (`POST /import/upload`, multipart) in one session.
fn api_upload(run: &Run, env: &[(String, String)]) -> (u16, i32, Vec<String>) {
    let boundary = "mai-a0-t1-boundary";
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"t1.pdf\"\r\nContent-Type: application/pdf\r\n\r\n"
    )
    .into_bytes();
    body.extend(t1_pdf());
    body.extend(format!("\r\n--{boundary}--\r\n").into_bytes());
    let head = format!("POST /import/upload HTTP/1.1\r\nContent-Type: multipart/form-data; boundary={boundary}\r\n");
    api_session(run, env, |port| http(port, &head, &body))
}

/// T1 (DECISAO.md r5 §3.3): the database is created first by `mai-init-db --create` (another,
/// finished process); `name` then runs in a NEW process with no `MAI_AUTHORIZE_*` nor
/// `MAI_BACKUP_DIR` and makes its normal write: `exit=0` (`201` for `mai-api`), the written row is in
/// the database (read after the exit), schema/`user_version`/`journal_mode` unchanged, no backup.
fn normal_write_without_authorization_ok(name: &str) {
    let run = Run::new();
    create_db(&run);
    let db = run.db().display().to_string();
    let env = base_env(&run, Some(&db));
    assert!(!env.iter().any(|(k, _)| k.starts_with("MAI_AUTHORIZE") || k == "MAI_BACKUP_DIR"));
    let src_pdf = run.root.join("src/t1.pdf");
    std::fs::write(&src_pdf, t1_pdf()).unwrap();
    let import = |run: &Run| {
        let mut cmd = Command::new(bin("mai-import"));
        cmd.arg(&src_pdf).env_clear().current_dir(&run.root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        for (k, v) in &env {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    };
    let count_sql = match name {
        "mai-api" | "mai-import" => "SELECT count(*) FROM file",
        "mai-organize" => "SELECT count(*) FROM organize_manifest",
        "mai-social" => "SELECT count(*) FROM work WHERE title = 'Livro'",
        other => panic!("T1 is not defined for {other} (T2: NA)"),
    };
    if name == "mai-organize" {
        // a book to organize, imported by another normal process (no authorization either)
        let out = import(&run);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let (schema0, uv0, jm0, n0) = db_facts(&run, count_sql);
    assert_eq!(n0, 0, "{name}: nothing written before");
    match name {
        "mai-api" => {
            let (status, code, events) = api_upload(&run, &env);
            assert_eq!((status, code), (201, 0), "{events:?}");
        }
        "mai-import" => {
            let out = import(&run);
            assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        }
        "mai-organize" | "mai-social" => {
            if name == "mai-social" {
                std::fs::write(run.root.join("src/books.csv"), "Title,Author,Book Id\nLivro,Autor,17\n").unwrap();
            }
            let args: Vec<String> = if name == "mai-social" {
                vec!["goodreads".into(), "import".into(), run.root.join("src/books.csv").display().to_string()]
            } else {
                args_for(name, &run)
            };
            let mut cmd = Command::new(bin(name));
            cmd.args(&args).env_clear().current_dir(&run.root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
            for (k, v) in &env {
                cmd.env(k, v);
            }
            let out = cmd.output().unwrap();
            assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        }
        _ => unreachable!(),
    }
    let (schema1, uv1, jm1, n1) = db_facts(&run, count_sql);
    assert_eq!(n1, 1, "{name}: the normal write is in the database");
    assert_eq!(schema1, schema0, "{name}: sqlite_master unchanged");
    assert_eq!((uv1, jm1.as_str()), (uv0, jm0.as_str()), "{name}: user_version and journal_mode unchanged");
    assert_eq!(other_db_files(&run), Vec::<PathBuf>::new(), "{name}: no backup anywhere in the tree");
    assert_eq!(std::fs::read_dir(run.root.join("bk")).unwrap().count(), 0);
}

/// T6 (DECISAO.md r7 §3.3; divergência (m) do Δ7): on an EXISTING database, with `TMPDIR` pointing
/// to a missing folder and no `XDG_RUNTIME_DIR`, the inspection copy has no private folder: `exit=5`
/// with `db_inspection_failed` (no `api_listening`), and nothing is created (recursive listing and
/// `stat` of the database folder and of the test folder unchanged). Control in the same test: with a
/// private `XDG_RUNTIME_DIR`, the same binary opens. `mai-init-db`: plain open and `--check`.
fn no_private_tmpdir_refuses_before_any_file(name: &str) {
    let run = Run::new();
    create_db(&run);
    let db = run.db().display().to_string();
    let missing = run.root.join("no-such-tmp").display().to_string();
    let without: Vec<(String, String)> = base_env(&run, Some(&db))
        .into_iter()
        .filter(|(k, _)| k != "XDG_RUNTIME_DIR")
        .map(|(k, v)| if k == "TMPDIR" { (k, missing.clone()) } else { (k, v) })
        .collect();
    let mut with = without.clone();
    with.push(("XDG_RUNTIME_DIR".to_string(), run.root.join("xdg").display().to_string()));
    let check = |env: &[(String, String)]| -> (i32, Vec<String>) {
        let mut cmd = Command::new(bin("mai-init-db"));
        cmd.arg("--check").env_clear().current_dir(&run.root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().unwrap();
        let events = String::from_utf8_lossy(&out.stderr)
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter_map(|v| v.get("event").and_then(|e| e.as_str()).map(str::to_string))
            .collect();
        (out.status.code().unwrap_or(-1), events)
    };
    type EnvRun<'a> = Box<dyn Fn(&[(String, String)]) -> (i32, Vec<String>) + 'a>;
    let mut runs: Vec<(&str, EnvRun<'_>)> =
        vec![("open", Box::new(|env: &[(String, String)]| exec(name, &run, env, &[])))];
    if name == "mai-init-db" {
        runs.push(("--check", Box::new(check)));
    }
    for (what, run_it) in &runs {
        let before = (listing(&run.root), std::fs::metadata(&run.root).unwrap().mtime(), std::fs::metadata(run.root.join("db")).unwrap().mtime_nsec());
        let (code, events) = run_it(&without);
        assert_eq!((code, events.last().cloned()), (5, Some("db_inspection_failed".into())), "{name} {what}: {events:?}");
        assert!(!events.iter().any(|e| e == "api_listening"), "{name} {what}: {events:?}");
        let after = (listing(&run.root), std::fs::metadata(&run.root).unwrap().mtime(), std::fs::metadata(run.root.join("db")).unwrap().mtime_nsec());
        assert_eq!(after, before, "{name} {what}: nothing created (no copy, lock, -wal or backup)");
        // control: with a private XDG_RUNTIME_DIR the same binary opens
        let (code, events) = run_it(&with);
        if name == "mai-api" {
            assert!(events.iter().any(|e| e == "api_listening"), "{name} {what} (control): {events:?}");
        } else {
            assert_eq!(code, 0, "{name} {what} (control): {events:?}");
        }
    }
}

macro_rules! per_binary {
    ($($bin:ident => $name:literal),* $(,)?) => {
        $(
            mod $bin {
                #[test]
                fn no_db_path() { super::no_db_path($name) }
                #[test]
                fn relative_db_path() { super::relative_db_path($name) }
                #[test]
                fn absent_db_never_created() { super::absent_db_never_created($name) }
                #[test]
                fn lock_held_refuses_before_any_file() { super::lock_held_refuses_before_any_file($name) }
                #[test]
                fn symlink_path_refused() { super::symlink_path_refused($name) }
                #[test]
                fn hardlink_refused() { super::hardlink_refused($name) }
                #[test]
                fn upgrade_without_authorization_refused() { super::upgrade_without_authorization_refused($name) }
                #[test]
                fn upgrade_wrong_identity_refused() { super::upgrade_wrong_identity_refused($name) }
                #[test]
                fn upgrade_with_authorization_backs_up_then_migrates() {
                    super::upgrade_with_authorization_backs_up_then_migrates($name)
                }
                #[test]
                fn reopen_with_backup_dir_and_no_needs_makes_no_backup() {
                    super::reopen_with_backup_dir_and_no_needs_makes_no_backup($name)
                }
                #[test]
                fn no_private_tmpdir_refuses_before_any_file() {
                    super::no_private_tmpdir_refuses_before_any_file($name)
                }
            }
        )*
    };
}

// Test names: `a0_<bin>::<case>` (= `a0_<bin>_<case>` of the matrix).
per_binary! {
    a0_mai_api => "mai-api",
    a0_mai_import => "mai-import",
    a0_mai_init_db => "mai-init-db",
    a0_mai_organize => "mai-organize",
    a0_mai_social => "mai-social",
}

// T1 by binary (matrix names `a0_<bin>_normal_write_without_authorization_ok`): mai-api (upload),
// mai-import (file), mai-organize (preview, which writes the manifest) and mai-social (goodreads
// import). Not mai-init-db: on an existing database every write of it is structural (T2, NA).
#[test]
fn a0_mai_api_normal_write_without_authorization_ok() {
    normal_write_without_authorization_ok("mai-api")
}

#[test]
fn a0_mai_import_normal_write_without_authorization_ok() {
    normal_write_without_authorization_ok("mai-import")
}

#[test]
fn a0_mai_organize_normal_write_without_authorization_ok() {
    normal_write_without_authorization_ok("mai-organize")
}

#[test]
fn a0_mai_social_normal_write_without_authorization_ok() {
    normal_write_without_authorization_ok("mai-social")
}

// ------------------------------------------------------------------------------- AC-5, AC-13

#[test]
fn a0_init_create_refuses_existing() {
    let run = Run::new();
    create_db(&run);
    let original = sha_and_stat(&run.db());
    let db = run.db().display().to_string();
    let mut cmd = Command::new(bin("mai-init-db"));
    cmd.arg("--create").env_clear().current_dir(&run.root);
    for (k, v) in base_env(&run, Some(&db)) {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("\"db_already_exists\""));
    assert_eq!(sha_and_stat(&run.db()), original, "existing database untouched");
}

#[test]
fn a0_external_dir_group_writable_refused() {
    // the database folder writable by group or others
    for mode in [0o770, 0o702] {
        let run = Run::new();
        create_db(&run);
        std::fs::set_permissions(run.root.join("db"), std::fs::Permissions::from_mode(mode)).unwrap();
        let original = sha_and_stat(&run.db());
        let (code, events) = exec("mai-init-db", &run, &base_env(&run, Some(&run.db().display().to_string())), &[]);
        assert_eq!((code, events.last().cloned()), (2, Some("db_dir_insecure".into())), "{mode:o} {events:?}");
        assert_eq!(sha_and_stat(&run.db()), original);
        std::fs::set_permissions(run.root.join("db"), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    // the backup folder writable by group (a database that needs an upgrade, valid token)
    let run = Run::new();
    legacy_db(&run);
    let (_needs, token) = check(&run);
    std::fs::set_permissions(run.root.join("bk"), std::fs::Permissions::from_mode(0o720)).unwrap();
    let original = sha_and_stat(&run.db());
    let bk = run.root.join("bk").display().to_string();
    let (code, events) = exec("mai-init-db", &run, &base_env(&run, Some(&run.db().display().to_string())),
                              &[("MAI_AUTHORIZE_DB_UPGRADE", &token), ("MAI_BACKUP_DIR", &bk)]);
    assert_eq!((code, events.last().cloned()), (2, Some("db_dir_insecure".into())), "{events:?}");
    assert_eq!(sha_and_stat(&run.db()), original);
    assert_eq!(std::fs::read_dir(run.root.join("bk")).unwrap().count(), 0);
    std::fs::set_permissions(run.root.join("bk"), std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// The schema text of a table is stored in `sqlite_master`, inside the database file.
fn db_contains(run: &Run, text: &str) -> bool {
    let bytes = std::fs::read(run.db()).unwrap();
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

fn init_db(run: &Run, args: &[&str], extra: &[(&str, &str)]) -> (i32, Vec<String>) {
    let db = run.db().display().to_string();
    let mut cmd = Command::new(bin("mai-init-db"));
    cmd.args(args).env_clear().current_dir(&run.root).stderr(Stdio::piped()).stdout(Stdio::null());
    for (k, v) in base_env(run, Some(&db)) {
        cmd.env(k, v);
    }
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    let events = String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| v.get("event").and_then(|e| e.as_str()).map(str::to_string))
        .collect();
    (out.status.code().unwrap_or(-1), events)
}

#[test]
fn a0_init_db_schema_on_new_db_ok() {
    let run = Run::new();
    let sql = run.root.join("src/marker.sql");
    std::fs::write(&sql, "CREATE TABLE a0_marker(id INTEGER);").unwrap();
    let (code, events) = init_db(&run, &["--create", "--schema", &sql.display().to_string()], &[]);
    assert_eq!(code, 0, "{events:?}");
    assert!(db_contains(&run, "CREATE TABLE a0_marker"), "the external SQL ran on the new database");
}

#[test]
fn a0_init_db_schema_on_existing_requires_token_bound_to_sql_sha() {
    let run = Run::new();
    create_db(&run);
    let sql = run.root.join("src/marker.sql");
    std::fs::write(&sql, "CREATE TABLE a0_marker(id INTEGER);").unwrap();
    let s = sql.display().to_string();
    let original = sha_and_stat(&run.db());
    let (code, events) = init_db(&run, &["--schema", &s], &[]);
    assert_eq!((code, events.last().cloned()), (4, Some("db_upgrade_requires_authorization".into())));
    assert_eq!(sha_and_stat(&run.db()), original);
    // the token of `--check --schema` carries `sql_externo:<sha256 of the file>`
    let out = check_with_schema(&run, &s);
    let sha = sha256_hex(&std::fs::read(&sql).unwrap());
    assert!(out.0.contains(&format!("sql_externo:{sha}")), "{:?}", out.0);
    // a token WITHOUT the SQL (plain --check) does not authorize it
    let (_n, plain_token) = check(&run);
    let bk = run.root.join("bk").display().to_string();
    let (code, events) = init_db(&run, &["--schema", &s], &[("MAI_AUTHORIZE_DB_UPGRADE", &plain_token), ("MAI_BACKUP_DIR", &bk)]);
    assert_eq!((code, events.last().cloned()), (4, Some("db_identity_mismatch".into())), "{events:?}");
    assert_eq!(sha_and_stat(&run.db()), original);
    let (code, events) = init_db(&run, &["--schema", &s], &[("MAI_AUTHORIZE_DB_UPGRADE", &out.1), ("MAI_BACKUP_DIR", &bk)]);
    assert_eq!(code, 0, "{events:?}");
    assert!(events.iter().any(|e| e == "db_backup_verified"));
    assert_eq!(std::fs::read_dir(run.root.join("bk")).unwrap().count(), 1);
    assert!(db_contains(&run, "CREATE TABLE a0_marker"));
}

#[test]
fn a0_init_db_schema_changed_file_needs_new_token() {
    let run = Run::new();
    create_db(&run);
    let sql = run.root.join("src/marker.sql");
    std::fs::write(&sql, "CREATE TABLE a0_marker(id INTEGER);").unwrap();
    let s = sql.display().to_string();
    let (_needs, token) = check_with_schema(&run, &s);
    std::fs::write(&sql, "CREATE TABLE a0_other(id INTEGER);").unwrap();
    let bk = run.root.join("bk").display().to_string();
    let original = sha_and_stat(&run.db());
    let (code, events) = init_db(&run, &["--schema", &s], &[("MAI_AUTHORIZE_DB_UPGRADE", &token), ("MAI_BACKUP_DIR", &bk)]);
    assert_eq!((code, events.last().cloned()), (4, Some("db_identity_mismatch".into())), "{events:?}");
    assert_eq!(sha_and_stat(&run.db()), original);
    assert_eq!(std::fs::read_dir(run.root.join("bk")).unwrap().count(), 0);
}

#[test]
fn a0_init_db_schema_escape_statements_refused() {
    for sql_text in [
        "ATTACH DATABASE 'x.db' AS x;",
        "BEGIN; CREATE TABLE t(a); COMMIT;",
        "SAVEPOINT s; CREATE TABLE t(a); RELEASE s;",
        "PRAGMA journal_mode = DELETE;",
        "PRAGMA writable_schema = ON;",
        "CREATE TABLE before_attach(a); ATTACH DATABASE 'x.db' AS x;",
    ] {
        // new database (`--create`)
        let run = Run::new();
        let sql = run.root.join("src/escape.sql");
        std::fs::write(&sql, sql_text).unwrap();
        let s = sql.display().to_string();
        let (code, events) = init_db(&run, &["--create", "--schema", &s], &[]);
        assert_eq!((code, events.last().cloned()), (6, Some("db_schema_sql_refused".into())), "{sql_text} {events:?}");
        assert!(!run.root.join("x.db").exists() && !run.root.join("db/x.db").exists());
        // I1 (msg 2232): the file this call created is removed, so none of the refused SQL remains
        assert!(!run.db().exists(), "{sql_text}: the database this call created is not left");
        assert_eq!(std::fs::read_dir(run.root.join("db")).unwrap().count(), 0, "{sql_text}: nor its -wal/-shm");
        // existing database, with a valid token
        let run = Run::new();
        create_db(&run);
        let sql = run.root.join("src/escape.sql");
        std::fs::write(&sql, sql_text).unwrap();
        let s = sql.display().to_string();
        let (_n, token) = check_with_schema(&run, &s);
        let bk = run.root.join("bk").display().to_string();
        let (code, events) = init_db(&run, &["--schema", &s], &[("MAI_AUTHORIZE_DB_UPGRADE", &token), ("MAI_BACKUP_DIR", &bk)]);
        assert_eq!((code, events.last().cloned()), (6, Some("db_schema_sql_refused".into())), "{sql_text} {events:?}");
        assert!(!run.root.join("x.db").exists() && !run.root.join("db/x.db").exists());
        let (needs_after, _) = check(&run);
        assert!(needs_after.is_empty(), "nothing of the refused SQL applied: {needs_after:?}");
        assert!(!db_contains(&run, "before_attach") && !db_contains(&run, "CREATE TABLE t("), "{sql_text}");
    }
}

#[test]
fn a0_init_db_schema_not_run_during_check() {
    let run = Run::new();
    create_db(&run);
    let sql = run.root.join("src/marker.sql");
    std::fs::write(&sql, "CREATE TABLE a0_marker(id INTEGER);").unwrap();
    let original = sha_and_stat(&run.db());
    let before = listing(&run.root);
    let (needs, _token) = check_with_schema(&run, &sql.display().to_string());
    assert_eq!(needs.len(), 1, "only sql_externo:<sha>: {needs:?}");
    assert!(needs[0].starts_with("sql_externo:"));
    assert_eq!(sha_and_stat(&run.db()), original);
    assert_eq!(listing(&run.root), before, "inspection leaves nothing");
    // and the database still does not have the table
    assert!(!db_contains(&run, "CREATE TABLE a0_marker"));
    assert_eq!(check(&run).0, Vec::<String>::new());
}

fn check_with_schema(run: &Run, sql: &str) -> (Vec<String>, String) {
    let db = run.db().display().to_string();
    let mut cmd = Command::new(bin("mai-init-db"));
    cmd.args(["--check", "--schema", sql]).env_clear().current_dir(&run.root);
    for (k, v) in base_env(run, Some(&db)) {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let needs = text.lines().filter_map(|l| l.strip_prefix("need ").map(str::to_string)).collect();
    let token = text.lines().find_map(|l| l.strip_prefix("token ")).unwrap().to_string();
    (needs, token)
}

fn sha256_hex(data: &[u8]) -> String {
    // no new dependency: `sha256sum` of coreutils
    let mut child = Command::new("sha256sum").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    use std::io::Write;
    child.stdin.take().unwrap().write_all(data).unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8(out.stdout).unwrap().split_whitespace().next().unwrap().to_string()
}

// ------------------------------------- correction of msg 2232 (Segurança msg 2228: M6, I2)

/// M6: a `.env` in the current folder cannot authorize a structural change nor choose the backup
/// folder: `MAI_AUTHORIZE_DB_UPGRADE` and `MAI_BACKUP_DIR` count only from the process environment.
/// The other keys of `.env` still apply (control: `MAI_DB_PATH` from `.env`).
#[test]
fn a0_dotenv_cannot_authorize_upgrade_or_choose_backup_dir() {
    let run = Run::new();
    legacy_db(&run);
    let (_needs, token) = check(&run);
    let db = run.db().display().to_string();
    let bk = run.root.join("bk").display().to_string();
    let original = sha_and_stat(&run.db());
    let dotenv = run.root.join(".env");
    let cases: [(String, Vec<(&str, &str)>); 3] = [
        (format!("MAI_AUTHORIZE_DB_UPGRADE={token}\nMAI_BACKUP_DIR={bk}\n"), vec![]),
        (format!("MAI_AUTHORIZE_DB_UPGRADE={token}\n"), vec![("MAI_BACKUP_DIR", bk.as_str())]),
        (format!("MAI_BACKUP_DIR={bk}\n"), vec![("MAI_AUTHORIZE_DB_UPGRADE", token.as_str())]),
    ];
    for (text, extra) in &cases {
        std::fs::write(&dotenv, text).unwrap();
        let (code, events) = exec("mai-init-db", &run, &base_env(&run, Some(&db)), extra);
        assert_eq!((code, events.last().cloned()), (4, Some("db_upgrade_requires_authorization".into())), "{text} {events:?}");
        assert_eq!(sha_and_stat(&run.db()), original, "{text}: database untouched");
        assert_eq!(std::fs::read_dir(run.root.join("bk")).unwrap().count(), 0, "{text}: no backup");
    }
    // control: `.env` gives MAI_DB_PATH, the process gives the token and the backup folder
    std::fs::write(&dotenv, format!("MAI_DB_PATH={db}\n")).unwrap();
    let (code, events) = exec("mai-init-db", &run, &base_env(&run, None), &[("MAI_AUTHORIZE_DB_UPGRADE", &token), ("MAI_BACKUP_DIR", &bk)]);
    assert_eq!(code, 0, "{events:?}");
    assert!(events.iter().any(|e| e == "db_backup_verified"), "{events:?}");
    assert_eq!(std::fs::read_dir(run.root.join("bk")).unwrap().count(), 1);
}

/// `scripts/guard-real-dbs.sh` of this checkout.
fn guard_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts/guard-real-dbs.sh")
}

fn tool_env(cmd: &mut Command, run: &Run) {
    cmd.env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()))
        .env("HOME", run.root.join("home"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("LANG", "C")
        .current_dir(&run.root)
        .stdin(Stdio::null());
}

fn git(run: &Run, args: &[&str]) {
    let mut cmd = Command::new("git");
    tool_env(&mut cmd, run);
    cmd.args(["-c", "user.name=a0", "-c", "user.email=a0@example.invalid", "-c", "init.defaultBranch=main"]).args(args);
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// A synthetic CANONICAL repository (no `origin`, no alternates) with the guard of this checkout
/// committed and a synthetic `var/data/mai.db`; the synthetic HOME has `.mai/data/`.
fn guard_repo(run: &Run) -> PathBuf {
    let canon = run.root.join("canon");
    mkdir_private(&canon.join("scripts"));
    mkdir_private(&canon.join("var/data"));
    mkdir_private(&run.root.join("home/.mai/data"));
    std::fs::copy(guard_script(), canon.join("scripts/guard-real-dbs.sh")).unwrap();
    std::fs::write(canon.join("var/data/mai.db"), "sintetico canon").unwrap();
    let c = canon.display().to_string();
    git(run, &["init", "-q", &c]);
    git(run, &["-C", &c, "add", "scripts"]);
    git(run, &["-C", &c, "commit", "-q", "-m", "guard"]);
    canon
}

/// Runs a guard script (`before` or `after`) with the synthetic HOME; (exit code, stdout+stderr).
fn guard(run: &Run, script: &Path, mode: &str, extra: &[(&str, &str)]) -> (i32, String) {
    let mut cmd = Command::new("bash");
    tool_env(&mut cmd, run);
    cmd.arg(script).arg(mode).env("MAI_GUARD_STATE", run.root.join("guard.state"));
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

fn append(p: &Path, text: &str) {
    use std::io::Write;
    std::fs::OpenOptions::new().append(true).open(p).unwrap().write_all(text.as_bytes()).unwrap();
}

/// I2: a watched database (and a watched `-wal`) that is a symbolic link: a change in the TARGET
/// (the link itself untouched) makes `after` fail; with nothing changed, `after` passes.
#[test]
fn a0_guard_detects_change_behind_symlinked_db() {
    let run = Run::new();
    let canon = guard_repo(&run);
    let script = canon.join("scripts/guard-real-dbs.sh");
    let data = run.root.join("home/.mai/data");
    std::fs::write(run.root.join("home/target.db"), "alvo").unwrap();
    std::fs::write(run.root.join("home/target.wal"), "wal").unwrap();
    std::os::unix::fs::symlink("../../target.db", data.join("mai.db")).unwrap();
    std::os::unix::fs::symlink(run.root.join("home/target.wal"), data.join("mai.db-wal")).unwrap();
    // the canonical repository's database is a link too
    std::fs::write(run.root.join("canon-target.db"), "alvo canon").unwrap();
    std::fs::remove_file(canon.join("var/data/mai.db")).unwrap();
    std::os::unix::fs::symlink(run.root.join("canon-target.db"), canon.join("var/data/mai.db")).unwrap();
    for victim in ["home/target.db", "home/target.wal", "canon-target.db"] {
        let (code, out) = guard(&run, &script, "before", &[]);
        assert_eq!(code, 0, "{out}");
        let (code, out) = guard(&run, &script, "after", &[]);
        assert_eq!(code, 0, "nothing changed: {out}");
        append(&run.root.join(victim), " mudou");
        let (code, out) = guard(&run, &script, "after", &[]);
        assert_ne!(code, 0, "{victim} changed behind its link: {out}");
    }
}

/// I2: run from a CLONE of the canonical repository (shared, or a plain local clone), the guard
/// cannot tell which repository is canonical: it fails instead of watching the clone's own database;
/// with `MAI_GUARD_REPO` it watches the canonical one (a change there makes `after` fail).
#[test]
fn a0_guard_from_clone_needs_canonical_repo() {
    let run = Run::new();
    let canon = guard_repo(&run);
    let c = canon.display().to_string();
    for (dir, shared) in [("clone-shared", true), ("clone-local", false)] {
        let k = run.root.join(dir).display().to_string();
        if shared {
            git(&run, &["clone", "-q", "--shared", &c, &k]);
        } else {
            git(&run, &["clone", "-q", "--no-hardlinks", &c, &k]);
        }
        let script = run.root.join(dir).join("scripts/guard-real-dbs.sh");
        let (code, out) = guard(&run, &script, "before", &[]);
        assert_ne!(code, 0, "{dir}: must not pass watching only the clone: {out}");
        let (code, out) = guard(&run, &script, "before", &[("MAI_GUARD_REPO", &c)]);
        assert_eq!(code, 0, "{dir}: {out}");
        assert!(out.contains(&format!("{c}/var/data/mai.db")), "{dir}: watches the canonical database: {out}");
        append(&canon.join("var/data/mai.db"), " mudou");
        let (code, out) = guard(&run, &script, "after", &[("MAI_GUARD_REPO", &c)]);
        assert_ne!(code, 0, "{dir}: change in the canonical database: {out}");
    }
    // a relative MAI_GUARD_REPO is refused
    let script = run.root.join("clone-shared/scripts/guard-real-dbs.sh");
    let (code, out) = guard(&run, &script, "before", &[("MAI_GUARD_REPO", "canon")]);
    assert_ne!(code, 0, "{out}");
}

/// I2: run from a linked WORKTREE, the guard watches the main repository's database.
#[test]
fn a0_guard_from_worktree_watches_main_repository() {
    let run = Run::new();
    let canon = guard_repo(&run);
    let c = canon.display().to_string();
    let w = run.root.join("wt").display().to_string();
    git(&run, &["-C", &c, "worktree", "add", "-q", &w]);
    let script = run.root.join("wt/scripts/guard-real-dbs.sh");
    let (code, out) = guard(&run, &script, "before", &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(&format!("{c}/var/data/mai.db")), "watches the main repository's database: {out}");
    append(&canon.join("var/data/mai.db"), " mudou");
    let (code, out) = guard(&run, &script, "after", &[]);
    assert_ne!(code, 0, "change in the main repository's database: {out}");
}

// --------------------------------------- second round of msg 2232 (Segurança msg 2252: N2)

/// N2: a `.env` that starts with the UTF-8 BOM works as before (control: `MAI_DB_PATH` from it
/// opens the database), and still cannot give `MAI_AUTHORIZE_DB_UPGRADE` nor `MAI_BACKUP_DIR`
/// (with the BOM glued to the first key): `db_upgrade_requires_authorization`, nothing changed.
#[test]
fn a0_dotenv_with_bom_works_and_keeps_process_only_keys() {
    const BOM: &str = "\u{feff}";
    let run = Run::new();
    create_db(&run);
    let db = run.db().display().to_string();
    std::fs::write(run.root.join(".env"), format!("{BOM}MAI_DB_PATH={db}\n")).unwrap();
    let (code, events) = exec("mai-init-db", &run, &base_env(&run, None), &[]);
    assert_eq!(code, 0, "a .env with BOM is read: {events:?}");
    let run = Run::new();
    legacy_db(&run);
    let (_needs, token) = check(&run);
    let db = run.db().display().to_string();
    let bk = run.root.join("bk").display().to_string();
    let original = sha_and_stat(&run.db());
    std::fs::write(
        run.root.join(".env"),
        format!("{BOM}MAI_AUTHORIZE_DB_UPGRADE={token}\nMAI_BACKUP_DIR={bk}\nMAI_DB_PATH={db}\n"),
    )
    .unwrap();
    let (code, events) = exec("mai-init-db", &run, &base_env(&run, None), &[]);
    assert_eq!((code, events.last().cloned()), (4, Some("db_upgrade_requires_authorization".into())), "{events:?}");
    assert_eq!(sha_and_stat(&run.db()), original, "database untouched");
    assert_eq!(std::fs::read_dir(run.root.join("bk")).unwrap().count(), 0, "no backup");
}
