//! Desenvolvimento: PNG de cada tela, em claro e escuro, com um acervo sintético numa pasta
//! temporária própria (nunca a pasta pessoal). Uso: `mai-desktop-shots <pasta de saída>`.

use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;
use mai_app::AppDirs;
use mai_desktop::{capture, App, Environment};
use mai_desktop_core::Screen;

fn main() -> Result<(), String> {
    let out = PathBuf::from(std::env::args().nth(1).ok_or("uso: mai-desktop-shots <pasta>")?);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let root = std::env::temp_dir().join(format!("mai-shots-{}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&root).map_err(|e| e.to_string())?;
    let result = run(&root, &out);
    let _ = std::fs::remove_dir_all(&root);
    result
}

fn run(root: &std::path::Path, out: &std::path::Path) -> Result<(), String> {
    let root = std::fs::canonicalize(root).map_err(|e| e.to_string())?;
    let dirs = AppDirs {
        home: root.join("home"),
        config: root.join("home/.config/MAI"),
        data: root.join("home/.local/share/MAI"),
    };
    std::fs::DirBuilder::new().mode(0o700).create(&dirs.home).map_err(|e| e.to_string())?;
    gtk::init().map_err(|e| e.to_string())?;
    let window = gtk::Window::new();
    // Pedido de tamanho (não só o padrão): a tela virtual do Broadway é menor que a página.
    window.set_size_request(1280, 1700);
    window.set_decorated(false);
    let app = App::new(
        window.clone(),
        Environment { dirs: dirs.clone(), lookup: Box::new(|_| None), google_key: None, online: false },
    );
    window.present();
    let shot = |name: &str| -> Result<(), String> {
        if !app.pump_until_settled(Duration::from_millis(900)) {
            return Err(format!("{name}: a tela não assentou"));
        }
        if let Some(error) = app.error_message() {
            return Err(format!("{name}: {error}"));
        }
        capture(app.window(), &out.join(format!("{name}.png")))?;
        println!("{name}");
        Ok(())
    };
    shot("00-escolha-escuro")?;
    let library = mai_app::fixtures::synthetic_library(&dirs).map_err(|e| e.message())?;
    let featured = library.snapshot().map_err(|e| e.message())?.books[0].id;
    app.use_library(library);
    for (dark, theme) in [(true, "escuro"), (false, "claro")] {
        app.set_dark(dark);
        for (name, screen) in [
            ("01-inicio", Screen::Home),
            ("02-biblioteca", Screen::Library),
            ("03-ficha", Screen::Book(featured)),
            ("04-descobrir", Screen::Discover),
            ("05-desafios", Screen::Challenges),
            ("06-estatisticas", Screen::Statistics),
            ("07-dados", Screen::Data),
        ] {
            app.go(screen);
            shot(&format!("{name}-{theme}"))?;
        }
    }
    Ok(())
}
