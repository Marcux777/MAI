//! Busca de versões publicadas no GitHub (SPEC-UPD R2, R6, R11).
//!
//! Rede fixa: a fonte de produção é a constante [`UpdateSource::GITHUB`], sem variável de ambiente que a
//! mude. O cliente só fala HTTPS, só com os hosts da lista fechada, e confere a URL **inicial** e cada salto de
//! redirecionamento (no máximo 5). As URLs de download e da página da versão são montadas aqui a partir da tag
//! validada, nunca lidas do JSON da resposta. Os limites valem sobre os bytes recebidos: a `reqwest` do
//! workspace não liga `gzip`, `brotli` nem `deflate`; se alguma for ligada, os limites passam a valer sobre os
//! bytes descomprimidos (SPEC-UPD §7, m7).

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mai_core::version::Version;
use reqwest::blocking::{Client, Response};
use reqwest::redirect::Policy;
use reqwest::Url;

/// Resposta da API de releases (só `tag_name`, `draft` e `prerelease` são usados).
pub const MAX_API_BYTES: u64 = 1024 * 1024;
/// Redirecionamentos seguidos no máximo.
pub const MAX_REDIRECTS: usize = 5;
/// Sem nenhum byte por este tempo, o download é abandonado.
const READ_STALL: Duration = Duration::from_secs(30);

/// De onde vêm as versões. Em produção, só [`UpdateSource::GITHUB`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateSource {
    api_origin: &'static str,
    download_origin: &'static str,
    repo: &'static str,
    allowed_hosts: &'static [&'static str],
    /// Só a fonte de teste: HTTP em loopback, e só para a origem exata (host e porta) da própria fonte.
    loopback: bool,
}

impl UpdateSource {
    pub const GITHUB: UpdateSource = UpdateSource {
        api_origin: "https://api.github.com",
        download_origin: "https://github.com",
        repo: "Marcux777/MAI",
        allowed_hosts: &[
            "api.github.com",
            "github.com",
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com",
        ],
        loopback: false,
    };

    /// Servidor local de teste (`http://127.0.0.1:<porta>`). Só com a feature `update-test-hooks`, que o build de
    /// publicação nunca liga (SPEC-UPD R2b). O texto da origem fica no processo até o fim: é um teste.
    #[cfg(feature = "update-test-hooks")]
    pub fn loopback_for_tests(origin: &str) -> UpdateSource {
        let origin: &'static str = Box::leak(origin.trim_end_matches('/').to_string().into_boxed_str());
        UpdateSource {
            api_origin: origin,
            download_origin: origin,
            repo: "Marcux777/MAI",
            allowed_hosts: &[],
            loopback: true,
        }
    }

    pub fn allows_loopback_http(&self) -> bool {
        self.loopback
    }

    pub fn latest_url(&self) -> String {
        format!("{}/repos/{}/releases/latest", self.api_origin, self.repo)
    }

    /// Arquivo de uma release, pela tag já validada.
    pub fn asset_url(&self, version: &Version, name: &str) -> String {
        format!("{}/{}/releases/download/v{version}/{name}", self.download_origin, self.repo)
    }

    /// Página da versão, montada da tag validada (nunca o `html_url` da resposta).
    pub fn page_url(&self, version: &Version) -> String {
        format!("{}/{}/releases/tag/v{version}", self.download_origin, self.repo)
    }

    /// HTTPS e host da lista fechada, sem usuário nem senha, na porta padrão. Na fonte de teste, a origem exata
    /// da própria fonte. Vale para a URL inicial e para cada salto.
    pub fn check_url(&self, url: &str) -> Result<(), ReleaseError> {
        let url = Url::parse(url).map_err(|_| ReleaseError::BadUrl)?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(ReleaseError::BadUrl);
        }
        if self.loopback {
            let origin = Url::parse(self.api_origin).map_err(|_| ReleaseError::BadUrl)?;
            let same = url.scheme() == origin.scheme()
                && url.host_str() == origin.host_str()
                && url.port_or_known_default() == origin.port_or_known_default();
            return if same { Ok(()) } else { Err(ReleaseError::BadUrl) };
        }
        check_https_url(url.as_str(), |host| self.allowed_hosts.contains(&host)).map(|_| ()).map_err(|_| ReleaseError::BadUrl)
    }
}

/// A regra comum de endereço remoto (releases e capas): HTTPS, porta padrão, sem usuário nem senha e host aceito
/// por `host_ok`. Vale para o primeiro endereço e para cada salto de redirecionamento.
pub(crate) fn check_https_url(url: &str, host_ok: impl Fn(&str) -> bool) -> Result<Url, ()> {
    let url = Url::parse(url).map_err(|_| ())?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(());
    }
    let port_ok = url.port().is_none() || url.port() == Some(443);
    if url.scheme() == "https" && port_ok && url.host_str().is_some_and(host_ok) {
        Ok(url)
    } else {
        Err(())
    }
}

/// Release que a API devolveu e que o cliente descarta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ignored {
    Draft,
    Prerelease,
    /// Tag fora de `vX.Y.Z`.
    BadTag,
}

/// Erro sanitizado: nenhuma variante carrega URL, consulta ou texto de terceiros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseError {
    /// URL fora do que a fonte permite (esquema, host, porta ou credencial).
    BadUrl,
    /// Um redirecionamento para fora da lista, em HTTP, ou além do limite.
    RedirectRefused,
    Network,
    Timeout,
    Status(u16),
    TooLarge,
    /// Resposta que não é o JSON esperado.
    BadResponse,
    Ignored(Ignored),
    Cancelled,
}

