//! Uma chamada por conexão. Apenas o desktop com a trava do acervo oferece o serviço.
use super::{attachments, tools, Phase, Server, MAX_LINE};
use crate::{AppDirs, DesktopConfig, Library, LibraryConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering::SeqCst},
    Arc, Weak,
};
use std::time::{Duration, Instant};

const BUSY: &str = "Acervo em uso. Confira se o desktop permite acesso MCP simultâneo.";
const FAILED: &str =
    "Resposta do desktop indisponível. Confira o acervo antes de repetir a operação.";
const MAX_REPLY: usize = 2 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    name: String,
    args: Value,
    add: bool,
    pdf: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    edit: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    text: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    annotations: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    organize: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    bibliography: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    notes: bool,
    attach: Option<Vec<String>>,
}

struct Endpoint {
    _dir: File,
    path: PathBuf,
}

fn endpoint(dirs: &AppDirs, (dev, ino): (u64, u64)) -> io::Result<Endpoint> {
    let folder = dirs.config.join("agent");
    let dir = File::from(
        mai_runtime::fs_anchored::open_trusted_root_dir(&folder)
            .map_err(|_| io::Error::other(BUSY))?,
    );
    if dir.metadata()?.mode() & 0o777 != 0o700 {
        return Err(io::Error::other(BUSY));
    }
    let path = PathBuf::from(format!(
        "/proc/self/fd/{}/{dev}-{ino}.sock",
        dir.as_raw_fd()
    ));
    Ok(Endpoint { _dir: dir, path })
}

fn send(stream: &mut UnixStream, value: &impl Serialize, limit: usize) -> io::Result<()> {
    let data = serde_json::to_vec(value)?;
    if data.len() > limit {
        return Err(io::Error::other("Mensagem grande demais."));
    }
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(&data)?;
    stream.shutdown(std::net::Shutdown::Write)
}

fn receive<T: serde::de::DeserializeOwned>(
    stream: &mut UnixStream,
    limit: usize,
    secs: u64,
) -> io::Result<T> {
    let until = Instant::now() + Duration::from_secs(secs);
    let mut data = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        stream.set_read_timeout(Some(until.saturating_duration_since(Instant::now())))?;
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(serde_json::from_slice(&data)?);
        }
        if data.len() + n > limit {
            return Err(io::Error::other("Mensagem grande demais."));
        }
        data.extend_from_slice(&chunk[..n]);
    }
}

pub(super) fn forward(
    server: &Server,
    config: &LibraryConfig,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let db = fs::symlink_metadata(&config.db_path).map_err(|_| BUSY)?;
    if !db.is_file() {
        return Err(BUSY.into());
    }
    let addr = endpoint(&server.dirs, (db.dev(), db.ino())).map_err(|_| BUSY)?;
    let mut stream = UnixStream::connect(&addr.path).map_err(|_| BUSY)?;
    let req = Request {
        name: name.into(),
        args: args.clone(),
        add: server.allow_add,
        pdf: server.allow_pdf,
        edit: server.edit,
        text: server.text,
        annotations: server.annotations,
        organize: server.organize,
        bibliography: server.bibliography,
        notes: server.notes,
        attach: server.attach.clone(),
    };
    send(&mut stream, &req, MAX_LINE).map_err(|_| FAILED)?;
    // Europe PMC pode consultar dois serviços (25 + 10 s) antes do PDF (60 s).
    let timeout = if name == "mai_download_pdf" { 110 } else { 90 };
    receive(&mut stream, MAX_REPLY, timeout).map_err(|_| FAILED)?
}

struct Worker {
    dirs: AppDirs,
    library: Weak<Library>,
    online: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    changed: Arc<AtomicBool>,
    add: bool,
    pdf: bool,
    edit: bool,
    text: bool,
    annotations: bool,
    organize: bool,
    bibliography: bool,
    notes: bool,
    attach: Option<Vec<String>>,
}

