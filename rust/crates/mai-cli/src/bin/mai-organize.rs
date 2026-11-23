use clap::{Parser, Subcommand};
use mai_core::ports::OrganizeStore;
#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Preview {
        #[arg(long)]
        root: Option<std::path::PathBuf>,
        #[arg(long)]
        template: Option<String>,
        #[arg(long, num_args=0..)]
        editions: Option<Vec<i64>>,
        #[arg(long, default_value_t = 20)]
        sample: usize,
    },
    Apply {
        manifest_id: i64,
        #[arg(long, num_args=0..)]
        status: Option<Vec<String>>,
    },
    Rollback {
        manifest_id: i64,
    },
    Inspect {
        manifest_id: i64,
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
}
// `preview` and `inspect` do not take the worker lock: they only read the catalogue and insert a
// new `preview` manifest; apply/rollback (which move files) do.
fn main() {
    mai_cli::finish(run());
}
fn run() -> Result<(), mai_cli::Error> {
    mai_cli::bootstrap()?;
    let args = Args::parse();
    let cfg = mai_api::config::ApiConfig::from_env();
    let pool = mai_cli::pool(&cfg)?;
    let roots = cfg.build_authorized_roots();
    let lock = mai_runtime::OperationLock::new();
    match args.command {
        Command::Preview {
            root,
            template,
            editions,
            sample,
        } => {
            let root = root
                .or_else(|| cfg.watch_paths.first().cloned())
                .unwrap_or(std::env::current_dir()?);
            let root = mai_cli::absolute_path(root)?;
            let (manifest, ops, summary) = mai_runtime::organizer::preview_manifest(
                &pool,
                &roots,
                &root,
                template.as_deref().or(Some(&cfg.organizer_template)),
                editions.as_deref(),
            )?;
            println!("Manifesto #{}: {:?}", manifest.id, summary);
            for op in ops.iter().take(sample) {
                println!("{}", serde_json::to_string(op)?);
            }
        }
        Command::Apply {
            manifest_id,
            status,
        } => {
            let _flock = mai_cli::exclusive_worker_lock(&pool)?;
            mai_runtime::organizer::boot_reconcile(&pool, &roots, None)?;
            let refs = status
                .as_ref()
                .map(|v| v.iter().map(String::as_str).collect::<Vec<_>>());
            println!(
                "{:?}",
                mai_runtime::organizer::apply_manifest(
                    &pool,
                    &roots,
                    &lock,
                    None,
                    manifest_id,
                    refs.as_deref()
                )?
            );
        }
        Command::Rollback { manifest_id } => {
            let _flock = mai_cli::exclusive_worker_lock(&pool)?;
            mai_runtime::organizer::boot_reconcile(&pool, &roots, None)?;
            println!(
                "{:?}",
                mai_runtime::organizer::rollback_manifest(&pool, &roots, &lock, None, manifest_id)?
            )
        }
        Command::Inspect {
            manifest_id,
            status,
            limit,
            offset,
        } => {
            let (manifest, ops) = mai_db::organize::SqliteOrganizeStore::new(&pool)
                .get_manifest(manifest_id)?
                .ok_or("Manifesto não encontrado")?;
            println!("{}", serde_json::to_string(&manifest)?);
            for op in ops
                .iter()
                .filter(|op| status.as_ref().is_none_or(|s| &op.status == s))
                .skip(offset)
                .take(limit)
            {
                println!("{}", serde_json::to_string(op)?);
            }
        }
    }
    Ok(())
}
