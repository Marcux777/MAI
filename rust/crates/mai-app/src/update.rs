//! Busca de atualizações ao abrir (SPEC-UPD): gate, manifesto assinado e oferta.
//!
//! Só rede e arquivos de configuração: este módulo não abre, copia nem migra nenhum banco (R10). O manifesto é
//! lido só depois de a assinatura Ed25519 valer para alguma chave de [`release_keys`] (R3).

use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use mai_core::version::{decide_offer, validate_notes, NotesError, OfferRefusal, Version};
pub use mai_providers::releases::ReleaseError;
use mai_providers::releases::{ReleaseClient, UpdateSource};
use mai_runtime::error::RuntimeError;
use mai_runtime::fs_anchored::{
    create_exclusive_tmp_mode, fstatat_regular_nofollow, fsync_dir_fd, linkat_noreplace, list_dir_fd,
    open_trusted_chain, openat_regular_readonly, renameat_replace, unlinkat_verified, FileIdentity,
};
use ring::digest;
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;

use crate::{AppError, UpdatesConfig};

// O build de publicação nunca liga os ajustes de teste (SPEC-UPD R2b).
const _: () = assert!(
    !(cfg!(feature = "update-test-hooks") && option_env!("MAI_UPDATE_CHANNEL").is_some()),
    "update-test-hooks não pode ser compilada junto de MAI_UPDATE_CHANNEL"
);

/// Canal de publicação, definido só na compilação do `release.yml` (`MAI_UPDATE_CHANNEL=github`). Sem ele, o
/// programa nunca busca nem troca o próprio executável.
pub const UPDATE_CHANNEL: Option<&str> = option_env!("MAI_UPDATE_CHANNEL");

pub fn channel_compiled() -> bool {
    UPDATE_CHANNEL == Some("github")
}

/// Prazo total da busca (API, manifesto e assinatura).
pub const CHECK_DEADLINE: Duration = Duration::from_secs(10);
pub const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
pub const SIGNATURE_BYTES: u64 = 64;
pub const MAX_BINARY_BYTES: u64 = 64 * 1024 * 1024;
pub const TARGET: &str = "x86_64-unknown-linux-gnu";
pub const SCHEMA: &str = "mai-update/1";

/// Por que a busca nem começou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateClosed {
    NoChannel,
    Offline,
    LookupsOff,
    UpdatesUnreadable,
    CheckOff,
    NoKeys,
}

/// Erro sanitizado: nenhuma variante carrega URL, caminho, conteúdo da rede ou do arquivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    GateClosed(GateClosed),
    Release(ReleaseError),
    /// Assinatura ausente, de tamanho errado, de outra chave ou que não confere.
    BadSignature,
    ManifestInvalid,
    NotesInvalid(NotesError),
    Refused(OfferRefusal),
    /// `packaging/release-key.pub` ilegível.
    KeyFile,
    Install(InstallError),
}

/// Falhas da instalação (SPEC-UPD R5 a R9, R14).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallError {
    NotInstallable,
    Io,
    SizeMismatch,
    HashMismatch,
    ProbeFailed,
    ProbeTimeout,
    Swap,
    Cancelled,
}

impl UpdateError {
    /// Classe estável para o único evento do `stderr`.
    pub fn class(&self) -> &'static str {
        match self {
            Self::GateClosed(_) => "gate_closed",
            Self::Release(e) => e.class(),
            Self::BadSignature => "bad_signature",
            Self::ManifestInvalid => "manifest_invalid",
            Self::NotesInvalid(_) => "notes_invalid",
            Self::Refused(OfferRefusal::TagMismatch) => "tag_mismatch",
            Self::Refused(OfferRefusal::NotNewer) => "not_newer",
            Self::Refused(OfferRefusal::Skipped) => "skipped",
            Self::KeyFile => "key_file",
            Self::Install(InstallError::NotInstallable) => "not_installable",
            Self::Install(InstallError::Io) => "install_io",
            Self::Install(InstallError::SizeMismatch) => "size_mismatch",
            Self::Install(InstallError::HashMismatch) => "hash_mismatch",
            Self::Install(InstallError::ProbeFailed) => "probe_failed",
            Self::Install(InstallError::ProbeTimeout) => "probe_timeout",
            Self::Install(InstallError::Swap) => "swap_failed",
            Self::Install(InstallError::Cancelled) => "cancelled",
        }
    }

    /// Resultado normal, sem nada a registrar: gate fechado, versão que não é nova, versão pulada, release
    /// ainda inexistente ou ignorada (rascunho, pré-release).
    pub fn is_quiet(&self) -> bool {
        matches!(
            self,
            Self::GateClosed(_)
                | Self::Refused(OfferRefusal::NotNewer | OfferRefusal::Skipped)
                | Self::Release(ReleaseError::Ignored(_) | ReleaseError::Status(404))
        )
    }
}

