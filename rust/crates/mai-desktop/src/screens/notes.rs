use crate::{
    app::App,
    widgets::{close_on_escape, hbox, label, vbox},
};
use gtk::{gio, glib, prelude::*};
use gtk4 as gtk;
use mai_app::{interchange::Note, Library};
use std::{cell::Cell, rc::Rc, sync::Arc};

pub(super) fn open(app: &Rc<App>, id: i64) {
    let Some(lib) = app.library() else {
        return;
    };
    let next = app.clone();
    app.background(async move {
        let source = lib.clone();
        let result = gio::spawn_blocking(move || source.private_notes(id)).await;
        if !next.library().is_some_and(|l| Arc::ptr_eq(&lib, &l)) {
            return;
        }
        match result {
            Ok(Ok(notes)) => present(&next, lib, id, notes),
            Ok(Err(e)) => next.fail(e.message()),
            Err(_) => next.fail("Falha ao abrir as notas.".into()),
        }
    });
}
fn present(app: &Rc<App>, lib: Arc<Library>, id: i64, notes: Vec<Note>) {
    if let Some(window) = app.note_editor.upgrade().filter(|w| w.is_visible()) {
        window.present();
        return;
    }
    let window = gtk::Window::builder()
        .title("Notas privadas")
        .transient_for(app.window())
        .modal(true)
        .destroy_with_parent(true)
        .default_width(620)
        .default_height(460)
        .build();
    window.add_css_class("mai");
    close_on_escape(&window);
    window.set_widget_name("notes-window");
    app.note_editor.set(Some(&window));
    let frame = vbox(12);
    frame.set_margin_top(16);
    frame.set_margin_bottom(16);
    frame.set_margin_start(18);
    frame.set_margin_end(18);
    let mut names: Vec<_> = notes
        .iter()
        .map(|n| {
            let origin = n.page.map(|p| format!("Grupo · página {p}"));
            format!(
                "{} · {}",
                origin.as_deref().unwrap_or(match n.origin.as_str() {
                    "zotero" => "Zotero",
                    "agent" => "Agente",
                    _ => "Pessoal",
                }),
                n.body
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(48)
                    .collect::<String>()
            )
        })
        .collect();
    names.push("Nova nota".into());
    let menu = gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
    menu.set_widget_name("note-choice");
    menu.update_property(&[gtk::accessible::Property::Label(
        "Escolher nota ou criar outra",
    )]);
    frame.append(&menu);
    let view = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(12)
        .right_margin(12)
        .top_margin(12)
        .bottom_margin(12)
        .build();
    view.set_widget_name("note-body");
    let buffer = view.buffer();
    buffer.set_text(notes.first().map(|v| v.body.as_str()).unwrap_or(""));
    frame.append(
        &gtk::ScrolledWindow::builder()
            .child(&view)
            .has_frame(true)
            .vexpand(true)
            .build(),
    );
    let error = label("", &["error"]);
    error.set_widget_name("note-error");
    error.set_visible(false);
    frame.append(&error);
    let actions = hbox(8);
    let delete = gtk::Button::with_label("Excluir nota…");
    delete.set_widget_name("note-delete");
    let save = gtk::Button::with_label("Salvar nota");
    save.set_widget_name("note-save");
    save.add_css_class("primary");
    actions.append(&delete);
    actions.append(&save);
    frame.append(&actions);
    window.set_child(Some(&frame));

    // A janela é a única dona do editor. Os controles remetem a ele por referências fracas.
    let editor = Rc::new(Editor {
        window: window.downgrade(),
        app: Rc::downgrade(app),
        lib,
        id,
        notes,
        menu,
        buffer,
        error,
        delete,
        save,
        selected: Cell::new(0),
        phase: Cell::new(Phase::Edit),
    });
    let weak = Rc::downgrade(&editor);
    editor.buffer.connect_changed(move |_| {
        if let Some(editor) = weak.upgrade() {
            editor.refresh();
        }
    });
    let weak = Rc::downgrade(&editor);
    editor.menu.connect_selected_notify(move |menu| {
        let Some(editor) = weak.upgrade() else { return };
        if editor.phase.get() != Phase::Edit || editor.dirty() {
            if menu.selected() != editor.selected.get() {
                menu.set_selected(editor.selected.get());
            }
            return;
        }
        editor.selected.set(menu.selected());
        editor.buffer.set_text(editor.original());
        editor.refresh();
    });
    let weak = Rc::downgrade(&editor);
    editor.delete.connect_clicked(move |_| {
        if let Some(editor) = weak.upgrade().filter(|e| e.delete.is_sensitive()) {
            editor.confirm(Phase::AskDelete);
        }
    });
    let weak = Rc::downgrade(&editor);
    editor.save.connect_clicked(move |_| {
        if let Some(editor) = weak.upgrade().filter(|e| e.save.is_sensitive()) {
            editor.change(false);
        }
    });
    editor.refresh();
    window.connect_close_request(move |_| {
        if editor.phase.get() != Phase::Edit {
            return glib::Propagation::Stop;
        }
        if !editor.dirty() {
            return glib::Propagation::Proceed;
        }
        editor.confirm(Phase::AskDiscard);
        glib::Propagation::Stop
    });
    window.present();
    view.grab_focus();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Edit,
    AskDiscard,
    AskDelete,
    Writing,
}

