//! SPEC-UPD R2, R11: rede fixa, redirecionamentos conferidos, limites de tamanho e prazo.
//! Só servidor local (wiremock em loopback). A fonte de teste existe só com a feature
//! `update-test-hooks`, ligada pelas `dev-dependencies` do workspace; sem ela este arquivo não compila nada
//! (o piso de testes do `verify-project` acusa a ausência).
#![cfg(feature = "update-test-hooks")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mai_core::version::Version;
use mai_providers::releases::{Ignored, ReleaseClient, ReleaseError, UpdateSource};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const LATEST: &str = "/repos/Marcux777/MAI/releases/latest";

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(8)
}

/// O cliente bloqueante da `reqwest` não pode ser criado nem solto dentro do laço do tokio: este invólucro o cria e o
/// solta a cada chamada, que os testes fazem sempre dentro de `spawn_blocking`.
#[derive(Clone, Copy)]
struct TestClient(UpdateSource);

impl TestClient {
    fn inner(&self) -> ReleaseClient {
        ReleaseClient::new(self.0, "0.1.0").unwrap()
    }

    fn latest(&self, deadline: Instant) -> Result<Version, ReleaseError> {
        self.inner().latest(deadline)
    }

    fn get_limited(&self, url: &str, max: u64, deadline: Instant) -> Result<Vec<u8>, ReleaseError> {
        self.inner().get_limited(url, max, deadline)
    }

    fn download(
        &self,
        url: &str,
        max: u64,
        deadline: Instant,
        cancel: &AtomicBool,
        out: &mut dyn std::io::Write,
        progress: &mut dyn FnMut(u64),
    ) -> Result<u64, ReleaseError> {
        self.inner().download(url, max, deadline, cancel, out, progress)
    }
}

fn client(server: &MockServer) -> TestClient {
    TestClient(UpdateSource::loopback_for_tests(&server.uri()))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.unwrap()
}

fn release_json(tag: &str, draft: bool, prerelease: bool) -> serde_json::Value {
    serde_json::json!({
        "tag_name": tag, "draft": draft, "prerelease": prerelease,
        "html_url": "https://evil.example/phishing",
        "assets": [{"browser_download_url": "https://evil.example/mai-desktop"}],
        "body": "texto que não deve ser usado"
    })
}

#[tokio::test]
async fn upd_latest_returns_only_the_validated_tag() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path(LATEST))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json("v0.2.0", false, false)))
        .mount(&server).await;
    let client = client(&server);
    let tag = blocking(move || client.latest(soon())).await.unwrap();
    assert_eq!(tag, Version::parse("0.2.0").unwrap());
}

#[tokio::test]
async fn upd_prerelease_ignored() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path(LATEST))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json("v0.3.0", false, true)))
        .mount(&server).await;
    let client = client(&server);
    let result = blocking(move || client.latest(soon())).await;
    assert_eq!(result, Err(ReleaseError::Ignored(Ignored::Prerelease)));
}

#[tokio::test]
async fn upd_draft_ignored() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path(LATEST))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json("v0.3.0", true, false)))
        .mount(&server).await;
    let client = client(&server);
    let result = blocking(move || client.latest(soon())).await;
    assert_eq!(result, Err(ReleaseError::Ignored(Ignored::Draft)));
}

#[tokio::test]
async fn upd_tag_outside_vxyz_ignored() {
    for tag in ["v0.3", "0.3.0", "v0.3.0-beta", "v01.0.0", "latest", ""] {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path(LATEST))
            .respond_with(ResponseTemplate::new(200).set_body_json(release_json(tag, false, false)))
            .mount(&server).await;
        let client = client(&server);
        let result = blocking(move || client.latest(soon())).await;
        assert_eq!(result, Err(ReleaseError::Ignored(Ignored::BadTag)), "{tag:?}");
    }
}

