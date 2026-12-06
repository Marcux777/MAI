//! Desenvolvimento: PNG de cada tela, em claro e escuro, com um acervo sintético numa pasta
//! temporária própria (nunca a pasta pessoal). Uso: `mai-desktop-shots <pasta de saída>`.

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;
use mai_app::update::{InstallTarget, Offer};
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

fn find(root: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if root.widget_name() == name {
        return Some(root.clone());
    }
    let mut child = root.first_child();
    while let Some(widget) = child {
        if let Some(found) = find(&widget, name) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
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
    // Atalhos dos detalhes rápidos (cartão de livro e Esc) precisam ser lidos pelo GTK.
    for keys in ["Menu|<Shift>F10", "Escape"] {
        gtk::ShortcutTrigger::parse_string(keys).ok_or(format!("atalho inválido: {keys}"))?;
    }
    let window = gtk::Window::new();
    // Pedido de tamanho (não só o padrão): a tela virtual do Broadway é menor que a página.
    window.set_size_request(1280, 1700);
    window.set_decorated(false);
    let app = App::new(
        window.clone(),
        Environment { dirs: dirs.clone(), lookup: Box::new(|_| None), google_key: None, online: false },
    );
    window.present();
    // Tamanho por captura: o Início é mais alto (o aviso de sortear fica no fim) e há uma série
    // a 900 px para conferir a janela estreita.
    let resize = |width: i32, height: i32| {
        window.set_size_request(width, height);
        window.set_default_size(width, height);
    };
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
    let screens = [
        ("01-inicio", Screen::Home),
        ("02-biblioteca", Screen::Library),
        ("03-ficha", Screen::Book(featured)),
        ("04-descobrir", Screen::Discover),
        ("05-desafios", Screen::Challenges),
        ("06-estatisticas", Screen::Statistics),
        ("07-dados", Screen::Data),
    ];
    for (dark, theme) in [(true, "escuro"), (false, "claro")] {
        app.set_dark(dark);
        for (name, screen) in screens {
            resize(1280, if screen == Screen::Home { 2500 } else { 1700 });
            app.go(screen);
            shot(&format!("{name}-{theme}"))?;
        }
        resize(1280, 1000);
        app.go(Screen::Home);
        app.quick(featured, None);
        shot(&format!("08-detalhes-rapidos-{theme}"))?;
    }
    // Foco por teclado visível: um cartão de livro e um botão, nos dois temas.
    for (dark, theme) in [(true, "escuro"), (false, "claro")] {
        app.set_dark(dark);
        resize(1280, 1000);
        app.go(Screen::Library);
        app.pump_until_settled(Duration::from_millis(300));
        window.set_focus_visible(true);
        if let Some(card) = find(window.upcast_ref(), &format!("book-{featured}")) {
            card.grab_focus();
        }
        shot(&format!("09-foco-teclado-{theme}"))?;
    }
    app.set_dark(true);
    update_card_shots(&root, out)?;
    for (name, screen) in screens {
        resize(900, if screen == Screen::Home { 2500 } else { 1700 });
        app.go(screen);
        shot(&format!("{name}-900px-escuro"))?;
    }
    Ok(())
}

/// O cartão de atualização (oferta fixa, sem rede) em português e inglês, nos dois temas.
fn update_card_shots(root: &Path, out: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("bin");
    std::fs::DirBuilder::new().mode(0o700).create(&bin).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let exe = bin.join("mai-desktop");
    std::fs::write(&exe, b"x").map_err(|e| e.to_string())?;
    let target = Arc::new(InstallTarget::open(&exe, true).map_err(|e| format!("{e:?}"))?);
    for (code, lang) in [("pt", "pt_BR.UTF-8"), ("en", "en_US.UTF-8")] {
        let dirs = AppDirs {
            home: root.join(format!("home-{code}")),
            config: root.join(format!("home-{code}/.config/MAI")),
            data: root.join(format!("home-{code}/.local/share/MAI")),
        };
        std::fs::DirBuilder::new().mode(0o700).create(&dirs.home).map_err(|e| e.to_string())?;
        let window = gtk::Window::new();
        window.set_size_request(1280, 900);
        window.set_decorated(false);
        let app = App::new(
            window.clone(),
            Environment {
                dirs: dirs.clone(),
                lookup: Box::new(move |key| (key == "LANG").then(|| lang.to_string())),
                google_key: None,
                online: false,
            },
        );
        window.present();
        app.use_library(mai_app::fixtures::synthetic_library(&dirs).map_err(|e| e.message())?);
        app.show_update_offer(
            Offer {
                version: mai_core::version::Version::parse("0.2.0").ok_or("versão")?,
                notes: if code == "pt" {
                    "Busca mais rápida.\nNovo tema escuro.\nCorreções na importação de PDF.".into()
                } else {
                    "Faster search.\nNew dark theme.\nPDF import fixes.".into()
                },
                size: 13_400_000,
                sha256: "0".repeat(64),
                asset_name: "mai-desktop-0.2.0-linux-x86_64".into(),
                asset_url: String::new(),
                page_url: String::new(),
            },
            Some(Arc::clone(&target)),
        );
        for (dark, theme) in [(true, "escuro"), (false, "claro")] {
            app.set_dark(dark);
            if !app.pump_until_settled(Duration::from_millis(900)) {
                return Err("atualização: a tela não assentou".into());
            }
            let name = format!("10-atualizacao-{code}-{theme}");
            capture(app.window(), &out.join(format!("{name}.png")))?;
            println!("{name}");
        }
        window.destroy();
    }
    Ok(())
}
