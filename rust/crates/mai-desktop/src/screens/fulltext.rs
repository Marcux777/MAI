use crate::{
    app::App,
    widgets::{button, hbox, label, vbox},
};
use gtk::{gio, glib, prelude::*};
use gtk4 as gtk;
use mai_app::{
    text_query::{Filters, Results},
    AppError, Library,
};
use mai_core::csl::{type_label, CSL_TYPES};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

struct Search {
    app: Rc<App>,
    lib: Arc<Library>,
    window: glib::WeakRef<gtk::Window>,
    query: gtk::Entry,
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
    e
}
fn menu(first: &str, items: impl Iterator<Item = String>) -> gtk::DropDown {
    let names: Vec<_> = std::iter::once(first.to_owned()).chain(items).collect();
    let d = gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
    d.set_tooltip_text(Some(first));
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
            saved: menu("Pesquisas salvas", queries.iter().map(|(n, _)| n.clone())),
            queries: RefCell::new(queries),
            name: entry("Nome da pesquisa", 16),
            coverage: label("", &["small", "muted"]),
            status: label("", &["strong"]),
            rows: vbox(12),
        });
        let top = hbox(8);
        ui.query.set_widget_name("text-query");
        top.append(&ui.query);
        top.append(&ui.order);
        top.append(&ui.action("Buscar", "text-submit", |ui| ui.submit()));
        let u = Rc::downgrade(&ui);
        ui.query.connect_activate(move |_| {
            if let Some(u) = u.upgrade() {
                u.submit()
            }
        });
        ui.saved.set_widget_name("text-saved");
        let weak = Rc::downgrade(&ui);
        w.connect_close_request(move |_| {
            if let Some(u) = weak.upgrade() {
                u.reset()
            }
            glib::Propagation::Proceed
        });
        body.append(&top);
        let filters = hbox(8);
        filters.append(&ui.title);
        filters.append(&ui.author);
        filters.append(&ui.year);
        filters.append(&ui.unit);
        body.append(&filters);
        let options = hbox(8);
        options.append(&ui.kind);
        options.append(&ui.shelf);
        body.append(&options);
        let saved = hbox(8);
        saved.append(&ui.saved);
        saved.append(&ui.action("Abrir", "text-load", |u| u.load()));
        saved.append(&ui.action("Excluir", "text-delete", |u| u.persist(false)));
        ui.name.set_widget_name("text-name");
        saved.append(&ui.name);
        saved.append(&ui.action("Salvar pesquisa", "text-save", |u| u.persist(true)));
        body.append(&saved);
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
        actions.append(&ui.action("Atualizar índice…", "text-update", |u| u.confirm(true)));
        actions.append(&ui.action("Limpar índice…", "text-clear", |u| u.confirm(false)));
        body.append(&actions);
        w.set_child(Some(&body));
        w.present();
        ui.index(None);
    });
}
impl Search {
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
                Some(year.parse().map_err(|_| "Confira o ano.")?)
            },
            unit: if unit.is_empty() {
                None
            } else {
                Some(unit.parse().map_err(|_| "Confira a página ou bloco.")?)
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
            Err(e) => self.status.set_text(e),
        }
    }
    fn reset(&self) {
        while let Some(child) = self.rows.first_child() {
            self.rows.remove(&child)
        }
    }
    fn search(self: &Rc<Self>, q: Filters, offset: usize) {
        self.reset();
        self.status.set_text("Buscando…");
        let filters = q.clone();
        self.run(
            move |lib| lib.search_text(&filters, offset, false),
            move |u, Results { total, hits }| {
                u.status.set_text(&if total == 1 && hits.len() == 1 {
                    "1 unidade encontrada".into()
                } else if hits.is_empty() {
                    format!("{total} unidades encontradas")
                } else {
                    format!(
                        "{}–{} de {total} unidades encontradas",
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
        let Some((name, q)) = self.selected() else {
            return self.status.set_text("Escolha uma pesquisa salva.");
        };
        let shelf = match q.collection_id {
            None => 0,
            Some(id) => match self.shelves.iter().position(|v| *v == id) {
                Some(i) => i + 1,
                None => return self.status.set_text("Estante removida."),
            },
        };
        self.name.set_text(&name);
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
        self.search(q, 0);
    }
    fn persist(self: &Rc<Self>, save: bool) {
        let (name, q) = if save {
            match self.filters() {
                Ok(q) => (self.name.text().to_string(), q),
                Err(e) => return self.status.set_text(e),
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
                let list = gtk::StringList::new(&["Pesquisas salvas"]);
                for (n, _) in &items {
                    list.append(n)
                }
                u.saved.set_model(Some(&list));
                u.saved.set_selected(0);
                u.queries.replace(items);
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
        let body = vbox(16);
        body.set_margin_top(18);
        body.set_margin_bottom(18);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.append(&label(if update{"O texto dos PDFs, EPUBs, HTML e TXT ficará no banco local e nos backups. Pode incluir conteúdo oculto por CSS. Agentes com permissão de busca integral podem enviar trechos ao modelo."}else{"Remove o texto pesquisável do banco atual. Preserva anexos, pesquisas salvas e backups anteriores."},&[]));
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
                u.status.set_text(if c.indexed == 0 {
                    "Atualize o índice para buscar no conteúdo."
                } else {
                    "Digite uma palavra ou frase para buscar."
                });
                for (id, reason) in c.errors {
                    u.rows
                        .append(&label(&format!("Arquivo #{id} · {reason}"), &["muted"]))
                }
            },
        );
    }
}
