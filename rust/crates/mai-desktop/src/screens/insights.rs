//! Desafios (ainda sem dados) e Estatísticas (só o que o acervo guarda).

use gtk4 as gtk;
use gtk::prelude::*;
use mai_desktop_core::{self as core, Snapshot};

use crate::widgets::{self, hbox, label, page_title, panel, vbox};

pub(crate) fn challenges() -> gtk::Widget {
    let column = vbox(22);
    column.append(&page_title("Desafios e metas", "Desafios pessoais, sem ranking."));
    for (name, what) in [
        ("Meta do ano", "Quantos livros você quer ler e o ritmo para chegar lá."),
        ("Paginômetro", "Páginas lidas contra a sua meta."),
        ("Desafios", "Listas pessoais, como autoras brasileiras ou uma série na ordem."),
        ("Conquistas", "Marcos alcançados no app."),
    ] {
        let card = panel(name);
        card.append(&label(what, &["muted"]));
        card.append(&widgets::unavailable(&["Depende de dados que a MAI ainda não guarda"]));
        column.append(&card);
    }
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
        ("Livros no acervo", core::thousands(stats.books as i64), ""),
        ("Livros lidos", core::thousands(stats.read as i64), "yellow-top"),
        ("Páginas dos lidos", core::thousands(stats.pages_read), "blue-top"),
        ("Nota média", rating, "yellow-top"),
        ("Arquivos", core::thousands(stats.files), ""),
    ] {
        cards.append(&widgets::stat(name, &value, class));
    }
    column.append(&cards);
    let lists = hbox(20);
    lists.set_homogeneous(true);
    let tags = panel("Etiquetas mais usadas");
    let top = stats.tags.first().map_or(0, |t| t.1 as i64);
    for (tag, count) in &stats.tags {
        tags.append(&widgets::bar(tag, *count as i64, top, ("livro", "livros")));
    }
    if stats.tags.is_empty() {
        tags.append(&label("Sem etiquetas ainda.", &["muted"]));
    }
    lists.append(&tags);
    let authors = panel("Autores com mais livros");
    let top = stats.authors.first().map_or(0, |a| a.1);
    for (author, count) in &stats.authors {
        authors.append(&widgets::bar(author, *count, top, ("livro", "livros")));
    }
    if stats.authors.is_empty() {
        authors.append(&label("Sem autores ainda.", &["muted"]));
    }
    lists.append(&authors);
    column.append(&lists);
    column.append(&widgets::unavailable(&[
        "Livros por mês",
        "Tempo lendo",
        "Humores de leitura",
        "Seu ano em livros (imagem)",
    ]));
    super::scrolled(&column)
}
