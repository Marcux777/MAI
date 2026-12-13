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

/// Exercita o editor com uma biblioteca descartável, inclusive erro, persistência e cancelamento.
fn reference_shots(app: &std::rc::Rc<App>, id: i64, out: &Path) -> Result<(), String> {
    let settle = || if app.pump_until_settled(Duration::from_millis(350)) { Ok(()) } else { Err("janela ocupada") };
    let click = |root: &gtk::Widget, name: &str| -> Result<(), String> {
        find(root,name).and_then(|w| w.downcast::<gtk::Button>().ok())
            .ok_or_else(|| format!("botão ausente: {name}"))?.emit_clicked();
        settle()?;
        Ok(())
    };
    let main = app.window().upcast_ref::<gtk::Widget>();
    let open = || -> Result<gtk::Window, String> {
        let tabs = find(main, "book-tabs").and_then(|w| w.downcast::<gtk::Stack>().ok()).ok_or("abas da ficha")?;
        tabs.set_visible_child_name("arquivo");
        settle()?;
        click(main, "edit-reference")?;
        gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::Window>().ok())
            .find(|w| w.is_visible() && w.widget_name() == "reference-window").ok_or_else(|| "editor não abriu".into())
    };
    let title = |w: &gtk::Window| find(w.upcast_ref(), "ref-title")
        .and_then(|w| w.downcast::<gtk::Entry>().ok()).ok_or("campo de título");
    app.go(Screen::Book(id));
    settle()?;
    let notes = || gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::Window>().ok())
        .find(|w| w.is_visible() && w.widget_name() == "notes-window").ok_or("janela de notas ausente");
    let body = |w:&gtk::Window| find(w.upcast_ref(), "note-body")
        .and_then(|w|w.downcast::<gtk::TextView>().ok()).ok_or("campo de nota ausente");
    click(main,"private-notes")?;
    let note=notes()?;
    let draft = body(&note)?.buffer();
    let invalid = "a".repeat(65_537);
    draft.set_text(&invalid);
    let save = find(note.upcast_ref(), "note-save").and_then(|w| w.downcast::<gtk::Button>().ok())
        .ok_or("botão de salvar ausente")?;
    save.emit_clicked();
    note.close();
    app.window().close();
    settle()?;
    if !app.window().is_visible() || !note.is_visible()
        || !find(note.upcast_ref(), "note-error").is_some_and(|w| w.is_visible())
        || draft.text(&draft.start_iter(), &draft.end_iter(), true).as_str() != invalid {
        return Err("falha na gravação não preservou o rascunho".into());
    }
    let text="Comparar o método com o artigo de revisão. Conferir a tabela 2 na página 14.";
    body(&note)?.buffer().set_text(text);
    note.close();
    note.close();
    settle()?;
    let questions: Vec<_> = gtk::Window::list_toplevels().into_iter()
        .filter_map(|w| w.downcast::<gtk::Window>().ok())
        .filter(|w| w.is_visible() && w.transient_for().as_ref() == Some(&note))
        .collect();
    if questions.len() != 1 || !note.is_visible() {
        return Err("pedido repetido deve produzir uma só pergunta e manter o editor".into());
    }
    questions[0].close();
    settle()?;
    if !note.is_visible() || draft.text(&draft.start_iter(), &draft.end_iter(), true) != text {
        return Err("cancelar a saída perdeu a edição".into());
    }
    click(note.upcast_ref(),"note-save")?;
    let saved=notes()?;
    let buffer=body(&saved)?.buffer();
    if buffer.text(&buffer.start_iter(),&buffer.end_iter(),true)!=text{return Err("nota ausente".into());}
    capture(&saved,&out.join("notas.png"))?;
    saved.close();
    settle()?;
    println!("notas privadas: erro, fechamento, cancelamento, inclusão e reabertura PASS");
    let editor = open()?;
    capture(app.window(), &out.join("anexos.png"))?;
    capture(&editor, &out.join("editor.png"))?;
    title(&editor)?.set_text("");
    click(editor.upcast_ref(), "reference-save")?;
    if !find(editor.upcast_ref(), "reference-error").is_some_and(|w|w.is_visible()) {
        return Err("título ausente sem mensagem".into());
    }
    title(&editor)?.set_text("Título de revisão");
    click(editor.upcast_ref(), "reference-save")?;
    if editor.is_visible() { return Err("não salvou a edição".into()); }
    let reopened = open()?;
    if title(&reopened)?.text() != "Título de revisão" { return Err("não persistiu".into()); }
    title(&reopened)?.set_text("Descartar");
    reopened.close();
    settle()?;
    let last = open()?;
    if title(&last)?.text() != "Título de revisão" { return Err("cancelamento gravou".into()); }
    last.close();
    println!("editor: validação, gravação, reabertura e cancelamento PASS");
    Ok(())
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
    if matches!(std::env::args().nth(2).as_deref(),Some("--fulltext"|"--reader")){
        let library=mai_app::Library::create(&dirs,dirs.default_db()).map_err(|e|e.message())?;
        let pdf=Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/pdf_parity/acentos.pdf");
        library.import_file(&pdf,&mai_app::local_extractor(),&[]);
        let path=root.join("Pesquisa em bibliotecas digitais.txt");
        std::fs::write(&path,"Com o acesso aberto, a ciência de dados chega a mais bibliotecas.").map_err(|e|e.to_string())?;
        library.import_selected_file(&path,&mai_app::local_extractor(),&[]);
        app.use_library(library);
        resize(1120,900);
        return text_shots(&app,out);
    }
    let library = mai_app::fixtures::synthetic_library(&dirs).map_err(|e| e.message())?;
    let featured = library.snapshot().map_err(|e| e.message())?.books[0].id;
    app.use_library(library);
    if std::env::args().nth(2).as_deref()==Some("--cite"){
        let folder=dirs.data.join("csl");
        std::fs::create_dir_all(&folder).map_err(|e|e.to_string())?;
        let styles=std::env::var_os("MAI_SHOTS_CSL").ok_or("Informe MAI_SHOTS_CSL")?;
        for (_,name) in mai_app::citation::STYLES{std::fs::copy(Path::new(&styles).join(name),folder.join(name)).map_err(|e|e.to_string())?;}
        return citation_shots(&app,out);
    }
    if std::env::args().nth(2).as_deref() == Some("--trash") {
        resize(1120,900);
        return trash_shots(&app,featured,out);
    }
    if matches!(std::env::args().nth(2).as_deref(),Some("--exchange"|"--web")) {
        resize(1120, 900);
        return exchange_shots(&app, &root, out);
    }
    if std::env::args().nth(2).as_deref() == Some("--reference") {
        resize(1120, 1060);
        return reference_shots(&app, featured, out);
    }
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
            if screen == Screen::Book(featured) {
                let tabs = find(window.upcast_ref(), "book-tabs")
                    .and_then(|w| w.downcast::<gtk::Stack>().ok()).ok_or("faltam as abas da ficha")?;
                tabs.set_visible_child_name("arquivo");
                shot(&format!("03-anexos-{theme}"))?;
            }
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
        app.go(Screen::Book(id));
        let settle = || -> Result<(), String> {
            if !app.pump_until_settled(Duration::from_secs(5)) {
                return Err("progress UI did not settle".into());
            }
            if let Some(error) = app.error_message() {
                return Err(error);
            }
            Ok(())
        };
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

