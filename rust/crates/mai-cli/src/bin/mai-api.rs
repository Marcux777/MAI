use clap::Parser;
#[derive(Parser)]
struct Args {
    #[arg(long)]
    host: Option<String>,
    #[arg(long)]
    port: Option<u16>,
    /// N16.3: adopt this inherited listening socket (no bind of our own); exclusive with
    /// `--host`/`--port`.
    #[arg(long)]
    listen_fd: Option<i32>,
}
fn main() {
    // N16.4: first, before threads, `.env` or any descriptor is opened.
    mai_cli::protect_process_or_exit();
    let args = Args::parse();
    // N16.3: adopted before the runtime opens descriptors, so the number can only be inherited.
    let inherited = args.listen_fd.map(|fd| {
        mai_cli::listen_fd::adopt(fd, args.host.is_some() || args.port.is_some()).unwrap_or_else(
            |e| {
                mai_cli::log_event("ERROR", e.event());
                std::process::exit(2);
            },
        )
    });
    let result = (|| -> Result<(), mai_cli::Error> {
        mai_cli::bootstrap()?;
        let rt = tokio::runtime::Runtime::new()?;
        rt.block_on(run(args, inherited))
    })();
    mai_cli::finish(result);
}
async fn run(args: Args, inherited: Option<std::net::TcpListener>) -> Result<(), mai_cli::Error> {
    let mut cfg = mai_api::config::ApiConfig::from_env();
    if let Some(listener) = inherited {
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let addr = listener.local_addr()?;
        cfg.api_host = addr.ip().to_string();
        cfg.api_port = addr.port();
        return mai_cli::serve_on(cfg, listener).await;
    }
    if let Some(host) = args.host {
        cfg.api_host = host;
    }
    if let Some(port) = args.port {
        cfg.api_port = port;
    }
    mai_cli::serve(cfg).await
}
