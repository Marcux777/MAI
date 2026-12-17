//! Importação local de livros do Goodreads com confirmação por acervo.
use crate::app::App;
use gtk4::{self as gtk, gio, prelude::*};
use mai_app::goodreads::Preview;
use std::rc::Rc;

pub(super) fn choose(app: &Rc<App>) {
    let csv = gtk::FileFilter::new();
    csv.set_name(Some("CSV do Goodreads"));
    csv.add_suffix("csv");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&csv);
    let picker = gtk::FileDialog::builder()
        .title("Importar CSV do Goodreads")
        .filters(&filters)
        .modal(true)
        .build();
    let session = app.session();
    picker.open(Some(app.window()), gio::Cancellable::NONE, move |answer| {
        let (Some((app, library)), Ok(file)) = (session.active(), answer) else { return };
        let Some(path) = file.path() else {
            return app.fail("Escolha um arquivo CSV local.".into());
        };
        app.background(async move {
            let result = gio::spawn_blocking(move || library.preview_goodreads(&path)).await;
            let Some(app) = session.upgrade() else { return };
            match result {
                Ok(Ok(preview)) => confirm(&app, preview),
                Ok(Err(error)) => app.fail(error.message()),
                Err(_) => app.fail("Não foi possível preparar a prévia.".into()),
            }
        });
    });
}

fn confirm(app: &Rc<App>, preview: Preview) {
    let count = preview.len();
    let detail = format!(
        "Novos livros: {count}\nPossíveis duplicatas: {}\nLinhas inválidas ou com estante desconhecida: {}\n\nSomente os livros novos serão adicionados. Os registros existentes serão preservados.",
        preview.repeated, preview.skipped
    );
    if preview.is_empty() {
        gtk::AlertDialog::builder().message("Nenhum livro novo").detail(detail)
            .buttons(["Fechar"]).modal(true).build().show(Some(app.window()));
        return;
    }
    let dialog = gtk::AlertDialog::builder().message("Importar livros do Goodreads?")
        .detail(detail).buttons(["Cancelar", "Importar"]).default_button(0).cancel_button(0)
        .modal(true).build();
    let session = app.session();
    dialog.choose(Some(app.window()), gio::Cancellable::NONE, move |answer| {
        let (Some((app, library)), Ok(1)) = (session.active(), answer) else { return };
        app.background(async move {
            let result = gio::spawn_blocking(move || library.import_goodreads(preview)).await;
            let Some(app) = session.upgrade() else { return };
            match result {
                Ok(Ok(added)) => {
                    app.refresh();
                    let summary = format!("Livros adicionados: {added} de {count}. Registros já presentes foram preservados.");
                    gtk::AlertDialog::builder().message("Importação concluída").detail(summary)
                        .buttons(["Fechar"]).modal(true).build().show(Some(app.window()));
                }
                Ok(Err(error)) => app.fail(error.message()),
                Err(_) => app.fail("Não foi possível concluir a importação.".into()),
            }
        });
    });
}