impl From<ReleaseError> for UpdateError {
    fn from(e: ReleaseError) -> Self {
        Self::Release(e)
    }
}

impl From<InstallError> for UpdateError {
    fn from(e: InstallError) -> Self {
        Self::Install(e)
    }
}

// ------------------------------------------------------------------ chaves

/// Chave pública Ed25519 de publicação (32 bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseKey {
    public: [u8; 32],
}

impl ReleaseKey {
    pub fn from_public_bytes(public: [u8; 32]) -> Self {
        Self { public }
    }

    /// 8 primeiros bytes do SHA-256 da chave, em hexadecimal minúsculo.
    pub fn id(&self) -> String {
        let hash = digest::digest(&digest::SHA256, &self.public);
        hex(&hash.as_ref()[..8])
    }
}

/// Chaves de `packaging/release-key.pub`, o mesmo arquivo que o job `sign` confere (R16). Lista vazia =
/// atualizador desligado. O arquivo é parte da compilação: um arquivo ilegível quebra o build.
const RELEASE_KEYS_PEM: &str = include_str!("../../../../packaging/release-key.pub");

pub fn release_keys() -> Vec<ReleaseKey> {
    parse_release_keys(RELEASE_KEYS_PEM).expect("packaging/release-key.pub ilegível")
}

const SPKI_ED25519_PREFIX: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];
const PEM_BEGIN: &str = "-----BEGIN PUBLIC KEY-----";
const PEM_END: &str = "-----END PUBLIC KEY-----";

/// Zero ou mais blocos PEM `PUBLIC KEY` Ed25519 (saída de `openssl pkey -pubout`); linhas `#` são comentário.
/// Qualquer bloco que não seja exatamente uma chave Ed25519 derruba a lista inteira.
pub fn parse_release_keys(text: &str) -> Result<Vec<ReleaseKey>, UpdateError> {
    let mut keys = Vec::new();
    let mut block: Option<String> = None;
    for line in text.lines().map(str::trim) {
        match (&mut block, line) {
            (None, "") => {}
            (None, l) if l.starts_with('#') => {}
            (None, PEM_BEGIN) => block = Some(String::new()),
            (Some(body), PEM_END) => {
                keys.push(key_from_pem_body(body)?);
                block = None;
            }
            (Some(body), l) if !l.is_empty() && !l.starts_with('-') && !l.starts_with('#') => body.push_str(l),
            _ => return Err(UpdateError::KeyFile),
        }
    }
    if block.is_some() {
        return Err(UpdateError::KeyFile);
    }
    Ok(keys)
}

fn key_from_pem_body(body: &str) -> Result<ReleaseKey, UpdateError> {
    let der = base64_decode(body).ok_or(UpdateError::KeyFile)?;
    if der.len() != 44 || der[..12] != SPKI_ED25519_PREFIX {
        return Err(UpdateError::KeyFile);
    }
    let public: [u8; 32] = der[12..].try_into().map_err(|_| UpdateError::KeyFile)?;
    Ok(ReleaseKey { public })
}

