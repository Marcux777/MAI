use crate::{
    app::App,
    widgets::{button, close_on_escape, hbox, label, text_menu, vbox},
};
use gtk::{gio, glib, prelude::*};
use gtk4 as gtk;
use mai_app::{
    text_query::{Filters, Results},
    AppError, Library,
};
use mai_core::csl::{type_label, CSL_TYPES};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

struct Search {
    app: Rc<App>,
    lib: Arc<Library>,
    window: glib::WeakRef<gtk::Window>,
    query: gtk::Entry,
    submit: gtk::Button,
    advanced: gtk::Expander,
    clear_filters: gtk::Button,
    title: gtk::Entry,
    author: gtk::Entry,
    year: gtk::Entry,
    unit: gtk::Entry,
    kind: gtk::DropDown,
    shelf: gtk::DropDown,
    shelves: Vec<i64>,
    order: gtk::DropDown,
    saved: gtk::DropDown,
    queries: RefCell<Vec<(String, Filters)>>,
    name: gtk::Entry,
    save: gtk::Button,
    empty_index: Cell<Option<&'static str>>,
    update_index: gtk::Button,
    clear_index: gtk::Button,
    coverage: gtk::Label,
    status: gtk::Label,
    rows: gtk::Box,
}
fn entry(text: &str, width: i32) -> gtk::Entry {
    let e = gtk::Entry::builder()
        .placeholder_text(text)
        .width_chars(width)
        .max_width_chars(width)
        .hexpand(true)
        .build();
    e.set_tooltip_text(Some(text));
    e.update_property(&[gtk::accessible::Property::Label(text)]);
    e
}
fn menu(first: &str, items: impl Iterator<Item = String>) -> gtk::DropDown {
    let names: Vec<_> = std::iter::once(first.to_owned()).chain(items).collect();
    let d = text_menu(
        &names.iter().map(String::as_str).collect::<Vec<_>>(),
        names.len() > 7,
    );
    d.set_tooltip_text(Some(first));
    d.update_property(&[gtk::accessible::Property::Label(first)]);
    d
}
pub(super) fn open(app: &Rc<App>) {
    let Some(lib) = app.library() else { return };
    let a = app.clone();
    app.background(async move {
        let source = lib.clone();
        let init = gio::spawn_blocking(move || {
            Ok::<_, AppError>((source.shelf_choices(None)?, source.saved_queries()?))
        })
        .await;
        if !a.library().is_some_and(|l| Arc::ptr_eq(&lib, &l)) {
            return;
        }
        let (shelves, queries) = match init {
            Ok(Ok(data)) => data,
            Ok(Err(e)) => return a.fail(e.message()),
            Err(_) => return a.fail("Não foi possível abrir a busca.".into()),
        };
        let w = gtk::Window::builder()
            .title("Busca nos anexos")
            .transient_for(a.window())
            .modal(true)
            .destroy_with_parent(true)
            .default_width(820)
            .default_height(650)
            .build();
        w.set_widget_name("text-window");
        w.add_css_class("mai");
        close_on_escape(&w);
        let body = vbox(12);
        body.set_margin_top(18);
        body.set_margin_bottom(18);
        body.set_margin_start(20);
        body.set_margin_end(20);
        let ui = Rc::new(Search {
            app: a,
            lib,
            window: w.downgrade(),
            query: entry("Palavra ou frase", 22),
            submit: gtk::Button::with_label("Buscar"),
            advanced: gtk::Expander::new(Some("Filtros")),
            clear_filters: gtk::Button::with_label("Limpar filtros"),
            title: entry("Título", 14),
            author: entry("Autor", 12),
            year: entry("Ano", 5),
            unit: entry("Página ou bloco", 12),
            kind: menu(
                "Todos os tipos",
                CSL_TYPES.iter().map(|t| type_label(t).to_string()),
            ),
            shelf: menu("Todas as estantes", shelves.iter().map(|s| s.path.clone())),
            shelves: shelves.iter().map(|s| s.id).collect(),
            order: gtk::DropDown::from_strings(&["Relevância", "Página ou bloco"]),
            saved: menu(
                "Escolha uma pesquisa",
                queries.iter().map(|(n, _)| n.clone()),
            ),
            queries: RefCell::new(queries),
            name: entry("Nome da pesquisa", 16),
            save: gtk::Button::with_label("Salvar pesquisa"),
            empty_index: Cell::new(Some("Conferindo o índice…")),
            update_index: gtk::Button::with_label("Atualizar índice…"),
            clear_index: gtk::Button::with_label("Limpar índice…"),
            coverage: label("", &["small", "muted"]),
            status: label("", &["strong"]),
            rows: vbox(12),
        });
        let top = hbox(8);
        ui.query.set_widget_name("text-query");
        ui.status.set_widget_name("text-status");
        ui.order
            .update_property(&[gtk::accessible::Property::Label("Ordenar resultados")]);
        ui.on(&ui.submit, "text-submit", |u| u.submit());
        ui.submit.add_css_class("primary");
        top.append(&ui.query);
        top.append(&ui.order);
        top.append(&ui.submit);
        let weak = Rc::downgrade(&ui);
        w.connect_close_request(move |_| {
            if let Some(u) = weak.upgrade() {
                u.reset()
            }
            glib::Propagation::Proceed
        });
        body.append(&top);
        body.append(&ui.filter_panel());
        body.append(&ui.saved_panel());
        body.append(&ui.status);
        body.append(
            &gtk::ScrolledWindow::builder()
                .vexpand(true)
                .child(&ui.rows)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .build(),
        );
        body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        body.append(&ui.coverage);
        let actions = hbox(10);
        ui.on(&ui.update_index, "text-update", |u| u.confirm(true));
        ui.on(&ui.clear_index, "text-clear", |u| u.confirm(false));
        actions.append(&ui.update_index);
        actions.append(&ui.clear_index);
        body.append(&actions);
        w.set_child(Some(&body));
        w.present();
        ui.index(None);
    });
}
impl Search {
    fn on(self: &Rc<Self>, b: &gtk::Button, id: &str, f: impl Fn(&Rc<Self>) + 'static) {
        let weak = Rc::downgrade(self);
        b.set_widget_name(id);
        b.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                f(&ui);
            }
        });
    }

    fn filter_panel(self: &Rc<Self>) -> gtk::Expander {
        self.advanced.set_widget_name("text-filters");
        let panel = vbox(8);
        panel.set_margin_top(8);
        let filters = hbox(8);
        self.year.set_widget_name("text-year");
        for entry in [
            &self.query,
            &self.title,
            &self.author,
            &self.year,
            &self.unit,
        ] {
            let weak = Rc::downgrade(self);
            entry.connect_activate(move |_| {
                if let Some(u) = weak.upgrade() {
                    u.submit();
                }
            });
            let weak = Rc::downgrade(self);
            entry.connect_changed(move |_| {
                if let Some(u) = weak.upgrade() {
                    u.changed();
                }
            });
            if entry != &self.query {
                filters.append(entry);
            }
        }
        panel.append(&filters);
        for choice in [&self.kind, &self.shelf, &self.order] {
            let weak = Rc::downgrade(self);
            choice.connect_selected_notify(move |_| {
                if let Some(u) = weak.upgrade() {
                    u.changed();
                }
            });
        }
        let options = hbox(8);
        options.append(&self.kind);
        options.append(&self.shelf);
        self.on(&self.clear_filters, "text-reset", |u| {
            for entry in [&u.title, &u.author, &u.year, &u.unit] {
                entry.set_text("");
            }
            u.kind.set_selected(0);
            u.shelf.set_selected(0);
            u.query.grab_focus();
        });
        options.append(&self.clear_filters);
        panel.append(&options);
        self.advanced.set_child(Some(&panel));
        self.advanced.clone()
    }

    fn saved_panel(self: &Rc<Self>) -> gtk::Expander {
        let panel = gtk::Expander::new(Some("Pesquisas salvas"));
        panel.set_widget_name("text-saved-panel");
        let saved = hbox(8);
        saved.set_margin_top(8);
        self.saved.set_widget_name("text-saved");
        self.saved.set_sensitive(!self.queries.borrow().is_empty());
        saved.append(&self.saved);
        let open = self.action("Abrir", "text-load", |u| u.load());
        let delete = self.action("Excluir", "text-delete", |u| u.persist(false));
        for button in [&open, &delete] {
            button.set_sensitive(false);
            let action = button.downgrade();
            self.saved.connect_selected_notify(move |menu| {
                if let Some(action) = action.upgrade() {
                    action.set_sensitive(menu.selected() > 0 && menu.selected_item().is_some());
                }
            });
            saved.append(button);
        }
        self.name.set_widget_name("text-name");
        let weak = Rc::downgrade(self);
        self.name.connect_changed(move |_| {
            if let Some(u) = weak.upgrade() {
                u.controls();
            }
        });
        self.on(&self.save, "text-save", |u| u.persist(true));
        let save = self.save.downgrade();
        self.name.connect_activate(move |_| {
            if let Some(save) = save.upgrade().filter(|b| b.is_sensitive()) {
                save.emit_clicked();
            }
        });
        saved.append(&self.name);
        saved.append(&self.save);
        panel.set_child(Some(&saved));
        panel
    }

    fn controls(&self) {
        let has_text = self.query.text().chars().any(char::is_alphanumeric);
        self.submit
            .set_sensitive(has_text && self.empty_index.get().is_none());
        self.save
            .set_sensitive(has_text && !self.name.text().trim().is_empty());
        let active = self.shelf.selected() != 0
            || self.kind.selected() != 0
            || [&self.title, &self.author, &self.year, &self.unit]
                .iter()
                .any(|entry| !entry.text().is_empty());
        self.clear_filters.set_sensitive(active);
        self.advanced
            .set_label(Some(if active { "Filtros em uso" } else { "Filtros" }));
    }

    fn changed(&self) {
        self.controls();
        if self.empty_index.get().is_none() {
            self.reset();
        }
        self.status.set_text(self.empty_index.get().unwrap_or(
            if self.query.text().trim().is_empty() {
                "Digite uma palavra ou frase para buscar."
            } else {
                "Pressione Enter para buscar."
            },
        ));
    }
    fn action(
        self: &Rc<Self>,
        title: &str,
        id: &str,
        f: impl Fn(&Rc<Self>) + 'static,
    ) -> gtk::Button {
        let u = self.clone();
        let b = button(title, &[], move || f(&u));
        b.set_widget_name(id);
        b
    }
    fn run<T: Send + 'static>(
        self: &Rc<Self>,
        work: impl FnOnce(Arc<Library>) -> Result<T, AppError> + Send + 'static,
        done: impl FnOnce(&Rc<Self>, T) + 'static,
    ) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        if !self
            .app
            .library()
            .is_some_and(|v| Arc::ptr_eq(&v, &self.lib))
        {
            w.close();
            return;
        }
        w.set_sensitive(false);
        w.set_deletable(false);
        let u = self.clone();
        let lib = self.lib.clone();
        self.app.background(async move {
            let result = gio::spawn_blocking(move || work(lib)).await;
            w.set_sensitive(true);
            w.set_deletable(true);
            if !u.app.library().is_some_and(|v| Arc::ptr_eq(&v, &u.lib)) {
                w.close();
                return;
            }
            match result {
                Ok(Ok(value)) => done(&u, value),
                Ok(Err(e)) => u.status.set_text(&e.message()),
                Err(_) => u.status.set_text("Falha na pesquisa."),
            }
        });
    }
    fn filters(&self) -> Result<Filters, &'static str> {
        let year = self.year.text();
        let unit = self.unit.text();
        Ok(Filters {
            query: self.query.text().into(),
            title: self.title.text().into(),
            author: self.author.text().into(),
            year: if year.is_empty() {
                None
            } else {
                Some(
                    year.trim()
                        .parse()
                        .ok()
                        .filter(|n| (1..=9999).contains(n))
                        .ok_or("Informe um ano entre 1 e 9999.")?,
                )
            },
            unit: if unit.is_empty() {
                None
            } else {
                Some(
                    unit.trim()
                        .parse()
                        .ok()
                        .filter(|n| (1..=5000).contains(n))
                        .ok_or("Informe uma página ou um bloco entre 1 e 5000.")?,
                )
            },
            kind: CSL_TYPES
                .get(self.kind.selected().wrapping_sub(1) as usize)
                .copied()
                .unwrap_or("")
                .into(),
            collection_id: self
                .shelves
                .get(self.shelf.selected().wrapping_sub(1) as usize)
                .copied(),
            page_order: self.order.selected() == 1,
        })
    }
    fn submit(self: &Rc<Self>) {
        match self.filters() {
            Ok(q) => self.search(q, 0),
            Err(e) => self.invalid_filter(e),
        }
    }
    fn invalid_filter(&self, message: &str) {
        self.reset();
        self.advanced.set_expanded(true);
        self.status.set_text(message);
    }
    fn reset(&self) {
        while let Some(child) = self.rows.first_child() {
            self.rows.remove(&child)
        }
    }
    fn search(self: &Rc<Self>, q: Filters, offset: usize) {
        if let Some(message) = self.empty_index.get() {
            return self.status.set_text(message);
        }
        self.reset();
        self.status.set_text("Buscando…");
        let filters = q.clone();
        self.run(
            move |lib| lib.search_text(&filters, offset, false),
            move |u, Results { total, hits }| {
                u.status.set_text(&if total == 0 {
                    "Nenhum resultado. Tente outro termo ou ajuste os filtros.".into()
                } else if total == 1 {
                    "1 resultado".into()
                } else if total == hits.len() {
                    format!("{total} resultados")
                } else {
                    format!(
                        "{}–{} de {total} resultados",
                        offset + 1,
                        offset + hits.len()
                    )
                });
                for h in hits {
                    let a = u.app.clone();
                    let w = u.window.clone();
                    let row = hbox(8);
                    let text = vbox(4);
                    text.set_hexpand(true);
                    text.append(&label(
                        &format!(
                            "{} · {} #{} · {} {}",
                            h.title,
                            h.format.to_uppercase(),
                            h.file_id,
                            if h.format == "pdf" {
                                "página"
                            } else {
                                "unidade"
                            },
                            h.unit
                        ),
                        &["strong"],
                    ));
                    let excerpt = label(&h.excerpt, &[]);
                    excerpt.set_selectable(true);
                    excerpt.set_widget_name("text-excerpt");
                    text.append(&excerpt);
                    row.append(&text);
                    let (next, dialog) = (a.clone(), w.clone());
                    let read = button("Ler", &["chip"], move || {
                        if let Some(w) = dialog.upgrade() {
                            w.close();
                            super::reader::open(&next, h.edition_id, h.file_id, Some(h.unit))
                        }
                    });
                    read.set_widget_name("text-read");
                    row.append(&read);
                    row.append(&button("Ficha", &["chip"], move || {
                        if let Some(w) = w.upgrade() {
                            w.close();
                            a.go(mai_desktop_core::Screen::Book(h.edition_id))
                        }
                    }));
                    u.rows.append(&row);
                }
                let nav = hbox(8);
                if offset > 0 {
                    let old = q.clone();
                    nav.append(&u.action("Anterior", "text-prev", move |u| {
                        u.search(old.clone(), offset.saturating_sub(20))
                    }))
                }
                if offset + 20 < total {
                    nav.append(&u.action("Próxima", "text-next", move |u| {
                        u.search(q.clone(), offset + 20)
                    }))
                }
                u.rows.append(&nav);
            },
        );
    }
    fn selected(&self) -> Option<(String, Filters)> {
        self.queries
            .borrow()
            .get(self.saved.selected().wrapping_sub(1) as usize)
            .cloned()
    }
    fn load(self: &Rc<Self>) {
        let Some((_, q)) = self.selected() else {
            return self.status.set_text("Escolha uma pesquisa salva.");
        };
        let shelf = match q.collection_id {
            None => 0,
            Some(id) => match self.shelves.iter().position(|v| *v == id) {
                Some(i) => i + 1,
                None => return self.status.set_text("Estante removida."),
            },
        };
        self.name.set_text("");
        self.query.set_text(&q.query);
        self.title.set_text(&q.title);
        self.author.set_text(&q.author);
        self.year
            .set_text(&q.year.map(|v| v.to_string()).unwrap_or_default());
        self.unit
            .set_text(&q.unit.map(|v| v.to_string()).unwrap_or_default());
        self.kind.set_selected(
            CSL_TYPES
                .iter()
                .position(|t| *t == q.kind)
                .map_or(0, |i| i as u32 + 1),
        );
        self.shelf.set_selected(shelf as u32);
        self.order.set_selected(q.page_order as u32);
        self.advanced
            .set_expanded(self.clear_filters.is_sensitive());
        self.search(q, 0);
    }
    fn persist(self: &Rc<Self>, save: bool) {
        let (name, q) = if save {
            match self.filters() {
                Ok(q) => (self.name.text().to_string(), q),
                Err(e) => return self.invalid_filter(e),
            }
        } else if let Some(v) = self.selected() {
            v
        } else {
            return self.status.set_text("Escolha uma pesquisa salva.");
        };
        self.run(
            move |lib| {
                if save {
                    lib.save_query(&name, &q)?
                } else {
                    lib.delete_query(&name)?
                }
                lib.saved_queries()
            },
            move |u, items| {
                let list = gtk::StringList::new(&["Escolha uma pesquisa"]);
                for (n, _) in &items {
                    list.append(n)
                }
                u.saved.set_model(Some(&list));
                u.saved.set_selected(0);
                u.saved.set_sensitive(!items.is_empty());
                u.saved.set_enable_search(items.len() > 6);
                u.queries.replace(items);
                u.name.set_text("");
                u.status.set_text(if save {
                    "Pesquisa salva."
                } else {
                    "Pesquisa excluída."
                });
            },
        );
    }
    fn confirm(self: &Rc<Self>, update: bool) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let d = gtk::Window::builder()
            .transient_for(&w)
            .modal(true)
            .destroy_with_parent(true)
            .default_width(460)
            .title(if update {
                "Indexar os anexos deste acervo?"
            } else {
                "Limpar o índice deste acervo?"
            })
            .build();
        d.set_widget_name("text-confirm");
        d.add_css_class("mai");
        close_on_escape(&d);
        let body = vbox(16);
        body.set_margin_top(18);
        body.set_margin_bottom(18);
        body.set_margin_start(18);
        body.set_margin_end(18);
        let detail = if update {
            "O texto dos PDFs, EPUBs, HTML e TXT ficará no banco local e nos backups. Pode incluir conteúdo oculto por CSS. Agentes com permissão de busca integral podem enviar trechos ao modelo."
        } else {
            "A MAI removerá o texto pesquisável do banco atual, inclusive o de itens na lixeira. Os anexos, as pesquisas salvas e os backups anteriores serão preservados."
        };
        body.append(&label(detail, &[]));
        let actions = hbox(10);
        let weak = d.downgrade();
        actions.append(&button("Cancelar", &[], move || {
            if let Some(d) = weak.upgrade() {
                d.close()
            }
        }));
        let weak = d.downgrade();
        actions.append(&self.action(
            if update { "Indexar" } else { "Limpar" },
            "text-accept",
            move |u| {
                if let Some(d) = weak.upgrade() {
                    d.close();
                    u.index(Some(update))
                }
            },
        ));
        body.append(&actions);
        d.set_child(Some(&body));
        d.present();
    }
    fn index(self: &Rc<Self>, mode: Option<bool>) {
        self.reset();
        self.status.set_text("Conferindo o índice…");
        let progress = Arc::new(Mutex::new((0, 0)));
        let p = progress.clone();
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(150), move || {
            let Some(u) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if Arc::strong_count(&p) == 1 {
                return glib::ControlFlow::Break;
            }
            let (i, n) = *p.lock().unwrap();
            if n > 0 {
                u.status
                    .set_text(&format!("Indexando · {i} de {n} arquivos"))
            }
            glib::ControlFlow::Continue
        });
        self.run(
            move |lib| match mode {
                Some(true) => lib.update_text_index(|i, n| *progress.lock().unwrap() = (i, n)),
                other => {
                    if other == Some(false) {
                        lib.clear_text_index()?
                    }
                    lib.text_coverage()
                }
            },
            move |u, c| {
                u.coverage.set_text(&c.summary());
                u.empty_index.set(if c.total == 0 {
                    Some("Adicione um PDF, EPUB, HTML ou TXT para começar.")
                } else if c.unsupported == c.total {
                    Some("A busca aceita anexos em PDF, EPUB, HTML ou TXT.")
                } else if c.indexed == 0 {
                    Some("Atualize o índice para buscar no conteúdo dos anexos.")
                } else if c.blank == c.units {
                    Some("O índice não contém texto pesquisável.")
                } else {
                    None
                });
                u.clear_index.set_sensitive(c.has_index);
                u.update_index.set_sensitive(c.total > c.unsupported);
                if c.indexed == 0 {
                    u.update_index.add_css_class("primary");
                } else {
                    u.update_index.remove_css_class("primary");
                }
                u.changed();
                if mode.is_none() && c.indexed > 0 {
                    u.query.grab_focus();
                }
                for (id, reason) in c.errors {
                    u.rows
                        .append(&label(&format!("Arquivo #{id} · {reason}"), &["muted"]))
                }
            },
        );
    }
}
