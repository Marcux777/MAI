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

fn discard_question(editor: &gtk::Window) -> Result<gtk::Window, String> {
    let prompts: Vec<_> = gtk::Window::list_toplevels().into_iter()
        .filter_map(|w| w.downcast::<gtk::Window>().ok())
        .filter(|w| w.is_visible() && w.transient_for().as_ref() == Some(editor))
        .collect();
    if prompts.len() != 1 || !editor.is_visible() || editor.is_sensitive() {
        return Err("a saída precisa de uma única confirmação e o editor bloqueado".into());
    }
    Ok(prompts[0].clone())
}

fn discard_changes(root: &gtk::Widget) -> bool {
    if let Some(b) = root.downcast_ref::<gtk::Button>() {
        if b.label().as_deref() == Some("Descartar alterações") {
            b.emit_clicked();
            return true;
        }
    }
    let mut child = root.first_child();
    while let Some(w) = child {
        if discard_changes(&w) { return true; }
        child = w.next_sibling();
    }
    false
}

/// Exercita o editor com uma biblioteca descartável, inclusive erro, persistência e cancelamento.
fn reference_shots(app: &std::rc::Rc<App>, id: i64, out: &Path, root: &Path) -> Result<(), String> {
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
    let action = |w: &gtk::Window| find(w.upcast_ref(), "reference-save")
        .and_then(|v| v.downcast::<gtk::Button>().ok()).ok_or("salvar referência ausente");
    if action(&editor)?.is_sensitive() { return Err("salvar sem alterações".into()); }
    let abstract_text = find(editor.upcast_ref(), "ref-abstract")
        .and_then(|v| v.downcast::<gtk::TextView>().ok()).ok_or("resumo ausente")?.buffer();
    let keywords = find(editor.upcast_ref(), "ref-keyword")
        .and_then(|v| v.downcast::<gtk::Entry>().ok()).ok_or("palavras-chave ausentes")?;
    let original = abstract_text.text(&abstract_text.start_iter(), &abstract_text.end_iter(), true);
    abstract_text.set_text("Rascunho do resumo");
    if !action(&editor)?.is_sensitive() { return Err("resumo ignorado".into()); }
    abstract_text.set_text(&original);
    if action(&editor)?.is_sensitive() { return Err("restaurar manualmente deixou rascunho".into()); }
    title(&editor)?.set_text("");
    action(&editor)?.emit_clicked();
    action(&editor)?.emit_clicked();
    editor.close();
    app.window().close();
    settle()?;
    if !app.window().is_visible() || !editor.is_visible() || !title(&editor)?.text().is_empty()
        || !find(editor.upcast_ref(), "reference-error").is_some_and(|w|w.is_visible()) {
        return Err("título ausente sem mensagem".into());
    }
    title(&editor)?.set_text("Título de revisão");
    abstract_text.set_text("Ainda em revisão");
    keywords.set_text("leitura, análise");
    click(editor.upcast_ref(), "reference-cancel")?;
    editor.close();
    app.window().close();
    action(&editor)?.emit_clicked();
    settle()?;
    // O GTK conclui choose_finish no próximo ciclo da fila de eventos.
    let question = discard_question(&editor)?;
    question.close();
    settle()?;
    drop(question);
    if !editor.is_sensitive() || title(&editor)?.text() != "Título de revisão"
        || abstract_text.text(&abstract_text.start_iter(), &abstract_text.end_iter(), true) != "Ainda em revisão" {
        return Err("cancelar a saída perdeu campos".into());
    }
    click(editor.upcast_ref(), "reference-save")?;
    if editor.is_visible() || !app.window().is_visible() { return Err("não salvou a edição ou fechou o acervo".into()); }
    let overview = find(main, "book-tabs").and_then(|v| v.downcast::<gtk::Stack>().ok()).ok_or("abas ausentes")?;
    overview.set_visible_child_name("geral");
    settle()?;
    for (name, expected) in [("book-abstract", "Ainda em revisão"), ("book-keywords", "leitura, análise"), ("book-synopsis", "Exemplo sintético")] {
        if !find(main, name).and_then(|v| v.downcast::<gtk::Label>().ok())
            .is_some_and(|v| v.is_mapped() && v.text().contains(expected)) {
            return Err(format!("campo ausente na Visão geral: {name}"));
        }
    }
    capture(app.window(), &out.join("visao-geral.png"))?;
    let reopened = open()?;
    if title(&reopened)?.text() != "Título de revisão" { return Err("não persistiu".into()); }
    title(&reopened)?.set_text("Descartar");
    reopened.close();
    settle()?;
    if !discard_changes(discard_question(&reopened)?.upcast_ref()) { return Err("descarte ausente".into()); }
    settle()?;
    if reopened.is_visible() { return Err("descarte não fechou o editor".into()); }
    let last = open()?;
    if title(&last)?.text() != "Título de revisão" { return Err("cancelamento gravou".into()); }
    last.close();
    settle()?;
    if last.is_visible() { return Err("saída sem mudanças bloqueada".into()); }
    let old = open()?;
    title(&old)?.set_text("Rascunho isolado");
    let home = root.join("second");
    std::fs::DirBuilder::new().mode(0o700).create(&home).map_err(|e|e.to_string())?;
    let dirs = AppDirs { config: home.join("config"), data: home.join("data"), home };
    app.use_library(mai_app::Library::create(&dirs, dirs.default_db()).map_err(|e|e.message())?);
    settle()?;
    click(old.upcast_ref(), "reference-save")?;
    if !old.is_visible() || title(&old)?.text() != "Rascunho isolado"
        || !find(old.upcast_ref(), "reference-error").is_some_and(|w|w.is_visible()) {
        return Err("troca de biblioteca descartou o rascunho".into());
    }
    old.close();
    settle()?;
    if !discard_changes(discard_question(&old)?.upcast_ref()) { return Err("descarte ausente".into()); }
    settle()?;
    app.window().close();
    settle()?;
    if app.window().is_visible() { return Err("fechamento da janela principal ainda bloqueado".into()); }
    println!("editor: validação, rascunho, gravação, reabertura, cancelamento e troca de acervo PASS");
    Ok(())
}

