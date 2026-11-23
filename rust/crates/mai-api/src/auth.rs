use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::config::ApiConfig;

pub const MAX_AUTH_HEADER_BYTES: usize = 4096;
pub const MAX_USERNAME_BYTES: usize = 256;
pub const MAX_PASSWORD_BYTES: usize = 1024;

const WEAK_DENYLIST: &[&str] = &[
    "mai",
    "mai-local-token",
    "admin",
    "administrator",
    "password",
    "changeme",
    "default",
    "opds",
    "ebooks",
    "library",
    "secret",
    "token",
    "123456789012",
    "qwertyuiopas",
    "00000000000000000000000000000000",
];

pub fn is_loopback_addrs(addrs: &[SocketAddr]) -> bool {
    !addrs.is_empty() && addrs.iter().all(|a| a.ip().is_loopback())
}

pub fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(input);
    let res = h.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&res);
    out
}

/// Constant-time credential pair comparison without short-circuiting.
pub fn ct_verify_pair(
    expected_user_hash: &[u8; 32],
    expected_pass_hash: &[u8; 32],
    user: &str,
    pass: &str,
) -> bool {
    let uh = sha256_bytes(user.as_bytes());
    let ph = sha256_bytes(pass.as_bytes());
    let user_ok = uh.ct_eq(expected_user_hash);
    let pass_ok = ph.ct_eq(expected_pass_hash);
    bool::from(user_ok & pass_ok)
}

pub fn ct_verify_single(expected_hash: &[u8; 32], provided: &str) -> bool {
    let ph = sha256_bytes(provided.as_bytes());
    bool::from(ph.ct_eq(expected_hash))
}

fn shannon_entropy(s: &str) -> f64 {
    let len = s.chars().count();
    if len == 0 {
        return 0.0;
    }
    let mut counts: HashMap<char, usize> = HashMap::new();
    for ch in s.chars() {
        *counts.entry(ch).or_insert(0) += 1;
    }
    let n = len as f64;
    let mut h = 0.0;
    for &c in counts.values() {
        let p = (c as f64) / n;
        h -= p * p.log2();
    }
    h
}

fn is_trivial_cyclic(s: &str) -> bool {
    let bytes = s.as_bytes();
    let n = bytes.len();
    for period in 1..=(n / 2).min(16) {
        if bytes
            .iter()
            .enumerate()
            .all(|(i, b)| *b == bytes[i % period])
        {
            return true;
        }
    }
    false
}

fn is_trivial_monotonic_run(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 6 {
        return false;
    }
    let mut asc = true;
    let mut desc = true;
    for w in bytes.windows(2) {
        if w[1] != w[0].wrapping_add(1) {
            asc = false;
        }
        if w[1].wrapping_add(1) != w[0] {
            desc = false;
        }
    }
    asc || desc
}

pub fn validate_api_token_entropy(token: &str) -> Result<(), String> {
    if token.is_empty() {
        return Err("MAI_API_TOKEN não pode ser vazio".to_string());
    }
    if token.chars().any(|c| c.is_whitespace()) {
        return Err("MAI_API_TOKEN não pode conter espaços em branco".to_string());
    }
    let lower = token.to_ascii_lowercase();
    if WEAK_DENYLIST.contains(&lower.as_str()) {
        return Err("MAI_API_TOKEN coincide com padrão fraco conhecido".to_string());
    }
    if token.len() < 32 {
        return Err("MAI_API_TOKEN deve ter pelo menos 32 caracteres".to_string());
    }
    let distinct: HashSet<char> = token.chars().collect();
    if distinct.len() < 10 {
        return Err("MAI_API_TOKEN possui poucos caracteres distintos (< 10)".to_string());
    }
    if is_trivial_cyclic(token) || is_trivial_monotonic_run(token) {
        return Err("MAI_API_TOKEN possui padrão cíclico ou sequencial trivial".to_string());
    }
    let is_hex = token.chars().all(|c| c.is_ascii_hexdigit());
    let h = shannon_entropy(token);
    let min_h = if is_hex { 3.2 } else { 3.0 };
    if h < min_h {
        return Err(format!(
            "MAI_API_TOKEN possui entropia de Shannon insuficiente ({h:.2} < {min_h:.1})"
        ));
    }
    Ok(())
}

