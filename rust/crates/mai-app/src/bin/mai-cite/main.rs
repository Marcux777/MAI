use mai_app::{AppDirs, DesktopConfig, Library};
use std::io::Read;
fn run() -> Result<String, String> {
    let mut args = std::env::args_os().skip(1);
    let style = args
        .next()
        .and_then(|s| {
            ["abnt", "apa", "ieee", "vancouver", "chicago", "harvard"]
                .iter()
                .position(|k| s.to_str() == Some(*k))
        })
        .filter(|_| args.next().is_none())
        .ok_or("Uso: mai-cite abnt|apa|ieee|vancouver|chicago|harvard < grupos.txt")?;
    let mut request = String::new();
    std::io::stdin()
        .take(65537)
        .read_to_string(&mut request)
        .map_err(|_| "Informe chaves em UTF-8.")?;
    let dirs = AppDirs::from_lookup(|k| std::env::var(k).ok()).ok_or("HOME inválido.")?;
    let config = DesktopConfig::load(&dirs.config_file())
        .map_err(|e| e.message())?
        .library
        .ok_or("Selecione um acervo no desktop.")?;
    let lib = Library::open(&dirs, config).map_err(|e| e.message())?;
    lib.editor_citations(&request, style, &dirs.data.join("csl"))
        .map_err(|e| e.message())
}
fn main() {
    match run() {
        Ok(response) => println!("{response}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1)
        }
    }
}
