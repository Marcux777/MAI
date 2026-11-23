use clap::Parser;
use std::path::PathBuf;
#[derive(Parser)]
struct Args {
    paths: Vec<PathBuf>,
    #[arg(long)]
    watch: bool,
    #[arg(long)]
    google_key: Option<String>,
}
fn main() {
    mai_cli::finish(run());
}
fn run() -> Result<(), mai_cli::Error> {
    mai_cli::bootstrap()?;
    let args = Args::parse();
    if let Some(key) = args.google_key {
        std::env::set_var("MAI_GOOGLE_BOOKS_KEY", key);
    }
    let cfg = mai_api::config::ApiConfig::from_env();
    let paths = if args.paths.is_empty() {
        cfg.watch_paths.clone()
    } else {
        args.paths
    };
    let paths = paths
        .into_iter()
        .map(mai_cli::absolute_path)
        .collect::<Result<Vec<_>, _>>()?;
    if paths.is_empty() {
        return Err("Nenhum caminho informado".into());
    }
    let pool = mai_cli::pool(&cfg)?;
    let roots = cfg.build_authorized_roots();
    // N3: ingestion in a secondary process must exclude (and be excluded by) the owner of the
    // DB lock (mai-api / mai-organize apply|rollback); a live owner is refused explicitly.
    let _flock = mai_cli::exclusive_worker_lock(&pool)?;
    mai_runtime::organizer::boot_reconcile(&pool, &roots, None)?;
    let lock = mai_runtime::OperationLock::new();
    let ext = mai_extract::LocalFileExtractor::default();
    let providers = mai_cli::providers();
    let refs: Vec<_> = providers.iter().map(|p| p.as_ref()).collect();
    for path in &paths {
        let files = if path.is_dir() {
            mai_runtime::ingest::scan_directory_in_roots(&roots, path)?
        } else {
            vec![path.clone()]
        };
        for file in files {
            mai_runtime::ingest::ingest_file_blocking(
                &pool, &roots, &lock, &ext, &refs, &file, None,
            )?;
        }
    }
    if args.watch {
        let rt = tokio::runtime::Runtime::new()?;
        let _entered = rt.enter();
        let watcher = mai_runtime::WatcherManager::new(
            std::time::Duration::from_millis(250),
            std::sync::Arc::new(move |path| {
                let refs: Vec<_> = providers.iter().map(|p| p.as_ref()).collect();
                if let Err(error) = mai_runtime::ingest::ingest_file_blocking(
                    &pool, &roots, &lock, &ext, &refs, &path, None,
                ) {
                    let _ = error;
                    mai_cli::log_event("ERROR", "watch_ingest_failed");
                }
            }),
            None,
        );
        watcher.start(&paths, &cfg.build_authorized_roots())?;
        rt.block_on(tokio::signal::ctrl_c())?;
        watcher.stop();
    }
    Ok(())
}
