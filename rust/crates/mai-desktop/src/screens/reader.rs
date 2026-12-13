use crate::{
    app::App,
    widgets::{button, hbox, label, text_menu, vbox},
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
            .filter(|w| w.is_visible() || a.resume_reader.is_visible())
            .unwrap_or_else(|| {
                let w = gtk::Window::builder()
                    .title("Leitor da MAI")
                    .transient_for(a.window())
                    .destroy_with_parent(true)
                    .default_width(860)
                    .default_height(640)
                    .build();
                w.add_css_class("mai");
                w.add_css_class("reader");
                w.set_widget_name("reader-window");
                super::draft::protect_parent(&w);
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
        let close = button("×", &["chip"], move || {
            if let (Some(t), Some(p)) = (weak.upgrade(), child.upgrade()) {
                if let Some(i) = t.page_num(&p) {
                    t.remove_page(Some(i))
                }
                refresh_tabs(&t);
            }
        });
        close.set_tooltip_text(Some("Fechar aba"));
        close.update_property(&[gtk::accessible::Property::Label(&format!(
            "Fechar {}",
            doc.title
        ))]);
        tab.append(&close);
        let pos = tabs.append_page(&page, Some(&tab));
        tabs.set_menu_label_text(&page, &doc.title);
        tabs.set_current_page(Some(pos));
        refresh_tabs(&tabs);
        a.resume_reader.set_visible(false);
        window.present();
        let unit = target.unwrap_or(doc.position);
        let session = Rc::new(Session {
            app: a,
            lib,
            doc,
            body: page.downgrade(),
            zoom: Cell::new(100),
            text_mode: Cell::new(None),
            language: Cell::new(0),
        });
        session.show(unit, None, None);
    });
}

