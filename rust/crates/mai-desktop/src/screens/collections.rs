use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use mai_app::{AppError, Library, ShelfChoice};
use mai_desktop_core::Filter;

use crate::app::App;
use crate::widgets::{close_on_escape, hbox, label, vbox};

pub(super) fn open(app: &Rc<App>) {
    load(app, None, |app, choices| manager(app, choices, None));
}

pub(super) fn for_book(app: &Rc<App>, edition_id: i64) {
    load(app, Some(edition_id), move |app, choices| membership(app, edition_id, choices));
}

fn load(app: &Rc<App>, edition_id: Option<i64>, show: impl FnOnce(&Rc<App>, Vec<ShelfChoice>) + 'static) {
    let Some(library) = app.library() else { return };
    let window = modal(app, if edition_id.is_some() { "Estantes deste item" } else { "Estantes personalizadas" });
    window.set_child(Some(&label("Carregando estantes…", &["muted"])));
    window.present();
    let weak_window = window.downgrade();
    let next = Rc::clone(app);
    app.background(async move {
        let response = gio::spawn_blocking(move || library.shelf_choices(edition_id)).await;
        let Some(window) = weak_window.upgrade().filter(|w| w.is_visible()) else { return };
        window.close();
        match response {
            Ok(Ok(choices)) => show(&next, choices),
            Ok(Err(error)) => next.fail(error.message()),
            Err(_) => next.fail("Falha ao carregar as estantes.".into()),
        }
    });
}

fn modal(app: &App, title: &str) -> gtk::Window {
    let window = gtk::Window::builder().title(title).transient_for(app.window()).modal(true)
        .destroy_with_parent(true).default_width(510).build();
    window.add_css_class("mai");
    close_on_escape(&window);
    window
}

fn padded() -> gtk::Box {
    let column = vbox(12);
    column.set_margin_top(18);
    column.set_margin_bottom(18);
    column.set_margin_start(18);
    column.set_margin_end(18);
    column
}

fn apply(
    app: &Rc<App>, window: &gtk::Window, error: &gtk::Label,
    edit: impl FnOnce(&Library) -> Result<(), AppError> + Send + 'static,
    done: impl FnOnce(&Rc<App>) + 'static,
) {
    let Some(library) = app.library() else { return };
    let Some(content) = window.child() else { return };
    error.set_visible(false);
    gtk::prelude::GtkWindowExt::set_focus(window, None::<&gtk::Widget>);
    content.set_sensitive(false);
    window.set_deletable(false);
    let (window, error, app_done) = (window.clone(), error.clone(), Rc::clone(app));
    app.background(async move {
        let outcome = gio::spawn_blocking(move || edit(&library)).await;
        window.set_deletable(true);
        let message = match outcome {
            Ok(Ok(())) => {
                window.close();
                done(&app_done);
                app_done.refresh();
                return;
            }
            Ok(Err(error)) => error.message(),
            Err(_) => "Falha ao gravar as estantes.".into(),
        };
        error.set_text(&message);
        error.set_visible(true);
        content.set_sensitive(true);
    });
}

fn dropdown(first: &str, choices: &[ShelfChoice], accessible: &str) -> gtk::DropDown {
    let labels: Vec<_> = std::iter::once(first).chain(choices.iter().map(|c| c.path.as_str())).collect();
    let menu = gtk::DropDown::from_strings(&labels);
    if choices.len() > 6 {
        menu.set_expression(Some(gtk::StringObject::this_expression("string")));
        menu.set_enable_search(true);
        menu.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
    }
    menu.set_hexpand(true);
    menu.update_property(&[gtk::accessible::Property::Label(accessible)]);
    menu
}

fn selection(menu: &gtk::DropDown, choices: &[ShelfChoice]) -> Option<i64> {
    choices.get((menu.selected() as usize).checked_sub(1)?).map(|shelf| shelf.id)
}

