use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use mai_core::ports::PortError;
use rand::Rng;
use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use reqwest::StatusCode;
use serde_json::Value;

use crate::releases::check_https_url;

/// Maior resposta aceita de um catálogo. As buscas pedem no máximo 5 resultados; o limite só
/// existe para um servidor que responda sem parar não ocupar a memória.
pub const MAX_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;

/// M4: os únicos hosts do cliente `strict`, na primeira URL e em cada salto.
/// Os plugins usam só os hosts do próprio descritor (`PluginHttp`); o OpenAlex já não está aqui.
const STRICT_HOSTS: [&str; 5] = [
    "openlibrary.org",
    "www.googleapis.com",
    "bookbrainz.org",
    "api.crossref.org",
    "api.datacite.org",
];
const STRICT_MAX_REDIRECTS: usize = 5;
/// M2: no máximo um pedido por segundo a cada host.
const STRICT_MIN_INTERVAL: Duration = Duration::from_secs(1);
pub const STRICT_TIMEOUT: Duration = Duration::from_secs(10);

/// Erros do cliente `strict`: só o tipo da falha, nunca o endereço (o DOI vai no caminho).
pub const FAILURE_BUSY: &str = "provider failure: busy";
const FAILURE_PREFIX: &str = "provider failure: ";

fn failure(kind: &str) -> PortError {
    PortError::External(format!("{FAILURE_PREFIX}{kind}"))
}

/// 429 ou 503: o provedor pede para parar.
pub fn is_busy(error: &PortError) -> bool {
    matches!(error, PortError::External(text)
        if text == FAILURE_BUSY || text.starts_with("HTTP 429") || text.starts_with("HTTP 503"))
}

#[derive(Debug, Clone)]
pub struct HttpRetryConfig {
    pub timeout: Duration,
    pub max_retries: usize,
    /// Cliente da interface (M4): HTTPS, lista fechada de hosts, ritmo por host e erros sem URL.
    pub strict: bool,
    /// Chave do modo online, conferida logo antes de cada pedido do cliente `strict`.
    pub online: Option<Arc<AtomicBool>>,
    /// Hosts aceitos pelo cliente `strict`. `None`: `STRICT_HOSTS`, só enquanto houver provedor não
    /// migrado para o contrato de plugins (SPEC-PLG-1 §5, coexistência).
    /// Só o crate monta uma lista: de fora, um cliente `strict` fica nos `STRICT_HOSTS`.
    pub(crate) hosts: Option<&'static [&'static str]>,
    /// Só nos testes deste crate: a origem local aceita no lugar dos hosts da lista.
    #[cfg(test)]
    pub test_origin: Option<String>,
}

impl Default for HttpRetryConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(15),
            max_retries: 2,
            strict: false,
            online: None,
            hosts: None,
            #[cfg(test)]
            test_origin: None,
        }
    }
}

impl HttpRetryConfig {
    fn allows(&self, url: &str) -> bool {
        #[cfg(test)]
        if let Some(origin) = &self.test_origin {
            return url.starts_with(&format!("{origin}/"));
        }
        let hosts = self.hosts.unwrap_or(&STRICT_HOSTS);
        check_https_url(url, |host| hosts.contains(&host)).is_ok()
    }

    /// Sem chave do modo online (fora da interface), sempre ligado.
    fn is_online(&self) -> bool {
        self.online.as_ref().is_none_or(|online| online.load(Ordering::SeqCst))
    }

    fn https_only(&self) -> bool {
        #[cfg(test)]
        if self.test_origin.is_some() {
            return false;
        }
        true
    }
}

/// PLG-3: o único cliente de rede que um plugin recebe. Só pode ser montado em modo restrito, com os
/// hosts do descritor e a chave do modo online; o plugin não muda nada dele.
#[derive(Debug, Clone)]
pub struct PluginHttp {
    config: HttpRetryConfig,
}

impl PluginHttp {
    // Fora de teste todos os campos já estão aqui; o `..default()` preenche o `test_origin` dos testes.
    #[allow(clippy::needless_update)]
    pub(crate) fn new(hosts: &'static [&'static str], online: Arc<AtomicBool>) -> Self {
        assert!(hosts.iter().all(|host| mai_core::plugin::valid_host(host)), "host de plugin inválido: {hosts:?}");
        Self {
            config: HttpRetryConfig {
                timeout: STRICT_TIMEOUT,
                max_retries: 0,
                strict: true,
                online: Some(online),
                hosts: Some(hosts),
                ..HttpRetryConfig::default()
            },
        }
    }

    /// A consulta core do Europe PMC pode demorar mais de 10 s mesmo para um único resultado.
    pub(crate) fn europe_pmc(online: Arc<AtomicBool>) -> Self {
        let mut client = Self::new(&["www.ebi.ac.uk"], online);
        client.config.timeout = Duration::from_secs(25);
        client
    }

    /// GET de JSON: `None` para um 4xx que não seja 429. Erros só com o tipo da falha.
    pub fn get_json(&self, url: &str, query: Vec<(String, String)>) -> Result<Option<Value>, PortError> {
        get_json_with_retry(url.to_string(), query, self.config.clone())
    }

    /// Só nos testes deste crate: aceita a origem local no lugar dos hosts.
    #[cfg(test)]
    pub(crate) fn with_test_origin(mut self, origin: String) -> Self {
        self.config.test_origin = Some(origin);
        self
    }
}