fn exchange_shots(app:&std::rc::Rc<App>,root:&Path,out:&Path)->Result<(),String>{
    let settle=||if app.pump_until_settled(Duration::from_millis(450)){Ok(())}else{Err("janela ocupada")};
    let window=|name:&str|gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::Window>().ok()).find(|w|w.is_visible() && w.widget_name()==name).ok_or_else(||format!("janela ausente: {name}"));
    app.go(Screen::Library);
    settle()?;
    capture(app.window(),&out.join("biblioteca.png"))?;
    let file=root.join("artigos.ris");
    std::fs::write(&file,"TY  - JOUR\nTI  - Bibliotecas digitais e acesso aberto\nAU  - Santos, Ana\nDO  - 10.1000/mai-exemplo\nER  - \nTY  - BOOK\nTI  - Pesquisa em arquivos digitais\nER  - \nTY  - JOUR\nPY  - 2002\nER  - \n").map_err(|e|e.to_string())?;
    let web=std::env::args().nth(2).as_deref()==Some("--web");
    let file=if web{PathBuf::from(std::env::var_os("MAI_SHOTS_CAPTURE").ok_or("Informe MAI_SHOTS_CAPTURE")?)}else{file};
    for run in 0..3 {
        mai_desktop::preview_exchange(app,file.clone());
        settle()?;
        let preview=window("import-preview")?;
        if run==0{
            capture(&preview,&out.join("previa.png"))?;
            preview.close();settle()?;continue;
        }
        find(preview.upcast_ref(),"import-confirm").and_then(|w|w.downcast::<gtk::Button>().ok()).ok_or("confirmação ausente")?.emit_clicked();
        settle()?;
        let result=window("exchange-report")?;
        let title=result.title().ok_or("sem título")?;
        if !title.contains(if web {if run==1{"1 de 1"}else{"0 de 1"}}else if run==1{"2 de 3"}else{"1 de 3"}){return Err(title.into());}
        capture(&result,&out.join(format!("resultado-{run}.png")))?;
        result.close();settle()?;
    }
    println!("PASS prévia, cancelamento, confirmação, duplicata e relatório");
    Ok(())
}