// Exercita o seletor nativo do GTK sem portal no Broadway. Retemos a confirmação
// da prévia para entregar a mesma resposta em diferentes fases do formulário.
fn book_shots(app: &std::rc::Rc<App>, out: &Path) -> Result<(), String> {
    gtk::glib::set_prgname(Some("mai-desktop-shots"));
    gtk::glib::set_application_name("MAI");
    let settle = || if app.pump_until_settled(Duration::from_millis(380)) { Ok(()) } else { Err("janela ocupada") };
    let window = |id: &str| gtk::Window::list_toplevels().into_iter()
        .filter_map(|w| w.downcast::<gtk::Window>().ok())
        .find(|w| w.is_visible() && w.widget_name() == id)
        .ok_or_else(|| format!("janela ausente: {id}"));
    let button = |w: &gtk::Window, id: &str| find(w.upcast_ref(), id)
        .and_then(|v| v.downcast::<gtk::Button>().ok()).ok_or_else(||format!("botão ausente: {id}"));
    let entry = |w: &gtk::Window, id: &str| find(w.upcast_ref(), id)
        .and_then(|v| v.downcast::<gtk::Entry>().ok()).ok_or_else(||format!("campo ausente: {id}"));
    let open = || -> Result<gtk::Window, String> {
        button(app.window(), "add-book-welcome")?.emit_clicked();
        settle()?;
        window("add-book-window")
    };
    // O seletor nativo sem portal usa GtkFileChooserDialog internamente.
    #[allow(deprecated)]
    let pick = |w: &gtk::Window| -> Result<gtk::Button, String> {
        button(w, "catalog-cover-choose")?.emit_clicked();
        settle()?;
        let chooser = gtk::Window::list_toplevels().into_iter()
            .filter_map(|w| w.downcast::<gtk::FileChooserDialog>().ok())
            .find(|w| w.is_visible()).ok_or("seletor de capa ausente")?;
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packaging/logo/mai-logo-256.png")
            .canonicalize().map_err(|e|e.to_string())?;
        chooser.set_file(&gtk::gio::File::for_path(path)).map_err(|e|e.to_string())?;
        settle()?;
        chooser.response(gtk::ResponseType::Accept);
        settle()?;
        button(&window("cover-preview")?, "cover-accept")
    };
    settle()?;
    let first = open()?;
    if button(&first, "catalog-save")?.is_sensitive() { return Err("livro vazio salvável".into()); }
    let clear = button(&first, "catalog-cover-clear")?;
    pick(&first)?.emit_clicked();
    settle()?;
    if !clear.is_visible() { return Err("capa não aceita em edição".into()); }
    first.close();
    settle()?;
    let prompt = discard_question(&first)?;
    prompt.close();
    settle()?;
    if !clear.is_visible() { return Err("cancelar saída perdeu a capa".into()); }
    clear.emit_clicked();
    let late = pick(&first)?;
    first.close();
    settle()?;
    late.emit_clicked();
    settle()?;
    if first.is_visible() || clear.is_visible() { return Err("saída limpa ou resposta após fechar".into()); }

    let form = open()?;
    let clear = button(&form, "catalog-cover-clear")?;
    entry(&form, "catalog-doi")?.set_text("10.1000/livro");
    entry(&form, "catalog-title")?.set_text("   ");
    if button(&form, "catalog-save")?.is_sensitive() { return Err("título em branco".into()); }
    let late = pick(&form)?;
    button(&form, "catalog-cancel")?.emit_clicked();
    app.window().close();
    settle()?;
    late.emit_clicked();
    settle()?;
    if clear.is_visible() || !app.window().is_visible() { return Err("resposta durante confirmação".into()); }
    if !discard_changes(discard_question(&form)?.upcast_ref()) { return Err("descarte ausente".into()); }
    settle()?;
    if form.is_visible() || !app.window().is_visible() { return Err("descarte incorreto".into()); }

    let form = open()?;
    let clear = button(&form, "catalog-cover-clear")?;
    let title = entry(&form, "catalog-title")?;
    let year = entry(&form, "catalog-year")?;
    let save = button(&form, "catalog-save")?;
    if !entry(&form, "catalog-doi")?.text().is_empty() { return Err("descarte deixou dados".into()); }
    title.set_text("Pesquisa de campo");
    year.set_text("erro");
    save.emit_clicked();
    settle()?;
    if !form.is_sensitive() || !save.is_sensitive() || title.text() != "Pesquisa de campo"
        || !find(form.upcast_ref(),"catalog-feedback").is_some_and(|w| w.is_visible()) {
        return Err("erro numérico descartou campos ou bloqueou a correção".into());
    }
    year.set_text("2024");
    settle()?;
    capture(&form, &out.join("cadastro.png"))?;
    let late = pick(&form)?;
    save.emit_clicked();
    save.emit_clicked();
    form.close();
    app.window().close();
    late.emit_clicked();
    if clear.is_visible() { return Err("capa alterada durante a gravação".into()); }
    settle()?;
    if form.is_visible() || !app.window().is_visible() || find(app.window().upcast_ref(), "screen-book").is_none() {
        return Err("livro não abriu na ficha após salvar".into());
    }
    app.go(Screen::Library);
    settle()?;
    let filter = find(app.window().upcast_ref(), "library-filter").and_then(|w| w.downcast::<gtk::DropDown>().ok())
        .and_then(|v|v.selected_item()).and_downcast::<gtk::StringObject>().ok_or("filtro de contagem ausente")?;
    if filter.string() != "Todos os itens (1)" { return Err(format!("contagem após salvar: {}", filter.string())); }
    button(app.window(), "book-1")?.emit_clicked();
    settle()?;
    if find(app.window().upcast_ref(), "screen-book").is_none() { return Err("livro não reabriu".into()); }
    println!("PASS cadastro único, saída, erro, capa aceita, removida ou tardia e reabertura");
    Ok(())
}

