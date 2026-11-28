use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use mai_core::domain::EditionDetail;
use mai_desktop_core::{self as core, Screen, Shelf, Snapshot};

use crate::app::App;
use crate::widgets::{self, button, classed, hbox, label, panel, vbox};

pub(crate) fn build(app: &Rc<App>, snapshot: &Rc<Snapshot>, id: i64) -> gtk::Widget {
    let column = vbox(22);
    let back = {
        let app = Rc::clone(app);
        button("← Biblioteca", &["link"], move || app.go(Screen::Library))
    };
    back.set_halign(gtk::Align::Start);
    column.append(&back);
    let (detail, tab) = {
        let state = app.state.borrow();
        (state.detail.clone().filter(|d| d.edition_id == id), state.book_tab.clone())
    };
    let (Some(detail), Some(book)) = (detail, core::find(snapshot, id)) else {
        column.append(&label("Lendo a ficha…", &["muted"]));
        return super::scrolled(&column);
    };

    let hero = classed(hbox(32), &["hero"]);
    hero.append(&widgets::cover(app, book, true));
    let words = vbox(10);
    words.set_valign(gtk::Align::Center);
    words.set_hexpand(true);
    let read = detail.read_status == "read";
    words.append(&label(if read { "LIDO" } else { "PARA LER" }, &["eyebrow"]));
    let title = label(&detail.title, &["hero-title"]);
    title.set_widget_name("book-title");
    words.append(&title);
    let mut about = vec![detail.authors.join(", ")];
    about.extend(detail.year.map(|y| y.to_string()));
    about.extend(detail.pages.filter(|p| *p > 0).map(|p| format!("{p} páginas")));
    about.extend(detail.publisher.clone());
    about.extend(detail.language.clone());
    about.retain(|s| !s.is_empty());
    words.append(&label(&about.join(" · "), &["muted"]));
    words.append(&stars(app, id, detail.rating));

    let actions = hbox(10);
    if let Some(file) = detail.files.first() {
        let (app, file_id) = (Rc::clone(app), file.id);
        actions.append(&button("Abrir arquivo", &["primary"], move || app.open_file(file_id)));
    } else {
        actions.append(&label("Sem arquivo no acervo", &["muted"]));
    }
    actions.append(&widgets::tag("Estante", &["muted", "small"]));
    let status = gtk::DropDown::from_strings(&["Para ler", "Lido"]);
    status.set_widget_name("read-status");
    status.set_selected(u32::from(read));
    status.set_valign(gtk::Align::Center);
    let weak = Rc::downgrade(app);
    status.connect_selected_notify(move |dropdown| {
        let wanted = dropdown.selected() == 1;
        if let Some(app) = weak.upgrade() {
            if wanted != read {
                app.write(move |library| library.set_read(id, wanted));
            }
        }
    });
    actions.append(&status);
    words.append(&actions);
    hero.append(&words);
    column.append(&hero);

    let pages = gtk::Stack::new();
    pages.add_titled(&overview(&detail), Some("geral"), "Visão geral");
    pages.add_titled(
        &widgets::unavailable(&["Progresso", "Sessões de leitura", "Leitor dentro da MAI"]),
        Some("sessoes"),
        "Sessões",
    );
    pages.add_titled(
        &widgets::unavailable(&["Resenha", "Citações"]),
        Some("resenha"),
        "Resenha e citações",
    );
    pages.add_titled(&files(app, &detail), Some("arquivo"), "Arquivo e metadados");
    pages.set_vhomogeneous(false);
    pages.set_visible_child_name(&tab);
    let weak = Rc::downgrade(app);
    pages.connect_visible_child_name_notify(move |stack| {
        if let (Some(app), Some(name)) = (weak.upgrade(), stack.visible_child_name()) {
            app.state.borrow_mut().book_tab = name.to_string();
        }
    });
    let switcher = gtk::StackSwitcher::new();
    switcher.set_stack(Some(&pages));
    switcher.set_halign(gtk::Align::Start);
    column.append(&switcher);
    column.append(&pages);

    let same: Vec<i64> = snapshot
        .books
        .iter()
        .filter(|b| b.id != id && !book.authors.is_empty() && b.authors == book.authors)
        .map(|b| b.id)
        .take(core::SHELF_LIMIT)
        .collect();
    if !same.is_empty() {
        let more = Shelf {
            title: "Mais do mesmo autor".into(),
            subtitle: "no seu acervo".into(),
            books: same,
        };
        column.append(&widgets::shelf(app, snapshot, &more));
    }
    super::scrolled(&column)
}

