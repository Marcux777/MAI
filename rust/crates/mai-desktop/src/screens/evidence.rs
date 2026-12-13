use crate::{
    app::App,
    widgets::{button, close_on_escape, hbox, label, menu_entry, tag, vbox},
};
use gtk::{gio, pango, prelude::*};
use gtk4 as gtk;
use mai_app::{
    annotations::{Annotation, Selection, COLORS, EVIDENCE_PAGE, EVIDENCE_TERM_BYTES, FIELDS},
    reader::Document,
};
use std::{rc::Rc, sync::Arc};
fn background(color: &str) -> &'static str {
    match color {
        "blue" => "#83c0ff",
        "green" => "#7fdaa0",
        "pink" => "#ffa7c6",
        _ => "#ffd866",
    }
}

// Só a marca do trecho muda. Não recarregar o PDF nem perder a posição na página.
fn update_color(app: &App, id: &str, next: Option<&str>) {
    for weak in app.reader_tags.borrow().iter() {
        let Some(table) = weak.upgrade() else { continue };
        let Some(tag) = table.lookup(id) else { continue };
        if let Some(color) = next {
            tag.set_background(Some(background(color)));
        } else {
            table.remove(&tag);
        }
    }
}

pub(super) fn colors(app: &App, buffer: &gtk::TextBuffer, raw: &str, notes: &[Annotation]) {
    let mut tables = app.reader_tags.borrow_mut();
    tables.retain(|weak| weak.upgrade().is_some());
    if notes.is_empty() {
        return;
    }
    tables.push(buffer.tag_table().downgrade());
    drop(tables);
    // page_notes verifica as fronteiras UTF-8. O GTK usa caracteres. Conte cada intervalo só uma vez.
    let mut points = std::collections::BTreeMap::new();
    for a in notes {
        points.insert(a.start_byte, 0);
        points.insert(a.start_byte + a.quote.len(), 0);
    }
    let (mut previous, mut count) = (0, 0);
    for (&byte, offset) in &mut points {
        count += raw[previous..byte].chars().count() as i32;
        *offset = count;
        previous = byte;
    }
    for a in notes {
        let color = gtk::TextTag::builder()
            .name(&a.id)
            .background(background(&a.color))
            .foreground("black")
            .build();
        buffer.tag_table().add(&color);
        buffer.apply_tag(
            &color,
            &buffer.iter_at_offset(points[&a.start_byte]),
            &buffer.iter_at_offset(points[&(a.start_byte + a.quote.len())]),
        );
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
    w.add_css_class("mai");
    let body = frame();
    let bar = hbox(8);
    let color = gtk::DropDown::from_strings(&["Amarelo", "Verde", "Azul", "Rosa"]);
    let field = gtk::DropDown::from_strings(&FIELDS);
    color.update_property(&[gtk::accessible::Property::Label("Cor do destaque")]);
    color.set_widget_name("highlight-color");
    field.update_property(&[gtk::accessible::Property::Label("Campo de análise")]);
    field.set_widget_name("highlight-field");
    let comment = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(10)
        .right_margin(10)
        .top_margin(10)
        .bottom_margin(10)
        .build();
    comment.update_property(&[gtk::accessible::Property::Label("Comentário privado")]);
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
    error.set_widget_name("highlight-error");
    error.set_visible(false);
    error.connect_label_notify(|label| label.set_visible(!label.text().is_empty()));
    body.append(&error);
    let save = gtk::Button::with_label("Salvar destaque");
    save.add_css_class("primary");
    let buffer = comment.buffer();
    let fresh = matches!(&target, Target::New(..));
    let rule = if fresh {
        super::draft::SaveWhen::Selection
    } else {
        super::draft::SaveWhen::Changed
    };
    let draft = super::draft::Draft::new(&w, &save, rule, {
        let (color, field, buffer) = (color.clone(), field.clone(), buffer.clone());
        let original = (
            color.selected(),
            field.selected(),
            buffer.text(&buffer.start_iter(), &buffer.end_iter(), true),
        );
        move || {
            color.selected() != original.0
                || (fresh && field.selected() != original.1)
                || buffer.text(&buffer.start_iter(), &buffer.end_iter(), true) != original.2
        }
    });
    color.connect_selected_notify(draft.listener());
    field.connect_selected_notify(draft.listener());
    buffer.connect_changed(draft.listener());
    let a = app.clone();
    let done = Rc::new(done);
    save.connect_clicked(move |_| {
        if !draft.begin() {
            return;
        }
        if !a.library().is_some_and(|l| Arc::ptr_eq(&l, &lib)) {
            draft.finish(false);
            error.set_text("O acervo mudou. Copie suas alterações antes de fechar.");
            return;
        }
        let buffer = comment.buffer();
        let note = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), true)
            .to_string();
        let color = COLORS[color.selected() as usize];
        let field = FIELDS[field.selected() as usize];
        let (lib, target, done, error) = (lib.clone(), target.clone(), done.clone(), error.clone());
        let (draft, next, source) = (draft.clone(), a.clone(), lib.clone());
        a.background(async move {
            let revised = match &target {
                Target::Existing(old) => Some(old.id.clone()),
                Target::New(..) => None,
            };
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
            let message = match result {
                Ok(Ok(())) => {
                    draft.finish(true);
                    if next.library().is_some_and(|l| Arc::ptr_eq(&l, &source)) {
                        if let Some(id) = revised {
                            update_color(&next, &id, Some(color));
                        }
                        done();
                    }
                    return;
                }
                Ok(Err(e)) => e.message(),
                Err(_) => "Falha ao salvar.".into(),
            };
            draft.finish(false);
            error.set_text(&message);
        });
    });
    save.set_widget_name("highlight-save");
    body.append(&save);
    w.set_child(Some(&body));
    w.present();
}
pub(super) fn matrix(app: &Rc<App>, ids: Vec<i64>, term: String, offset: usize) {
    matrix_in(app, app.window(), ids, term, offset)
}

