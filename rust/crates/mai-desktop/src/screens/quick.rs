//! Detalhes rápidos (protótipo, page10): o livro por cima da tela, sem sair dela.

use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::glib;
use mai_desktop_core::{self as core, Book, Screen};

use crate::app::App;
use crate::widgets::{self, button, classed, hbox, label, tag, vbox};

/// Devolve a camada e o botão que recebe o foco.
pub(crate) fn build(app: &Rc<App>, book: &Book) -> (gtk::Widget, gtk::Widget) {
    let scrim = classed(vbox(0), &["scrim"]);
    scrim.set_widget_name("quick-details");
    scrim.set_hexpand(true);
    scrim.set_vexpand(true);
    // Clique fora do cartão fecha.
    let outside = gtk::GestureClick::new();
    let weak = Rc::downgrade(app);
    outside.connect_released(move |gesture, _, x, y| {
        let Some(scrim) = gesture.widget() else { return };
        let inside = scrim
            .first_child()
            .and_then(|card| card.compute_bounds(&scrim))
            .is_some_and(|r| r.contains_point(&gtk::graphene::Point::new(x as f32, y as f32)));
        if !inside {
            if let Some(app) = weak.upgrade() {
                app.close_quick();
            }
        }
    });
    scrim.add_controller(outside);

    let dialog = classed(vbox(0), &["dialog"]);
    dialog.set_halign(gtk::Align::Center);
    dialog.set_valign(gtk::Align::Center);
    dialog.set_vexpand(true);
    dialog.set_size_request(640, -1);
    dialog.set_margin_start(24);
    dialog.set_margin_end(24);
    dialog.set_accessible_role(gtk::AccessibleRole::Dialog);
    dialog.update_property(&[
        gtk::accessible::Property::Label(&format!("Detalhes de {}", book.title)),
        gtk::accessible::Property::Modal(true),
    ]);

    let top = classed(hbox(28), &["dialog-top"]);
    let cover = widgets::cover(app, book, false);
    cover.set_valign(gtk::Align::Start);
    top.append(&cover);
    let words = vbox(10);
    words.set_hexpand(true);
    words.append(&label(&app.status_label(book).to_uppercase(), &["eyebrow"]));
    let title = label(&book.title, &["h1"]);
    title.set_widget_name("quick-title");
    words.append(&title);
    let byline = core::byline(book);
    if !byline.is_empty() {
        words.append(&label(&byline, &["muted"]));
    }
    words.append(&label(&core::rating_line(book.rating), &["star-text"]));
    let actions = hbox(10);
    actions.set_margin_top(6);
    let id = book.id;
    let full = {
        let app = Rc::clone(app);
        button(app.tr("Ficha completa", "Full details"), &["primary"], move || app.go(Screen::Book(id)))
    };
    actions.append(&full);
    let (searching, message) = match app.state.borrow().research.clone() {
        Some((book_id, message)) if book_id == id => (message.is_none(), message),
        _ => (false, None),
    };
    let research = {
        let app = Rc::clone(app);
        button(if searching { app.tr("Buscando…", "Searching…") } else { app.tr("Buscar metadados", "Find metadata") }, &[], move || app.research_metadata(id))
    };
    research.set_widget_name("quick-research");
    let other_running = app.research_running() && !searching;
    research.set_sensitive(app.allows(mai_app::LookupKind::Manual) && !app.research_running());
    research.set_tooltip_text(Some(if !app.allows(mai_app::LookupKind::Manual) {
        app.tr("Ligue as consultas online na tela Configurações para buscar.", "Enable manual searches in Settings.")
    } else if other_running {
        app.tr("Outro livro está sendo buscado. Espere terminar para buscar este.", "Wait for the current book search to finish.")
    } else {
        app.tr("Identifica o livro nos catálogos online e preenche só os campos vazios.", "Finds the book online and fills empty fields only.")
    }));
    actions.append(&research);
    let close_text = {
        let app = Rc::clone(app);
        button(app.tr("Fechar", "Close"), &[], move || app.close_quick())
    };
    actions.append(&close_text);
    words.append(&actions);
    if let Some(message) = message {
        let note = label(&message, &["muted", "small"]);
        note.set_widget_name("quick-research-note");
        note.set_wrap(true);
        words.append(&note);
    }
    top.append(&words);
    let close = {
        let app = Rc::clone(app);
        button("✕", &["close"], move || app.close_quick())
    };
    close.set_valign(gtk::Align::Start);
    close.set_tooltip_text(Some(app.tr("Fechar (Esc)", "Close (Esc)")));
    close.update_property(&[gtk::accessible::Property::Label("Fechar")]);
    top.append(&close);
    dialog.append(&top);

    let body = classed(vbox(14), &["dialog-body"]);
    if !book.tags.is_empty() {
        let tags = widgets::flow(8);
        for name in &book.tags {
            tags.append(&tag(name, &["pill"]));
        }
        body.append(&tags);
    }
    let mut facts = Vec::new();
    if let Some(language) = book.language.as_deref().filter(|l| !l.is_empty()) {
        facts.push(format!("Idioma: {language}"));
    }
    facts.push(if book.has_file { "Arquivo no acervo".into() } else { "Sem arquivo no acervo".into() });
    body.append(&label(&facts.join(" · "), &[]));
    if app.reading_status(book).is_in_progress() {
        body.append(&label(&app.book_caption(book), &["strong"]));
    }
    dialog.append(&body);
    scrim.append(&dialog);

    // Esc fecha; Tab fica dentro do cartão porque o resto da janela não recebe foco.
    let keys = gtk::ShortcutController::new();
    keys.set_scope(gtk::ShortcutScope::Global);
    let weak = Rc::downgrade(app);
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::CallbackAction::new(move |_, _| {
            if let Some(app) = weak.upgrade() {
                app.close_quick();
            }
            glib::Propagation::Stop
        })),
    ));
    scrim.add_controller(keys);
    (scrim.upcast(), full.upcast())
}
