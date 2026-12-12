use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;
use mai_core::domain::EditionDetail;
use mai_core::reading::{ReadingStatus, UiLanguage};
use mai_desktop_core::{self as core, Screen, Shelf, Snapshot};

use crate::app::App;
use crate::widgets::{self, button, classed, hbox, label, panel, vbox};

fn status_tab(status: ReadingStatus) -> &'static str {
    match status {
        ReadingStatus::WantToRead => "planejamento",
        ReadingStatus::Reading => "sessoes",
        ReadingStatus::Read => "conclusao",
        ReadingStatus::Paused | ReadingStatus::Abandoned => "geral",
    }
}

pub(crate) fn build(app: &Rc<App>, snapshot: &Rc<Snapshot>, id: i64) -> gtk::Widget {
    let column = vbox(22);
    let back = {
        let app = Rc::clone(app);
        button(app.tr("← Biblioteca", "← Library"), &["link"], move || app.go(Screen::Library))
    };
    back.set_halign(gtk::Align::Start);
    column.append(&back);
    let (detail, tab, similar) = {
        let state = app.state.borrow();
        (
            state.detail.clone().filter(|d| d.edition_id == id),
            state.book_tab.clone(),
            state.similar.clone(),
        )
    };
    let (Some(detail), Some(book)) = (detail, core::find(snapshot, id)) else {
        column.append(&label(app.tr("Lendo a ficha…", "Loading book…"), &["muted"]));
        return super::scrolled(&column);
    };

    // Topo da ficha: capa sobre a tábua, dados, ações e as abas, com a faixa amarela embaixo.
    let top = classed(vbox(0), &["book-hero"]);
    let hero = hbox(32);
    let standing = vbox(0);
    standing.set_valign(gtk::Align::Start);
    let cover = widgets::cover(app, book, true);
    cover.set_margin_start(10);
    standing.append(&cover);
    standing.append(&classed(hbox(0), &["plank", "thin"]));
    hero.append(&standing);
    let words = vbox(10);
    words.set_valign(gtk::Align::Center);
    words.set_hexpand(true);
    let current = app.reading_status(book);
    words.append(&label(
        &current.label(app.language()).to_uppercase(),
        &["eyebrow"],
    ));
    let title = label(&detail.title, &["hero-title"]);
    title.set_widget_name("book-title");
    words.append(&title);
    let mut about = vec![detail.authors.join(", ")];
    about.extend(detail.year.map(|y| y.to_string()));
    about.extend(detail.pages.filter(|p| *p > 0).map(|n| match app.language() {
        UiLanguage::Pt => mai_desktop_core::pages_label(n),
        UiLanguage::En => format!("{n} pages"),
    }));
    about.extend(detail.publisher.clone());
    about.extend(detail.language.clone());
    about.retain(|s| !s.is_empty());
    words.append(&label(&about.join(" · "), &["muted"]));
    let actions = hbox(10);
    if let Some(file) = detail.files.first() {
        let (app, file_id) = (Rc::clone(app), file.id);
        actions.append(&button(app.tr("Abrir arquivo", "Open file"), &["primary"], move || {
            app.open_file(file_id)
        }));
    } else {
        actions.append(&label(app.tr("Sem arquivo no acervo", "No file in library"), &["muted"]));
    }
    actions.append(&widgets::tag("Estante", &["muted", "small"]));
    actions.append(&super::cover::menu(app, &detail, book.cover_path.is_some()));
    {
        let handle = Rc::clone(app);
        let merge = button(
            mai_desktop_core::review::texts(app.language()).merge_with,
            &[],
            move || {
                super::merge::open(&handle, id, Rc::new(|| {}));
            },
        );
        merge.set_widget_name("book-merge");
        actions.append(&merge);
    }
    // Mantém as posições das duas opções que a ficha já oferecia.
    const STATUSES: [ReadingStatus; 5] = [
        ReadingStatus::WantToRead,
        ReadingStatus::Read,
        ReadingStatus::Reading,
        ReadingStatus::Paused,
        ReadingStatus::Abandoned,
    ];
    let status = gtk::DropDown::from_strings(&STATUSES.map(|s| s.label(app.language())));
    status.set_widget_name("read-status");
    let a11y = match app.language() {
        UiLanguage::Pt => "Status de leitura",
        UiLanguage::En => "Reading status",
    };
    status.update_property(&[gtk::accessible::Property::Label(a11y)]);
    status.set_selected(
        STATUSES
            .iter()
            .position(|&s| s == current)
            .unwrap_or_default() as u32,
    );
    status.set_valign(gtk::Align::Center);
    let weak = Rc::downgrade(app);
    status.connect_selected_notify(move |dropdown| {
        let Some(&wanted) = STATUSES.get(dropdown.selected() as usize) else {
            return;
        };
        if let Some(app) = weak.upgrade().filter(|_| wanted != current) {
            dropdown.set_sensitive(false);
            app.state.borrow_mut().book_tab = status_tab(wanted).into();
            app.write(move |library| library.set_reading_status(id, wanted));
        }
    });
    actions.append(&status);
    words.append(&actions);
    hero.append(&words);
    top.append(&hero);

    let pages = gtk::Stack::new();
    pages.set_widget_name("book-tabs");
    let summary = vbox(12);
    let shelves = {
        let app = Rc::clone(app);
        button(app.tr("Estantes deste livro", "Shelves for this book"), &["chip"], move || {
            super::collections::for_book(&app, id)
        })
    };
    shelves.set_widget_name("book-shelves");
    shelves.set_halign(gtk::Align::Start);
    summary.append(&shelves);
    if matches!(current, ReadingStatus::Paused | ReadingStatus::Abandoned) {
        summary.append(&super::reading_sessions::build(app, id, false));
    }
    summary.append(&overview(app, &detail));
    pages.add_titled(&summary, Some("geral"), app.tr("Visão geral", "Overview"));
    if current == ReadingStatus::WantToRead {
        let plan = panel(match app.language() { UiLanguage::Pt => "Metas e desafios", UiLanguage::En => "Goals and challenges" });
        plan.set_widget_name("book-reading-plan");
        plan.append(&label(match app.language() {
            UiLanguage::Pt => "A associação deste livro a metas e desafios será disponibilizada com o RF-DES.",
            UiLanguage::En => "Adding this book to goals and challenges will be available with RF-DES.",
        }, &["muted"]));
        pages.add_titled(&plan, Some("planejamento"), match app.language() { UiLanguage::Pt => "Planejamento", UiLanguage::En => "Planning" });
    }
    if current == ReadingStatus::Reading {
        let reading = vbox(12);
        reading.append(&super::reading_dates::build(app, id, super::reading_dates::DateKind::Start));
        reading.append(&super::progress::build(app, id, detail.pages));
        reading.append(&super::reading_sessions::build(app, id, true));
        reading.append(&widgets::unavailable(match app.language() {
            UiLanguage::Pt => &["Leitor dentro da MAI"],
            UiLanguage::En => &["E-book reader"],
        }));
        pages.add_titled(
            &reading,
            Some("sessoes"),
            match app.language() {
            UiLanguage::Pt => "Leitura",
            UiLanguage::En => "Reading",
            },
        );
    }
    if current == ReadingStatus::Read {
        let finished = vbox(12);
        finished.append(&super::reading_dates::build(app, id, super::reading_dates::DateKind::Finish));
        finished.append(&super::reading_sessions::build(app, id, false));
        let handle = app.clone();
        let again = button(match app.language() {
            UiLanguage::Pt => "Iniciar releitura", UiLanguage::En => "Start rereading",
        }, &["primary"], move || {
            handle.write(move |library| library.start_reread(id));
        });
        again.set_widget_name("start-reread");
        finished.append(&again);
        finished.append(&widgets::unavailable(match app.language() {
            UiLanguage::Pt => &["Resenha por leitura", "Citações", "Humor"],
            UiLanguage::En => &["Review per reading", "Quotes", "Mood"],
        }));
        pages.add_titled(&finished, Some("conclusao"), match app.language() { UiLanguage::Pt => "Leitura concluída", UiLanguage::En => "Finished reading" });
    }
    pages.add_titled(&files(app, &detail), Some("arquivo"), app.tr("Arquivo e metadados", "File and metadata"));
    pages.set_vhomogeneous(false);
    let selected = if matches!(tab.as_str(), "sessoes" | "planejamento" | "conclusao") && tab != status_tab(current) {
        let target = status_tab(current);
        app.state.borrow_mut().book_tab = target.into();
        target
    } else { &tab };
    pages.set_visible_child_name(selected);
    let weak = Rc::downgrade(app);
    pages.connect_visible_child_name_notify(move |stack| {
        if let (Some(app), Some(name)) = (weak.upgrade(), stack.visible_child_name()) {
            app.state.borrow_mut().book_tab = name.to_string();
        }
    });
    let switcher = gtk::StackSwitcher::new();
    switcher.set_stack(Some(&pages));
    switcher.set_halign(gtk::Align::Start);
    top.append(&switcher);
    column.append(&top);
    if !similar.is_empty() {
        column.append(&similar_notice(app, id, &similar));
    }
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
            title: app.tr("Mais do autor", "More by this author").into(),
            subtitle: app.tr("no seu acervo", "in your library").into(),
            books: same,
        };
        column.append(&widgets::shelf(app, snapshot, &more));
    }
    super::scrolled(&column)
}