fn name_field(name: &'static str, submit: &gtk::Button, error: &gtk::Label) -> gtk::Entry {
    let entry = gtk::Entry::builder().hexpand(true).max_length(120).placeholder_text("Nome da estante").build();
    entry.set_widget_name(name);
    entry.update_property(&[gtk::accessible::Property::Label("Nome da estante")]);
    submit.set_sensitive(false);
    let (action, message) = (submit.downgrade(), error.downgrade());
    entry.connect_changed(move |entry| {
        if let Some(submit) = action.upgrade() {
            submit.set_sensitive(!entry.text().trim().is_empty());
        }
        if let Some(error) = message.upgrade() {
            error.set_visible(false);
        }
    });
    let action = submit.downgrade();
    entry.connect_activate(move |_| {
        if let Some(submit) = action.upgrade().filter(|button| button.is_sensitive()) {
            submit.emit_clicked();
        }
    });
    entry
}

fn manager(app: &Rc<App>, choices: Vec<ShelfChoice>, return_to: Option<i64>) {
    let window = modal(app, "Estantes personalizadas");
    window.set_widget_name("shelf-manager");
    let column = padded();
    let error = label("", &["error"]);
    error.set_visible(false);
    let choices = Rc::new(choices);

    column.append(&label("Criar estante", &["h2"]));
    let parent = dropdown("Sem estante mãe", &choices, "Estante mãe");
    parent.set_widget_name("new-shelf-parent");
    let create = gtk::Button::with_label("Criar");
    let name = name_field("new-shelf-name", &create, &error);
    create.set_widget_name("create-shelf");
    let row = hbox(8);
    row.append(&name);
    row.append(&create);
    column.append(&row);
    if !choices.is_empty() {
        column.append(&parent);
    }
    let (weak_app, weak_window, weak_error, options) = (Rc::downgrade(app), window.downgrade(), error.downgrade(), Rc::clone(&choices));
    create.connect_clicked(move |_| {
        let (Some(app), Some(window), Some(error)) = (weak_app.upgrade(), weak_window.upgrade(), weak_error.upgrade()) else { return };
        let parent_id = selection(&parent, &options);
        let name = name.text().to_string();
        apply(&app, &window, &error, move |lib| lib.create_shelf(&name, parent_id), move |app| {
            if let Some(id) = return_to {
                for_book(app, id);
            } else {
                open(app);
            }
        });
    });

    if !choices.is_empty() {
        column.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        column.append(&label("Editar estante", &["h2"]));
        let existing = dropdown("Escolha uma estante", &choices, "Estante para editar");
        existing.set_widget_name("edit-shelf-selection");
        column.append(&existing);
        let rename = gtk::Button::with_label("Renomear");
        let name = name_field("rename-shelf-name", &rename, &error);
        rename.set_widget_name("rename-shelf");
        let delete = gtk::Button::with_label("Excluir…");
        delete.set_widget_name("delete-shelf");
        let row = hbox(8);
        row.append(&name);
        row.append(&rename);
        row.append(&delete);
        row.set_sensitive(false);
        column.append(&row);
        let (menu, action, options) = (existing.downgrade(), rename.downgrade(), choices.clone());
        name.connect_changed(move |entry| {
            let (Some(menu), Some(action)) = (menu.upgrade(), action.upgrade()) else { return };
            let original = menu.selected().checked_sub(1).and_then(|i| options.get(i as usize));
            let text = entry.text();
            action.set_sensitive(!text.trim().is_empty() && original.is_some_and(|s| s.name != text.trim()));
        });
        let (weak_row, weak_name, options) = (row.downgrade(), name.downgrade(), Rc::clone(&choices));
        existing.connect_selected_notify(move |menu| {
            let option = menu.selected().checked_sub(1).and_then(|index| options.get(index as usize));
            if let Some(row) = weak_row.upgrade() { row.set_sensitive(option.is_some()); }
            if let Some(name) = weak_name.upgrade() { name.set_text(option.map_or("", |s| s.name.as_str())); }
        });
        let (weak_app, weak_window, weak_error, menu, options) =
            (Rc::downgrade(app), window.downgrade(), error.downgrade(), existing.clone(), Rc::clone(&choices));
        rename.connect_clicked(move |_| {
            let (Some(id), Some(app), Some(window), Some(error)) =
                (selection(&menu, &options), weak_app.upgrade(), weak_window.upgrade(), weak_error.upgrade()) else { return };
            let name = name.text().to_string();
            apply(&app, &window, &error, move |lib| lib.rename_shelf(id, &name), open);
        });
        let (weak_app, weak_window, weak_error) = (Rc::downgrade(app), window.downgrade(), error.downgrade());
        delete.connect_clicked(move |_| {
            let (Some(shelf), Some(app), Some(window), Some(error)) =
                (existing.selected().checked_sub(1).and_then(|index| choices.get(index as usize)),
                 weak_app.upgrade(), weak_window.upgrade(), weak_error.upgrade()) else { return };
            confirm_delete(&app, &window, &error, shelf);
        });
    }

    column.append(&error);
    window.set_child(Some(&column));
    window.present();
}

