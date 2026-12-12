use std::collections::HashSet;

use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use mai_core::ports::PortError;
use mai_runtime::RuntimeError;

#[derive(Debug, Clone)]
pub struct BrowserBoundary {
    pub is_loopback: bool,
    pub effective_scheme: &'static str,
    pub bound_ports: HashSet<u16>,
    pub allowed_hosts: HashSet<String>,
    pub cors_origins: HashSet<String>,
}

impl BrowserBoundary {
    pub fn validate_host(&self, headers: &HeaderMap) -> Result<String, ApiError> {
        if headers.get_all(header::HOST).iter().count() != 1 {
            return Err(ApiError::forbidden("Host inválido"));
        }
        let raw = headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| ApiError::forbidden("Host inválido"))?;
        let authority = parse_authority(raw).ok_or_else(|| ApiError::forbidden("Host inválido"))?;
        let port = authority.port.unwrap_or(self.default_port());
        let bound_port = self.bound_ports.contains(&port);
        let allowed = if self.is_loopback {
            matches!(authority.host.as_str(), "127.0.0.1" | "[::1]" | "localhost") && bound_port
        } else {
            self.allowed_hosts.iter().any(|entry| {
                parse_authority(entry).is_some_and(|entry| {
                    entry.host == authority.host
                        && match entry.port {
                            Some(p) => p == port,
                            None => bound_port || port == self.default_port(),
                        }
                })
            })
        };
        if !allowed {
            return Err(ApiError::forbidden("Host não autorizado"));
        }
        Ok(raw.to_ascii_lowercase())
    }

    fn default_port(&self) -> u16 {
        if self.effective_scheme == "https" {
            443
        } else {
            80
        }
    }

    pub fn validate_origin(
        &self,
        headers: &HeaderMap,
        validated_host: &str,
    ) -> Result<Option<String>, ApiError> {
        if headers.get_all(header::ORIGIN).iter().count() > 1 {
            return Err(ApiError::forbidden("Origin inválido"));
        }
        let Some(value) = headers.get(header::ORIGIN) else {
            return Ok(None);
        };
        let origin = value
            .to_str()
            .map_err(|_| ApiError::forbidden("Origin inválido"))?;
        let (scheme, authority) =
            parse_origin(origin).ok_or_else(|| ApiError::forbidden("Origin inválido"))?;
        let host =
            parse_authority(validated_host).ok_or_else(|| ApiError::forbidden("Host inválido"))?;
        let origin_port = authority
            .port
            .unwrap_or(if scheme == "https" { 443 } else { 80 });
        let same = scheme == self.effective_scheme
            && authority.host == host.host
            && origin_port == host.port.unwrap_or(self.default_port());
        if same || self.cors_origins.contains(origin) {
            return Ok(Some(origin.to_string()));
        }
        Err(ApiError::forbidden("Origin não autorizado"))
    }

    pub fn apply_cors_headers(&self, resp_headers: &mut HeaderMap, origin_opt: Option<&str>) {
        if let Some(origin) = origin_opt {
            if self.cors_origins.contains(origin) {
                if let Ok(val) = HeaderValue::from_str(origin) {
                    resp_headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
                    resp_headers.insert(
                        header::ACCESS_CONTROL_ALLOW_METHODS,
                        HeaderValue::from_static("GET, POST, PATCH, DELETE, OPTIONS"),
                    );
                    resp_headers.insert(
                        header::ACCESS_CONTROL_ALLOW_HEADERS,
                        HeaderValue::from_static("Authorization, Content-Type"),
                    );
                }
            }
        }
    }
}

struct Authority {
    host: String,
    port: Option<u16>,
}

fn parse_authority(raw: &str) -> Option<Authority> {
    if raw.is_empty()
        || raw
            .bytes()
            .any(|b| !b.is_ascii() || b.is_ascii_whitespace())
    {
        return None;
    }
    let (name, suffix) = if raw.starts_with('[') {
        let end = raw.find(']')?;
        raw[1..end].parse::<std::net::Ipv6Addr>().ok()?;
        (&raw[..=end], &raw[end + 1..])
    } else {
        let end = raw.find(':').unwrap_or(raw.len());
        let name = &raw[..end];
        if !name.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }) {
            return None;
        }
        (name, &raw[end..])
    };
    let port = if suffix.is_empty() {
        None
    } else {
        let digits = suffix.strip_prefix(':')?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port = digits.parse::<u16>().ok()?;
        if port == 0 {
            return None;
        }
        Some(port)
    };
    Some(Authority {
        host: name.to_ascii_lowercase(),
        port,
    })
}

