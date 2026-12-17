//! Escolha explícita do acervo (R1): nada vem marcado e as pastas são conferidas antes de abrir.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib};
use mai_app::{candidates, suggest_folders, LibraryConfig};
use mai_desktop_core as core;

use crate::app::App;
use crate::widgets::{button, classed, hbox, label, page_title, panel, vbox};

pub(crate) fn build(app: &Rc<App>) -> gtk::Widget {
    let column = vbox(20);
    let form = app.state.borrow().chooser.form.clone();
    if form.is_none() {
        column.append(&page_title(
            "Seu acervo",
            "Escolha o acervo que deseja abrir neste computador.",
        ));
    }
    upgrade_offer(app, &column);
    match form {
        Some(config) => column.append(&folders(app, config)),
        None => column.append(&choices(app)),
    }
    super::scrolled(&column)
}

fn pick_catalog(app: &Rc<App>) {
    let picker = gtk::FileDialog::builder().title("Escolher banco SQLite do MAI").modal(true).build();
    let weak = Rc::downgrade(app);
    picker.open(Some(app.window()), gio::Cancellable::NONE, move |answer| {
        let (Some(app), Ok(file)) = (weak.upgrade(), answer) else { return };
        let Some(source) = file.path() else { return app.fail("Escolha um arquivo local.".into()) };
        let dialog = gtk::AlertDialog::builder()
            .message("Importar como novo acervo?")
            .detail(format!(
                "{}\n\nApenas a cópia será atualizada. Depois, confira as pastas para acessar os arquivos vinculados.",
                source.display()
            ))
            .buttons(["Cancelar", "Importar"]).default_button(0).cancel_button(0).modal(true).build();
        dialog.choose(Some(app.window()), gio::Cancellable::NONE, move |choice| {
            if let (Some(app), Ok(1)) = (weak.upgrade(), choice) {
                import_catalog(&app, source);
            }
        });
    });
}

fn import_catalog(app: &Rc<App>, source: PathBuf) {
    if app.library().is_some() || app.state.borrow().busy {
        return;
    }
    app.state.borrow_mut().busy = true;
    app.render();
    let handle = Rc::clone(app);
    let dirs = app.environment.dirs.clone();
    app.background(async move {
        let original = source.clone();
        let result = gio::spawn_blocking(move || mai_app::import_catalog(&dirs, &source)).await;
        handle.state.borrow_mut().busy = false;
        match result {
            Ok(Ok(report)) => {
                let mut config = suggest_folders(&handle.environment.dirs, &original, &handle.environment.lookup);
                config.db_path = report.path.clone();
                handle.choose_again(Some(config));
                let summary = format!(
                    "Obras: {} · Edições: {} · Arquivos registrados: {} · Estantes: {}\n\nNovo banco: {}\n\nConfira as pastas antes de abrir.",
                    report.works, report.editions, report.files, report.collections, report.path.display()
                );
                gtk::AlertDialog::builder().message("Acervo importado").detail(summary)
                    .modal(true).buttons(["Fechar"]).build().show(Some(handle.window()));
            }
            Ok(Err(error)) => handle.fail(error.message()),
            Err(_) => handle.fail("Falha interna ao importar o acervo.".into()),
        }
    });
}

fn ask_folders(app: &Rc<App>, db_path: PathBuf) {
    let config = {
        let state = app.state.borrow();
        match &state.config.library {
            // As pastas já confirmadas deste acervo são mantidas.
            Some(known) if known.db_path == db_path => known.clone(),
            _ => suggest_folders(&app.environment.dirs, &db_path, &app.environment.lookup),
        }
    };
    {
        let mut state = app.state.borrow_mut();
        state.chooser.focus_destination = false;
        if state.chooser.refused_folder.as_ref().is_some_and(|(db, _)| *db != db_path) {
            state.chooser.refused_folder = None;
            state.error = None;
        }
        state.chooser.form = Some(config);
        // Outro acervo escolhido: a oferta de atualização do anterior não vale mais.
        if state.chooser.upgrade_needed.as_ref().is_some_and(|old| old.db_path != db_path) {
            state.chooser.upgrade_needed = None;
        }
    }
    app.render();
}

