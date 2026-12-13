//! Edição local com revisão otimista. A janela conserva o rascunho em caso de conflito.
use crate::app::App;
use crate::widgets::{button, hbox, label, vbox};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use mai_app::bibliography::Card;
use mai_core::{
    bibliography::{is_role, Fields, FIELDS},
    csl::{type_label, CSL_TYPES},
};
use std::{rc::Rc, sync::Arc};

pub(crate) fn open(app: &Rc<App>, id: i64) {
    let Some(library) = app.library() else { return };
    let next = Rc::clone(app);
    app.background(async move {
        let source = Arc::clone(&library);
        let read = gio::spawn_blocking(move || source.bibliography(id)).await;
        if !next
            .library()
            .is_some_and(|current| Arc::ptr_eq(&current, &library))
        {
            return;
        }
        match read {
            Ok(Ok(card)) => present(&next, library, card),
            Ok(Err(e)) => next.fail(e.message()),
            Err(_) => next.fail("Falha ao abrir a referência.".into()),
        }
    });
}

enum Field {
    Text(gtk::Entry),
    Names(gtk::TextBuffer),
    Kind(gtk::DropDown),
}

impl Field {
    fn build(key: &str, value: &str) -> (gtk::Widget, Self) {
        if key == "type" {
            let names = CSL_TYPES.map(|t| format!("{} ({t})", type_label(t)));
            let select = crate::widgets::text_menu(&names.each_ref().map(String::as_str), true);
            select.set_selected(CSL_TYPES.iter().position(|t| *t == value).unwrap_or(0) as u32);
            return (select.clone().upcast(), Self::Kind(select));
        }
        if is_role(key) || key == "abstract" {
            let view = gtk::TextView::builder()
                .wrap_mode(gtk::WrapMode::WordChar)
                .accepts_tab(false)
                .left_margin(8)
                .right_margin(8)
                .top_margin(6)
                .bottom_margin(6)
                .build();
            let buffer = view.buffer();
            buffer.set_text(value);
            view.set_widget_name(&format!("ref-{key}"));
            let scroll = gtk::ScrolledWindow::builder()
                .child(&view)
                .has_frame(true)
                .min_content_height(if key == "abstract" { 110 } else { 70 })
                .build();
            return (scroll.upcast(), Self::Names(buffer));
        }
        let entry = gtk::Entry::builder().text(value).build();
        let hint = match key {
            "issued" => "AAAA, AAAA-MM ou AAAA-MM-DD",
            "accessed" => "AAAA-MM-DD",
            "URL" => "https://…",
            "page" => "Ex. 123–145",
            _ => "",
        };
        if !hint.is_empty() {
            entry.set_placeholder_text(Some(hint));
        }
        (entry.clone().upcast(), Self::Text(entry))
    }

    fn value(&self) -> String {
        match self {
            Self::Text(entry) => entry.text().into(),
            Self::Names(buf) => buf.text(&buf.start_iter(), &buf.end_iter(), true).into(),
            Self::Kind(select) => CSL_TYPES[select.selected() as usize].into(),
        }
    }
}

