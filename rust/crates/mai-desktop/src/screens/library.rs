use std::collections::HashMap;
use std::rc::Rc;

use gtk4 as gtk;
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

/// Estante completa: grade virtualizada (só desenha o que aparece).
fn grid(app: &Rc<App>, books: Vec<&Book>) -> gtk::Widget {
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
        cell.append(&widgets::card(&app, book));
        let text = core::caption_with_fallback(book, app.status_label(book));
        let caption = label(&text, &["muted", "small", "strong"]);
        caption.set_max_width_chars(1);
        cell.append(&caption);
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
            core::plural(snapshot.books.len(), "livro", "livros")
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
    header.append(&top);

    let order_controls = hbox(10);
    let order = app.state.borrow().book_order;
    let order_label = label("Ordenar por", &["muted"]);
    order_label.set_wrap(false);
    order_controls.append(&order_label);
    let order_menu = gtk::DropDown::from_strings(&BookOrder::ALL.map(BookOrder::label));
    order_menu.set_widget_name("library-order");
    order_menu.update_property(&[gtk::accessible::Property::Label("Ordenar livros por")]);
    order_menu.set_selected(BookOrder::ALL.iter().position(|&choice| choice == order).unwrap_or_default() as u32);
    let weak = Rc::downgrade(app);
    order_menu.connect_selected_notify(move |menu| {
        if let (Some(app), Some(&choice)) = (weak.upgrade(), BookOrder::ALL.get(menu.selected() as usize)) {
            app.state.borrow_mut().book_order = choice;
            gtk::glib::idle_add_local_once(move || app.render());
        }
    });
    order_controls.append(&order_menu);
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
    let page = vbox(0);
    page.append(&header);
    if snapshot.books.is_empty() {
        let column = vbox(0);
        column.append(&super::home::welcome(app));
        page.append(&super::scrolled(&column));
    } else if books.is_empty() {
        let column = vbox(0);
        let nothing = classed(label("Nenhum livro com esse filtro ou busca.", &["muted"]), &["panel"]);
        nothing.set_widget_name("no-results");
        column.append(&nothing);
        page.append(&super::scrolled(&column));
    } else if full {
        page.append(&grid(app, books));
    } else if filter == Filter::All && found.is_none() {
        let column = vbox(26);
        for shelf in core::library_shelves_with_statuses(snapshot, &statuses, lang) {
            column.append(&widgets::shelf(app, snapshot, &shelf));
        }
        page.append(&super::scrolled(&column));
    } else if books.len() > core::SHELF_LIMIT {
        page.append(&grid(app, books));
    } else {
        let title = if found.is_some() { format!("Busca: {search}") } else { "Resultado".into() };
        let result = Shelf {
            title,
            subtitle: core::plural(books.len(), "livro", "livros"),
            books: books.iter().map(|b| b.id).collect(),
        };
        let column = vbox(0);
        column.append(&widgets::shelf(app, snapshot, &result));
        page.append(&super::scrolled(&column));
    }
    page.set_vexpand(true);
    page.upcast()
}