/// Outro livro com o mesmo título e autor (por exemplo, o cadastrado à mão e o importado depois): a ficha oferece
/// comparar e mesclar, sem mesclar sozinha.
fn similar_notice(app: &Rc<App>, id: i64, similar: &[mai_app::MergeTarget]) -> gtk::Box {
    let texts = mai_desktop_core::review::texts(app.language());
    let notice = classed(vbox(8), &["notice"]);
    notice.set_widget_name("book-similar");
    notice.append(&label(texts.looks_same, &["strong"]));
    for other in similar {
        let line = hbox(12);
        let mut about = vec![other.title.clone()];
        about.extend((!other.author.is_empty()).then(|| other.author.clone()));
        about.extend(other.year.map(|y| y.to_string()));
        let name = label(&about.join(" · "), &[]);
        name.set_hexpand(true);
        line.append(&name);
        let (handle, drop_id) = (Rc::clone(app), other.edition_id);
        line.append(&button(texts.compare_merge, &[], move || {
            super::merge::open_compare(&handle, id, drop_id, Rc::new(|| {}));
        }));
        notice.append(&line);
    }
    notice
}

pub(super) fn stars(app: &Rc<App>, id: i64, rating: Option<f64>) -> gtk::Box {
    let line = hbox(0);
    let english = app.language() == UiLanguage::En;
    for star in 1..=5u8 {
        let full = f64::from(star);
        let (app, next) = (Rc::clone(app), core::next_rating(rating, star));
        let filled = rating.is_some_and(|value| value >= full - 0.5);
        let control = button(if filled { "★" } else { "☆" }, &["star"], move || {
            app.write(move |library| library.set_rating(id, next));
        });
        match rating {
            Some(value) if value >= full => control.add_css_class("full"),
            Some(value) if value >= full - 0.5 => control.add_css_class("half"),
            _ => {}
        }
        control.set_widget_name(&format!("star-{star}"));
        let (help, name) = if english {
            (format!("{star} out of 5. Click again for half a star."), format!("Rate {star}"))
        } else {
            (format!("{star} de 5. Clique de novo para meia estrela."), format!("Dar nota {star}"))
        };
        control.set_tooltip_text(Some(&help));
        control.update_property(&[gtk::accessible::Property::Label(&name)]);
        line.append(&control);
    }
    let text = match rating {
        Some(value) if app.language() == UiLanguage::En => format!("{value} out of 5"),
        Some(value) => format!("{} de 5", core::decimal(value)),
        None => app.tr("Ainda sem nota sua", "Not rated yet").into(),
    };
    let caption = widgets::tag(&text, &["muted", "small"]);
    caption.set_widget_name("rating-text");
    caption.set_margin_start(12);
    line.append(&caption);
    line
}

