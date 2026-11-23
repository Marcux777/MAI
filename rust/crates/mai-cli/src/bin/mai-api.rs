use clap::Parser;
#[derive(Parser)]
struct Args {
    #[arg(long)]
    host: Option<String>,
    #[arg(long)]
    port: Option<u16>,
}
fn main() {
    let result = (|| -> Result<(), mai_cli::Error> {
        mai_cli::bootstrap()?;
        let rt = tokio::runtime::Runtime::new()?;
        rt.block_on(run())
    })();
    mai_cli::finish(result);
}
async fn run() -> Result<(), mai_cli::Error> {
    let args = Args::parse();
    let mut cfg = mai_api::config::ApiConfig::from_env();
    if let Some(host) = args.host {
        cfg.api_host = host;
    }
    if let Some(port) = args.port {
        cfg.api_port = port;
    }
    mai_cli::serve(cfg).await
}