pub fn is_strong_network_password(pw: &str, username: &str) -> bool {
    if pw.chars().count() < 12 || pw.len() > MAX_PASSWORD_BYTES {
        return false;
    }
    if pw.trim().is_empty() {
        return false;
    }
    let lower_pw = pw.to_ascii_lowercase();
    let lower_user = username.trim().to_ascii_lowercase();
    if !lower_user.is_empty()
        && (lower_pw == lower_user || (lower_user.len() >= 3 && lower_pw.contains(&lower_user)))
    {
        return false;
    }
    if WEAK_DENYLIST.contains(&lower_pw.as_str()) {
        return false;
    }
    let distinct: HashSet<char> = pw.chars().collect();
    if distinct.len() < 5 {
        return false;
    }
    if is_trivial_cyclic(pw) || is_trivial_monotonic_run(pw) {
        return false;
    }
    true
}

fn generate_csprng_token_hex32() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthProfile {
    LoopbackDefault,
    LoopbackManaged,
    Network,
}

pub struct AuthState {
    pub profile: AuthProfile,
    pub is_network_profile: bool,
    pub api_token: String,
    api_token_hash: [u8; 32],
    admin_user_hash: [u8; 32],
    admin_pass_hash: Option<[u8; 32]>,
    pub admin_username: String,
    pub login_enabled: bool,
    opds_user_hash: Option<[u8; 32]>,
    opds_pass_hash: Option<[u8; 32]>,
    opds_fallback_to_admin_on_loopback: bool,
    failures: Mutex<HashMap<String, (u32, Instant)>>,
}

