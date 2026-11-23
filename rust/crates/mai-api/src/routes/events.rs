use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Query, State, WebSocketUpgrade};
use axum::response::IntoResponse;

use mai_core::domain::RuntimeStatusSnapshot;
use mai_db::tasks::SqliteTaskStore;

use crate::middleware::RequireAdminAuth;
use crate::security::ApiError;
use crate::state::AppState;

struct WsConnGuard {
    counter: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Drop for WsConnGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

pub async fn ws_status(
    _auth: RequireAdminAuth,
    Query(query): Query<std::collections::HashMap<String, String>>,
    State(state): State<AppState>,
    ws: WebSocketUpgrade,
) -> Result<impl IntoResponse, ApiError> {
    // Reject ?token= in query string (REQ10/14)
    if query.contains_key("token") {
        return Err(ApiError::unauthorized());
    }

    let current = state.ws_connections.fetch_add(1, Ordering::SeqCst);
    if current >= state.cfg.ws_max_connections {
        state.ws_connections.fetch_sub(1, Ordering::SeqCst);
        return Err(ApiError::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "Limite de conexões WebSocket atingido",
        ));
    }

    let guard = WsConnGuard {
        counter: state.ws_connections.clone(),
    };
    Ok(ws.on_upgrade(move |socket| handle_ws(socket, state, guard)))
}

/// S-G: a send that does not complete within `deadline` (consumer stopped reading) counts as a
/// failure, so the loop ends and the connection slot is released.
async fn within_deadline<F, E>(fut: F, deadline: Duration) -> bool
where
    F: std::future::Future<Output = Result<(), E>>,
{
    matches!(tokio::time::timeout(deadline, fut).await, Ok(Ok(())))
}

async fn handle_ws(mut socket: WebSocket, state: AppState, _guard: WsConnGuard) {
    let mut rx = state.task_queue.subscribe_status();
    let mut ticker = tokio::time::interval(Duration::from_secs(2));
    let deadline = state.cfg.ws_send_timeout;

    loop {
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                    _ => {},
                }
            }
            _ = ticker.tick() => {
                let pool = state.pool.clone();
                let watcher_status = state
                    .watcher
                    .as_ref()
                    .map(|w| w.status_str().to_string())
                    .unwrap_or_else(|| "stopped".to_string());
                let (queue, running) = tokio::task::spawn_blocking(move || {
                    SqliteTaskStore::new(&pool).counts().unwrap_or((0, 0))
                })
                .await
                .unwrap_or((0, 0));

                let snap = RuntimeStatusSnapshot {
                    watcher: watcher_status,
                    queue,
                    running,
                    last_ingest: None,
                    event: None,
                };
                let Ok(text) = serde_json::to_string(&snap) else {
                    break;
                };
                if !within_deadline(socket.send(Message::Text(text.into())), deadline).await {
                    break;
                }
            }
            msg = rx.recv() => {
                match msg {
                    Ok(snap) => {
                        let Ok(text) = serde_json::to_string(&snap) else {
                            break;
                        };
                        if !within_deadline(socket.send(Message::Text(text.into())), deadline).await {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_send_that_never_completes_is_cut_at_the_deadline() {
        let stuck = std::future::pending::<Result<(), ()>>();
        assert!(!within_deadline(stuck, Duration::from_millis(80)).await);
        assert!(within_deadline(async { Ok::<(), ()>(()) }, Duration::from_millis(80)).await);
        assert!(!within_deadline(async { Err::<(), ()>(()) }, Duration::from_millis(80)).await);
    }
}