fn wait_for_turn(host: &str) {
    static NEXT: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let slot = {
        let mut next = NEXT.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let slot = next.get(host).copied().map_or(now, |at| at.max(now));
        next.insert(host.to_string(), slot + STRICT_MIN_INTERVAL);
        slot
    };
    thread::sleep(slot.saturating_duration_since(Instant::now()));
}

/// Um GET do cliente `strict`: sem repetição; outro 4xx (menos 429) conta como resposta vazia.
fn execute_strict(url: &str, query: &[(String, String)], cfg: &HttpRetryConfig) -> Result<Option<Value>, PortError> {
    if !cfg.allows(url) {
        return Err(failure("address refused"));
    }
    let policy_cfg = cfg.clone();
    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() > STRICT_MAX_REDIRECTS
            || !policy_cfg.allows(attempt.url().as_str())
            || !policy_cfg.is_online()
        {
            attempt.error("redirect refused")
        } else {
            attempt.follow()
        }
    });
    let client = Client::builder()
        .timeout(cfg.timeout)
        .https_only(cfg.https_only())
        .redirect(policy)
        .referer(false)
        .user_agent(user_agent())
        .build()
        .map_err(|_| failure("client"))?;
    let host = reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
    // Offline não reserva vez no ritmo; a chave é vista de novo depois da espera.
    if !cfg.is_online() {
        return Err(failure("offline"));
    }
    wait_for_turn(&host);
    if !cfg.is_online() {
        return Err(failure("offline"));
    }
    let response = client.get(url).query(query).send().map_err(|e| {
        failure(if e.is_redirect() {
            "redirect refused"
        } else if e.is_timeout() {
            "timeout"
        } else {
            "network"
        })
    })?;
    match response.status() {
        status if status.is_success() => read_json(response, "provider").map(Some).map_err(|_| failure("invalid response")),
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => Err(PortError::External(FAILURE_BUSY.into())),
        status if status.is_client_error() => Ok(None),
        _ => Err(failure("status")),
    }
}

fn user_agent() -> String {
    format!("MAI/{} (local-first book manager)", env!("CARGO_PKG_VERSION"))
}

/// Executes a blocking HTTP GET returning JSON on an isolated OS thread so it never panics
/// when called from inside a Tokio runtime or `spawn_blocking`.
pub fn get_json_with_retry(
    url: String,
    query: Vec<(String, String)>,
    cfg: HttpRetryConfig,
) -> Result<Option<Value>, PortError> {
    let handle = thread::spawn(move || execute_get_json(&url, &query, &cfg));
    handle
        .join()
        .map_err(|_| PortError::External("provider http thread panicked".to_string()))?
}

fn execute_get_json(
    url: &str,
    query: &[(String, String)],
    cfg: &HttpRetryConfig,
) -> Result<Option<Value>, PortError> {
    if cfg.strict {
        return execute_strict(url, query, cfg);
    }
    let client = Client::builder()
        .timeout(cfg.timeout)
        .user_agent(user_agent())
        .build()
        .map_err(|e| PortError::External(format!("failed to build reqwest client: {e}")))?;

    let mut attempt = 0usize;
    loop {
        let resp_res = client.get(url).query(query).send();
        match resp_res {
            Ok(resp) => {
                let status = resp.status();
                if status == StatusCode::NOT_FOUND {
                    return Ok(None);
                }
                if status.is_success() {
                    return read_json(resp, url).map(Some);
                }

                let retryable = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
                if retryable && attempt < cfg.max_retries {
                    let delay = retry_delay(attempt, resp.headers().get("retry-after").and_then(|v| v.to_str().ok()));
                    attempt += 1;
                    thread::sleep(delay);
                    continue;
                }

                return Err(PortError::External(format!(
                    "HTTP {status} from {url}"
                )));
            }
            Err(err) => {
                let retryable = err.is_timeout() || err.is_connect() || err.is_request();
                if retryable && attempt < cfg.max_retries {
                    let delay = retry_delay(attempt, None);
                    attempt += 1;
                    thread::sleep(delay);
                    continue;
                }
                // O texto do erro do reqwest traz o endereço completo, com a consulta e a chave
                // do Google: fica só o motivo.
                return Err(PortError::External(format!(
                    "request failed for {url}: {}",
                    err.without_url()
                )));
            }
        }
    }
}

