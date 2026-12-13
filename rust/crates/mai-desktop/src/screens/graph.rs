use crate::{
    app::App,
    widgets::{button, close_on_escape, hbox, label, text_menu, vbox},
};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use mai_app::{annotations::Annotation, graph::{KINDS, RELATIONS_PAGE}};
use std::{rc::Rc, sync::Arc};
fn dialog(parent: &gtk::Window, title: &str) -> (gtk::Window, gtk::Box) {
    let w = gtk::Window::builder()
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .title(title)
        .default_width(680)
        .build();
    w.add_css_class("mai");
    close_on_escape(&w);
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
        .map(|b| (b.id, format!("#{} · {}", b.id, b.title)))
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
    kind.update_property(&[gtk::accessible::Property::Label("Tipo de relação")]);
    body.append(&kind);
    let target = text_menu(
        &entries.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(),
        true,
    );
    target.set_widget_name("relation-target");
    target.update_property(&[gtk::accessible::Property::Label("Obra relacionada")]);
    target.set_tooltip_text(Some("Pesquise por título ou número da obra"));
    body.append(&target);
    let error = label("", &["error"]);
    error.set_visible(false);
    error.connect_label_notify(|label| label.set_visible(!label.text().is_empty()));
    for menu in [&kind, &target] {
        let message = error.clone();
        menu.connect_selected_notify(move |_| message.set_text(""));
    }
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
        if !w.is_visible() || !w.is_sensitive() {
            return;
        }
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
            let expected = lib.clone();
            let result =
                gio::spawn_blocking(move || lib.link_evidence(source, dest, &id, kind, false))
                    .await;
            if !w.is_visible() || !a.library().is_some_and(|v| Arc::ptr_eq(&v, &expected)) {
                w.close();
                return;
            }
            w.set_sensitive(true);
            w.set_deletable(true);
            match result {
                Ok(Ok(())) => {
                    w.close();
                    if let Some(matrix) = p.upgrade() {
                        let parent = matrix.transient_for();
                        matrix.close();
                        if let Some(parent) = parent {
                            open_in(&a, &parent, source, 0);
                        }
                    }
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
    open_in(app, app.window(), id, offset)
}

fn visit(app: &Rc<App>, graph: &gtk::Window, id: i64) {
    let parent = graph.transient_for();
    graph.close();
    if let Some(reader) = parent.filter(|w| w != app.window()) {
        // A janela do leitor sempre fica à frente da principal. Preserve as abas para a volta.
        reader.set_visible(false);
        app.resume_reader.set_tooltip_text(reader.title().as_deref());
        app.resume_reader.set_visible(true);
    }
    app.go(mai_desktop_core::Screen::Book(id));
    app.window().present();
}

fn open_in(app: &Rc<App>, parent: &gtk::Window, id: i64, offset: usize) {
    let Some(lib) = app.library() else { return };
    let parent = parent.downgrade();
    let a = app.clone();
    app.background(async move {
        let source = lib.clone();
        let result = gio::spawn_blocking(move || {
            Ok::<_, mai_app::AppError>((source.detail(id)?.title, source.relation_page(id, offset)?))
        })
        .await;
        if !a.library().is_some_and(|v| Arc::ptr_eq(&v, &lib)) {
            return;
        }
        let (title, (edges, more)) = match result {
            Ok(Ok(data)) => data,
            Ok(Err(e)) => return a.fail(e.message()),
            Err(_) => return a.fail("Falha ao abrir relações.".into()),
        };
        let Some(parent) = parent.upgrade().filter(|w| w.is_visible()) else {
            return;
        };
        if offset > 0 && edges.is_empty() {
            return open_in(&a, &parent, id, 0);
        }
        let (w, body) = dialog(&parent, "Referências e relações locais");
        w.set_widget_name("graph-window");
        body.append(&label(&title, &["strong"]));
        if edges.is_empty() {
            body.append(&label(
                "Ainda não há relações para esta obra. No fichamento, abra Ações em um destaque e escolha Relacionar.",
                &["muted"],
            ));
        } else {
            w.set_default_height(500);
            body.append(&label("Relações registradas no fichamento.", &["muted"]));
        }
        let rows = vbox(12);
        rows.set_margin_end(10);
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
            let (weak, a, source) = (w.downgrade(), a.clone(), lib.clone());
            let visit = button("Abrir ficha", &["chip"], move || {
                if let Some(w) = weak
                    .upgrade()
                    .filter(|_| a.library().is_some_and(|v| Arc::ptr_eq(&v, &source)))
                {
                    visit(&a, &w, dest);
                }
            });
            visit.set_widget_name("graph-visit");
            visit.update_property(&[gtk::accessible::Property::Label(&format!(
                "Abrir ficha de {}",
                edge.title
            ))]);
            line.append(&visit);
            rows.append(&line);
            rows.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        if rows.first_child().is_some() {
            body.append(
                &gtk::ScrolledWindow::builder()
                    .vexpand(true)
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .child(&rows)
                    .build(),
            );
            rows.set_focusable(true);
            rows.grab_focus();
        }
        let nav = hbox(8);
        let (weak, next) = (w.downgrade(), a.clone());
        let related = button("Trabalhos semelhantes…", &[], move || {
            if let Some(parent) = weak.upgrade() {
                similar(&next, &parent, id)
            }
        });
        related.set_widget_name("similar-open");
        nav.append(&related);
        if more || offset > 0 {
            nav.append(&crate::widgets::tag(&format!("Página {}", 1 + offset / RELATIONS_PAGE), &["muted"]));
        }
        for (name, visible, start) in [
            ("Anterior", offset > 0, offset.saturating_sub(RELATIONS_PAGE)),
            ("Próxima", more, offset + RELATIONS_PAGE),
        ] {
            if visible {
                let (weak, a, parent) = (w.downgrade(), a.clone(), parent.clone());
                nav.append(&button(name, &[], move || {
                    if let Some(w) = weak.upgrade() {
                        w.close();
                        open_in(&a, &parent, id, start)
                    }
                }))
            }
        }
        body.append(&nav);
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
                if a.library().is_some_and(|v| Arc::ptr_eq(&v, &lib)) {
                    if let Some(w) = parent.upgrade() {
                        visit(&a, &w, r.edition_id);
                    }
                }
            }));
            rows.append(&line);
        }
    });
}
