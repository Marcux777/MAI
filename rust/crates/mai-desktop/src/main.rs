//! Raiz de composição do desktop: lê o ambiente uma vez, protege o processo e abre a janela.

use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib};
use mai_app::AppDirs;
use mai_desktop::{App, Environment};

fn main() -> glib::ExitCode {
    // Prova de carga da atualização (SPEC-UPD R7): responde antes de qualquer GTK, ambiente ou thread.
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--version") {
        println!("MAI {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    // Antes de qualquer thread. A chave sai do ambiente para não ir a processos auxiliares.
    let google_key = std::env::var("MAI_GOOGLE_BOOKS_KEY").ok().filter(|k| !k.is_empty());
    std::env::remove_var("MAI_GOOGLE_BOOKS_KEY");
    mai_desktop::use_gtk_dialogs();
    if mai_runtime::protection::protect_process().is_err() {
        eprintln!("mai-desktop: não foi possível proteger o processo");
        return glib::ExitCode::FAILURE;
    }
    let Some(dirs) = AppDirs::from_lookup(|key| std::env::var(key).ok()) else {
        eprintln!("mai-desktop: HOME precisa ser um caminho absoluto");
        return glib::ExitCode::FAILURE;
    };

    let application = gtk::Application::builder()
        .application_id("br.local.mai")
        .flags(gio::ApplicationFlags::empty())
        .build();
    application.connect_activate(move |application| {
        // Segunda ativação: traz a janela que já existe.
        if let Some(window) = application.active_window() {
            window.present();
            return;
        }
        let window = gtk::ApplicationWindow::builder()
            .application(application)
            .default_width(1180)
            .default_height(860)
            .build();
        let app = App::new(
            window.clone().upcast(),
            Environment {
                dirs: dirs.clone(),
                lookup: Box::new(|key| std::env::var(key).ok()),
                google_key: google_key.clone(),
                online: true,
            },
        );
        app.start();
        window.present();
        // A janela é dona do estado enquanto existir.
        let keep = Rc::new(std::cell::RefCell::new(Some(app)));
        window.connect_destroy(move |_| drop(keep.borrow_mut().take()));
    });
    application.run_with_args::<&str>(&[])
}
