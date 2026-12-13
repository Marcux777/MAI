use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use mai_app::{lookup_books, BookDraft, CatalogField, CoverImage};
use mai_desktop_core::cover as words;
use mai_desktop_core::Screen;

use crate::app::App;
use crate::widgets::{button, hbox, label, vbox};

use super::cover;
use super::draft::{Draft, SaveWhen};

#[derive(Clone)]
struct Form {
    title: gtk::Entry,
    authors: gtk::Entry,
    isbn: gtk::Entry,
    doi: gtk::Entry,
    publisher: gtk::Entry,
    year: gtk::Entry,
    pages: gtk::Entry,
    language: gtk::Entry,
}

impl Form {
    fn build(grid: &gtk::Grid) -> Self {
        let entry = |row, name, caption, hint, length| {
            let field = gtk::Entry::builder().hexpand(true).max_length(length).build();
            field.set_widget_name(name);
            field.set_placeholder_text(hint);
            let title = gtk::Label::new(Some(caption));
            title.set_halign(gtk::Align::Start);
            title.set_mnemonic_widget(Some(&field));
            field.update_property(&[gtk::accessible::Property::Label(caption)]);
            grid.attach(&title, 0, row, 1, 1);
            grid.attach(&field, 1, row, 1, 1);
            field
        };
        Self {
            title: entry(0, "catalog-title", "Título", Some("Obrigatório"), 400),
            authors: entry(1, "catalog-authors", "Autores", Some("Separe por ponto e vírgula"), 400),
            isbn: entry(2, "catalog-isbn", "ISBN", None, 32),
            publisher: entry(3, "catalog-publisher", "Editora", None, 200),
            year: entry(4, "catalog-year", "Ano", None, 4),
            pages: entry(5, "catalog-pages", "Páginas", None, 9),
            language: entry(6, "catalog-language", "Idioma", None, 32),
            doi: entry(7, "catalog-doi", "DOI", Some("Opcional, como 10.1000/xyz123"), 200),
        }
    }

    fn fields(&self) -> [&gtk::Entry; 8] {
        [&self.title, &self.authors, &self.isbn, &self.doi, &self.publisher, &self.year, &self.pages, &self.language]
    }

    fn draft(&self) -> Result<BookDraft, &'static str> {
        Ok(BookDraft {
            title: self.title.text().into(),
            authors: self.authors.text().split(';').map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect(),
            isbn: self.isbn.text().into(),
            doi: self.doi.text().into(),
            publisher: self.publisher.text().into(),
            year: entry_number(&self.year).map_err(|_| "Informe o ano em números ou deixe em branco.")?,
            pages: entry_number(&self.pages).map_err(|_| "Informe o número de páginas ou deixe em branco.")?,
            language: self.language.text().into(),
        })
    }

    fn fill(&self, draft: &BookDraft) {
        self.title.set_text(&draft.title);
        self.authors.set_text(&draft.authors.join("; "));
        self.isbn.set_text(&draft.isbn);
        self.doi.set_text(&draft.doi);
        self.publisher.set_text(&draft.publisher);
        self.year.set_text(&draft.year.map(|n| n.to_string()).unwrap_or_default());
        self.pages.set_text(&draft.pages.map(|n| n.to_string()).unwrap_or_default());
        self.language.set_text(&draft.language);
    }
}

fn entry_number(entry: &gtk::Entry) -> Result<Option<i32>, std::num::ParseIntError> {
    let value = entry.text();
    let value = value.trim();
    if value.is_empty() { Ok(None) } else { value.parse().map(Some) }
}

/// Capa opcional do livro novo. A imagem escolhida já foi conferida pelos bytes e só vai ao disco depois do
/// cadastro; o endereço do resultado de busca clicado só é baixado se a pessoa pedir.
#[derive(Clone)]
struct CoverRow {
    image: Rc<RefCell<Option<CoverImage>>>,
    offered: Rc<RefCell<Option<String>>>,
    from_result: gtk::Button,
}

