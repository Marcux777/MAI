//! Cópia de segurança, restauração, exportação e atualização do acervo: os diálogos.
//! Toda ação que troca de acervo ou muda a estrutura dele pede confirmação, com "Cancelar" como padrão.

use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use mai_app::{AppError, ExportFormat, Library, LibraryConfig, UpgradePlan};

use crate::app::App;

fn inform(app: &App, message: &str, detail: &str) {
    gtk::AlertDialog::builder().message(message).detail(detail).buttons(["Fechar"]).modal(true).build().show(Some(app.window()));
}

/// Roda `work` com o acervo aberto, fora da thread da interface, e mostra o arquivo gravado.
fn save(
    app: &Rc<App>,
    done: &'static str,
    work: impl FnOnce(&Library) -> Result<PathBuf, AppError> + Send + 'static,
) {
    let Some(library) = app.library() else { return };
    let handle = Rc::clone(app);
    app.background(async move {
        match gio::spawn_blocking(move || work(&library)).await {
            Ok(Ok(path)) => inform(&handle, done, &path.display().to_string()),
            Ok(Err(error)) => handle.fail(error.message()),
            Err(_) => handle.fail("Falha interna ao gravar o arquivo.".into()),
        }
    });
}

/// Pede uma pasta e chama `chosen` com ela. `start` é a pasta inicial do diálogo, se existir.
fn pick_folder(app: &Rc<App>, title: &str, start: Option<PathBuf>, chosen: impl FnOnce(&Rc<App>, PathBuf) + 'static) {
    let dialog = gtk::FileDialog::builder().title(title).accept_label("Gravar aqui").build();
    if let Some(start) = start {
        dialog.set_initial_folder(Some(&gio::File::for_path(start)));
    }
    let weak = Rc::downgrade(app);
    dialog.select_folder(Some(app.window()), gio::Cancellable::NONE, move |picked| {
        if let (Some(app), Ok(folder)) = (weak.upgrade(), picked) {
            if let Some(path) = folder.path() {
                chosen(&app, path);
            }
        }
    });
}

/// Cópia de segurança: a pasta padrão do app é criada (privada) e sugerida; a pessoa pode trocar.
pub(super) fn backup(app: &Rc<App>) {
    let dirs = app.environment.dirs.clone();
    let handle = Rc::clone(app);
    app.background(async move {
        let prepare = dirs.clone();
        let start = gio::spawn_blocking(move || prepare.ensure_default_backups()).await.ok().and_then(Result::ok);
        pick_folder(&handle, "Onde gravar a cópia de segurança", start, move |app, folder| {
            save(app, "Cópia de segurança gravada e conferida", move |library| library.backup(&dirs, &folder));
        });
    });
}

pub(super) fn export(app: &Rc<App>, format: ExportFormat) {
    let title = match format {
        ExportFormat::Json => "Onde gravar o JSON do acervo",
        ExportFormat::GoodreadsCsv => "Onde gravar o CSV do acervo",
    };
    pick_folder(app, title, None, move |app, folder| {
        save(app, "Acervo exportado", move |library| library.export(&folder, format));
    });
}

/// Restauração: escolhe a cópia, confirma e cria um acervo novo a partir dela.
pub(super) fn restore(app: &Rc<App>) {
    let dialog = gtk::FileDialog::builder().title("Escolher a cópia de segurança").build();
    let backups = app.environment.dirs.default_backups();
    if backups.is_dir() {
        dialog.set_initial_folder(Some(&gio::File::for_path(backups)));
    }
    let weak = Rc::downgrade(app);
    dialog.open(Some(app.window()), gio::Cancellable::NONE, move |picked| {
        let (Some(app), Ok(file)) = (weak.upgrade(), picked) else { return };
        let Some(path) = file.path() else { return };
        let confirm = gtk::AlertDialog::builder()
            .message("Restaurar a partir desta cópia?")
            .detail(format!(
                "{}\n\nA MAI cria um acervo novo com o conteúdo da cópia e passa a usá-lo. O acervo atual e a \
                 cópia não são alterados nem apagados: para voltar, use Configurações › Trocar de acervo.",
                path.display()
            ))
            .modal(true)
            .buttons(["Cancelar", "Restaurar"])
            .cancel_button(0)
            .default_button(0)
            .build();
        let weak = Rc::downgrade(&app);
        confirm.choose(Some(app.window()), gio::Cancellable::NONE, move |answer| {
            if let (Some(app), Ok(1)) = (weak.upgrade(), answer) {
                app.restore(path);
            }
        });
    });
}

/// Atualização de estrutura: lê o plano por cópia, mostra o que muda e só então atualiza.
pub(super) fn upgrade(app: &Rc<App>, config: LibraryConfig) {
    let handle = Rc::clone(app);
    app.background(async move {
        let asked = config.clone();
        match gio::spawn_blocking(move || Library::upgrade_plan(&asked)).await {
            Ok(Ok(Some(plan))) => confirm_upgrade(&handle, config, plan),
            // Já está atualizado: basta abrir.
            Ok(Ok(None)) => handle.open(config),
            Ok(Err(error)) => handle.fail(error.message()),
            Err(_) => handle.fail("Falha interna ao conferir o acervo.".into()),
        }
    });
}

fn confirm_upgrade(app: &Rc<App>, config: LibraryConfig, plan: UpgradePlan) {
    let backups = app.environment.dirs.default_backups();
    let confirm = gtk::AlertDialog::builder()
        .message("Atualizar a estrutura deste acervo?")
        .detail(format!(
            "{}\n{} {} · {} {} de estrutura.\n\nAntes de qualquer mudança, a MAI grava e confere uma \
             cópia de segurança em:\n{}\n\nSe algo falhar, o acervo fica como está. Depois de atualizado, não \
             abra este acervo com uma versão anterior da MAI.",
            config.db_path.display(),
            plan.books,
            if plan.books == 1 { "item" } else { "itens" },
            plan.changes,
            if plan.changes == 1 { "mudança" } else { "mudanças" },
            backups.display()
        ))
        .modal(true)
        .buttons(["Cancelar", "Atualizar acervo"])
        .cancel_button(0)
        .default_button(0)
        .build();
    let weak = Rc::downgrade(app);
    confirm.choose(Some(app.window()), gio::Cancellable::NONE, move |answer| {
        if let (Some(app), Ok(1)) = (weak.upgrade(), answer) {
            app.open_upgrading(config, plan);
        }
    });
}
