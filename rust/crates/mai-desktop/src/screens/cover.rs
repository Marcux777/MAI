//! Capa: escolher arquivo, buscar online, prévia, remover e desfazer (SPEC P1).
//! A prévia nasce só de `CoverImage::bytes()`, que já passou pela conferência de bytes; nada vai ao disco antes
//! de "Usar esta capa". Todo trabalho de arquivo e de rede roda fora da thread da tela, por `app.background`.

use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use mai_app::{
    fetch_online_cover, lookup_books, read_cover_file, AppError, BookMatch, CatalogField, CoverImage, CoverRefusal,
    Library,
};
use mai_core::domain::EditionDetail;
use mai_desktop_core::cover as words;

use crate::app::App;
use crate::widgets::{button, hbox, label, vbox};

fn modal(app: &App, title: &str, width: i32) -> gtk::Window {
    let window = gtk::Window::builder().title(title).transient_for(app.window()).modal(true)
        .destroy_with_parent(true).default_width(width).build();
    window.add_css_class("mai");
    window
}

fn padded() -> gtk::Box {
    let column = vbox(12);
    column.set_margin_top(18);
    column.set_margin_bottom(18);
    column.set_margin_start(18);
    column.set_margin_end(18);
    column
}

/// Mensagem de uma falha de gravação, no idioma da tela.
fn failure_text(app: &App, error: &AppError) -> String {
    match error {
        AppError::Cover(refusal) => words::refusal(app.language(), *refusal).to_owned(),
        other => other.message(),
    }
}

/// Mostra a imagem e só chama `accept` quando a pessoa confirma.
pub(crate) fn preview(app: &Rc<App>, image: CoverImage, accept: impl FnOnce(CoverImage) + 'static) {
    let texts = words::texts(app.language());
    let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(image.bytes().to_vec())) else {
        app.fail(words::refusal(app.language(), CoverRefusal::NotAnImage).to_owned());
        return;
    };
    let window = modal(app, texts.preview_title, 360);
    window.set_widget_name("cover-preview");
    let column = padded();
    let picture = gtk::Picture::for_paintable(&texture);
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_can_shrink(true);
    picture.set_size_request(220, 330);
    picture.set_halign(gtk::Align::Center);
    column.append(&picture);
    let row = hbox(8);
    row.set_halign(gtk::Align::End);
    let weak = window.downgrade();
    row.append(&button(texts.cancel, &[], move || {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    }));
    let accept = std::cell::RefCell::new(Some((accept, image)));
    let weak = window.downgrade();
    let use_cover = button(texts.use_cover, &["primary"], move || {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
        if let Some((accept, image)) = accept.borrow_mut().take() {
            accept(image);
        }
    });
    use_cover.set_widget_name("cover-accept");
    row.append(&use_cover);
    column.append(&row);
    window.set_child(Some(&column));
    window.present();
}

/// Escolha de um arquivo local: lê e confere fora da tela e abre a prévia. Recusa não muda nada.
pub(crate) fn pick_file(app: &Rc<App>, accept: impl FnOnce(CoverImage) + 'static) {
    let texts = words::texts(app.language());
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(texts.file_filter));
    filter.add_mime_type("image/png");
    filter.add_mime_type("image/jpeg");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder().title(texts.from_file).filters(&filters).modal(true).build();
    let app = Rc::clone(app);
    let window = app.window().clone();
    dialog.open(Some(&window), gio::Cancellable::NONE, move |chosen| {
        let Some(path) = chosen.ok().and_then(|file| file.path()) else { return };
        let next = Rc::clone(&app);
        app.background(async move {
            match gio::spawn_blocking(move || read_cover_file(&path)).await {
                Ok(Ok(image)) => preview(&next, image, accept),
                Ok(Err(refusal)) => next.fail(words::refusal(next.language(), refusal).to_owned()),
                Err(_) => next.fail(words::refusal(next.language(), CoverRefusal::Unreadable).to_owned()),
            }
        });
    });
}

