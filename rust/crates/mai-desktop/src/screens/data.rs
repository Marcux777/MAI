use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use mai_desktop_core::organize as words;
use mai_desktop_core::review as review_words;
use mai_desktop_core::update::{check_option_texts, internet_note};
use mai_desktop_core::{self as core, Snapshot};

use crate::app::{App, OrganizerGate};
use crate::widgets::{self, button, classed, hbox, label, page_title, panel, vbox};

/// Botão de uma ação sobre o acervo aberto.
fn action(app: &Rc<App>, name: &str, text: &str, run: impl Fn(&Rc<App>) + 'static) -> gtk::Button {
    let app = Rc::clone(app);
    let item = button(text, &[], move || run(&app));
    item.set_widget_name(name);
    item
}

pub(crate) fn build(app: &Rc<App>, snapshot: &Rc<Snapshot>) -> gtk::Widget {
    let english = app.language() == mai_core::reading::UiLanguage::En;
    let column = vbox(22);
    column.append(&page_title(
        if english { "Settings" } else { "Configurações" },
        if english { "Your library stays on your computer. No account or server required." } else { "Sua biblioteca fica no seu computador. Sem conta e sem servidor." },
    ));

    // Aparência: título à esquerda, escolha Claro | Escuro à direita.
    let look = classed(hbox(16), &["panel"]);
    let words = vbox(4);
    words.set_hexpand(true);
    words.append(&label(if english { "Appearance" } else { "Aparência" }, &["h2"]));
    words.append(&label(if english { "Green, yellow and blue in both modes." } else { "Verde, amarelo e azul nos dois modos." }, &["muted", "small"]));
    look.append(&words);
    let handle = Rc::clone(app);
    look.append(&widgets::segmented(
        &[(if english { "Light" } else { "Claro" }, !app.dark()), (if english { "Dark" } else { "Escuro" }, app.dark())],
        move |i| handle.set_dark(i == 1),
    ));
    column.append(&look);

    let saving = app.state.borrow().saving_preferences;
    let languages = classed(hbox(16), &["panel"]);
    let title = label(if english { "Language" } else { "Idioma" }, &["h2"]);
    title.set_hexpand(true);
    languages.append(&title);
    let handle = Rc::clone(app);
    let selection = widgets::segmented(
        &[("Português", !english), ("English", english)],
        move |i| handle.change_preferences(|prefs| {
            prefs.language = Some(if i == 0 { "pt" } else { "en" }.into());
        }),
    );
    selection.set_widget_name("language-choice");
    selection.set_sensitive(!saving);
    languages.append(&selection);
    column.append(&languages);

    // Internet: o que sai do computador e a chave para desligar.
    let online = app.online_lookups();
    let net = classed(hbox(16), &["panel"]);
    net.set_widget_name("privacy-panel");
    let words = vbox(4);
    words.set_hexpand(true);
    words.append(&label("Internet", &["h2"]));
    let lookup = core::enrich::texts(app.language());
    words.append(&label(if online { lookup.internet_on } else { lookup.internet_off }, &["muted", "small"]));
    if online && !app.state.borrow().preferences.disabled.contains(&mai_app::LookupKind::Automatic) {
        let automatic = label(lookup.automatic, &["muted", "small"]);
        automatic.set_widget_name("automatic-lookup");
        words.append(&automatic);
    }
    if online {
        let destinations = label(internet_note(app.language()), &["muted", "small"]);
        destinations.set_widget_name("internet-destinations");
        words.append(&destinations);
    }
    net.append(&words);
    let handle = Rc::clone(app);
    let choice = widgets::segmented(
        &[(if english { "On" } else { "Ligadas" }, online), (if english { "Off" } else { "Desligadas" }, !online)],
        move |i| handle.set_online_lookups(i == 0),
    );
    choice.set_widget_name("online-lookups");
    net.append(&choice);
    column.append(&net);

    use mai_app::LookupKind::*;
    let checks = panel(if english { "Online searches" } else { "Consultas online" });
    for (kind, id, pt, en) in [
        (Books, "books", "Adicionar livro", "Add book"),
        (Articles, "articles", "Adicionar artigo", "Add article"),
        (Covers, "covers", "Buscar capas", "Search covers"),
        (Import, "import", "Metadados na importação", "Metadata during import"),
        (Automatic, "automatic", "Pesquisa automática do acervo", "Automatic library searches"),
        (Manual, "manual", "Pesquisar novamente", "Search again"),
    ] {
        let check = gtk::CheckButton::with_label(if english { en } else { pt });
        check.set_widget_name(&format!("lookup-{id}"));
        check.set_active(!app.state.borrow().preferences.disabled.contains(&kind));
        check.set_sensitive(!saving && online);
        let handle = Rc::clone(app);
        check.connect_toggled(move |button| {
            handle.change_preferences(|prefs| {
                prefs.disabled.retain(|v| *v != kind);
                if !button.is_active() {
                    prefs.disabled.push(kind);
                }
            });
        });
        checks.append(&check);
    }
    column.append(&checks);

    // Atualizações: buscar ao abrir (SPEC-UPD R12).
    column.append(&update_option(app));

    // Acervo: faixa amarela, caminho em destaque, pastas e ações.
    let library = classed(panel(app.tr("Seu acervo", "Your library")), &["yellow-left"]);
    let where_ = classed(hbox(12), &["pathbox"]);
    let path = label(&snapshot.db_path.display().to_string(), &["mono"]);
    path.set_selectable(true);
    path.set_widget_name("db-path");
    path.set_hexpand(true);
    where_.append(&path);
    let size = widgets::tag(&core::file_size(snapshot.db_bytes), &["muted", "small"]);
    size.set_valign(gtk::Align::Center);
    where_.append(&size);
    library.append(&where_);
    if let Some(open) = app.library() {
        let config = open.config();
        let mut folders = vec![format!("{}: {}", app.tr("Importação", "Import"), config.uploads_dir.display())];
        folders.extend(config.source_dirs.iter().map(|d| format!("{}: {}", app.tr("Livros", "Books"), d.display())));
        folders.extend(config.library_dirs.iter().map(|d| format!("{}: {}", app.tr("Organizada", "Organized"), d.display())));
        let list = label(&folders.join("\n"), &["small", "muted"]);
        list.set_selectable(true);
        library.append(&list);
    }
    let actions = hbox(10);
    let change = {
        let app = Rc::clone(app);
        button(app.tr("Trocar de acervo ou ajustar pastas", "Switch library or change folders"), &[], move || app.choose_again())
    };
    actions.append(&change);
    if let Some(folder) = snapshot.db_path.parent().map(std::path::Path::to_path_buf) {
        let app = Rc::clone(app);
        actions.append(&button(app.tr("Abrir a pasta", "Open folder"), &[], move || app.launch(&folder)));
    }
    library.append(&actions);
    let keep = widgets::flow(8);
    keep.set_widget_name("safekeeping");
    keep.append(&action(app, "backup-now", app.tr("Fazer cópia de segurança…", "Back up…"), super::safekeeping::backup));
    keep.append(&action(app, "restore-backup", app.tr("Restaurar de uma cópia…", "Restore from backup…"), super::safekeeping::restore));
    keep.append(&action(app, "export-json", app.tr("Exportar tudo (JSON)…", "Export everything (JSON)…"), |app| {
        super::safekeeping::export(app, mai_app::ExportFormat::Json)
    }));
    keep.append(&action(app, "export-csv", app.tr("Exportar CSV (Goodreads)…", "Export CSV (Goodreads)…"), |app| {
        super::safekeeping::export(app, mai_app::ExportFormat::GoodreadsCsv)
    }));
    library.append(&keep);
    library.append(&label(
        app.tr("A cópia é conferida após a gravação. Restaurar cria outro acervo e mantém o atual. Só sua conta pode ler os arquivos exportados.",
               "Backups are verified after saving. Restoring creates a separate library and keeps the current one. Only your account can read exported files."),
        &["muted", "small"],
    ));
    column.append(&library);

    // Duas colunas: o que já funciona hoje.
    let import = panel(app.tr("Importar arquivos", "Import files"));
    let message = if online && !app.state.borrow().preferences.disabled.contains(&Import) {
        let sources = core::enrich::texts(app.language()).sources;
        if english {
            format!("EPUB, PDF and MOBI files are copied and identified using {sources}. Originals stay in place.")
        } else {
            format!("EPUB, PDF e MOBI são copiados e identificados nas fontes abertas ({sources}). Os originais não são movidos.")
        }
    } else {
        app.tr("A importação usa os dados do próprio arquivo e mantém o original. A pesquisa automática do acervo é independente.",
               "Import uses local file metadata and keeps the original. Automatic library searches are configured separately.").into()
    };
    import.append(&label(&message, &["muted"]));
    let pick = {
        let app = Rc::clone(app);
        button(app.tr("Escolher arquivos", "Choose files"), &["primary"], move || app.pick_files())
    };
    pick.set_halign(gtk::Align::Start);
    import.append(&pick);
    import.append(&label(app.tr("Também dá para arrastar os arquivos para a janela.", "You can also drag files into this window."), &["muted", "small"]));

    // A fila de tarefas é a do servidor e do vigia de pastas; a importação por esta janela não passa por ela
    // (QA F6: "Nenhuma tarefa registrada" logo depois de importar parecia erro).
    let tasks = panel(app.tr("Tarefas do servidor", "Server tasks"));
    if snapshot.tasks.is_empty() {
        tasks.append(&label(
            app.tr("Nenhuma tarefa do servidor ou do vigia de pastas. As importações feitas nesta janela aparecem na barra de baixo.",
                   "No server or folder watcher tasks. Imports started here appear in the bottom bar."),
            &["muted"],
        ));
    }
    for task in &snapshot.tasks {
        let when = task.created_at.clone().unwrap_or_default();
        tasks.append(&label(
            &format!("#{} · {} · {} · {when}", task.id, task.kind, task.status),
            &["small"],
        ));
    }
    column.append(&widgets::columns(20, &[import.upcast_ref(), tasks.upcast_ref()]));

    let organize = panel(app.tr("Organizador de arquivos", "File organizer"));
    organize.append(&label(app.tr("Veja os nomes e destinos sugeridos para os ebooks do acervo, sem mover nada.", "Preview suggested ebook names and destinations without moving files."), &["muted"]));
    let handle = Rc::clone(app);
    let preview = button(app.tr("Ver prévia", "Preview"), &["primary"], move || super::organize_preview::open(&handle));
    preview.set_widget_name("open-organize-preview");
    preview.set_halign(gtk::Align::Start);
    organize.append(&preview);
    organize.append(&organizations(app));
    column.append(&organize);
    column.append(&review_panel(app));

    column.append(&label(app.tr("Próximas etapas", "Coming soon"), &["h2"]));
    column.append(&widgets::soon_grid(
        &[
            (app.tr("Trazer seu histórico", "Import your history"), app.tr("CSV do Goodreads ou do Skoob.", "Goodreads or Skoob CSV.")),
            (app.tr("Quando estiver online", "Online discovery"), app.tr("Lançamentos, recomendações e capas do Open Library.", "New releases and recommendations.")),
            (app.tr("Lembretes", "Reminders"), app.tr("Aviso quando um livro em leitura ficar parado.", "A reminder when you stop reading a book.")),
        ],
        3,
    ));
    super::scrolled(&column)
}

