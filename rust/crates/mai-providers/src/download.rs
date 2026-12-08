//! Download do PDF aberto de um artigo (SPEC-DB DB-5). É o único cliente da MAI que fala com um host fora
//! de uma lista fechada; por isso:
//! - só `https` na porta 443, host em forma de nome (sem IP literal nem `localhost`);
//! - o resolvedor recusa o nome inteiro se algum endereço não for público (`crate::net`), e o conector
//!   só conecta aos endereços que ele devolve; nenhum proxy;
//! - redirecionamento para outro host para o download e volta como [`DownloadError::Redirect`], para a
//!   pessoa confirmar o host novo;
//! - 60 s no total, até 50 MB gravados enquanto chegam, sem descompressão, e o corpo tem de começar
//!   com `%PDF-`;
//! - sem cookies, sem `Referer`, User-Agent sem versão; erros com o host, nunca com a URL.
//!
//! Só `mai-app` monta este cliente; os plugins não o recebem (teste em `lib.rs`).

use std::fmt;
use std::io::{Read, Write};
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::net::public_ip;
use mai_core::plugin::valid_host;
use reqwest::blocking::Client;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ACCEPT, ACCEPT_ENCODING, LOCATION};
use reqwest::redirect::Policy;
use reqwest::Url;

pub const MAX_PDF_BYTES: u64 = 50 * 1024 * 1024;
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: usize = 5;
const PDF_MAGIC: &[u8] = b"%PDF-";

/// Falha do download: só o tipo e o host (o `Debug` também omite o endereço do salto).
#[derive(Clone, PartialEq, Eq)]
pub enum DownloadError {
    /// URL fora da forma aceita (esquema, porta, credencial ou host).
    BadUrl,
    /// O nome resolve para um endereço que não é público.
    PrivateAddress(String),
    /// O host mandou para outro host: a pessoa precisa confirmar `to` antes de seguir para `url`.
    Redirect { from: String, to: String, url: String },
    TooManyRedirects(String),
    Offline,
    Timeout(String),
    Network(String),
    Status(u16, String),
    TooLarge(String),
    NotPdf(String),
    /// Erro ao gravar o arquivo local.
    Write,
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadUrl => write!(f, "endereço do PDF recusado"),
            Self::PrivateAddress(host) => write!(f, "{host} aponta para um endereço da rede local; o download foi recusado"),
            Self::Redirect { from, to, .. } => write!(f, "{from} mandou para {to}"),
            Self::TooManyRedirects(host) => write!(f, "{host} redirecionou vezes demais"),
            Self::Offline => write!(f, "a MAI está offline"),
            Self::Timeout(host) => write!(f, "{host} demorou demais"),
            Self::Network(host) => write!(f, "falha de rede ao falar com {host}"),
            Self::Status(code, host) => write!(f, "{host} respondeu {code}"),
            Self::TooLarge(host) => write!(f, "o arquivo de {host} passa de {} MB", MAX_PDF_BYTES / (1024 * 1024)),
            Self::NotPdf(host) => write!(f, "{host} entregou uma página, não um PDF"),
            Self::Write => write!(f, "não foi possível gravar o arquivo"),
        }
    }
}

impl fmt::Debug for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadUrl => f.write_str("BadUrl"),
            Self::PrivateAddress(host) => f.debug_tuple("PrivateAddress").field(host).finish(),
            Self::Redirect { from, to, .. } => f.debug_struct("Redirect").field("from", from).field("to", to).finish_non_exhaustive(),
            Self::TooManyRedirects(host) => f.debug_tuple("TooManyRedirects").field(host).finish(),
            Self::Offline => f.write_str("Offline"),
            Self::Timeout(host) => f.debug_tuple("Timeout").field(host).finish(),
            Self::Network(host) => f.debug_tuple("Network").field(host).finish(),
            Self::Status(code, host) => f.debug_tuple("Status").field(code).field(host).finish(),
            Self::TooLarge(host) => f.debug_tuple("TooLarge").field(host).finish(),
            Self::NotPdf(host) => f.debug_tuple("NotPdf").field(host).finish(),
            Self::Write => f.write_str("Write"),
        }
    }
}

