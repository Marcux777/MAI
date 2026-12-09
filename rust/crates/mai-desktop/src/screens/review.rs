//! Fila de revisão manual (SPEC P3.1 a P3.3): os livros com pontuação intermediária, os candidatos já guardados e
//! as saídas: usar um candidato, recusar todos, corrigir à mão ou mesclar. Não usa rede.

use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use mai_app::{AppError, BookDraft, ReviewAction, ReviewEntry, ReviewOutcome, ReviewQueue, QUEUE_PAGE};
use mai_desktop_core::review as words;

use crate::app::App;
use crate::widgets::{button, hbox, label, panel, vbox};

use super::merge;

#[derive(Clone)]
struct Screen {
    window: gtk::Window,
    body: gtk::Box,
}

fn fail_text(app: &App, error: &AppError) -> String {
    match error {
        AppError::Merge(refusal) => words::refusal(app.language(), *refusal).to_owned(),
        other => other.message(),
    }
}

/// Abre a janela e carrega a fila.
pub(crate) fn open(app: &Rc<App>) {
    let texts = words::texts(app.language());
    let window = gtk::Window::builder().title(texts.title).transient_for(app.window()).modal(true)
        .destroy_with_parent(true).default_width(780).default_height(620).build();
    window.add_css_class("mai");
    window.set_widget_name("review-window");
    let body = vbox(14);
    body.set_margin_top(18);
    body.set_margin_bottom(18);
    body.set_margin_start(20);
    body.set_margin_end(20);
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&body).build();
    window.set_child(Some(&scroll));
    window.present();
    let screen = Screen { window, body };
    reload(app, &screen);
}

fn reload(app: &Rc<App>, screen: &Screen) {
    let Some(library) = app.library() else { return };
    let (app, screen) = (Rc::clone(app), screen.clone());
    let next = Rc::clone(&app);
    next.background(async move {
        let got = gio::spawn_blocking(move || library.review_queue(QUEUE_PAGE, 0)).await;
        if !screen.window.is_visible() {
            return;
        }
        match got {
            Ok(Ok(queue)) => render(&app, &screen, queue),
            Ok(Err(error)) => {
                clear(&screen.body);
                screen.body.append(&label(&error.message(), &["muted"]));
            }
            Err(_) => {}
        }
    });
}

fn clear(body: &gtk::Box) {
    while let Some(child) = body.first_child() {
        body.remove(&child);
    }
}

fn render(app: &Rc<App>, screen: &Screen, queue: ReviewQueue) {
    let texts = words::texts(app.language());
    clear(&screen.body);
    screen.body.append(&label(&words::pending_label(app.language(), queue.total), &["h1"]));
    screen.body.append(&label(texts.offline_note, &["muted", "small"]));
    if queue.items.is_empty() {
        screen.body.append(&label(texts.empty, &["muted"]));
    }
    for entry in queue.items {
        screen.body.append(&item(app, screen, entry));
    }
    let close = {
        let weak = screen.window.downgrade();
        button(texts.close, &[], move || {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        })
    };
    close.set_halign(gtk::Align::End);
    screen.body.append(&close);
}

/// Resolve e recarrega a fila e a lista de livros.
fn resolve(app: &Rc<App>, screen: &Screen, edition_id: i64, action: ReviewAction) {
    let Some(library) = app.library() else { return };
    screen.body.set_sensitive(false);
    let (app, screen) = (Rc::clone(app), screen.clone());
    let next = Rc::clone(&app);
    next.background(async move {
        let got = gio::spawn_blocking(move || library.resolve_review(edition_id, action)).await;
        screen.body.set_sensitive(true);
        match got {
            Ok(Ok(ReviewOutcome::Resolved)) => {
                app.refresh();
                reload(&app, &screen);
                app.fetch_covers();
            }
            Ok(Ok(ReviewOutcome::DuplicateIsbn { .. })) => {}
            Ok(Err(error)) => app.fail(fail_text(&app, &error)),
            Err(_) => {}
        }
    });
}

