use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use mai_runtime::AuthorizedRoots;
use serde::Serialize;

#[derive(Debug, Clone)]
pub struct ApiConfig {
    pub app_name: String,
    pub debug: bool,
    pub db_path: PathBuf,
    pub upload_dir: PathBuf,
    pub watch_paths: Vec<PathBuf>,
    pub organizer_roots: Vec<PathBuf>,
    pub allowed_source_roots: Vec<PathBuf>,
    pub library_dir: Option<PathBuf>,
    pub api_host: String,
    pub api_port: u16,
    pub api_token_env: Option<String>,
    pub admin_username: String,
    pub admin_password_env: Option<String>,
    pub opds_username_env: Option<String>,
    pub opds_password_env: Option<String>,
    pub require_auth_loopback: bool,
    pub behind_tls_proxy: bool,
    pub allow_insecure_private_network_http: bool,
    pub allow_unrestricted_delete_disk: bool,
    pub expose_full_paths: bool,
    pub cors_origins: HashSet<String>,
    pub allowed_hosts: HashSet<String>,
    pub ws_max_connections: usize,
    /// Deadline for each WebSocket send; a consumer that stops reading is dropped (S-G).
    pub ws_send_timeout: Duration,
    pub max_upload_bytes: usize,
    pub max_csv_bytes: usize,
    pub max_json_bytes: usize,
    pub task_max_attempts: i32,
    pub organizer_template: String,
    pub provider_timeout_secs: f64,
    pub google_books_key: Option<String>,
    pub reading_pages_per_hour: f64,
    pub qt_theme: String,
    pub pdf_ocr_enabled: bool,
    pub pdf_ocr_lang: String,
    pub pdf_ocr_max_pages: usize,
    pub disable_watcher: bool,
    pub static_dir: Option<PathBuf>,
    pub ui_dist_dir: Option<PathBuf>,
}

