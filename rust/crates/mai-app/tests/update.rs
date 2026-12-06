//! SPEC-UPD U1: busca de atualizações (R1 a R4, R3b, R10, R11, R12, R15c, R16).
//!
//! Só servidor local (wiremock em loopback) e chaves de teste. As funções `*_with` e a fonte de teste existem só
//! com a feature `update-test-hooks` (R2b), ligada pelas `dev-dependencies` do workspace: sem ela este arquivo não
//! compila nada, e o piso de testes do `verify-project` acusa a ausência.
#![cfg(feature = "update-test-hooks")]

use std::fs;
use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use mai_app::update::{
    check_for_update_with, parse_manifest, parse_release_keys, release_keys, verify_manifest, CheckInputs,
    GateClosed, Offer, ReleaseKey, UpdateError,
};
use mai_app::{AppDirs, AppError, UpdatesConfig};
use mai_core::version::{NotesError, OfferRefusal, Version};
use mai_providers::releases::{Ignored, ReleaseError, UpdateSource};
use ring::signature::{Ed25519KeyPair, KeyPair};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const LATEST: &str = "/repos/Marcux777/MAI/releases/latest";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn fixture(name: &str) -> PathBuf {
    repo_root().join("tests/fixtures/update").join(name)
}

fn pair(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}

fn key_of(pair: &Ed25519KeyPair) -> ReleaseKey {
    ReleaseKey::from_public_bytes(pair.public_key().as_ref().try_into().unwrap())
}

fn v(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn manifest_value(version: &str) -> serde_json::Value {
    serde_json::json!({
        "schema": "mai-update/1",
        "version": version,
        "target": "x86_64-unknown-linux-gnu",
        "name": format!("mai-desktop-{version}-linux-x86_64"),
        "size": 14_052_816u64,
        "sha256": "ab".repeat(32),
        "notes": "Correções e melhorias."
    })
}

fn bytes(value: &serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

fn inputs(current: &str) -> CheckInputs {
    CheckInputs {
        channel_compiled: true,
        environment_online: true,
        privacy_online: true,
        updates: Ok(UpdatesConfig::default()),
        current: v(current),
    }
}

struct Release {
    server: MockServer,
    pair: Ed25519KeyPair,
    /// Base das URLs "armadilha" que a resposta da API e o manifesto trazem.
    evil: String,
}

impl Release {
    async fn new() -> Self {
        Self { server: MockServer::start().await, pair: pair(1), evil: "https://evil.example".into() }
    }

    fn source(&self) -> UpdateSource {
        UpdateSource::loopback_for_tests(&self.server.uri())
    }

    async fn latest(&self, tag: &str, draft: bool, prerelease: bool) {
        Mock::given(method("GET")).and(path(LATEST))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tag_name": tag, "draft": draft, "prerelease": prerelease,
                "html_url": format!("{}/page", self.evil),
                "assets": [{"browser_download_url": format!("{}/mai-desktop", self.evil)}]
            })))
            .mount(&self.server).await;
    }

    async fn files(&self, version: &str, manifest: &[u8], signature: Option<Vec<u8>>) {
        let base = format!("/Marcux777/MAI/releases/download/v{version}");
        Mock::given(method("GET")).and(path(format!("{base}/mai-update.json")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(manifest.to_vec()))
            .mount(&self.server).await;
        let sig = match signature {
            Some(sig) => ResponseTemplate::new(200).set_body_bytes(sig),
            None => ResponseTemplate::new(404),
        };
        Mock::given(method("GET")).and(path(format!("{base}/mai-update.json.sig"))).respond_with(sig)
            .mount(&self.server).await;
    }

    /// Release `tag` com o manifesto assinado por `self.pair`.
    async fn signed(&self, tag_version: &str, manifest: &serde_json::Value) {
        let body = bytes(manifest);
        let sig = self.pair.sign(&body).as_ref().to_vec();
        self.latest(&format!("v{tag_version}"), false, false).await;
        self.files(tag_version, &body, Some(sig)).await;
    }

    async fn requests(&self) -> usize {
        self.server.received_requests().await.unwrap().len()
    }

    async fn run(&self, keys: Vec<ReleaseKey>, inputs: CheckInputs) -> Result<Offer, UpdateError> {
        let source = self.source();
        tokio::task::spawn_blocking(move || check_for_update_with(&source, &keys, &inputs)).await.unwrap()
    }
}

// ---------------------------------------------------------------- R1: gate