/// Oferta de atualização, mostrada só depois de uma abertura parar por causa da estrutura antiga.
fn upgrade_offer(app: &Rc<App>, column: &gtk::Box) {
    let Some(config) = app.state.borrow().chooser.upgrade_needed.clone() else { return };
    let offer = classed(vbox(8), &["notice"]);
    offer.set_widget_name("upgrade-offer");
    offer.append(&label(
        &format!(
            "{} precisa de uma atualização de estrutura para abrir nesta versão. A MAI faz uma cópia de \
             segurança conferida antes e pede a sua confirmação.",
            config.db_path.display()
        ),
        &[],
    ));
    let app = Rc::clone(app);
    let start = button("Atualizar este acervo…", &["primary"], move || {
        super::safekeeping::upgrade(&app, config.clone())
    });
    start.set_widget_name("upgrade-library");
    start.set_halign(gtk::Align::Start);
    offer.append(&start);
    column.append(&offer);
}

fn choices(app: &Rc<App>) -> gtk::Box {
    let column = vbox(20);
    let configured = app.state.borrow().config.library.clone();
    // Só `lstat` de poucos caminhos conhecidos: nada é aberto.
    let found = candidates(&app.environment.dirs, &app.environment.lookup, configured.as_ref());
    let existing = panel("Acervos encontrados");
    if found.is_empty() {
        existing.append(&label("Nenhum acervo conhecido neste computador.", &["muted"]));
    }
    for candidate in found {
        let row = hbox(16);
        row.set_widget_name("candidate");
        let info = vbox(2);
        info.set_hexpand(true);
        info.append(&label(&candidate.path.display().to_string(), &["strong"]));
        let when = candidate
            .modified
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| glib::DateTime::from_unix_local(d.as_secs() as i64).ok())
            .and_then(|d| d.format("%d/%m/%Y %H:%M").ok())
            .map(|d| d.to_string())
            .unwrap_or_default();
        info.append(&label(
            &format!("{} · {} · alterado em {when}", candidate.origin, core::file_size(candidate.size)),
            &["muted", "small"],
        ));
        row.append(&info);
        let (app, path) = (Rc::clone(app), candidate.path.clone());
        row.append(&button("Usar este", &[], move || ask_folders(&app, path.clone())));
        existing.append(&row);
    }
    let other = {
        let app = Rc::clone(app);
        button("Escolher outro arquivo…", &[], move || pick_database(&app))
    };
    other.set_halign(gtk::Align::Start);
    existing.append(&other);
    column.append(&existing);

    let previous = panel("Importar acervo de outra versão do MAI");
    previous.append(&label(
        "Feche o MAI de origem. A importação cria uma cópia do banco SQLite e preserva o original. Os ebooks ficam nas pastas de origem.",
        &["muted"],
    ));
    let handle = Rc::clone(app);
    let import = button("Importar acervo SQLite…", &[], move || pick_catalog(&handle));
    import.set_widget_name("import-sqlite");
    import.set_halign(gtk::Align::Start);
    previous.append(&import);
    column.append(&previous);

    let lost = panel("Recuperar de uma cópia de segurança");
    lost.append(&label(
        "Cria um acervo novo a partir de uma cópia feita pela MAI. Nenhum acervo existente é alterado.",
        &["muted"],
    ));
    let restore = {
        let app = Rc::clone(app);
        button("Restaurar de uma cópia…", &[], move || super::safekeeping::restore(&app))
    };
    restore.set_widget_name("restore-from-chooser");
    restore.set_halign(gtk::Align::Start);
    lost.append(&restore);
    column.append(&lost);

    let new = panel("Começar um acervo novo");
    let default = app.environment.dirs.default_db();
    new.append(&label(
        &format!("Um banco vazio, criado só se o arquivo ainda não existir. Padrão: {}", default.display()),
        &["muted"],
    ));
    let actions = hbox(10);
    let create = {
        let (app, path) = (Rc::clone(app), default.clone());
        button("Criar acervo novo", &["primary"], move || app.create(path.clone()))
    };
    create.set_widget_name("create-default");
    create.set_sensitive(std::fs::symlink_metadata(&default).is_err());
    actions.append(&create);
    let elsewhere = {
        let app = Rc::clone(app);
        button("Criar em outro lugar…", &[], move || pick_new_database(&app))
    };
    actions.append(&elsewhere);
    new.append(&actions);
    column.append(&new);
    column
}

fn pick_database(app: &Rc<App>) {
    let dialog = gtk::FileDialog::builder().title("Escolher o banco do acervo").build();
    let weak = Rc::downgrade(app);
    dialog.open(Some(&app.window), gio::Cancellable::NONE, move |chosen| {
        if let (Some(app), Ok(file)) = (weak.upgrade(), chosen) {
            if let Some(path) = file.path() {
                ask_folders(&app, path);
            }
        }
    });
}