fn confirm_delete(app: &Rc<App>, window: &gtk::Window, error: &gtk::Label, shelf: &ShelfChoice) {
    let confirm = gtk::AlertDialog::builder()
        .message(format!("Excluir a estante ‘{}’?", shelf.path))
        .detail("As subestantes e os vínculos serão removidos. Os livros e arquivos ficam no acervo.")
        .modal(true).buttons(["Cancelar", "Excluir estante"]).cancel_button(0).default_button(0)
        .build();
    let (id, weak_app, weak_window, weak_error) = (shelf.id, Rc::downgrade(app), window.downgrade(), error.downgrade());
    confirm.choose(Some(window), gio::Cancellable::NONE, move |response| {
        if !matches!(response, Ok(1)) { return; }
        let (Some(app), Some(window), Some(error)) = (weak_app.upgrade(), weak_window.upgrade(), weak_error.upgrade()) else { return };
        apply(&app, &window, &error, move |lib| lib.delete_shelf(id), move |app| {
            // A estante ativa também pode ser uma filha removida em cascata.
            if matches!(app.state.borrow().filter, Filter::Collection(_)) {
                app.state.borrow_mut().filter = Filter::All;
            }
            open(app);
        });
    });
}

fn membership(app: &Rc<App>, edition_id: i64, choices: Vec<ShelfChoice>) {
    if choices.is_empty() {
        manager(app, choices, Some(edition_id));
        return;
    }
    let window = modal(app, "Estantes deste item");
    window.set_widget_name("shelf-membership");
    let column = padded();
    column.append(&label("Marque as estantes deste item", &["h2"]));
    let options = vbox(4);
    let checks: Vec<_> = choices.into_iter().map(|shelf| {
        let check = gtk::CheckButton::with_label(&shelf.path);
        check.set_active(shelf.contains_book);
        options.append(&check);
        (shelf.id, shelf.contains_book, check)
    }).collect();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(330).propagate_natural_height(true).child(&options).build();
    column.append(&scroll);
    let error = label("", &["error"]);
    error.set_visible(false);
    column.append(&error);
    let save = gtk::Button::with_label("Salvar estantes");
    save.set_widget_name("save-book-shelves");
    save.add_css_class("primary");
    save.set_halign(gtk::Align::End);
    save.set_sensitive(false);
    let checks = Rc::new(checks);
    for (_, _, check) in checks.iter() {
        let (items, action) = (Rc::downgrade(&checks), save.downgrade());
        check.connect_toggled(move |_| {
            if let (Some(items), Some(action)) = (items.upgrade(), action.upgrade()) {
                action.set_sensitive(items.iter().any(|(_, old, check)| *old != check.is_active()));
            }
        });
    }
    column.append(&save);
    let (weak_app, weak_window, weak_error) = (Rc::downgrade(app), window.downgrade(), error.downgrade());
    save.connect_clicked(move |_| {
        let (Some(app), Some(window), Some(error)) = (weak_app.upgrade(), weak_window.upgrade(), weak_error.upgrade()) else { return };
        let changes: Vec<_> = checks.iter().filter_map(|(id, original, check)| {
            let chosen = check.is_active();
            (chosen != *original).then_some((*id, chosen))
        }).collect();
        apply(&app, &window, &error, move |lib| lib.change_book_shelves(edition_id, &changes), |_| {});
    });
    window.set_child(Some(&column));
    window.present();
}