/// Base64 padrão (RFC 4648), com `=` só no fim e comprimento múltiplo de 4.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let padding = bytes.iter().rev().take_while(|b| **b == b'=').count();
    if padding > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for (index, group) in bytes.chunks(4).enumerate() {
        let last = index == bytes.len() / 4 - 1;
        let mut value = 0u32;
        let mut missing = 0;
        for &b in group {
            let digit = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' if last => {
                    missing += 1;
                    0
                }
                _ => return None,
            };
            if missing > 0 && b != b'=' {
                return None;
            }
            value = (value << 6) | u32::from(digit);
        }
        let triple = value.to_be_bytes();
        out.extend_from_slice(&triple[1..4 - missing]);
    }
    Some(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// --------------------------------------------------------------- manifesto

/// Confere a assinatura Ed25519 (64 bytes) sobre os bytes exatos do manifesto, por alguma das chaves.
pub fn verify_manifest(keys: &[ReleaseKey], manifest: &[u8], signature: &[u8]) -> Result<(), UpdateError> {
    if signature.len() as u64 != SIGNATURE_BYTES {
        return Err(UpdateError::BadSignature);
    }
    let valid = keys
        .iter()
        .any(|key| UnparsedPublicKey::new(&ED25519, &key.public).verify(manifest, signature).is_ok());
    if valid {
        Ok(())
    } else {
        Err(UpdateError::BadSignature)
    }
}

#[derive(Deserialize)]
struct RawManifest {
    schema: String,
    version: String,
    target: String,
    name: String,
    size: u64,
    sha256: String,
    notes: String,
    #[serde(default)]
    key_id: Option<String>,
}

/// Manifesto já validado (campos, não a assinatura).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub notes: String,
    pub key_id: Option<String>,
}

fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Valida os campos. Chamar só depois de [`verify_manifest`].
pub fn parse_manifest(bytes: &[u8]) -> Result<Manifest, UpdateError> {
    let raw: RawManifest = serde_json::from_slice(bytes).map_err(|_| UpdateError::ManifestInvalid)?;
    let version = Version::parse(&raw.version).ok_or(UpdateError::ManifestInvalid)?;
    let valid = raw.schema == SCHEMA
        && raw.target == TARGET
        && raw.name == format!("mai-desktop-{version}-linux-x86_64")
        && (1..=MAX_BINARY_BYTES).contains(&raw.size)
        && is_lower_hex(&raw.sha256, 64)
        && raw.key_id.as_deref().is_none_or(|id| is_lower_hex(id, 16));
    if !valid {
        return Err(UpdateError::ManifestInvalid);
    }
    validate_notes(&raw.notes).map_err(UpdateError::NotesInvalid)?;
    Ok(Manifest {
        version,
        name: raw.name,
        size: raw.size,
        sha256: raw.sha256,
        notes: raw.notes,
        key_id: raw.key_id,
    })
}

// ------------------------------------------------------------------ oferta

/// O que o cartão mostra e o que a instalação usa. Tudo vem do manifesto assinado e da tag validada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub version: Version,
    pub notes: String,
    pub size: u64,
    pub sha256: String,
    pub asset_name: String,
    pub asset_url: String,
    /// Página da versão, montada da tag (nunca o `html_url` da resposta da API).
    pub page_url: String,
}

/// Entradas da decisão de buscar: tudo o que o gate confere, mais a versão em uso.
#[derive(Debug, Clone)]
pub struct CheckInputs {
    pub channel_compiled: bool,
    /// `Environment.online` da interface.
    pub environment_online: bool,
    /// Escolha "consultas online" de `privacy.toml`.
    pub privacy_online: bool,
    pub updates: Result<UpdatesConfig, AppError>,
    pub current: Version,
}

impl CheckInputs {
    /// R1: sem tudo isto, nenhum pedido de rede.
    pub fn gate(&self, keys_present: bool) -> Result<(), GateClosed> {
        if !self.channel_compiled {
            return Err(GateClosed::NoChannel);
        }
        if !self.environment_online {
            return Err(GateClosed::Offline);
        }
        if !self.privacy_online {
            return Err(GateClosed::LookupsOff);
        }
        match &self.updates {
            Err(_) => return Err(GateClosed::UpdatesUnreadable),
            Ok(updates) if !updates.check_on_open => return Err(GateClosed::CheckOff),
            Ok(_) => {}
        }
        if !keys_present {
            return Err(GateClosed::NoKeys);
        }
        Ok(())
    }
}

