//! N16.4 + N16.5 (spec rev. 13, REQ16; R16.13): with the process protected (non-dumpable,
//! `RLIMIT_CORE` 0/0), the helpers spawned by the extractor (`pdftotext`, `pdftoppm`,
//! `tesseract`) still read the PINNED source, through their own `/proc/self/fd/<n>` with the
//! descriptor inherited under the same number, and receive a closed environment (no `MAI_*`).
//!
//! Fake helpers are scripts first in `PATH` that dump what they received. The `real_*` tests run
//! the REAL binaries (R16.13): `pdftotext` in every cargo stage of `verify-project` (needs
//! Poppler); the OCR one is `#[ignore]` and runs by hand (needs Poppler and Tesseract).
//! Own test binary: it protects the whole process and changes `PATH`/`MAI_*` (serialized by `ENV`).
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mai_extract::{ExtractConfig, LocalFileExtractor};
use mai_runtime::fs_anchored::AuthorizedRoots;
use mai_runtime::ingest::ingest_file_blocking;
use mai_runtime::lock::OperationLock;
use mai_runtime::protection;
use tempfile::TempDir;

/// A0: every pool comes from `mai_runtime::catalog` (lock on the file, `--create` semantics for a
/// new file, no implicit structural change).
fn open_pool(path: &std::path::Path, readers: usize) -> std::sync::Arc<mai_db::DbPool> {
    let req = mai_runtime::catalog::OpenRequest {
        db_path: path.to_path_buf(),
        create: !path.exists(),
        readers,
        ..Default::default()
    };
    mai_runtime::catalog::open(&req)
        .unwrap_or_else(|e| panic!("catalog open: {e}"))
        .pool
}


const ISBN: &str = "9780306406157";
const TOKEN_SENTINEL: &str = "sentinel-token-5d1c";
const PASSWORD_SENTINEL: &str = "sentinel-password-9e2b";
const HELPER_ENV_ALLOWLIST: [&str; 7] = [
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "TESSDATA_PREFIX",
    "OMP_THREAD_LIMIT",
];
/// Set by `/bin/sh` itself when the fake helper runs.
const SHELL_OWN_VARS: [&str; 4] = ["PWD", "OLDPWD", "SHLVL", "_"];

static ENV: Mutex<()> = Mutex::new(());

