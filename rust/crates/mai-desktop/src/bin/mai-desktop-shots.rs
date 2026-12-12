//! Desenvolvimento: PNG de cada tela, em claro e escuro, com um acervo sintético numa pasta
//! temporária própria (nunca a pasta pessoal). Uso: `mai-desktop-shots <pasta de saída>`.

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;
use mai_app::update::{InstallTarget, Offer};
use mai_app::AppDirs;
use mai_desktop::{capture, App, Environment};
use mai_desktop_core::Screen;

fn main() -> Result<(), String> {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("uso: mai-desktop-shots <pasta>")?,
    );
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let root = std::env::temp_dir().join(format!("mai-shots-{}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .map_err(|e| e.to_string())?;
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
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dirs.home)
        .map_err(|e| e.to_string())?;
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
        Environment {
            dirs: dirs.clone(),
            lookup: Box::new(|_| None),
            google_key: None,
            online: false,
        },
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
    progress_shots(&root, out)?;
    update_card_shots(&root, out)?;
    for (name, screen) in screens {
        resize(900, if screen == Screen::Home { 2500 } else { 1700 });
        app.go(screen);
        shot(&format!("{name}-900px-escuro"))?;
    }
    Ok(())
}

/// Exercita o formulário real, em PT/EN, sem usar um catálogo pessoal.
fn progress_shots(root: &Path, out: &Path) -> Result<(), String> {
    use mai_core::reading::ReadingStatus;
    for (code, locale) in [("pt", "pt_BR.UTF-8"), ("en", "en_US.UTF-8")] {
        let home = root.join(format!("progress-{code}"));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&home)
            .map_err(|e| e.to_string())?;
        let dirs = AppDirs {
            config: home.join("config"),
            data: home.join("data"),
            home,
        };
        let library = mai_app::fixtures::synthetic_library(&dirs).map_err(|e| e.message())?;
        let id = library.snapshot().map_err(|e| e.message())?.books[0].id;
        library
            .set_reading_status(id, ReadingStatus::Reading)
            .map_err(|e| e.message())?;
        library
            .set_reading_progress(id, 1, Some(42), None)
            .map_err(|e| e.message())?;
        mai_app::Preferences { language: Some(code.into()), ..Default::default() }
            .save(&dirs).map_err(|e| e.message())?;
        let window = gtk::Window::new();
        window.set_size_request(1100, 1800);
        window.set_decorated(false);
        let app = App::new(
            window.clone(),
            Environment {
                dirs,
                lookup: Box::new(move |key| (key == "LANG").then(|| locale.to_string())),
                google_key: None,
                online: false,
            },
        );
        window.present();
        app.use_library(library);
        let settle = || -> Result<(), String> {
            if !app.pump_until_settled(Duration::from_secs(5)) {
                return Err("progress UI did not settle".into());
            }
            if let Some(error) = app.error_message() {
                return Err(error);
            }
            Ok(())
        };
        app.go(Screen::Library);
        settle()?;
        capture(&window, &out.join(format!("progress-{code}-shelf.png")))?;
        app.go(Screen::Data);
        settle()?;
        let check = |name: &str| {
            find(window.upcast_ref(), name)
                .and_then(|w| w.downcast::<gtk::CheckButton>().ok())
                .ok_or(format!("missing {name}"))
        };
        check("lookup-automatic")?.set_active(false);
        settle()?;
        if check("lookup-automatic")?.is_active() || !check("lookup-manual")?.is_active() {
            return Err("privacy choices are not independent".into());
        }
        capture(&window, &out.join(format!("preferences-{code}.png")))?;
        let switch = |first: bool| -> Result<(), String> {
            let options = find(window.upcast_ref(), "language-choice").ok_or("language choices missing")?;
            (if first { options.first_child() } else { options.last_child() })
                .and_then(|w| w.downcast::<gtk::Button>().ok())
                .ok_or("language button missing")?.emit_clicked();
            settle()
        };
        switch(code == "en")?;
        if check("lookup-books")?.label().as_deref() != Some(if code == "en" { "Adicionar livro" } else { "Add book" }) {
            return Err("language switch failed".into());
        }
        switch(code == "pt")?;
        app.go(Screen::Book(id));
        settle()?;
        let tabs = find(window.upcast_ref(), "book-tabs")
            .and_then(|w| w.downcast::<gtk::Stack>().ok())
            .ok_or("book tabs missing")?;
        tabs.set_visible_child_name("geral");
        if find(window.upcast_ref(), "book-synopsis").is_none()
            || find(window.upcast_ref(), "book-online-reviews").is_none()
        {
            return Err("overview metadata or review sources missing".into());
        }
        capture(&window, &out.join(format!("overview-{code}.png")))?;
        tabs.set_visible_child_name("sessoes");
        find(window.upcast_ref(), "reading-start-date")
            .and_then(|w| w.downcast::<gtk::Entry>().ok())
            .ok_or("start date missing while reading")?
            .set_text("2026-12-10");
        find(window.upcast_ref(), "reading-save-start")
            .and_then(|w| w.downcast::<gtk::Button>().ok())
            .ok_or("save start date missing")?
            .emit_clicked();
        settle()?;
        if find(window.upcast_ref(), "reading-start-date")
            .and_then(|w| w.downcast::<gtk::Entry>().ok())
            .is_none_or(|entry| entry.text() != "2026-12-10") {
            return Err("start date was not persisted".into());
        }
        let tabs = find(window.upcast_ref(), "book-tabs")
            .and_then(|w| w.downcast::<gtk::Stack>().ok())
            .ok_or("book tabs missing")?;
        if tabs.visible_child_name().as_deref() != Some("sessoes")
            || find(window.upcast_ref(), "reading-progress").is_none()
            || find(window.upcast_ref(), "book-progress-bar").is_none()
            || find(window.upcast_ref(), "book-progress-summary").is_some()
        {
            return Err("reading should show one progress panel".into());
        }
        if find(window.upcast_ref(), "progress-total-1")
            .and_then(|w| w.downcast::<gtk::Label>().ok())
            .is_none_or(|label| !label.text().contains("264"))
        {
            return Err("book page total missing from the progress panel".into());
        }
        capture(&window, &out.join(format!("progress-{code}-page.png")))?;
        let mode = find(window.upcast_ref(), "progress-mode-1")
            .and_then(|w| w.downcast::<gtk::DropDown>().ok())
            .ok_or("progress mode missing")?;
        mode.set_selected(1);
        let input = find(window.upcast_ref(), "progress-value-1")
            .and_then(|w| w.downcast::<gtk::Entry>().ok())
            .ok_or("progress value missing")?;
        let save = find(window.upcast_ref(), "progress-save-1")
            .and_then(|w| w.downcast::<gtk::Button>().ok())
            .ok_or("progress save missing")?;
        input.set_text("50.5");
        save.emit_clicked();
        settle()?;
        let error = find(window.upcast_ref(), "progress-error-1")
            .and_then(|w| w.downcast::<gtk::Label>().ok())
            .ok_or("progress error missing")?;
        if !error.is_visible() || error.text().is_empty() {
            return Err("fractional input was not rejected".into());
        }
        capture(&window, &out.join(format!("progress-{code}-invalid.png")))?;
        input.set_text("50");
        save.emit_clicked();
        settle()?;
        let input = find(window.upcast_ref(), "progress-value-1")
            .and_then(|w| w.downcast::<gtk::Entry>().ok())
            .ok_or("saved progress missing")?;
        if input.text() != "50" {
            return Err("progress not refreshed after save".into());
        }
        capture(
            &window,
            &out.join(format!("progress-{code}-percentage.png")),
        )?;
        find(window.upcast_ref(), "progress-clear-1")
            .and_then(|w| w.downcast::<gtk::Button>().ok())
            .ok_or("clear missing")?
            .emit_clicked();
        settle()?;
        let input = find(window.upcast_ref(), "progress-value-1")
            .and_then(|w| w.downcast::<gtk::Entry>().ok())
            .ok_or("cleared progress missing")?;
        if !input.text().is_empty() {
            return Err("progress was not cleared".into());
        }
        capture(&window, &out.join(format!("progress-{code}-empty.png")))?;
        for (name, value) in [
            ("session-date-1", "2026-12-10"),
            ("session-start-1", "0"),
            ("session-end-1", "30"),
            ("session-duration-1", "45"),
        ] {
            find(window.upcast_ref(), name)
                .and_then(|w| w.downcast::<gtk::Entry>().ok())
                .ok_or(format!("{name} missing"))?
                .set_text(value);
        }
        find(window.upcast_ref(), "session-save-1")
            .and_then(|w| w.downcast::<gtk::Button>().ok())
            .ok_or("session save missing")?
            .emit_clicked();
        settle()?;
        if find(window.upcast_ref(), "reading-session-1").is_none()
            || find(window.upcast_ref(), "progress-value-1")
                .and_then(|w| w.downcast::<gtk::Entry>().ok())
                .is_none_or(|entry| entry.text() != "30")
        {
            return Err("session did not update progress or appear in history".into());
        }
        capture(&window, &out.join(format!("sessions-{code}.png")))?;
        let click = |root: &gtk::Window, name: &str| -> Result<(), String> {
            find(root.upcast_ref(), name)
                .and_then(|w| w.downcast::<gtk::Button>().ok())
                .ok_or(format!("{name} missing"))?
                .emit_clicked();
            Ok(())
        };
        click(&window, "session-timer-1")?;
        let timer = gtk::Window::list_toplevels().into_iter()
            .find(|w| w.widget_name() == "reading-timer")
            .and_then(|w| w.downcast::<gtk::Window>().ok())
            .ok_or("timer missing")?;
        let input = |name: &str| find(timer.upcast_ref(), name)
            .and_then(|w| w.downcast::<gtk::Entry>().ok())
            .ok_or(format!("{name} missing"));
        if input("timer-start")?.text() != "30" {
            return Err("timer did not use current progress".into());
        }
        input("timer-date")?.set_text("2026-12-10");
        input("timer-end")?.set_text("42");
        click(&timer, "timer-toggle")?;
        click(&timer, "timer-toggle")?;
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_millis(1100) {
            gtk::glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(10));
        }
        click(&timer, "timer-toggle")?;
        capture(&timer, &out.join(format!("timer-{code}.png")))?;
        click(&timer, "timer-save")?;
        settle()?;
        if find(window.upcast_ref(), "reading-session-2").is_none()
            || find(window.upcast_ref(), "progress-value-1")
                .and_then(|w| w.downcast::<gtk::Entry>().ok())
                .is_none_or(|entry| entry.text() != "42")
        {
            return Err("timed session or updated page missing".into());
        }
        find(window.upcast_ref(), "read-status")
            .and_then(|w| w.downcast::<gtk::DropDown>().ok())
            .ok_or("reading status missing")?
            .set_selected(0);
        settle()?;
        let tabs = find(window.upcast_ref(), "book-tabs")
            .and_then(|w| w.downcast::<gtk::Stack>().ok())
            .ok_or("book tabs missing after status change")?;
        if tabs.child_by_name("sessoes").is_some()
            || find(window.upcast_ref(), "reading-progress").is_some()
            || tabs.visible_child_name().as_deref() != Some("planejamento")
            || find(window.upcast_ref(), "book-reading-plan").is_none()
            || find(window.upcast_ref(), "rating-text").is_some()
        {
            return Err("progress remained visible for want to read".into());
        }
        capture(&window, &out.join(format!("progress-{code}-want-to-read.png")))?;
        find(window.upcast_ref(), "read-status")
            .and_then(|w| w.downcast::<gtk::DropDown>().ok())
            .ok_or("reading status missing after refresh")?
            .set_selected(2);
        settle()?;
        let tabs = find(window.upcast_ref(), "book-tabs")
            .and_then(|w| w.downcast::<gtk::Stack>().ok())
            .ok_or("book tabs missing after resuming")?;
        if tabs.child_by_name("sessoes").is_none()
            || find(window.upcast_ref(), "reading-progress").is_none()
            || find(window.upcast_ref(), "book-progress-summary").is_some()
        {
            return Err("progress did not return for reading".into());
        }
        capture(&window, &out.join(format!("progress-{code}-reading.png")))?;
        find(window.upcast_ref(), "read-status")
            .and_then(|w| w.downcast::<gtk::DropDown>().ok())
            .ok_or("reading status missing before finishing")?
            .set_selected(1);
        settle()?;
        if find(window.upcast_ref(), "book-reading-rating").is_none()
            || find(window.upcast_ref(), "reading-finish-date").is_none()
            || find(window.upcast_ref(), "reading-progress").is_some()
            || find(window.upcast_ref(), "reading-session-1").is_none()
        {
            return Err("finished reading controls did not replace progress".into());
        }
        find(window.upcast_ref(), "reading-finish-date")
            .and_then(|w| w.downcast::<gtk::Entry>().ok())
            .ok_or("finish date missing")?
            .set_text("2026-12-11");
        find(window.upcast_ref(), "reading-save-finish")
            .and_then(|w| w.downcast::<gtk::Button>().ok())
            .ok_or("save finish date missing")?
            .emit_clicked();
        settle()?;
        if find(window.upcast_ref(), "reading-finish-date")
            .and_then(|w| w.downcast::<gtk::Entry>().ok())
            .is_none_or(|entry| entry.text() != "2026-12-11") {
            return Err("finish date was not persisted".into());
        }
        capture(&window, &out.join(format!("progress-{code}-read.png")))?;
        click(&window, "star-4")?;
        settle()?;
        click(&window, "start-reread")?;
        settle()?;
        let entry = |name: &str| {
            find(window.upcast_ref(), name)
                .and_then(|w| w.downcast::<gtk::Entry>().ok())
                .ok_or(format!("{name} missing"))
        };
        if !entry("progress-value-2")?.text().is_empty()
            || find(window.upcast_ref(), "reading-session-1").is_none()
        {
            return Err("reread inherited progress or lost history".into());
        }
        entry("progress-value-2")?.set_text("12");
        click(&window, "progress-save-2")?;
        settle()?;
        capture(&window, &out.join(format!("reread-{code}.png")))?;
        let status = |index| -> Result<(), String> {
            find(window.upcast_ref(), "read-status")
                .and_then(|w| w.downcast::<gtk::DropDown>().ok())
                .ok_or("reading status missing")?
                .set_selected(index);
            settle()
        };
        status(3)?;
        if entry("stop-page")?.text() != "12" {
            return Err("pause did not record the page".into());
        }
        entry("stop-page")?.set_text("14");
        click(&window, "stop-save")?;
        settle()?;
        capture(&window, &out.join(format!("paused-{code}.png")))?;
        status(2)?;
        if entry("progress-value-2")?.text() != "14" {
            return Err("resume did not restore page".into());
        }
        window.close();
        println!("progress-{code}: single panel, editing and status-dependent visibility passed");
    }
    Ok(())
}

/// O cartão de atualização (oferta fixa, sem rede) em português e inglês, nos dois temas.
fn update_card_shots(root: &Path, out: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("bin");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&bin)
        .map_err(|e| e.to_string())?;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| e.to_string())?;
    let exe = bin.join("mai-desktop");
    std::fs::write(&exe, b"x").map_err(|e| e.to_string())?;
    let target = Arc::new(InstallTarget::open(&exe, true).map_err(|e| format!("{e:?}"))?);
    for (code, lang) in [("pt", "pt_BR.UTF-8"), ("en", "en_US.UTF-8")] {
        let dirs = AppDirs {
            home: root.join(format!("home-{code}")),
            config: root.join(format!("home-{code}/.config/MAI")),
            data: root.join(format!("home-{code}/.local/share/MAI")),
        };
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dirs.home)
            .map_err(|e| e.to_string())?;
        mai_app::Preferences { language: Some(code.into()), ..Default::default() }
            .save(&dirs).map_err(|e| e.message())?;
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