/// Opção "Buscar atualizações ao abrir". Sem canal de publicação na compilação ela não vale, e diz isso.
fn update_option(app: &Rc<App>) -> gtk::Box {
    let texts = check_option_texts(app.language());
    let (on, broken) = {
        let state = app.state.borrow();
        (state.updates.check_on_open, state.updates_broken)
    };
    let channel = mai_app::update::channel_compiled();
    let panel = classed(hbox(16), &["panel"]);
    panel.set_widget_name("updates-panel");
    let words = vbox(4);
    words.set_hexpand(true);
    words.append(&label(texts.label, &["h2"]));
    let note = if !channel {
        texts.no_channel
    } else if broken {
        texts.unreadable
    } else if on {
        texts.help_on
    } else {
        texts.help_off
    };
    let note = label(note, &["muted", "small"]);
    note.set_widget_name("check-updates-note");
    words.append(&note);
    panel.append(&words);
    let handle = Rc::clone(app);
    let choice = widgets::segmented(
        &[(texts.on, on && !broken), (texts.off, !on || broken)],
        move |i| handle.set_check_updates(i == 0),
    );
    choice.set_widget_name("check-updates");
    choice.set_sensitive(channel);
    panel.append(&choice);
    panel
}

/// "Organizações feitas": as últimas dez, com "Desfazer" (que pede confirmação).
fn organizations(app: &Rc<App>) -> gtk::Box {
    let texts = words::texts(app.language());
    let list = vbox(6);
    list.set_widget_name("organizations-done");
    list.append(&label(texts.history, &["strong"]));
    let (records, gate, importing) = {
        let state = app.state.borrow();
        (state.organizations.clone(), state.organizer.clone(), state.imports.running)
    };
    match &gate {
        OrganizerGate::Checking => list.append(&label(texts.checking, &["muted", "small"])),
        OrganizerGate::Blocked(code) => list.append(&label(&words::blocked(app.language(), code), &["muted", "small"])),
        OrganizerGate::Ready => {}
    }
    if records.is_empty() {
        list.append(&label(texts.history_empty, &["muted", "small"]));
    }
    for record in records {
        let row = hbox(10);
        let when = record.created_at.clone().unwrap_or_default();
        let line = label(&words::history_line(app.language(), &when, &record.folder, record.moved, record.failed), &["small"]);
        line.set_hexpand(true);
        row.append(&line);
        if record.undoable {
            let handle = Rc::clone(app);
            let undo = button(texts.undo, &[], move || super::organize_run::confirm_undo(&handle, record.clone()));
            undo.set_sensitive(gate == OrganizerGate::Ready && !importing);
            row.append(&undo);
        }
        list.append(&row);
    }
    list
}

/// "Revisão": os livros com pontuação intermediária que esperam uma decisão (P3.1).
fn review_panel(app: &Rc<App>) -> gtk::Box {
    let texts = review_words::texts(app.language());
    let count = app.state.borrow().review_pending;
    let panel = panel(texts.title);
    panel.set_widget_name("review-panel");
    if count == 0 {
        panel.append(&label(texts.empty, &["muted"]));
    }
    let handle = Rc::clone(app);
    let open = button(&review_words::pending_label(app.language(), count), &["primary"], move || super::review::open(&handle));
    open.set_widget_name("open-review");
    open.set_halign(gtk::Align::Start);
    panel.append(&open);
    panel
}
