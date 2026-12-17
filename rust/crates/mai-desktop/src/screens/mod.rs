//! Uma função por tela. Cada reconstrução parte só do estado.

mod add_article;
mod add_book;
mod book;
mod bibliography;
mod chooser;
mod collections;
pub(crate) mod cover;
mod data;
mod discover;
pub(crate) mod draft;
mod fulltext;
mod goodreads;
mod home;
mod insights;
mod library;
pub(crate) mod interchange;
mod merge;
mod notes;
mod organize_preview;
pub(crate) mod organize_run;
mod progress;
mod reading_dates;
mod reader;
mod evidence;
mod trash;
mod graph;
mod reading_sessions;
mod quick;
mod review;
mod safekeeping;
pub(crate) mod update;

use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;
use mai_desktop_core::{Screen, Snapshot};

use crate::app::App;

use crate::widgets::{classed, hbox, label, vbox};
pub(crate) use quick::build as quick;

/// Corpo rolável padrão, com a coluna central do protótipo.
pub(crate) fn scrolled(column: &gtk::Box) -> gtk::Widget {
    column.set_margin_top(24);
    column.set_margin_bottom(32);
    column.set_margin_start(36);
    column.set_margin_end(36);
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(column)
        .build()
        .upcast()
}

fn waiting(text: &str) -> gtk::Widget {
    let column = vbox(12);
    column.set_valign(gtk::Align::Center);
    column.set_halign(gtk::Align::Center);
    column.set_vexpand(true);
    let spinner = gtk::Spinner::new();
    spinner.start();
    spinner.set_size_request(32, 32);
    column.append(&spinner);
    column.append(&label(text, &["muted"]));
    column.upcast()
}

fn error_banner(app: &Rc<App>, message: &str) -> gtk::Box {
    let banner = classed(hbox(10), &["error"]);
    banner.set_accessible_role(gtk::AccessibleRole::Alert);
    banner.set_margin_start(36);
    banner.set_margin_end(36);
    banner.set_margin_top(12);
    let text = label(message, &[]);
    text.set_widget_name("error");
    text.set_selectable(true);
    text.set_hexpand(true);
    banner.append(&text);

    let close = gtk::Button::from_icon_name("window-close-symbolic");
    close.set_widget_name("dismiss-error");
    close.set_valign(gtk::Align::Center);
    close.set_tooltip_text(Some("Fechar aviso"));
    close.update_property(&[gtk::accessible::Property::Label("Fechar aviso")]);
    // O GTK pode ainda apontar para o botão da tela removida. Preserve o foco ativo.
    close.connect_map(|button| {
        if button.root().and_then(|root| root.focus()).is_none_or(|w| !w.is_mapped()) {
            button.grab_focus();
        }
    });
    let (weak, bar) = (Rc::downgrade(app), banner.downgrade());
    close.connect_clicked(move |_| {
        if let (Some(app), Some(bar)) = (weak.upgrade(), bar.upgrade().filter(|b| b.is_mapped())) {
            app.state.borrow_mut().error = None;
            // Reconstruir a tela aqui apagaria a correção em curso no formulário.
            bar.set_visible(false);
        }
    });
    banner.append(&close);
    banner
}

pub(crate) fn build(app: &Rc<App>) -> gtk::Widget {
    let (open, busy, snapshot, screen, error) = {
        let state = app.state.borrow();
        (
            state.library.is_some(),
            state.busy,
            state.snapshot.clone(),
            state.screen,
            state.error.clone(),
        )
    };
    let (name, page) = if busy {
        ("screen-wait", waiting("Abrindo o acervo…"))
    } else if !open {
        ("screen-chooser", chooser::build(app))
    } else if let Some(snapshot) = snapshot {
        page(app, &snapshot, screen)
    } else {
        ("screen-wait", waiting("Lendo o acervo…"))
    };
    page.set_widget_name(name);
    let outer = vbox(0);
    if let Some(message) = error {
        outer.append(&error_banner(app, &message));
    }
    outer.set_vexpand(true);
    outer.append(&page);
    outer.upcast()
}

fn page(app: &Rc<App>, snapshot: &Rc<Snapshot>, screen: Screen) -> (&'static str, gtk::Widget) {
    match screen {
        Screen::Home => ("screen-home", home::build(app, snapshot)),
        Screen::Library => {
            let order = app.state.borrow().book_order;
            let sorted;
            let snapshot = if order == mai_desktop_core::BookOrder::Recent {
                snapshot
            } else {
                let mut view = snapshot.as_ref().clone();
                let state = app.state.borrow();
                order.apply(&mut view.books, &state.reading_dates, &state.reading_statuses, &view.collections);
                sorted = Rc::new(view);
                &sorted
            };
            ("screen-library", library::build(app, snapshot))
        }
        Screen::Discover => ("screen-discover", discover::build(app, snapshot)),
        Screen::Challenges => ("screen-challenges", insights::challenges(app, snapshot)),
        Screen::Statistics => ("screen-statistics", insights::statistics(snapshot)),
        Screen::Data => ("screen-data", data::build(app, snapshot)),
        Screen::Book(id) => ("screen-book", book::build(app, snapshot, id)),
    }
}
mod citation;
