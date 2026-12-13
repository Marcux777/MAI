use crate::{
    app::App,
    widgets::{button, close_on_escape, hbox, label, vbox},
};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use mai_app::citation::STYLES;
use std::rc::Rc;

pub(super) fn open(app: &Rc<App>, ids: Vec<i64>) {
    if !(1..=50).contains(&ids.len()) {
        return app.fail("Selecione de 1 a 50 edições.".into());
    }
    let session = app.session();
    if session.upgrade().is_none() { return; }
    let w = gtk::Window::builder()
        .title("Citação e bibliografia")
        .transient_for(app.window())
        .destroy_with_parent(true)
        .modal(true)
        .default_width(690)
        .default_height(510)
        .build();
    w.set_widget_name("cite-window");
    w.add_css_class("mai");
    close_on_escape(&w);
    let body = vbox(12);
    body.set_margin_top(18);
    body.set_margin_bottom(18);
    body.set_margin_start(18);
    body.set_margin_end(18);
    w.set_child(Some(&body));
    let line = hbox(8);
    let styles = gtk::DropDown::from_strings(&STYLES.map(|(label, _)| label));
    styles.set_widget_name("cite-style");
    styles.update_property(&[gtk::accessible::Property::Label("Estilo de citação")]);
    styles.set_hexpand(true);
    line.append(&styles);
    let status = label("", &["small", "muted"]);
    status.set_widget_name("cite-status");
    status.set_wrap(false);
    status.set_visible(false);
    status.connect_label_notify(|label| label.set_visible(!label.text().is_empty()));
    line.append(&status);
    body.append(&line);
    let desc = label(
        &format!(
            "{}. Confira os dados. URLs com parâmetros, fragmentos ou @ são omitidas.",
            mai_desktop_core::plural(ids.len(), "edição selecionada", "edições na ordem de seleção")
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
    let (message, old_error) = (status.clone(), error.clone());
    styles.connect_selected_notify(move |_| {
        message.set_text("");
        old_error.set_visible(false);
        while let Some(c) = dirty.first_child() {
            dirty.remove(&c)
        }
    });
    let weak = w.downgrade();
    let generate = button("Gerar", &["primary"], move || {
        let Some(w) = weak.upgrade().filter(|w| w.is_visible() && w.is_sensitive()) else { return };
        let Some((a, source)) = session.active() else {
            w.close();
            return;
        };
        w.set_sensitive(false);
        error.set_visible(false);
        status.set_text("Gerando…");
        while let Some(c) = out.first_child() {
            out.remove(&c)
        }
        let (ids, style, folder, error, out) = (
            ids.clone(),
            styles.selected() as usize,
            a.environment.dirs.data.join("csl"),
            error.clone(),
            out.clone(),
        );
        let session = session.clone();
        let status = status.clone();
        a.background(async move {
            let result = gio::spawn_blocking(move || source.cite(&ids, style, &folder)).await;
            status.set_text("");
            w.set_sensitive(true);
            if !w.is_visible() || session.upgrade().is_none() {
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
            for (title, name, text, action) in [
                ("Citação", "cite-text", cite, "Copiar citação"),
                ("Bibliografia", "cite-bib", bib, "Copiar bibliografia"),
            ] {
                let heading = hbox(8);
                let caption = label(title, &["strong"]);
                caption.set_hexpand(true);
                heading.append(&caption);
                let value = label(&text, &[]);
                value.set_widget_name(name);
                value.set_selectable(true);
                let clipboard = w.clipboard();
                let status = status.clone();
                let origin = session.clone();
                let copy = button(action, &["chip"], move || {
                    if origin.upgrade().is_none() { return; }
                    clipboard.set_text(&text);
                    status.set_text(&format!("{title} copiada."));
                });
                copy.set_widget_name(&format!("{name}-copy"));
                heading.append(&copy);
                out.append(&heading);
                out.append(&value);
            }
        });
    });
    generate.set_widget_name("cite-generate");
    line.append(&generate);
    w.present();
}
