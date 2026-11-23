use clap::Parser;
#[derive(Parser)]
struct Args {
    #[arg(long)]
    schema: Option<std::path::PathBuf>,
}
fn main() {
    mai_cli::finish(run());
}
fn run() -> Result<(), mai_cli::Error> {
    mai_cli::bootstrap()?;
    let args = Args::parse();
    let schema = args.schema.map(std::fs::read_to_string).transpose()?;
    let cfg = mai_api::config::ApiConfig::from_env();
    let pool = mai_cli::pool(&cfg)?;
    if let Some(schema) = schema {
        pool.write_immediate(|conn| {
            conn.execute_batch(&schema)
                .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
        })?;
    }
    println!("Banco inicializado");
    Ok(())
}