#[tokio::test]
async fn upd_latest_bad_json_or_status_is_a_sanitized_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path(LATEST))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>não é json</html>"))
        .mount(&server).await;
    let c = client(&server);
    assert_eq!(blocking(move || c.latest(soon())).await, Err(ReleaseError::BadResponse));

    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path(LATEST)).respond_with(ResponseTemplate::new(403)).mount(&server).await;
    let c = client(&server);
    assert_eq!(blocking(move || c.latest(soon())).await, Err(ReleaseError::Status(403)));
}

#[tokio::test]
async fn upd_latest_answer_larger_than_1_mib_is_refused() {
    let server = MockServer::start().await;
    let big = format!("{{\"tag_name\":\"v0.2.0\",\"pad\":\"{}\"}}", "x".repeat(1024 * 1024 + 10));
    Mock::given(method("GET")).and(path(LATEST))
        .respond_with(ResponseTemplate::new(200).set_body_string(big))
        .mount(&server).await;
    let c = client(&server);
    assert_eq!(blocking(move || c.latest(soon())).await, Err(ReleaseError::TooLarge));
}

#[tokio::test]
async fn upd_redirect_to_foreign_host_refused() {
    let wanted = MockServer::start().await;
    let foreign = MockServer::start().await;
    Mock::given(method("GET")).and(path("/a"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", format!("{}/segredo", foreign.uri())))
        .mount(&wanted).await;
    Mock::given(method("GET")).and(path("/segredo"))
        .respond_with(ResponseTemplate::new(200).set_body_string("alcançado"))
        .mount(&foreign).await;
    let c = client(&wanted);
    let url = format!("{}/a", wanted.uri());
    let result = blocking(move || c.get_limited(&url, 1024, soon())).await;
    assert_eq!(result, Err(ReleaseError::RedirectRefused));
    assert_eq!(foreign.received_requests().await.unwrap().len(), 0, "o segundo servidor não pode receber nada");
}

#[tokio::test]
async fn upd_redirect_to_http_refused() {
    // Esquema e host conferidos por `check_url`, o mesmo que a política de redirecionamento chama em cada salto.
    let github = UpdateSource::GITHUB;
    for refused in [
        "http://github.com/Marcux777/MAI/releases/download/v0.2.0/mai-update.json",
        "http://api.github.com/repos/Marcux777/MAI/releases/latest",
        "ftp://github.com/x",
        "file:///etc/passwd",
        "http://127.0.0.1/x",
        "https://127.0.0.1/x",
        "https://localhost/x",
        "https://github.com.evil.example/x",
        "https://evilgithub.com/x",
        "https://objects.githubusercontent.com.evil.example/x",
        "https://user@evil.example/x",
        "https://github.com@evil.example/x",
        "https://[::1]/x",
    ] {
        assert!(github.check_url(refused).is_err(), "{refused}");
    }
    for accepted in [
        "https://github.com/Marcux777/MAI/releases/download/v0.2.0/mai-update.json",
        "https://api.github.com/repos/Marcux777/MAI/releases/latest",
        "https://objects.githubusercontent.com/github-production-release-asset/1",
        "https://release-assets.githubusercontent.com/github-production-release-asset/1",
    ] {
        assert!(github.check_url(accepted).is_ok(), "{accepted}");
    }
}

#[tokio::test]
async fn upd_redirect_to_other_origin_over_http_is_refused_even_on_loopback() {
    let wanted = MockServer::start().await;
    let other = MockServer::start().await;
    Mock::given(method("GET")).and(path("/a"))
        .respond_with(ResponseTemplate::new(301).insert_header("location", format!("{}/b", other.uri())))
        .mount(&wanted).await;
    Mock::given(method("GET")).and(path("/b")).respond_with(ResponseTemplate::new(200)).mount(&other).await;
    let c = client(&wanted);
    let url = format!("{}/a", wanted.uri());
    assert_eq!(blocking(move || c.get_limited(&url, 10, soon())).await, Err(ReleaseError::RedirectRefused));
    assert_eq!(other.received_requests().await.unwrap().len(), 0);
}

#[tokio::test]
async fn upd_redirect_inside_the_allowed_origin_is_followed() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/a"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/b"))
        .mount(&server).await;
    Mock::given(method("GET")).and(path("/b")).respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&server).await;
    let c = client(&server);
    let url = format!("{}/a", server.uri());
    assert_eq!(blocking(move || c.get_limited(&url, 10, soon())).await, Ok(b"ok".to_vec()));
}