pub(super) fn matrix_in(
    app: &Rc<App>,
    parent: &gtk::Window,
    ids: Vec<i64>,
    term: String,
    offset: usize,
) {
    let Some(lib) = app.library() else { return };
    let parent = parent.downgrade();
    let a = app.clone();
    let (sources, filter) = (ids.clone(), term.clone());
    app.background(async move {
        let source = lib.clone();
        let result = gio::spawn_blocking(move || source.evidence_page(&sources, &filter, offset)).await;
        if !a.library().is_some_and(|l| Arc::ptr_eq(&l, &lib)) {
            return;
        }
        let (items, more) = match result {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => return a.fail(e.message()),
            Err(_) => return a.fail("Falha ao consultar as evidências.".into()),
        };
        let Some(parent) = parent.upgrade().filter(|w| w.is_visible()) else {
            return;
        };
        if items.is_empty() && offset > 0 {
            // Uma edição ou remoção pode eliminar o último resultado da página.
            return matrix_in(&a, &parent, ids, term, 0);
        }
        let empty = items.is_empty() && term.is_empty();
        let w = gtk::Window::builder()
            .title("Fichamento · Matriz de evidências")
            .transient_for(&parent)
            .modal(true)
            .destroy_with_parent(true)
            .default_width(if empty { 460 } else { 800 })
            .default_height(if empty { -1 } else { 580 })
            .build();
        w.set_widget_name("matrix-window");
        super::draft::protect_parent(&w);
        w.add_css_class("mai");
        close_on_escape(&w);
        let body = frame();
        if empty {
            body.append(&label("Ainda não há destaques nesta seleção.", &["strong"]));
            body.append(&label(
                "Abra um anexo em “Ler na MAI”. Selecione um trecho no texto e clique em “Destacar seleção”.",
                &["muted"],
            ));
            w.set_child(Some(&body));
            w.present();
            return;
        }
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
                if let Some(w) = weak.upgrade().filter(|w| w.is_visible()) {
                    w.close();
                    matrix_in(&a, &parent, ids.clone(), term, offset)
                }
            }
        });
        let go = reopen.clone();
        let entry = search.downgrade();
        let submit = button("Buscar", &[], move || {
            if let Some(entry) = entry.upgrade() {
                go(entry.text().trim().to_owned(), 0)
            }
        });
        search.set_widget_name("matrix-search");
        search.update_property(&[gtk::accessible::Property::Label("Pesquisar no fichamento")]);
        submit.set_widget_name("matrix-submit");
        submit.set_sensitive(false);
        bar.append(&submit);
        let enter = submit.clone();
        search.connect_activate(move |_| {
            if enter.is_sensitive() {
                enter.emit_clicked();
            }
        });
        if !term.is_empty() {
            let go = reopen.clone();
            let clear = button("Limpar", &[], move || go(String::new(), 0));
            clear.set_widget_name("matrix-clear");
            bar.append(&clear);
        }
        let pages = hbox(8);
        if more || offset > 0 {
            pages.append(&tag(&format!("Página {}", 1 + offset / EVIDENCE_PAGE), &["muted"]));
        }
        for (name, enabled, pos) in [
            ("Anterior", offset > 0, offset.saturating_sub(EVIDENCE_PAGE)),
            ("Próxima", more, offset + EVIDENCE_PAGE),
        ] {
            if enabled {
                let go = reopen.clone();
                let t = term.clone();
                pages.append(&button(name, &[], move || go(t.clone(), pos)))
            }
        }
        bar.append(&pages);
        body.append(&bar);
        let hint = label("", &["muted"]);
        hint.set_visible(false);
        body.append(&hint);
        let rows = vbox(12);
        if items.is_empty() {
            rows.append(&label("Nenhum destaque corresponde à busca. Tente outro termo ou clique em Limpar.", &["muted"]))
        }
        let after_delete = if items.len() == 1 { offset.saturating_sub(EVIDENCE_PAGE) } else { offset };
        for item in items {
            let row = vbox(5);
            let header = hbox(8);
            let title = label(
                &format!(
                    "{} · {} · unidade {} · {}",
                    item.title,
                    item.field,
                    item.unit,
                    if item.creator == "agent" { "destaque de IA" } else { "destaque manual" }
                ),
                &["strong"],
            );
            title.set_hexpand(true);
            header.append(&title);
            row.append(&header);
            let quote = label(&item.quote, &[]);
            quote.set_widget_name("matrix-quote");
            quote.set_selectable(true);
            row.append(&quote);
            if !item.comment.is_empty() {
                let origin = if item.analyst == "agent" { "Comentário de IA" } else { "Comentário manual" };
                let note = label(&format!("{origin} · {}", item.comment), &["muted"]);
                note.set_selectable(true);
                row.append(&note);
            }
            if item.linked {
                let (a, weak, old) = (a.clone(), w.downgrade(), item.clone());
                let open = button("Abrir no leitor", &["chip"], move || {
                    if let Some(w) = weak.upgrade() {
                        w.close();
                        super::reader::follow(&a, old.clone())
                    }
                });
                open.set_tooltip_text(Some("Conferir o trecho no anexo e abrir no leitor"));
                header.append(&open);
            } else {
                header.append(&tag("Sem vínculo", &["muted"]))
            }
            let popover = gtk::Popover::new();
            let actions = vbox(4);
            popover.set_child(Some(&actions));
            let menu = gtk::MenuButton::builder().label("Ações").popover(&popover).valign(gtk::Align::Center).build();
            menu.set_widget_name("matrix-actions");
            menu.update_property(&[
                gtk::accessible::Property::Label(&format!(
                    "Ações do destaque de {} em {}, unidade {}", item.field, item.title, item.unit
                )),
                gtk::accessible::Property::Description("Editar, relacionar ou excluir este destaque"),
            ]);
            header.append(&menu);
            let (next, weak, old, go, t) = (
                a.clone(),
                w.downgrade(),
                item.clone(),
                reopen.clone(),
                term.clone(),
            );
            actions.append(&menu_entry(&popover, "matrix-edit", "Editar…", move || {
                if let Some(w) = weak.upgrade() {
                    let (go, t) = (go.clone(), t.clone());
                    edit(&next, &w, Target::Existing(old.clone()), move || {
                        go(t.clone(), offset)
                    })
                }
            }));
            let (next, weak, source) = (a.clone(), w.downgrade(), item.clone());
            actions.append(&menu_entry(&popover, "matrix-link", "Relacionar…", move || {
                if let Some(w) = weak.upgrade() {
                    super::graph::link(&next, &w, source.clone())
                }
            }));
            let (next, weak, go, t, lib) = (
                a.clone(),
                w.downgrade(),
                reopen.clone(),
                term.clone(),
                lib.clone(),
            );
            actions.append(&menu_entry(&popover, "matrix-delete", "Excluir…", move || {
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
                                let (source, id) = (lib.clone(), old.id.clone());
                                match gio::spawn_blocking(move || lib.revise_annotation(&old, None))
                                    .await
                                {
                                    Ok(Ok(())) => {
                                        if a.library().is_some_and(|l| Arc::ptr_eq(&l, &source)) {
                                            update_color(&a, &id, None);
                                            go(t, after_delete);
                                        }
                                    }
                                    Ok(Err(e)) => a.fail(e.message()),
                                    Err(_) => a.fail("Falha ao excluir.".into()),
                                }
                            });
                        });
                }
            }));
            rows.append(&row);
            rows.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        let results = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&rows)
            .build();
        body.append(&results);
        search.connect_changed(move |entry| {
            let text = entry.text();
            let dirty = text.trim() != term;
            let long = text.trim().len() > EVIDENCE_TERM_BYTES;
            submit.set_sensitive(dirty && !long);
            pages.set_visible(!dirty);
            results.set_visible(!dirty);
            hint.set_visible(dirty);
            if long {
                hint.set_text(&format!("Reduza a busca para até {EVIDENCE_TERM_BYTES} bytes. Alguns caracteres ocupam mais de um byte."));
            } else {
                hint.set_text("Pressione Enter ou clique em Buscar para atualizar os destaques.");
            }
        });
        w.set_child(Some(&body));
        w.present();
    });
}
