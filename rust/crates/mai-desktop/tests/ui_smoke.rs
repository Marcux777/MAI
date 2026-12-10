//! Teste de widget (etapa `ui-smoke` do verify-project, em Broadway sem tela).

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;
use mai_app::update::{InstallTarget, Offer};
use mai_app::{AppDirs, DesktopConfig, UpdatesConfig};
use mai_core::version::Version;
use mai_desktop::{App, Environment};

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

/// PDF mínimo válido (uma página vazia, com a tabela de referências correta).
fn minimal_pdf() -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{body}\nendobj\n", i + 1));
    }
    let xref = out.len();
    out.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1));
    for offset in offsets {
        out.push_str(&format!("{offset:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    ));
    out.into_bytes()
}

#[test]
#[ignore = "needs broadway"]
fn window_opens_navigates_every_screen_rates_and_imports() {
    let tmp = tempfile::tempdir().unwrap();
    let root: PathBuf = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let dirs = AppDirs {
        home: root.join("home"),
        config: root.join("home/.config/MAI"),
        data: root.join("home/.local/share/MAI"),
    };
    std::fs::create_dir(&dirs.home).unwrap();
    gtk::init().expect("sem servidor gráfico");
    let window = gtk::Window::new();
    window.set_default_size(1280, 900);
    let app = App::new(
        window.clone(),
        Environment { dirs: dirs.clone(), lookup: Box::new(|_| None), google_key: None, online: false },
    );
    window.present();
    let settle = || {
        assert!(app.pump_until_settled(Duration::from_millis(300)), "a tela não assentou");
        assert_eq!(app.error_message(), None);
    };
    let widget = |name: &str| find(app.window().upcast_ref(), name);
    let click = |name: &str| {
        widget(name)
            .unwrap_or_else(|| panic!("falta {name}"))
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
    };
    let text = |name: &str| widget(name).unwrap().downcast::<gtk::Label>().unwrap().text().to_string();

    // Primeira execução: tela de escolha, nada aberto nem marcado, nada criado.
    app.start();
    settle();
    assert!(widget("screen-chooser").is_some());
    assert!(widget("screen-home").is_none());
    assert!(widget("candidate").is_none());
    assert!(!dirs.default_db().exists());
    assert!(!widget("tab-Biblioteca").unwrap().is_sensitive());

    // Acervo novo e vazio.
    click("create-default");
    settle();
    assert!(widget("screen-home").is_some());
    assert!(widget("empty-library").is_some());
    let saved = DesktopConfig::load(&dirs.config_file()).unwrap().library.unwrap();
    assert_eq!(saved.db_path, dirs.default_db());

    // Importar um arquivo pela fila da interface.
    let source = root.join("Torto Arado.pdf");
    std::fs::write(&source, minimal_pdf()).unwrap();
    assert!(app.enqueue(vec![source.clone()]));
    settle();
    assert!(widget("import-status").is_some());
    assert!(source.exists());
    assert!(widget("empty-library").is_none());

    for (tab, screen) in [
        ("tab-Biblioteca", "screen-library"),
        ("tab-Descobrir", "screen-discover"),
        ("tab-Desafios", "screen-challenges"),
        ("tab-Estatísticas", "screen-statistics"),
        ("tab-Dados", "screen-data"),
        ("tab-Início", "screen-home"),
    ] {
        click(tab);
        settle();
        assert!(widget(screen).is_some(), "{screen}");
        assert!(widget("unavailable").is_some() || screen == "screen-library", "{screen}");
    }

    // Ficha: planejamento em "Quero ler"; a nota pertence a "Lido".
    click("tab-Biblioteca");
    settle();
    let card = widget("book-1").expect("cartão do livro");
    card.downcast::<gtk::Button>().unwrap().emit_clicked();
    settle();
    assert!(widget("screen-book").is_some());
    assert!(widget("book-reading-plan").is_some());
    assert!(widget("rating-text").is_none());
    widget("read-status").unwrap().downcast::<gtk::DropDown>().unwrap().set_selected(2);
    settle();
    assert!(widget("reading-start-card").is_some());
    assert!(widget("rating-text").is_none());
    widget("read-status").unwrap().downcast::<gtk::DropDown>().unwrap().set_selected(1);
    settle();
    assert!(widget("reading-finish-card").is_some());
    assert_eq!(text("rating-text"), "Ainda sem nota sua");
    click("star-4");
    settle();
    assert_eq!(text("rating-text"), "4 de 5");
    click("star-4");
    settle();
    assert_eq!(text("rating-text"), "3,5 de 5");
    assert_eq!(widget("read-status").unwrap().downcast::<gtk::DropDown>().unwrap().selected(), 1);

    // Busca: leva à Biblioteca; sem resultado diz isso; limpa, volta a estante completa virtualizada.
    let search = || widget("search").unwrap().downcast::<gtk::SearchEntry>().unwrap();
    let wait_search = || {
        assert!(app.pump_until_settled(Duration::from_millis(900)), "a busca não assentou");
    };
    click("tab-Início");
    search().set_text("inexistente");
    wait_search();
    assert!(widget("screen-library").is_some());
    assert!(widget("no-results").is_some());
    search().set_text("");
    wait_search();
    assert!(widget("no-results").is_none());
    click("view-grid");
    settle();
    assert!(widget("full-shelf").is_some());

    // R13b: oferta fixa injetada (nenhuma rede). O cartão aparece no canto, com os botões, e some em "Agora não".
    let offer = Offer {
        version: Version::parse("9.9.9").unwrap(),
        notes: "Corrige a busca.\n<b>Tema</b> novo.".into(),
        size: 13_400_000,
        sha256: "0".repeat(64),
        asset_name: "mai-desktop-9.9.9-linux-x86_64".into(),
        asset_url: "https://github.com/Marcux777/MAI/releases/download/v9.9.9/mai-desktop-9.9.9-linux-x86_64".into(),
        page_url: "https://github.com/Marcux777/MAI/releases/tag/v9.9.9".into(),
    };
    // Sem pasta de instalação conferida: só abrir a página.
    app.show_update_offer(offer.clone(), None);
    settle();
    assert!(widget("update-card").is_some());
    assert_eq!(text("update-title"), "MAI 9.9.9 disponível");
    assert_eq!(text("update-notes"), "Corrige a busca.\n<b>Tema</b> novo.", "novidades em texto puro");
    assert!(widget("update-page").is_some() && widget("update-install").is_none());
    assert!(widget("update-later").is_some() && widget("update-skip").is_some());
    click("update-later");
    settle();
    assert!(widget("update-card").is_none());
    assert_eq!(UpdatesConfig::load(&dirs.updates_file()).unwrap().skipped, None);

    // Com pasta de instalação conferida: baixar e instalar, e "Pular esta versão" grava a escolha.
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
    let exe = bin.join("mai-desktop");
    std::fs::write(&exe, b"x").unwrap();
    let target = Arc::new(InstallTarget::open(&exe, true).expect("pasta privada é instalável"));
    app.show_update_offer(offer, Some(target));
    settle();
    assert!(widget("update-install").is_some() && widget("update-page").is_none());
    click("update-skip");
    settle();
    assert!(widget("update-card").is_none());
    assert_eq!(UpdatesConfig::load(&dirs.updates_file()).unwrap().skipped.as_deref(), Some("9.9.9"));

    // Dados: a opção existe; sem canal de publicação compilado ela explica por que não vale.
    click("tab-Dados");
    settle();
    assert!(widget("check-updates").is_some());
    assert!(text("check-updates-note").contains("não busca nem instala"));
    assert!(text("internet-destinations").contains("GitHub (busca de atualizações"));
    click("tab-Início");
    settle();

    app.set_dark(false);
    settle();
    assert_eq!(DesktopConfig::load(&dirs.config_file()).unwrap().dark, Some(false));
    window.destroy();
}
