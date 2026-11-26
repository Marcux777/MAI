//! N16.6 (spec rev. 13, REQ16; VSDD NB6): `mai-fake-api`, a small deterministic stand-in for the
//! `mai-api` child in the Qt `ManagedBackend` tests (MB5/MB7/MB8). TEST ONLY: crate
//! `mai-testkit` (`publish = false`); no production crate depends on it and the production builds
//! (`cargo build -p mai-cli`) never build it.
//!
//! Usage: `mai-fake-api --listen-fd <n>` (the same argv as MB3), behaviour from `MAI_FAKE_MODE`:
//! - `ok`: announces `api_listening` with the port of the inherited socket and serves
//!   `GET /health` (`{"status":"ok","db":"ok"}`); every other request gets `404`;
//! - `announce_then_exit`: announces, then exits with code 1 after 200 ms without serving;
//! - `never_announce`: adopts the socket, never announces, never accepts;
//! - `wrong_port`: announces a port different from the real one, then serves like `ok`;
//! - `exit_code:<k>`: exits at once with code `k` (0-255), without announcing;
//! - `stderr_flood`: writes exactly 10 MiB of non-JSON lines to stderr, then behaves like `ok`;
//! - `record`: like `ok`, and appends each request received (method, path and all headers,
//!   names in lower case) as one JSON line to the file named by `MAI_FAKE_RECORD`.
//!
//! Requests are handled one at a time, in arrival order, with `Connection: close`. Usage errors
//! (no/invalid `--listen-fd`, unknown or missing mode) exit with code 2.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::time::Duration;

const FLOOD_BYTES: usize = 10 * 1024 * 1024;
const FLOOD_LINE: usize = 1024;
const MAX_HEAD: usize = 64 * 1024;
const MAX_BODY: usize = 1024 * 1024;

enum Mode {
    Ok,
    AnnounceThenExit,
    NeverAnnounce,
    WrongPort,
    ExitCode(i32),
    StderrFlood,
    Record(PathBuf),
}

fn event(level: &str, name: &str) {
    eprintln!("{}", serde_json::json!({"level": level, "event": name}));
}

fn usage(name: &str) -> ! {
    event("ERROR", name);
    std::process::exit(2);
}

fn mode_from_env() -> Mode {
    let Ok(raw) = std::env::var("MAI_FAKE_MODE") else {
        usage("fake_mode_invalid");
    };
    match raw.as_str() {
        "ok" => Mode::Ok,
        "announce_then_exit" => Mode::AnnounceThenExit,
        "never_announce" => Mode::NeverAnnounce,
        "wrong_port" => Mode::WrongPort,
        "stderr_flood" => Mode::StderrFlood,
        "record" => match std::env::var_os("MAI_FAKE_RECORD") {
            Some(p) if !p.is_empty() => Mode::Record(PathBuf::from(p)),
            _ => usage("fake_record_path_missing"),
        },
        other => match other.strip_prefix("exit_code:").map(str::parse::<u8>) {
            Some(Ok(k)) => Mode::ExitCode(i32::from(k)),
            _ => usage("fake_mode_invalid"),
        },
    }
}

fn listen_fd_from_args() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [flag, n] if flag == "--listen-fd" => match n.parse::<i32>() {
            Ok(fd) if fd >= 3 => fd,
            _ => usage("listen_fd_invalid"),
        },
        _ => usage("listen_fd_invalid"),
    }
}

fn announce(port: u16) {
    eprintln!(
        "{}",
        serde_json::json!({"level": "INFO", "event": "api_listening", "port": port})
    );
}

fn flood_stderr() {
    let mut line = vec![b'x'; FLOOD_LINE - 1];
    line.push(b'\n');
    let mut err = std::io::stderr().lock();
    for _ in 0..FLOOD_BYTES / FLOOD_LINE {
        if err.write_all(&line).is_err() {
            std::process::exit(3);
        }
    }
    let _ = err.flush();
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > MAX_HEAD {
            return None;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    // drain the body so the client sees a clean response
    let length = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0)
        .min(MAX_BODY);
    let mut have = buf.len() - (end + 4);
    while have < length {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => have += n,
        }
    }
    Some(Request {
        method,
        path,
        headers,
    })
}

fn record(path: &PathBuf, req: &Request) {
    use std::os::unix::fs::OpenOptionsExt;
    let line = serde_json::json!({
        "method": req.method,
        "path": req.path,
        "headers": req.headers.iter().map(|(k, v)| [k, v]).collect::<Vec<_>>(),
    });
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path);
    match file {
        Ok(mut f) => {
            if writeln!(f, "{line}").is_err() {
                std::process::exit(4);
            }
        }
        Err(_) => std::process::exit(4),
    }
}

fn respond(stream: &mut TcpStream, req: &Request) {
    let (status, body) = if req.method == "GET" && req.path == "/health" {
        ("200 OK", r#"{"status":"ok","db":"ok"}"#)
    } else {
        ("404 Not Found", r#"{"detail":"not_found"}"#)
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn serve(listener: TcpListener, record_to: Option<PathBuf>) -> ! {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        if let Some(req) = read_request(&mut stream) {
            if let Some(path) = &record_to {
                record(path, &req);
            }
            respond(&mut stream, &req);
        }
    }
    std::process::exit(0);
}

fn main() {
    let fd = listen_fd_from_args();
    let mode = mode_from_env();
    if let Mode::ExitCode(k) = mode {
        std::process::exit(k);
    }
    // SAFETY: `fd` (>= 3) was handed to this process by its parent (`pass_fds`) for this purpose
    // and nothing else in the process owns it; the `TcpListener` becomes its single owner. If it
    // is not a listening socket, `local_addr`/`accept` fail and the process exits.
    let listener = unsafe { TcpListener::from_raw_fd(fd) };
    let Ok(addr) = listener.local_addr() else {
        usage("listen_fd_invalid");
    };
    let port = addr.port();
    match mode {
        Mode::NeverAnnounce => loop {
            std::thread::sleep(Duration::from_secs(3600));
        },
        Mode::AnnounceThenExit => {
            announce(port);
            std::thread::sleep(Duration::from_millis(200));
            std::process::exit(1);
        }
        Mode::WrongPort => {
            announce(if port == u16::MAX { 1 } else { port + 1 });
            serve(listener, None)
        }
        Mode::StderrFlood => {
            flood_stderr();
            announce(port);
            serve(listener, None)
        }
        Mode::Ok => {
            announce(port);
            serve(listener, None)
        }
        Mode::Record(path) => {
            announce(port);
            serve(listener, Some(path))
        }
        Mode::ExitCode(_) => unreachable!("handled above"),
    }
}
