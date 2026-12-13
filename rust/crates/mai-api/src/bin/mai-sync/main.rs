//! Instância independente do catálogo privado. Não montar no router da API da biblioteca.
mod store;
use axum::{
    body::Body,
    extract::{Path, Request, State},
    http::{header, StatusCode as Code},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Semaphore;
const LOCAL: &str = "127.0.0.1:47831";
#[derive(Clone)]
struct Site {
    root: PathBuf,
    origin: String,
    slots: Arc<Semaphore>,
}
async fn guard(State(site): State<Site>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let host = site.origin.split_once("://").unwrap().1;
    if headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(host)
        || headers
            .get(header::ORIGIN)
            .is_some_and(|v| v.as_bytes() != site.origin.as_bytes())
    {
        return Code::FORBIDDEN.into_response();
    }
    let mut response = next.run(req).await;
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    h.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    h.insert(header::CONTENT_SECURITY_POLICY,"default-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'; connect-src 'self'; img-src 'self' data:; worker-src 'self'".parse().unwrap());
    response
}
async fn handle(
    State(site): State<Site>,
    Path(action): Path<String>,
    req: Request,
) -> Result<Response, Code> {
    let permit = site
        .slots
        .try_acquire_owned()
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|s| s.len() == 101)
        .ok_or(Code::UNAUTHORIZED)?
        .to_owned();
    let input = tokio::time::timeout(
        Duration::from_secs(30),
        axum::body::to_bytes(req.into_body(), store::MAX),
    )
    .await
    .map_err(|_| Code::REQUEST_TIMEOUT)?
    .map_err(|_| Code::PAYLOAD_TOO_LARGE)?;
    let bytes = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let data = store::execute(site.root, &token, &action, &input)?;
        serde_json::to_vec(&data).map_err(|_| Code::INTERNAL_SERVER_ERROR)
    })
    .await
    .map_err(|_| Code::INTERNAL_SERVER_ERROR)??;
    Ok((
        [(header::CONTENT_TYPE, "application/json")],
        Body::from(bytes),
    )
        .into_response())
}
fn router(site: Site) -> Router {
    macro_rules! asset {
        ($file:literal,$mime:literal) => {
            get(|| async {
                (
                    [(header::CONTENT_TYPE, $mime)],
                    include_str!(concat!("mobile/", $file)),
                )
            })
        };
    }
    Router::new()
        .route("/", asset!("index.html", "text/html; charset=utf-8"))
        .route(
            "/app.js",
            asset!("app.js", "text/javascript; charset=utf-8"),
        )
        .route(
            "/local.js",
            asset!("local.js", "text/javascript; charset=utf-8"),
        )
        .route("/sw.js", asset!("sw.js", "text/javascript; charset=utf-8"))
        .route("/app.css", asset!("app.css", "text/css"))
        .route("/icon.svg", asset!("icon.svg", "image/svg+xml"))
        .route(
            "/manifest.webmanifest",
            asset!("manifest.webmanifest", "application/manifest+json"),
        )
        .route("/sync/{action}", post(handle))
        .layer(middleware::from_fn_with_state(site.clone(), guard))
        .with_state(site)
}
async fn run() -> Result<(), Code> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let root = PathBuf::from(args.get(1).ok_or(Code::BAD_REQUEST)?);
    match args[0].as_str() {
        "init" if args.len() == 2 => store::init(&root),
        "grant" if args.len() == 4 => {
            let (id, secret) = store::grant(&root, &args[2], &args[3])?;
            eprintln!("Concessão {id}. Guarde a credencial em local privado.");
            println!("{secret}");
            Ok(())
        }
        "revoke" if args.len() == 3 => store::revoke(&root, &args[2]),
        "serve" if (2..=3).contains(&args.len()) => {
            drop(store::lock(&root)?);
            let origin = match args.get(2) {
                Some(s)
                    if s.strip_prefix("https://")
                        .is_some_and(mai_core::plugin::valid_host) =>
                {
                    s.clone()
                }
                Some(_) => return Err(Code::BAD_REQUEST),
                None => format!("http://{LOCAL}"),
            };
            let listener = tokio::net::TcpListener::bind(LOCAL)
                .await
                .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
            eprintln!("MAI Sync em {LOCAL} para {origin}");
            axum::serve(
                listener,
                router(Site {
                    root,
                    origin,
                    slots: Arc::new(Semaphore::new(2)),
                }),
            )
            .await
            .map_err(|_| Code::INTERNAL_SERVER_ERROR)
        }
        _ => Err(Code::BAD_REQUEST),
    }
}
#[tokio::main]
async fn main() {
    if mai_runtime::protection::protect_process().is_err() {
        eprintln!("Falha ao proteger o processo.");
        std::process::exit(1)
    }
    if let Err(code) = run().await {
        eprintln!("Falha {code}. mai-sync init PASTA | grant PASTA GRUPO reader|editor | revoke PASTA ID | serve PASTA [https://dominio]");
        std::process::exit(1)
    }
}