#[tokio::test]
async fn upd_redirect_hop_limit() {
    // 5 saltos passam; o sexto é recusado.
    for (hops, ok) in [(5usize, true), (6, false)] {
        let server = MockServer::start().await;
        for i in 0..hops {
            Mock::given(method("GET")).and(path(format!("/h/{i}")))
                .respond_with(ResponseTemplate::new(302).insert_header("location", format!("/h/{}", i + 1)))
                .mount(&server).await;
        }
        Mock::given(method("GET")).and(path(format!("/h/{hops}")))
            .respond_with(ResponseTemplate::new(200).set_body_string("fim")).mount(&server).await;
        let c = client(&server);
        let url = format!("{}/h/0", server.uri());
        let result = blocking(move || c.get_limited(&url, 10, soon())).await;
        if ok {
            assert_eq!(result, Ok(b"fim".to_vec()), "{hops} saltos");
        } else {
            assert_eq!(result, Err(ReleaseError::RedirectRefused), "{hops} saltos");
        }
    }
}

#[tokio::test]
async fn upd_initial_url_checked_against_hosts() {
    // Produção: um host de fora nem sai da máquina.
    let github = TestClient(UpdateSource::GITHUB);
    for url in ["https://evil.example/x", "http://github.com/x", "https://github.com.evil.example/x"] {
        let (client, owned) = (github, url.to_string());
        assert_eq!(blocking(move || client.get_limited(&owned, 10, soon())).await, Err(ReleaseError::BadUrl), "{url}");
    }
    // Fonte de teste: outro servidor local (outra porta) também é recusado antes do pedido.
    let wanted = MockServer::start().await;
    let other = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200)).mount(&other).await;
    let c = client(&wanted);
    let url = format!("{}/x", other.uri());
    assert_eq!(blocking(move || c.get_limited(&url, 10, soon())).await, Err(ReleaseError::BadUrl));
    assert_eq!(other.received_requests().await.unwrap().len(), 0);
}

#[test]
fn upd_source_constant_not_from_env() {
    let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/releases.rs")).unwrap();
    for forbidden in ["env::var", "std::env", "env!(", "option_env!"] {
        assert!(!source.contains(forbidden), "releases.rs não pode ler o ambiente: {forbidden}");
    }
    assert!(!UpdateSource::GITHUB.allows_loopback_http());
}

#[test]
fn upd_github_source_urls_come_from_the_validated_version() {
    let version = Version::parse("0.2.0").unwrap();
    let github = UpdateSource::GITHUB;
    assert_eq!(github.latest_url(), "https://api.github.com/repos/Marcux777/MAI/releases/latest");
    assert_eq!(
        github.asset_url(&version, "mai-update.json"),
        "https://github.com/Marcux777/MAI/releases/download/v0.2.0/mai-update.json"
    );
    assert_eq!(github.page_url(&version), "https://github.com/Marcux777/MAI/releases/tag/v0.2.0");
    for url in [github.latest_url(), github.asset_url(&version, "mai-update.json"), github.page_url(&version)] {
        assert!(github.check_url(&url).is_ok(), "{url}");
    }
}

#[tokio::test]
async fn upd_get_limited_stops_at_the_limit() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/big"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'a'; 2000]))
        .mount(&server).await;
    Mock::given(method("GET")).and(path("/exact"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'a'; 100]))
        .mount(&server).await;
    let c = client(&server);
    let (big, exact) = (format!("{}/big", server.uri()), format!("{}/exact", server.uri()));
    let (c2, c3) = (client(&server), client(&server));
    assert_eq!(blocking(move || c.get_limited(&big, 1000, soon())).await, Err(ReleaseError::TooLarge));
    assert_eq!(blocking(move || c2.get_limited(&exact, 100, soon())).await.unwrap().len(), 100);
    let exact = format!("{}/exact", server.uri());
    assert_eq!(blocking(move || c3.get_limited(&exact, 99, soon())).await, Err(ReleaseError::TooLarge));
}