impl std::error::Error for DownloadError {}

/// O host de uma URL aceita para download (DB-5 a, b), já em minúsculas.
pub fn download_host(url: &str) -> Result<String, DownloadError> {
    let url = Url::parse(url).map_err(|_| DownloadError::BadUrl)?;
    check_url(&url, false)
}

fn check_url(url: &Url, test_origin: bool) -> Result<String, DownloadError> {
    if !url.username().is_empty() || url.password().is_some() {
        return Err(DownloadError::BadUrl);
    }
    let host = url.host_str().ok_or(DownloadError::BadUrl)?.to_ascii_lowercase();
    if test_origin {
        return (url.scheme() == "http" && matches!(host.as_str(), "127.0.0.1" | "localhost"))
            .then_some(host)
            .ok_or(DownloadError::BadUrl);
    }
    let port_ok = url.port().is_none() || url.port() == Some(443);
    if url.scheme() == "https" && port_ok && valid_host(&host) {
        Ok(host)
    } else {
        Err(DownloadError::BadUrl)
    }
}

/// O salto de `from` para `to` segue sem nova confirmação?
fn same_site(from: &str, to: &str) -> bool {
    from == to || (from == "arxiv.org" && to == "export.arxiv.org")
}

/// DB-5d: todos os endereços públicos, ou nenhum.
pub fn only_public(addrs: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, ()> {
    if addrs.is_empty() || addrs.iter().any(|a| !public_ip(a.ip())) {
        Err(())
    } else {
        Ok(addrs)
    }
}

#[derive(Debug)]
struct PrivateAddress;

impl fmt::Display for PrivateAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("private address")
    }
}

impl std::error::Error for PrivateAddress {}

/// O resolvedor do cliente: resolve pelo sistema e recusa o nome se algum endereço não for público.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let found: Vec<SocketAddr> = (host.as_str(), 443).to_socket_addrs()?.collect();
            let addrs = only_public(found).map_err(|_| PrivateAddress)?;
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// O cliente do download aberto.
#[derive(Clone)]
pub struct OpenDownload {
    online: Arc<AtomicBool>,
    #[cfg(test)]
    test_origin: bool,
}

impl OpenDownload {
    pub fn new(online: Arc<AtomicBool>) -> Self {
        Self {
            online,
            #[cfg(test)]
            test_origin: false,
        }
    }

    #[cfg(test)]
    fn for_test(online: Arc<AtomicBool>) -> Self {
        Self { online, test_origin: true }
    }

    fn test_origin(&self) -> bool {
        #[cfg(test)]
        if self.test_origin {
            return true;
        }
        false
    }

    fn online(&self) -> bool {
        self.online.load(Ordering::SeqCst)
    }

    /// Baixa `url` para `sink`. Devolve o número de bytes gravados. Roda numa thread própria: o cliente
    /// bloqueante não pode rodar dentro de um runtime Tokio.
    pub fn fetch(&self, url: &str, sink: &mut (dyn Write + Send)) -> Result<u64, DownloadError> {
        std::thread::scope(|scope| scope.spawn(|| self.fetch_here(url, sink)).join().unwrap_or(Err(DownloadError::Write)))
    }

    fn client(&self, start_host: String) -> Result<Client, DownloadError> {
        let test_origin = self.test_origin();
        let policy = Policy::custom(move |attempt| {
            let hop_host = check_url(attempt.url(), test_origin);
            // `previous` traz o pedido inicial e os saltos já feitos: `>` permite exatamente MAX_REDIRECTS saltos.
            if attempt.previous().len() > MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else {
                match hop_host {
                    Ok(host) if same_site(&start_host, &host) => attempt.follow(),
                    // Outro host (ou URL inválida): a resposta 3xx volta e o chamador decide.
                    _ => attempt.stop(),
                }
            }
        });
        let mut builder = Client::builder()
            .timeout(DOWNLOAD_TIMEOUT)
            .redirect(policy)
            .referer(false)
            .no_proxy()
            .user_agent("MAI");
        if !test_origin {
            builder = builder.https_only(true).dns_resolver(Arc::new(PublicOnly));
        }
        builder.build().map_err(|_| DownloadError::Network(String::new()))
    }