/// Busca de produção: fonte [`UpdateSource::GITHUB`], chaves de `release-key.pub`, canal da compilação.
/// Bloqueia: chamar fora da thread da interface.
pub fn check_for_update(
    environment_online: bool,
    privacy_online: bool,
    updates: Result<UpdatesConfig, AppError>,
    current: Version,
) -> Result<Offer, UpdateError> {
    let inputs = CheckInputs {
        channel_compiled: channel_compiled(),
        environment_online,
        privacy_online,
        updates,
        current,
    };
    run_check(&UpdateSource::GITHUB, &release_keys(), &inputs)
}

/// Mesma busca com fonte e chaves dadas (testes).
#[cfg(feature = "update-test-hooks")]
pub fn check_for_update_with(
    source: &UpdateSource,
    keys: &[ReleaseKey],
    inputs: &CheckInputs,
) -> Result<Offer, UpdateError> {
    run_check(source, keys, inputs)
}

fn run_check(source: &UpdateSource, keys: &[ReleaseKey], inputs: &CheckInputs) -> Result<Offer, UpdateError> {
    inputs.gate(!keys.is_empty()).map_err(UpdateError::GateClosed)?;
    let deadline = Instant::now() + CHECK_DEADLINE;
    let client = ReleaseClient::new(*source, &inputs.current.to_string())?;
    // Um único pedido à API: o resto vem de `…/releases/download/`, montado da tag validada.
    let tag = client.latest(deadline)?;
    let manifest_bytes = client.get_limited(&source.asset_url(&tag, "mai-update.json"), MAX_MANIFEST_BYTES, deadline)?;
    let signature = client.get_limited(&source.asset_url(&tag, "mai-update.json.sig"), SIGNATURE_BYTES, deadline)?;
    // Antes da assinatura, nenhum campo do manifesto é lido.
    verify_manifest(keys, &manifest_bytes, &signature)?;
    let manifest = parse_manifest(&manifest_bytes)?;
    let skipped = inputs.updates.as_ref().ok().and_then(|u| u.skipped.as_deref()).and_then(Version::parse);
    decide_offer(inputs.current, tag, manifest.version, skipped).map_err(UpdateError::Refused)?;
    Ok(Offer {
        version: manifest.version,
        notes: manifest.notes,
        size: manifest.size,
        sha256: manifest.sha256,
        asset_url: source.asset_url(&tag, &manifest.name),
        page_url: source.page_url(&tag),
        asset_name: manifest.name,
    })
}

// ------------------------------------------------------------ instalação

/// Nome do executável que a atualização troca.
pub const EXE_NAME: &str = "mai-desktop";
/// Prazo total do download do binário.
pub const DOWNLOAD_DEADLINE: Duration = Duration::from_secs(10 * 60);
/// Prazo da prova de carga (`--version` do binário novo).
pub const PROBE_DEADLINE: Duration = Duration::from_secs(10);
const PROBE_OUTPUT_LIMIT: u64 = 256;

/// Por que o executável em uso não pode ser trocado pelo próprio programa (SPEC-UPD R5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotInstallable {
    NoChannel,
    NotAbsolute,
    /// `current_exe()` terminado em `" (deleted)"`: o arquivo já foi trocado ou apagado com o programa aberto.
    Deleted,
    WrongName,
    /// Algum componente do caminho tem dono diferente do usuário e do root, escrita de grupo ou de outros, é um
    /// link ou não abre.
    UntrustedChain,
    NotRegular,
}

/// A instalação a trocar: o executável em uso, a pasta dele já conferida (todos os componentes) e o descritor
/// dessa pasta, que é por onde passam o `linkat`, o `renameat` e o `unlinkat`.
#[derive(Debug)]
pub struct InstallTarget {
    exe: PathBuf,
    dir_path: PathBuf,
    name: String,
    dir: OwnedFd,
    identity: FileIdentity,
}

