use std::collections::HashMap;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use mai_core::reading::ReadingStatus;
use mai_desktop_core::{self as core, Book, Filter, Shelf, Snapshot};

use crate::app::App;
use crate::widgets::{self, button, classed, hbox, label, page_title, vbox};
use core::BookOrder;

const TAG_CHIPS: usize = 12;

fn chip(app: &Rc<App>, text: String, filter: Filter, current: &Filter) -> gtk::Button {
    let (app, wanted) = (Rc::clone(app), filter.clone());
    let chip = button(&text, &["chip"], move || {
        app.state.borrow_mut().filter = wanted.clone();
        app.render();
    });
    if filter == *current {
        chip.add_css_class("active");
    }
    chip
}

/// Estante completa: grade virtualizada (só desenha o que aparece). Com `count`, cada item ganha a caixa da
/// seleção (DB-7); marcar não redesenha a página, só o contador.
fn grid(app: &Rc<App>, books: Vec<&Book>, count: Option<gtk::Label>) -> gtk::Widget {
    let count = count.map(|label| label.downgrade());
    let ids: Vec<String> = books.iter().map(|b| b.id.to_string()).collect();
    let by_id: Rc<HashMap<String, Book>> =
        Rc::new(books.into_iter().map(|b| (b.id.to_string(), b.clone())).collect());
    let strings: Vec<&str> = ids.iter().map(String::as_str).collect();
    let model = gtk::NoSelection::new(Some(gtk::StringList::new(&strings)));
    let factory = gtk::SignalListItemFactory::new();
    let weak = Rc::downgrade(app);
    factory.connect_bind(move |_, item| {
        let (Some(app), Some(item)) = (weak.upgrade(), item.downcast_ref::<gtk::ListItem>()) else {
            return;
        };
        let Some(key) = item.item().and_downcast::<gtk::StringObject>() else { return };
        let Some(book) = by_id.get(key.string().as_str()) else { return };
        let cell = vbox(6);
        cell.set_halign(gtk::Align::Center);
        let mark = count.as_ref().map(|_| gtk::CheckButton::with_label("Marcar"));
        let card = match &mark {
            // No modo "Selecionar" o clique no cartão marca ou desmarca, sem abrir a ficha (DB-7).
            Some(mark) => {
                let mark = mark.downgrade();
                let card = widgets::card_with(&app, book, move || {
                    if let Some(mark) = mark.upgrade() {
                        mark.set_active(!mark.is_active());
                    }
                });
                card.set_tooltip_text(Some(&format!("{}\nClique: marcar ou desmarcar", book.title)));
                card.update_property(&[gtk::accessible::Property::Description("Marca ou desmarca o item para exportar.")]);
                card
            }
            None => widgets::card(&app, book),
        };
        cell.append(&card);
        let text = core::caption_with_fallback(book, app.status_label(book));
        let caption = label(&text, &["muted", "small", "strong"]);
        caption.set_max_width_chars(1);
        cell.append(&caption);
        if let (Some(count), Some(mark)) = (&count, mark) {
            mark.set_halign(gtk::Align::Center);
            mark.add_css_class("select-mark");
            mark.update_property(&[gtk::accessible::Property::Label(&format!("Marcar {}", book.title))]);
            mark.set_active(app.state.borrow().selection.contains(book.id));
            let (weak, count, id) = (Rc::downgrade(&app), count.clone(), book.id);
            mark.connect_toggled(move |mark| {
                let Some(app) = weak.upgrade() else { return };
                let summary = {
                    let mut state = app.state.borrow_mut();
                    state.selection.set(id, mark.is_active());
                    state.selection.summary()
                };
                if let Some(count) = count.upgrade() {
                    count.set_text(&summary);
                }
            });
            cell.append(&mark);
        }
        item.set_child(Some(&cell));
    });
    let view = gtk::GridView::new(Some(model), Some(factory));
    view.set_max_columns(12);
    view.set_min_columns(2);
    view.set_widget_name("full-shelf");
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&view)
        .build();
    scroller.set_margin_start(26);
    scroller.set_margin_end(26);
    scroller.upcast()
}

