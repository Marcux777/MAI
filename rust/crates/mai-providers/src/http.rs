use std::thread;
use std::time::Duration;

use mai_core::ports::PortError;
use rand::Rng;
use reqwest::blocking::Client;
use reqwest::StatusCode;
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct HttpRetryConfig {
    pub timeout: Duration,
    pub max_retries: usize,
}

impl Default for HttpRetryConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(15),
            max_retries: 2,
        }
    }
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
    let client = Client::builder()
        .timeout(cfg.timeout)
        .user_agent("MAI/0.1 (local-first book manager)")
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
                    let val = resp
                        .json::<Value>()
                        .map_err(|e| PortError::External(format!("invalid JSON from {url}: {e}")))?;
                    return Ok(Some(val));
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
                return Err(PortError::External(format!(
                    "request failed for {url}: {err}"
                )));
            }
        }
    }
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