fn stars(app: &Rc<App>, id: i64, rating: Option<f64>) -> gtk::Box {
    let line = hbox(0);
    for star in 1..=5u8 {
        let full = f64::from(star);
        let (app, next) = (Rc::clone(app), core::next_rating(rating, star));
        let control = button("★", &["star"], move || {
            app.write(move |library| library.set_rating(id, next));
        });
        match rating {
            Some(value) if value >= full => control.add_css_class("full"),
            Some(value) if value >= full - 0.5 => control.add_css_class("half"),
            _ => {}
        }
        control.set_widget_name(&format!("star-{star}"));
        control.set_tooltip_text(Some(&format!("{star} de 5; clique de novo para meia estrela")));
        control.update_property(&[gtk::accessible::Property::Label(&format!("Dar nota {star}"))]);
        line.append(&control);
    }
    let text = match rating {
        Some(value) => format!("{} de 5", core::decimal(value)),
        None => "Ainda sem nota sua".into(),
    };
    let caption = widgets::tag(&text, &["muted", "small"]);
    caption.set_widget_name("rating-text");
    caption.set_margin_start(12);
    line.append(&caption);
    line
}

fn overview(detail: &EditionDetail) -> gtk::Box {
    let line = hbox(20);
    let left = vbox(10);
    left.set_hexpand(true);
    left.append(&label("Sinopse", &["h2"]));
    let synopsis = label(
        detail.description.as_deref().filter(|s| !s.is_empty()).unwrap_or("Sem sinopse no acervo."),
        &[],
    );
    synopsis.set_selectable(true);
    left.append(&synopsis);
    left.append(&widgets::unavailable(&["Como este livro é para você (humor)"]));
    line.append(&left);
    let facts = panel("");
    facts.set_size_request(320, -1);
    facts.set_valign(gtk::Align::Start);
    let fact = |name: &str, value: String| {
        facts.append(&label(name, &["muted", "small"]));
        facts.append(&label(&value, &["strong"]));
    };
    let none = || "Não informado".to_string();
    fact(
        "Etiquetas",
        if detail.tags.is_empty() { none() } else { detail.tags.join(" · ") },
    );
    let series = detail.series.clone().map(|s| match detail.series_position {
        Some(position) => format!("{s} · volume {}", core::decimal(position)),
        None => s,
    });
    fact("Série", series.unwrap_or_else(none));
    let public: Vec<String> = detail
        .external_ratings
        .iter()
        .filter_map(|r| {
            let average = r.average?;
            let scale = r.scale.unwrap_or(5.0);
            let count = r.count.map(|c| format!(" ({c} avaliações)")).unwrap_or_default();
            Some(format!("{}: {} de {}{count}", r.source, core::decimal(average), core::decimal(scale)))
        })
        .collect();
    fact("Nota pública", if public.is_empty() { none() } else { public.join("\n") });
    fact("Ritmo e avisos de conteúdo", "Ainda não disponível".into());
    line.append(&facts);
    line
}

fn files(app: &Rc<App>, detail: &EditionDetail) -> gtk::Box {
    let column = vbox(12);
    let list = panel("Arquivos");
    if detail.files.is_empty() {
        list.append(&label("Nenhum arquivo.", &["muted"]));
    }
    for file in &detail.files {
        let row = hbox(12);
        let info = vbox(2);
        info.set_hexpand(true);
        let path = label(&file.path, &["strong"]);
        path.set_selectable(true);
        info.append(&path);
        let size = file.size.filter(|s| *s >= 0).map(|s| core::file_size(s as u64));
        let mut facts: Vec<String> = file.ext.iter().map(|e| e.to_uppercase()).collect();
        facts.extend(size);
        if file.drm {
            facts.push("com DRM".into());
        }
        info.append(&label(&facts.join(" · "), &["muted", "small"]));
        row.append(&info);
        let (app, file_id) = (Rc::clone(app), file.id);
        row.append(&button("Abrir", &[], move || app.open_file(file_id)));
        list.append(&row);
    }
    column.append(&list);
    let ids = panel("Identificadores");
    if detail.identifiers.is_empty() {
        ids.append(&label("Nenhum identificador.", &["muted"]));
    }
    for identifier in &detail.identifiers {
        let line = label(&format!("{}: {}", identifier.scheme, identifier.value), &[]);
        line.set_selectable(true);
        ids.append(&line);
    }
    column.append(&ids);
    column
}
