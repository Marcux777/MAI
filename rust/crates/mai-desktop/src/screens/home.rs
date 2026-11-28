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
    hero.append(&label("Seu acervo está vazio", &["hero-title"]));
    hero.append(&label(
        "Adicione arquivos EPUB, PDF ou MOBI, ou arraste-os para a janela. Os originais não são movidos.",
        &["muted"],
    ));
    let app = Rc::clone(app);
    let add = button("+ Adicionar livro", &["yellow"], move || app.pick_files());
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

    let top = hbox(0);
    let hero = classed(hbox(28), &["hero"]);
    hero.set_hexpand(true);
    hero.append(&widgets::cover(app, latest, true));
    let words = vbox(10);
    words.set_valign(gtk::Align::Center);
    words.set_hexpand(true);
    words.append(&label("ADICIONADO RECENTEMENTE", &["eyebrow"]));
    words.append(&label(&latest.title, &["hero-title"]));
    let mut about = vec![latest.authors.clone()];
    about.extend(latest.pages.filter(|p| *p > 0).map(|p| format!("{p} páginas")));
    about.retain(|s| !s.is_empty());
    words.append(&label(&about.join(" · "), &["muted"]));
    let actions = hbox(10);
    let id = latest.id;
    let open = {
        let app = Rc::clone(app);
        button("Mais detalhes", &["primary"], move || app.go(Screen::Book(id)))
    };
    actions.append(&open);
    words.append(&actions);
    hero.append(&words);
    top.append(&hero);
    let side = vbox(12);
    side.set_margin_start(16);
    side.set_size_request(260, -1);
    for name in ["Meta do ano", "Paginômetro do ano", "Sequência de leitura"] {
        let card = classed(vbox(4), &["stat"]);
        card.set_vexpand(true);
        card.append(&label(name, &["muted", "small"]));
        card.append(&label("Ainda não disponível", &["strong"]));
        side.append(&card);
    }
    top.append(&side);
    column.append(&top);

    for shelf in core::home_shelves(snapshot) {
        column.append(&widgets::shelf(app, snapshot, &shelf));
    }

    let unread: Vec<i64> = core::filtered(snapshot, &Filter::ToRead, None)
        .iter()
        .map(|b| b.id)
        .collect();
    if !unread.is_empty() {
        let banner = classed(hbox(12), &["banner"]);
        let words = vbox(4);
        words.set_hexpand(true);
        words.append(&label("Sem saber o que ler agora?", &["h2"]));
        words.append(&label("Escolha por tamanho e etiqueta, ou deixe a MAI sortear um não lido.", &[]));
        banner.append(&words);
        let choose = {
            let app = Rc::clone(app);
            button("Descobrir", &["yellow"], move || app.go(Screen::Discover))
        };
        banner.append(&choose);
        let random = {
            let app = Rc::clone(app);
            button("Sortear um não lido", &[], move || draw(&app, &unread))
        };
        banner.append(&random);
        column.append(&banner);
    }
    column.append(&widgets::unavailable(&[
        "Continuar lendo",
        "Sua fila",
        "Recomendações pelo seu histórico",
        "Desafios",
    ]));
    super::scrolled(&column)
}