/// Conserva controles e o seletor nativo de A para entregar eventos antigos em B.
#[allow(deprecated)]
fn session_shots(app: &std::rc::Rc<App>, dirs: &AppDirs, root: &Path, out: &Path) -> Result<(), String> {
    gtk::glib::set_prgname(Some("mai-desktop-shots"));
    gtk::glib::set_application_name("MAI");
    let main = app.window().upcast_ref::<gtk::Widget>();
    let settle = || -> Result<(), String> {
        if !app.pump_until_settled(Duration::from_millis(320)) { return Err("janela ocupada".into()); }
        app.error_message().map_or(Ok(()), Err)
    };
    let button = |name: &str| find(main, name).and_then(|b| b.downcast::<gtk::Button>().ok())
        .ok_or_else(|| format!("botão ausente: {name}"));
    let count = |expected: &str| -> Result<(), String> {
        let label = find(main, "selection-count").and_then(|v| v.downcast::<gtk::Label>().ok())
            .ok_or("contador ausente")?;
        if label.text() != expected { return Err(format!("seleção inesperada: {}", label.text())); }
        Ok(())
    };
    let first = mai_app::fixtures::synthetic_library(dirs).map_err(|e| e.message())?;
    let config = first.config().clone();
    app.use_library(first);
    settle()?;
    app.go(Screen::Library);
    settle()?;
    button("select-mode")?.emit_clicked();
    settle()?;
    let all = button("select-all")?;
    all.emit_clicked();
    settle()?;
    let exit = button("select-mode")?;
    let clear = button("select-clear")?;
    let pdf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/pdf_parity/acentos.pdf")
        .canonicalize().map_err(|e| e.to_string())?;
    let home = root.join("other");
    std::fs::DirBuilder::new().mode(0o700).create(&home).map_err(|e| e.to_string())?;
    let other = AppDirs { config: home.join("config"), data: home.join("data"), home };
    let second = mai_app::Library::create(&other, other.default_db()).map_err(|e| e.message())?;
    let second_config = second.config().clone();
    second.import_file(&pdf, &mai_app::local_extractor(), &[]);
    if !app.enqueue(vec![pdf]) { return Err("não enfileirou o PDF".into()); }
    settle()?;
    count("14 itens marcados")?;
    if find(main, "import-status").is_none() { return Err("sem resumo em A".into()); }
    let menu = find(main, "selection-export").and_then(|b| b.downcast::<gtk::MenuButton>().ok())
        .ok_or("menu Exportar ausente")?;
    menu.popup();
    settle()?;
    button("export-bib")?.emit_clicked();
    settle()?;
    let chooser = gtk::Window::list_toplevels().into_iter()
        .filter_map(|w| w.downcast::<gtk::FileChooserDialog>().ok()).find(|w| w.is_visible())
        .ok_or("seletor de destino ausente")?;
    chooser.set_current_folder(Some(&gtk::gio::File::for_path(root))).map_err(|e| e.to_string())?;
    chooser.set_current_name("antigo.bib");
    settle()?;
    let target = root.join("antigo.bib");
    if chooser.file().and_then(|file| file.path()).as_ref() != Some(&target) {
        return Err("destino de teste não selecionado".into());
    }
    app.use_library(second);
    settle()?;
    // A biblioteca anterior precisa estar disponível mesmo com o diálogo retido.
    let reopened = mai_app::Library::open(dirs, config).map_err(|e| e.message())?;
    chooser.response(gtk::ResponseType::Accept);
    settle()?;
    if chooser.is_visible() || target.exists() { return Err("destino antigo ainda ativo".into()); }
    app.go(Screen::Library);
    settle()?;
    if find(main, "selection-bar").is_some() || find(main, "import-status").is_some()
        || find(main, "book-1").is_none() {
        return Err("biblioteca B sem item comum ou com seleção ou resumo de A".into());
    }
    exit.emit_clicked();
    button("select-mode")?.emit_clicked();
    all.emit_clicked();
    settle()?;
    count("Nenhum item marcado")?;
    button("select-all")?.emit_clicked();
    clear.emit_clicked();
    settle()?;
    count("1 item marcado")?;
    capture(app.window(), &out.join("selecao-nova.png"))?;
    button("cite-open")?.emit_clicked();
    settle()?;
    let citation = gtk::Window::list_toplevels().into_iter()
        .filter_map(|w| w.downcast::<gtk::Window>().ok())
        .find(|w| w.widget_name() == "cite-window" && w.is_visible())
        .ok_or("janela de citação ausente")?;
    let generate = find(citation.upcast_ref(), "cite-generate")
        .and_then(|b| b.downcast::<gtk::Button>().ok()).ok_or("Gerar ausente")?;
    app.use_library(reopened);
    settle()?;
    // A janela ociosa de B não segura a trava e o clique tardio não pede citações a A.
    println!("Citação de B ainda visível ao reabrir o banco: {}", citation.is_visible());
    let _available = mai_app::Library::open(&other, second_config).map_err(|e| e.message())?;
    generate.emit_clicked();
    if citation.is_visible() { return Err("Gerar ainda ativo após a troca".into()); }
    settle()?;
    app.go(Screen::Library);
    settle()?;
    if find(main, "selection-bar").is_some() { return Err("seleção reapareceu em A".into()); }
    println!("PASS seleção na atualização, troca, eventos antigos, destino BibTeX, citação e reabertura");
    Ok(())
}