fn overview(app: &Rc<App>, detail: &EditionDetail) -> gtk::Box {
    let line = hbox(20);
    let left = vbox(10);
    left.set_hexpand(true);
    left.append(&label(app.tr("Sinopse", "Synopsis"), &["h2"]));
    let synopsis = label(
        detail
            .description
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(app.tr("Sem sinopse no acervo.", "No synopsis available.")),
        &[],
    );
    synopsis.set_selectable(true);
    synopsis.set_widget_name("book-synopsis");
    left.append(&synopsis);
    let reviews = panel(app.tr("Resenhas online", "Online reviews"));
    reviews.set_widget_name("book-online-reviews");
    let links = online_review_links(detail);
    if links.is_empty() {
        reviews.append(&label(
            app.tr("Nenhuma fonte de resenhas vinculada a este livro.", "No review sources linked to this book."),
            &["muted"],
        ));
    } else {
        reviews.append(&label(app.tr("Leia as resenhas disponíveis nas páginas das fontes. O conteúdo depende de cada catálogo e da conexão.", "Open a source to read available reviews. Content depends on the catalog and your connection."), &["muted"]));
        for (name, url) in links {
            let app = Rc::clone(app);
            reviews.append(&button(&name, &["link"], move || app.launch_uri(&url)));
        }
    }
    left.append(&reviews);
    line.append(&left);
    let facts = panel("");
    facts.set_size_request(320, -1);
    facts.set_valign(gtk::Align::Start);
    let fact = |name: &str, value: String| {
        facts.append(&label(name, &["muted", "small"]));
        facts.append(&label(&value, &["strong"]));
    };
    let none = || app.tr("Não informado", "Not specified").to_string();
    fact(
        app.tr("Quantidade de páginas", "Page count"),
        detail
            .pages
            .filter(|p| *p > 0)
            .map(|p| p.to_string())
            .unwrap_or_else(none),
    );
    let average = detail.external_ratings.iter().find(|r| r.average.is_some());
    let count = average
        .filter(|r| r.count.is_some())
        .or_else(|| detail.external_ratings.iter().find(|r| r.count.is_some()));
    fact(
        app.tr("Avaliação média", "Average rating"),
        average
            .and_then(|r| {
                r.average.map(|a| {
                    format!(
                        "{} de {} · {}",
                        core::decimal(a),
                        core::decimal(r.scale.unwrap_or(5.0)),
                        r.source
                    )
                })
            })
            .unwrap_or_else(none),
    );
    fact(
        app.tr("Quantidade de avaliadores", "Number of ratings"),
        count
            .and_then(|r| r.count.map(|c| format!("{c} · {}", r.source)))
            .unwrap_or_else(none),
    );
    let csl = &detail.csl;
    fact(app.tr("Tipo", "Type"), mai_core::csl::type_label(&csl.item_type).into());
    facts.append(&kind_buttons(
        app,
        detail.edition_id,
        mai_core::csl::kind(&csl.item_type),
    ));
    for (name, value) in [
        (app.tr("Periódico ou evento", "Journal or event"), &csl.container_title),
        (app.tr("Data", "Date"), &csl.issued),
        ("Volume", &csl.volume),
        (app.tr("Número", "Issue"), &csl.issue),
        (app.tr("Páginas", "Pages"), &csl.page),
        (app.tr("Chave de citação", "Citation key"), &csl.citation_key),
    ] {
        if let Some(value) = value {
            fact(name, value.clone());
        }
    }
    fact(
        app.tr("Gêneros, assuntos e etiquetas", "Genres, subjects and tags"),
        if detail.tags.is_empty() {
            none()
        } else {
            detail.tags.join(" · ")
        },
    );
    let series = detail.series.clone().map(|s| match detail.series_position {
        Some(position) => format!("{s} · volume {}", core::decimal(position)),
        None => s,
    });
    fact(app.tr("Série", "Series"), series.unwrap_or_else(none));
    let public: Vec<String> = detail
        .external_ratings
        .iter()
        .filter_map(|r| {
            let average = r.average?;
            let scale = r.scale.unwrap_or(5.0);
            let count = r
                .count
                .map(|c| format!(" ({c} avaliações)"))
                .unwrap_or_default();
            Some(format!(
                "{}: {} de {}{count}",
                r.source,
                core::decimal(average),
                core::decimal(scale)
            ))
        })
        .collect();
    fact(
        app.tr("Nota pública", "Public rating"),
        if public.is_empty() {
            none()
        } else {
            public.join("\n")
        },
    );
    fact(app.tr("Ritmo e avisos de conteúdo", "Pace and content warnings"), app.tr("Ainda não disponível", "Not available yet").into());
    line.append(&facts);
    line
}

