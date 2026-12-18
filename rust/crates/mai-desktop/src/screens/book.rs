use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;
use mai_core::domain::{EditionDetail, FileRow};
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

fn readable(file: &FileRow) -> bool {
    !file.drm && file.ext.as_deref().is_some_and(|ext| {
        matches!(ext.to_ascii_lowercase().as_str(), "txt" | "html" | "htm" | "epub" | "pdf")
    })
}

pub(crate) fn build(app: &Rc<App>, snapshot: &Rc<Snapshot>, id: i64) -> gtk::Widget {
    let column = vbox(14);
    let back = {
        let app = Rc::clone(app);
        button(app.tr("← Biblioteca", "← Library"), &["link"], move || app.go(Screen::Library))
    };
    back.set_halign(gtk::Align::Start);
    let navigation = hbox(12);
    back.set_hexpand(true);
    navigation.append(&back);
    let next=app.clone();
    let discard=button("Mover para a lixeira…", &["chip"], move || super::trash::discard(&next,id));
    discard.set_widget_name("trash-discard");
    navigation.append(&discard);
    column.append(&navigation);
    let (detail, tab, similar) = {
        let state = app.state.borrow();
        (
            state.detail.clone().filter(|d| d.edition.edition_id == id),
            state.book_tab.clone(),
            state.similar.clone(),
        )
    };
    let (Some(card), Some(book)) = (detail, core::find(snapshot, id)) else {
        column.append(&label(app.tr("Lendo a ficha…", "Loading book…"), &["muted"]));
        return super::scrolled(&column);
    };

    let detail = &card.edition;
    // Topo da ficha: capa sobre a tábua, dados, ações e as abas, com a faixa amarela embaixo.
    let top = classed(vbox(0), &["book-hero"]);
    let hero = hbox(24);
    let standing = vbox(0);
    standing.set_valign(gtk::Align::Start);
    let cover = widgets::cover(app, book, false);
    cover.set_margin_start(10);
    standing.append(&cover);
    standing.append(&classed(hbox(0), &["plank", "thin"]));
    hero.append(&standing);
    let words = vbox(10);
    words.set_valign(gtk::Align::Center);
    words.set_hexpand(true);
    let current = app.reading_status(book);
    words.append(&label(
        &mai_core::csl::type_label(&detail.csl.item_type).to_uppercase(),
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
    let next = Rc::clone(app);
    let shortcut = if let Some(file) = detail.files.iter().find(|file| readable(file)) {
        let file_id = file.id;
        let read = button(app.tr("Ler na MAI", "Read in MAI"), &["primary"], move || {
            super::reader::open(&next, id, file_id, None)
        });
        read.set_tooltip_text(Some(&file.path));
        read.set_widget_name("reader-primary");
        read
    } else if let Some(file) = detail.files.first() {
        let file_id = file.id;
        button(app.tr("Abrir no sistema", "Open in system app"), &["primary"], move || next.open_file(file_id))
    } else {
        button(app.tr("Anexar PDF…", "Attach PDF…"), &[], move || choose_pdf(&next, id, false, None))
    };
    actions.append(&shortcut);
    actions.append(&super::cover::menu(app, detail, book.cover_path.is_some()));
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
    status.set_tooltip_text(Some(a11y));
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
    actions.append(&widgets::tag("Leitura", &["muted", "small"]));
    actions.append(&status);
    words.append(&actions);
    hero.append(&words);
    top.append(&hero);

    let pages = gtk::Stack::new();
    pages.set_widget_name("book-tabs");
    let summary = vbox(12);
    let shelves = {
        let app = Rc::clone(app);
        button(app.tr("Escolher estantes…", "Choose shelves…"), &["chip"], move || {
            super::collections::for_book(&app, id)
        })
    };
    shelves.set_widget_name("book-shelves");
    shelves.set_halign(gtk::Align::Start);
    if current != ReadingStatus::WantToRead {
        summary.append(&shelves);
    }
    if matches!(current, ReadingStatus::Paused | ReadingStatus::Abandoned) {
        summary.append(&super::reading_sessions::build(app, id, false));
    }
    summary.append(&overview(app, &card));
    pages.add_titled(&summary, Some("geral"), app.tr("Visão geral", "Overview"));
    if current == ReadingStatus::WantToRead {
        let plan = panel(match app.language() {
            UiLanguage::Pt => "Estantes de leitura",
            UiLanguage::En => "Reading shelves",
        });
        plan.set_widget_name("book-reading-plan");
        let names: Vec<_> = snapshot.collections.iter()
            .filter(|shelf| shelf.books.contains(&id))
            .map(|shelf| shelf.name.as_str())
            .collect();
        let actions = hbox(12);
        actions.append(&shelves);
        if names.is_empty() {
            actions.append(&label("Escolha onde guardar este item para ler depois.", &["muted"]));
        } else {
            let next = app.clone();
            actions.append(&button("Ver progresso por estante", &["link"], move || {
                next.go(Screen::Challenges);
            }));
        }
        plan.append(&actions);
        if !names.is_empty() {
            plan.append(&label(&names.join(" · "), &["muted"]));
        }
        pages.add_titled(&plan, Some("planejamento"), match app.language() { UiLanguage::Pt => "Planejamento", UiLanguage::En => "Planning" });
    }
    if current == ReadingStatus::Reading {
        let reading = vbox(12);
        reading.append(&super::reading_dates::build(app, id, super::reading_dates::DateKind::Start));
        reading.append(&super::progress::build(app, id, detail.pages));
        reading.append(&super::reading_sessions::build(app, id, true));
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
            UiLanguage::Pt => &["Resenha por leitura", "Humor"],
            UiLanguage::En => &["Review per reading", "Mood"],
        }));
        pages.add_titled(&finished, Some("conclusao"), match app.language() { UiLanguage::Pt => "Leitura concluída", UiLanguage::En => "Finished reading" });
    }
    pages.set_widget_name("book-tabs");
    pages.add_titled(&files(app, detail), Some("arquivo"), app.tr("Arquivo e metadados", "File and metadata"));
    pages.set_vhomogeneous(false);
    let selected = if matches!(tab.as_str(), "sessoes" | "planejamento" | "conclusao") && tab != status_tab(current) {
        let target = status_tab(current);
        app.state.borrow_mut().book_tab = target.into();
        target
    } else { &tab };
    pages.set_visible_child_name(selected);
    // A aba de arquivos já oferece a ação no anexo certo.
    shortcut.set_visible(selected != "arquivo");
    let weak = Rc::downgrade(app);
    pages.connect_visible_child_name_notify(move |stack| {
        if let (Some(app), Some(name)) = (weak.upgrade(), stack.visible_child_name()) {
            shortcut.set_visible(name.as_str() != "arquivo");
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

    let known_author = detail.authors.iter().any(|author| {
        !author.trim().is_empty() && !author.trim().eq_ignore_ascii_case(mai_core::matching::UNKNOWN_AUTHOR)
    });
    let same: Vec<i64> = snapshot
        .books
        .iter()
        .filter(|b| known_author && b.id != id && b.authors == book.authors)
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

fn overview(app: &Rc<App>, card: &mai_app::bibliography::Overview) -> gtk::Box {
    let detail = &card.edition;
    let line = hbox(20);
    let left = vbox(10);
    left.set_hexpand(true);
    let missing = vbox(6);
    let synopsis = detail.description.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let summary = card.abstract_text.as_deref();
    if synopsis.is_none() && summary.is_none() {
        left.append(&label(app.tr("Notas e referências", "Notes and references"), &["h2"]));
        missing.append(&label(app.tr("Resumo ou sinopse", "Abstract or synopsis"), &["muted"]));
    }
    let edition = detail.edition_id;
    let tools = widgets::flow(6);
    let next = app.clone();
    let notes = button(app.tr("Notas privadas…", "Private notes…"), &["chip"], move || super::notes::open(&next, edition));
    notes.set_widget_name("private-notes");
    tools.append(&notes);
    let next = app.clone();
    tools.append(&button(app.tr("Fichamento…", "Reading notes…"), &["chip"], move || super::evidence::matrix(&next, vec![edition], String::new(), 0)));
    let next = app.clone();
    tools.append(&button(app.tr("Referências e relações…", "References and relations…"), &["chip"], move || super::graph::open(&next, edition, 0)));
    left.append(&tools);
    for (title, name, text) in [
        (app.tr("Resumo", "Abstract"), "book-abstract", summary),
        (app.tr("Sinopse", "Synopsis"), "book-synopsis", synopsis.filter(|s| Some(*s) != summary)),
    ] {
        if let Some(text) = text {
            left.append(&label(title, &["h2"]));
            let value = label(text, &[]);
            value.set_selectable(true);
            value.set_widget_name(name);
            left.append(&value);
        }
    }
    if let Some(keywords) = &card.keywords {
        let value = label(&format!("Palavras-chave · {keywords}"), &["muted"]);
        value.set_widget_name("book-keywords");
        value.set_selectable(true);
        left.append(&value);
    }
    let links = online_review_links(detail);
    if links.is_empty() {
        let unavailable = label(app.tr("Fonte de resenhas online", "Online review source"), &["muted"]);
        unavailable.set_widget_name("book-online-reviews");
        missing.append(&unavailable);
    } else {
        let reviews = panel(app.tr("Resenhas online", "Online reviews"));
        reviews.set_widget_name("book-online-reviews");
        reviews.append(&label(app.tr("Os links abrem o catálogo no navegador.", "Links open the catalog in your browser."), &["muted"]));
        for (name, url) in links {
            let app = Rc::clone(app);
            reviews.append(&button(&name, &["link"], move || app.launch_uri(&url)));
        }
        left.append(&reviews);
    }
    line.append(&left);
    let facts = panel("");
    facts.set_size_request(320, -1);
    facts.set_valign(gtk::Align::Start);
    let fact = |name: &str, value: String| {
        facts.append(&label(name, &["muted", "small"]));
        facts.append(&label(&value, &["strong"]));
    };
    let optional = |name: &str, value: Option<String>| {
        if let Some(value) = value.filter(|s| !s.trim().is_empty()) {
            fact(name, value);
        } else {
            missing.append(&label(name, &["muted"]));
        }
    };
    optional(app.tr("Quantidade de páginas", "Page count"), detail.pages.filter(|p| *p > 0).map(|p| p.to_string()));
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
    optional(app.tr("Gêneros, assuntos e etiquetas", "Genres, subjects and tags"), Some(detail.tags.join(" · ")));
    let series = detail.series.clone().map(|s| match detail.series_position {
        Some(position) => format!("{s} · volume {}", core::decimal(position)),
        None => s,
    });
    optional(app.tr("Série", "Series"), series);
    let public: Vec<_> = detail.external_ratings.iter().filter_map(|source| {
        let mut values = Vec::new();
        if let Some(average) = source.average {
            values.push(format!("{} de {}", core::decimal(average), core::decimal(source.scale.unwrap_or(5.0))));
        }
        if let Some(n) = source.count {
            values.push(format!("{n} {}", if n == 1 { "avaliação" } else { "avaliações" }));
        }
        (!values.is_empty()).then(|| format!("{} · {}", source.source, values.join(" · ")))
    }).collect();
    optional(app.tr("Avaliações públicas", "Public ratings"), Some(public.join("\n")));
    if missing.first_child().is_some() {
        let expander = gtk::Expander::new(Some(app.tr("Dados não informados", "Missing data")));
        expander.set_widget_name("book-missing");
        expander.set_child(Some(&missing));
        facts.append(&expander);
    }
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

fn choose_pdf(app: &Rc<App>, edition: i64, link: bool, old: Option<mai_core::domain::FileRow>) {
    choose_attachment(app, edition, link.then_some("pdf"), old);
}

fn choose_attachment(app: &Rc<App>, edition: i64, original: Option<&'static str>, old: Option<FileRow>) {
    use gtk::gio;
    let Some(library) = app.library() else { return };
    let epub = original == Some("epub");
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(if epub { "Livros EPUB" } else { "Documentos PDF" }));
    if epub {
        filter.add_mime_type("application/epub+zip");
        filter.add_suffix("epub");
    } else {
        filter.add_mime_type("application/pdf");
    }
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let title = if epub { "Vincular EPUB na pasta de origem" } else if original.is_some() { "Vincular PDF na pasta de origem" } else if old.is_some() { "Substituir PDF na ficha" } else { "Anexar cópia de PDF" };
    let dialog = gtk::FileDialog::builder().title(title).filters(&filters).modal(true).build();
    let app = Rc::clone(app);
    let window = app.window().clone();
    dialog.open(Some(&window), gio::Cancellable::NONE, move |chosen| {
        let Ok(chosen) = chosen else { return };
        let Some(path) = chosen.path() else { return app.fail("Selecione um arquivo local.".into()) };
        if !app.library().is_some_and(|current| std::sync::Arc::ptr_eq(&current, &library)) {
            return;
        }
        if let Some(ext) = original {
            if !path.extension().is_some_and(|value| value.eq_ignore_ascii_case(ext)) {
                return app.fail("Escolha um arquivo do formato indicado.".into());
            }
        }
        app.write(move |library| match if original.is_some() {
            library.link_ebook(edition, &path)
        } else {
            library.attach_local_pdf(edition, &path, old.as_ref())
        }? {
            mai_app::AttachOutcome::Attached => Ok(()),
            mai_app::AttachOutcome::SameFile(Some(_)) => Err(mai_app::AppError::BookInput("Este arquivo já está no acervo.")),
            mai_app::AttachOutcome::SameFile(None) => Err(mai_app::AppError::BookInput(
                "Este arquivo foi desvinculado. Selecione o mesmo arquivo de antes. Use “Anexar PDF” para a cópia do acervo ou “Vincular PDF” ou “Vincular EPUB” para o original.",
            )),
        });
    });
}

fn confirm_unlink(app: &Rc<App>, edition: i64, file: mai_core::domain::FileRow) {
    let Some(library) = app.library() else { return };
    let action = if file.ext.as_deref() == Some("epub") { "Vincular EPUB" }
        else if file.origin.as_deref() == Some("linked") { "Vincular PDF" } else { "Anexar PDF" };
    let dialog = gtk::AlertDialog::builder()
        .message("Desvincular este arquivo da ficha?")
        .detail(format!("O arquivo ficará no disco. Para usá-lo de novo, clique em “{action}” e selecione este arquivo.\n\n{}", file.path))
        .modal(true).buttons(["Cancelar", "Desvincular"]).cancel_button(0).default_button(0).build();
    let next = Rc::clone(app);
    app.background(async move {
        if matches!(dialog.choose_future(Some(next.window())).await, Ok(1))
            && next.library().is_some_and(|current| std::sync::Arc::ptr_eq(&current, &library))
        {
            next.write(move |library| library.unlink_file(edition, &file));
        }
    });
}

fn file_controls(app: &Rc<App>, edition: i64, file: &FileRow, pdf: bool) -> gtk::Box {
    let controls = hbox(8);
    let file_id = file.id;
    let internal = readable(file);
    if internal {
        let session = app.session();
        let read = button("Ler na MAI", &[], move || {
            if let Some(app) = session.upgrade() {
                super::reader::open(&app, edition, file_id, None);
            }
        });
        read.set_widget_name("reader-open");
        controls.append(&read);
    }
    let session = app.session();
    let open = move || {
        if let Some(app) = session.upgrade() {
            app.open_file(file_id);
        }
    };
    if !pdf && file.origin.as_deref() != Some("linked") {
        controls.append(&button("Abrir no sistema", &[], open));
        return controls;
    }
    let popover = gtk::Popover::new();
    let actions = vbox(4);
    if internal {
        actions.append(&widgets::menu_entry(&popover, "file-open", "Abrir no sistema", open));
    } else {
        controls.append(&button("Abrir no sistema", &[], open));
    }
    if pdf {
        let (session, old) = (app.session(), file.clone());
        actions.append(&widgets::menu_entry(&popover, "file-replace", "Substituir PDF…", move || {
            if let Some(app) = session.upgrade() {
                choose_pdf(&app, edition, false, Some(old.clone()));
            }
        }));
    }
    let (session, old) = (app.session(), file.clone());
    actions.append(&widgets::menu_entry(&popover, "file-unlink", "Desvincular…", move || {
        if let Some(app) = session.upgrade() {
            confirm_unlink(&app, edition, old.clone());
        }
    }));
    popover.set_child(Some(&actions));
    let menu = gtk::MenuButton::builder().label("Ações").popover(&popover).valign(gtk::Align::Center).build();
    menu.set_widget_name("file-actions");
    menu.update_property(&[gtk::accessible::Property::Label(&format!("Ações do arquivo {}", file.path))]);
    controls.append(&menu);
    controls
}

fn files(app: &Rc<App>, detail: &EditionDetail) -> gtk::Box {
    let column = vbox(12);
    let list = panel(app.tr("Arquivos", "Files"));
    let edition = detail.edition_id;
    let pdf_ids = mai_app::pdf_ids(&detail.files);
    let next = Rc::clone(app);
    let add = button(app.tr("Anexar PDF…", "Attach PDF…"), &["primary"], move || choose_pdf(&next, edition, false, None));
    add.set_halign(gtk::Align::Start);
    add.set_widget_name("attach-pdf");
    let actions = hbox(8);
    actions.append(&add);
    let handle = Rc::clone(app);
    let caption = match app.language() {
        mai_core::reading::UiLanguage::Pt => "Vincular EPUB…",
        mai_core::reading::UiLanguage::En => "Link EPUB…",
    };
    let link = button(caption, &[], move || choose_attachment(&handle, edition, Some("epub"), None));
    link.set_widget_name("link-epub");
    actions.append(&link);
    let next = Rc::clone(app);
    actions.append(&button(app.tr("Vincular PDF…", "Link PDF…"), &[], move || choose_pdf(&next, edition, true, None)));
    list.append(&actions);
    list.append(&label("Anexar cria uma cópia. Vincular usa o original de uma pasta de origem autorizada. Substituir ou desvincular mantém o arquivo anterior em disco.", &["muted"]));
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
        match file.origin.as_deref() {
            Some("linked") => facts.push("Original vinculado".into()),
            Some("copy") => facts.push("Cópia local".into()),
            Some("inbox") => facts.push("Entrada do agente".into()),
            Some("download") => facts.push(file.download_host.clone().unwrap_or_else(|| "Download".into())),
            _ => {}
        }
        if file.drm {
            facts.push(app.tr("com DRM", "DRM protected").into());
        }
        info.append(&label(&facts.join(" · "), &["muted", "small"]));
        row.append(&info);
        info.append(&file_controls(app, edition, file, pdf_ids.contains(&file.id)));
        list.append(&row);
    }
    column.append(&list);
    let ids = panel(app.tr("Identificadores", "Identifiers"));
    let next = Rc::clone(app);
    let edit = button(app.tr("Editar referência…", "Edit reference…"), &[], move || super::bibliography::open(&next, edition));
    edit.set_widget_name("edit-reference");
    edit.set_halign(gtk::Align::Start);
    let controls = hbox(8);
    controls.append(&edit);
    let handle = app.clone();
    let merge = button(mai_desktop_core::review::texts(app.language()).merge_with, &[], move || {
        super::merge::open(&handle, edition, Rc::new(|| {}));
    });
    merge.set_widget_name("book-merge");
    controls.append(&merge);
    ids.append(&controls);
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