pub(crate) fn build(app: &Rc<App>, snapshot: &Rc<Snapshot>) -> gtk::Widget {
    let (filter, full, found, search, statuses, kinds) = {
        let state = app.state.borrow();
        (
            state.filter.clone(),
            state.full_shelf,
            state.found.clone(),
            state.search.clone(),
            Rc::clone(&state.reading_statuses),
            Rc::clone(&state.item_kinds),
        )
    };
    let header = vbox(14);
    let top = hbox(10);
    let with_file = snapshot.books.iter().filter(|b| b.has_file).count();
    top.append(&page_title(
        "Sua biblioteca",
        &format!(
            "{} · {with_file} com arquivo",
            core::plural(snapshot.books.len(), "item", "itens")
        ),
    ));
    for (text, wanted) in [("Prateleiras", false), ("Estante completa", true)] {
        let app = Rc::clone(app);
        let toggle = button(text, &["chip"], move || {
            app.state.borrow_mut().full_shelf = wanted;
            app.render();
        });
        if full == wanted {
            toggle.add_css_class("active");
        }
        toggle.set_widget_name(if wanted { "view-grid" } else { "view-shelves" });
        top.append(&toggle);
    }
    let add = {
        let app = Rc::clone(app);
        button("+ Adicionar livro", &["yellow"], move || super::add_book::open(&app))
    };
    add.set_widget_name("add-book");
    top.append(&add);
    let add_article = {
        let app = Rc::clone(app);
        button("+ Artigo por DOI", &["chip"], move || super::add_article::open(&app))
    };
    add_article.set_widget_name("add-article");
    add_article.set_tooltip_text(Some("Adicionar um artigo pelo DOI ou pelo identificador do arXiv"));
    top.append(&add_article);
    let selecting = app.state.borrow().selection.is_active();
    let select = {
        let app = Rc::clone(app);
        button(if selecting { "Concluir seleção" } else { "Selecionar" }, &["chip"], move || {
            {
                let mut state = app.state.borrow_mut();
                if state.selection.is_active() {
                    state.selection.stop();
                } else {
                    state.selection.start();
                }
            }
            app.render();
        })
    };
    select.set_widget_name("select-mode");
    select.set_tooltip_text(Some("Marcar itens para exportar referências"));
    if selecting {
        select.add_css_class("active");
    }
    top.append(&select);
    header.append(&top);

    let order_controls = hbox(10);
    let order = app.state.borrow().book_order;
    let order_label = label("Ordenar por", &["muted"]);
    order_label.set_wrap(false);
    order_controls.append(&order_label);
    let order_menu = gtk::DropDown::from_strings(&BookOrder::ALL.map(BookOrder::label));
    order_menu.set_widget_name("library-order");
    order_menu.update_property(&[gtk::accessible::Property::Label("Ordenar itens por")]);
    order_menu.set_selected(BookOrder::ALL.iter().position(|&choice| choice == order).unwrap_or_default() as u32);
    let weak = Rc::downgrade(app);
    order_menu.connect_selected_notify(move |menu| {
        if let (Some(app), Some(&choice)) = (weak.upgrade(), BookOrder::ALL.get(menu.selected() as usize)) {
            app.state.borrow_mut().book_order = choice;
            gtk::glib::idle_add_local_once(move || app.render());
        }
    });
    order_controls.append(&order_menu);
    let next = Rc::clone(app);
    let import = button("Importar referências…", &["chip"], move || super::interchange::choose(&next, None));
    import.set_widget_name("import-references");
    order_controls.append(&import);
    let next = Rc::clone(app);
    let search_text = button("Busca nos anexos…", &["chip"], move || super::fulltext::open(&next));
    search_text.set_widget_name("search-text");
    order_controls.append(&search_text);
    let next = app.clone();
    let trash = button("Lixeira", &["chip"], move || super::trash::open(&next));
    trash.set_widget_name("trash-open");
    order_controls.append(&trash);
    header.append(&order_controls);

    let chips = widgets::flow(8);
    chips.append(&chip(app, format!("Tudo {}", snapshot.books.len()), Filter::All, &filter));
    let lang = app.language();
    for status in ReadingStatus::ALL {
        let wanted = Filter::ReadingStatus(status);
        let count = core::filtered_with_statuses(snapshot, &wanted, None, &statuses).len();
        let text = format!("{} {count}", status.label(lang));
        chips.append(&chip(app, text, wanted, &filter));
    }
    for (kind, count) in core::kind_counts(snapshot, &kinds) {
        let text = format!("{} {count}", kind.plural_label());
        chips.append(&chip(app, text, Filter::Kind(kind), &filter));
    }
    for collection in &snapshot.collections {
        let text = format!("{} {}", collection.name, collection.books.len());
        chips.append(&chip(app, text, Filter::Collection(collection.id), &filter));
    }
    for (tag, total) in core::tags(snapshot).into_iter().take(TAG_CHIPS) {
        chips.append(&chip(app, format!("#{tag} {total}"), Filter::Tag(tag), &filter));
    }
    header.append(&chips);
    let manage = {
        let app = Rc::clone(app);
        button("Gerenciar estantes", &["chip"], move || super::collections::open(&app))
    };
    manage.set_widget_name("manage-shelves");
    manage.set_halign(gtk::Align::Start);
    header.append(&manage);
    header.append(&label(
        "Ainda não disponível: histórico de releituras e fila de leitura.",
        &["muted", "small"],
    ));
    header.set_margin_top(24);
    header.set_margin_start(36);
    header.set_margin_end(36);
    header.set_margin_bottom(16);

    let books = core::filtered_with(snapshot, &filter, found.as_ref(), &statuses, &kinds);
    let count = selecting.then(|| selection_bar(app, &header, books.iter().map(|b| b.id).collect()));
    let page = vbox(0);
    page.append(&header);
    if snapshot.books.is_empty() {
        let column = vbox(0);
        column.append(&super::home::welcome(app));
        page.append(&super::scrolled(&column));
    } else if books.is_empty() {
        let column = vbox(0);
        let nothing = classed(label("Nenhum item com esse filtro ou busca.", &["muted"]), &["panel"]);
        nothing.set_widget_name("no-results");
        column.append(&nothing);
        page.append(&super::scrolled(&column));
    } else if full || count.is_some() {
        page.append(&grid(app, books, count));
    } else if filter == Filter::All && found.is_none() {
        let column = vbox(26);
        for shelf in core::library_shelves_with_statuses(snapshot, &statuses, lang) {
            column.append(&widgets::shelf(app, snapshot, &shelf));
        }
        page.append(&super::scrolled(&column));
    } else if books.len() > core::SHELF_LIMIT {
        page.append(&grid(app, books, None));
    } else {
        let title = if found.is_some() { format!("Busca: {search}") } else { "Resultado".into() };
        // Os itens de um grupo têm o nome dele; os de outro filtro podem ser livros e artigos.
        let noun = match filter {
            Filter::Kind(core::Kind::Book) => ("livro", "livros"),
            Filter::Kind(core::Kind::Article) => ("artigo", "artigos"),
            _ => ("item", "itens"),
        };
        let result = Shelf {
            title,
            subtitle: core::plural(books.len(), noun.0, noun.1),
            books: books.iter().map(|b| b.id).collect(),
        };
        let column = vbox(0);
        column.append(&widgets::shelf(app, snapshot, &result));
        page.append(&super::scrolled(&column));
    }
    page.set_vexpand(true);
    page.upcast()
}