    fn fetch_here(&self, url: &str, sink: &mut (dyn Write + Send)) -> Result<u64, DownloadError> {
        let parsed = Url::parse(url).map_err(|_| DownloadError::BadUrl)?;
        let host = check_url(&parsed, self.test_origin())?;
        if !self.online() {
            return Err(DownloadError::Offline);
        }
        let started = Instant::now();
        let client = self.client(host.clone())?;
        let response = client
            .get(parsed)
            .header(ACCEPT, "application/pdf")
            .header(ACCEPT_ENCODING, "identity")
            .send()
            .map_err(|e| classify(&e, &host))?;
        let final_host = check_url(response.url(), self.test_origin()).unwrap_or_else(|_| host.clone());
        let status = response.status();
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            let location = response.headers().get(LOCATION).and_then(|v| v.to_str().ok()).ok_or(DownloadError::Status(status.as_u16(), final_host.clone()))?;
            let next = response.url().join(location).map_err(|_| DownloadError::BadUrl)?;
            let to = check_url(&next, self.test_origin())?;
            return Err(DownloadError::Redirect { from: final_host, to, url: next.to_string() });
        }
        if !status.is_success() {
            return Err(DownloadError::Status(status.as_u16(), final_host));
        }
        if response.content_length().is_some_and(|len| len > MAX_PDF_BYTES) {
            return Err(DownloadError::TooLarge(final_host));
        }
        self.copy_body(response, sink, &final_host, started)
    }

    fn copy_body(
        &self,
        mut body: impl Read,
        sink: &mut (dyn Write + Send),
        host: &str,
        started: Instant,
    ) -> Result<u64, DownloadError> {
        let mut buffer = vec![0u8; 64 * 1024];
        let mut head = Vec::with_capacity(PDF_MAGIC.len());
        let mut total = 0u64;
        loop {
            if !self.online() {
                return Err(DownloadError::Offline);
            }
            if started.elapsed() > DOWNLOAD_TIMEOUT {
                return Err(DownloadError::Timeout(host.to_string()));
            }
            let read = body.read(&mut buffer).map_err(|e| {
                if e.kind() == std::io::ErrorKind::TimedOut { DownloadError::Timeout(host.to_string()) } else { DownloadError::Network(host.to_string()) }
            })?;
            if read == 0 {
                break;
            }
            total += read as u64;
            if total > MAX_PDF_BYTES {
                return Err(DownloadError::TooLarge(host.to_string()));
            }
            if head.len() < PDF_MAGIC.len() {
                let want = PDF_MAGIC.len() - head.len();
                head.extend_from_slice(&buffer[..read.min(want)]);
                if !PDF_MAGIC.starts_with(&head) {
                    return Err(DownloadError::NotPdf(host.to_string()));
                }
            }
            sink.write_all(&buffer[..read]).map_err(|_| DownloadError::Write)?;
        }
        if head != PDF_MAGIC {
            return Err(DownloadError::NotPdf(host.to_string()));
        }
        Ok(total)
    }
}