impl Worker {
    fn dispatch(&self, request: Request) -> Result<Value, String> {
        let Request {
            name,
            args,
            add,
            pdf,
            edit,
            text,
            annotations,
            organize,
            bibliography,
            notes,
            attach,
        } = request;
        let attach = attachments::intersection(attach, self.attach.as_deref());
        let add = add && self.add;
        let notes = notes && self.notes;
        let bibliography = (bibliography || edit) && (self.bibliography || self.edit);
        let edit = edit && self.edit;
        let text = text && self.text;
        let annotations = annotations && self.annotations;
        let organize = organize && self.organize;
        let pdf = pdf && self.pdf;
        if !tools::available(&name, add, pdf, attach.is_some(), edit, text, annotations, organize, bibliography, notes)
            || !tools::arguments_fit(&name, &args, organize)
        {
            return Err("Operação não autorizada pelo desktop ou argumentos inválidos.".into());
        }
        let library = self.library.upgrade().ok_or(BUSY)?;
        let selected = DesktopConfig::load(&self.dirs.config_file()).map_err(|_| BUSY)?;
        if selected.library.as_ref() != Some(library.config())
            || library
                .pool()
                .catalog_lock()
                .verify_path_identity()
                .is_err()
            || !self.active.load(SeqCst)
        {
            return Err(BUSY.into());
        }
        let server = Server {
            dirs: self.dirs.clone(),
            allow_add: add,
            allow_pdf: pdf,
            edit,
            text,
            annotations,
            organize,
            bibliography,
            notes,
            attach,
            phase: Phase::Ready,
            lookup: |_| Err(crate::AppError::Offline),
        };
        let result = server.execute(&library, &name, &args, Some(&self.online))?;
        if result["status"] == "updated"
            || result["status"] == "added"
            || result["status"] == "attached"
            // Artigo que já existia e entrou numa estante.
            || (result["status"] == "exists" && result["collection_id"].is_i64())
        {
            self.changed.store(true, SeqCst);
        }
        Ok(result)
    }

    fn run(self, listener: UnixListener) {
        while self.active.load(SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    if let Ok(req) = receive(&mut stream, MAX_LINE, 3) {
                        let result = self.dispatch(req);
                        let _ = send(&mut stream, &result, MAX_REPLY);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(60))
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }
}

pub struct DesktopBridge {
    endpoint: Endpoint,
    active: Arc<AtomicBool>,
    changed: Arc<AtomicBool>,
}

impl DesktopBridge {
    pub fn start(
        dirs: &AppDirs,
        library: &Arc<Library>,
        online: Arc<AtomicBool>,
        mode: &str,
    ) -> io::Result<Self> {
        let notes = mode.ends_with(",notes");
        let mode = mode.strip_suffix(",notes").unwrap_or(mode);
        let bibliography = mode.ends_with(",bibliography");
        let mode = mode.strip_suffix(",bibliography").unwrap_or(mode);
        let organize = mode.ends_with(",organize");
        let mode = mode.strip_suffix(",organize").unwrap_or(mode);
        let annotations = mode.ends_with(",annotations");
        let mode = mode.strip_suffix(",annotations").unwrap_or(mode);
        let text = mode.ends_with(",text");
        let mode = mode.strip_suffix(",text").unwrap_or(mode);
        let edit = mode.ends_with(",edit");
        let mode = mode.strip_suffix(",edit").unwrap_or(mode);
        let (add, pdf) = match mode {
            "read" => (false, false),
            "read,add" => (true, false),
            "read,pdf" => (false, true),
            "read,pdf,add" | "read,pdf,add,attach" => (true, true),
            _ => return Err(io::Error::other("MAI_MCP inválido")),
        };
        let attach = attachments::hosts(mode == "read,pdf,add,attach")?;
        if !library.organizer_ready() {
            return Err(io::Error::other(BUSY));
        }
        crate::config::create_private_dir(&dirs.config.join("agent"))
            .map_err(|_| io::Error::other(BUSY))?;
        let endpoint = endpoint(dirs, library.pool().catalog_lock().dev_ino())?;
        if let Ok(meta) = fs::symlink_metadata(&endpoint.path) {
            if !meta.file_type().is_socket() {
                return Err(io::Error::other(BUSY));
            }
            match UnixStream::connect(&endpoint.path) {
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                    fs::remove_file(&endpoint.path)?
                }
                _ => return Err(io::Error::other(BUSY)),
            }
        }
        let listener = UnixListener::bind(&endpoint.path)?;
        listener.set_nonblocking(true)?;
        let bridge = Self {
            endpoint,
            active: Arc::new(AtomicBool::new(true)),
            changed: Arc::new(AtomicBool::new(false)),
        };
        let worker = Worker {
            dirs: dirs.clone(),
            library: Arc::downgrade(library),
            online,
            active: bridge.active.clone(),
            changed: bridge.changed.clone(),
            add,
            pdf,
            edit,
            text,
            annotations,
            organize,
            bibliography,
            notes,
            attach,
        };
        std::thread::Builder::new()
            .name("mai-mcp".into())
            .spawn(move || worker.run(listener))?;
        Ok(bridge)
    }

    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, SeqCst)
    }
}