fn item(app: &Rc<App>, screen: &Screen, entry: ReviewEntry) -> gtk::Box {
    let texts = words::texts(app.language());
    let card = panel("");
    card.set_widget_name("review-item");
    card.append(&label(&entry.title, &["h2"]));
    let mut meta = vec![words::score_text(app.language(), entry.score_thousandths)];
    meta.extend(entry.file.clone());
    card.append(&label(&meta.join(" · "), &["muted", "small"]));
    if entry.candidates.is_empty() {
        card.append(&label(texts.no_candidates, &["muted", "small"]));
    }
    for (index, candidate) in entry.candidates.iter().enumerate() {
        let row = hbox(10);
        let mut text = format!("{} · {}", candidate.provider, candidate.title);
        if !candidate.authors.is_empty() {
            text.push_str(&format!(" — {}", candidate.authors.join(", ")));
        }
        text.extend(candidate.year.map(|y| format!(" · {y}")));
        text.extend(candidate.isbn.as_ref().map(|i| format!(" · ISBN {i}")));
        let line = label(&text, &["small"]);
        line.set_hexpand(true);
        row.append(&line);
        let (app, screen, id) = (Rc::clone(app), screen.clone(), entry.edition_id);
        row.append(&button(texts.use_candidate, &["primary"], move || {
            resolve(&app, &screen, id, ReviewAction::Candidate(index));
        }));
        card.append(&row);
    }
    let actions = hbox(8);
    actions.set_halign(gtk::Align::End);
    let id = entry.edition_id;
    {
        let (app, screen) = (Rc::clone(app), screen.clone());
        actions.append(&button(texts.reject, &[], move || resolve(&app, &screen, id, ReviewAction::Reject)));
    }
    {
        let (app, screen) = (Rc::clone(app), screen.clone());
        actions.append(&button(texts.manual, &[], move || manual(&app, &screen, id)));
    }
    {
        let (app, screen) = (Rc::clone(app), screen.clone());
        actions.append(&button(texts.merge_with, &[], move || {
            let (app2, screen2) = (Rc::clone(&app), screen.clone());
            merge::open(&app, id, Rc::new(move || reload(&app2, &screen2)));
        }));
    }
    card.append(&actions);
    card
}

/// Formulário "Corrigir à mão": os campos do cadastro, já com o que o livro tem.
fn manual(app: &Rc<App>, screen: &Screen, edition_id: i64) {
    let Some(library) = app.library() else { return };
    let (app, screen) = (Rc::clone(app), screen.clone());
    let next = Rc::clone(&app);
    next.background(async move {
        let got = gio::spawn_blocking(move || library.detail(edition_id)).await;
        match got {
            Ok(Ok(detail)) => form(&app, &screen, edition_id, detail),
            Ok(Err(error)) => app.fail(error.message()),
            Err(_) => {}
        }
    });
}