fn env_bool(key: &str) -> bool {
    std::env::var(key)
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn env_opt(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_path_list(key: &str) -> Vec<PathBuf> {
    let Some(raw) = env_opt(key) else {
        return Vec::new();
    };
    let trimmed = raw.trim();
    if trimmed.starts_with('[') {
        if let Ok(items) = serde_json::from_str::<Vec<String>>(trimmed) {
            return items
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect();
        }
    }
    trimmed
        .split([',', ':'])
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn parse_string_set(key: &str) -> HashSet<String> {
    let Some(raw) = env_opt(key) else {
        return HashSet::new();
    };
    raw.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

impl ApiConfig {
    pub fn from_env() -> Self {
        // A0 (§A0 item 1): no implicit database. Empty when absent; `mai_runtime::catalog`
        // refuses it (`db_path_required`) and a relative one (`db_path_not_absolute`).
        let db_path = env_opt("MAI_DB_PATH").map(PathBuf::from).unwrap_or_default();
        let upload_dir = env_opt("MAI_UPLOAD_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("var/uploads"));
        let watch_paths = parse_path_list("MAI_WATCH_PATHS");
        let organizer_roots = parse_path_list("MAI_ORGANIZER_ROOTS");
        let allowed_source_roots = parse_path_list("MAI_ALLOWED_SOURCE_ROOTS");
        let library_dir = env_opt("MAI_LIBRARY_DIR").map(PathBuf::from);

        let api_host = env_opt("MAI_API_HOST").unwrap_or_else(|| "127.0.0.1".to_string());
        let api_port = env_opt("MAI_API_PORT")
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(8000);

        let admin_username = env_opt("MAI_ADMIN_USERNAME").unwrap_or_else(|| "mai".to_string());
        let admin_password_env = std::env::var("MAI_ADMIN_PASSWORD")
            .ok()
            .filter(|s| !s.is_empty());
        let opds_username_env = env_opt("MAI_OPDS_USERNAME");
        let opds_password_env = std::env::var("MAI_OPDS_PASSWORD")
            .ok()
            .filter(|s| !s.is_empty());

        let provider_timeout_secs = env_opt("MAI_PROVIDER_TIMEOUT")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|&v| v > 0.0)
            .unwrap_or(15.0);

        let reading_pages_per_hour = env_opt("MAI_READING_PAGES_PER_HOUR")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|&v| v > 0.0)
            .unwrap_or(40.0);

        let max_upload_bytes = env_opt("MAI_MAX_UPLOAD_BYTES")
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(536_870_912); // 512 MiB

        let max_csv_bytes = env_opt("MAI_MAX_CSV_BYTES")
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(32 * 1024 * 1024); // 32 MiB

        let ws_max_connections = env_opt("MAI_WS_MAX_CONNECTIONS")
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(32);

        let task_max_attempts = env_opt("MAI_TASK_MAX_ATTEMPTS")
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(3);

        let pdf_ocr_max_pages = env_opt("MAI_PDF_OCR_MAX_PAGES")
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(3);

        let disable_watcher = env_bool("MAI_DISABLE_WATCHER") || env_bool("DISABLE_WATCHER");

        Self {
            app_name: env_opt("MAI_APP_NAME").unwrap_or_else(|| "MAI".to_string()),
            debug: env_bool("MAI_DEBUG"),
            db_path,
            upload_dir,
            watch_paths,
            organizer_roots,
            allowed_source_roots,
            library_dir,
            api_host,
            api_port,
            api_token_env: std::env::var("MAI_API_TOKEN").ok(),
            admin_username,
            admin_password_env,
            opds_username_env,
            opds_password_env,
            require_auth_loopback: env_bool("MAI_REQUIRE_AUTH_LOOPBACK"),
            behind_tls_proxy: env_bool("MAI_BEHIND_TLS_PROXY"),
            allow_insecure_private_network_http: env_bool(
                "MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP",
            ),
            allow_unrestricted_delete_disk: env_bool("MAI_ALLOW_UNRESTRICTED_DELETE_DISK"),
            expose_full_paths: env_bool("MAI_EXPOSE_FULL_PATHS"),
            cors_origins: parse_string_set("MAI_CORS_ORIGINS"),
            allowed_hosts: parse_string_set("MAI_ALLOWED_HOSTS"),
            ws_max_connections,
            ws_send_timeout: Duration::from_millis(
                env_opt("MAI_WS_SEND_TIMEOUT_MS")
                    .and_then(|v| v.parse::<u64>().ok())
                    .filter(|&v| v > 0)
                    .unwrap_or(5_000),
            ),
            max_upload_bytes,
            max_csv_bytes,
            max_json_bytes: 2 * 1024 * 1024, // 2 MiB
            task_max_attempts,
            organizer_template: env_opt("MAI_ORGANIZER_TEMPLATE")
                .unwrap_or_else(|| "{author_last}/{title}.{ext}".to_string()),
            provider_timeout_secs,
            google_books_key: env_opt("MAI_GOOGLE_BOOKS_KEY"),
            reading_pages_per_hour,
            qt_theme: env_opt("MAI_QT_THEME").unwrap_or_else(|| "dark_teal.xml".to_string()),
            pdf_ocr_enabled: env_bool("MAI_PDF_OCR_ENABLED"),
            pdf_ocr_lang: env_opt("MAI_PDF_OCR_LANG").unwrap_or_else(|| "eng".to_string()),
            pdf_ocr_max_pages,
            disable_watcher,
            static_dir: env_opt("MAI_STATIC_DIR").map(PathBuf::from),
            ui_dist_dir: env_opt("MAI_UI_DIST_DIR").map(PathBuf::from),
        }
    }

    pub fn build_authorized_roots(&self) -> AuthorizedRoots {
        let mut source_roots = Vec::new();
        source_roots.push(self.upload_dir.clone());
        source_roots.extend(self.watch_paths.iter().cloned());
        source_roots.extend(self.allowed_source_roots.iter().cloned());

        let mut org_roots = Vec::new();
        if let Some(ref lib) = self.library_dir {
            org_roots.push(lib.clone());
        }
        org_roots.extend(self.organizer_roots.iter().cloned());

        AuthorizedRoots::new(source_roots, org_roots)
    }

    pub fn delete_disk_roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        roots.push(self.upload_dir.clone());
        roots.extend(self.watch_paths.iter().cloned());
        if let Some(ref lib) = self.library_dir {
            roots.push(lib.clone());
        }
        roots.extend(self.organizer_roots.iter().cloned());
        roots
    }

    pub fn provider_timeout(&self) -> Duration {
        Duration::from_secs_f64(self.provider_timeout_secs)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemConfigDto {
    pub db_path: String,
    pub upload_dir: String,
    pub watch_paths: Vec<String>,
    pub organizer_roots: Vec<String>,
    pub provider_timeout: f64,
    pub google_books_configured: bool,
    pub pdf_ocr_enabled: bool,
    pub pdf_ocr_lang: String,
    pub pdf_ocr_max_pages: usize,
    pub organizer_template: String,
    pub qt_theme: String,
    pub api_host: String,
    pub api_port: u16,
    pub paths_redacted: bool,
}