fn same_inode(a: &FileIdentity, b: &FileIdentity) -> bool {
    a.dev == b.dev && a.ino == b.ino
}

fn dir_inode(fd: RawFd) -> Option<(u64, u64)> {
    // O caminho `/proc/self/fd/N` é um link mágico para a própria pasta do descritor.
    let meta = fs::metadata(format!("/proc/self/fd/{fd}")).ok()?;
    Some((meta.dev(), meta.ino()))
}

impl InstallTarget {
    /// `exe` é o `current_exe()` resolvido na abertura. Confere, nesta ordem: canal compilado, caminho absoluto,
    /// `" (deleted)"`, nome `mai-desktop`, a cadeia inteira de pastas e arquivo comum.
    pub fn open(exe: &Path, channel_compiled: bool) -> Result<Self, NotInstallable> {
        if !channel_compiled {
            return Err(NotInstallable::NoChannel);
        }
        if !exe.is_absolute() {
            return Err(NotInstallable::NotAbsolute);
        }
        let name = exe.file_name().and_then(|n| n.to_str()).ok_or(NotInstallable::WrongName)?;
        if name.ends_with(" (deleted)") {
            return Err(NotInstallable::Deleted);
        }
        if name != EXE_NAME {
            return Err(NotInstallable::WrongName);
        }
        let dir_path = exe.parent().ok_or(NotInstallable::UntrustedChain)?;
        let dir = open_trusted_chain(dir_path).map_err(|_| NotInstallable::UntrustedChain)?;
        let identity =
            fstatat_regular_nofollow(dir.as_raw_fd(), name).map_err(|_| NotInstallable::NotRegular)?;
        Ok(Self { exe: exe.to_path_buf(), dir_path: dir_path.to_path_buf(), name: name.to_string(), dir, identity })
    }

    pub fn exe_path(&self) -> &Path {
        &self.exe
    }

    pub fn dir_path(&self) -> &Path {
        &self.dir_path
    }

    /// Confere a cadeia de novo e devolve o descritor novo da mesma pasta (a de `open`, não outra no mesmo nome).
    fn reopen_dir(&self) -> Result<OwnedFd, InstallError> {
        let again = open_trusted_chain(&self.dir_path).map_err(|_| InstallError::NotInstallable)?;
        if dir_inode(again.as_raw_fd()) != dir_inode(self.dir.as_raw_fd()) {
            return Err(InstallError::NotInstallable);
        }
        Ok(again)
    }

    /// R9: apaga só arquivos comuns com o nome exato `.mai-desktop.update-<32 hex>.part`. Devolve quantos.
    pub fn clean_stale_parts(&self) -> usize {
        let fd = self.dir.as_raw_fd();
        let Ok(entries) = list_dir_fd(fd) else { return 0 };
        entries
            .into_iter()
            .filter(|(name, _, regular)| *regular && is_part_name(name))
            .filter_map(|(name, _, _)| {
                let id = fstatat_regular_nofollow(fd, &name).ok()?;
                unlinkat_verified(fd, &name, id.dev, id.ino).ok()
            })
            .count()
    }

    /// R14: o comando do reinício. Confere a cadeia de novo e que o executável ainda existe, e usa o caminho de
    /// `current_exe()` guardado na abertura (nunca `argv[0]`), com **só** o ambiente original dado.
    pub fn restart_command(&self, original_env: &[(OsString, OsString)]) -> Result<Command, InstallError> {
        let dir = self.reopen_dir()?;
        fstatat_regular_nofollow(dir.as_raw_fd(), &self.name).map_err(|_| InstallError::NotInstallable)?;
        let mut command = Command::new(&self.exe);
        command.env_clear();
        command.envs(original_env.iter().map(|(k, v)| (k.clone(), v.clone())));
        Ok(command)
    }
}

/// Instalável no processo de produção: canal compilado e tudo de [`InstallTarget::open`].
pub fn installable(exe: &Path) -> Result<InstallTarget, NotInstallable> {
    InstallTarget::open(exe, channel_compiled())
}