impl ReleaseError {
    /// Classe estável, para o único evento do `stderr`.
    pub fn class(&self) -> &'static str {
        match self {
            Self::BadUrl => "bad_url",
            Self::RedirectRefused => "redirect_refused",
            Self::Network => "network",
            Self::Timeout => "timeout",
            Self::Status(_) => "http_status",
            Self::TooLarge => "too_large",
            Self::BadResponse => "bad_response",
            Self::Ignored(_) => "release_ignored",
            Self::Cancelled => "cancelled",
        }
    }
}

pub struct ReleaseClient {
    client: Client,
    source: UpdateSource,
}

impl ReleaseClient {
    /// `app_version`: versão em uso, só para o `User-Agent` (`MAI/<versão> (local-first book manager)`).
    pub fn new(source: UpdateSource, app_version: &str) -> Result<Self, ReleaseError> {
        let policy_source = source;
        let policy = Policy::custom(move |attempt| {
            if attempt.previous().len() > MAX_REDIRECTS || policy_source.check_url(attempt.url().as_str()).is_err() {
                attempt.error("redirect refused")
            } else {
                attempt.follow()
            }
        });
        let client = Client::builder()
            .https_only(!source.loopback)
            .redirect(policy)
            .referer(false)
            .user_agent(format!("MAI/{app_version} (local-first book manager)"))
            .build()
            .map_err(|_| ReleaseError::Network)?;
        Ok(Self { client, source })
    }

    /// Tag da última release estável, já validada como `vX.Y.Z`. Draft, pré-release e tag estranha são ignorados.
    pub fn latest(&self, deadline: Instant) -> Result<Version, ReleaseError> {
        let body = self.get_limited(&self.source.latest_url(), MAX_API_BYTES, deadline)?;
        let json: serde_json::Value = serde_json::from_slice(&body).map_err(|_| ReleaseError::BadResponse)?;
        let flag = |key: &str| json.get(key).and_then(serde_json::Value::as_bool).ok_or(ReleaseError::BadResponse);
        let (draft, prerelease) = (flag("draft")?, flag("prerelease")?);
        let tag = json.get("tag_name").and_then(serde_json::Value::as_str).ok_or(ReleaseError::BadResponse)?;
        if draft {
            return Err(ReleaseError::Ignored(Ignored::Draft));
        }
        if prerelease {
            return Err(ReleaseError::Ignored(Ignored::Prerelease));
        }
        Version::parse_tag(tag).ok_or(ReleaseError::Ignored(Ignored::BadTag))
    }

    /// GET que lê no máximo `max` bytes, dentro do prazo.
    pub fn get_limited(&self, url: &str, max: u64, deadline: Instant) -> Result<Vec<u8>, ReleaseError> {
        let response = self.send(url, deadline)?;
        if response.content_length().is_some_and(|len| len > max) {
            return Err(ReleaseError::TooLarge);
        }
        let mut body = Vec::new();
        response.take(max + 1).read_to_end(&mut body).map_err(|e| io_error(&e))?;
        if body.len() as u64 > max {
            return Err(ReleaseError::TooLarge);
        }
        Ok(body)
    }

    /// Baixa para `out`, parando se passar de `max` bytes. `progress` recebe o total gravado. Cancelável.
    /// Sem nenhum byte por 30 s, desiste; o prazo total é o de `deadline`.
    pub fn download(
        &self,
        url: &str,
        max: u64,
        deadline: Instant,
        cancel: &AtomicBool,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64),
    ) -> Result<u64, ReleaseError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(ReleaseError::Cancelled);
        }
        let mut response = self.send(url, deadline)?;
        if response.content_length().is_some_and(|len| len > max) {
            return Err(ReleaseError::TooLarge);
        }
        // O corpo é lido numa thread própria para o prazo de 30 s sem dados valer mesmo com a leitura travada.
        let (sender, receiver) = mpsc::sync_channel::<Result<Vec<u8>, ReleaseError>>(2);
        std::thread::spawn(move || {
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let item = match response.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => Ok(buffer[..n].to_vec()),
                    Err(e) => Err(io_error(&e)),
                };
                let failed = item.is_err();
                if sender.send(item).is_err() || failed {
                    return;
                }
            }
            let _ = sender.send(Ok(Vec::new()));
        });
        let mut done = 0u64;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(ReleaseError::Cancelled);
            }
            let wait = READ_STALL.min(deadline.saturating_duration_since(Instant::now()));
            let chunk = match receiver.recv_timeout(wait) {
                Ok(Ok(chunk)) => chunk,
                Ok(Err(e)) => return Err(e),
                Err(mpsc::RecvTimeoutError::Timeout) => return Err(ReleaseError::Timeout),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(ReleaseError::Network),
            };
            if chunk.is_empty() {
                return Ok(done);
            }
            let room = max.saturating_sub(done);
            let take = (chunk.len() as u64).min(room) as usize;
            out.write_all(&chunk[..take]).map_err(|_| ReleaseError::Network)?;
            done += take as u64;
            progress(done);
            if take < chunk.len() {
                return Err(ReleaseError::TooLarge);
            }
        }
    }

    fn send(&self, url: &str, deadline: Instant) -> Result<Response, ReleaseError> {
        self.source.check_url(url)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ReleaseError::Timeout);
        }
        let response = self.client.get(url).timeout(remaining).send().map_err(|e| {
            if e.is_redirect() {
                ReleaseError::RedirectRefused
            } else if e.is_timeout() {
                ReleaseError::Timeout
            } else {
                ReleaseError::Network
            }
        })?;
        if !response.status().is_success() {
            return Err(ReleaseError::Status(response.status().as_u16()));
        }
        Ok(response)
    }
}

fn io_error(error: &std::io::Error) -> ReleaseError {
    if error.kind() == std::io::ErrorKind::TimedOut {
        ReleaseError::Timeout
    } else {
        ReleaseError::Network
    }
}