fn text_shots(app:&std::rc::Rc<App>,out:&Path)->Result<(),String>{
    let settle=||if app.pump_until_settled(Duration::from_millis(500)){Ok(())}else{Err("janela ocupada")};
    let window=|name:&str|gtk::Window::list_toplevels().into_iter().filter_map(|w|w.downcast::<gtk::Window>().ok()).find(|w|w.is_visible()&&w.widget_name()==name).ok_or_else(||format!("janela ausente: {name}"));
    let click=|w:&gtk::Window,id:&str|->Result<(),String>{
        find(w.upcast_ref(),id).and_then(|b|b.downcast::<gtk::Button>().ok()).ok_or_else(||format!("sem botão {id}"))?.emit_clicked();
        settle()?; Ok(())
    };
    app.go(Screen::Library);settle()?;
    click(app.window().upcast_ref(),"search-text")?;
    let w=window("text-window")?;
    let control = |id: &str| find(w.upcast_ref(), id).ok_or_else(|| format!("controle ausente: {id}"));
    let expand = |id: &str| -> Result<(), String> {
        control(id)?.downcast::<gtk::Expander>().map_err(|_| format!("painel ausente: {id}"))?
            .set_expanded(true);
        settle()?;
        Ok(())
    };
    if control("text-clear")?.is_sensitive() || control("text-submit")?.is_sensitive() {
        return Err("ações disponíveis sem índice".into());
    }
    click(&w,"text-update")?;
    let confirm=window("text-confirm")?;
    capture(&confirm,&out.join("consentimento.png"))?;
    click(&confirm,"text-accept")?;
    let field=|name:&str|find(w.upcast_ref(),name).and_then(|v|v.downcast::<gtk::Entry>().ok()).ok_or("campo ausente");
    field("text-query")?.set_text("programação");
    click(&w,"text-submit")?;
    if find(w.upcast_ref(),"text-excerpt").is_none(){return Err("PDF sem resultado".into())}
    if std::env::args().nth(2).as_deref()==Some("--reader"){
        click(&w,"text-read")?;
        let reader=window("reader-window")?;
        capture(&reader,&out.join("original.png"))?;
        let reader_control = |id: &str| find(reader.upcast_ref(), id).ok_or_else(|| format!("leitor sem {id}"));
        let stack = || reader_control("reader-stack")?.downcast::<gtk::Stack>().map_err(|_| "visão ausente".to_string());
        let content = |id: &str| reader_control(id)?.downcast::<gtk::TextView>().map_err(|_| "texto ausente".to_string());
        if stack()?.visible_child_name().as_deref() != Some("pdf") || reader_control("reader-highlight")?.is_visible() {
            return Err("destaque não deve aparecer no PDF original".into());
        }
        stack()?.set_visible_child_name("text");
        settle()?;
        click(&reader,"reader-mark")?;
        let mark=find(reader.upcast_ref(),"reader-mark").and_then(|b|b.downcast::<gtk::Button>().ok()).ok_or("marcador ausente")?;
        if mark.label().as_deref()!=Some("Desmarcar"){return Err("falha ao marcar".into())}
        if stack()?.visible_child_name().as_deref() != Some("text") || reader_control("reader-highlight")?.is_sensitive() {
            return Err("marcar trocou de aba ou liberou destaque sem seleção".into());
        }
        let selected = content("reader-text")?.buffer();
        selected.select_range(&selected.start_iter(), &selected.iter_at_offset(24));
        if !reader_control("reader-highlight")?.is_sensitive() {
            return Err("seleção não habilitou o destaque".into());
        }
        click(&reader,"reader-highlight")?;
        let editor=window("highlight-window")?;
        find(editor.upcast_ref(),"highlight-field").and_then(|v|v.downcast::<gtk::DropDown>().ok()).ok_or("campo")?.set_selected(2);
        find(editor.upcast_ref(),"highlight-comment").and_then(|v|v.downcast::<gtk::TextView>().ok()).ok_or("comentário")?.buffer().set_text("Apresentar os fundamentos da programação.");
        click(&editor,"highlight-save")?;
        let marked = content("reader-text")?.buffer();
        if marked.iter_at_offset(23).tags().len() <= marked.iter_at_offset(24).tags().len() {
            return Err("o destaque não termina na fronteira UTF-8 do trecho".into());
        }
        capture(&reader,&out.join("destaque.png"))?;
        click(&reader,"reader-matrix")?;
        let matrix=window("matrix-window")?;
        if matrix.transient_for().as_ref() != Some(&reader) {
            return Err("fichamento sem vínculo com o leitor".into());
        }
        let quote=find(matrix.upcast_ref(),"matrix-quote").and_then(|l|l.downcast::<gtk::Label>().ok()).ok_or("sem destaque")?;
        if quote.text()!="Introdução à Programação"{return Err(format!("trecho divergente {}",quote.text()))}
        capture(&matrix,&out.join("fichamento.png"))?;
        click(&matrix,"matrix-link")?;click(&window("relation-window")?,"relation-save")?;
        let graph=window("graph-window")?;
        if find(graph.upcast_ref(),"graph-edge").is_none(){return Err("relação não encontrada".into())}
        capture(&graph,&out.join("relacoes.png"))?;
        click(&graph,"similar-open")?;let related=window("similar-window")?;
        if find(related.upcast_ref(),"similar-ready").is_none(){return Err("similaridade indisponível".into())}
        capture(&related,&out.join("semelhantes.png"))?;related.close();graph.close();settle()?;
        click(&reader,"reader-ocr")?;
        capture(&reader,&out.join("ocr.png"))?;
        let text = content("reader-ocr-text")?;
        let buffer = text.buffer();
        if !text.is_mapped() || !buffer.text(&buffer.start_iter(), &buffer.end_iter(), true).contains("Programação")
            || reader_control("reader-highlight")?.is_visible() {
            return Err("OCR ausente ou confundido com texto de origem".into());
        }
        stack()?.set_visible_child_name("text");
        settle()?;
        if !content("reader-text")?.is_mapped() || content("reader-ocr-text")?.is_mapped() {
            return Err("não voltou ao texto de origem".into());
        }
        reader.close();println!("PASS leitor, marcador, renderização e OCR");return Ok(())
    }
    expand("text-filters")?;
    field("text-year")?.set_text("ano inválido");
    field("text-year")?.emit_activate();
    settle()?;
    let status = || control("text-status")?.downcast::<gtk::Label>()
        .map(|v| v.text()).map_err(|_| "mensagem ausente".to_string());
    if find(w.upcast_ref(),"text-excerpt").is_some() || !status()?.contains("ano entre") {
        return Err("ano inválido manteve resultados ou não indicou o erro".into());
    }
    click(&w,"text-reset")?;
    if !field("text-year")?.text().is_empty() || field("text-query")?.text() != "programação" {
        return Err("limpar filtros deve preservar o termo".into());
    }
    expand("text-saved-panel")?;
    for id in ["text-save", "text-delete", "text-load"] {
        if control(id)?.is_sensitive() {
            return Err(format!("{id} disponível sem nome ou seleção"));
        }
    }
    field("text-query")?.set_text("ciencia de dados");
    field("text-name")?.set_text("Métodos");
    click(&w,"text-save")?;
    field("text-query")?.set_text("alterado");
    let saved=find(w.upcast_ref(),"text-saved").and_then(|v|v.downcast::<gtk::DropDown>().ok()).ok_or("menu ausente")?;
    saved.set_selected(1);click(&w,"text-load")?;
    let hit=||find(w.upcast_ref(),"text-excerpt").and_then(|v|v.downcast::<gtk::Label>().ok());
    capture(&w,&out.join("pesquisa.png"))?;
    if !hit().is_some_and(|v|v.text().contains("ciência de dados")){return Err("trecho ausente".into())}
    click(&w,"text-delete")?;
    if saved.model().unwrap().n_items()!=1{return Err("pesquisa ainda salva".into())}
    click(&w,"text-clear")?;click(&window("text-confirm")?,"text-accept")?;
    field("text-query")?.emit_activate();
    settle()?;
    if hit().is_some() || control("text-submit")?.is_sensitive() || control("text-clear")?.is_sensitive()
        || !status()?.contains("Atualize o índice") {
        return Err("índice não foi limpo ou a busca sem índice ficou ambígua".into());
    }
    w.close();println!("PASS índice, pesquisa salva, resultado e limpeza");Ok(())
}

