use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use mai_core::reading::ReadingStatus;
use mai_desktop_core::{self as core, Filter, Screen, Snapshot};

use crate::app::App;
use crate::widgets::{self, button, classed, hbox, label, vbox};

/// Sorteia entre os não lidos e abre a ficha.
pub(crate) fn draw(app: &Rc<App>, ids: &[i64]) {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or_default();
    if let Some(id) = core::pick(ids, seed) {
        app.go(Screen::Book(id));
    }
}

pub(crate) fn welcome(app: &Rc<App>) -> gtk::Box {
    let hero = classed(vbox(12), &["hero"]);
    hero.set_widget_name("empty-library");
    hero.append(&label(app.tr("Seu acervo está vazio", "Your library is empty"), &["hero-title"]));
    hero.append(&label(
        app.tr("Cadastre um livro ou artigo, escolha arquivos ou importe suas referências.", "Add a book or article, choose files or import references."),
        &["muted"],
    ));
    let actions = widgets::flow(6);
    let next = app.clone();
    let add = button(app.tr("Adicionar livro", "Add book"), &["yellow"], move || super::add_book::open(&next));
    add.set_widget_name("add-book-welcome");
    actions.append(&add);
    let next = app.clone();
    actions.append(&button("Artigo por DOI ou arXiv…", &[], move || super::add_article::open(&next)));
    let next = app.clone();
    actions.append(&button("Escolher arquivos…", &[], move || next.pick_files()));
    let next = app.clone();
    actions.append(&button("Importar referências…", &[], move || super::interchange::choose(&next, None)));
    hero.append(&actions);
    hero
}

pub(crate) fn build(app: &Rc<App>, snapshot: &Rc<Snapshot>) -> gtk::Widget {
    let column = vbox(26);
    let Some(latest) = snapshot.books.first() else {
        column.append(&welcome(app));
        return super::scrolled(&column);
    };

    let statuses = Rc::clone(&app.state.borrow().reading_statuses);
    let top = classed(hbox(0), &["hero-wrap"]);
    let hero = classed(hbox(28), &["hero-main"]);
    hero.set_hexpand(true);
    let cover = widgets::cover(app, latest, true);
    cover.set_valign(gtk::Align::Center);
    hero.append(&cover);
    let words = vbox(10);
    words.set_valign(gtk::Align::Center);
    words.set_hexpand(true);
    words.append(&label(app.tr("ÚLTIMA ADIÇÃO", "LATEST ADDITION"), &["eyebrow"]));
    words.append(&label(&latest.title, &["hero-title"]));
    let about = core::byline(latest);
    if !about.is_empty() {
        words.append(&label(&about, &["muted"]));
    }
    if app.modern_theme() {
        let status = widgets::tag(app.status_label(latest), &["hero-status"]);
        status.set_halign(gtk::Align::Start);
        words.append(&status);
    } else {
        words.append(&label(app.status_label(latest), &["strong"]));
    }
    let actions = hbox(10);
    actions.set_margin_top(8);
    let id = latest.id;
    let open = {
        let app = Rc::clone(app);
        button(app.tr("Abrir ficha", "Open book details"), &["primary"], move || app.go(Screen::Book(id)))
    };
    actions.append(&open);
    let quick = {
        let app = Rc::clone(app);
        button(app.tr("Resumo rápido", "Quick view"), &[], move || app.quick(id, None))
    };
    quick.set_widget_name("hero-quick");
    actions.append(&quick);
    words.append(&actions);
    hero.append(&words);
    top.append(&hero);
    let side = classed(vbox(0), &["hero-side"]);
    side.set_homogeneous(true);
    side.set_size_request(162, -1);
    let count = |status| snapshot.books.iter()
        .filter(|book| core::current_status(book, &statuses) == status)
        .count();
    for (name, total) in [
        (app.tr("Itens no acervo", "Library items"), snapshot.books.len()),
        (app.tr("Em leitura", "Reading"), count(ReadingStatus::Reading)),
        (app.tr("Lidos", "Read"), count(ReadingStatus::Read)),
    ] {
        let cell = vbox(4);
        cell.set_valign(gtk::Align::Center);
        cell.append(&label(name, &["muted", "small"]));
        cell.append(&label(&core::thousands(total as i64), &["stat-value"]));
        side.append(&cell);
    }
    top.append(&side);
    column.append(&top);

    for shelf in core::home_shelves_with_statuses(snapshot, &statuses, app.language()) {
        column.append(&widgets::shelf(app, snapshot, &shelf));
    }

    let unread: Vec<i64> = core::filtered(snapshot, &Filter::ToRead, None)
        .iter()
        .map(|b| b.id)
        .collect();
    if unread.len() > 1 {
        let banner = classed(hbox(12), &["banner"]);
        banner.set_widget_name("draw-banner");
        let words = vbox(4);
        words.set_hexpand(true);
        words.append(&label(app.tr("Sem saber o que ler agora?", "What should you read next?"), &["h2"]));
        words.append(&label(app.tr("Escolha por tamanho e etiqueta, ou deixe a MAI sortear um não lido.", "Choose by length and tag or let MAI pick an unread book."), &[]));
        banner.append(&words);
        let choose = {
            let app = Rc::clone(app);
            button(app.tr("Descobrir", "Discover"), &["yellow"], move || app.go(Screen::Discover))
        };
        banner.append(&choose);
        let random = {
            let app = Rc::clone(app);
            button(app.tr("Sortear um não lido", "Pick an unread book"), &["ghost-on-dark"], move || draw(&app, &unread))
        };
        banner.append(&random);
        column.append(&banner);
    }
    column.append(&widgets::unavailable(&["Fila personalizada", "Sugestões pelo histórico"]));
    super::scrolled(&column)
}