fn parse_origin(raw: &str) -> Option<(&str, Authority)> {
    let (scheme, host) = raw.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    Some((scheme, parse_authority(host)?))
}

pub fn is_mutating_or_sensitive(method: &Method, path: &str) -> bool {
    if !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return true;
    }
    path != "/health"
}

#[derive(Debug, Clone, Copy)]
pub struct PathRedactor {
    pub redact: bool,
}

impl PathRedactor {
    /// O2/S-D: the server policy is decided by the EFFECTIVE profile and authentication:
    /// - network profile (non-loopback listener or `MAI_BEHIND_TLS_PROXY=1`): redacted, unless the
    ///   operator opted in with `MAI_EXPOSE_FULL_PATHS` AND the deployment is the managed private
    ///   bridge (`exposure_allowed`, never behind an external TLS proxy);
    /// - loopback: redacted unless the request is AUTHENTICATED (valid admin Bearer).
    ///
    /// `?redact_paths=true` tightens; `?redact_paths=false` never weakens the policy.
    pub fn resolve(
        is_network_profile: bool,
        exposure_allowed: bool,
        authenticated: bool,
        query_redact: Option<bool>,
    ) -> Self {
        let server_default = if is_network_profile {
            !exposure_allowed
        } else {
            !authenticated
        };
        let redact = server_default || (query_redact == Some(true));
        Self { redact }
    }

    /// Basename of a STRUCTURED path field under redaction. Both POSIX (`/`) and Windows (`\\`,
    /// `C:\\…`, `\\\\srv\\…`) separators are honoured whatever the host OS (legacy records may
    /// carry Windows paths); a bare drive (`C:`) or an empty name is suppressed.
    pub fn path_str(&self, raw: &str) -> String {
        if !self.redact {
            return raw.to_string();
        }
        basename_any(raw)
    }

    pub fn dir_str(&self, raw: &str) -> String {
        if !self.redact {
            return raw.to_string();
        }
        let _ = raw;
        "<redacted>".to_string()
    }

    /// Redacts paths EMBEDDED anywhere in free text (legacy Python error messages such as
    /// `[Errno 2] No such file or directory: '/home/u/x.epub'` or `C:\\Users\\u\\x.epub`):
    /// every path-looking token keeps only its basename. POSIX and Windows separators.
    pub fn redact_text(&self, text: &str) -> String {
        if !self.redact {
            return text.to_string();
        }
        redact_text_always(text)
    }

    pub fn redact_json_value(&self, val: &mut serde_json::Value) {
        if !self.redact {
            return;
        }
        match val {
            serde_json::Value::String(s) => {
                *s = redact_text_always(s);
            }
            serde_json::Value::Array(arr) => {
                for item in arr {
                    self.redact_json_value(item);
                }
            }
            serde_json::Value::Object(map) => {
                for (k, v) in map.iter_mut() {
                    if matches!(k.as_str(), "root" | "db_path" | "upload_dir") {
                        *v = serde_json::Value::String("<redacted>".to_string());
                    } else {
                        self.redact_json_value(v);
                    }
                }
            }
            _ => {}
        }
    }
}

fn basename_any(raw: &str) -> String {
    raw.rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .filter(|s| !(s.len() == 2 && s.ends_with(':')) && *s != "." && *s != "..")
        .unwrap_or("<redacted>")
        .to_string()
}

fn is_delim(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\'' | '"'
                | '`'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | ','
                | ';'
                | '='
                | '|'
        )
}

/// A token starts a path when it contains a separator (POSIX `/` or Windows `\\`, which covers
/// `~/`, `./`, drive and UNC forms); URLs (`scheme://`) are kept.
fn looks_like_path(tok: &str) -> bool {
    !tok.contains("://") && (tok.contains('/') || tok.contains('\\'))
}