/// Private (RFC 1918 / ULA / link-local) or unspecified (container bridge) addresses.
pub fn is_private_or_unspecified(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_unspecified(),
        std::net::IpAddr::V6(v6) => {
            v6.is_unspecified()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

impl AuthState {
    pub fn from_boot(cfg: &ApiConfig, bound_addrs: &[SocketAddr]) -> Result<Self, String> {
        let is_loopback_listener = is_loopback_addrs(bound_addrs);
        let is_network_profile = !is_loopback_listener || cfg.behind_tls_proxy;

        // S-C (spec :309): the server speaks plain HTTP, so `MAI_BEHIND_TLS_PROXY=1` is only
        // valid with the upstream bound to loopback (unreachable from the network). Otherwise
        // the operator would believe credentials travel encrypted while the listener is exposed.
        if !is_loopback_listener && cfg.behind_tls_proxy {
            eprintln!(
                "{}",
                serde_json::json!({"level":"ERROR", "event":"tls_proxy_requires_loopback_listener"})
            );
            return Err(
                "MAI_BEHIND_TLS_PROXY=1 exige listener em loopback (o servidor fala HTTP puro; o proxy TLS deve alcançá-lo apenas por 127.0.0.1/::1)"
                    .to_string(),
            );
        }
        if !is_loopback_listener
            && !cfg.behind_tls_proxy
            && !cfg.allow_insecure_private_network_http
        {
            return Err(
                "Recusando boot em listener não-loopback sem TLS proxy (defina MAI_BEHIND_TLS_PROXY=1 ou MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP=1 para rede privada)"
                    .to_string(),
            );
        }
        // The private-network exception is validated on its own: a specific PUBLIC address bound
        // with plain HTTP is never covered by "private bridge/dev network".
        if !is_loopback_listener
            && !cfg.behind_tls_proxy
            && cfg.allow_insecure_private_network_http
            && !bound_addrs
                .iter()
                .all(|a| is_private_or_unspecified(a.ip()))
        {
            eprintln!(
                "{}",
                serde_json::json!({"level":"ERROR", "event":"insecure_http_requires_private_bind"})
            );
            return Err(
                "MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP=1 só vale para bind privado (RFC 1918/ULA/link-local) ou não especificado de bridge"
                    .to_string(),
            );
        }
        if !is_loopback_listener && !cfg.behind_tls_proxy && cfg.allow_insecure_private_network_http
        {
            eprintln!(
                "{}",
                serde_json::json!({"level":"WARN", "event":"insecure_private_network_http"})
            );
        }

        if is_network_profile && cfg.allow_unrestricted_delete_disk {
            return Err(
                "MAI_ALLOW_UNRESTRICTED_DELETE_DISK é estritamente proibido no perfil de rede"
                    .to_string(),
            );
        }

        let has_explicit_token = cfg.api_token_env.is_some();
        let api_token = match &cfg.api_token_env {
            Some(tok) => {
                validate_api_token_entropy(tok)?;
                tok.clone()
            }
            None => generate_csprng_token_hex32(),
        };
        let api_token_hash = sha256_bytes(api_token.as_bytes());

        let profile = if is_network_profile {
            AuthProfile::Network
        } else if cfg.require_auth_loopback {
            AuthProfile::LoopbackManaged
        } else {
            AuthProfile::LoopbackDefault
        };

        // Admin password handling
        let (login_enabled, admin_pass_hash) = match profile {
            AuthProfile::LoopbackDefault => {
                let pw = cfg.admin_password_env.as_deref().unwrap_or("mai");
                (true, Some(sha256_bytes(pw.as_bytes())))
            }
            AuthProfile::LoopbackManaged => {
                if let Some(ref pw) = cfg.admin_password_env {
                    if is_strong_network_password(pw, &cfg.admin_username) {
                        (true, Some(sha256_bytes(pw.as_bytes())))
                    } else {
                        (false, None)
                    }
                } else {
                    (false, None)
                }
            }
            AuthProfile::Network => {
                let strong_pw = cfg
                    .admin_password_env
                    .as_deref()
                    .filter(|pw| is_strong_network_password(pw, &cfg.admin_username));
                if strong_pw.is_none() && !has_explicit_token {
                    return Err(
                        "Perfil de rede requer MAI_ADMIN_PASSWORD forte ou MAI_API_TOKEN válido"
                            .to_string(),
                    );
                }
                match strong_pw {
                    Some(pw) => (true, Some(sha256_bytes(pw.as_bytes()))),
                    None => (false, None),
                }
            }
        };

        // OPDS credentials handling & collision checks
        let (opds_user_hash, opds_pass_hash) = match (
            &cfg.opds_username_env,
            &cfg.opds_password_env,
        ) {
            (Some(ou), Some(op)) => {
                if is_network_profile && !is_strong_network_password(op, ou) {
                    return Err(
                        "MAI_OPDS_PASSWORD não satisfaz política forte para perfil de rede"
                            .to_string(),
                    );
                }
                let ou_hash = sha256_bytes(ou.as_bytes());
                let op_hash = sha256_bytes(op.as_bytes());
                let au_hash = sha256_bytes(cfg.admin_username.as_bytes());
                let ap_raw = cfg.admin_password_env.as_deref().unwrap_or("mai");
                let ap_hash = sha256_bytes(ap_raw.as_bytes());

                let same_user = bool::from(ou_hash.ct_eq(&au_hash));
                let same_pass = bool::from(op_hash.ct_eq(&ap_hash));

                if same_user && same_pass {
                    return Err("Credenciais OPDS e Admin não podem coincidir".to_string());
                }
                if is_network_profile && same_pass {
                    return Err(
                        "MAI_OPDS_PASSWORD não pode coincidir com MAI_ADMIN_PASSWORD no perfil de rede"
                            .to_string(),
                    );
                }

                (Some(ou_hash), Some(op_hash))
            }
            (None, Some(op)) => {
                if is_network_profile || !op.is_empty() {
                    return Err("MAI_OPDS_PASSWORD definida sem MAI_OPDS_USERNAME".to_string());
                }
                (None, None)
            }
            (Some(_), None) => {
                if is_network_profile {
                    // Fail-closed: Basic disabled in OPDS
                    (None, None)
                } else {
                    (None, None)
                }
            }
            (None, None) => (None, None),
        };

        let opds_fallback_to_admin_on_loopback = !is_network_profile && opds_user_hash.is_none();

        Ok(Self {
            profile,
            is_network_profile,
            api_token,
            api_token_hash,
            admin_user_hash: sha256_bytes(cfg.admin_username.as_bytes()),
            admin_pass_hash,
            admin_username: cfg.admin_username.clone(),
            login_enabled,
            opds_user_hash,
            opds_pass_hash,
            opds_fallback_to_admin_on_loopback,
            failures: Mutex::new(HashMap::new()),
        })
    }

    pub fn rate_limited(&self, key: &str) -> bool {
        let mut guard = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if let Some((count, last)) = guard.get(key) {
            if now.duration_since(*last) > Duration::from_secs(5) {
                guard.remove(key);
                return false;
            }
            if *count >= 10 {
                return true;
            }
        }
        false
    }

    pub fn record_failure(&self, key: &str) {
        let mut guard = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let entry = guard.entry(key.to_string()).or_insert((0, now));
        if now.duration_since(entry.1) > Duration::from_secs(5) {
            *entry = (1, now);
        } else {
            if entry.0 < 10 {
                entry.0 += 1;
                entry.1 = now;
            }
        }
    }

    pub fn clear_failures(&self, key: &str) {
        if let Ok(mut guard) = self.failures.lock() {
            guard.remove(key);
        }
    }

    pub fn verify_login(&self, user: &str, pass: &str) -> bool {
        if !self.login_enabled || user.len() > MAX_USERNAME_BYTES || pass.len() > MAX_PASSWORD_BYTES
        {
            return false;
        }
        let Some(ref pass_hash) = self.admin_pass_hash else {
            return false;
        };
        ct_verify_pair(&self.admin_user_hash, pass_hash, user, pass)
    }

    pub fn verify_bearer(&self, header_val: &str) -> bool {
        if header_val.len() > MAX_AUTH_HEADER_BYTES {
            return false;
        }
        let Some(token) = header_val
            .strip_prefix("Bearer ")
            .or_else(|| header_val.strip_prefix("bearer "))
        else {
            return false;
        };
        ct_verify_single(&self.api_token_hash, token.trim())
    }

    pub fn verify_opds_basic(&self, header_val: &str) -> bool {
        if header_val.len() > MAX_AUTH_HEADER_BYTES {
            return false;
        }
        let Some(b64) = header_val
            .strip_prefix("Basic ")
            .or_else(|| header_val.strip_prefix("basic "))
        else {
            return false;
        };
        use base64::Engine;
        let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) else {
            return false;
        };
        let Ok(raw) = std::str::from_utf8(&decoded) else {
            return false;
        };
        let Some((user, pass)) = raw.split_once(':') else {
            return false;
        };
        if user.len() > MAX_USERNAME_BYTES || pass.len() > MAX_PASSWORD_BYTES {
            return false;
        }
        if let (Some(ref ou), Some(ref op)) = (self.opds_user_hash, self.opds_pass_hash) {
            return ct_verify_pair(ou, op, user, pass);
        }
        if self.opds_fallback_to_admin_on_loopback {
            if let Some(ref ap) = self.admin_pass_hash {
                return ct_verify_pair(&self.admin_user_hash, ap, user, pass);
            }
        }
        false
    }
}

#[cfg(test)]
mod private_bind_tests {
    use super::is_private_or_unspecified as p;
    use std::net::IpAddr;

    #[test]
    fn only_private_or_unspecified_binds_qualify_for_the_http_exception() {
        for ok in [
            "10.1.2.3",
            "172.16.0.9",
            "192.168.1.5",
            "169.254.1.1",
            "0.0.0.0",
            "::",
            "fd12::1",
            "fe80::1",
        ] {
            assert!(p(ok.parse::<IpAddr>().unwrap()), "{ok}");
        }
        for bad in ["8.8.8.8", "203.0.113.7", "2001:db8::1", "172.32.0.1"] {
            assert!(!p(bad.parse::<IpAddr>().unwrap()), "{bad}");
        }
    }
}