fn online_review_links(detail: &EditionDetail) -> Vec<(String, String)> {
    let mut links = Vec::new();
    for rating in &detail.external_ratings {
        if let Some(url) = rating.url.as_deref().filter(|u| valid_review_url(u)) {
            links.push((format!("Avaliações em {}", rating.source), url.to_string()));
        }
    }
    let id = |scheme: &str| {
        detail
            .identifiers
            .iter()
            .find(|i| i.scheme.eq_ignore_ascii_case(scheme))
            .map(|i| i.value.as_str())
    };
    if let Some(work) = id("OLWORK").filter(|s| valid_olid(s, 'W')) {
        let url = format!("https://openlibrary.org/works/{work}");
        if !links.iter().any(|(_, existing)| existing == &url) {
            links.push(("Resenhas na Open Library".into(), url));
        }
    } else if !links.iter().any(|(_, url)| url.starts_with("https://openlibrary.org/")) {
        if let Some(isbn) = id("ISBN13")
        .or_else(|| id("ISBN10"))
        .filter(|s| valid_isbn(s))
        {
            links.push((
                "Resenhas na Open Library".into(),
                format!("https://openlibrary.org/isbn/{isbn}"),
            ));
        }
    }
    if let Some(gbid) = id("GBID").filter(|s| {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    }) {
        let url = format!("https://books.google.com/books?id={gbid}");
        if !links.iter().any(|(_, existing)| existing == &url) {
            links.push(("Avaliações no Google Books".into(), url));
        }
    }
    links
}