impl CoverRow {
    fn build(app: &Rc<App>, grid: &gtk::Grid, window: &gtk::Window) -> Self {
        let texts = words::texts(app.language());
        let image = Rc::new(RefCell::new(None::<CoverImage>));
        let state = label(texts.add_none, &["muted"]);
        state.set_wrap(false);
        state.set_hexpand(true);
        state.set_halign(gtk::Align::Start);
        let clear = gtk::Button::with_label(texts.add_clear);
        clear.set_widget_name("catalog-cover-clear");
        clear.set_visible(false);
        let from_result = gtk::Button::with_label(texts.add_from_result);
        from_result.set_visible(false);
        let choose = gtk::Button::with_label(texts.from_file);
        choose.set_widget_name("catalog-cover-choose");

        let set: Rc<dyn Fn(Option<CoverImage>)> = {
            let (image, state, clear) = (Rc::clone(&image), state.downgrade(), clear.downgrade());
            let (none, chosen) = (texts.add_none, texts.add_chosen);
            let parent = window.downgrade();
            Rc::new(move |next| {
                // Uma prévia de arquivo ou download pode terminar depois do pedido de saída.
                if !parent.upgrade().is_some_and(|w| w.is_visible() && w.is_sensitive()) {
                    return;
                }
                let has = next.is_some();
                *image.borrow_mut() = next;
                if let Some(state) = state.upgrade() {
                    state.set_text(if has { chosen } else { none });
                }
                if let Some(clear) = clear.upgrade() {
                    clear.set_visible(has);
                }
            })
        };
        let (weak_app, put) = (Rc::downgrade(app), Rc::clone(&set));
        choose.connect_clicked(move |_| {
            if let Some(app) = weak_app.upgrade() {
                let put = Rc::clone(&put);
                cover::pick_file(&app, move |picked| put(Some(picked)));
            }
        });
        let put = Rc::clone(&set);
        clear.connect_clicked(move |_| put(None));
        let offered = Rc::new(RefCell::new(None::<String>));
        let (weak_app, url, put) = (Rc::downgrade(app), Rc::clone(&offered), Rc::clone(&set));
        from_result.connect_clicked(move |_| {
            let (Some(app), Some(url)) = (weak_app.upgrade(), url.borrow().clone()) else { return };
            let (put, failed_app) = (Rc::clone(&put), Rc::clone(&app));
            cover::download(&app, url, move |message| failed_app.fail(message), move |picked| put(Some(picked)));
        });

        let row = crate::widgets::flow(4);
        for widget in [state.upcast_ref::<gtk::Widget>(), choose.upcast_ref(), from_result.upcast_ref(), clear.upcast_ref()] {
            row.append(widget);
        }
        let caption = gtk::Label::new(Some(texts.add_label));
        caption.set_halign(gtk::Align::Start);
        grid.attach(&caption, 0, 8, 1, 1);
        grid.attach(&row, 1, 8, 1, 1);
        Self { image, offered, from_result }
    }

    /// O resultado clicado pode trazer uma capa; só então o botão de usá-la aparece.
    fn offer(&self, url: Option<String>) {
        self.from_result.set_visible(url.is_some());
        *self.offered.borrow_mut() = url;
    }
}