async fn gate_case(change: impl FnOnce(&mut CheckInputs), keys: Vec<ReleaseKey>, expected: GateClosed) {
    let release = Release::new().await;
    release.signed("0.2.0", &manifest_value("0.2.0")).await;
    let mut inputs = inputs("0.1.0");
    change(&mut inputs);
    let result = release.run(keys, inputs).await;
    assert_eq!(result, Err(UpdateError::GateClosed(expected)));
    assert_eq!(release.requests().await, 0, "com o gate fechado não pode haver pedido de rede");
}

#[tokio::test]
async fn upd_gate_without_compiled_channel() {
    gate_case(|i| i.channel_compiled = false, vec![key_of(&pair(1))], GateClosed::NoChannel).await;
}

#[tokio::test]
async fn upd_gate_environment_offline() {
    gate_case(|i| i.environment_online = false, vec![key_of(&pair(1))], GateClosed::Offline).await;
}

#[tokio::test]
async fn upd_gate_online_lookups_off() {
    gate_case(|i| i.privacy_online = false, vec![key_of(&pair(1))], GateClosed::LookupsOff).await;
}

#[tokio::test]
async fn upd_gate_check_on_open_off() {
    gate_case(
        |i| i.updates = Ok(UpdatesConfig { check_on_open: false, skipped: None }),
        vec![key_of(&pair(1))],
        GateClosed::CheckOff,
    )
    .await;
}

#[tokio::test]
async fn upd_gate_updates_file_unreadable() {
    gate_case(
        |i| i.updates = Err(AppError::ConfigUnreadable(PathBuf::from("/x/updates.toml"))),
        vec![key_of(&pair(1))],
        GateClosed::UpdatesUnreadable,
    )
    .await;
}

#[tokio::test]
async fn upd_gate_empty_release_keys() {
    gate_case(|_| {}, vec![], GateClosed::NoKeys).await;
}

#[tokio::test]
async fn upd_gate_open_makes_exactly_three_requests_and_one_to_the_api() {
    let release = Release::new().await;
    release.signed("0.2.0", &manifest_value("0.2.0")).await;
    let offer = release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await.unwrap();
    assert_eq!(offer.version, v("0.2.0"));
    let requests = release.server.received_requests().await.unwrap();
    let paths: Vec<&str> = requests.iter().map(|r| r.url.path()).collect();
    assert_eq!(paths.iter().filter(|p| **p == LATEST).count(), 1, "um só pedido à API: {paths:?}");
    assert_eq!(requests.len(), 3, "API, manifesto e assinatura: {paths:?}");
}

// ------------------------------------------------- oferta, R2, R3, R4

#[tokio::test]
async fn upd_new_version_is_offered_with_urls_built_from_the_tag() {
    let release = Release::new().await;
    let mut manifest = manifest_value("0.2.0");
    manifest["notes"] = "Novidades\nSegunda linha".into();
    release.signed("0.2.0", &manifest).await;
    let source = release.source();
    let offer = release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await.unwrap();
    assert_eq!(offer.version, v("0.2.0"));
    assert_eq!(offer.notes, "Novidades\nSegunda linha");
    assert_eq!(offer.size, 14_052_816);
    assert_eq!(offer.sha256, "ab".repeat(32));
    assert_eq!(offer.asset_name, "mai-desktop-0.2.0-linux-x86_64");
    assert_eq!(offer.asset_url, source.asset_url(&v("0.2.0"), "mai-desktop-0.2.0-linux-x86_64"));
    assert_eq!(offer.page_url, source.page_url(&v("0.2.0")));
}

#[tokio::test]
async fn upd_download_urls_built_from_tag_not_json() {
    let mut release = Release::new().await;
    let evil = MockServer::start().await;
    release.evil = evil.uri();
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200)).mount(&evil).await;
    // A resposta da API aponta para o servidor `evil` (assets, html_url e uma URL no manifesto).
    let mut manifest = manifest_value("0.2.0");
    manifest["browser_download_url"] = format!("{}/mai-desktop", evil.uri()).into();
    manifest["html_url"] = format!("{}/pagina", evil.uri()).into();
    release.signed("0.2.0", &manifest).await;
    let offer = release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await.unwrap();
    assert!(!offer.asset_url.contains("evil") && !offer.page_url.contains("evil"));
    assert!(offer.asset_url.starts_with(&release.server.uri()), "{}", offer.asset_url);
    assert_eq!(evil.received_requests().await.unwrap().len(), 0, "nenhuma URL do JSON é seguida");
}

