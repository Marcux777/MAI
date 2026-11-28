use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use mai_desktop_core::{self as core, Snapshot};

use crate::app::App;
use crate::widgets::{self, button, hbox, label, page_title, panel, vbox};

pub(crate) fn build(app: &Rc<App>, snapshot: &Rc<Snapshot>) -> gtk::Widget {
    let column = vbox(22);
    column.append(&page_title(
        "Dados e configurações",
        "Sua biblioteca fica no seu computador. Sem conta e sem servidor.",
    ));

    let look = panel("Aparência");
    let modes = hbox(8);
    for (name, dark) in [("Claro", false), ("Escuro", true)] {
        let handle = Rc::clone(app);
        let mode = button(name, &["chip"], move || handle.set_dark(dark));
        if app.dark() == dark {
            mode.add_css_class("active");
        }
        modes.append(&mode);
    }
    look.append(&modes);
    column.append(&look);

    let library = panel("Seu acervo");
    let path = label(&snapshot.db_path.display().to_string(), &["strong"]);
    path.set_selectable(true);
    path.set_widget_name("db-path");
    library.append(&path);
    library.append(&label(&core::file_size(snapshot.db_bytes), &["muted", "small"]));
    if let Some(open) = app.library() {
        let config = open.config();
        let mut folders = vec![format!("Importação: {}", config.uploads_dir.display())];
        folders.extend(config.source_dirs.iter().map(|d| format!("Livros: {}", d.display())));
        folders.extend(config.library_dirs.iter().map(|d| format!("Organizada: {}", d.display())));
        let list = label(&folders.join("\n"), &["small"]);
        list.set_selectable(true);
        library.append(&list);
    }
    let actions = hbox(10);
    let change = {
        let app = Rc::clone(app);
        button("Trocar de acervo ou ajustar pastas", &[], move || app.choose_again())
    };
    actions.append(&change);
    if let Some(folder) = snapshot.db_path.parent().map(std::path::Path::to_path_buf) {
        let app = Rc::clone(app);
        actions.append(&button("Abrir a pasta", &[], move || app.launch(&folder)));
    }
    library.append(&actions);
    column.append(&library);

    let import = panel("Importar arquivos");
    import.append(&label(
        "EPUB, PDF e MOBI são copiados para a pasta de importação e identificados nas fontes abertas \
         (Open Library, Google Books, BookBrainz).",
        &["muted"],
    ));
    let pick = {
        let app = Rc::clone(app);
        button("Escolher arquivos", &["primary"], move || app.pick_files())
    };
    pick.set_halign(gtk::Align::Start);
    import.append(&pick);
    column.append(&import);

    let tasks = panel("Tarefas recentes");
    if snapshot.tasks.is_empty() {
        tasks.append(&label("Nenhuma tarefa registrada.", &["muted"]));
    }
    for task in &snapshot.tasks {
        let when = task.created_at.clone().unwrap_or_default();
        tasks.append(&label(
            &format!("#{} · {} · {} · {when}", task.id, task.kind, task.status),
            &["small"],
        ));
    }
    column.append(&tasks);
    column.append(&widgets::unavailable(&[
        "Backup e restauração",
        "Importar CSV do Goodreads ou do Skoob",
        "Exportar",
        "Opções online",
        "Lembretes",
        "Revisão de identificações",
        "Organizador",
    ]));
    super::scrolled(&column)
}
