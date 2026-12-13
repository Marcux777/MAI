use crate::{
    app::App,
    widgets::{button, hbox, label, vbox},
};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use mai_app::{annotations::Annotation, graph::KINDS};
use std::{rc::Rc, sync::Arc};
fn dialog(parent: &gtk::Window, title: &str) -> (gtk::Window, gtk::Box) {
    let w = gtk::Window::builder()
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .title(title)
        .default_width(680)
        .build();
    let body = vbox(12);
    body.set_margin_top(18);
    body.set_margin_bottom(18);
    body.set_margin_start(18);
    body.set_margin_end(18);
    w.set_child(Some(&body));
    (w, body)
}
pub(super) fn link(app: &Rc<App>, parent: &gtk::Window, note: Annotation) {
    let Some(lib) = app.library() else { return };
    let Some(snapshot) = app.state.borrow().snapshot.clone() else {
        return;
    };
    let entries: Vec<_> = snapshot
        .books
        .iter()
        .filter(|b| b.id != note.edition_id)
        .map(|b| {
            (
                b.id,
                format!(
                    "#{} · {}",
                    b.id,
                    b.title.chars().take(62).collect::<String>()
                ),
            )
        })
        .collect();
    let (w, body) = dialog(parent, "Relacionar com outra obra");
    w.set_widget_name("relation-window");
    body.append(&label(&note.title, &["strong"]));
    let quote = label(&note.quote, &[]);
    quote.set_lines(4);
    quote.set_ellipsize(gtk::pango::EllipsizeMode::End);
    body.append(&quote);
    if entries.is_empty() {
        body.append(&label(
            "Adicione outra obra à biblioteca para relacioná-la.",
            &[],
        ));
        w.present();
        return;
    }
    let kind = gtk::DropDown::from_strings(&KINDS);
    body.append(&kind);
    let target =
        gtk::DropDown::from_strings(&entries.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>());
    target.set_enable_search(true);
    body.append(&target);
    let error = label("", &["error"]);
    body.append(&error);
    let weak = w.downgrade();
    let next = app.clone();
    let parent = parent.downgrade();
    let save = button("Registrar relação", &["primary"], move || {
        let (Some(w), Some((dest, _)), Some(&kind)) = (
            weak.upgrade(),
            entries.get(target.selected() as usize),
            KINDS.get(kind.selected() as usize),
        ) else {
            return;
        };
        if !next.library().is_some_and(|v| Arc::ptr_eq(&v, &lib)) {
            w.close();
            return;
        }
        let (source, dest, id, lib, error, a, p) = (
            note.edition_id,
            *dest,
            note.id.clone(),
            lib.clone(),
            error.clone(),
            next.clone(),
            parent.clone(),
        );
        w.set_sensitive(false);
        w.set_deletable(false);
        next.background(async move {
            let result =
                gio::spawn_blocking(move || lib.link_evidence(source, dest, &id, kind, false))
                    .await;
            w.set_sensitive(true);
            w.set_deletable(true);
            match result {
                Ok(Ok(())) => {
                    w.close();
                    if let Some(parent) = p.upgrade() {
                        parent.close()
                    }
                    open(&a, source, 0)
                }
                Ok(Err(e)) => error.set_text(&e.message()),
                Err(_) => error.set_text("Falha ao vincular."),
            }
        });
    });
    save.set_widget_name("relation-save");
    body.append(&save);
    w.present();
}
pub(super) fn open(app: &Rc<App>, id: i64, offset: usize) {
    let Some(lib) = app.library() else { return };
    let a = app.clone();
    app.background(async move {
        let source = lib.clone();
        let result = gio::spawn_blocking(move || {
            Ok::<_, mai_app::AppError>((source.detail(id)?.title, source.relations(id, offset)?))
        })
        .await;
        if !a.library().is_some_and(|v| Arc::ptr_eq(&v, &lib)) {
            return;
        }
        let (title, edges) = match result {
            Ok(Ok(data)) => data,
            Ok(Err(e)) => return a.fail(e.message()),
            Err(_) => return a.fail("Falha ao abrir relações.".into()),
        };
        let (w, body) = dialog(a.window(), "Referências e relações locais");
        w.set_widget_name("graph-window");
        w.set_default_height(500);
        body.append(&label(&title, &["strong"]));
        body.append(&label(
            "Relações registradas a partir de destaques no fichamento.",
            &["muted"],
        ));
        let rows = vbox(12);
        let count = edges.len();
        if edges.is_empty() {
            rows.append(&label("Nenhuma relação nesta página.", &[]))
        }
        for edge in edges {
            let outgoing = edge.source == id;
            let dest = if outgoing { edge.target } else { edge.source };
            let text = if outgoing {
                format!("Esta obra {} → {}", edge.kind, edge.title)
            } else {
                format!("{} {} → esta obra", edge.title, edge.kind)
            };
            let heading = label(&text, &["strong"]);
            heading.set_widget_name("graph-edge");
            rows.append(&heading);
            let quote = label(&edge.quote, &[]);
            quote.set_selectable(true);
            rows.append(&quote);
            let line = hbox(8);
            let who = |role: &str| if role == "agent" { "IA" } else { "pessoa" };
            let info = label(
                &format!(
                    "Fonte #{} · unidade {} · {}\nDestaque de {} · análise de {} · relação de {}",
                    edge.source,
                    edge.unit,
                    edge.field,
                    who(&edge.creator),
                    who(&edge.analyst),
                    who(&edge.origin)
                ),
                &["muted"],
            );
            info.set_hexpand(true);
            line.append(&info);
            let (weak, a) = (w.downgrade(), a.clone());
            let visit = button("Abrir outra ficha", &["chip"], move || {
                if let Some(w) = weak.upgrade() {
                    w.close();
                    a.go(mai_desktop_core::Screen::Book(dest))
                }
            });
            line.append(&visit);
            rows.append(&line);
            rows.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        body.append(
            &gtk::ScrolledWindow::builder()
                .vexpand(true)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&rows)
                .build(),
        );
        let nav = hbox(8);
        let (weak, next) = (w.downgrade(), a.clone());
        let related = button("Trabalhos semelhantes…", &[], move || {
            if let Some(parent) = weak.upgrade() {
                similar(&next, &parent, id)
            }
        });
        related.set_widget_name("similar-open");
        nav.append(&related);
        for (name, visible, start) in [
            ("Anterior", offset > 0, offset.saturating_sub(20)),
            ("Próxima", count == 20, offset + 20),
        ] {
            if visible {
                let (weak, a) = (w.downgrade(), a.clone());
                nav.append(&button(name, &[], move || {
                    if let Some(w) = weak.upgrade() {
                        w.close();
                        open(&a, id, start)
                    }
                }))
            }
        }
        body.append(&nav);
        rows.set_focusable(true);
        rows.grab_focus();
        w.present();
    });
}