/// Baixa a capa de um resultado e abre a prévia. Falha chama `failed` e não muda nada.
pub(crate) fn download(
    app: &Rc<App>, url: String, failed: impl FnOnce(String) + 'static, accept: impl FnOnce(CoverImage) + 'static,
) {
    let online = app.allows(mai_app::LookupKind::Covers);
    let app = Rc::clone(app);
    let next = Rc::clone(&app);
    app.background(async move {
        let got = gio::spawn_blocking(move || fetch_online_cover(online, &url)).await;
        match got {
            Ok(Ok(image)) => preview(&next, image, accept),
            Ok(Err(refusal)) => failed(words::refusal(next.language(), refusal).to_owned()),
            Err(_) => failed(words::refusal(next.language(), CoverRefusal::Unreadable).to_owned()),
        }
    });
}

/// O que a busca de capa envia: o ISBN, ou o título e o autor. Nada mais.
fn search_terms(detail: &EditionDetail) -> (CatalogField, String) {
    let isbn = detail.identifiers.iter().find(|row| row.scheme.eq_ignore_ascii_case("ISBN13"))
        .or_else(|| detail.identifiers.iter().find(|row| row.scheme.eq_ignore_ascii_case("ISBN10")));
    if let Some(row) = isbn {
        return (CatalogField::Isbn, row.value.clone());
    }
    let mut term = detail.title.clone();
    if let Some(author) = detail.authors.first() {
        term.push(' ');
        term.push_str(author);
    }
    (CatalogField::Title, term.chars().take(200).collect())
}

