use crate::{
    app::App,
    widgets::{button, hbox, label, vbox},
};
use gtk::{gdk, gio, glib, prelude::*};
use gtk4 as gtk;
use mai_app::{
    annotations::{Annotation, AnnotationLink},
    reader::{Document, View},
    Library,
};
use std::{cell::Cell, rc::Rc, sync::Arc};

pub(super) fn open(app: &Rc<App>, edition: i64, id: i64, target: Option<u32>) {
    load(app, edition, id, target, None);
}
pub(super) fn follow(app: &Rc<App>, note: Annotation) {
    load(
        app,
        note.edition_id,
        note.file_id,
        Some(note.unit),
        Some(note),
    )
}
fn load(app: &Rc<App>, edition: i64, id: i64, target: Option<u32>, note: Option<Annotation>) {
    let Some(lib) = app.library() else { return };
    let a = app.clone();
    app.background(async move {
        let source = lib.clone();
        let result = gio::spawn_blocking(move || source.document(edition, id)).await;
        if !a.library().is_some_and(|l| Arc::ptr_eq(&lib, &l)) {
            return;
        }
        let doc = match result {
            Ok(Ok(doc)) => Arc::new(doc),
            Ok(Err(e)) => return a.fail(e.message()),
            Err(_) => return a.fail("Falha na abertura do anexo.".into()),
        };
        if note.is_some_and(|a| !a.verify(&doc)) {
            return a.fail("O trecho não corresponde mais ao anexo.".into());
        }
        let window = a
            .reader
            .upgrade()
            .filter(|w| w.is_visible())
            .unwrap_or_else(|| {
                let w = gtk::Window::builder()
                    .title("Leitor da MAI")
                    .transient_for(a.window())
                    .destroy_with_parent(true)
                    .default_width(960)
                    .default_height(760)
                    .build();
                w.set_widget_name("reader-window");
                let tabs = gtk::Notebook::builder().scrollable(true).build();
                w.set_child(Some(&tabs));
                a.reader.set(Some(&w));
                w
            });
        let Some(tabs) = window.child().and_downcast::<gtk::Notebook>() else {
            return;
        };
        let key = format!("reader-{id}");
        for i in 0..tabs.n_pages() {
            if tabs
                .nth_page(Some(i))
                .is_some_and(|p| p.widget_name() == key)
            {
                tabs.remove_page(Some(i));
                break;
            }
        }
        let page = vbox(12);
        page.set_widget_name(&key);
        page.set_margin_top(14);
        page.set_margin_bottom(14);
        page.set_margin_start(18);
        page.set_margin_end(18);
        let tab = hbox(6);
        let name = label(&doc.title, &["strong"]);
        name.set_width_chars(22);
        name.set_max_width_chars(26);
        name.set_wrap(false);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.set_tooltip_text(Some(&doc.title));
        tab.append(&name);
        let weak = tabs.downgrade();
        let child = page.downgrade();
        tab.append(&button("×", &["chip"], move || {
            if let (Some(t), Some(p)) = (weak.upgrade(), child.upgrade()) {
                if let Some(i) = t.page_num(&p) {
                    t.remove_page(Some(i))
                }
                if t.n_pages() == 0 {
                    if let Some(w) = t.root().and_downcast::<gtk::Window>() {
                        w.close()
                    }
                }
            }
        }));
        let pos = tabs.append_page(&page, Some(&tab));
        tabs.set_current_page(Some(pos));
        window.present();
        let unit = target.unwrap_or(doc.position);
        let session = Rc::new(Session {
            app: a,
            lib,
            doc,
            body: page.downgrade(),
            zoom: Cell::new(100),
        });
        session.show(unit, None, None);
    });
}
struct Session {
    app: Rc<App>,
    lib: Arc<Library>,
    doc: Arc<Document>,
    body: glib::WeakRef<gtk::Box>,
    zoom: Cell<i32>,
}
impl Session {
    fn show(self: &Rc<Self>, unit: u32, mark: Option<bool>, ocr: Option<&'static str>) {
        let Some(body) = self.body.upgrade() else {
            return;
        };
        if !body.is_sensitive() {
            return;
        }
        body.set_sensitive(false);
        let u = self.clone();
        let lib = self.lib.clone();
        let doc = self.doc.clone();
        self.app.background(async move {
            let result = gio::spawn_blocking(move || {
                let view = lib.read_unit(&doc, unit, mark, ocr)?;
                let notes = lib.page_notes(&doc, unit)?;
                Ok::<_, mai_app::AppError>((view, notes))
            })
            .await;
            let Some(body) = u.body.upgrade() else { return };
            if body.root().is_none() {
                return;
            }
            if !u.app.library().is_some_and(|v| Arc::ptr_eq(&u.lib, &v)) {
                return;
            }
            body.set_sensitive(true);
            match result {
                Ok(Ok((view, notes))) => u.paint(&body, unit, view, notes),
                err => {
                    let msg = match err {
                        Ok(Err(e)) => e.message(),
                        _ => "Falha no leitor.".into(),
                    };
                    if let Some(w) = body.root().and_downcast::<gtk::Window>() {
                        gtk::AlertDialog::builder()
                            .message(msg)
                            .build()
                            .show(Some(&w))
                    }
                }
            }
        });
    }
    fn paint(self: &Rc<Self>, body: &gtk::Box, n: u32, view: View, notes: Vec<Annotation>) {
        while let Some(child) = body.first_child() {
            body.remove(&child)
        }
        let line = hbox(8);
        let contents = self.doc.contents();
        let menu =
            gtk::DropDown::from_strings(&contents.iter().map(String::as_str).collect::<Vec<_>>());
        menu.set_selected(n - 1);
        menu.set_tooltip_text(Some("Sumário por unidade de leitura"));
        menu.set_enable_search(true);
        let u = self.clone();
        menu.connect_selected_notify(move |m| {
            if m.selected() != gtk::INVALID_LIST_POSITION {
                u.show(m.selected() + 1, None, None)
            }
        });
        line.append(&menu);
        let marks = gtk::StringList::new(&["Marcadores"]);
        for i in &view.marks {
            marks.append(&format!("Ir para {i}"))
        }
        let marked = view.marks.contains(&n);
        let list = gtk::DropDown::new(Some(marks), None::<gtk::Expression>);
        let u = self.clone();
        list.connect_selected_notify(move |m| {
            if let Some(i) = view.marks.get(m.selected().wrapping_sub(1) as usize) {
                u.show(*i, None, None)
            }
        });
        line.append(&list);
        let u = self.clone();
        let mark = button(
            if marked { "Desmarcar" } else { "Marcar" },
            &["chip"],
            move || u.show(n, Some(!marked), None),
        );
        mark.set_widget_name("reader-mark");
        line.append(&mark);
        body.append(&line);
        let controls = hbox(8);
        for (title, id, dest) in [
            ("Anterior", "reader-prev", n - 1),
            ("Próxima", "reader-next", n + 1),
        ] {
            let u = self.clone();
            let b = button(title, &[], move || u.show(dest, None, None));
            b.set_widget_name(id);
            b.set_sensitive(self.doc.text(dest).is_some());
            controls.append(&b)
        }
        let counter = label(&format!("{n} / {}", contents.len()), &["strong"]);
        counter.set_wrap(false);
        controls.append(&counter);
        let text = label(
            view.recognized
                .as_deref()
                .or_else(|| self.doc.text(n))
                .unwrap_or(""),
            &[],
        );
        text.set_selectable(true);
        text.set_widget_name("reader-text");
        text.set_valign(gtk::Align::Start);
        let picture = gtk::Picture::new();
        let zoom = label("", &["muted"]);
        zoom.set_wrap(false);
        let recognized = view.recognized.is_some();
        let has_notes = !notes.is_empty();
        let update = Rc::new({
            let u = self.clone();
            let z = zoom.clone();
            let picture = picture.clone();
            let text = text.clone();
            move |delta: i32| {
                let value = (u.zoom.get() + delta).clamp(50, 250);
                u.zoom.set(value);
                z.set_text(&format!("{value}%"));
                let attrs = gtk::pango::AttrList::new();
                attrs.insert(gtk::pango::AttrFloat::new_scale(value as f64 / 100.0));
                if !recognized {
                    super::evidence::colors(&attrs, &notes)
                }
                text.set_attributes(Some(&attrs));
                if let Some(p) = picture.paintable() {
                    let width = 7 * value;
                    picture.set_size_request(
                        width,
                        width * p.intrinsic_height() / p.intrinsic_width().max(1),
                    )
                }
            }
        });
        for (name, step) in [("−", -10), ("+", 10)] {
            let update = update.clone();
            controls.append(&button(name, &["chip"], move || update(step)))
        }
        controls.append(&zoom);
        let stack = gtk::Stack::new();
        stack.set_widget_name("reader-stack");
        let scroll = |child: &gtk::Widget| {
            gtk::ScrolledWindow::builder()
                .vexpand(true)
                .child(child)
                .build()
        };
        let page = scroll(text.upcast_ref());
        page.set_hscrollbar_policy(gtk::PolicyType::Never);
        stack.add_titled(
            &page,
            Some("text"),
            if view.recognized.is_some() {
                "Texto por OCR"
            } else {
                "Texto"
            },
        );
        if let Some(png) = view.png {
            if let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(png)) {
                picture.set_paintable(Some(&texture));
                picture.set_halign(gtk::Align::Center);
                picture.set_valign(gtk::Align::Start);
                stack.add_titled(&scroll(picture.upcast_ref()), Some("pdf"), "Original");
                if view.recognized.is_none() && !has_notes {
                    stack.set_visible_child_name("pdf")
                }
            }
            controls.append(&gtk::StackSwitcher::builder().stack(&stack).build());
            let language = gtk::DropDown::from_strings(&["PT", "EN"]);
            controls.append(&language);
            let u = self.clone();
            let b = button("OCR", &[], move || {
                u.show(
                    n,
                    None,
                    Some(if language.selected() == 0 {
                        "por"
                    } else {
                        "eng"
                    }),
                )
            });
            b.set_widget_name("reader-ocr");
            b.set_tooltip_text(Some("Reconhecer o texto desta página localmente"));
            controls.append(&b);
        }
        update(0);
        body.append(&controls);
        body.append(&stack);
        let tools = hbox(8);
        if !recognized {
            let u = self.clone();
            let weak = body.downgrade();
            let add = button("Destacar seleção…", &["chip"], move || {
                let Some(w) = weak
                    .upgrade()
                    .and_then(|b| b.root())
                    .and_downcast::<gtk::Window>()
                else {
                    return;
                };
                let Some((a, b)) = text.selection_bounds() else {
                    return gtk::AlertDialog::builder()
                        .message("Selecione um trecho na visão de texto.")
                        .build()
                        .show(Some(&w));
                };
                let raw = u.doc.text(n).unwrap_or_default();
                let byte = |i: i32| {
                    raw.char_indices()
                        .nth(i as usize)
                        .map_or(raw.len(), |(offset, _)| offset)
                };
                let start = byte(a.min(b));
                let quote = raw[start..byte(a.max(b))].to_owned();
                let next = u.clone();
                super::evidence::edit(
                    &u.app,
                    &w,
                    super::evidence::Target::New(u.doc.clone(), n, start, quote),
                    move || next.show(n, None, None),
                );
            });
            add.set_widget_name("reader-highlight");
            tools.append(&add);
        }
        let u = self.clone();
        let matrix = button("Fichamento…", &["chip"], move || {
            super::evidence::matrix(&u.app, vec![u.doc.edition()], String::new(), 0)
        });
        matrix.set_widget_name("reader-matrix");
        tools.append(&matrix);
        body.append(&tools);
    }
}