fn present(app: &Rc<App>, library: Arc<mai_app::Library>, card: Card) {
    let window = gtk::Window::builder()
        .title("Editar referência")
        .transient_for(app.window())
        .modal(true)
        .destroy_with_parent(true)
        .default_width(690)
        .default_height(650)
        .build();
    window.set_widget_name("reference-window");
    window.add_css_class("mai");
    let frame = vbox(14);
    frame.set_margin_top(16);
    frame.set_margin_bottom(16);
    frame.set_margin_start(20);
    frame.set_margin_end(20);
    let stack = gtk::Stack::builder().vexpand(true).build();
    let switcher = gtk::StackSwitcher::builder()
        .stack(&stack)
        .halign(gtk::Align::Start)
        .build();
    frame.append(&switcher);
    frame.append(&stack);
    let mut controls = Vec::new();
    for (title, keys) in [
        (
            "Obra",
            &["type", "title", "subtitle", "abstract", "keyword"][..],
        ),
        ("Autoria", &["author", "editor", "translator", "supervisor"]),
        (
            "Publicação",
            &[
                "container-title",
                "event-title",
                "publisher",
                "issued",
                "volume",
                "issue",
                "page",
            ],
        ),
        (
            "Identificadores",
            &[
                "DOI",
                "ISBN",
                "ISSN",
                "PMID",
                "URL",
                "accessed",
                "citation_key",
            ],
        ),
    ] {
        let page = vbox(8);
        if title == "Autoria" {
            page.append(&label("Um nome por linha, na ordem de citação. Use “Sobrenome, Nome” ou o nome de uma instituição.",&["muted"]));
        }
        for &key in keys {
            let caption = FIELDS.iter().find(|(k, _)| *k == key).unwrap().1;
            let heading = label(caption, &["strong"]);
            let (widget, control) = Field::build(key, &card.fields[key]);
            if !matches!(control, Field::Names(_)) {
                widget.set_widget_name(&format!("ref-{key}"));
            }
            heading.set_mnemonic_widget(Some(&widget));
            page.append(&heading);
            page.append(&widget);
            controls.push((key, control));
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&page)
            .build();
        stack.add_titled(&scroll, Some(title), title);
    }
    let feedback = label("", &["error"]);
    feedback.set_widget_name("reference-error");
    feedback.set_visible(false);
    frame.append(&feedback);
    let actions = hbox(8);
    actions.set_halign(gtk::Align::End);
    let weak = window.downgrade();
    let cancel = button("Cancelar", &[], move || {
        if let Some(w) = weak.upgrade() {
            w.close()
        }
    });
    cancel.set_widget_name("reference-cancel");
    actions.append(&cancel);
    let save = gtk::Button::with_label("Salvar referência");
    save.add_css_class("primary");
    let controls = Rc::new(controls);
    let card = Rc::new(card);
    let draft = super::draft::Draft::new(&window, &save, super::draft::SaveWhen::Changed, {
        let (fields, card) = (controls.clone(), card.clone());
        move || {
            fields
                .iter()
                .any(|(key, widget)| card.fields[*key] != widget.value())
        }
    });
    for (_, field) in controls.iter() {
        match field {
            Field::Text(entry) => entry.connect_changed(draft.listener()),
            Field::Names(buffer) => buffer.connect_changed(draft.listener()),
            Field::Kind(select) => select.connect_selected_notify(draft.listener()),
        };
    }
    let app = Rc::downgrade(app);
    save.connect_clicked(move |_| {
        let Some(app) = app.upgrade() else { return };
        if !draft.begin() {
            return;
        }
        if !app
            .library()
            .is_some_and(|current| Arc::ptr_eq(&current, &library))
        {
            draft.finish(false);
            feedback.set_text("O acervo mudou. Copie suas alterações antes de fechar.");
            feedback.set_visible(true);
            return;
        }
        let patch: Fields = controls
            .iter()
            .filter_map(|(key, widget)| {
                let text = widget.value();
                (card.fields[*key] != text).then(|| (key.to_string(), text))
            })
            .collect();
        let (id, revision, lib) = (card.edition_id, card.revision.clone(), library.clone());
        let (next, error, draft) = (Rc::clone(&app), feedback.clone(), draft.clone());
        let source = lib.clone();
        app.background(async move {
            let result =
                gio::spawn_blocking(move || lib.edit_bibliography(id, &revision, &patch)).await;
            let message = match result {
                Ok(Ok(_)) => {
                    draft.finish(true);
                    if next
                        .library()
                        .is_some_and(|current| Arc::ptr_eq(&current, &source))
                    {
                        next.refresh();
                    }
                    return;
                }
                Ok(Err(e)) => e.message(),
                Err(_) => "Falha interna ao salvar a referência.".into(),
            };
            draft.finish(false);
            error.set_text(&message);
            error.set_visible(true);
        });
    });
    save.set_widget_name("reference-save");
    actions.append(&save);
    frame.append(&actions);
    window.set_child(Some(&frame));
    window.present();
}