fn is_part_name(name: &str) -> bool {
    name.strip_prefix(".mai-desktop.update-")
        .and_then(|rest| rest.strip_suffix(".part"))
        .is_some_and(|id| is_lower_hex(id, 32))
}

fn anterior_name(version: &Version) -> String {
    format!("{EXE_NAME}.anterior-{version}")
}

/// `mai-desktop.anterior-X.Y.Z`, com `X.Y.Z` estrito. Qualquer outro nome nunca é tocado.
fn is_anterior_name(name: &str) -> bool {
    name.strip_prefix("mai-desktop.anterior-").is_some_and(|rest| Version::parse(rest).is_some())
}

/// Passos da instalação, na ordem em que aconteceram (o teste confere a ordem: sincronizar antes de renomear).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    PartCreated,
    Synced,
    WriteClosed,
    Probed,
    Chmod,
    Linked,
    Renamed,
    DirSynced,
    Retention,
}

/// Ponto da troca em que um gancho de teste roda.
#[cfg(feature = "update-test-hooks")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwapStage {
    BeforeLink,
    BeforeRename,
}

#[cfg(feature = "update-test-hooks")]
pub type PartHook = Box<dyn Fn(&Path) + Send + Sync>;
#[cfg(feature = "update-test-hooks")]
pub type SwapHook = Box<dyn Fn(SwapStage, &Path) + Send + Sync>;

/// Ajustes de teste (R2b): falha injetada e ganchos que simulam outra conta trocando arquivos.
#[cfg(feature = "update-test-hooks")]
#[derive(Default)]
pub struct TestHooks {
    pub fail_before_rename: bool,
    pub after_part_created: Option<PartHook>,
    pub before_swap: Option<SwapHook>,
}

pub struct InstallControl {
    /// "Cancelar" no cartão.
    pub cancel: Arc<AtomicBool>,
    pub download_deadline: Duration,
    pub probe_timeout: Duration,
    #[cfg(feature = "update-test-hooks")]
    pub hooks: TestHooks,
}

impl Default for InstallControl {
    fn default() -> Self {
        Self {
            cancel: Arc::default(),
            download_deadline: DOWNLOAD_DEADLINE,
            probe_timeout: PROBE_DEADLINE,
            #[cfg(feature = "update-test-hooks")]
            hooks: TestHooks::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub version: Version,
    /// Nome do arquivo que guarda a versão anterior, ao lado do executável.
    pub previous: String,
    pub steps: Vec<Step>,
}

/// Apaga o temporário (só se ainda for o mesmo inode) quando a instalação não chega ao `renameat`.
struct PartGuard {
    dir: RawFd,
    name: String,
    identity: FileIdentity,
    armed: bool,
}

impl Drop for PartGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = unlinkat_verified(self.dir, &self.name, self.identity.dev, self.identity.ino);
        }
    }
}

/// Grava, conta e calcula o SHA-256 do que passa.
struct HashingWriter<'a> {
    file: &'a mut fs::File,
    hasher: digest::Context,
}

impl Write for HashingWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.file.write_all(buf)?;
        self.hasher.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

fn io_error(_: impl std::any::Any) -> UpdateError {
    UpdateError::Install(InstallError::Io)
}

fn map_download(error: ReleaseError) -> UpdateError {
    match error {
        ReleaseError::Cancelled => UpdateError::Install(InstallError::Cancelled),
        ReleaseError::TooLarge => UpdateError::Install(InstallError::SizeMismatch),
        other => UpdateError::Release(other),
    }
}

/// Baixa, confere, prova e troca o executável (R6 a R9). Bloqueia: chamar fora da thread da interface.
/// `progress` recebe os bytes já gravados.
pub fn install(
    target: &InstallTarget,
    offer: &Offer,
    current: &Version,
    control: &InstallControl,
    progress: &mut dyn FnMut(u64),
) -> Result<Installed, UpdateError> {
    if !channel_compiled() {
        return Err(UpdateError::Install(InstallError::NotInstallable));
    }
    run_install(&UpdateSource::GITHUB, target, offer, current, control, progress)
}

