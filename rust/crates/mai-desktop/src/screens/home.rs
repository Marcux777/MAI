use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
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
        app.tr("Cadastre um livro sem arquivo ou adicione um ebook em EPUB, PDF ou MOBI.", "Add a book without a file or import an EPUB, PDF or MOBI file."),
        &["muted"],
    ));
    let app = Rc::clone(app);
    let add = button(app.tr("+ Adicionar livro", "+ Add book"), &["yellow"], move || super::add_book::open(&app));
    add.set_widget_name("add-book-welcome");
    add.set_halign(gtk::Align::Start);
    hero.append(&add);
    hero
}

pub(crate) fn build(app: &Rc<App>, snapshot: &Rc<Snapshot>) -> gtk::Widget {
    let column = vbox(26);
    let Some(latest) = snapshot.books.first() else {
        column.append(&welcome(app));
        return super::scrolled(&column);
    };

    // Destaque e, ao lado, os números do ano (ainda sem dado), num só painel como no protótipo.
    let top = classed(hbox(0), &["hero-wrap"]);
    let hero = classed(hbox(28), &["hero-main"]);
    hero.set_hexpand(true);
    let cover = widgets::cover(app, latest, true);
    cover.set_valign(gtk::Align::Center);
    hero.append(&cover);
    let words = vbox(10);
    words.set_valign(gtk::Align::Center);
    words.set_hexpand(true);
    words.append(&label(app.tr("ADICIONADO RECENTEMENTE", "RECENTLY ADDED"), &["eyebrow"]));
    words.append(&label(&latest.title, &["hero-title"]));
    let about = core::byline(latest);
    if !about.is_empty() {
        words.append(&label(&about, &["muted"]));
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
        button(app.tr("Mais detalhes", "Quick view"), &[], move || app.quick(id, None))
    };
    quick.set_widget_name("hero-quick");
    actions.append(&quick);
    words.append(&actions);
    hero.append(&words);
    top.append(&hero);
    let side = classed(vbox(0), &["hero-side"]);
    side.set_homogeneous(true);
    side.set_size_request(240, -1);
    for name in [app.tr("Meta do ano", "Annual goal"), app.tr("Paginômetro do ano", "Pages this year"), app.tr("Sequência de leitura", "Reading streak")] {
        let cell = vbox(4);
        cell.append(&label(name, &["muted", "small"]));
        cell.append(&label(app.tr("Ainda não disponível", "Not available yet"), &["strong"]));
        side.append(&cell);
    }
    top.append(&side);
    column.append(&top);

    let statuses = Rc::clone(&app.state.borrow().reading_statuses);
    for shelf in core::home_shelves_with_statuses(snapshot, &statuses, app.language()) {
        column.append(&widgets::shelf(app, snapshot, &shelf));
    }

    column.append(&widgets::unavailable(&[
        app.tr("Continuar lendo", "Continue reading"),
        app.tr("Sua fila", "Your queue"),
        app.tr("Recomendações pelo seu histórico", "Recommendations based on your history"),
        app.tr("Desafios", "Challenges"),
    ]));

    let unread: Vec<i64> = core::filtered(snapshot, &Filter::ToRead, None)
        .iter()
        .map(|b| b.id)
        .collect();
    if !unread.is_empty() {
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
    super::scrolled(&column)
}