fn classify(error: &reqwest::Error, host: &str) -> DownloadError {
    let mut source: Option<&dyn std::error::Error> = Some(error);
    while let Some(e) = source {
        if e.is::<PrivateAddress>() {
            return DownloadError::PrivateAddress(host.to_string());
        }
        source = e.source();
    }
    if error.is_redirect() {
        DownloadError::TooManyRedirects(host.to_string())
    } else if error.is_timeout() {
        DownloadError::Timeout(host.to_string())
    } else {
        DownloadError::Network(host.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn addr(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn db5ab_only_https_443_named_hosts() {
        for ok in ["https://arxiv.org/pdf/1706.03762", "https://www.Example.org:443/a.pdf"] {
            assert!(download_host(ok).is_ok(), "{ok}");
        }
        assert_eq!(download_host("https://www.Example.org/a.pdf").unwrap(), "www.example.org");
        for bad in [
            "http://arxiv.org/pdf/1", "https://arxiv.org:8443/x", "https://u:p@arxiv.org/x", "https://127.0.0.1/x",
            "https://[::1]/x", "https://localhost/x", "https://printer.local/x", "ftp://arxiv.org/x", "file:///etc/passwd", "nada",
        ] {
            assert_eq!(download_host(bad), Err(DownloadError::BadUrl), "{bad}");
        }
    }

    #[test]
    fn db5c_same_site_rules() {
        assert!(same_site("a.org", "a.org"));
        assert!(same_site("arxiv.org", "export.arxiv.org"));
        assert!(!same_site("arxiv.org", "evil.org"));
        assert!(!same_site("export.arxiv.org", "evil.org"));
        assert!(!same_site("a.org", "b.a.org"));
    }

    #[test]
    fn db5d_resolver_refuses_any_private_answer() {
        assert!(only_public(vec![addr("1.1.1.1:443"), addr("8.8.8.8:443")]).is_ok());
        assert!(only_public(vec![addr("1.1.1.1:443"), addr("127.0.0.1:443")]).is_err(), "primeira pública, segunda loopback");
        assert!(only_public(vec![addr("[::ffff:169.254.169.254]:443")]).is_err());
        assert!(only_public(vec![]).is_err());
    }

    #[test]
    fn db5d_real_resolver_refuses_localhost_names() {
        // `localhost` resolve para loopback em qualquer máquina: o resolvedor tem de recusá-lo.
        let resolving = PublicOnly.resolve("localhost".parse::<Name>().ok().unwrap());
        let result = futures_lite_block_on(resolving);
        assert!(result.is_err());
    }

    fn futures_lite_block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(future)
    }

    fn pdf_body(size: usize) -> Vec<u8> {
        let mut body = b"%PDF-1.7\n".to_vec();
        body.resize(size, b'x');
        body
    }

    async fn run(url: String, online: bool) -> (Result<u64, DownloadError>, Vec<u8>) {
        tokio::task::spawn_blocking(move || {
            let client = OpenDownload::for_test(Arc::new(AtomicBool::new(online)));
            let mut out = Vec::new();
            let result = client.fetch(&url, &mut out);
            (result, out)
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn db5_downloads_a_pdf_and_follows_same_host_redirects() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/a")).respond_with(ResponseTemplate::new(302).insert_header("location", "/b.pdf")).mount(&server).await;
        Mock::given(method("GET")).and(path("/b.pdf")).respond_with(ResponseTemplate::new(200).set_body_bytes(pdf_body(1000))).mount(&server).await;
        let (result, out) = run(format!("{}/a", server.uri()), true).await;
        assert_eq!(result, Ok(1000));
        assert!(out.starts_with(b"%PDF-"));
    }

    #[tokio::test]
    async fn db5c_other_host_redirect_stops_for_confirmation() {
        let server = MockServer::start().await;
        let other = server.uri().replace("127.0.0.1", "localhost");
        Mock::given(method("GET")).and(path("/a")).respond_with(ResponseTemplate::new(302).insert_header("location", format!("{other}/c.pdf"))).mount(&server).await;
        let (result, out) = run(format!("{}/a", server.uri()), true).await;
        match result {
            Err(DownloadError::Redirect { from, to, url }) => {
                assert_eq!((from.as_str(), to.as_str()), ("127.0.0.1", "localhost"));
                assert!(url.ends_with("/c.pdf"));
            }
            other => panic!("{other:?}"),
        }
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn db5f_html_is_refused_and_nothing_past_the_magic_is_written() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string("<html>login</html>")).mount(&server).await;
        let (result, out) = run(format!("{}/x", server.uri()), true).await;
        assert_eq!(result, Err(DownloadError::NotPdf("127.0.0.1".into())));
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn db5e_size_limits() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/declared")).respond_with(
            ResponseTemplate::new(200).insert_header("content-length", (MAX_PDF_BYTES + 1).to_string()).set_body_bytes(pdf_body(10)),
        )
        .mount(&server)
        .await;
        Mock::given(method("GET")).and(path("/big")).respond_with(ResponseTemplate::new(200).set_body_bytes(pdf_body(MAX_PDF_BYTES as usize + 10))).mount(&server).await;
        let (declared, _) = run(format!("{}/declared", server.uri()), true).await;
        assert!(matches!(declared, Err(DownloadError::TooLarge(_)) | Err(DownloadError::Network(_))), "{declared:?}");
        let (big, out) = run(format!("{}/big", server.uri()), true).await;
        assert_eq!(big, Err(DownloadError::TooLarge("127.0.0.1".into())));
        assert!(out.len() as u64 <= MAX_PDF_BYTES);
    }

    #[tokio::test]
    async fn db5c_at_most_five_same_host_hops() {
        let server = MockServer::start().await;
        for i in 0..6 {
            Mock::given(method("GET"))
                .and(path(format!("/r{i}")))
                .respond_with(ResponseTemplate::new(302).insert_header("location", format!("/r{}", i + 1)))
                .mount(&server)
                .await;
        }
        Mock::given(method("GET")).and(path("/r6")).respond_with(ResponseTemplate::new(200).set_body_bytes(pdf_body(100))).mount(&server).await;
        // r1 → r6: cinco saltos, aceito. r0 → r6: seis, recusado.
        assert_eq!(run(format!("{}/r1", server.uri()), true).await.0, Ok(100));
        assert_eq!(run(format!("{}/r0", server.uri()), true).await.0, Err(DownloadError::TooManyRedirects("127.0.0.1".into())));
    }

    /// Um corpo que desliga o modo online depois do primeiro pedaço.
    struct FlipAfterFirst {
        online: Arc<AtomicBool>,
        sent: bool,
    }

    impl Read for FlipAfterFirst {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.sent {
                buf[..4].copy_from_slice(b"more");
                return Ok(4);
            }
            self.sent = true;
            self.online.store(false, Ordering::SeqCst);
            buf[..9].copy_from_slice(b"%PDF-1.7\n");
            Ok(9)
        }
    }

    #[test]
    fn db5h_going_offline_mid_body_stops_the_download() {
        let online = Arc::new(AtomicBool::new(true));
        let client = OpenDownload::for_test(Arc::clone(&online));
        let mut out = Vec::new();
        let body = FlipAfterFirst { online, sent: false };
        assert_eq!(client.copy_body(body, &mut out, "h", Instant::now()), Err(DownloadError::Offline));
        assert_eq!(out, b"%PDF-1.7\n", "nada depois da troca é gravado");
    }

    #[tokio::test]
    async fn db5_status_and_offline() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).respond_with(ResponseTemplate::new(403)).mount(&server).await;
        let (forbidden, _) = run(format!("{}/x", server.uri()), true).await;
        assert_eq!(forbidden, Err(DownloadError::Status(403, "127.0.0.1".into())));
        let (offline, _) = run(format!("{}/x", server.uri()), false).await;
        assert_eq!(offline, Err(DownloadError::Offline));
        assert_eq!(server.received_requests().await.unwrap().len(), 1, "offline não faz pedido");
    }

    #[test]
    fn errors_never_carry_the_url() {
        let e = DownloadError::Redirect { from: "a.org".into(), to: "b.org".into(), url: "https://b.org/segredo?x=1".into() };
        assert!(!e.to_string().contains("segredo"));
        assert!(!format!("{e:?}").contains("segredo"));
    }
}