struct Editor {
    window: glib::WeakRef<gtk::Window>,
    app: std::rc::Weak<App>,
    lib: Arc<Library>,
    id: i64,
    notes: Vec<Note>,
    selected: Cell<u32>,
    phase: Cell<Phase>,
    menu: gtk::DropDown,
    buffer: gtk::TextBuffer,
    error: gtk::Label,
    delete: gtk::Button,
    save: gtk::Button,
}

impl Editor {
    fn note(&self) -> Option<&Note> {
        self.notes.get(self.selected.get() as usize)
    }

    fn original(&self) -> &str {
        self.note().map_or("", |n| n.body.as_str())
    }

    fn text(&self) -> glib::GString {
        self.buffer
            .text(&self.buffer.start_iter(), &self.buffer.end_iter(), true)
    }

    fn dirty(&self) -> bool {
        self.text().as_str() != self.original()
    }

    fn refresh(&self) {
        let text = self.text();
        let dirty = text.as_str() != self.original();
        self.menu.set_sensitive(!dirty && !self.notes.is_empty());
        self.delete.set_sensitive(!dirty && self.note().is_some());
        self.save.set_sensitive(dirty && !text.trim().is_empty());
        self.error.set_visible(false);
        if dirty && text.trim().is_empty() {
            self.fail("Escreva algum texto para salvar a nota.");
        }
    }

    fn fail(&self, text: &str) {
        self.error.set_text(text);
        self.error.set_visible(true);
    }

    fn confirm(self: &Rc<Self>, ask: Phase) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if self.phase.get() != Phase::Edit {
            return;
        }
        let dialog = if ask == Phase::AskDiscard {
            gtk::AlertDialog::builder()
                .message("Descartar o rascunho?")
                .detail("As alterações desta nota ainda não foram salvas.")
                .buttons(["Continuar editando", "Descartar rascunho"])
        } else {
            gtk::AlertDialog::builder()
                .message("Excluir esta nota definitivamente?")
                .detail("As cópias em backups e pacotes exportados permanecem.")
                .buttons(["Cancelar", "Excluir nota"])
        };
        self.phase.set(ask);
        let editor = self.clone();
        dialog
            .cancel_button(0)
            .default_button(0)
            .modal(true)
            .build()
            .choose(Some(&window), gio::Cancellable::NONE, move |answer| {
                let Some(window) = editor.window.upgrade() else {
                    return;
                };
                if editor.phase.get() != ask {
                    return;
                }
                editor.phase.set(Phase::Edit);
                if !matches!(answer, Ok(1)) {
                    return;
                }
                if ask == Phase::AskDiscard {
                    window.destroy();
                } else if !editor.dirty() {
                    editor.change(true);
                }
            });
    }

    fn change(self: &Rc<Self>, delete: bool) {
        let (Some(window), Some(app)) = (self.window.upgrade(), self.app.upgrade()) else {
            return;
        };
        if self.phase.get() != Phase::Edit {
            return;
        }
        if !app.library().is_some_and(|l| Arc::ptr_eq(&self.lib, &l)) {
            return self.fail("O acervo mudou. Copie o texto antes de fechar.");
        }
        let old = self.note().cloned();
        let text = (!delete).then(|| self.text().to_string());
        let (source, id) = (self.lib.clone(), self.id);
        self.phase.set(Phase::Writing);
        window.set_sensitive(false);
        window.set_deletable(false);
        let editor = self.clone();
        let next = app.clone();
        app.background(async move {
            let result =
                gio::spawn_blocking(move || source.change_note(id, old.as_ref(), text.as_deref()))
                    .await;
            match result {
                Ok(Ok(())) => {
                    window.destroy();
                    if next.library().is_some_and(|l| Arc::ptr_eq(&editor.lib, &l)) {
                        open(&next, id);
                    }
                }
                failure => {
                    editor.phase.set(Phase::Edit);
                    window.set_sensitive(true);
                    window.set_deletable(true);
                    match failure {
                        Ok(Err(e)) => editor.fail(&e.message()),
                        _ => editor.fail("Falha interna ao alterar a nota."),
                    }
                }
            }
        });
    }
}
