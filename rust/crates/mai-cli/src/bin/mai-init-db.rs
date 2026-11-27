//! `mai-init-db` (spec §A0):
//! - `--create`: creates the database at `MAI_DB_PATH` (`O_CREAT|O_EXCL`, `0600`; never an
//!   existing file) and applies the schema;
//! - `--check`: read-only inspection BY COPY (no lock, the original is never opened by SQLite);
//!   prints identity, `needs`, counts (no titles, no path) and the authorization token;
//! - `--schema <file>`: external SQL, read ONCE (the same bytes are hashed and executed). On the
//!   file `--create` just made it runs without authorization; on an existing database it is a
//!   structural change (`needs` gets `sql_externo:<sha256>`, the token binds that hash) and runs
//!   after the verified backup; with `--check` it is only hashed, never executed.
//! - without flags: opens the existing database (migrating it only with authorization).
use clap::Parser;
#[derive(Parser)]
struct Args {
    #[arg(long)]
    schema: Option<std::path::PathBuf>,
    #[arg(long, conflicts_with = "check")]
    create: bool,
    #[arg(long)]
    check: bool,
}
fn main() {
    mai_cli::finish(run());
}
fn run() -> Result<(), mai_cli::Error> {
    mai_cli::bootstrap()?;
    let args = Args::parse();
    let schema = args.schema.map(std::fs::read).transpose()?;
    let cfg = mai_api::config::ApiConfig::from_env();
    if args.check {
        let report = mai_runtime::catalog::check(&cfg.db_path, schema.as_deref())?;
        println!("identity {}", report.identity.token_part());
        println!("needs {}", report.needs.len());
        for need in &report.needs {
            println!("need {need}");
        }
        for (table, count) in &report.counts {
            println!("count {table} {count}");
        }
        println!("token {}", report.token);
        println!("Feche o app antigo (Python) antes de autorizar: MAI_AUTHORIZE_DB_UPGRADE=<token> e MAI_BACKUP_DIR=<pasta absoluta>.");
        return Ok(());
    }
    let mut req = mai_runtime::catalog::OpenRequest::from_env(cfg.db_path.clone());
    req.create = args.create;
    req.external_sql = schema;
    req.readers = 1;
    let catalog = mai_runtime::catalog::open(&req)?;
    if catalog.backup.is_some() {
        mai_cli::log_event("INFO", "db_backup_verified");
        mai_cli::log_event("INFO", "db_upgraded");
    }
    println!("Banco inicializado");
    Ok(())
}
