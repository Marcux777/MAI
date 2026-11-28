//! Desafios (ainda sem dados) e Estatísticas (só o que o acervo guarda).
//!
//! O layout segue o protótipo; onde a MAI não guarda o dado, o bloco diz "Ainda não disponível"
//! em vez de mostrar número de exemplo.

use gtk4 as gtk;
use gtk::prelude::*;
use mai_desktop_core::{self as core, Snapshot};

use crate::widgets::{self, classed, columns, hbox, label, page_title, panel, vbox};

/// Metade colorida do topo de Desafios (meta em verde, paginômetro em azul).
fn goal_half(class: &str, eyebrow: &str, what: &str, ring: bool) -> gtk::Box {
    let half = classed(hbox(24), &[class]);
    half.set_hexpand(true);
    if ring {
        let circle = classed(vbox(0), &["ring"]);
        circle.set_valign(gtk::Align::Center);
        // Um só filho num box homogêneo ocupa a altura toda: o traço fica no centro.
        circle.set_homogeneous(true);
        let mark = label("—", &[]);
        mark.set_halign(gtk::Align::Center);
        mark.set_valign(gtk::Align::Center);
        circle.append(&mark);
        circle.update_property(&[gtk::accessible::Property::Label("Meta ainda não disponível")]);
        half.append(&circle);
    }
    let words = vbox(8);
    words.set_valign(gtk::Align::Center);
    words.set_hexpand(true);
    words.append(&label(eyebrow, &["eyebrow"]));
    words.append(&label("Ainda não disponível", &["big-number"]));
    words.append(&label(what, &["on-color"]));
    half.append(&words);
    half
}

/// Prateleira vazia de um desafio: vagas tracejadas sobre a tábua, sem livro inventado.
fn empty_slots(count: usize) -> gtk::Box {
    let column = vbox(0);
    let slots = hbox(6);
    slots.set_margin_start(8);
    for _ in 0..count {
        let slot = classed(vbox(0), &["slot"]);
        slot.set_valign(gtk::Align::End);
        slots.append(&slot);
    }
    column.append(&slots);
    column.append(&classed(hbox(0), &["plank", "thin"]));
    column
}

pub(crate) fn challenges() -> gtk::Widget {
    let column = vbox(26);
    column.append(&page_title(
        "Desafios e metas",
        "Desafios pessoais, sem ranking: você contra você mesma.",
    ));
    let goals = hbox(0);
    goals.set_homogeneous(true);
    goals.append(&goal_half(
        "goal",
        "META DO ANO",
        "Quantos livros você quer ler no ano e o ritmo para chegar lá.",
        true,
    ));
    goals.append(&goal_half(
        "pages-goal",
        "PAGINÔMETRO",
        "Páginas lidas no ano contra a sua meta, com a média por dia.",
        false,
    ));
    column.append(&goals);

    column.append(&label("Desafios ativos", &["h2"]));
    let card = panel("");
    let head = hbox(8);
    let name = label("Seus desafios aparecem aqui", &["h3"]);
    name.set_hexpand(true);
    head.append(&name);
    head.append(&widgets::tag("Ainda não disponível", &["badge"]));
    card.append(&head);
    card.append(&label(
        "Listas pessoais, como autoras brasileiras ou uma série na ordem. Cada livro lido ocupa uma vaga da prateleira.",
        &["muted", "small"],
    ));
    card.append(&empty_slots(6));
    card.set_widget_name("unavailable");
    column.append(&card);

    column.append(&label("Conquistas", &["h2"]));
    let medals = panel("");
    let row = hbox(16);
    let medal = classed(gtk::Label::new(Some("?")), &["medal"]);
    medal.set_valign(gtk::Align::Center);
    row.append(&medal);
    let words = vbox(4);
    words.set_hexpand(true);
    words.append(&label("Marcos alcançados no app", &["h3"]));
    words.append(&label(
        "Dependem do histórico de leitura, que a MAI ainda não guarda.",
        &["muted", "small"],
    ));
    row.append(&words);
    let badge = widgets::tag("Ainda não disponível", &["badge"]);
    badge.set_valign(gtk::Align::Center);
    row.append(&badge);
    medals.append(&row);
    column.append(&medals);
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

    // Linha do protótipo "por mês | humores": mesmo lugar, sem gráfico inventado.
    let months = panel("Livros por mês");
    months.append(&widgets::unavailable(&["Precisa da data em que cada livro foi lido"]));
    let moods = panel("Seus humores de leitura");
    moods.append(&widgets::unavailable(&["Precisa do humor marcado em cada livro"]));
    let time_row = hbox(20);
    months.set_hexpand(true);
    time_row.append(&months);
    moods.set_size_request(340, -1);
    time_row.append(&moods);
    column.append(&time_row);

    let tags = panel("Etiquetas mais usadas");
    let top = stats.tags.first().map_or(0, |t| t.1 as i64);
    for (tag, count) in &stats.tags {
        tags.append(&widgets::bar(tag, *count as i64, top, ("livro", "livros")));
    }
    if stats.tags.is_empty() {
        tags.append(&label("Sem etiquetas ainda.", &["muted"]));
    }
    let authors = panel("Autores com mais livros");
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
            &core::plural((*count).max(0) as usize, "livro", "livros"),
            &["muted", "small"],
        ));
        authors.append(&line);
    }
    column.append(&columns(20, &[tags.upcast_ref(), authors.upcast_ref()]));

    let year = panel("Seu ano em livros");
    year.append(&label(
        "Uma imagem no formato de story para guardar ou postar onde quiser. A imagem não é enviada pelo app.",
        &["muted"],
    ));
    year.append(&widgets::unavailable(&["Imagem do ano (PNG)", "Tempo lendo"]));
    column.append(&year);
    super::scrolled(&column)
}