/// A mesma instalação com a fonte dada (testes).
#[cfg(feature = "update-test-hooks")]
pub fn install_with(
    source: &UpdateSource,
    target: &InstallTarget,
    offer: &Offer,
    current: &Version,
    control: &InstallControl,
    progress: &mut dyn FnMut(u64),
) -> Result<Installed, UpdateError> {
    run_install(source, target, offer, current, control, progress)
}

fn run_install(
    source: &UpdateSource,
    target: &InstallTarget,
    offer: &Offer,
    current: &Version,
    control: &InstallControl,
    progress: &mut dyn FnMut(u64),
) -> Result<Installed, UpdateError> {
    let mut steps = Vec::new();
    let dir = target.dir.as_raw_fd();
    let part = format!(".mai-desktop.update-{}.part", uuid::Uuid::new_v4().simple());

    // 1. O temporário nasce 0600, exclusivo, na pasta conferida.
    let (mut file, part_id) = create_exclusive_tmp_mode(dir, &part, 0o600).map_err(io_error)?;
    let mut guard = PartGuard { dir, name: part.clone(), identity: part_id, armed: true };
    steps.push(Step::PartCreated);
    #[cfg(feature = "update-test-hooks")]
    if let Some(hook) = &control.hooks.after_part_created {
        hook(&target.dir_path.join(&part));
    }

    // 2. Download com limite de tamanho; o SHA-256 sai do que foi gravado.
    let client = ReleaseClient::new(*source, &current.to_string())?;
    let url = source.asset_url(&offer.version, &offer.asset_name);
    let mut writer = HashingWriter { file: &mut file, hasher: digest::Context::new(&digest::SHA256) };
    let deadline = Instant::now() + control.download_deadline;
    let got = client
        .download(&url, offer.size, deadline, &control.cancel, &mut writer, progress)
        .map_err(map_download)?;
    let hash = hex(writer.hasher.finish().as_ref());
    if got != offer.size {
        return Err(UpdateError::Install(InstallError::SizeMismatch));
    }
    if hash != offer.sha256 {
        return Err(UpdateError::Install(InstallError::HashMismatch));
    }

    // 3. Só depois do hash: sincroniza, fecha a escrita e libera para a prova de carga (0700).
    file.sync_all().map_err(io_error)?;
    steps.push(Step::Synced);
    file.set_permissions(fs::Permissions::from_mode(0o700)).map_err(io_error)?;
    drop(file);
    steps.push(Step::WriteClosed);

    // 4. Prova de carga: `--version` do binário novo, pelo caminho da pasta conferida de novo.
    let probe_dir = target.reopen_dir().map_err(UpdateError::Install)?;
    let seen = fstatat_regular_nofollow(probe_dir.as_raw_fd(), &part).map_err(io_error)?;
    if !same_inode(&seen, &part_id) {
        return Err(UpdateError::Install(InstallError::Swap));
    }
    run_probe(&target.dir_path.join(&part), &offer.version, control.probe_timeout).map_err(UpdateError::Install)?;
    steps.push(Step::Probed);

    // 5. 0755, pelo descritor (não pelo nome), depois de conferir o inode.
    let (opened, opened_id) = openat_regular_readonly(dir, &part).map_err(io_error)?;
    if !same_inode(&opened_id, &part_id) {
        return Err(UpdateError::Install(InstallError::Swap));
    }
    opened.set_permissions(fs::Permissions::from_mode(0o755)).map_err(io_error)?;
    drop(opened);
    steps.push(Step::Chmod);

    // 6. Troca atômica: guarda o atual como anterior (link), confere a identidade e substitui.
    let swap = |e: RuntimeError| -> UpdateError {
        let _ = e;
        UpdateError::Install(InstallError::Swap)
    };
    let previous = anterior_name(current);
    #[cfg(feature = "update-test-hooks")]
    if let Some(hook) = &control.hooks.before_swap {
        hook(SwapStage::BeforeLink, &target.dir_path);
    }
    let created = match linkat_noreplace(dir, &target.name, dir, &previous) {
        Ok(()) => true,
        Err(RuntimeError::AlreadyExists) => false,
        Err(e) => return Err(swap(e)),
    };
    let linked = fstatat_regular_nofollow(dir, &previous).map_err(swap)?;
    if !same_inode(&linked, &target.identity) {
        // O anterior aponta para outro arquivo que não o que conferimos: se fomos nós que o criamos, desfaz.
        if created {
            let _ = unlinkat_verified(dir, &previous, linked.dev, linked.ino);
        }
        return Err(UpdateError::Install(InstallError::Swap));
    }
    steps.push(Step::Linked);
    let undo_link = |created: bool| {
        if created {
            let _ = unlinkat_verified(dir, &previous, linked.dev, linked.ino);
        }
    };
    #[cfg(feature = "update-test-hooks")]
    {
        if control.hooks.fail_before_rename {
            undo_link(created);
            return Err(UpdateError::Install(InstallError::Swap));
        }
        if let Some(hook) = &control.hooks.before_swap {
            hook(SwapStage::BeforeRename, &target.dir_path);
        }
    }
    match fstatat_regular_nofollow(dir, &target.name) {
        Ok(now) if same_inode(&now, &target.identity) => {}
        _ => {
            undo_link(created);
            return Err(UpdateError::Install(InstallError::Swap));
        }
    }
    if let Err(e) = renameat_replace(dir, &part, dir, &target.name) {
        undo_link(created);
        return Err(swap(e));
    }
    guard.armed = false;
    steps.push(Step::Renamed);
    if fsync_dir_fd(dir).is_ok() {
        steps.push(Step::DirSynced);
    }

    // 7. Retenção: só o anterior recém-guardado fica; outros `mai-desktop.anterior-X.Y.Z` saem.
    if let Ok(entries) = list_dir_fd(dir) {
        for (name, _, regular) in entries {
            if regular && name != previous && is_anterior_name(&name) {
                if let Ok(id) = fstatat_regular_nofollow(dir, &name) {
                    let _ = unlinkat_verified(dir, &name, id.dev, id.ino);
                }
            }
        }
    }
    steps.push(Step::Retention);
    Ok(Installed { version: offer.version, previous, steps })
}