fn refresh_tabs(tabs: &gtk::Notebook) {
    let Some(window) = tabs.root().and_downcast::<gtk::Window>() else {
        return;
    };
    if tabs.n_pages() == 0 {
        window.close();
        return;
    }
    tabs.set_show_tabs(tabs.n_pages() > 1);
    if tabs.n_pages() == 1 {
        if let Some(name) = tabs
            .nth_page(Some(0))
            .and_then(|page| tabs.menu_label_text(&page))
        {
            window.set_title(Some(&format!("{name} · Leitor da MAI")));
            return;
        }
    }
    window.set_title(Some("Leitor da MAI"));
}
struct Session {
    app: Rc<App>,
    lib: Arc<Library>,
    doc: Arc<Document>,
    body: glib::WeakRef<gtk::Box>,
    zoom: Cell<i32>,
    text_mode: Cell<Option<bool>>,
    language: Cell<u32>,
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
                        if body.first_child().is_none() {
                            body.append(&label(&msg, &["error"]));
                        } else {
                            gtk::AlertDialog::builder()
                                .message(msg)
                                .buttons(["Fechar"])
                                .build()
                                .show(Some(&w))
                        }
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
        let marked = view.marks.contains(&n);
        if contents.len() > 1 {
            let menu = text_menu(
                &contents.iter().map(String::as_str).collect::<Vec<_>>(),
                true,
            );
            menu.set_selected(n - 1);
            menu.set_hexpand(true);
            menu.set_widget_name("reader-contents");
            menu.set_tooltip_text(Some("Buscar no sumário"));
            menu.update_property(&[gtk::accessible::Property::Label("Sumário")]);
            let u = self.clone();
            menu.connect_selected_notify(move |m| {
                if m.selected() != gtk::INVALID_LIST_POSITION {
                    u.show(m.selected() + 1, None, None)
                }
            });
            line.append(&menu);
            if !view.marks.is_empty() {
                let mut marks = vec!["Marcadores".to_string()];
                marks.extend(view.marks.iter().map(|i| format!("Ir para {i}")));
                let list = text_menu(
                    &marks.iter().map(String::as_str).collect::<Vec<_>>(),
                    marks.len() > 7,
                );
                list.update_property(&[gtk::accessible::Property::Label("Ir para um marcador")]);
                let u = self.clone();
                list.connect_selected_notify(move |m| {
                    if let Some(i) = view.marks.get(m.selected().wrapping_sub(1) as usize) {
                        u.show(*i, None, None)
                    }
                });
                line.append(&list);
            }
        }
        let u = self.clone();
        let mark = button(
            if marked { "Desmarcar" } else { "Marcar" },
            &["chip"],
            move || u.show(n, Some(!marked), None),
        );
        mark.set_widget_name("reader-mark");
        mark.set_tooltip_text(Some(if marked {
            "Remover marcador"
        } else {
            "Adicionar marcador"
        }));
        line.append(&mark);
        let controls = hbox(8);
        if contents.len() > 1 {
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
        }
        let raw = self.doc.text(n).unwrap_or_default();
        let text = reading_text("reader-text", raw);
        let buffer = text.buffer();
        super::evidence::colors(&self.app, &buffer, raw, &notes);
        let ocr = view
            .recognized
            .as_deref()
            .map(|raw| reading_text("reader-ocr-text", raw));
        let picture = gtk::Picture::new();
        let zoom = label("", &["muted"]);
        zoom.set_wrap(false);
        let smaller = gtk::Button::with_label("−");
        let larger = gtk::Button::with_label("+");
        let update = Rc::new({
            let u = self.clone();
            let z = zoom.clone();
            let picture = picture.clone();
            let small = smaller.downgrade();
            let large = larger.downgrade();
            let scales = std::iter::once(&text)
                .chain(ocr.iter())
                .map(|t| {
                    let buf = t.buffer();
                    let scale = gtk::TextTag::builder().scale(1.).build();
                    buf.tag_table().add(&scale);
                    let (start, end) = buf.bounds();
                    buf.apply_tag(&scale, &start, &end);
                    scale
                })
                .collect::<Vec<_>>();
            move |delta: i32| {
                let value = (u.zoom.get() + delta).clamp(50, 250);
                u.zoom.set(value);
                z.set_text(&format!("{value}%"));
                if let Some(b) = small.upgrade() {
                    b.set_sensitive(value > 50);
                }
                if let Some(b) = large.upgrade() {
                    b.set_sensitive(value < 250);
                }
                for scale in &scales {
                    scale.set_scale(value as f64 / 100.);
                }
                if let Some(p) = picture.paintable() {
                    let width = 7 * value;
                    picture.set_size_request(
                        width,
                        width * p.intrinsic_height() / p.intrinsic_width().max(1),
                    )
                }
            }
        });
        for (b, desc, step) in [
            (&smaller, "Diminuir zoom", -10),
            (&larger, "Aumentar zoom", 10),
        ] {
            let update = update.clone();
            b.set_tooltip_text(Some(desc));
            b.update_property(&[gtk::accessible::Property::Label(desc)]);
            b.add_css_class("chip");
            b.connect_clicked(move |_| update(step));
        }
        controls.append(&smaller);
        controls.append(&zoom);
        controls.append(&larger);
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
        stack.add_titled(&page, Some("text"), "Texto");
        if let Some(png) = view.png {
            if let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(png)) {
                picture.set_paintable(Some(&texture));
                picture.set_halign(gtk::Align::Center);
                picture.set_valign(gtk::Align::Start);
                stack.add_titled(&scroll(picture.upcast_ref()), Some("pdf"), "Original");
                if !self.text_mode.get().unwrap_or(!notes.is_empty()) {
                    stack.set_visible_child_name("pdf")
                }
            }
            if let Some(ocr) = ocr {
                stack.add_titled(&scroll(ocr.upcast_ref()), Some("ocr"), "Texto por OCR");
                stack.set_visible_child_name("ocr");
            }
            controls.append(
                &gtk::StackSwitcher::builder()
                    .stack(&stack)
                    .hexpand(true)
                    .halign(gtk::Align::End)
                    .build(),
            );
            let language = gtk::DropDown::from_strings(&["PT", "EN"]);
            language.set_selected(self.language.get());
            language.update_property(&[gtk::accessible::Property::Label("Idioma do OCR")]);
            language.set_tooltip_text(Some("Idioma do OCR · português ou inglês"));
            line.append(&language);
            let u = self.clone();
            let b = button("OCR", &[], move || {
                u.language.set(language.selected());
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
            line.append(&b);
        }
        update(0);
        body.append(&line);
        body.append(&controls);
        body.append(&stack);
        self.tools(body, &stack, &buffer, n, raw.trim().is_empty());
    }

