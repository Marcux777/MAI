use clap::{Parser, Subcommand};
use mai_core::{
    ports::BookRepository,
    social::{parse_goodreads_csv, GoodreadsSyncOptions},
};
#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    provider: Provider,
}
#[derive(Subcommand)]
enum Provider {
    Goodreads {
        #[command(subcommand)]
        command: Command,
    },
}
#[derive(Subcommand)]
enum Command {
    Import {
        csv: std::path::PathBuf,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        skip_missing: bool,
        #[arg(long)]
        no_read_status: bool,
        #[arg(long)]
        force_read_status: bool,
        #[arg(long)]
        no_rating: bool,
        #[arg(long)]
        overwrite_rating: bool,
        #[arg(long)]
        no_tags: bool,
        #[arg(long)]
        include_bookshelves: bool,
        #[arg(long)]
        tag_prefix: Option<String>,
        #[arg(long)]
        no_identifiers: bool,
    },
}
fn main() {
    mai_cli::finish(run());
}
fn run() -> Result<(), mai_cli::Error> {
    mai_cli::bootstrap()?;
    let Provider::Goodreads {
        command:
            Command::Import {
                csv,
                dry_run,
                skip_missing,
                no_read_status,
                force_read_status,
                no_rating,
                overwrite_rating,
                no_tags,
                include_bookshelves,
                tag_prefix,
                no_identifiers,
            },
    } = Args::parse().provider;
    let cfg = mai_api::config::ApiConfig::from_env();
    let bytes = std::fs::read(csv)?;
    if bytes.len() > cfg.max_csv_bytes {
        return Err("CSV excede limite máximo".into());
    }
    let rows = parse_goodreads_csv(&bytes)?;
    let pool = mai_cli::pool(&cfg)?;
    let result = mai_db::SqliteBookRepository::new(&pool).sync_goodreads(
        &rows,
        &GoodreadsSyncOptions {
            create_missing: !skip_missing,
            apply_read_status: !no_read_status,
            force_read_status,
            apply_rating: !no_rating,
            overwrite_rating,
            apply_tags: !no_tags,
            include_bookshelves,
            tag_prefix,
            apply_identifiers: !no_identifiers,
            dry_run,
        },
    )?;
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