fn pick_new_database(app: &Rc<App>) {
    let dialog = gtk::FileDialog::builder()
        .title("Onde criar o acervo novo")
        .initial_name("mai.db")
        .build();
    let weak = Rc::downgrade(app);
    dialog.save(Some(&app.window), gio::Cancellable::NONE, move |chosen| {
        if let (Some(app), Ok(file)) = (weak.upgrade(), chosen) {
            if let Some(path) = file.path() {
                // O serviço recusa um caminho que já existe.
                app.create(path);
            }
        }
    });
}

fn field(grid: &gtk::Box, title: &str, help: &str, value: &str) -> gtk::Entry {
    let block = vbox(4);
    block.append(&label(title, &["strong"]));
    block.append(&label(help, &["muted", "small"]));
    let entry = gtk::Entry::new();
    entry.update_property(&[gtk::accessible::Property::Label(title), gtk::accessible::Property::Description(help)]);
    entry.set_text(value);
    block.append(&entry);
    grid.append(&block);
    entry
}

const SEPARATOR: &str = "; ";

fn join(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(SEPARATOR)
}

fn split(text: &str) -> Vec<PathBuf> {
    text.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// Seleciona só o caminho recusado. GTK conta caracteres, inclusive nos nomes com acentos.
fn focus_refused(entry: &gtk::Entry, paths: &[PathBuf], refused: &Path) -> bool {
    let Some(index) = paths.iter().position(|path| path == refused) else { return false };
    let start: usize = paths[..index]
        .iter()
        .map(|p| p.to_string_lossy().chars().count() + SEPARATOR.chars().count())
        .sum();
    let end = start + paths[index].to_string_lossy().chars().count();
    entry.connect_map(move |entry| {
        entry.grab_focus_without_selecting();
        entry.select_region(start as i32, end as i32);
    });
    true
}

fn folders(app: &Rc<App>, config: LibraryConfig) -> gtk::Box {
    let column = panel("Confira as pastas antes de abrir");
    column.set_widget_name("folders-form");
    column.append(&label(&config.db_path.display().to_string(), &["strong"]));
    column.append(&classed(
        label(
            "O app antigo da MAI não respeita a trava nova: feche-o antes de abrir. \
             Notas, leitura e importações passam a ser gravadas neste acervo.",
            &[],
        ),
        &["notice"],
    ));
    let uploads = field(
        &column,
        "Pasta de importação",
        "Os livros adicionados são copiados para cá.",
        &config.uploads_dir.display().to_string(),
    );
    let sources = field(
        &column,
        "Outras pastas com livros (opcional)",
        "Separe com ponto e vírgula. A interface só abre arquivos dentro das pastas desta tela.",
        &join(&config.source_dirs),
    );
    let libraries = field(
        &column,
        "Pastas de destino do organizador (opcional)",
        "Separe os caminhos com ponto e vírgula.",
        &join(&config.library_dirs),
    );
    {
        let chooser = &app.state.borrow().chooser;
        let correction = chooser.refused_folder.as_ref().is_some_and(|(_, path)| {
            focus_refused(&uploads, std::slice::from_ref(&config.uploads_dir), path)
                || focus_refused(&sources, &config.source_dirs, path)
                || focus_refused(&libraries, &config.library_dirs, path)
        });
        if !correction && chooser.focus_destination {
            libraries.connect_map(|entry| { entry.grab_focus(); });
        }
    }
    let actions = hbox(10);
    let open = {
        let (app, db_path) = (Rc::clone(app), config.db_path.clone());
        button("Abrir acervo", &["primary"], move || {
            let config = LibraryConfig {
                db_path: db_path.clone(),
                uploads_dir: PathBuf::from(uploads.text().trim()),
                source_dirs: split(&sources.text()),
                library_dirs: split(&libraries.text()),
            };
            // Em caso de erro, o formulário continua com o que foi digitado.
            app.state.borrow_mut().chooser.form = Some(config.clone());
            app.open(config);
        })
    };
    actions.append(&open);
    let back = {
        let app = Rc::clone(app);
        button("Voltar", &[], move || {
            {
                let mut state = app.state.borrow_mut();
                state.chooser.form = None;
                state.chooser.focus_destination = false;
                state.chooser.refused_folder = None;
                state.error = None;
            }
            app.render();
        })
    };
    actions.append(&back);
    column.append(&actions);
    column
}
