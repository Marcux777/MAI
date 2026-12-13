//! Leitura por estante e estatísticas do acervo aberto.

use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;
use mai_core::reading::ReadingStatus;
use mai_desktop_core::{self as core, Filter, Snapshot};

use crate::app::App;
use crate::widgets::{self, button, columns, hbox, label, page_title, panel, vbox};

pub(crate) fn challenges(app: &Rc<App>, snapshot: &Snapshot) -> gtk::Widget {
    let column = vbox(20);
    let head = hbox(12);
    head.append(&page_title(
        "Desafios de leitura",
        "Use uma estante como lista de leitura e acompanhe quantos itens já leu.",
    ));
    let next = app.clone();
    head.append(&button("Gerenciar estantes…", &[], move || super::collections::open(&next)));
    column.append(&head);
    let lists = panel("Progresso por estante");
    if snapshot.collections.is_empty() {
        lists.append(&label(
            "Crie uma estante e adicione itens pela ficha de cada um.",
            &["muted"],
        ));
    }
    // Só os itens ativos, independentemente do limite de capas por prateleira.
    let read: HashMap<_, _> = snapshot.books.iter()
        .map(|book| (book.id, app.reading_status(book) == ReadingStatus::Read))
        .collect();
    for (index, shelf) in snapshot.collections.iter().enumerate() {
        if index > 0 {
            lists.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        let (done, total) = shelf.books.iter().filter_map(|id| read.get(id))
            .fold((0, 0), |(done, total), &finished| (done + usize::from(finished), total + 1));
        let row = hbox(18);
        let info = vbox(6);
        info.set_hexpand(true);
        info.append(&label(&shelf.name, &["strong"]));
        if total == 0 {
            info.append(&label("Estante vazia", &["muted"]));
        } else {
            let bar = gtk::ProgressBar::new();
            bar.set_fraction(done as f64 / total as f64);
            bar.update_property(&[gtk::accessible::Property::Label(&shelf.name)]);
            info.append(&bar);
        }
        row.append(&info);
        if total > 0 {
            row.append(&widgets::tag(&format!("{done} de {total}"), &["muted"]));
            let (app, id) = (app.clone(), shelf.id);
            let open = button("Ver estante", &["chip"], move || app.show_library(Filter::Collection(id)));
            open.update_property(&[gtk::accessible::Property::Label(&format!("Ver estante {}", shelf.name))]);
            row.append(&open);
        }
        lists.append(&row);
    }
    column.append(&lists);
    column.append(&widgets::unavailable(&["Metas anuais", "Conquistas"]));
    super::scrolled(&column)
}

pub(crate) fn statistics(snapshot: &Snapshot) -> gtk::Widget {
    let stats = core::statistics(snapshot);
    let column = vbox(22);
    column.append(&page_title("Estatísticas", "Calculadas com o que está no seu acervo hoje."));
    let cards = hbox(14);
    cards.set_homogeneous(true);
    cards.set_widget_name("stat-cards");
    let rating = stats
        .average_rating
        .map(|r| format!("{} ★", core::decimal((r * 10.0).round() / 10.0)))
        .unwrap_or_else(|| "—".into());
    for (name, value, class) in [
        ("Itens no acervo", core::thousands(stats.books as i64), ""),
        ("Itens lidos", core::thousands(stats.read as i64), "yellow-top"),
        ("Páginas dos lidos", core::thousands(stats.pages_read), "blue-top"),
        ("Nota média", rating, "yellow-top"),
        ("Arquivos", core::thousands(stats.files), ""),
    ] {
        cards.append(&widgets::stat(name, &value, class));
    }
    column.append(&cards);

    let tags = panel("Etiquetas mais usadas");
    let top = stats.tags.first().map_or(0, |t| t.1 as i64);
    for (tag, count) in &stats.tags {
        tags.append(&widgets::bar(tag, *count as i64, top, ("item", "itens")));
    }
    if stats.tags.is_empty() {
        tags.append(&label("Sem etiquetas ainda.", &["muted"]));
    }
    let authors = panel("Autores com mais itens");
    if stats.authors.is_empty() {
        authors.append(&label("Sem autores ainda.", &["muted"]));
    }
    for (i, (author, count)) in stats.authors.iter().enumerate() {
        if i > 0 {
            authors.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        let line = hbox(8);
        let name = label(author, &[]);
        name.set_hexpand(true);
        line.append(&name);
        line.append(&widgets::tag(
            &core::plural((*count).max(0) as usize, "item", "itens"),
            &["muted", "small"],
        ));
        authors.append(&line);
    }
    column.append(&columns(20, &[tags.upcast_ref(), authors.upcast_ref()]));

    column.append(&widgets::unavailable(&["Leituras por mês", "Humor", "Retrospectiva anual"]));
    super::scrolled(&column)
}