fn form(app: &Rc<App>, screen: &Screen, edition_id: i64, detail: mai_core::domain::EditionDetail) {
    let texts = words::texts(app.language());
    let window = gtk::Window::builder().title(texts.manual).transient_for(&screen.window).modal(true)
        .destroy_with_parent(true).default_width(520).build();
    window.add_css_class("mai");
    window.set_widget_name("review-manual");
    let column = vbox(12);
    column.set_margin_top(18);
    column.set_margin_bottom(18);
    column.set_margin_start(20);
    column.set_margin_end(20);
    let grid = gtk::Grid::builder().row_spacing(8).column_spacing(12).build();
    let entry = |row: i32, caption: &str, value: &str, max: i32| {
        let field = gtk::Entry::builder().hexpand(true).max_length(max).text(value).build();
        let title = gtk::Label::new(Some(caption));
        title.set_halign(gtk::Align::Start);
        title.set_mnemonic_widget(Some(&field));
        field.update_property(&[gtk::accessible::Property::Label(caption)]);
        grid.attach(&title, 0, row, 1, 1);
        grid.attach(&field, 1, row, 1, 1);
        field
    };
    let isbn = detail
        .identifiers
        .iter()
        .find(|i| i.scheme.to_ascii_uppercase().starts_with("ISBN"))
        .map(|i| i.value.clone())
        .unwrap_or_default();
    let fields = (
        entry(0, texts.field_title, &detail.title, 400),
        entry(1, texts.field_authors, &detail.authors.join("; "), 400),
        entry(2, texts.field_isbn, &isbn, 32),
        entry(3, texts.field_publisher, detail.publisher.as_deref().unwrap_or(""), 200),
        entry(4, texts.field_year, &detail.year.map(|n| n.to_string()).unwrap_or_default(), 4),
        entry(5, texts.field_pages, &detail.pages.map(|n| n.to_string()).unwrap_or_default(), 9),
        entry(6, texts.field_language, detail.language.as_deref().unwrap_or(""), 32),
    );
    column.append(&grid);
    let feedback = label("", &["error"]);
    feedback.set_visible(false);
    column.append(&feedback);
    let merge_offer = hbox(8);
    merge_offer.set_visible(false);
    column.append(&merge_offer);

    let row = hbox(8);
    row.set_halign(gtk::Align::End);
    let weak = window.downgrade();
    row.append(&button(texts.cancel, &[], move || {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    }));
    let save = gtk::Button::with_label(texts.save);
    save.add_css_class("suggested-action");
    let (app2, screen2, window2, feedback2, offer2) =
        (Rc::clone(app), screen.clone(), window.downgrade(), feedback.downgrade(), merge_offer.downgrade());
    save.connect_clicked(move |save| {
        let (Some(app), Some(window), Some(feedback), Some(offer)) =
            (Some(Rc::clone(&app2)), window2.upgrade(), feedback2.upgrade(), offer2.upgrade()) else { return };
        let texts = words::texts(app.language());
        let number = |entry: &gtk::Entry| -> Result<Option<i32>, ()> {
            let text = entry.text();
            let text = text.trim();
            if text.is_empty() { Ok(None) } else { text.parse().map(Some).map_err(|_| ()) }
        };
        let (Ok(year), Ok(pages)) = (number(&fields.4), number(&fields.5)) else {
            feedback.set_text(texts.bad_number);
            feedback.set_visible(true);
            return;
        };
        let draft = BookDraft {
            title: fields.0.text().into(),
            authors: fields.1.text().split(';').map(str::trim).filter(|a| !a.is_empty()).map(str::to_owned).collect(),
            isbn: fields.2.text().into(),
            // A correção da revisão não mexe no DOI.
            doi: String::new(),
            publisher: fields.3.text().into(),
            year,
            pages,
            language: fields.6.text().into(),
        };
        let Some(library) = app.library() else { return };
        feedback.set_visible(false);
        save.set_sensitive(false);
        let (screen, save, next) = (screen2.clone(), save.clone(), Rc::clone(&app));
        next.background(async move {
            let got = gio::spawn_blocking(move || library.resolve_review(edition_id, ReviewAction::Manual(draft))).await;
            save.set_sensitive(true);
            match got {
                Ok(Ok(ReviewOutcome::Resolved)) => {
                    window.close();
                    app.refresh();
                    reload(&app, &screen);
                }
                Ok(Ok(ReviewOutcome::DuplicateIsbn { other_edition_id })) => {
                    feedback.set_text(words::texts(app.language()).isbn_taken);
                    feedback.set_visible(true);
                    while let Some(child) = offer.first_child() {
                        offer.remove(&child);
                    }
                    let (app, screen) = (Rc::clone(&app), screen.clone());
                    offer.append(&button(words::texts(app.language()).merge_with_that, &[], move || {
                        let (app2, screen2) = (Rc::clone(&app), screen.clone());
                        merge::open_compare(&app, edition_id, other_edition_id, Rc::new(move || reload(&app2, &screen2)));
                    }));
                    offer.set_visible(true);
                }
                Ok(Err(error)) => {
                    feedback.set_text(&fail_text(&app, &error));
                    feedback.set_visible(true);
                }
                Err(_) => {}
            }
        });
    });
    row.append(&save);
    column.append(&row);
    window.set_child(Some(&column));
    window.present();
}
