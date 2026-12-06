//! Download de capas (SPEC-P3, P1.4): só HTTPS, só hosts da lista fechada, no máximo 2 MiB e 10 s.
//!
//! O primeiro endereço (o que vem da resposta de um provedor) e cada salto de redirecionamento passam pela mesma
//! checagem de `releases.rs`: HTTPS, porta 443, host da lista e sem usuário nem senha. Um `http://` de um host da
//! lista é trocado por `https://` antes de qualquer pedido. A decodificação da imagem não é feita aqui: a conferência
//! de dimensões fica em `mai-app`, e a imagem só chega à tela depois dela.

use std::io::Read;
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use reqwest::Url;

use crate::releases::check_https_url;

pub const MAX_COVER_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024;
pub const COVER_DEADLINE: Duration = Duration::from_secs(10);
const MAX_REDIRECTS: usize = 5;

/// Hosts exatos e domínios (o próprio e seus subdomínios) de onde uma capa pode vir.
const HOSTS: &[&str] = &["covers.openlibrary.org", "books.google.com", "books.googleusercontent.com"];
const DOMAINS: &[&str] = &["archive.org"];

/// Erro sanitizado: nenhuma variante carrega URL ou texto de terceiros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverError {
    /// Endereço fora da regra (esquema, host, porta ou credencial).
    BadUrl,
    RedirectRefused,
    Network,
    Timeout,
    Status(u16),
    TooLarge,
    /// O conteúdo não começa como PNG nem JPEG.
    NotAnImage,
}

impl CoverError {
    pub fn class(&self) -> &'static str {
        match self {
            Self::BadUrl => "bad_url",
            Self::RedirectRefused => "redirect_refused",
            Self::Network => "network",
            Self::Timeout => "timeout",
            Self::Status(_) => "http_status",
            Self::TooLarge => "too_large",
            Self::NotAnImage => "not_an_image",
        }
    }
}

/// De onde as capas podem vir. Em produção, só [`CoverSource::PRODUCTION`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverSource {
    /// Só os testes: uma origem HTTP em loopback (host e porta exatos) no lugar da lista.
    loopback: Option<&'static str>,
}

impl CoverSource {
    pub const PRODUCTION: CoverSource = CoverSource { loopback: None };

    #[cfg(test)]
    fn loopback_for_tests(origin: &str) -> CoverSource {
        let origin: &'static str = Box::leak(origin.trim_end_matches('/').to_string().into_boxed_str());
        CoverSource { loopback: Some(origin) }
    }

    /// `http://` de um host aceito vira `https://`; o resto passa como veio (e é conferido em seguida).
    fn normalize(&self, url: &str) -> String {
        if self.loopback.is_none() {
            if let Ok(mut parsed) = Url::parse(url) {
                if parsed.scheme() == "http" && parsed.host_str().is_some_and(host_allowed) && parsed.port().is_none() {
                    let _ = parsed.set_scheme("https");
                    return parsed.to_string();
                }
            }
        }
        url.to_owned()
    }

    /// A conferência de cada endereço: o primeiro e cada salto.
    pub fn check_url(&self, url: &str) -> Result<(), CoverError> {
        if let Some(origin) = self.loopback {
            let (url, origin) = (Url::parse(url).map_err(|_| CoverError::BadUrl)?, Url::parse(origin).map_err(|_| CoverError::BadUrl)?);
            let same = url.scheme() == origin.scheme()
                && url.host_str() == origin.host_str()
                && url.port_or_known_default() == origin.port_or_known_default()
                && url.username().is_empty();
            return if same { Ok(()) } else { Err(CoverError::BadUrl) };
        }
        check_https_url(url, host_allowed).map(|_| ()).map_err(|_| CoverError::BadUrl)
    }
}