/// A barra do modo "Selecionar": contador, "Marcar todos os visíveis", "Limpar" e "Exportar .bib…".
fn selection_bar(app: &Rc<App>, header: &gtk::Box, visible: Vec<i64>) -> gtk::Label {
    let bar = hbox(10);
    bar.set_widget_name("selection-bar");
    let count = label(&app.state.borrow().selection.summary(), &["strong"]);
    count.set_widget_name("selection-count");
    count.set_wrap(false);
    bar.append(&count);
    let all = {
        let app = Rc::clone(app);
        button("Marcar todos os visíveis", &["chip"], move || {
            app.state.borrow_mut().selection.mark_all(visible.iter().copied());
            app.render();
        })
    };
    all.set_widget_name("select-all");
    bar.append(&all);
    let clear = {
        let app = Rc::clone(app);
        button("Limpar", &["chip"], move || {
            app.state.borrow_mut().selection.clear();
            app.render();
        })
    };
    clear.set_widget_name("select-clear");
    bar.append(&clear);
    let export = {
        let app = Rc::clone(app);
        button("Exportar .bib…", &["yellow"], move || export_bib(&app))
    };
    export.set_widget_name("export-bib");
    bar.append(&export);
    let next = Rc::clone(app);
    let formats = button("Outros formatos…", &["chip"], move || {
        let ids = next.state.borrow().selection.ids();
        super::interchange::choose(&next, Some(ids));
    });
    formats.set_widget_name("export-references");
    bar.append(&formats);
    let next = app.clone();
    bar.append(&button("Fichamento…", &["chip"], move || {
        let ids = next.state.borrow().selection.ids();
        super::evidence::matrix(&next, ids, String::new(), 0);
    }));
    let next=app.clone();
    let cite=button("Citar…",&["chip"],move||{
        let ids=next.state.borrow().selection.citation_order();
        super::citation::open(&next,ids);
    });
    cite.set_widget_name("cite-open");
    bar.append(&cite);
    header.append(&bar);
    count
}

/// DB-8: pergunta onde gravar e grava o `.bib` dos itens marcados, fora da thread da interface.
fn export_bib(app: &Rc<App>) {
    let ids = app.state.borrow().selection.ids();
    if ids.is_empty() {
        app.fail("Marque ao menos um item para exportar.".into());
        return;
    }
    let Some(library) = app.library() else { return };
    let dialog = gtk::FileDialog::builder()
        .title("Exportar referências (.bib)")
        .accept_label("Exportar")
        .initial_name("referencias-mai.bib")
        .build();
    let weak = Rc::downgrade(app);
    dialog.save(Some(app.window()), gio::Cancellable::NONE, move |picked| {
        let (Some(app), Ok(file)) = (weak.upgrade(), picked) else { return };
        let Some(path) = file.path() else { return };
        let handle = Rc::clone(&app);
        app.background(async move {
            let shown = path.display().to_string();
            match gio::spawn_blocking(move || library.export_bibtex(&ids, &path)).await {
                Ok(Ok(output)) => {
                    let entries = output.text.matches("\n@").count() + usize::from(output.text.starts_with('@'));
                    let mut detail = format!("{} em {shown}.", core::plural(entries, "referência", "referências"));
                    if !output.skipped.is_empty() {
                        detail.push_str(&format!(
                            " Ficaram de fora, sem chave de citação válida: {}.",
                            output.skipped.join("; ")
                        ));
                    }
                    gtk::AlertDialog::builder()
                        .message("Arquivo .bib gravado")
                        .detail(detail)
                        .modal(true)
                        .build()
                        .show(Some(handle.window()));
                }
                Ok(Err(error)) => handle.fail(error.message()),
                Err(_) => handle.fail("Falha interna ao exportar.".into()),
            }
        });
    });
}