fn similar(app: &Rc<App>, parent: &gtk::Window, id: i64) {
    let Some(lib) = app.library() else { return };
    let (w, body) = dialog(parent, "Trabalhos semelhantes");
    w.set_widget_name("similar-window");
    w.set_default_height(480);
    let info = label("Comparando referências locais…", &["muted"]);
    body.append(&info);
    let rows = vbox(10);
    body.append(
        &gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&rows)
            .build(),
    );
    w.present();
    let a = app.clone();
    let parent = parent.downgrade();
    app.background(async move {
        let source = lib.clone();
        let result = gio::spawn_blocking(move || source.similar(id)).await;
        if !w.is_visible() || !a.library().is_some_and(|v| Arc::ptr_eq(&v, &lib)) {
            w.close();
            return;
        }
        let result = match result {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => return info.set_text(&e.message()),
            Err(_) => return info.set_text("Não foi possível comparar as obras."),
        };
        let describe = |fields: &[&str]| {
            fields
                .iter()
                .map(|f| match *f {
                    "title" => "título",
                    "keyword" => "palavras-chave",
                    _ => "resumo",
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        info.set_text(&format!(
            "{} · Consulta por {}. A similaridade depende do acervo e não comprova uma citação.",
            result.model,
            describe(&result.fields)
        ));
        info.set_widget_name("similar-ready");
        if result.neighbors.is_empty() {
            rows.append(&label(
                "Nenhuma edição atingiu a similaridade mínima de 0,25.",
                &[],
            ))
        }
        for r in result.neighbors {
            rows.append(&label(
                &format!("#{} · {}", r.edition_id, r.title),
                &["strong"],
            ));
            let line = hbox(8);
            let score = label(
                &format!("Cosseno {:.2} · {}", r.score, describe(&r.fields)),
                &["muted"],
            );
            score.set_hexpand(true);
            line.append(&score);
            let (a, parent, lib) = (a.clone(), parent.clone(), lib.clone());
            line.append(&button("Abrir ficha", &["chip"], move || {
                if let Some(w) = parent.upgrade() {
                    w.close();
                }
                if a.library().is_some_and(|v| Arc::ptr_eq(&v, &lib)) {
                    a.go(mai_desktop_core::Screen::Book(r.edition_id))
                }
            }));
            rows.append(&line);
        }
    });
}
