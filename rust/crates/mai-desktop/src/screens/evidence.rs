use crate::{
    app::App,
    widgets::{button, hbox, label, vbox},
};
use gtk::{gio, pango, prelude::*};
use gtk4 as gtk;
use mai_app::{
    annotations::{Annotation, Selection, COLORS, FIELDS},
    reader::Document,
};
use std::{rc::Rc, sync::Arc};
pub(super) fn colors(attrs: &pango::AttrList, notes: &[Annotation]) {
    for a in notes {
        let (r, g, b) = match a.color.as_str() {
            "blue" => (131, 192, 255),
            "green" => (127, 218, 160),
            "pink" => (255, 167, 198),
            _ => (255, 216, 102),
        };
        for mut attr in [
            pango::AttrColor::new_background(r * 257, g * 257, b * 257),
            pango::AttrColor::new_foreground(0, 0, 0),
        ] {
            attr.set_start_index(a.start_byte as u32);
            attr.set_end_index((a.start_byte + a.quote.len()) as u32);
            attrs.insert(attr)
        }
    }
}
#[derive(Clone)]
pub(super) enum Target {
    New(Arc<Document>, u32, usize, String),
    Existing(Annotation),
}
fn frame() -> gtk::Box {
    let body = vbox(12);
    body.set_margin_top(16);
    body.set_margin_bottom(16);
    body.set_margin_start(18);
    body.set_margin_end(18);
    body
}
pub(super) fn edit(app: &Rc<App>, parent: &gtk::Window, target: Target, done: impl Fn() + 'static) {
    let Some(lib) = app.library() else { return };
    let w = gtk::Window::builder()
        .title("Destaque e comentário")
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .default_width(540)
        .default_height(380)
        .build();
    w.set_widget_name("highlight-window");
    let body = frame();
    let bar = hbox(8);
    let color = gtk::DropDown::from_strings(&["Amarelo", "Verde", "Azul", "Rosa"]);
    let field = gtk::DropDown::from_strings(&FIELDS);
    field.set_widget_name("highlight-field");
    let comment = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .build();
    comment.set_widget_name("highlight-comment");
    let quote = match &target {
        Target::New(_, _, _, q) => q,
        Target::Existing(a) => {
            color.set_selected(
                COLORS
                    .iter()
                    .position(|v| *v == a.color)
                    .unwrap_or_default() as u32,
            );
            field.set_selected(
                FIELDS
                    .iter()
                    .position(|v| *v == a.field)
                    .unwrap_or_default() as u32,
            );
            field.set_sensitive(false);
            comment.buffer().set_text(&a.comment);
            &a.quote
        }
    };
    let excerpt = label(quote, &[]);
    excerpt.set_lines(4);
    excerpt.set_ellipsize(pango::EllipsizeMode::End);
    body.append(&excerpt);
    bar.append(&color);
    bar.append(&field);
    body.append(&bar);
    body.append(&label("Comentário privado", &["strong"]));
    body.append(
        &gtk::ScrolledWindow::builder()
            .child(&comment)
            .vexpand(true)
            .build(),
    );
    let error = label("", &["error"]);
    body.append(&error);
    let weak = w.downgrade();
    let a = app.clone();
    let done = Rc::new(done);
    let save = button("Salvar", &["primary"], move || {
        let Some(w) = weak.upgrade() else { return };
        if !a.library().is_some_and(|l| Arc::ptr_eq(&l, &lib)) {
            w.close();
            return;
        }
        let buffer = comment.buffer();
        let note = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), true)
            .to_string();
        let color = COLORS[color.selected() as usize];
        let field = FIELDS[field.selected() as usize];
        let (lib, target, done, error) = (lib.clone(), target.clone(), done.clone(), error.clone());
        w.set_sensitive(false);
        w.set_deletable(false);
        a.background(async move {
            let result = gio::spawn_blocking(move || match target {
                Target::New(doc, unit, start_byte, quote) => lib
                    .annotate(
                        &doc,
                        &Selection {
                            unit,
                            start_byte,
                            quote,
                            field: field.into(),
                            color: color.into(),
                            comment: note,
                        },
                        false,
                    )
                    .map(|_| ()),
                Target::Existing(old) => lib.revise_annotation(&old, Some((color, &note))),
            })
            .await;
            w.set_sensitive(true);
            w.set_deletable(true);
            match result {
                Ok(Ok(())) => {
                    w.close();
                    done()
                }
                Ok(Err(e)) => error.set_text(&e.message()),
                Err(_) => error.set_text("Falha ao salvar."),
            }
        });
    });
    save.set_widget_name("highlight-save");
    body.append(&save);
    w.set_child(Some(&body));
    w.present();
}
fn author(who: &str) -> &'static str {
    if who == "agent" {
        "IA"
    } else {
        "Pessoa"
    }
}
pub(super) fn matrix(app: &Rc<App>, ids: Vec<i64>, term: String, offset: usize) {
    let Some(lib) = app.library() else { return };
    let a = app.clone();
    let (sources, filter) = (ids.clone(), term.clone());
    app.background(async move {
        let source = lib.clone();
        let result = gio::spawn_blocking(move || source.evidence(&sources, &filter, offset)).await;
        if !a.library().is_some_and(|l| Arc::ptr_eq(&l, &lib)) {
            return;
        }
        let items = match result {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => return a.fail(e.message()),
            Err(_) => return a.fail("Falha ao consultar as evidências.".into()),
        };
        let w = gtk::Window::builder()
            .title("Fichamento · Matriz de evidências")
            .transient_for(a.window())
            .modal(true)
            .destroy_with_parent(true)
            .default_width(800)
            .default_height(580)
            .build();
        w.set_widget_name("matrix-window");
        let body = frame();
        let bar = hbox(8);
        let search = gtk::Entry::builder()
            .placeholder_text("Trecho, comentário ou campo")
            .hexpand(true)
            .text(&term)
            .build();
        bar.append(&search);
        let reopen = Rc::new({
            let a = a.clone();
            let weak = w.downgrade();
            move |term: String, offset| {
                if let Some(w) = weak.upgrade() {
                    w.close();
                    matrix(&a, ids.clone(), term, offset)
                }
            }
        });
        let go = reopen.clone();
        bar.append(&button("Buscar", &[], move || go(search.text().into(), 0)));
        for (name, enabled, pos) in [
            ("Anterior", offset > 0, offset.saturating_sub(20)),
            ("Próxima", items.len() == 20, offset + 20),
        ] {
            if enabled {
                let go = reopen.clone();
                let t = term.clone();
                bar.append(&button(name, &[], move || go(t.clone(), pos)))
            }
        }
        body.append(&bar);
        let rows = vbox(12);
        if items.is_empty() {
            rows.append(&label("Nenhuma evidência encontrada.", &["muted"]))
        }
        for item in items {
            let title = label(
                &format!(
                    "{} · {} · unidade {} · destaque de {}",
                    item.title,
                    item.field,
                    item.unit,
                    author(&item.creator)
                ),
                &["strong"],
            );
            rows.append(&title);
            let quote = label(&item.quote, &[]);
            quote.set_widget_name("matrix-quote");
            quote.set_selectable(true);
            rows.append(&quote);
            let note = label(
                &format!("Comentário de {} · {}", author(&item.analyst), item.comment),
                &["muted"],
            );
            note.set_selectable(true);
            rows.append(&note);
            let actions = hbox(8);
            let (next, weak, source) = (a.clone(), w.downgrade(), item.clone());
            let link = button("Relacionar…", &["chip"], move || {
                if let Some(w) = weak.upgrade() {
                    super::graph::link(&next, &w, source.clone())
                }
            });
            link.set_widget_name("matrix-link");
            actions.append(&link);
            if item.linked {
                let (a, weak, old) = (a.clone(), w.downgrade(), item.clone());
                actions.append(&button("Conferir e abrir", &["chip"], move || {
                    if let Some(w) = weak.upgrade() {
                        w.close();
                        super::reader::follow(&a, old.clone())
                    }
                }));
            } else {
                actions.append(&label("Sem vínculo", &["muted"]))
            }
            let (next, weak, old, go, t) = (
                a.clone(),
                w.downgrade(),
                item.clone(),
                reopen.clone(),
                term.clone(),
            );
            actions.append(&button("Editar", &["chip"], move || {
                if let Some(w) = weak.upgrade() {
                    let (go, t) = (go.clone(), t.clone());
                    edit(&next, &w, Target::Existing(old.clone()), move || {
                        go(t.clone(), offset)
                    })
                }
            }));
            let (next, weak, go, t, lib) = (
                a.clone(),
                w.downgrade(),
                reopen.clone(),
                term.clone(),
                lib.clone(),
            );
            actions.append(&button("Excluir…", &["chip"], move || {
                if let Some(w) = weak.upgrade() {
                    let (next, go, t, lib, old) = (
                        next.clone(),
                        go.clone(),
                        t.clone(),
                        lib.clone(),
                        item.clone(),
                    );
                    gtk::AlertDialog::builder()
                        .message("Excluir este destaque e o comentário?")
                        .buttons(["Cancelar", "Excluir"])
                        .cancel_button(0)
                        .default_button(0)
                        .build()
                        .choose(Some(&w), None::<&gio::Cancellable>, move |choice| {
                            if choice != Ok(1)
                                || !next.library().is_some_and(|l| Arc::ptr_eq(&lib, &l))
                            {
                                return;
                            }
                            let a = next.clone();
                            next.background(async move {
                                match gio::spawn_blocking(move || lib.revise_annotation(&old, None))
                                    .await
                                {
                                    Ok(Ok(())) => go(t, offset),
                                    Ok(Err(e)) => a.fail(e.message()),
                                    Err(_) => a.fail("Falha ao excluir.".into()),
                                }
                            });
                        });
                }
            }));
            rows.append(&actions);
            rows.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        body.append(
            &gtk::ScrolledWindow::builder()
                .vexpand(true)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&rows)
                .build(),
        );
        w.set_child(Some(&body));
        w.present();
    });
}