/// One page whose only text is in a Form XObject: the in-process page reader finds no text, so
/// the extractor falls back to the `pdftotext` helper.
fn xobject_pdf(text: &str) -> Vec<u8> {
    let inner = format!("BT /F1 18 Tf 72 700 Td ({text}) Tj ET");
    let page = "/Fm1 Do";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Fm1 4 0 R >> >> /Contents 5 0 R >>".to_string(),
        format!("<< /Type /XObject /Subtype /Form /BBox [0 0 612 792] /Resources << /Font << /F1 6 0 R >> >> /Length {} >>\nstream\n{inner}\nendstream", inner.len()),
        format!("<< /Length {} >>\nstream\n{page}\nendstream", page.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{body}\nendobj\n", i + 1));
    }
    let xref = out.len();
    out.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objects.len() + 1
    ));
    for off in offsets {
        out.push_str(&format!("{off:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    ));
    out.into_bytes()
}

struct Case {
    _tmp: TempDir,
    inbox: PathBuf,
    out: PathBuf,
    fakebin: PathBuf,
    roots: AuthorizedRoots,
    pool: std::sync::Arc<mai_db::DbPool>,
}

fn case() -> Case {
    let tmp = TempDir::new().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let inbox = tmp.path().join("inbox");
    let out = tmp.path().join("helper-out");
    let fakebin = tmp.path().join("fakebin");
    for d in [&inbox, &out, &fakebin] {
        fs::create_dir(d).unwrap();
        fs::set_permissions(d, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let roots = AuthorizedRoots::new(vec![inbox.clone()], vec![]);
    let pool = open_pool(tmp.path().join("t.db").as_ref(), 2);
    Case {
        _tmp: tmp,
        inbox,
        out,
        fakebin,
        roots,
        pool,
    }
}

fn script(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    fs::write(&p, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Records env, open descriptors, alias target and the bytes read from the source `$<arg>`.
fn recorder(out: &Path, tag: &str, arg: u8) -> String {
    let o = out.display();
    format!(
        "env > '{o}/{tag}.env'\nls -l /proc/$$/fd > '{o}/{tag}.fds'\nreadlink \"${arg}\" > '{o}/{tag}.alias'\ncat \"${arg}\" > '{o}/{tag}.read'\n"
    )
}

/// C4: the helper holds exactly 0, 1, 2 and (when pinned) the pinned descriptor `n`; the shell's
/// own handle on the script it runs (`script`) is not inherited and is ignored. Stdin is
/// `/dev/null`.
fn assert_only_fds(out: &Path, tag: &str, script: &Path, pinned: bool) {
    let listing = fs::read_to_string(out.join(format!("{tag}.fds"))).unwrap();
    let fds: Vec<(String, String)> = listing
        .lines()
        .filter_map(|l| l.split_once(" -> "))
        .map(|(left, target)| {
            (
                left.split_whitespace().last().unwrap_or("").to_string(),
                target.to_string(),
            )
        })
        .filter(|(_, target)| Path::new(target) != script)
        .collect();
    let mut want: BTreeSet<String> = ["0", "1", "2"].iter().map(|s| s.to_string()).collect();
    if pinned {
        let alias = fs::read_to_string(out.join(format!("{tag}.alias"))).unwrap();
        want.insert(alias.trim().rsplit('/').next().unwrap().to_string());
    }
    let got: BTreeSet<String> = fds.iter().map(|(n, _)| n.clone()).collect();
    assert_eq!(got, want, "{tag}: {fds:?}");
    assert!(
        fds.iter().any(|(n, t)| n == "0" && t == "/dev/null"),
        "{tag} stdin: {fds:?}"
    );
}

/// Runs `f` protected, with `fakebin` first in `PATH` and credential sentinels in the environment.
fn protected_run<T>(fakebin: Option<&Path>, f: impl FnOnce() -> T) -> T {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    protection::protect_process().unwrap();
    assert!(!protection::is_dumpable(), "PR_GET_DUMPABLE must be 0");
    assert_eq!(protection::core_limit(), Some((0, 0)));
    // declared after `_g`, so it restores the environment before the lock is released
    let _restore = RestoreEnv(std::env::var_os("PATH"));
    if let Some(dir) = fakebin {
        let mut p = dir.as_os_str().to_owned();
        p.push(":/usr/bin:/bin");
        std::env::set_var("PATH", p);
    }
    std::env::set_var("MAI_API_TOKEN", TOKEN_SENTINEL);
    std::env::set_var("MAI_ADMIN_PASSWORD", PASSWORD_SENTINEL);
    std::env::set_var("LANG", "C.UTF-8");
    f()
}

/// Removes the sentinels and puts `PATH` back when a protected run ends, also on panic: a failing
/// test must not leave its fake helpers in front of the next one.
struct RestoreEnv(Option<std::ffi::OsString>);

impl Drop for RestoreEnv {
    fn drop(&mut self) {
        std::env::remove_var("MAI_API_TOKEN");
        std::env::remove_var("MAI_ADMIN_PASSWORD");
        match self.0.take() {
            Some(p) => std::env::set_var("PATH", p),
            None => std::env::remove_var("PATH"),
        }
    }
}

fn assert_clean_env(file: &Path) {
    let text = fs::read_to_string(file).unwrap_or_else(|e| panic!("{file:?}: {e}"));
    assert!(!text.contains(TOKEN_SENTINEL) && !text.contains(PASSWORD_SENTINEL));
    let names: BTreeSet<&str> = text
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, _)| k))
        .collect();
    let mai: Vec<_> = names.iter().filter(|k| k.starts_with("MAI_")).collect();
    assert!(mai.is_empty(), "MAI_* reached the helper: {mai:?}");
    let extra: Vec<_> = names
        .iter()
        .filter(|k| !HELPER_ENV_ALLOWLIST.contains(k) && !SHELL_OWN_VARS.contains(k))
        .collect();
    assert!(extra.is_empty(), "outside the allow-list: {extra:?}");
    assert!(
        names.contains("PATH") && names.contains("LANG"),
        "{names:?}"
    );
}

fn assert_read_pinned(out: &Path, tag: &str, content: &[u8]) {
    let alias = fs::read_to_string(out.join(format!("{tag}.alias"))).unwrap();
    assert!(alias.trim().starts_with("/proc/self/fd/"), "{tag}: {alias}");
    assert_eq!(
        fs::read(out.join(format!("{tag}.read"))).unwrap(),
        content,
        "{tag} did not read the pinned bytes"
    );
}

/// Records the local identifiers the ingestion extracted (what a real provider is queried with).
#[derive(Default)]
struct SeenIdentifiers(Mutex<Vec<String>>);

impl mai_core::ports::MetadataProvider for SeenIdentifiers {
    fn name(&self) -> &'static str {
        "recorder"
    }
    fn search(
        &self,
        local: &mai_core::domain::LocalMetadata,
    ) -> Result<Vec<mai_core::domain::Candidate>, mai_core::ports::PortError> {
        self.0
            .lock()
            .unwrap()
            .extend(local.identifiers.iter().cloned());
        Ok(vec![])
    }
}

/// Ingests `content` and returns the local identifiers extracted from it.
fn ingest(c: &Case, cfg: ExtractConfig, name: &str, content: &[u8]) -> Vec<String> {
    let book = c.inbox.join(name);
    fs::write(&book, content).unwrap();
    let ex = LocalFileExtractor::new(cfg);
    let seen = SeenIdentifiers::default();
    ingest_file_blocking(
        &c.pool,
        &c.roots,
        &OperationLock::new(),
        &ex,
        &[&seen],
        &book,
        None,
    )
    .unwrap();
    let ids = seen.0.lock().unwrap().clone();
    ids
}

#[test]
fn pdftotext_helper_reads_pinned_source_with_clean_env_under_protection() {
    let c = case();
    script(
        &c.fakebin,
        "pdftotext",
        &(recorder(&c.out, "pdftotext", 5) + &format!("printf 'ISBN {ISBN}\\n'\n")),
    );
    let content = xobject_pdf("no text for the in-process reader");
    let ids = protected_run(Some(&c.fakebin), || {
        ingest(&c, ExtractConfig::default(), "scan.pdf", &content)
    });
    assert_read_pinned(&c.out, "pdftotext", &content);
    assert_only_fds(&c.out, "pdftotext", &c.fakebin.join("pdftotext"), true);
    assert_clean_env(&c.out.join("pdftotext.env"));
    assert!(ids.contains(&ISBN.to_string()), "{ids:?}");
}

#[test]
fn ocr_helpers_read_pinned_source_with_clean_env_under_protection() {
    let c = case();
    script(&c.fakebin, "pdftotext", "exit 0\n");
    // pdftoppm -png -r <dpi> -f 1 -l <n> <source> <prefix>
    script(
        &c.fakebin,
        "pdftoppm",
        &(recorder(&c.out, "pdftoppm", 8)
            + &format!(
                "stat -c %a \"$(dirname \"$9\")\" > '{}/pages.mode'\n",
                c.out.display()
            )
            + "printf 'png' > \"$9-1.png\"\n"),
    );
    let o = c.out.display();
    script(
        &c.fakebin,
        "tesseract",
        &format!("env > '{o}/tesseract.env'\nls -l /proc/$$/fd > '{o}/tesseract.fds'\nprintf 'ISBN {ISBN}\\n'\n"),
    );
    let content = xobject_pdf("image only");
    let cfg = ExtractConfig {
        pdf_ocr_enabled: true,
        ..ExtractConfig::default()
    };
    let ids = protected_run(Some(&c.fakebin), || ingest(&c, cfg, "scan.pdf", &content));
    assert_read_pinned(&c.out, "pdftoppm", &content);
    assert_only_fds(&c.out, "pdftoppm", &c.fakebin.join("pdftoppm"), true);
    // C4: tesseract reads the rendered page image, never the source: no descriptor for it
    assert_only_fds(&c.out, "tesseract", &c.fakebin.join("tesseract"), false);
    // C5: the page images live in a private (0700) directory, whatever the umask
    assert_eq!(
        fs::read_to_string(c.out.join("pages.mode")).unwrap().trim(),
        "700"
    );
    assert_clean_env(&c.out.join("pdftoppm.env"));
    assert_clean_env(&c.out.join("tesseract.env"));
    assert!(ids.contains(&ISBN.to_string()), "{ids:?}");
}

/// C4: the descriptor is handed TYPED by the ingestion, never parsed back from a path: an
/// unpinned extraction of a path that happens to be a `/proc/self/fd/<n>` symlink gives the
/// helper no descriptor at all.
#[test]
fn unpinned_extraction_never_hands_a_descriptor_parsed_from_the_path() {
    use std::os::fd::AsRawFd;
    let c = case();
    script(
        &c.fakebin,
        "pdftotext",
        &(recorder(&c.out, "pdftotext", 5) + "exit 0\n"),
    );
    let book = c.inbox.join("book.pdf");
    fs::write(&book, xobject_pdf("x")).unwrap();
    let held = fs::File::open(&book).unwrap();
    let alias = c.out.join("alias.pdf");
    std::os::unix::fs::symlink(format!("/proc/self/fd/{}", held.as_raw_fd()), &alias).unwrap();
    protected_run(Some(&c.fakebin), || {
        let ex = LocalFileExtractor::new(ExtractConfig::default());
        let _ = mai_core::ports::FileExtractor::extract(&ex, alias.to_str().unwrap());
    });
    let fds = fs::read_to_string(c.out.join("pdftotext.fds")).unwrap();
    assert!(
        !fds.lines().any(|l| l
            .split(" -> ")
            .next()
            .unwrap_or("")
            .ends_with(&format!(" {}", held.as_raw_fd()))),
        "a descriptor parsed from the path reached the helper: {fds}"
    );
    drop(held);
}

/// C4: when the pinned descriptor cannot be handed to a helper (here: the helper cannot be
/// started at all once the descriptor is requested) the ingestion fails closed with
/// `E_SOURCE_PIN_UNAVAILABLE` and persists nothing (pdftotext and OCR paths).
#[test]
fn helper_without_the_pinned_descriptor_fails_closed() {
    for (helper, ocr) in [("pdftotext", false), ("pdftoppm", true)] {
        let c = case();
        script(&c.fakebin, "pdftotext", "exit 0\n");
        script(&c.fakebin, "tesseract", "exit 0\n");
        // an interpreter that does not exist: `execve` fails once the descriptor was requested
        let p = c.fakebin.join(helper);
        fs::write(&p, "#!/nonexistent/interpreter\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        let book = c.inbox.join("scan.pdf");
        fs::write(&book, xobject_pdf("x")).unwrap();
        let cfg = ExtractConfig {
            pdf_ocr_enabled: ocr,
            ..ExtractConfig::default()
        };
        let r = protected_run(Some(&c.fakebin), || {
            // only the fakes: `execvp` must not fall back to a real helper further down PATH
            std::env::set_var("PATH", &c.fakebin);
            let ex = LocalFileExtractor::new(cfg);
            ingest_file_blocking(
                &c.pool,
                &c.roots,
                &OperationLock::new(),
                &ex,
                &[],
                &book,
                None,
            )
        });
        let err = r.expect_err(helper);
        assert!(
            matches!(err, mai_runtime::RuntimeError::SourcePinUnavailable),
            "{helper}: {err:?}"
        );
        assert_eq!(err.to_string(), "E_SOURCE_PIN_UNAVAILABLE");
        let rows: i64 = c
            .pool
            .read(|conn| {
                conn.query_row("SELECT COUNT(*) FROM file", [], |r| r.get(0))
                    .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
            })
            .unwrap();
        assert_eq!(rows, 0, "{helper}: nothing persisted");
    }
}

/// C4: an extractor reporting the descriptor unavailable maps to `E_SOURCE_PIN_UNAVAILABLE`.
#[test]
fn source_pin_unavailable_from_the_extractor_is_reported_as_such() {
    struct Refusing;
    impl mai_core::ports::FileExtractor for Refusing {
        fn extract(
            &self,
            _: &str,
        ) -> Result<mai_core::domain::ExtractedMetadata, mai_core::ports::PortError> {
            unreachable!("the ingestion always extracts pinned")
        }
        fn extract_pinned(
            &self,
            _: &str,
            _: std::os::fd::BorrowedFd<'_>,
        ) -> Result<mai_core::domain::ExtractedMetadata, mai_core::ports::PortError> {
            Err(mai_core::ports::PortError::SourcePinUnavailable)
        }
    }
    let c = case();
    let book = c.inbox.join("book.epub");
    fs::write(&book, "x").unwrap();
    let err = ingest_file_blocking(
        &c.pool,
        &c.roots,
        &OperationLock::new(),
        &Refusing,
        &[],
        &book,
        None,
    )
    .unwrap_err();
    assert!(
        matches!(err, mai_runtime::RuntimeError::SourcePinUnavailable),
        "{err:?}"
    );
}

/// R16.13, real Poppler: `pdftotext` extracts the ISBN with the protection on.
#[test]
fn real_pdftotext_extracts_isbn_under_protection() {
    let c = case();
    let content = xobject_pdf(&format!("ISBN {ISBN}"));
    let ids = protected_run(None, || {
        ingest(&c, ExtractConfig::default(), "real.pdf", &content)
    });
    assert!(ids.contains(&ISBN.to_string()), "{ids:?}");
}

/// R16.13, real OCR: `pdftoppm` + `tesseract` read the versioned scanned fixture (no text layer)
/// and extract its ISBN with the protection on.
#[test]
#[ignore = "needs poppler-utils + tesseract-ocr; run by hand (R16.13)"]
fn real_ocr_extracts_isbn_from_scanned_fixture_under_protection() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/ocr/scan-isbn.pdf");
    let content = fs::read(&fixture).unwrap();
    let c = case();
    let cfg = ExtractConfig {
        pdf_ocr_enabled: true,
        pdf_ocr_lang: "eng".into(),
        ..ExtractConfig::default()
    };
    let ids = protected_run(None, || ingest(&c, cfg, "scan-isbn.pdf", &content));
    assert!(ids.contains(&ISBN.to_string()), "{ids:?}");
}