/// `--version` do binário novo: ambiente quase vazio, sem entrada, saída limitada, prazo e diretório de trabalho
/// novo, vazio e privado (R7). A saída tem de ser exatamente `MAI <versão>\n` com saída 0.
fn run_probe(exe: &Path, expected: &Version, timeout: Duration) -> Result<(), InstallError> {
    let cwd = std::env::temp_dir().join(format!("mai-probe-{}", uuid::Uuid::new_v4().simple()));
    fs::DirBuilder::new().mode(0o700).create(&cwd).map_err(|_| InstallError::Io)?;
    let result = probe_in(exe, expected, timeout, &cwd);
    let _ = fs::remove_dir_all(&cwd);
    result
}

fn probe_in(exe: &Path, expected: &Version, timeout: Duration, cwd: &Path) -> Result<(), InstallError> {
    let spawn = || {
        Command::new(exe)
            .arg("--version")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C")
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
    };
    // ETXTBSY: outra thread do processo pode estar entre o `fork` e o `exec` de um filho que herdou, por um
    // instante, o descritor de escrita que acabamos de fechar. Passa em milissegundos; tenta de novo por 1 s.
    let mut attempts = 0;
    let mut child = loop {
        match spawn() {
            Ok(child) => break child,
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempts < 50 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return Err(InstallError::ProbeFailed),
        }
    };
    let stdout = child.stdout.take().ok_or(InstallError::Io)?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut output = Vec::new();
        let _ = stdout.take(PROBE_OUTPUT_LIMIT + 1).read_to_end(&mut output);
        let _ = sender.send(output);
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(InstallError::ProbeTimeout);
            }
            Err(_) => return Err(InstallError::Io),
        }
    };
    let output = receiver.recv_timeout(Duration::from_secs(2)).map_err(|_| InstallError::ProbeFailed)?;
    if status.success() && output == format!("MAI {expected}\n").as_bytes() {
        Ok(())
    } else {
        Err(InstallError::ProbeFailed)
    }
}