/// Lê o corpo até [`MAX_RESPONSE_BYTES`] e só então interpreta o JSON.
fn read_json(resp: reqwest::blocking::Response, url: &str) -> Result<Value, PortError> {
    let too_large = || PortError::External(format!("response too large from {url}"));
    if resp.content_length().is_some_and(|len| len > MAX_RESPONSE_BYTES) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    resp.take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|e| PortError::External(format!("failed to read response from {url}: {}", e.kind())))?;
    if body.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(too_large());
    }
    serde_json::from_slice(&body)
        .map_err(|e| PortError::External(format!("invalid JSON from {url}: {e}")))
}

fn retry_delay(attempt: usize, retry_after_header: Option<&str>) -> Duration {
    if let Some(raw) = retry_after_header {
        if let Ok(secs) = raw.trim().parse::<u64>() {
            return Duration::from_secs(secs.min(5));
        }
    }
    let base_ms = 150u64 * (1u64 << attempt.min(4));
    let jitter_ms = rand::thread_rng().gen_range(0..=100);
    Duration::from_millis(base_ms + jitter_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::time::Instant;

    fn once() -> HttpRetryConfig {
        HttpRetryConfig { timeout: Duration::from_secs(5), max_retries: 0, ..HttpRetryConfig::default() }
    }

    /// Servidor local de uma conexão que responde `head` e depois despeja `megabytes` de espaços.
    fn serve(head: &'static str, megabytes: usize) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/volumes", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(head.as_bytes());
            let chunk = vec![b' '; 1 << 20];
            for _ in 0..megabytes {
                if stream.write_all(&chunk).is_err() {
                    break;
                }
            }
        });
        (url, handle)
    }

    #[test]
    fn a_small_response_is_parsed() {
        let (url, server) = serve("HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{\"a\": 1} ", 0);
        let value = get_json_with_retry(url, vec![], once()).unwrap().unwrap();
        assert_eq!(value["a"], 1);
        server.join().unwrap();
    }

    #[test]
    fn a_response_without_end_is_cut_at_the_limit_not_at_the_timeout() {
        // Sem Content-Length: o corpo só acaba quando o servidor fecha.
        let megabytes = (MAX_RESPONSE_BYTES >> 20) as usize + 64;
        let (url, server) = serve("HTTP/1.1 200 OK\r\n\r\n[", megabytes);
        let started = Instant::now();
        let error = get_json_with_retry(url, vec![], once()).unwrap_err().to_string();
        assert!(error.contains("response too large"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
        server.join().unwrap();
    }

    #[test]
    fn a_declared_size_above_the_limit_is_refused_before_reading() {
        let (url, server) = serve("HTTP/1.1 200 OK\r\nContent-Length: 999999999\r\n\r\n", 1);
        let error = get_json_with_retry(url, vec![], once()).unwrap_err().to_string();
        assert!(error.contains("response too large"), "{error}");
        server.join().unwrap();
    }

    #[test]
    fn a_connection_error_never_carries_the_query_or_the_key() {
        // Porta 1 em loopback: ninguém escuta.
        let query = vec![("q".to_string(), "termo-digitado".to_string()), ("key".to_string(), "CHAVE-SECRETA".to_string())];
        let error = get_json_with_retry("http://127.0.0.1:1/volumes".into(), query, once()).unwrap_err().to_string();
        assert!(!error.contains("CHAVE-SECRETA") && !error.contains("termo-digitado"), "{error}");
        assert!(error.contains("request failed for http://127.0.0.1:1/volumes"), "{error}");
    }

    /// O OpenAlex virou plugin: só o `PluginHttp` dele chega ao host, e não um cliente `strict` qualquer.
    #[test]
    fn the_strict_list_no_longer_reaches_a_plugin_host() {
        let strict = HttpRetryConfig { strict: true, ..HttpRetryConfig::default() };
        assert!(strict.allows("https://api.crossref.org/works"));
        assert!(!strict.allows("https://api.openalex.org/works"));
        let plugin = PluginHttp::new(&["api.openalex.org"], Arc::new(AtomicBool::new(true)));
        assert!(plugin.config.allows("https://api.openalex.org/works"));
        assert!(!plugin.config.allows("https://api.crossref.org/works"));
    }

    #[test]
    #[should_panic(expected = "host de plugin inválido")]
    fn a_plugin_client_with_an_invalid_host_is_never_built() {
        PluginHttp::new(&["printer.local"], Arc::new(AtomicBool::new(true)));
    }
}