impl Drop for DesktopBridge {
    fn drop(&mut self) {
        self.active.store(false, SeqCst);
        let _ = fs::remove_file(&self.endpoint.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn library() -> (tempfile::TempDir, AppDirs, Arc<Library>) {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = AppDirs {
            config: home.join("config"),
            data: home.join("data"),
            home,
        };
        let lib = Arc::new(Library::create(&dirs, dirs.default_db()).unwrap());
        lib.reconcile_on_open().unwrap();
        DesktopConfig {
            dark: None,
            library: Some(lib.config().clone()),
        }
        .save(&dirs.config_file())
        .unwrap();
        (tmp, dirs, lib)
    }

    #[test]
    fn bridge_intersects_capabilities_and_refuses_requests_after_switch() {
        let (_tmp, dirs, lib) = library();
        let pdf_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/fixtures/pdf_parity/acentos.pdf");
        assert_eq!(
            lib.import_file(&pdf_path, &crate::local_extractor(), &[])
                .status,
            crate::ImportStatus::Added
        );
        let id = lib.snapshot().unwrap().books[0].id;
        let file = lib.detail(id).unwrap().files[0].id;
        let mut worker = Worker {
            dirs: dirs.clone(),
            library: Arc::downgrade(&lib),
            online: Arc::default(),
            active: Arc::default(),
            changed: Arc::default(),
            add: false,
            pdf: false,
            edit: false,
            text: false,
            annotations: false,
            organize: false, bibliography: false, notes: false,
            attach: None,
        };
        for mask in 0..32 {
            let (add, pdf, active) = (mask & 1 != 0, mask & 2 != 0, mask & 4 != 0);
            worker.add = mask & 8 != 0;
            worker.pdf = mask & 16 != 0;
            worker.active.store(active, SeqCst);
            let detail = worker.dispatch(Request {
                name: "mai_get".into(),
                args: json!({"edition_id":id}),
                add,
                pdf,
                edit: false,
                text: false,
                annotations: false,
                organize: false, bibliography: false, notes: false,
                attach: None,
            });
            if active {
                let data = detail.unwrap();
                assert_eq!(
                    data.get("pdf_file_ids").cloned(),
                    (worker.pdf && pdf).then(|| json!([file]))
                );
            } else {
                assert_eq!(detail.unwrap_err(), BUSY);
            }
            for (name, allow) in [
                ("mai_search", true),
                ("mai_add_article", worker.add && add),
                ("mai_read_pdf", worker.pdf && pdf),
                ("mai_search_pdf", worker.pdf && pdf),
            ] {
                let err = worker
                    .dispatch(Request {
                        name: name.into(),
                        args: json!({"invalid":1}),
                        add,
                        pdf,
                        edit: false,
                        text: false,
                        annotations: false,
                        organize: false, bibliography: false, notes: false,
                        attach: None,
                    })
                    .unwrap_err();
                assert_eq!(err.contains("não autorizada"), !allow);
                assert_eq!(err == BUSY, allow && !active);
            }
        }
        DesktopConfig::default().save(&dirs.config_file()).unwrap();
        assert_eq!(
            worker
                .dispatch(Request {
                    name: "mai_search".into(),
                    args: json!({"query":"livro"}),
                    add: false,
                    pdf: false,
                    edit: false,
                    text: false,
                    annotations: false,
                    organize: false, bibliography: false, notes: false,
                    attach: None,
                })
                .unwrap_err(),
            BUSY
        );
    }

    #[test]
    fn owner_serves_queries_without_unlocking_and_retires_socket() {
        let (_tmp, dirs, lib) = library();
        let server = Server {
            dirs: dirs.clone(),
            allow_add: true,
            allow_pdf: true,
            edit: false,
            text: false,
            annotations: false,
            organize: false, bibliography: false, notes: false,
            attach: None,
            phase: Phase::Ready,
            lookup: |_| panic!(),
        };
        let query = json!({"query":"ausente"});
        let bridge = DesktopBridge::start(&dirs, &lib, Arc::default(), "read,add").unwrap();
        assert_eq!(server.call("mai_search", &query).unwrap()["total"], 0);
        assert!(server
            .call("mai_read_pdf", &json!({"edition_id":1}))
            .unwrap_err()
            .contains("não autorizada"));
        assert!(server
            .call("mai_add_article", &json!({"identifier":"10.1000/abc"}))
            .unwrap_err()
            .contains("offline"));
        assert!(Library::open(&dirs, lib.config().clone()).is_err());
        let addr = endpoint(&dirs, lib.pool().catalog_lock().dev_ino()).unwrap();
        drop(bridge);
        assert!(!addr.path.exists());
        assert_eq!(server.call("mai_search", &query).unwrap_err(), BUSY);
        std::os::unix::fs::symlink(dirs.config_file(), &addr.path).unwrap();
        assert!(DesktopBridge::start(&dirs, &lib, Arc::default(), "read").is_err());
        assert!(addr.path.is_symlink());
    }
}
