//! SPEC-UPD U2: instalação (R5 a R9, R14). Pastas de teste privadas (`0700`), "binários" falsos em `#!/bin/sh` e
//! servidor local (wiremock). Nenhum teste toca a instalação do usuário nem usa a rede real.
//!
//! As funções `*_with` e os ganchos de falha existem só com a feature `update-test-hooks` (R2b).
#![cfg(feature = "update-test-hooks")]

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mai_app::update::{
    install_with, InstallControl, InstallError, InstallTarget, NotInstallable, Offer, Step, SwapStage,
    UpdateError,
};
use mai_core::version::Version;
use mai_providers::releases::UpdateSource;
use ring::digest;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn v(text: &str) -> Version {
    Version::parse(text).unwrap()
}

/// Pasta privada nova com a cadeia confiável: `<tmp>/opt` (`0755`, como `~/.local/opt/mai`).
struct Home {
    _tmp: tempfile::TempDir,
    opt: PathBuf,
}

fn mkdir(path: &Path, mode: u32) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn script(body: &str) -> Vec<u8> {
    format!("#!/bin/sh\n{body}\n").into_bytes()
}

fn home_with(current: &[u8]) -> Home {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let opt = root.join("opt");
    mkdir(&opt, 0o755);
    let exe = opt.join("mai-desktop");
    fs::write(&exe, current).unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    Home { _tmp: tmp, opt }
}

fn home() -> Home {
    home_with(&script("echo MAI 0.1.0"))
}

impl Home {
    fn exe(&self) -> PathBuf {
        self.opt.join("mai-desktop")
    }