/// Janela da busca online de capa na ficha. Só os termos de `search_terms` saem.
fn search_window(app: &Rc<App>, detail: &EditionDetail, accept: impl FnOnce(CoverImage) + 'static) {
    let texts = words::texts(app.language());
    let window = modal(app, texts.search_title, 520);
    window.set_widget_name("cover-search");
    let column = padded();
    column.append(&label(texts.sent_terms, &["muted", "small"]));
    let note = label(texts.searching, &["muted"]);
    column.append(&note);
    let results = vbox(4);
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(260).propagate_natural_height(true).child(&results).visible(false).build();
    column.append(&scroll);
    let weak = window.downgrade();
    let close = button(texts.cancel, &[], move || {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    close.set_halign(gtk::Align::End);
    column.append(&close);
    window.set_child(Some(&column));
    window.present();

    let (field, term) = search_terms(detail);
    let key = app.environment.google_key.clone();
    let weak_window = window.downgrade();
    let next = Rc::clone(app);
    let accept = Rc::new(std::cell::RefCell::new(Some(accept)));
    app.background(async move {
        let found = gio::spawn_blocking(move || lookup_books(field, &term, key)).await;
        let Some(window) = weak_window.upgrade().filter(|w| w.is_visible()) else { return };
        let found: Vec<BookMatch> = match found {
            Ok(Ok(found)) => found.books.into_iter().filter(|m| m.cover_url.is_some()).collect(),
            Ok(Err(error)) => {
                note.set_text(&error.message());
                return;
            }
            Err(_) => {
                note.set_text(words::refusal(next.language(), CoverRefusal::Unreadable));
                return;
            }
        };
        if found.is_empty() {
            note.set_text(words::texts(next.language()).no_results);
            return;
        }
        note.set_text(words::texts(next.language()).choose_result);
        scroll.set_visible(true);
        for item in found {
            let author = item.draft.authors.join(", ");
            let text = if author.is_empty() {
                format!("{} · {}", item.draft.title, item.source)
            } else {
                format!("{} — {} · {}", item.draft.title, author, item.source)
            };
            let Some(url) = item.cover_url else { continue };
            let (app, note, results_box, window, accept) =
                (Rc::clone(&next), note.clone(), results.clone(), window.clone(), Rc::clone(&accept));
            let result = button(&text, &[], move || {
                results_box.set_sensitive(false);
                note.set_text(words::texts(app.language()).downloading);
                let (note_failed, results_failed) = (note.clone(), results_box.clone());
                let (window, accept) = (window.clone(), Rc::clone(&accept));
                download(&app, url.clone(), move |message| {
                    note_failed.set_text(&message);
                    results_failed.set_sensitive(true);
                }, move |image| {
                    window.close();
                    if let Some(accept) = accept.borrow_mut().take() {
                        accept(image);
                    }
                });
            });
            if let Some(child) = result.child().and_downcast::<gtk::Label>() {
                child.set_ellipsize(gtk::pango::EllipsizeMode::End);
                child.set_max_width_chars(55);
            }
            result.set_tooltip_text(Some(&text));
            results.append(&result);
        }
    });
}

/// Grava, remove ou desfaz fora da tela e relê a ficha.
fn run(app: &Rc<App>, work: impl FnOnce(&Library) -> Result<(), AppError> + Send + 'static) {
    let Some(library) = app.library() else { return };
    let app = Rc::clone(app);
    let next = Rc::clone(&app);
    app.background(async move {
        match gio::spawn_blocking(move || work(&library)).await {
            Ok(Ok(())) => next.refresh(),
            Ok(Err(error)) => next.fail(failure_text(&next, &error)),
            Err(_) => next.fail("Falha interna ao gravar a capa.".into()),
        }
    });
}

/// "Capa ▾" da ficha: trocar (arquivo ou busca), remover e desfazer.
pub(crate) fn menu(app: &Rc<App>, detail: &EditionDetail, has_cover: bool) -> gtk::MenuButton {
    let texts = words::texts(app.language());
    let id = detail.edition_id;
    let popover = gtk::Popover::new();
    let column = vbox(4);
    column.set_margin_top(8);
    column.set_margin_bottom(8);
    column.set_margin_start(8);
    column.set_margin_end(8);

    let item = |text: &str| {
        let item = gtk::Button::with_label(text);
        item.add_css_class("flat");
        item
    };
    let from_file = item(texts.from_file);
    let (weak_app, weak_pop) = (Rc::downgrade(app), popover.downgrade());
    from_file.connect_clicked(move |_| {
        let (Some(app), Some(popover)) = (weak_app.upgrade(), weak_pop.upgrade()) else { return };
        popover.popdown();
        let target = Rc::clone(&app);
        pick_file(&app, move |image| run(&target, move |library| library.set_cover(id, &image)));
    });
    column.append(&from_file);

    let from_search = item(texts.from_search);
    let online = app.allows(mai_app::LookupKind::Covers);
    from_search.set_sensitive(online);
    let (weak_app, weak_pop, detail_copy) = (Rc::downgrade(app), popover.downgrade(), detail.clone());
    from_search.connect_clicked(move |_| {
        let (Some(app), Some(popover)) = (weak_app.upgrade(), weak_pop.upgrade()) else { return };
        popover.popdown();
        let target = Rc::clone(&app);
        search_window(&app, &detail_copy, move |image| run(&target, move |library| library.set_cover(id, &image)));
    });
    column.append(&from_search);
    if !online {
        column.append(&label(texts.offline, &["muted", "small"]));
    }

    let remove = item(texts.remove);
    remove.set_sensitive(has_cover);
    let (weak_app, weak_pop) = (Rc::downgrade(app), popover.downgrade());
    remove.connect_clicked(move |_| {
        let (Some(app), Some(popover)) = (weak_app.upgrade(), weak_pop.upgrade()) else { return };
        popover.popdown();
        run(&app, move |library| library.remove_cover(id));
    });
    column.append(&remove);

    // "Desfazer" só existe enquanto houver capa anterior, também depois de reabrir o app.
    let undo = item(texts.undo);
    undo.set_sensitive(false);
    let (weak_app, weak_pop) = (Rc::downgrade(app), popover.downgrade());
    undo.connect_clicked(move |_| {
        let (Some(app), Some(popover)) = (weak_app.upgrade(), weak_pop.upgrade()) else { return };
        popover.popdown();
        run(&app, move |library| library.undo_cover(id));
    });
    column.append(&undo);
    let (weak_app, weak_undo) = (Rc::downgrade(app), undo.downgrade());
    popover.connect_show(move |_| {
        let (Some(app), Some(library)) = (weak_app.upgrade(), weak_app.upgrade().and_then(|a| a.library())) else {
            return;
        };
        let weak_undo = weak_undo.clone();
        app.background(async move {
            let has = gio::spawn_blocking(move || library.has_previous_cover(id)).await.unwrap_or(false);
            if let Some(undo) = weak_undo.upgrade() {
                undo.set_sensitive(has);
            }
        });
    });
    popover.set_child(Some(&column));

    let menu = gtk::MenuButton::builder().label(texts.menu).popover(&popover).build();
    menu.set_widget_name("book-cover-menu");
    menu.set_valign(gtk::Align::Center);
    menu
}