fn trash_shots(app:&std::rc::Rc<App>,id:i64,out:&Path)->Result<(),String>{
    let settle=||if app.pump_until_settled(Duration::from_millis(500)){Ok(())}else{Err("janela ocupada")};
    let window=|name:&str|gtk::Window::list_toplevels().into_iter().filter_map(|w|w.downcast::<gtk::Window>().ok()).find(|w|w.is_visible()&&w.widget_name()==name).ok_or_else(||format!("janela ausente: {name}"));
    let click=|w:&gtk::Window,id:&str|->Result<(),String>{
        find(w.upcast_ref(),id).and_then(|b|b.downcast::<gtk::Button>().ok()).ok_or_else(||format!("sem botão {id}"))?.emit_clicked();
        settle()?; Ok(())
    };
    for purge in [false,true]{
        app.go(Screen::Book(id));settle()?;
        click(app.window(),"trash-discard")?;
        click(&window("trash-confirm")?,"trash-accept")?;
        click(app.window(),"trash-open")?;
        let bin=window("trash-window")?;
        if !purge{capture(&bin,&out.join("lixeira.png"))?;click(&bin,"trash-restore")?}
        else{click(&bin,"trash-purge")?;let dialog=window("trash-confirm")?;capture(&dialog,&out.join("excluir.png"))?;click(&dialog,"trash-accept")?}
    }
    click(app.window(),"trash-open")?;
    let bin=window("trash-window")?;
    if find(bin.upcast_ref(),"trash-restore").is_some() || app.error_message().is_some(){return Err("erro na lixeira".into())}
    bin.close();println!("PASS lixeira, restauração e exclusão confirmada");Ok(())
}