    fn target(&self) -> InstallTarget {
        InstallTarget::open(&self.exe(), true).unwrap()
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> =
            fs::read_dir(&self.opt).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    fn parts(&self) -> Vec<String> {
        self.names().into_iter().filter(|n| n.ends_with(".part")).collect()
    }
}

fn sha256(bytes: &[u8]) -> String {
    digest::digest(&digest::SHA256, bytes).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

struct Served {
    _server: MockServer,
    source: UpdateSource,
    offer: Offer,
}

/// Servidor com `body` no endereço montado da versão e a oferta que o descreve (tamanho e hash certos).
async fn serve(version: &str, body: Vec<u8>) -> Served {
    let server = MockServer::start().await;
    let source = UpdateSource::loopback_for_tests(&server.uri());
    let version = v(version);
    let name = format!("mai-desktop-{version}-linux-x86_64");
    Mock::given(method("GET"))
        .and(path(format!("/Marcux777/MAI/releases/download/v{version}/{name}")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
        .mount(&server)
        .await;
    let offer = Offer {
        version,
        notes: String::new(),
        size: body.len() as u64,
        sha256: sha256(&body),
        asset_name: name.clone(),
        asset_url: source.asset_url(&version, &name),
        page_url: source.page_url(&version),
    };
    Served { _server: server, source, offer }
}

type Outcome = Result<mai_app::update::Installed, UpdateError>;

async fn run(
    served: &Served,
    target: InstallTarget,
    control: InstallControl,
) -> (Outcome, Vec<u64>) {
    let (source, offer) = (served.source, served.offer.clone());
    tokio::task::spawn_blocking(move || {
        let mut seen = Vec::new();
        let result = install_with(&source, &target, &offer, &v("0.1.0"), &control, &mut |done| seen.push(done));
        (result, seen)
    })
    .await
    .unwrap()
}

fn control() -> InstallControl {
    InstallControl::default()
}

fn new_binary(record: &str) -> Vec<u8> {
    script(&format!("echo \"$@\" >/dev/null; {record}\necho MAI 0.2.0"))
}

// ------------------------------------------------------------------ R5

#[test]
fn upd_installable_ok_in_private_chain() {
    let home = home();
    let target = InstallTarget::open(&home.exe(), true).unwrap();
    assert_eq!(target.exe_path(), home.exe());
    assert_eq!(target.dir_path(), home.opt);
}

#[test]
fn upd_not_installable_without_compiled_channel() {
    let home = home();
    assert_eq!(InstallTarget::open(&home.exe(), false).err(), Some(NotInstallable::NoChannel));
}

#[test]
fn upd_not_installable_group_writable_ancestor() {
    let home = home();
    let loose = home.opt.parent().unwrap().join("solta");
    mkdir(&loose, 0o775);
    let inner = loose.join("opt");
    mkdir(&inner, 0o755);
    fs::write(inner.join("mai-desktop"), b"x").unwrap();
    assert_eq!(
        InstallTarget::open(&inner.join("mai-desktop"), true).err(),
        Some(NotInstallable::UntrustedChain)
    );
    // Sem a escrita de grupo no ancestral, passa.
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(InstallTarget::open(&inner.join("mai-desktop"), true).is_ok());
}

#[test]
fn upd_not_installable_user_owned_sticky_ancestor() {
    let home = home();
    let sticky = home.opt.parent().unwrap().join("sticky");
    mkdir(&sticky, 0o1777);
    let inner = sticky.join("opt");
    mkdir(&inner, 0o700);
    fs::write(inner.join("mai-desktop"), b"x").unwrap();
    assert_eq!(
        InstallTarget::open(&inner.join("mai-desktop"), true).err(),
        Some(NotInstallable::UntrustedChain)
    );
}

#[test]
fn upd_not_installable_symlink_in_chain() {
    let home = home();
    let link = home.opt.parent().unwrap().join("link");
    symlink(&home.opt, &link).unwrap();
    assert_eq!(
        InstallTarget::open(&link.join("mai-desktop"), true).err(),
        Some(NotInstallable::UntrustedChain)
    );
}

#[test]
fn upd_not_installable_other_name() {
    let home = home();
    fs::copy(home.exe(), home.opt.join("outro")).unwrap();
    assert_eq!(
        InstallTarget::open(&home.opt.join("outro"), true).err(),
        Some(NotInstallable::WrongName)
    );
}

#[test]
fn upd_not_installable_deleted_exe() {
    let home = home();
    // `current_exe()` devolve este sufixo quando o arquivo foi trocado ou apagado com o programa em execução.
    let deleted = home.opt.join("mai-desktop (deleted)");
    fs::write(&deleted, b"x").unwrap();
    assert_eq!(InstallTarget::open(&deleted, true).err(), Some(NotInstallable::Deleted));
    assert_eq!(
        InstallTarget::open(Path::new("/nao/existe/mai-desktop (deleted)"), true).err(),
        Some(NotInstallable::Deleted)
    );
}

#[test]
fn upd_not_installable_relative_missing_or_not_a_regular_file() {
    let home = home();
    assert_eq!(InstallTarget::open(Path::new("mai-desktop"), true).err(), Some(NotInstallable::NotAbsolute));
    fs::remove_file(home.exe()).unwrap();
    assert!(InstallTarget::open(&home.exe(), true).is_err(), "falta o executável");
    symlink("/bin/sh", home.exe()).unwrap();
    assert_eq!(InstallTarget::open(&home.exe(), true).err(), Some(NotInstallable::NotRegular));
    fs::remove_file(home.exe()).unwrap();
    fs::create_dir(home.exe()).unwrap();
    assert_eq!(InstallTarget::open(&home.exe(), true).err(), Some(NotInstallable::NotRegular));
}

// ------------------------------------------------------------- R6 a R8

#[tokio::test]
async fn upd_swap_atomic_and_keeps_previous() {
    let home = home();
    let old_inode = fs::metadata(home.exe()).unwrap().ino();
    let served = serve("0.2.0", new_binary(":")).await;
    let (result, progress) = run(&served, home.target(), control()).await;
    let installed = result.unwrap();
    assert_eq!(installed.version, v("0.2.0"));
    assert_eq!(installed.previous, "mai-desktop.anterior-0.1.0");
    assert_eq!(fs::read(home.exe()).unwrap(), new_binary(":"));
    assert_eq!(fs::metadata(home.exe()).unwrap().permissions().mode() & 0o777, 0o755);
    // O anterior é o mesmo inode do executável antigo, com o conteúdo antigo.
    let previous = home.opt.join("mai-desktop.anterior-0.1.0");
    assert_eq!(fs::metadata(&previous).unwrap().ino(), old_inode);
    assert_eq!(fs::read(&previous).unwrap(), script("echo MAI 0.1.0"));
    assert_eq!(home.parts(), Vec::<String>::new(), "nenhum temporário esquecido");
    assert_eq!(home.names(), vec!["mai-desktop", "mai-desktop.anterior-0.1.0"]);
    assert_eq!(progress.last().copied(), Some(served.offer.size));
}

#[tokio::test]
async fn upd_part_mode_0600() {
    let home = home();
    let served = serve("0.2.0", new_binary(":")).await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut control = control();
    let log = seen.clone();
    control.hooks.after_part_created = Some(Box::new(move |part: &Path| {
        let mode = fs::metadata(part).unwrap().permissions().mode() & 0o777;
        log.lock().unwrap().push(mode);
    }));
    run(&served, home.target(), control).await.0.unwrap();
    assert_eq!(*seen.lock().unwrap(), vec![0o600], "o temporário nasce 0600 e só vira executável depois do hash");
}

#[tokio::test]
async fn upd_part_synced_before_rename() {
    let home = home();
    let served = serve("0.2.0", new_binary(":")).await;
    let installed = run(&served, home.target(), control()).await.0.unwrap();
    let at = |step: Step| installed.steps.iter().position(|s| *s == step).unwrap_or_else(|| panic!("falta {step:?}"));
    assert!(at(Step::PartCreated) < at(Step::Synced));
    assert!(at(Step::Synced) < at(Step::WriteClosed));
    assert!(at(Step::WriteClosed) < at(Step::Probed), "a prova de carga só depois de fechar a escrita");
    assert!(at(Step::Probed) < at(Step::Linked));
    assert!(at(Step::Linked) < at(Step::Renamed));
    assert!(at(Step::Synced) < at(Step::Renamed), "sync_all do temporário antes do rename");
    assert!(at(Step::Renamed) < at(Step::DirSynced), "fsync da pasta depois do rename");
    assert!(at(Step::DirSynced) < at(Step::Retention));
}

#[tokio::test]
async fn upd_asset_larger_than_declared_aborted() {
    let home = home();
    let mut served = serve("0.2.0", new_binary(":")).await;
    let real = new_binary(":");
    served.offer.size = real.len() as u64 - 5; // o servidor entrega mais do que o manifesto declarou
    let before = fs::read(home.exe()).unwrap();
    let (result, _) = run(&served, home.target(), control()).await;
    assert_eq!(result.err(), Some(UpdateError::Install(InstallError::SizeMismatch)));
    assert_eq!(fs::read(home.exe()).unwrap(), before);
    assert_eq!(home.names(), vec!["mai-desktop"], "nenhum temporário nem anterior");
}

#[tokio::test]
async fn upd_asset_smaller_than_declared_aborted() {
    let home = home();
    let mut served = serve("0.2.0", new_binary(":")).await;
    served.offer.size += 10;
    let (result, _) = run(&served, home.target(), control()).await;
    assert_eq!(result.err(), Some(UpdateError::Install(InstallError::SizeMismatch)));
    assert_eq!(home.names(), vec!["mai-desktop"]);
}

#[tokio::test]
async fn upd_asset_hash_mismatch_aborted() {
    let home = home();
    let marker = home.opt.parent().unwrap().join("rodou");
    let body = new_binary(&format!("touch {}", marker.display()));
    let mut served = serve("0.2.0", body.clone()).await;
    served.offer.sha256 = sha256(b"outro conteudo");
    let before = fs::read(home.exe()).unwrap();
    let (result, _) = run(&served, home.target(), control()).await;
    assert_eq!(result.err(), Some(UpdateError::Install(InstallError::HashMismatch)));
    assert_eq!(fs::read(home.exe()).unwrap(), before);
    assert_eq!(home.names(), vec!["mai-desktop"]);
    // upd_probe_not_run_before_hash: o binário que não passou no hash nunca foi executado.
    assert!(!marker.exists(), "o binário com hash errado não pode rodar");
}

#[tokio::test]
async fn upd_cancel_removes_part() {
    let home = home();
    let big = {
        let mut body = script("echo MAI 0.2.0");
        body.extend(std::iter::repeat_n(b'#', 3 * 1024 * 1024));
        body
    };
    let served = serve("0.2.0", big).await;
    let control = control();
    let cancel = control.cancel.clone();
    let (source, offer, target) = (served.source, served.offer.clone(), home.target());
    let result = tokio::task::spawn_blocking(move || {
        install_with(&source, &target, &offer, &v("0.1.0"), &control, &mut |done| {
            if done > 0 {
                cancel.store(true, Ordering::SeqCst);
            }
        })
    })
    .await
    .unwrap();
    assert_eq!(result.err(), Some(UpdateError::Install(InstallError::Cancelled)));
    assert_eq!(home.names(), vec!["mai-desktop"], "cancelar apaga o temporário e não troca nada");
}

#[tokio::test]
async fn upd_swap_failure_before_rename_keeps_current() {
    let home = home();
    let before = fs::read(home.exe()).unwrap();
    let inode = fs::metadata(home.exe()).unwrap().ino();
    let served = serve("0.2.0", new_binary(":")).await;
    let mut control = control();
    control.hooks.fail_before_rename = true;
    let (result, _) = run(&served, home.target(), control).await;
    assert_eq!(result.err(), Some(UpdateError::Install(InstallError::Swap)));
    assert_eq!(fs::read(home.exe()).unwrap(), before);
    assert_eq!(fs::metadata(home.exe()).unwrap().ino(), inode);
    assert_eq!(home.names(), vec!["mai-desktop"], "sem temporário e sem o anterior que esta tentativa criou");
}

#[tokio::test]
async fn upd_existing_anterior_other_inode_aborts() {
    let home = home();
    fs::write(home.opt.join("mai-desktop.anterior-0.1.0"), b"de outra pessoa").unwrap();
    let before = fs::read(home.exe()).unwrap();
    let served = serve("0.2.0", new_binary(":")).await;
    let (result, _) = run(&served, home.target(), control()).await;
    assert_eq!(result.err(), Some(UpdateError::Install(InstallError::Swap)));
    assert_eq!(fs::read(home.exe()).unwrap(), before);
    assert_eq!(fs::read(home.opt.join("mai-desktop.anterior-0.1.0")).unwrap(), b"de outra pessoa");
    assert_eq!(home.parts(), Vec::<String>::new());
}

#[tokio::test]
async fn upd_existing_anterior_same_inode_is_reused() {
    let home = home();
    fs::hard_link(home.exe(), home.opt.join("mai-desktop.anterior-0.1.0")).unwrap();
    let served = serve("0.2.0", new_binary(":")).await;
    run(&served, home.target(), control()).await.0.unwrap();
    assert_eq!(fs::read(home.exe()).unwrap(), new_binary(":"));
    assert_eq!(fs::read(home.opt.join("mai-desktop.anterior-0.1.0")).unwrap(), script("echo MAI 0.1.0"));
}

#[tokio::test]
async fn upd_current_changed_before_swap_aborts() {
    // Troca antes do `linkat`: o anterior criado apontaria para o arquivo de outra pessoa.
    for stage in [SwapStage::BeforeLink, SwapStage::BeforeRename] {
        let home = home();
        let served = serve("0.2.0", new_binary(":")).await;
        let mut control = control();
        let opt = home.opt.clone();
        control.hooks.before_swap = Some(Box::new(move |at: SwapStage, _dir: &Path| {
            if at == stage {
                // Outra conta (aqui, o teste) troca o executável por um arquivo novo.
                fs::write(opt.join("intruso"), b"intruso").unwrap();
                fs::rename(opt.join("intruso"), opt.join("mai-desktop")).unwrap();
            }
        }));
        let (result, _) = run(&served, home.target(), control).await;
        assert_eq!(result.err(), Some(UpdateError::Install(InstallError::Swap)), "{stage:?}");
        assert_eq!(fs::read(home.exe()).unwrap(), b"intruso", "{stage:?}: o arquivo trocado não é sobrescrito");
        // Nenhum `.part` e nenhum anterior apontando para o arquivo errado (n3: apagado antes de abortar).
        assert_eq!(home.names(), vec!["mai-desktop"], "{stage:?}");
    }
}

// ------------------------------------------------------------------ R7

#[tokio::test]
async fn upd_load_probe_wrong_version_refused() {
    let home = home();
    let served = serve("0.2.0", script("echo MAI 9.9.9")).await;
    let before = fs::read(home.exe()).unwrap();
    let (result, _) = run(&served, home.target(), control()).await;
    assert_eq!(result.err(), Some(UpdateError::Install(InstallError::ProbeFailed)));
    assert_eq!(fs::read(home.exe()).unwrap(), before);
    assert_eq!(home.names(), vec!["mai-desktop"]);
}

#[tokio::test]
async fn upd_load_probe_nonzero_refused() {
    let home = home();
    let served = serve("0.2.0", script("echo MAI 0.2.0; exit 3")).await;
    let (result, _) = run(&served, home.target(), control()).await;
    assert_eq!(result.err(), Some(UpdateError::Install(InstallError::ProbeFailed)));
    assert_eq!(home.names(), vec!["mai-desktop"]);
}

#[tokio::test]
async fn upd_load_probe_extra_or_missing_output_refused() {
    for body in ["echo MAI 0.2.0 extra", "printf 'MAI 0.2.0'", "echo; echo MAI 0.2.0", "head -c 2000 /dev/zero | tr '\\0' a"] {
        let home = home();
        let served = serve("0.2.0", script(body)).await;
        let (result, _) = run(&served, home.target(), control()).await;
        assert_eq!(result.err(), Some(UpdateError::Install(InstallError::ProbeFailed)), "{body}");
        assert_eq!(home.names(), vec!["mai-desktop"], "{body}");
    }
}

#[tokio::test]
async fn upd_load_probe_timeout_killed() {
    let home = home();
    let served = serve("0.2.0", script("exec sleep 30")).await;
    let mut control = control();
    control.probe_timeout = Duration::from_millis(600);
    let started = Instant::now();
    let (result, _) = run(&served, home.target(), control).await;
    assert_eq!(result.err(), Some(UpdateError::Install(InstallError::ProbeTimeout)));
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    assert_eq!(home.names(), vec!["mai-desktop"]);
}

#[tokio::test]
async fn upd_probe_cwd_private_and_removed() {
    let home = home();
    let record = home.opt.parent().unwrap().join("registro");
    let body = script(&format!(
        "{{ stat -c %a \"$PWD\"; ls -A \"$PWD\" | wc -l; echo \"$PWD\"; stat -c %a \"$0\"; env; }} >{}\necho MAI 0.2.0",
        record.display()
    ));
    let served = serve("0.2.0", body).await;
    run(&served, home.target(), control()).await.0.unwrap();
    let text = fs::read_to_string(&record).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("700"), "diretório de trabalho privado");
    assert_eq!(lines.next().map(str::trim), Some("0"), "e vazio");
    let cwd = PathBuf::from(lines.next().unwrap());
    assert!(!cwd.exists(), "apagado no fim da prova de carga");
    assert_eq!(lines.next(), Some("700"), "o temporário vira 0700 antes da prova");
    // Ambiente quase vazio: só PATH e LANG vêm de fora (o `sh` acrescenta PWD, SHLVL e `_`).
    let env: Vec<&str> = lines.collect();
    assert!(env.contains(&"PATH=/usr/bin:/bin"), "{env:?}");
    for leaked in ["HOME=", "USER=", "GDK_DEBUG=", "MAI_GOOGLE_BOOKS_KEY=", "XDG_"] {
        assert!(!env.iter().any(|l| l.starts_with(leaked)), "vazou {leaked}: {env:?}");
    }
}

// ------------------------------------------------------------------ R9

fn touch(dir: &Path, name: &str) {
    fs::write(dir.join(name), name).unwrap();
}

#[tokio::test]
async fn upd_retention_keeps_only_new_anterior_and_ignores_other_names() {
    let home = home();
    for name in ["mai-desktop.anterior-0.0.9", "mai-desktop.anterior-0.0.8", "mai-desktop.anterior-1.2.3"] {
        touch(&home.opt, name);
    }
    // Nomes fora do formato exato nunca são tocados.
    let keep = [
        "mai-desktop.anterior-22d2083",
        "mai-desktop.anterior-0.0.9.bak",
        "mai-desktop.anterior-01.2.3",
        "mai-desktop.anterior-",
        "mai-desktop.anterior-0.0",
        "mai-desktop.anterior-v0.0.9",
        "outro.anterior-0.0.9",
        "mai-desktop.anteriorX0.0.9",
    ];
    for name in keep {
        touch(&home.opt, name);
    }
    symlink("/etc/hostname", home.opt.join("mai-desktop.anterior-0.0.7")).unwrap();
    mkdir(&home.opt.join("mai-desktop.anterior-0.0.6"), 0o755);
    let served = serve("0.2.0", new_binary(":")).await;
    run(&served, home.target(), control()).await.0.unwrap();
    let names = home.names();
    for gone in ["mai-desktop.anterior-0.0.9", "mai-desktop.anterior-0.0.8", "mai-desktop.anterior-1.2.3"] {
        assert!(!names.contains(&gone.to_string()), "{gone} deveria ter sido apagado: {names:?}");
    }
    for kept in keep {
        assert!(names.contains(&kept.to_string()), "{kept} não pode ser tocado: {names:?}");
    }
    assert!(names.contains(&"mai-desktop.anterior-0.1.0".to_string()), "o anterior recém-criado fica");
    assert!(names.contains(&"mai-desktop.anterior-0.0.7".to_string()), "link não é arquivo comum");
    assert!(names.contains(&"mai-desktop.anterior-0.0.6".to_string()), "pasta não é arquivo comum");
}

#[test]
fn upd_stale_part_cleanup_only_exact_pattern() {
    let home = home();
    let stale = [".mai-desktop.update-0123456789abcdef0123456789abcdef.part", ".mai-desktop.update-ffffffffffffffffffffffffffffffff.part"];
    for name in stale {
        touch(&home.opt, name);
    }
    let keep = [
        ".mai-desktop.update-0123456789ABCDEF0123456789abcdef.part",
        ".mai-desktop.update-0123456789abcdef0123456789abcde.part",
        ".mai-desktop.update-0123456789abcdef0123456789abcdef.part.bak",
        ".mai-desktop.update-0123456789abcdef0123456789abcdef",
        ".mai-upload-0123456789abcdef0123456789abcdef.part",
        "mai-desktop.update-0123456789abcdef0123456789abcdef.part",
    ];
    for name in keep {
        touch(&home.opt, name);
    }
    mkdir(&home.opt.join(".mai-desktop.update-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.part"), 0o755);
    symlink("/etc/hostname", home.opt.join(".mai-desktop.update-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.part")).unwrap();
    let removed = home.target().clean_stale_parts();
    assert_eq!(removed, 2);
    let names = home.names();
    for name in stale {
        assert!(!names.contains(&name.to_string()), "{name}");
    }
    for name in keep {
        assert!(names.contains(&name.to_string()), "{name} não pode ser tocado");
    }
    assert!(names.contains(&".mai-desktop.update-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.part".to_string()));
    assert!(names.contains(&".mai-desktop.update-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.part".to_string()));
    assert!(names.contains(&"mai-desktop".to_string()));
}

// ----------------------------------------------------------------- R14

fn snapshot(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect()
}

#[test]
fn restart_env_is_original_snapshot() {
    // O "executável" é uma cópia do próprio `env`: imprime só o ambiente que recebeu, sem o `sh` acrescentar nada.
    let home = home_with(&fs::read("/usr/bin/env").unwrap());
    let original = snapshot(&[("HOME", "/home/exemplo"), ("MAI_GOOGLE_BOOKS_KEY", "chave-de-exemplo"), ("GDK_DEBUG", "gl"), ("LANG", "pt_BR.UTF-8")]);
    let output = home.target().restart_command(&original).unwrap().output().unwrap();
    assert!(output.status.success());
    let mut got: Vec<String> = String::from_utf8(output.stdout).unwrap().lines().map(str::to_string).collect();
    got.sort();
    assert_eq!(
        got,
        vec!["GDK_DEBUG=gl", "HOME=/home/exemplo", "LANG=pt_BR.UTF-8", "MAI_GOOGLE_BOOKS_KEY=chave-de-exemplo"],
        "só o ambiente original, nada herdado do processo atual"
    );
    // Sem o `GDK_DEBUG` que a interface definiu para si: o instantâneo não o tinha, o processo novo também não.
    let without = snapshot(&[("HOME", "/home/exemplo")]);
    let output = home.target().restart_command(&without).unwrap().output().unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "HOME=/home/exemplo\n");
}

#[test]
fn restart_target_is_exe_resolved_at_start() {
    let home = home();
    let target = home.target();
    let command = target.restart_command(&[]).unwrap();
    assert_eq!(command.get_program(), home.exe().as_os_str());
    assert_eq!(command.get_args().count(), 0);
    assert!(command.get_program() != "mai-desktop", "nunca o argv[0] nem uma busca no PATH");
}

#[test]
fn restart_refuses_when_the_chain_turned_untrusted_or_the_exe_vanished() {
    let home = home();
    let target = home.target();
    assert!(target.restart_command(&[]).is_ok());
    fs::set_permissions(&home.opt, fs::Permissions::from_mode(0o775)).unwrap();
    assert_eq!(target.restart_command(&[]).err(), Some(InstallError::NotInstallable));
    fs::set_permissions(&home.opt, fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_file(home.exe()).unwrap();
    assert_eq!(target.restart_command(&[]).err(), Some(InstallError::NotInstallable));
}