fn appearance_option(app: &std::rc::Rc<App>, id: &str) -> Result<(), String> {
    let menu = find(app.window().upcast_ref(), "appearance-menu")
        .and_then(|w| w.downcast::<gtk::MenuButton>().ok())
        .ok_or("menu de aparência ausente")?;
    menu.popup();
    let popover = menu.popover().ok_or("opções de aparência ausentes")?;
    let option = find(popover.upcast_ref(), id)
        .and_then(|w| w.downcast::<gtk::CheckButton>().ok())
        .ok_or_else(|| format!("opção de aparência ausente: {id}"))?;
    option.set_active(true);
    menu.popdown();
    if !app.pump_until_settled(Duration::from_millis(150)) {
        return Err(format!("a aparência não assentou: {id}"));
    }
    if let Some(error) = app.error_message() {
        return Err(error);
    }
    Ok(())
}

fn has_widget(root: &gtk::Widget, test: &impl Fn(&gtk::Widget) -> bool) -> bool {
    test(root) || {
        let mut child = root.first_child();
        let mut found = false;
        while let Some(widget) = child {
            if has_widget(&widget, test) {
                found = true;
                break;
            }
            child = widget.next_sibling();
        }
        found
    }
}

fn appearance_smoke(
    app: &std::rc::Rc<App>,
    dirs: &AppDirs,
    featured: i64,
    covered: i64,
) -> Result<(), String> {
    let root: &gtk::Widget = app.window().upcast_ref();
    let settle = || {
        if app.pump_until_settled(Duration::from_millis(150)) {
            Ok(())
        } else {
            Err("a tela não assentou".to_string())
        }
    };
    for (theme, nav, shelves, dark) in [
        (false, false, false, false),
        (true, false, false, false),
        (true, true, false, true),
        (false, true, true, true),
        (false, false, false, false),
    ] {
        for (kind, second) in [("theme", theme), ("nav", nav), ("shelves", shelves), ("mode", dark)] {
            appearance_option(app, &format!("appearance-{kind}-{}", if second { "second" } else { "first" }))?;
        }
        let saved = mai_app::Preferences::load(dirs).map_err(|e| e.message())?.appearance;
        if (saved.modern_theme, saved.modern_navigation, saved.modern_shelves) != (theme, nav, shelves) {
            return Err("as escolhas de aparência não foram gravadas separadamente".into());
        }
        if !gtk::Settings::default().is_some_and(|s| s.property::<bool>("gtk-application-prefer-dark-theme") == dark) {
            return Err("o modo claro/escuro divergiu da escolha".into());
        }
        app.go(Screen::Home);
        settle()?;
        if has_widget(root, &|w| w.has_css_class("hero-status")) != theme {
            return Err("o estilo do destaque não acompanha o tema".into());
        }
        app.go(Screen::Library);
        settle()?;
        let card = find(root, &format!("book-{featured}")).ok_or("cartão sintético ausente")?;
        if has_widget(root, &|w| w.has_css_class("shelf-section")) != shelves
            || find(&card, "generated-cover-art").is_some() != shelves
        {
            return Err("a aparência da prateleira e da capa de reserva não acompanha a escolha".into());
        }
        app.go(Screen::Book(covered));
        settle()?;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !has_widget(root, &|w| w.is::<gtk::Picture>() && w.has_css_class("cover")) {
            if std::time::Instant::now() >= deadline {
                return Err("a capa cadastrada não substituiu a capa de reserva".into());
            }
            let context = gtk::glib::MainContext::default();
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    println!("PASS aparência independente, sem mudar a capa cadastrada");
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
    if std::env::args().nth(2).is_none() {
        // A série de design da #37 retrata a combinação moderna, sem mudar o padrão do aplicativo.
        mai_app::Preferences {
            appearance: mai_app::Appearance {
                modern_theme: true,
                modern_navigation: true,
                modern_shelves: true,
            },
            ..Default::default()
        }.save(&dirs).map_err(|e| e.message())?;
    }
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
    if std::env::args().nth(2).as_deref() == Some("--sessions") {
        resize(900, 700);
        return session_shots(&app, &dirs, &root, out);
    }
    if std::env::args().nth(2).as_deref() == Some("--book") {
        app.use_library(mai_app::Library::create(&dirs, dirs.default_db()).map_err(|e|e.message())?);
        resize(900, 700);
        return book_shots(&app, out);
    }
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
    if std::env::args().nth(2).as_deref() == Some("--appearance") {
        let covered = library.snapshot().map_err(|e| e.message())?.books.iter()
            .find(|book| book.id != featured).ok_or("faltam dois livros sintéticos")?.id;
        let logo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packaging/logo/mai-logo-256.png");
        let image = mai_app::read_cover_file(&logo).map_err(|e| format!("capa inválida: {e:?}"))?;
        library.set_cover(covered, &image).map_err(|e| e.message())?;
        app.use_library(library);
        resize(900, 700);
        return appearance_smoke(&app, &dirs, featured, covered);
    }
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
        return reference_shots(&app, featured, out, &root);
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
    for (name, screen) in screens {
        resize(900, if screen == Screen::Home { 2500 } else { 1700 });
        app.go(screen);
        shot(&format!("{name}-900px-escuro"))?;
    }
    // Margens do tema nas caixas aninhadas da grade já estreitaram títulos e afastaram legendas.
    resize(900, 700);
    app.go(Screen::Library);
    shot("02-prateleiras-compactas")?;
    let card_size = || find(window.upcast_ref(), &format!("book-{featured}"))
        .filter(|w| w.width() > 0 && w.height() > 0)
        .map(|w| (w.width(), w.height())).ok_or("cartão sem tamanho");
    let shelf = card_size()?;
    find(window.upcast_ref(), "view-grid").and_then(|w| w.downcast::<gtk::Button>().ok())
        .ok_or("falta o botão Grade")?.emit_clicked();
    shot("02-grade-compacta")?;
    let grid = card_size()?;
    if shelf != grid {
        return Err(format!("cartão muda de tamanho entre prateleira {shelf:?} e grade {grid:?}"));
    }
    // As outras instâncias instalam seus próprios temas no mesmo monitor.
    progress_shots(&root, out)?;
    update_card_shots(&root, out)?;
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
        let missing = find(window.upcast_ref(), "book-missing")
            .and_then(|w| w.downcast::<gtk::Expander>().ok()).ok_or("dados ausentes sem acesso")?;
        if missing.is_expanded() {
            return Err("a ficha abriu com todos os dados ausentes em destaque".into());
        }
        missing.set_expanded(true);
        if !app.pump_until_settled(Duration::from_millis(300))
            || !find(window.upcast_ref(), "book-synopsis").is_some_and(|s| s.is_mapped())
            || !find(window.upcast_ref(), "book-online-reviews").is_some_and(|r| r.is_mapped())
        {
            return Err("overview metadata or review sources missing".into());
        }
        missing.set_expanded(false);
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
        let menu = |w: &gtk::Window, id: &str| find(w.upcast_ref(), id)
            .and_then(|v| v.downcast::<gtk::DropDown>().ok()).ok_or("menu de destaque ausente");
        let comment = |w: &gtk::Window| find(w.upcast_ref(), "highlight-comment")
            .and_then(|v| v.downcast::<gtk::TextView>().ok()).map(|v|v.buffer()).ok_or("comentário");
        let save = |w: &gtk::Window| find(w.upcast_ref(), "highlight-save")
            .and_then(|v| v.downcast::<gtk::Button>().ok()).ok_or("salvar destaque");
        let field = menu(&editor, "highlight-field")?;
        if !save(&editor)?.is_sensitive() || !field.is_sensitive() {
            return Err("novo destaque deve permitir salvar a seleção e escolher o campo".into());
        }
        field.set_selected(2);
        editor.close();
        editor.close();
        reader.close();
        app.window().close();
        settle()?;
        let question = discard_question(&editor)?;
        question.close();
        settle()?;
        drop(question);
        if !editor.is_sensitive() || field.selected() != 2 || !reader.is_visible() || !app.window().is_visible() {
            return Err("o cancelamento perdeu o campo ou fechou o leitor".into());
        }
        let original = "Apresentar os fundamentos da programação.";
        comment(&editor)?.set_text(original);
        save(&editor)?.emit_clicked();
        save(&editor)?.emit_clicked();
        editor.close();
        reader.close();
        settle()?;
        if editor.is_visible() || !reader.is_visible() { return Err("saída durante a gravação".into()); }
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
        let search = find(matrix.upcast_ref(), "matrix-search").and_then(|v| v.downcast::<gtk::Entry>().ok()).ok_or("busca ausente")?;
        let submit = find(matrix.upcast_ref(), "matrix-submit").ok_or("botão de busca ausente")?;
        search.set_text(&"á".repeat(201));
        search.emit_activate();
        if submit.is_sensitive() || !matrix.is_visible() || quote.is_mapped() {
            return Err("a busca longa fechou a matriz ou manteve resultados antigos".into());
        }
        search.set_text("Objetivo");
        if !submit.is_sensitive() { return Err("correção da busca não reabilitou a consulta".into()); }
        search.set_text("");
        settle()?;
        if !quote.is_mapped() || submit.is_sensitive() { return Err("limpar a busca não restaurou os destaques".into()); }
        capture(&matrix,&out.join("fichamento.png"))?;
        let action = |matrix: &gtk::Window, name: &str| -> Result<(),String> {
            let menu = find(matrix.upcast_ref(), "matrix-actions")
                .and_then(|v|v.downcast::<gtk::MenuButton>().ok()).ok_or("menu de ações ausente")?;
            menu.popup();
            settle()?;
            if !find(matrix.upcast_ref(), name).is_some_and(|v| v.is_mapped()) {
                return Err(format!("ação não visível no menu: {name}"));
            }
            click(matrix, name)?;
            if menu.is_active() {return Err("o menu ficou aberto atrás da janela".into());}
            Ok(())
        };
        action(&matrix, "matrix-edit")?;
        let edit = window("highlight-window")?;
        let color = menu(&edit, "highlight-color")?;
        if save(&edit)?.is_sensitive() || menu(&edit, "highlight-field")?.is_sensitive() {
            return Err("destaque existente sem alteração permite salvar ou mudar o campo".into());
        }
        let initial = color.selected();
        color.set_selected(2);
        if !save(&edit)?.is_sensitive() { return Err("alteração só da cor ignorada".into()); }
        color.set_selected(initial);
        if save(&edit)?.is_sensitive() { return Err("cor restaurada deixou um rascunho".into()); }
        let note = comment(&edit)?;
        let invalid = "x".repeat(4_001);
        note.set_text(&invalid);
        click(&edit, "highlight-save")?;
        if !edit.is_sensitive() || !find(edit.upcast_ref(), "highlight-error").is_some_and(|w| w.is_visible())
            || note.text(&note.start_iter(), &note.end_iter(), true).as_str() != invalid {
            return Err("erro de validação não preservou o comentário".into());
        }
        note.set_text("Descartar esta edição");
        for _ in 0..2 {
            edit.close();
            matrix.close();
            reader.close();
            app.window().close();
        }
        settle()?;
        if !discard_changes(discard_question(&edit)?.upcast_ref()) { return Err("descarte ausente".into()); }
        settle()?;
        if edit.is_visible() || !matrix.is_visible() || !reader.is_visible() || !app.window().is_visible() {
            return Err("descarte fechou outra janela".into());
        }
        action(&matrix, "matrix-edit")?;
        let edit = window("highlight-window")?;
        let note = comment(&edit)?;
        if note.text(&note.start_iter(), &note.end_iter(), true) != original {
            return Err("descarte gravou o comentário".into());
        }
        let revised = "Comparar com o segundo capítulo.";
        note.set_text(revised);
        menu(&edit, "highlight-color")?.set_selected(2);
        click(&edit, "highlight-save")?;
        let blue = gtk::gdk::RGBA::parse("#83c0ff").map_err(|e|e.to_string())?;
        if content("reader-text")?.buffer() != marked
            || !marked.start_iter().tags().iter().any(|tag| tag.background_rgba().as_ref() == Some(&blue)) {
            return Err("a cor do destaque não mudou na página já aberta".into());
        }
        let matrix = window("matrix-window")?;
        action(&matrix, "matrix-edit")?;
        let edit = window("highlight-window")?;
        let note = comment(&edit)?;
        if note.text(&note.start_iter(), &note.end_iter(), true) != revised
            || menu(&edit, "highlight-color")?.selected() != 2 {
            return Err("mudança de comentário ou cor não persistiu".into());
        }
        edit.close();
        settle()?;
        if edit.is_visible() || !matrix.is_visible() { return Err("saída sem alteração".into()); }
        matrix.close();
        settle()?;
        if matrix.is_visible() || !reader.is_visible() { return Err("fechamento do fichamento bloqueado".into()); }
        println!("PASS rascunho, validação, descarte, edição e reabertura de destaque");
        click(&reader, "reader-matrix")?;
        let matrix = window("matrix-window")?;
        action(&matrix,"matrix-link")?;click(&window("relation-window")?,"relation-save")?;
        let graph=window("graph-window")?;
        if graph.transient_for().as_ref() != Some(&reader) {
            return Err("relações sem vínculo com o leitor".into());
        }
        if find(graph.upcast_ref(),"graph-edge").is_none(){return Err("relação não encontrada".into())}
        capture(&graph,&out.join("relacoes.png"))?;
        click(&graph,"similar-open")?;let related=window("similar-window")?;
        if find(related.upcast_ref(),"similar-ready").is_none(){return Err("similaridade indisponível".into())}
        capture(&related,&out.join("semelhantes.png"))?;
        related.close();
        settle()?;
        click(&graph, "graph-visit")?;
        let back = find(app.window().upcast_ref(), "resume-reader").ok_or("retorno ausente")?;
        if reader.is_visible() || graph.is_visible() || !back.is_mapped()
            || find(app.window().upcast_ref(), "screen-book").is_none() {
            return Err("leitor sobre a ficha relacionada ou sem retorno".into());
        }
        click(app.window(), "resume-reader")?;
        if !reader.is_visible() || back.is_visible() || !content("reader-text")?.is_mapped() {
            return Err("a volta à leitura não preservou a aba".into());
        }
        println!("PASS relação, sugestão, visita à ficha e retorno ao leitor");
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
        reader.close();
        settle()?;
        if reader.is_visible() || !app.window().is_visible() { return Err("fechamento do leitor bloqueado".into()); }
        println!("PASS leitor, marcador, renderização e OCR");return Ok(())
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
        let confirm=window("trash-confirm")?;
        let cancel_focused=|dialog:&gtk::Window|gtk::prelude::GtkWindowExt::focus(dialog)
            .is_some_and(|control|control.widget_name()=="trash-cancel");
        if !cancel_focused(&confirm){return Err("mover não inicia com foco em Cancelar".into())}
        click(&confirm,"trash-accept")?;
        click(app.window(),"trash-open")?;
        let bin=window("trash-window")?;
        if !purge{capture(&bin,&out.join("lixeira.png"))?;click(&bin,"trash-restore")?}
        else{
            click(&bin,"trash-purge")?;
            let dialog=window("trash-confirm")?;
            if !cancel_focused(&dialog){return Err("excluir não inicia com foco em Cancelar".into())}
            click(&dialog,"trash-cancel")?;
            if dialog.is_visible() || !bin.is_visible(){return Err("cancelar não voltou à lixeira".into())}
            click(&bin,"trash-purge")?;
            let dialog=window("trash-confirm")?;
            capture(&dialog,&out.join("excluir.png"))?;
            click(&dialog,"trash-accept")?;
            if bin.is_visible(){return Err("lista anterior ainda aberta".into())}
        }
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
