use std::io::Read;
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

pub fn run_command_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;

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

    if success {
        Some(String::from_utf8_lossy(&out_bytes).into_owned())
    } else {
        None
    }
}

pub fn run_pdftotext(path: &Path, max_pages: usize, timeout: Duration) -> Option<String> {
    if !command_exists("pdftotext") {
        return None;
    }
    let last_page = max_pages.max(1).to_string();
    let path_str = path.to_str()?;
    run_command_with_timeout(
        "pdftotext",
        &["-f", "1", "-l", &last_page, path_str, "-"],
        timeout,
    )
}

pub fn ocr_pdf_pages(
    path: &Path,
    max_pages: usize,
    dpi: u32,
    lang: &str,
    timeout: Duration,
) -> Vec<String> {
    if !command_exists("pdftoppm") || !command_exists("tesseract") {
        return Vec::new();
    }
    let Ok(tmp_dir) = TempDir::new() else {
        return Vec::new();
    };
    let Some(path_str) = path.to_str() else {
        return Vec::new();
    };
    let prefix = tmp_dir.path().join("page");
    let Some(prefix_str) = prefix.to_str() else {
        return Vec::new();
    };
    let dpi_str = dpi.max(72).to_string();
    let last_page = max_pages.max(1).to_string();

    let rendered = run_command_with_timeout(
        "pdftoppm",
        &["-png", "-r", &dpi_str, "-f", "1", "-l", &last_page, path_str, prefix_str],
        timeout,
    );
    if rendered.is_none() {
        return Vec::new();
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
        if let Some(txt) = run_command_with_timeout("tesseract", &args, timeout) {
            texts.push(txt);
        }
    }
    texts
}