fn valid_review_url(url: &str) -> bool {
    url.strip_prefix("https://openlibrary.org/works/")
        .is_some_and(|id| valid_olid(id, 'W'))
        || url
            .strip_prefix("https://books.google.com/books?id=")
            .is_some_and(|id| {
                !id.is_empty()
                    && id.len() <= 64
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            })
}

fn valid_olid(value: &str, suffix: char) -> bool {
    value.starts_with("OL")
        && value.ends_with(suffix)
        && value.len() > 3
        && value[2..value.len() - 1]
            .bytes()
            .all(|b| b.is_ascii_digit())
}

fn valid_isbn(value: &str) -> bool {
    (value.len() == 10 || value.len() == 13)
        && value
            .bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_digit() || (value.len() == 10 && i == 9 && b == b'X'))
}

/// LA-5: troca manual do grupo; um item do grupo Outro mostra as duas opções.
fn kind_buttons(app: &Rc<App>, id: i64, kind: core::Kind) -> gtk::Box {
    let line = hbox(8);
    for (article, text, name) in [(true, "Marcar como artigo", "mark-article"), (false, "Marcar como livro", "mark-book")] {
        let target = if article { core::Kind::Article } else { core::Kind::Book };
        if kind == target {
            continue;
        }
        let app = Rc::clone(app);
        let control = button(text, &["chip"], move || app.write(move |library| library.set_article(id, article)));
        control.set_widget_name(name);
        line.append(&control);
    }
    line
}

fn files(app: &Rc<App>, detail: &EditionDetail) -> gtk::Box {
    let column = vbox(12);
    let list = panel(app.tr("Arquivos", "Files"));
    if detail.files.is_empty() {
        list.append(&label(app.tr("Nenhum arquivo.", "No files."), &["muted"]));
    }
    for file in &detail.files {
        let row = hbox(12);
        let info = vbox(2);
        info.set_hexpand(true);
        let path = label(&file.path, &["strong"]);
        path.set_selectable(true);
        info.append(&path);
        let size = file
            .size
            .filter(|s| *s >= 0)
            .map(|s| core::file_size(s as u64));
        let mut facts: Vec<String> = file.ext.iter().map(|e| e.to_uppercase()).collect();
        facts.extend(size);
        if file.drm {
            facts.push(app.tr("com DRM", "DRM protected").into());
        }
        info.append(&label(&facts.join(" · "), &["muted", "small"]));
        row.append(&info);
        let (app, file_id) = (Rc::clone(app), file.id);
        row.append(&button(app.tr("Abrir", "Open"), &[], move || app.open_file(file_id)));
        list.append(&row);
    }
    column.append(&list);
    let ids = panel(app.tr("Identificadores", "Identifiers"));
    if detail.identifiers.is_empty() {
        ids.append(&label(app.tr("Nenhum identificador.", "No identifiers."), &["muted"]));
    }
    for identifier in &detail.identifiers {
        let line = label(&format!("{}: {}", identifier.scheme, identifier.value), &[]);
        line.set_selectable(true);
        ids.append(&line);
    }
    column.append(&ids);
    column
}