#[tokio::test]
async fn upd_prerelease_and_draft_are_ignored_without_further_requests() {
    for (draft, prerelease, expected) in [(false, true, Ignored::Prerelease), (true, false, Ignored::Draft)] {
        let release = Release::new().await;
        release.latest("v0.3.0", draft, prerelease).await;
        let result = release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await;
        assert_eq!(result, Err(UpdateError::Release(ReleaseError::Ignored(expected))));
        assert_eq!(release.requests().await, 1, "só a API foi consultada");
    }
}

#[tokio::test]
async fn upd_same_version_no_offer() {
    let release = Release::new().await;
    release.signed("0.1.0", &manifest_value("0.1.0")).await;
    let result = release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await;
    assert_eq!(result, Err(UpdateError::Refused(OfferRefusal::NotNewer)));
}

#[tokio::test]
async fn upd_older_signed_version_no_offer() {
    let release = Release::new().await;
    release.signed("0.1.0", &manifest_value("0.1.0")).await;
    let result = release.run(vec![key_of(&pair(1))], inputs("0.3.0")).await;
    assert_eq!(result, Err(UpdateError::Refused(OfferRefusal::NotNewer)));
}

#[tokio::test]
async fn upd_manifest_tag_mismatch_no_offer() {
    // Tag nova, mas servem-se o manifesto (assinado e legítimo) de outra versão: rollback encoberto.
    let release = Release::new().await;
    let body = bytes(&manifest_value("0.1.5"));
    let sig = release.pair.sign(&body).as_ref().to_vec();
    release.latest("v0.9.0", false, false).await;
    release.files("0.9.0", &body, Some(sig)).await;
    let result = release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await;
    assert_eq!(result, Err(UpdateError::Refused(OfferRefusal::TagMismatch)));
}

#[tokio::test]
async fn upd_skipped_version_no_offer() {
    let release = Release::new().await;
    release.signed("0.2.0", &manifest_value("0.2.0")).await;
    let mut skip = inputs("0.1.0");
    skip.updates = Ok(UpdatesConfig { check_on_open: true, skipped: Some("0.2.0".into()) });
    assert_eq!(
        release.run(vec![key_of(&pair(1))], skip).await,
        Err(UpdateError::Refused(OfferRefusal::Skipped))
    );
    let mut other = inputs("0.1.0");
    other.updates = Ok(UpdatesConfig { check_on_open: true, skipped: Some("0.1.9".into()) });
    assert!(release.run(vec![key_of(&pair(1))], other).await.is_ok());
}

#[tokio::test]
async fn upd_bad_signature_no_offer() {
    let release = Release::new().await;
    let body = bytes(&manifest_value("0.2.0"));
    let mut sig = release.pair.sign(&body).as_ref().to_vec();
    sig[10] ^= 1;
    release.latest("v0.2.0", false, false).await;
    release.files("0.2.0", &body, Some(sig)).await;
    assert_eq!(release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await, Err(UpdateError::BadSignature));
}

#[tokio::test]
async fn upd_other_key_no_offer() {
    let release = Release::new().await;
    release.signed("0.2.0", &manifest_value("0.2.0")).await;
    let result = release.run(vec![key_of(&pair(2))], inputs("0.1.0")).await;
    assert_eq!(result, Err(UpdateError::BadSignature));
    // Com a lista certa entre outras, passa (a lista aceita mais de uma chave).
    let both = vec![key_of(&pair(2)), key_of(&pair(1))];
    assert!(release.run(both, inputs("0.1.0")).await.is_ok());
}

#[tokio::test]
async fn upd_missing_sig_no_offer() {
    let release = Release::new().await;
    release.latest("v0.2.0", false, false).await;
    release.files("0.2.0", &bytes(&manifest_value("0.2.0")), None).await;
    let result = release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await;
    assert_eq!(result, Err(UpdateError::Release(ReleaseError::Status(404))));
}

#[tokio::test]
async fn upd_signature_with_wrong_length_no_offer() {
    for len in [0usize, 63, 65, 128] {
        let release = Release::new().await;
        let body = bytes(&manifest_value("0.2.0"));
        let mut sig = release.pair.sign(&body).as_ref().to_vec();
        sig.resize(len, 0);
        release.latest("v0.2.0", false, false).await;
        release.files("0.2.0", &body, Some(sig)).await;
        let result = release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await;
        assert!(
            matches!(result, Err(UpdateError::BadSignature) | Err(UpdateError::Release(ReleaseError::TooLarge))),
            "{len}: {result:?}"
        );
        assert!(result.is_err());
    }
}

