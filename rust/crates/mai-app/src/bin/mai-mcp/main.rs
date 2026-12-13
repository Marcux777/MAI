use mai_app::AppDirs;
use std::io;

fn main() -> io::Result<()> {
    let (mut allow_add, mut allow_pdf, mut attach, mut edit, mut text, mut annotations, mut organize, mut bibliography, mut notes) = (false, false, false, false, false, false, false, false, false);
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--allow-add") if !allow_add => allow_add = true,
            Some("--allow-pdf") if !allow_pdf => allow_pdf = true,
            Some("--allow-attach") if !attach => attach = true,
            Some("--allow-edit") if !edit => edit = true,
            Some("--allow-text") if !text => text = true,
            Some("--allow-annotations") if !annotations => annotations = true,
            Some("--allow-organize") if !organize => organize = true,
            Some("--allow-notes") if !notes => notes = true,
            Some("--allow-bibliography") if !bibliography => bibliography = true,
            _ => {
                eprintln!("Uso: mai-mcp [--allow-add] [--allow-pdf] [--allow-attach] [--allow-edit] [--allow-text] [--allow-annotations] [--allow-organize] [--allow-bibliography] [--allow-notes]");
                std::process::exit(2)
            }
        }
    }
    let dirs = AppDirs::from_lookup(|k| std::env::var(k).ok())
        .ok_or_else(|| io::Error::other("HOME inválido"))?;
    mai_app::mcp::serve_stdio(dirs, allow_add, allow_pdf, attach, edit, text, annotations, organize, bibliography, notes)
}