#[tokio::test]
async fn upd_request_headers_minimal() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string("{}")).mount(&server).await;
    let c = client(&server);
    let url = format!("{}/x", server.uri());
    blocking(move || c.get_limited(&url, 10, soon())).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.url.query(), None, "nenhuma consulta na URL");
    let names: Vec<String> = request.headers.iter().map(|(name, _)| name.as_str().to_ascii_lowercase()).collect();
    for name in &names {
        assert!(["host", "user-agent", "accept"].contains(&name.as_str()), "cabeçalho inesperado: {name}");
    }
    assert_eq!(
        request.headers.get("user-agent").unwrap().to_str().unwrap(),
        "MAI/0.1.0 (local-first book manager)"
    );
}

#[tokio::test]
async fn upd_download_streams_to_the_writer_with_progress_and_limit() {
    let server = MockServer::start().await;
    let body: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
    Mock::given(method("GET")).and(path("/bin")).respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
        .mount(&server).await;
    let url = format!("{}/bin", server.uri());

    let (c, u) = (client(&server), url.clone());
    let expected = body.clone();
    blocking(move || {
        let mut out = Vec::new();
        let mut last = 0u64;
        let cancel = AtomicBool::new(false);
        let total = c
            .download(&u, 50_000, soon(), &cancel, &mut out, &mut |done| last = done)
            .unwrap();
        assert_eq!(total, 50_000);
        assert_eq!(last, 50_000);
        assert_eq!(out, expected);
    })
    .await;

    // Mais bytes que o declarado: para e recusa.
    let (c, u) = (client(&server), url.clone());
    blocking(move || {
        let mut out = Vec::new();
        let cancel = AtomicBool::new(false);
        let result = c.download(&u, 49_999, soon(), &cancel, &mut out, &mut |_| {});
        assert_eq!(result, Err(ReleaseError::TooLarge));
        assert!(out.len() <= 49_999 + 1, "não grava além do limite: {}", out.len());
    })
    .await;
}

#[tokio::test]
async fn upd_download_cancel_stops_before_the_end() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/bin"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 4 * 1024 * 1024])).mount(&server).await;
    let c = client(&server);
    let url = format!("{}/bin", server.uri());
    blocking(move || {
        let cancel = AtomicBool::new(false);
        let mut out = Vec::new();
        let result = c.download(&url, 8 * 1024 * 1024, soon(), &cancel, &mut out, &mut |done| {
            if done > 0 {
                cancel.store(true, Ordering::SeqCst);
            }
        });
        assert_eq!(result, Err(ReleaseError::Cancelled));
        assert!(out.len() < 4 * 1024 * 1024);
    })
    .await;
}

#[tokio::test]
async fn upd_deadline_turns_a_slow_server_into_a_timeout() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/slow"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(3)).set_body_string("tarde"))
        .mount(&server).await;
    let c = client(&server);
    let url = format!("{}/slow", server.uri());
    let started = Instant::now();
    let result = blocking(move || c.get_limited(&url, 100, Instant::now() + Duration::from_millis(400))).await;
    assert_eq!(result, Err(ReleaseError::Timeout));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn upd_error_classes_never_carry_urls() {
    let server = MockServer::start().await;
    let url = format!("{}/qualquer?segredo=1", server.uri());
    let c = client(&server);
    drop(server);
    let error = blocking(move || c.get_limited(&url, 10, soon())).await.unwrap_err();
    let text = format!("{error:?} {}", error.class());
    assert!(!text.contains("127.0.0.1") && !text.contains("segredo"), "{text}");
}