#[tokio::test]
async fn upd_invalid_json_no_offer_but_only_after_the_signature() {
    // Assinado e inválido: JSON inválido.
    let release = Release::new().await;
    let garbage = b"{ isso nao e json".to_vec();
    let sig = release.pair.sign(&garbage).as_ref().to_vec();
    release.latest("v0.2.0", false, false).await;
    release.files("0.2.0", &garbage, Some(sig)).await;
    assert_eq!(release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await, Err(UpdateError::ManifestInvalid));

    // Sem assinatura válida, o conteúdo nem é lido: a falha é de assinatura, não de JSON.
    let release = Release::new().await;
    release.latest("v0.2.0", false, false).await;
    release.files("0.2.0", &garbage, Some(vec![0u8; 64])).await;
    assert_eq!(release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await, Err(UpdateError::BadSignature));
}

#[tokio::test]
async fn upd_manifest_fields_are_validated_after_the_signature() {
    type Change = Box<dyn Fn(&mut serde_json::Value)>;
    let mutations: Vec<(&str, Change)> = vec![
        ("schema", Box::new(|m| m["schema"] = "mai-update/2".into())),
        ("alvo", Box::new(|m| m["target"] = "aarch64-unknown-linux-gnu".into())),
        ("nome", Box::new(|m| m["name"] = "mai-desktop-0.2.0-linux-arm64".into())),
        ("nome com caminho", Box::new(|m| m["name"] = "../mai-desktop-0.2.0-linux-x86_64".into())),
        ("tamanho acima do limite", Box::new(|m| m["size"] = (64u64 * 1024 * 1024 + 1).into())),
        ("tamanho zero", Box::new(|m| m["size"] = 0.into())),
        ("tamanho negativo", Box::new(|m| m["size"] = (-5).into())),
        ("sha curto", Box::new(|m| m["sha256"] = "abc".into())),
        ("sha maiúsculo", Box::new(|m| m["sha256"] = "AB".repeat(32).into())),
        ("sha fora de hex", Box::new(|m| m["sha256"] = "zz".repeat(32).into())),
        ("versão com sufixo", Box::new(|m| m["version"] = "0.2.0-beta".into())),
        ("sem notas", Box::new(|m| {
            m.as_object_mut().unwrap().remove("notes");
        })),
        ("campo ausente", Box::new(|m| {
            m.as_object_mut().unwrap().remove("size");
        })),
        ("key_id inválido", Box::new(|m| m["key_id"] = "xyz".into())),
    ];
    for (name, change) in mutations {
        let release = Release::new().await;
        let mut manifest = manifest_value("0.2.0");
        change(&mut manifest);
        let body = bytes(&manifest);
        let sig = release.pair.sign(&body).as_ref().to_vec();
        release.latest("v0.2.0", false, false).await;
        release.files("0.2.0", &body, Some(sig)).await;
        let result = release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await;
        assert_eq!(result, Err(UpdateError::ManifestInvalid), "{name}");
    }
}

#[tokio::test]
async fn upd_notes_with_hidden_formatting_are_refused() {
    for notes in ["a\u{202E}b", "a\u{2066}b", "a\u{200B}b", "a\rb", "a\tb", "a\u{2028}b", &"x".repeat(601), &["l"; 9].join("\n")] {
        let release = Release::new().await;
        let mut manifest = manifest_value("0.2.0");
        manifest["notes"] = notes.into();
        release.signed("0.2.0", &manifest).await;
        let result = release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await;
        assert!(matches!(result, Err(UpdateError::NotesInvalid(_))), "{notes:?}: {result:?}");
    }
    let release = Release::new().await;
    let mut manifest = manifest_value("0.2.0");
    manifest["notes"] = "a\u{202E}b".into();
    release.signed("0.2.0", &manifest).await;
    assert_eq!(
        release.run(vec![key_of(&pair(1))], inputs("0.1.0")).await,
        Err(UpdateError::NotesInvalid(NotesError::ForbiddenChar('\u{202E}')))
    );
}