/// Path redaction in free text (see `PathRedactor::redact_text`). Directory names may contain
/// spaces (`/srv/Equipe A/reservado/livro.epub`), so a path is NOT a single token: from the first
/// token that looks like a path, everything up to the LAST separator of the same segment (a
/// segment ends at a quote or a line break) is removed and only the final component is kept.
/// Conservative by design: text between two paths of one segment is dropped with them.
pub fn redact_text_always(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let is_sep = |c: char| c == '/' || c == '\\';
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let starts_token = !is_delim(chars[i]) && (i == 0 || is_delim(chars[i - 1]));
        if !starts_token {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let mut j = i;
        while j < chars.len() && !is_delim(chars[j]) {
            j += 1;
        }
        let tok: String = chars[i..j].iter().collect();
        if !looks_like_path(&tok) {
            out.push_str(&tok);
            i = j;
            continue;
        }
        let seg_end = (i..chars.len())
            .find(|&k| matches!(chars[k], '\'' | '"' | '`' | '\n' | '\r'))
            .unwrap_or(chars.len());
        match (i..seg_end).rev().find(|&k| is_sep(chars[k])) {
            Some(last) => {
                let next = last + 1;
                if next >= seg_end || is_delim(chars[next]) {
                    out.push_str("<redacted>");
                }
                // the final component (if any) is emitted by the following iterations
                i = next;
                while i < seg_end && !is_delim(chars[i]) {
                    out.push(chars[i]);
                    i += 1;
                }
            }
            // unreachable in practice (a path token has a separator); keep the token
            None => {
                out.push_str(&tok);
                i = j;
            }
        }
    }
    out
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub detail: String,
    pub www_authenticate: Option<&'static str>,
    pub no_store: bool,
}

impl ApiError {
    pub fn new(status: StatusCode, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
            www_authenticate: None,
            no_store: false,
        }
    }

    pub fn bad_request(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, detail)
    }

    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "Credenciais inválidas")
    }

    pub fn unauthorized_basic() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            detail: "Credenciais inválidas".to_string(),
            www_authenticate: Some("Basic"),
            no_store: false,
        }
    }

    pub fn forbidden(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, detail)
    }

    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, detail)
    }

    pub fn conflict(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, detail)
    }

    pub fn payload_too_large(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, detail)
    }

    pub fn unprocessable(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, detail)
    }

    pub fn internal(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, detail)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut resp = (self.status, Json(json!({ "detail": self.detail }))).into_response();
        if let Some(auth) = self.www_authenticate {
            if let Ok(v) = HeaderValue::from_str(auth) {
                resp.headers_mut().insert(header::WWW_AUTHENTICATE, v);
            }
        }
        if self.no_store {
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
        resp
    }
}

impl From<PortError> for ApiError {
    fn from(err: PortError) -> Self {
        match err {
            PortError::Progress(error) => ApiError::new(StatusCode::BAD_REQUEST, error.to_string()),
            PortError::Session(error) => ApiError::new(StatusCode::BAD_REQUEST, error.to_string()),
            PortError::NotFound(msg) => ApiError::not_found(msg),
            PortError::Conflict(msg) => ApiError::conflict(msg),
            PortError::InvalidInput(msg) => {
                // Use 422 for validation errors like rating/read_status
                if msg.contains("rating") || msg.contains("read_status") {
                    ApiError::unprocessable(msg)
                } else {
                    ApiError::bad_request(msg)
                }
            }
            PortError::Storage(_) => ApiError::internal("Erro de armazenamento"),
            PortError::Io(_) => ApiError::internal("Erro de E/S"),
            PortError::External(msg) => ApiError::new(StatusCode::BAD_GATEWAY, msg),
            PortError::SourcePinUnavailable => ApiError::internal("E_SOURCE_PIN_UNAVAILABLE"),
        }
    }
}

impl From<RuntimeError> for ApiError {
    fn from(err: RuntimeError) -> Self {
        match err {
            RuntimeError::NotFound => ApiError::not_found("Recurso não encontrado"),
            RuntimeError::ForbiddenRoot
            | RuntimeError::UntrustedDir
            | RuntimeError::PathTraversalOrSymlink => ApiError::forbidden(err.sanitized_code()),
            RuntimeError::InvalidInput => ApiError::bad_request("Entrada inválida"),
            RuntimeError::AlreadyExists => ApiError::conflict("Recurso já existe"),
            RuntimeError::UnexpectedConcurrentInodeChange => {
                ApiError::conflict(err.sanitized_code())
            }
            RuntimeError::IdentityMismatch => ApiError::conflict(err.sanitized_code()),
            RuntimeError::Storage
            | RuntimeError::Io
            | RuntimeError::SourcePinUnavailable
            | RuntimeError::AtomicRenameUnavailable
            | RuntimeError::QueueAlreadyRunning
            | RuntimeError::InjectedCrash(_) => ApiError::internal(err.sanitized_code()),
        }
    }
}