pub(crate) fn open(app: &Rc<App>) {
    let Some(library) = app.library() else { return };
    let window = gtk::Window::builder()
        .title("Adicionar livro")
        .transient_for(app.window())
        .modal(true)
        .destroy_with_parent(true)
        .default_width(560)
        .default_height(645)
        .build();
    window.set_widget_name("add-book-window");
    window.add_css_class("mai");
    let content = vbox(14);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(20);
    content.set_margin_end(20);
    let grid = gtk::Grid::builder().row_spacing(8).column_spacing(12).build();
    let form = Form::build(&grid);
    let cover_row = CoverRow::build(app, &grid, &window);

    if app.allows(mai_app::LookupKind::Books) {
        add_lookup(app, &content, &form, &cover_row);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&label("Dados do livro", &["h2"]));
    } else if app.environment.online {
        content.append(&label("A busca online está desligada em Configurações › Internet.", &["muted", "small"]));
    }
    content.append(&grid);

    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&content)
        .build();
    let frame = vbox(0);
    frame.append(&scroll);
    let footer = vbox(8);
    footer.set_margin_top(8);
    footer.set_margin_bottom(14);
    footer.set_margin_start(20);
    footer.set_margin_end(20);

    let feedback = label("", &["error"]);
    feedback.set_widget_name("catalog-feedback");
    feedback.set_visible(false);
    footer.append(&feedback);
    for field in form.fields() {
        let weak_feedback = feedback.downgrade();
        field.connect_changed(move |_| {
            if let Some(feedback) = weak_feedback.upgrade() {
                feedback.set_visible(false);
            }
        });
    }
    let actions = hbox(8);
    let weak_window = window.downgrade();
    let cancel = button("Cancelar", &[], move || {
        if let Some(window) = weak_window.upgrade() {
            window.close();
        }
    });
    cancel.set_widget_name("catalog-cancel");
    actions.append(&cancel);

    let save = gtk::Button::with_label("Salvar livro");
    save.add_css_class("primary");
    save.set_widget_name("catalog-save");
    let weak_app = Rc::downgrade(app);
    let weak_feedback = feedback.downgrade();
    let title_entry = form.title.clone();
    let chosen_cover = Rc::clone(&cover_row.image);
    let guard = Draft::new(&window, &save, SaveWhen::Title(title_entry.clone()), {
        let (form, cover) = (form.clone(), chosen_cover.clone());
        move || cover.borrow().is_some() || form.fields().iter().any(|entry| !entry.text().is_empty())
    });
    title_entry.connect_changed(guard.listener());
    save.connect_clicked(move |_| {
        let (Some(app), Some(feedback)) = (weak_app.upgrade(), weak_feedback.upgrade()) else { return };
        if !guard.begin() {
            return;
        }
        if !app.library().is_some_and(|current| Arc::ptr_eq(&current, &library)) {
            guard.finish(false);
            feedback.set_text("O acervo mudou. Copie suas alterações antes de fechar.");
            feedback.set_visible(true);
            return;
        }
        let draft = match form.draft() {
            Ok(draft) => draft,
            Err(message) => {
                guard.finish(false);
                feedback.set_text(message);
                feedback.set_visible(true);
                return;
            }
        };
        feedback.set_visible(false);
        let (library, finished_app) = (library.clone(), Rc::clone(&app));
        let (source, guard) = (library.clone(), guard.clone());
        let cover_image = chosen_cover.borrow().clone();
        app.background(async move {
            // O livro é cadastrado primeiro; a capa é gravada depois e, se falhar, o livro continua cadastrado.
            let outcome = gio::spawn_blocking(move || {
                let id = library.register_book(draft)?;
                let cover_failed = cover_image.is_some_and(|image| library.set_cover(id, &image).is_err());
                Ok::<_, mai_app::AppError>((id, cover_failed))
            })
            .await;
            let message = match outcome {
                Ok(Ok((id, cover_failed))) => {
                    guard.finish(true);
                    if !finished_app.library().is_some_and(|current| Arc::ptr_eq(&current, &source)) {
                        return;
                    }
                    finished_app.refresh();
                    finished_app.go(Screen::Book(id));
                    if cover_failed {
                        finished_app.fail(words::texts(finished_app.language()).add_saved_failed.into());
                    }
                    return;
                }
                Ok(Err(error)) => error.message(),
                Err(_) => "Falha interna ao cadastrar o livro.".into(),
            };
            guard.finish(false);
            feedback.set_text(&message);
            feedback.set_visible(true);
        });
    });
    actions.append(&save);
    actions.set_halign(gtk::Align::End);
    footer.append(&actions);
    frame.append(&footer);
    window.set_child(Some(&frame));
    window.present();
    title_entry.grab_focus();
}

