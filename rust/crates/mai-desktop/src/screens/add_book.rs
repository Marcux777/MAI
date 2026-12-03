use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use mai_app::{lookup_books, BookDraft, CatalogField};
use mai_desktop_core::Screen;

use crate::app::App;
use crate::widgets::{button, hbox, label, vbox};

#[derive(Clone)]
struct Form {
    title: gtk::Entry,
    authors: gtk::Entry,
    isbn: gtk::Entry,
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
        }
    }

    fn draft(&self) -> Result<BookDraft, &'static str> {
        Ok(BookDraft {
            title: self.title.text().into(),
            authors: self.authors.text().split(';').map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect(),
            isbn: self.isbn.text().into(),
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

pub(crate) fn open(app: &Rc<App>) {
    let Some(library) = app.library() else { return };
    let window = gtk::Window::builder()
        .title("Adicionar livro")
        .transient_for(app.window())
        .modal(true)
        .destroy_with_parent(true)
        .default_width(560)
        .default_height(580)
        .build();
    window.set_widget_name("add-book-window");
    let content = vbox(14);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(20);
    content.set_margin_end(20);
    let grid = gtk::Grid::builder().row_spacing(8).column_spacing(12).build();
    let form = Form::build(&grid);

    if app.online() {
        add_lookup(app, &content, &form);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    } else if app.environment.online {
        content.append(&label("A busca online está desligada em Dados › Internet.", &["muted", "small"]));
    }
    content.append(&label("Dados do livro", &["h2"]));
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
    for field in [&form.title, &form.authors, &form.isbn, &form.publisher, &form.year, &form.pages, &form.language] {
        let weak_feedback = feedback.downgrade();
        field.connect_changed(move |_| {
            if let Some(feedback) = weak_feedback.upgrade() {
                feedback.set_visible(false);
            }
        });
    }
    let actions = hbox(8);
    let weak_window = window.downgrade();
    let weak_app = Rc::downgrade(app);
    actions.append(&button("Importar ebook…", &[], move || {
        if let (Some(app), Some(window)) = (weak_app.upgrade(), weak_window.upgrade()) {
            window.close();
            app.pick_files();
        }
    }));

    let save = gtk::Button::with_label("Salvar livro");
    save.add_css_class("suggested-action");
    save.set_widget_name("catalog-save");
    let (weak_app, weak_window, weak_frame) = (Rc::downgrade(app), window.downgrade(), frame.downgrade());
    let weak_feedback = feedback.downgrade();
    let title_entry = form.title.clone();
    save.connect_clicked(move |_| {
        let (Some(app), Some(window), Some(frame), Some(feedback)) =
            (weak_app.upgrade(), weak_window.upgrade(), weak_frame.upgrade(), weak_feedback.upgrade()) else { return };
        let draft = match form.draft() {
            Ok(draft) => draft,
            Err(message) => {
                feedback.set_text(message);
                feedback.set_visible(true);
                return;
            }
        };
        gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
        frame.set_sensitive(false);
        window.set_deletable(false);
        feedback.set_visible(false);
        let (library, finished_app) = (library.clone(), Rc::clone(&app));
        app.background(async move {
            let outcome = gio::spawn_blocking(move || library.register_book(draft)).await;
            let message = match outcome {
                Ok(Ok(id)) => {
                    window.set_deletable(true);
                    window.close();
                    finished_app.refresh();
                    finished_app.go(Screen::Book(id));
                    return;
                }
                Ok(Err(error)) => error.message(),
                Err(_) => "Falha interna ao cadastrar o livro.".into(),
            };
            feedback.set_text(&message);
            feedback.set_visible(true);
            frame.set_sensitive(true);
            window.set_deletable(true);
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

fn add_lookup(app: &Rc<App>, content: &gtk::Box, form: &Form) {
    content.append(&label("Buscar metadados online", &["h2"]));
    let row = hbox(8);
    let field = gtk::DropDown::from_strings(&["Título", "Autor", "ISBN"]);
    field.update_property(&[gtk::accessible::Property::Label("Buscar por")]);
    let term = gtk::Entry::builder().hexpand(true).max_length(200).build();
    term.set_placeholder_text(Some("Título, autor ou ISBN"));
    term.update_property(&[gtk::accessible::Property::Label("Termo de busca")]);
    let search = gtk::Button::with_label("Buscar");
    row.append(&field);
    row.append(&term);
    row.append(&search);
    content.append(&row);
    let destinations = label(
        "O termo digitado é enviado ao Open Library e ao Google Books. Nada do seu acervo é enviado.",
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
    let form = form.clone();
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
            _ => CatalogField::Title,
        };
        let query = term.text().to_string();
        let key = app.environment.google_key.clone();
        let (search, field, term, form) = (search.clone(), field.clone(), term.clone(), form.clone());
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
                        let (form, note) = (form.clone(), note.clone());
                        let result = button(&text, &[], move || {
                            form.fill(&item.draft);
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