#[cfg(test)]
mod redaction_tests {
    use super::redact_text_always as r;

    #[test]
    fn embedded_posix_and_windows_paths_keep_only_the_basename() {
        assert_eq!(
            r("[Errno 2] No such file or directory: '/home/u/books/x.epub'"),
            "[Errno 2] No such file or directory: 'x.epub'"
        );
        assert_eq!(
            r("falha em C:\\Users\\u\\y.epub ao ler"),
            "falha em y.epub ao ler"
        );
        assert_eq!(r("copiando \\\\srv\\share\\z.pdf."), "copiando z.pdf.");
        assert_eq!(r("path=/srv/lib/a b.epub,ok"), "path=a b.epub,ok");
        assert_eq!(r("lendo ~/Livros/k.mobi"), "lendo k.mobi");
        assert_eq!(r("http://example.com/a/b ok"), "http://example.com/a/b ok");
        assert_eq!(r("AC/DC 50% done"), "DC 50% done");
        assert_eq!(r("/"), "<redacted>");
    }

    #[test]
    fn structured_paths_use_posix_and_windows_separators() {
        let p = super::PathRedactor { redact: true };
        assert_eq!(p.path_str("C:\\Users\\u\\Livros\\a.epub"), "a.epub");
        assert_eq!(p.path_str("\\\\srv\\share\\Equipe A\\b.epub"), "b.epub");
        assert_eq!(p.path_str("/srv/lib/c.epub"), "c.epub");
        assert_eq!(p.path_str("C:\\Dados\\"), "Dados");
        assert_eq!(p.path_str("C:"), "<redacted>");
        assert_eq!(p.path_str("C:\\"), "<redacted>");
        assert_eq!(p.path_str(""), "<redacted>");
        let open = super::PathRedactor { redact: false };
        assert_eq!(open.path_str("C:\\Users\\a.epub"), "C:\\Users\\a.epub");
    }

    #[test]
    fn paths_with_spaces_keep_no_directory_component() {
        assert_eq!(r("/srv/Equipe A/reservado/livro.epub"), "livro.epub");
        assert_eq!(
            r("erro: '/srv/Equipe A/reservado/livro.epub' (errno 2)"),
            "erro: 'livro.epub' (errno 2)"
        );
        assert_eq!(r("A/reservado/livro.epub"), "livro.epub");
        assert_eq!(r("C:\\Dados Equipe\\Pasta X\\l.pdf falhou"), "l.pdf falhou");
        assert_eq!(r("/srv/Pasta Um Dois/x.epub"), "x.epub");
        for t in [
            "/srv/Equipe A/reservado/livro.epub",
            "Processando /mnt/Livros Antigos/Sub Pasta/a b.pdf agora",
        ] {
            let out = r(t);
            for dir in [
                "srv",
                "Equipe",
                "reservado",
                "mnt",
                "Livros",
                "Antigos",
                "Sub",
                "Pasta",
            ] {
                assert!(!out.contains(dir), "{t:?} -> {out:?} leaks {dir}");
            }
        }
    }
}

#[cfg(test)]
mod source_pin_mapping_tests {
    use super::{ApiError, PortError, RuntimeError, StatusCode};

    /// Security (fix14 review, condition 5): both ways an unpinnable source surfaces (the port
    /// error of a helper, `:437`; the runtime error of the ingestion, `:458`) answer `500` whose
    /// body carries only the code (no path, no OS text).
    #[test]
    fn source_pin_unavailable_is_500_with_the_code_only() {
        for err in [
            ApiError::from(PortError::SourcePinUnavailable),
            ApiError::from(RuntimeError::SourcePinUnavailable),
        ] {
            assert_eq!(err.status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(err.detail, "E_SOURCE_PIN_UNAVAILABLE");
            assert_eq!(err.www_authenticate, None);
        }
    }
}
