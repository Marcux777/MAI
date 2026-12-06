//! Busca de atualizações ao abrir (SPEC-UPD): gate, manifesto assinado e oferta.
//!
//! Só rede e arquivos de configuração: este módulo não abre, copia nem migra nenhum banco (R10). O manifesto é
//! lido só depois de a assinatura Ed25519 valer para alguma chave de [`release_keys`] (R3).

use std::time::{Duration, Instant};

use mai_core::version::{decide_offer, validate_notes, NotesError, OfferRefusal, Version};
use mai_providers::releases::{ReleaseClient, ReleaseError, UpdateSource};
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
