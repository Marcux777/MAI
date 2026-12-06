use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use mai_app::{AppError, OrganizationPreview, ProposedStatus, DEFAULT_ORGANIZE_TEMPLATE};

use mai_desktop_core::organize as words;

use crate::app::{App, OrganizerGate};
use crate::widgets::{button, hbox, label, vbox};

pub(super) fn open(app: &Rc<App>) {
    let Some(library) = app.library() else { return };
    let roots = library.config().library_dirs.clone();
    let window = gtk::Window::builder().title("Prévia do organizador").transient_for(app.window()).modal(true)
        .destroy_with_parent(true).default_width(740).default_height(530).build();
    window.add_css_class("mai");
    window.set_widget_name("organize-preview");
    let page = vbox(12);
    page.set_margin_top(16);
    page.set_margin_bottom(16);
    page.set_margin_start(20);
    page.set_margin_end(20);
    window.set_child(Some(&page));
    page.append(&label("Prévia da organização dos ebooks", &["h2"]));

    if roots.is_empty() {
        page.append(&label("Escolha uma pasta de organização nas configurações do acervo antes de gerar a prévia.", &["muted"]));
        let (weak_app, weak_window) = (Rc::downgrade(app), window.downgrade());
        let configure = button("Configurações do acervo", &["primary"], move || {
            if let (Some(app), Some(window)) = (weak_app.upgrade(), weak_window.upgrade()) {
                window.close();
                app.choose_again();
            }
        });
        configure.set_halign(gtk::Align::Start);
        page.append(&configure);
        window.present();
        return;
    }

    let root_labels: Vec<_> = roots.iter().map(|p| p.to_string_lossy()).collect();
    let names: Vec<_> = root_labels.iter().map(|p| p.as_ref()).collect();
    let destination = gtk::DropDown::from_strings(&names);
    destination.set_widget_name("organize-destination");
    destination.update_property(&[gtk::accessible::Property::Label("Pasta de destino")]);
    page.append(&label("Pasta de destino", &["strong"]));
    page.append(&destination);

    let template = gtk::Entry::builder().hexpand(true).max_length(512).text(DEFAULT_ORGANIZE_TEMPLATE).build();
    template.set_widget_name("organize-template");
    template.update_property(&[gtk::accessible::Property::Label("Padrão de nome")]);
    page.append(&label("Padrão de nome", &["strong"]));
    let controls = hbox(8);
    controls.append(&template);
    let generate = gtk::Button::with_label("Gerar prévia");
    generate.add_css_class("primary");
    generate.set_widget_name("generate-organize-preview");
    controls.append(&generate);
    page.append(&controls);
    page.append(&label("Por exemplo, {author_last}/{title}.{ext}. Use / entre as pastas.", &["muted", "small"]));

    let note = label("A prévia não mexe em arquivos nem pastas.", &["muted"]);
    note.set_widget_name("organize-preview-summary");
    page.append(&note);
    let model = gtk::StringList::new(&[]);
    page.append(&results(&model));

    // "Mover N arquivos": só aparece depois de uma prévia com arquivos planejados, e some se a prévia envelhecer.
    let texts = words::texts(app.language());
    let move_note = label("", &["muted", "small"]);
    move_note.set_visible(false);
    page.append(&move_note);
    let move_button = gtk::Button::with_label(texts.move_button);
    move_button.add_css_class("primary");
    move_button.set_widget_name("organize-move");
    move_button.set_halign(gtk::Align::End);
    move_button.set_visible(false);
    page.append(&move_button);
    let planned: Rc<RefCell<Option<(PathBuf, String, usize)>>> = Rc::default();
    {
        let (weak_app, weak_window, planned) = (Rc::downgrade(app), window.downgrade(), Rc::clone(&planned));
        move_button.connect_clicked(move |_| {
            let (Some(app), Some(window)) = (weak_app.upgrade(), weak_window.upgrade()) else { return };
            let Some((root, pattern, count)) = planned.borrow().clone() else { return };
            window.close();
            super::organize_run::confirm_move(&app, root, pattern, count);
        });
    }

    let refresh_hint = {
        let (model, note, move_button, move_note, planned) =
            (model.clone(), note.clone(), move_button.clone(), move_note.clone(), Rc::clone(&planned));
        move || {
            model.splice(0, model.n_items(), &[]);
            note.set_text("Gere a prévia para a pasta e o padrão de nome escolhidos.");
            move_button.set_visible(false);
            move_note.set_visible(false);
            *planned.borrow_mut() = None;
        }
    };
    let on_template_change = refresh_hint.clone();
    template.connect_changed(move |_| on_template_change());
    destination.connect_selected_notify(move |_| refresh_hint());

    let weak_button = generate.downgrade();
    template.connect_activate(move |_| {
        if let Some(button) = weak_button.upgrade().filter(|button| button.is_sensitive()) {
            button.emit_clicked();
        }
    });
    let weak_app = Rc::downgrade(app);
    let weak_window = window.downgrade();
    generate.connect_clicked(move |button| {
        let Some(app) = weak_app.upgrade() else { return };
        let Some(root) = roots.get(destination.selected() as usize).cloned() else { return };
        let pattern = template.text().to_string();
        move_button.set_visible(false);
        move_note.set_visible(false);
        *planned.borrow_mut() = None;
        model.splice(0, model.n_items(), &[]);
        note.set_text("Gerando a prévia…");
        button.set_sensitive(false);
        destination.set_sensitive(false);
        template.set_sensitive(false);

        let (button, destination, template, note, model, library, weak_window) =
            (button.clone(), destination.clone(), template.clone(), note.clone(), model.clone(), library.clone(), weak_window.clone());
        let (move_button, move_note, planned, app_for_move) =
            (move_button.clone(), move_note.clone(), Rc::clone(&planned), Rc::clone(&app));
        let (shown_root, shown_pattern) = (root.clone(), pattern.clone());
        app.background(async move {
            let response = gio::spawn_blocking(move || library.preview_organization(&root, &pattern)).await;
            if !weak_window.upgrade().is_some_and(|window| window.is_visible()) { return; }
            button.set_sensitive(true);
            destination.set_sensitive(true);
            template.set_sensitive(true);
            match response {
                Ok(Ok(preview)) => {
                    let count = preview.planned;
                    update_results(&note, &model, preview);
                    if count > 0 {
                        offer_move(&app_for_move, &move_button, &move_note, count);
                        *planned.borrow_mut() = Some((shown_root, shown_pattern, count));
                    }
                }
                Ok(Err(error)) => {
                    let message = match error {
                        AppError::Folder(..) => "O destino precisa ser uma pasta de organização existente e autorizada.".into(),
                        AppError::PreviewTemplate(_) => error.message(),
                        _ => "Não foi possível gerar a prévia. Confira o acesso ao acervo e tente de novo.".into(),
                    };
                    note.set_text(&message);
                }
                Err(_) => note.set_text("Não foi possível gerar a prévia. Tente de novo."),
            }
        });
    });
    window.present();
}

