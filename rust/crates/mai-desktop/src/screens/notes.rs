use crate::{
    app::App,
    widgets::{button, hbox, label, vbox},
};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use mai_app::{interchange::Note, Library};
use std::{rc::Rc, sync::Arc};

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
    let window = gtk::Window::builder()
        .title("Notas privadas")
        .transient_for(app.window())
        .modal(true)
        .destroy_with_parent(true)
        .default_width(620)
        .default_height(460)
        .build();
    window.set_widget_name("notes-window");
    let frame = vbox(12);
    frame.set_margin_top(16);
    frame.set_margin_bottom(16);
    frame.set_margin_start(18);
    frame.set_margin_end(18);
    let mut names: Vec<_> = notes
        .iter()
        .map(|n| {
            let origin=n.page.map(|p|format!("Grupo · página {p}"));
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
    error.set_visible(false);
    frame.append(&error);
    let actions = hbox(8);
    let notes = Rc::new(notes);
    let weak = window.downgrade();
    let app = Rc::downgrade(app);
    let change = Rc::new({
        let (notes, menu, buffer) = (notes.clone(), menu.clone(), buffer.clone());
        move |delete: bool| {
            let (Some(w), Some(app)) = (weak.upgrade(), app.upgrade()) else {
                return;
            };
            if !app.library().is_some_and(|l| Arc::ptr_eq(&lib, &l)) {
                w.close();
                return;
            }
            let old = notes.get(menu.selected() as usize).cloned();
            let text = (!delete).then(|| {
                buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), true)
                    .to_string()
            });
            let (source, next, error) = (lib.clone(), app.clone(), error.clone());
            w.set_sensitive(false);
            w.set_deletable(false);
            app.background(async move {
                let result = gio::spawn_blocking(move || {
                    source.change_note(id, old.as_ref(), text.as_deref())
                })
                .await;
                w.set_sensitive(true);
                w.set_deletable(true);
                match result {
                    Ok(Ok(())) => {
                        w.close();
                        open(&next, id);
                        return;
                    }
                    Ok(Err(e)) => error.set_text(&e.message()),
                    Err(_) => error.set_text("Falha interna ao alterar a nota."),
                }
                error.set_visible(true);
            });
        }
    });
    let weak = window.downgrade();
    let remove = change.clone();
    let delete = button("Excluir nota…", &[], move || {
        let Some(w) = weak.upgrade() else {
            return;
        };
        let remove = remove.clone();
        gtk::AlertDialog::builder()
            .message("Excluir esta nota definitivamente?")
            .detail("As cópias em backups e pacotes exportados permanecem.")
            .buttons(["Cancelar", "Excluir nota"])
            .cancel_button(0)
            .default_button(0)
            .modal(true)
            .build()
            .choose(Some(&w), gio::Cancellable::NONE, move |reply| {
                if matches!(reply, Ok(1)) {
                    remove(true)
                }
            });
    });
    delete.set_sensitive(!notes.is_empty());
    actions.append(&delete);
    let save = button("Salvar nota", &["primary"], move || change(false));
    save.set_widget_name("note-save");
    actions.append(&save);
    let weak = menu.downgrade();
    buffer.connect_modified_changed(move |b| {
        if let Some(m) = weak.upgrade() {
            m.set_sensitive(!b.is_modified());
        }
    });
    menu.connect_selected_notify(move |m| {
        let note = notes.get(m.selected() as usize);
        buffer.set_text(note.map(|n| n.body.as_str()).unwrap_or(""));
        buffer.set_modified(false);
        delete.set_sensitive(note.is_some());
    });
    frame.append(&actions);
    window.set_child(Some(&frame));
    window.present();
}