fn host_allowed(host: &str) -> bool {
    HOSTS.contains(&host)
        || DOMAINS.iter().any(|domain| host == *domain || host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.')))
}

/// Baixa uma capa de `url` (de um provedor). Bloqueia: chamar fora da thread da interface.
pub fn fetch_cover(source: &CoverSource, url: &str) -> Result<Vec<u8>, CoverError> {
    let url = source.normalize(url);
    source.check_url(&url)?;
    let deadline = Instant::now() + COVER_DEADLINE;
    let policy_source = *source;
    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() > MAX_REDIRECTS || policy_source.check_url(attempt.url().as_str()).is_err() {
            attempt.error("redirect refused")
        } else {
            attempt.follow()
        }
    });
    let client = Client::builder()
        .https_only(source.loopback.is_none())
        .redirect(policy)
        .referer(false)
        .user_agent(format!("MAI/{} (local-first book manager)", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| CoverError::Network)?;
    let response = client.get(&url).timeout(deadline.saturating_duration_since(Instant::now())).send().map_err(|e| {
        if e.is_redirect() {
            CoverError::RedirectRefused
        } else if e.is_timeout() {
            CoverError::Timeout
        } else {
            CoverError::Network
        }
    })?;
    if !response.status().is_success() {
        return Err(CoverError::Status(response.status().as_u16()));
    }
    if response.content_length().is_some_and(|len| len > MAX_COVER_DOWNLOAD_BYTES) {
        return Err(CoverError::TooLarge);
    }
    let mut body = Vec::new();
    response.take(MAX_COVER_DOWNLOAD_BYTES + 1).read_to_end(&mut body).map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut { CoverError::Timeout } else { CoverError::Network }
    })?;
    if body.len() as u64 > MAX_COVER_DOWNLOAD_BYTES {
        return Err(CoverError::TooLarge);
    }
    if !(body.starts_with(b"\x89PNG\r\n\x1a\n") || body.starts_with(&[0xFF, 0xD8, 0xFF])) {
        return Err(CoverError::NotAnImage);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn png() -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.extend_from_slice(&[0, 0, 0, 13]);
        bytes.extend_from_slice(b"IHDR");
        bytes
    }

    /// T3: a lista de hosts, o `http`, o limite de tamanho e o conteúdo que não é imagem. Sem rede real: só um
    /// servidor local, e a lista de produção é conferida sem nenhum pedido.
    #[tokio::test]
    async fn cover_download_refuses_foreign_hosts_http_oversize_and_non_images() {
        // Lista de produção: nenhum pedido sai para um host fora dela, nem para loopback, nem com credencial ou porta.
        let production = CoverSource::PRODUCTION;
        for bad in [
            "https://evil.example/c.jpg",
            "https://notarchive.org/c.jpg",
            "https://archive.org.evil.example/c.jpg",
            "http://127.0.0.1:1/c.jpg",
            "https://covers.openlibrary.org:8443/c.jpg",
            "https://user:pass@covers.openlibrary.org/c.jpg",
            "ftp://books.google.com/c.jpg",
        ] {
            let url = production.normalize(bad);
            assert_eq!(production.check_url(&url), Err(CoverError::BadUrl), "{bad}");
        }
        for good in [
            "https://covers.openlibrary.org/b/isbn/1-L.jpg",
            "https://archive.org/download/x.jpg",
            "https://ia800000.us.archive.org/1/x.jpg",
            "https://books.google.com/books/content?id=1",
            "https://books.googleusercontent.com/x",
        ] {
            assert_eq!(production.check_url(good), Ok(()), "{good}");
        }
        // O `http://` do Google vira `https://` antes do pedido; um host fora da lista continua recusado.
        assert_eq!(production.normalize("http://books.google.com/books/content?id=1"), "https://books.google.com/books/content?id=1");
        assert_eq!(production.check_url(&production.normalize("http://evil.example/x")), Err(CoverError::BadUrl));

        let server = MockServer::start().await;
        let origin = server.uri();
        Mock::given(method("GET")).and(path("/ok")).respond_with(ResponseTemplate::new(200).set_body_bytes(png())).mount(&server).await;
        Mock::given(method("GET")).and(path("/big")).respond_with(
            ResponseTemplate::new(200).set_body_bytes([png(), vec![0u8; MAX_COVER_DOWNLOAD_BYTES as usize]].concat()),
        ).mount(&server).await;
        Mock::given(method("GET")).and(path("/text")).respond_with(ResponseTemplate::new(200).set_body_string("<html>não sou imagem</html>")).mount(&server).await;
        Mock::given(method("GET")).and(path("/gif")).respond_with(ResponseTemplate::new(200).set_body_bytes(b"GIF89a....".to_vec())).mount(&server).await;
        Mock::given(method("GET")).and(path("/away")).respond_with(
            ResponseTemplate::new(302).insert_header("location", "https://evil.example/c.png"),
        ).mount(&server).await;
        Mock::given(method("GET")).and(path("/to-http")).respond_with(
            ResponseTemplate::new(302).insert_header("location", "http://169.254.169.254/c.png"),
        ).mount(&server).await;
        Mock::given(method("GET")).and(path("/inside")).respond_with(
            ResponseTemplate::new(302).insert_header("location", format!("{origin}/ok")),
        ).mount(&server).await;
        Mock::given(method("GET")).and(path("/gone")).respond_with(ResponseTemplate::new(404)).mount(&server).await;

        let source = CoverSource::loopback_for_tests(&origin);
        let get = |path: &'static str| {
            let url = format!("{origin}{path}");
            tokio::task::spawn_blocking(move || fetch_cover(&source, &url))
        };
        assert_eq!(get("/ok").await.unwrap().unwrap(), png());
        assert_eq!(get("/inside").await.unwrap().unwrap(), png(), "salto dentro da origem é seguido");
        assert_eq!(get("/big").await.unwrap(), Err(CoverError::TooLarge));
        assert_eq!(get("/text").await.unwrap(), Err(CoverError::NotAnImage));
        assert_eq!(get("/gif").await.unwrap(), Err(CoverError::NotAnImage));
        assert_eq!(get("/away").await.unwrap(), Err(CoverError::RedirectRefused));
        assert_eq!(get("/to-http").await.unwrap(), Err(CoverError::RedirectRefused));
        assert_eq!(get("/gone").await.unwrap(), Err(CoverError::Status(404)));
        // O primeiro endereço de outro host nunca chega à rede: o servidor só viu os pedidos acima.
        let before = server.received_requests().await.unwrap().len();
        let other = tokio::task::spawn_blocking(move || fetch_cover(&source, "http://127.0.0.1:9/never")).await.unwrap();
        assert_eq!(other, Err(CoverError::BadUrl));
        assert_eq!(server.received_requests().await.unwrap().len(), before);
    }
}