#[tokio::test]
async fn upd_errors_have_a_sanitized_class_without_urls() {
    let release = Release::new().await;
    release.signed("0.2.0", &manifest_value("0.2.0")).await;
    let error = release.run(vec![key_of(&pair(2))], inputs("0.1.0")).await.unwrap_err();
    let class = error.class();
    assert!(class.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{class}");
    assert!(!class.contains("127.0.0.1"));
    assert!(UpdateError::GateClosed(GateClosed::CheckOff).is_quiet());
    assert!(UpdateError::Refused(OfferRefusal::NotNewer).is_quiet());
    assert!(!UpdateError::BadSignature.is_quiet());
}

// ------------------------------------------- R15c: openssl <-> ring

#[test]
fn upd_openssl_signature_verifies_with_ring() {
    let keys = parse_release_keys(&fs::read_to_string(fixture("test-key.pub")).unwrap()).unwrap();
    assert_eq!(keys.len(), 1);
    let manifest = fs::read(fixture("manifest.json")).unwrap();
    let signature = fs::read(fixture("manifest.json.sig")).unwrap();
    assert_eq!(signature.len(), 64);
    assert_eq!(verify_manifest(&keys, &manifest, &signature), Ok(()));
    // Um byte trocado no manifesto, na assinatura, ou outra chave: falha.
    let mut changed = manifest.clone();
    changed[20] ^= 1;
    assert_eq!(verify_manifest(&keys, &changed, &signature), Err(UpdateError::BadSignature));
    let mut bad_sig = signature.clone();
    bad_sig[0] ^= 1;
    assert_eq!(verify_manifest(&keys, &manifest, &bad_sig), Err(UpdateError::BadSignature));
    assert_eq!(verify_manifest(&[key_of(&pair(9))], &manifest, &signature), Err(UpdateError::BadSignature));
    assert_eq!(verify_manifest(&[], &manifest, &signature), Err(UpdateError::BadSignature));
    // E o manifesto da fixture passa na validação dos campos.
    let parsed = parse_manifest(&manifest).unwrap();
    assert_eq!(parsed.version, v("0.2.0"));
    assert_eq!(parsed.name, "mai-desktop-0.2.0-linux-x86_64");
}

// ---------------------------------------------------------------- R16

#[test]
fn release_keys_parse_from_packaging_file() {
    let file = fs::read_to_string(repo_root().join("packaging/release-key.pub")).unwrap();
    let parsed = parse_release_keys(&file).unwrap();
    assert_eq!(parsed, release_keys(), "a chave embutida é a do arquivo usado pelo `sign`");
    // Sem a chave real (Q1), o arquivo só tem comentários e o atualizador fica desligado.
    for line in file.lines().filter(|l| !l.trim().is_empty()) {
        assert!(line.starts_with('#') || !parsed.is_empty(), "linha estranha: {line}");
    }
}

#[test]
fn release_keys_accept_comments_blanks_and_several_blocks() {
    let pem = fs::read_to_string(fixture("test-key.pub")).unwrap();
    let text = format!("# comentário\n\n{pem}\n# outra\n{pem}");
    assert_eq!(parse_release_keys(&text).unwrap().len(), 2);
    assert_eq!(parse_release_keys("# só comentário\n").unwrap().len(), 0);
    assert_eq!(parse_release_keys("").unwrap().len(), 0);
}

#[test]
fn release_keys_reject_non_ed25519_der() {
    for name in ["x25519", "rsa", "p256", "ed448"] {
        let pem = fs::read_to_string(fixture(&format!("keys/{name}.pub.pem"))).unwrap();
        assert!(parse_release_keys(&pem).is_err(), "{name} não é Ed25519");
        // E uma chave ruim no meio de uma boa derruba a lista inteira (falha fechada).
        let good = fs::read_to_string(fixture("test-key.pub")).unwrap();
        assert!(parse_release_keys(&format!("{good}{pem}")).is_err(), "{name} junto de uma boa");
    }
}

#[test]
fn release_keys_reject_malformed_blocks() {
    let pem = fs::read_to_string(fixture("test-key.pub")).unwrap();
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    for bad in [
        // sem o fim
        format!("-----BEGIN PUBLIC KEY-----\n{body}\n"),
        // base64 truncado (DER curto)
        format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n", &body[..40]),
        // base64 inválido
        "-----BEGIN PUBLIC KEY-----\n!!!!\n-----END PUBLIC KEY-----\n".to_string(),
        // rótulo errado
        format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n"),
        // bytes a mais depois do DER
        format!("-----BEGIN PUBLIC KEY-----\n{body}AAAA\n-----END PUBLIC KEY-----\n"),
        // fim sem começo
        "-----END PUBLIC KEY-----\n".to_string(),
        // lixo fora de comentário
        format!("lixo\n{pem}"),
    ] {
        assert!(parse_release_keys(&bad).is_err(), "{bad:?}");
    }
}

#[test]
fn upd_release_keys_exclude_test_key() {
    let test_keys = parse_release_keys(&fs::read_to_string(fixture("test-key.pub")).unwrap()).unwrap();
    let embedded = release_keys();
    for key in &test_keys {
        assert!(!embedded.contains(key), "a chave de teste não pode estar em packaging/release-key.pub");
    }
}

#[test]
fn release_key_id_is_the_first_8_bytes_of_the_sha256_in_hex() {
    let key = ReleaseKey::from_public_bytes([7u8; 32]);
    let id = key.id();
    assert_eq!(id.len(), 16);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    // sha256 de 32 bytes 0x07, calculado com sha256sum.
    assert_eq!(id, "4bb06f8e4e3a7715");
}

// ---------------------------------------------------------------- R12

fn private_dir() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap().join("config");
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    (tmp, dir)
}