fn add_lookup(app: &Rc<App>, content: &gtk::Box, form: &Form, cover_row: &CoverRow) {
    content.append(&label("Buscar metadados online", &["h2"]));
    let row = hbox(8);
    let field = gtk::DropDown::from_strings(&["Título", "Autor", "ISBN", "DOI"]);
    field.update_property(&[gtk::accessible::Property::Label("Buscar por")]);
    let term = gtk::Entry::builder().hexpand(true).max_length(200).build();
    term.set_placeholder_text(Some("Título, autor, ISBN ou DOI"));
    term.update_property(&[gtk::accessible::Property::Label("Termo de busca")]);
    let search = gtk::Button::with_label("Buscar");
    row.append(&field);
    row.append(&term);
    row.append(&search);
    content.append(&row);
    let destinations = label(
        "O termo digitado é enviado ao Open Library e ao Google Books; um DOI vai só ao Crossref e, se preciso, ao \
         DataCite. Nada do seu acervo é enviado.",
        &["muted", "small"],
    );
    destinations.set_widget_name("lookup-destinations");
    content.append(&destinations);

    let note = label("", &["muted"]);
    note.set_visible(false);
    content.append(&note);
    let results = vbox(4);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(185)
        .propagate_natural_height(true)
        .child(&results)
        .visible(false)
        .build();
    content.append(&scroll);

    let weak_search = search.downgrade();
    term.connect_activate(move |_| {
        if let Some(button) = weak_search.upgrade().filter(|button| button.is_sensitive()) {
            button.emit_clicked();
        }
    });
    let (weak_results, weak_scroll, weak_note) = (results.downgrade(), scroll.downgrade(), note.downgrade());
    let weak_app = Rc::downgrade(app);
    let (form, cover_row) = (form.clone(), cover_row.clone());
    search.connect_clicked(move |search| {
        let (Some(app), Some(results), Some(scroll), Some(note)) =
            (weak_app.upgrade(), weak_results.upgrade(), weak_scroll.upgrade(), weak_note.upgrade()) else { return };
        while let Some(child) = results.first_child() {
            results.remove(&child);
        }
        scroll.set_visible(false);
        note.set_text("Buscando metadados…");
        note.set_visible(true);
        search.set_sensitive(false);
        field.set_sensitive(false);
        term.set_sensitive(false);
        let selected = match field.selected() {
            1 => CatalogField::Author,
            2 => CatalogField::Isbn,
            3 => CatalogField::Doi,
            _ => CatalogField::Title,
        };
        let query = term.text().to_string();
        let covers_enabled = app.allows(mai_app::LookupKind::Covers);
        let key = app.environment.google_key.clone();
        let (search, field, term, form, cover_row) =
            (search.clone(), field.clone(), term.clone(), form.clone(), cover_row.clone());
        app.background(async move {
            let found = gio::spawn_blocking(move || lookup_books(selected, &query, key)).await;
            search.set_sensitive(true);
            field.set_sensitive(true);
            term.set_sensitive(true);
            match found {
                Ok(Ok(found)) => {
                    let message = match (found.books.is_empty(), found.partial) {
                        (true, false) => "Nenhum resultado. Você pode preencher o formulário manualmente.",
                        (true, true) => "Nenhum resultado. Um dos catálogos está indisponível.",
                        (false, false) => "Escolha um resultado e confira os dados antes de salvar.",
                        (false, true) => "Resultados parciais. Escolha um resultado e confira os dados.",
                    };
                    note.set_text(message);
                    scroll.set_visible(!found.books.is_empty());
                    for item in found.books {
                        let author = item.draft.authors.join(", ");
                        let year = item.draft.year.map(|year| format!(" · {year}")).unwrap_or_default();
                        let text = if author.is_empty() {
                            format!("{} · {}{}", item.draft.title, item.source, year)
                        } else {
                            format!("{} — {} · {}{}", item.draft.title, author, item.source, year)
                        };
                        let (form, note, cover_row) = (form.clone(), note.clone(), cover_row.clone());
                        let result = button(&text, &[], move || {
                            form.fill(&item.draft);
                            if covers_enabled { cover_row.offer(item.cover_url.clone()); }
                            note.set_text("Dados preenchidos. Confira a edição antes de salvar.");
                        });
                        if let Some(child) = result.child().and_downcast::<gtk::Label>() {
                            child.set_ellipsize(gtk::pango::EllipsizeMode::End);
                            child.set_max_width_chars(55);
                        }
                        result.set_tooltip_text(Some(&text));
                        results.append(&result);
                    }
                }
                Ok(Err(error)) => note.set_text(&error.message()),
                Err(_) => note.set_text("Falha ao consultar os catálogos."),
            }
        });
    });
}
