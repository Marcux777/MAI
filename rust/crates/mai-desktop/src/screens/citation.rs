use crate::{
    app::App,
    widgets::{button, hbox, label, vbox},
};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use mai_app::citation::STYLES;
use std::{rc::Rc, sync::Arc};

pub(super) fn open(app: &Rc<App>, ids: Vec<i64>) {
    if !(1..=50).contains(&ids.len()) {
        return app.fail("Selecione de 1 a 50 edições.".into());
    }
    let Some(lib) = app.library() else { return };
    let w = gtk::Window::builder()
        .title("Citação e bibliografia")
        .transient_for(app.window())
        .destroy_with_parent(true)
        .modal(true)
        .default_width(690)
        .default_height(510)
        .build();
    w.set_widget_name("cite-window");
    let body = vbox(12);
    body.set_margin_top(18);
    body.set_margin_bottom(18);
    body.set_margin_start(18);
    body.set_margin_end(18);
    w.set_child(Some(&body));
    let line = hbox(8);
    let styles = gtk::DropDown::from_strings(&STYLES.map(|(label, _)| label));
    styles.set_widget_name("cite-style");
    styles.set_hexpand(true);
    line.append(&styles);
    body.append(&line);
    let desc = label(
        &format!(
            "{} edições na ordem de seleção. Confira os dados. URLs com parâmetros, fragmentos ou @ são omitidas.",
            ids.len()
        ),
        &["muted"],
    );
    body.append(&desc);
    let error = label("", &["error"]);
    error.set_visible(false);
    error.set_widget_name("cite-error");
    body.append(&error);
    let out = vbox(12);
    body.append(
        &gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&out)
            .build(),
    );
    let dirty = out.clone();
    styles.connect_selected_notify(move |_| {
        while let Some(c) = dirty.first_child() {
            dirty.remove(&c)
        }
    });
    let (weak, a) = (w.downgrade(), app.clone());
    let generate = button("Gerar", &["primary"], move || {
        let Some(w) = weak.upgrade() else { return };
        if !a.library().is_some_and(|v| Arc::ptr_eq(&lib, &v)) {
            w.close();
            return;
        }
        w.set_sensitive(false);
        error.set_visible(false);
        while let Some(c) = out.first_child() {
            out.remove(&c)
        }
        let (ids, source, style, folder, error, out) = (
            ids.clone(),
            lib.clone(),
            styles.selected() as usize,
            a.environment.dirs.data.join("csl"),
            error.clone(),
            out.clone(),
        );
        let (next, expected) = (a.clone(), lib.clone());
        a.background(async move {
            let result = gio::spawn_blocking(move || source.cite(&ids, style, &folder)).await;
            w.set_sensitive(true);
            if !w.is_visible() || !next.library().is_some_and(|v| Arc::ptr_eq(&expected, &v)) {
                w.close();
                return;
            }
            let (cite, bib) = match result {
                Ok(Ok(pair)) => pair,
                Ok(Err(e)) => {
                    error.set_visible(true);
                    return error.set_text(&e.message());
                }
                Err(_) => {
                    error.set_visible(true);
                    return error.set_text("Falha ao gerar citação.");
                }
            };
            for (title, name, text) in [
                ("Citação", "cite-text", cite),
                ("Bibliografia", "cite-bib", bib),
            ] {
                let heading = hbox(8);
                let title = label(title, &["strong"]);
                title.set_hexpand(true);
                heading.append(&title);
                let value = label(&text, &[]);
                value.set_widget_name(name);
                value.set_selectable(true);
                let clipboard = w.clipboard();
                heading.append(&button("Copiar", &["chip"], move || {
                    clipboard.set_text(&text)
                }));
                out.append(&heading);
                out.append(&value);
            }
        });
    });
    generate.set_widget_name("cite-generate");
    line.append(&generate);
    w.present();
}