    fn tools(
        self: &Rc<Self>,
        body: &gtk::Box,
        stack: &gtk::Stack,
        buffer: &gtk::TextBuffer,
        n: u32,
        blank: bool,
    ) {
        let tools = hbox(8);
        let hint = label("", &["muted", "small"]);
        hint.set_hexpand(true);
        if !blank {
            let u = self.clone();
            let weak = body.downgrade();
            let selected = buffer.clone();
            let add = button("Destacar seleção…", &["chip"], move || {
                let Some(w) = weak
                    .upgrade()
                    .and_then(|b| b.root())
                    .and_downcast::<gtk::Window>()
                else {
                    return;
                };
                let Some((a, b)) = selected.selection_bounds() else {
                    return;
                };
                let raw = u.doc.text(n).unwrap_or_default();
                let byte = |i: i32| {
                    raw.char_indices()
                        .nth(i as usize)
                        .map_or(raw.len(), |(offset, _)| offset)
                };
                let start = byte(a.offset());
                let quote = raw[start..byte(b.offset())].to_owned();
                let next = u.clone();
                super::evidence::edit(
                    &u.app,
                    &w,
                    super::evidence::Target::New(u.doc.clone(), n, start, quote),
                    move || next.show(n, None, None),
                );
            });
            add.set_widget_name("reader-highlight");
            add.set_sensitive(false);
            let weak = add.downgrade();
            let message = hint.downgrade();
            let tabs = stack.downgrade();
            buffer.connect_has_selection_notify(move |buf| {
                if let Some(b) = weak.upgrade() {
                    b.set_sensitive(buf.has_selection());
                }
                if let (Some(hint), Some(stack)) = (message.upgrade(), tabs.upgrade()) {
                    if stack.visible_child_name().as_deref() == Some("text") {
                        hint.set_visible(!buf.has_selection());
                    }
                }
            });
            let on_text = stack.visible_child_name().as_deref() == Some("text");
            add.set_visible(on_text);
            let show = add.downgrade();
            stack.connect_visible_child_name_notify(move |stack| {
                if let Some(b) = show.upgrade() {
                    b.set_visible(stack.visible_child_name().as_deref() == Some("text"));
                }
            });
            tools.append(&add);
        }
        let u = self.clone();
        let page = body.downgrade();
        let matrix = button("Fichamento…", &["chip"], move || {
            if let Some(parent) = page
                .upgrade()
                .and_then(|b| b.root())
                .and_downcast::<gtk::Window>()
            {
                super::evidence::matrix_in(&u.app, &parent, vec![u.doc.edition()], String::new(), 0)
            }
        });
        matrix.set_widget_name("reader-matrix");
        tools.append(&matrix);
        tools.append(&hint);
        let u = self.clone();
        let selected = buffer.clone();
        let pdf = self.doc.pdf();
        let refresh = move |stack: &gtk::Stack| {
            let mode = stack.visible_child_name();
            hint.set_visible(mode.as_deref() != Some("text") || !selected.has_selection());
            hint.set_text(match mode.as_deref() {
                Some("ocr") => {
                    "OCR temporário. Copie o trecho antes de sair desta página ou marcá-la."
                }
                _ if blank && pdf => "Esta página não tem texto selecionável. Experimente o OCR.",
                Some("pdf") => "Abra Texto para selecionar e destacar um trecho.",
                _ if blank => "Esta unidade não contém texto.",
                _ => "Selecione um trecho para destacar.",
            });
        };
        refresh(stack);
        stack.connect_visible_child_name_notify(move |stack| {
            match stack.visible_child_name().as_deref() {
                Some("pdf") => u.text_mode.set(Some(false)),
                Some("text") => u.text_mode.set(Some(true)),
                _ => {}
            }
            refresh(stack);
        });
        body.append(&tools);
    }
}

fn reading_text(id: &str, raw: &str) -> gtk::TextView {
    let view = gtk::TextView::builder()
        .editable(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(18)
        .right_margin(18)
        .top_margin(16)
        .bottom_margin(16)
        .build();
    view.set_widget_name(id);
    view.buffer().set_text(raw);
    view
}
