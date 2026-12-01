use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use mai_app::{AppError, OrganizationPreview, ProposedStatus, DEFAULT_ORGANIZE_TEMPLATE};

use crate::app::App;
use crate::widgets::{button, hbox, label, vbox};

pub(super) fn open(app: &Rc<App>) {
    let Some(library) = app.library() else { return };
    let roots = library.config().library_dirs.clone();
    let window = gtk::Window::builder().title("Organizer preview").transient_for(app.window()).modal(true)
        .destroy_with_parent(true).default_width(740).default_height(530).build();
    window.add_css_class("mai");
    window.set_widget_name("organize-preview");
    let page = vbox(12);
    page.set_margin_top(16);
    page.set_margin_bottom(16);
    page.set_margin_start(20);
    page.set_margin_end(20);
    window.set_child(Some(&page));
    page.append(&label("Preview ebook organization", &["h2"]));

    if roots.is_empty() {
        page.append(&label("Choose an organization folder in your library settings before generating a preview.", &["muted"]));
        let (weak_app, weak_window) = (Rc::downgrade(app), window.downgrade());
        let configure = button("Library settings", &["primary"], move || {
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
    destination.update_property(&[gtk::accessible::Property::Label("Destination folder")]);
    page.append(&label("Destination folder", &["strong"]));
    page.append(&destination);

    let template = gtk::Entry::builder().hexpand(true).max_length(512).text(DEFAULT_ORGANIZE_TEMPLATE).build();
    template.set_widget_name("organize-template");
    template.update_property(&[gtk::accessible::Property::Label("Filename pattern")]);
    page.append(&label("Filename pattern", &["strong"]));
    let controls = hbox(8);
    controls.append(&template);
    let generate = gtk::Button::with_label("Generate preview");
    generate.add_css_class("primary");
    generate.set_widget_name("generate-organize-preview");
    controls.append(&generate);
    page.append(&controls);
    page.append(&label("For example, {author_last}/{title}.{ext}. Use / between folders.", &["muted", "small"]));

    let note = label("The preview leaves files and folders as they are.", &["muted"]);
    note.set_widget_name("organize-preview-summary");
    page.append(&note);
    let model = gtk::StringList::new(&[]);
    page.append(&results(&model));

    let refresh_hint = {
        let (model, note) = (model.clone(), note.clone());
        move || {
            model.splice(0, model.n_items(), &[]);
            note.set_text("Generate a preview for the selected folder and filename pattern.");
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
        model.splice(0, model.n_items(), &[]);
        note.set_text("Generating preview…");
        button.set_sensitive(false);
        destination.set_sensitive(false);
        template.set_sensitive(false);

        let (button, destination, template, note, model, library, weak_window) =
            (button.clone(), destination.clone(), template.clone(), note.clone(), model.clone(), library.clone(), weak_window.clone());
        app.background(async move {
            let response = gio::spawn_blocking(move || library.preview_organization(&root, &pattern)).await;
            if !weak_window.upgrade().is_some_and(|window| window.is_visible()) { return; }
            button.set_sensitive(true);
            destination.set_sensitive(true);
            template.set_sensitive(true);
            match response {
                Ok(Ok(preview)) => update_results(&note, &model, preview),
                Ok(Err(error)) => {
                    let message = match error {
                        AppError::Folder(..) => "The destination must be an existing, authorized organization folder.".into(),
                        AppError::PreviewTemplate(_) => error.message(),
                        _ => "Could not generate the preview. Check access to your library and try again.".into(),
                    };
                    note.set_text(&message);
                }
                Err(_) => note.set_text("Could not generate the preview. Try again."),
            }
        });
    });
    window.present();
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
        note.set_text("There are no ebook files to organize in this library.");
        return;
    }
    note.set_text(&format!("{} suggested · {} skipped", preview.planned, preview.paths.len() - preview.planned));
    let rows: Vec<String> = preview.paths.into_iter().map(|path| {
        let status = match path.status {
            ProposedStatus::Planned => "Suggested change",
            ProposedStatus::AlreadyInPlace => "Skipped · already at the destination",
            ProposedStatus::DuplicateDestination => "Skipped · another ebook has the same suggested destination",
            ProposedStatus::UnavailablePath => "Skipped · the pattern could not produce a destination for this ebook",
        };
        format!("{status}\nFrom: {}\nTo: {}", path.from, path.to)
    }).collect();
    let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
    model.splice(0, model.n_items(), &refs);
}