#[test]
fn updates_config_roundtrip() {
    let (_tmp, dir) = private_dir();
    let file = dir.join("updates.toml");
    // Ausente: padrão ligado e sem versão pulada.
    assert_eq!(UpdatesConfig::load(&file), Ok(UpdatesConfig { check_on_open: true, skipped: None }));
    assert_eq!(UpdatesConfig::default(), UpdatesConfig { check_on_open: true, skipped: None });
    let saved = UpdatesConfig { check_on_open: false, skipped: Some("0.2.0".into()) };
    saved.save(&file).unwrap();
    assert_eq!(UpdatesConfig::load(&file), Ok(saved));
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "sem temporário esquecido");
    // Um arquivo vazio vale o padrão.
    fs::write(&file, "").unwrap();
    assert_eq!(UpdatesConfig::load(&file), Ok(UpdatesConfig::default()));
    // O arquivo mora ao lado dos outros, e não em privacy.toml.
    let dirs = AppDirs { home: dir.clone(), config: dir.clone(), data: dir.clone() };
    assert_eq!(dirs.updates_file(), dir.join("updates.toml"));
    assert_ne!(dirs.updates_file(), dirs.privacy_file());
}

#[test]
fn updates_config_unreadable_disables() {
    let (_tmp, dir) = private_dir();
    let file = dir.join("updates.toml");
    for bad in [
        "check_on_open = \"talvez\"",
        "outra = 1",
        "check_on_open = true\nextra = 2",
        "skipped = \"abc\"",
        "skipped = \"0.2.0-beta\"",
        "skipped = 7",
        "não é toml [",
    ] {
        fs::write(&file, bad).unwrap();
        let loaded = UpdatesConfig::load(&file);
        assert_eq!(loaded, Err(AppError::ConfigUnreadable(file.clone())), "{bad}");
        // Ilegível = gate fechado, sem rede.
        let mut closed = inputs("0.1.0");
        closed.updates = loaded;
        assert_eq!(closed.gate(true), Err(GateClosed::UpdatesUnreadable));
    }
    fs::write(&file, vec![b'#'; 8 * 1024]).unwrap();
    assert!(UpdatesConfig::load(&file).is_err(), "arquivo grande demais");
    fs::remove_file(&file).unwrap();
    symlink(dir.join("alvo.toml"), &file).unwrap();
    assert!(UpdatesConfig::load(&file).is_err(), "link");
    // Gravar a escolha da tela substitui o ilegível, sem seguir o link.
    UpdatesConfig { check_on_open: false, skipped: None }.save(&file).unwrap();
    assert!(fs::symlink_metadata(&file).unwrap().is_file());
    assert!(!dir.join("alvo.toml").exists());
    assert_eq!(UpdatesConfig::load(&file), Ok(UpdatesConfig { check_on_open: false, skipped: None }));
}

// ---------------------------------------------------------------- R10

#[test]
fn upd_module_has_no_db_imports() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for relative in ["mai-app/src/update.rs", "mai-providers/src/releases.rs"] {
        let source = fs::read_to_string(crates.join(relative)).unwrap();
        for forbidden in ["mai_db", "rusqlite", "Catalog", "open_catalog", "mai_runtime::catalog"] {
            assert!(!source.contains(forbidden), "{relative} não pode usar {forbidden}");
        }
    }
}