/// O botão "Mover N arquivos" só vale com o organizador liberado e sem importação em andamento.
fn offer_move(app: &Rc<App>, button: &gtk::Button, note: &gtk::Label, count: usize) {
    let texts = words::texts(app.language());
    button.set_label(&words::move_label(app.language(), count));
    button.set_visible(true);
    let (gate, importing) = {
        let state = app.state.borrow();
        (state.organizer.clone(), state.imports.running)
    };
    let (enabled, message) = match gate {
        OrganizerGate::Checking => (false, texts.checking.to_owned()),
        OrganizerGate::Blocked(code) => (false, words::blocked(app.language(), &code)),
        OrganizerGate::Ready if importing => (false, texts.import_running.to_owned()),
        OrganizerGate::Ready => (true, String::new()),
    };
    button.set_sensitive(enabled);
    note.set_text(&message);
    note.set_visible(!message.is_empty());
}

fn results(model: &gtk::StringList) -> gtk::ScrolledWindow {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        let Some(item) = object.downcast_ref::<gtk::ListItem>() else { return };
        let line = label("", &[]);
        line.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        line.set_selectable(true);
        line.set_margin_top(6);
        line.set_margin_bottom(6);
        line.set_margin_start(8);
        line.set_margin_end(8);
        item.set_child(Some(&line));
    });
    factory.connect_bind(|_, object| {
        let Some(item) = object.downcast_ref::<gtk::ListItem>() else { return };
        let (Some(row), Some(line)) = (item.item().and_downcast::<gtk::StringObject>(), item.child().and_downcast::<gtk::Label>()) else { return };
        line.set_text(&row.string());
    });
    let list = gtk::ListView::new(Some(gtk::NoSelection::new(Some(model.clone()))), Some(factory));
    list.set_widget_name("organize-preview-list");
    gtk::ScrolledWindow::builder().vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).child(&list).build()
}

fn update_results(note: &gtk::Label, model: &gtk::StringList, preview: OrganizationPreview) {
    if preview.paths.is_empty() {
        note.set_text("Não há arquivos de ebook para organizar neste acervo.");
        return;
    }
    note.set_text(&format!("{} sugeridos · {} ignorados", preview.planned, preview.paths.len() - preview.planned));
    let rows: Vec<String> = preview.paths.into_iter().map(|path| {
        let status = match path.status {
            ProposedStatus::Planned => "Mudança sugerida",
            ProposedStatus::AlreadyInPlace => "Ignorado · já está no destino",
            ProposedStatus::DuplicateDestination => "Ignorado · outro ebook tem o mesmo destino sugerido",
            ProposedStatus::UnavailablePath => "Ignorado · o padrão não gerou um destino para este ebook",
        };
        format!("{status}\nDe: {}\nPara: {}", path.from, path.to)
    }).collect();
    let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
    model.splice(0, model.n_items(), &refs);
}