fn citation_shots(app:&std::rc::Rc<App>,out:&Path)->Result<(),String>{
    let settle=||if app.pump_until_settled(Duration::from_millis(500)){Ok(())}else{Err("janela ocupada")};
    let click=|w:&gtk::Window,id:&str|->Result<(),String>{
        find(w.upcast_ref(),id).and_then(|b|b.downcast::<gtk::Button>().ok()).ok_or_else(||format!("sem botão {id}"))?.emit_clicked();
        settle()?; Ok(())
    };
    app.go(Screen::Library);settle()?;
    for name in ["select-mode","select-all","cite-open"]{click(app.window(),name)?}
    let w=gtk::Window::list_toplevels().into_iter().filter_map(|v|v.downcast::<gtk::Window>().ok()).find(|v|v.widget_name()=="cite-window").ok_or("janela ausente")?;
    for i in 0..6{
        find(w.upcast_ref(),"cite-style").and_then(|v|v.downcast::<gtk::DropDown>().ok()).ok_or("estilos ausentes")?.set_selected(i);
        click(&w,"cite-generate")?;
        let text=|name:&str|find(w.upcast_ref(),name).and_then(|v|v.downcast::<gtk::Label>().ok()).map(|v|v.text().to_string()).unwrap_or_default();
        if text("cite-text").is_empty()||!text("cite-bib").contains("Alienista"){return Err(format!("Estilo {i}: {} {}",text("cite-error"),text("cite-bib")))}
        println!("PASS estilo {i} {}",text("cite-text"));
        capture(&w,&out.join(format!("cite-{i}.png")))?;
    }
    Ok(())
}
