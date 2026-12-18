use std::collections::HashMap;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use mai_core::reading::ReadingStatus;
use mai_desktop_core::{self as core, Book, Filter, Shelf, Snapshot};

use crate::app::App;
use crate::widgets::{self, action_menu, button, hbox, label, page_title, vbox};
use core::BookOrder;

fn library_filter(app: &Rc<App>, snapshot: &Snapshot, current: &Filter) -> gtk::DropDown {
    let state = app.state.borrow();
    let mut choices = vec![(Filter::All, format!("Todos os itens ({})", snapshot.books.len()))];
    for status in ReadingStatus::ALL {
        let wanted = Filter::ReadingStatus(status);
        let count = core::filtered_with_statuses(snapshot, &wanted, None, &state.reading_statuses).len();
        choices.push((wanted, format!("{} ({count})", status.label(app.language()))));
    }
    for (kind, count) in core::kind_counts(snapshot, &state.item_kinds) {
        choices.push((Filter::Kind(kind), format!("{} ({count})", kind.plural_label())));
    }
    for collection in &snapshot.collections {
        choices.push((Filter::Collection(collection.id), format!("Estante · {} ({})", collection.name, collection.books.len())));
    }
    for (tag, total) in core::tags(snapshot) {
        let text = format!("#{tag} ({total})");
        choices.push((Filter::Tag(tag), text));
    }
    let mut starts = std::collections::BTreeSet::new();
    let mut finishes = std::collections::BTreeSet::new();
    for book in &snapshot.books {
        if let Some(dates) = state.reading_dates.get(&book.id) {
            if let Some(year) = dates.start.as_deref().and_then(|s| s.get(..4)) {
                starts.insert(year);
            }
            if let Some(year) = dates.finish.as_deref().and_then(|s| s.get(..4)) {
                finishes.insert(year);
            }
        }
    }
    for year in starts.into_iter().rev() {
        choices.push((Filter::StartedIn(year.into()), format!("Início em {year}")));
    }
    for year in finishes.into_iter().rev() {
        choices.push((Filter::FinishedIn(year.into()), format!("Conclusão em {year}")));
    }
    for n in (1..=10).rev() {
        let score = core::decimal(f64::from(n) / 2.0);
        choices.push((Filter::MinimumHalfStars(n), format!("Nota mínima · {score} ★")));
    }
    choices.push((Filter::Unrated, "Sem avaliação".into()));
    // Um filtro pode ter perdido seu último item enquanto a biblioteca estava aberta.
    if !choices.iter().any(|(f, _)| f == current) {
        choices.push((current.clone(), "Filtro sem itens (0)".into()));
    }
    let menu = widgets::text_menu(&choices.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>(), true);
    menu.set_widget_name("library-filter");
    menu.set_hexpand(true);
    menu.update_property(&[gtk::accessible::Property::Label("Filtrar por status, tipo, estante, etiqueta, ano de leitura ou nota")]);
    menu.set_tooltip_text(Some("Pesquise por status, tipo, estante, etiqueta, ano de leitura ou nota"));
    menu.set_selected(choices.iter().position(|(f, _)| f == current).unwrap_or(0) as u32);
    let weak = app.session();
    menu.connect_selected_notify(move |menu| {
        if let (Some(app), Some((wanted, _))) = (weak.upgrade(), choices.get(menu.selected() as usize)) {
            app.state.borrow_mut().filter = wanted.clone();
            gtk::glib::idle_add_local_once(move || app.render());
        }
    });
    menu
}

struct SelectionBar {
    count: gtk::Label,
    outside: usize,
    visible: usize,
    all: gtk::Button,
    actions: gtk::Box,
    research: gtk::Box,
    limit: gtk::Label,
}

impl SelectionBar {
    fn update(&self, selection: &core::Selection) {
        let mut summary = selection.summary();
        if self.outside > 0 {
            summary.push_str(&format!("\n{} fora do filtro", self.outside));
        }
        self.count.set_text(&summary);
        self.all.set_sensitive(selection.len().saturating_sub(self.outside) < self.visible);
        self.actions.set_sensitive(!selection.is_empty());
        let too_many = selection.len() > 50;
        self.research.set_visible(!too_many);
        self.limit.set_visible(too_many);
    }
}

/// Estante completa: grade virtualizada (só desenha o que aparece). Com `count`, cada item ganha a caixa da
/// seleção (DB-7); marcar não redesenha a página, só o contador.
fn grid(app: &Rc<App>, books: Vec<&Book>, count: Option<SelectionBar>) -> gtk::Widget {
    let count = count.map(Rc::new);
    let ids: Vec<String> = books.iter().map(|b| b.id.to_string()).collect();
    let by_id: Rc<HashMap<String, Book>> =
        Rc::new(books.into_iter().map(|b| (b.id.to_string(), b.clone())).collect());
    let strings: Vec<&str> = ids.iter().map(String::as_str).collect();
    let model = gtk::NoSelection::new(Some(gtk::StringList::new(&strings)));
    let factory = gtk::SignalListItemFactory::new();
    let weak = app.session();
    factory.connect_bind(move |_, item| {
        let (Some(app), Some(item)) = (weak.upgrade(), item.downcast_ref::<gtk::ListItem>()) else {
            return;
        };
        let Some(key) = item.item().and_downcast::<gtk::StringObject>() else { return };
        let Some(book) = by_id.get(key.string().as_str()) else { return };
        let cell = vbox(6);
        cell.set_halign(gtk::Align::Center);
        cell.set_valign(gtk::Align::End);
        let mark = count.as_ref().map(|_| gtk::CheckButton::with_label("Marcar"));
        let card = match &mark {
            // No modo "Selecionar" o clique no cartão marca ou desmarca, sem abrir a ficha (DB-7).
            Some(mark) => {
                let mark = mark.downgrade();
                let card = widgets::card_with(&app, book, move || {
                    if let Some(mark) = mark.upgrade() {
                        mark.set_active(!mark.is_active());
                    }
                });
                card.set_tooltip_text(Some(&format!("{}\nClique: marcar ou desmarcar", book.title)));
                card.update_property(&[gtk::accessible::Property::Description("Marca ou desmarca o item para citar, fichar ou exportar.")]);
                card
            }
            None => widgets::card(&app, book),
        };
        cell.append(&card);
        let text = app.book_caption(book);
        let caption = label(&text, &["muted", "small", "strong"]);
        caption.set_halign(gtk::Align::Center);
        caption.set_wrap(false);
        cell.append(&caption);
        if let (Some(count), Some(mark)) = (&count, mark) {
            mark.set_halign(gtk::Align::Center);
            mark.add_css_class("select-mark");
            mark.update_property(&[gtk::accessible::Property::Label(&format!("Marcar {}", book.title))]);
            mark.set_active(app.state.borrow().selection.contains(book.id));
            let (weak, count, id) = (weak.clone(), count.clone(), book.id);
            mark.connect_toggled(move |mark| {
                let Some(app) = weak.upgrade() else { return };
                {
                    let mut state = app.state.borrow_mut();
                    state.selection.set(id, mark.is_active());
                    count.update(&state.selection);
                }
            });
            cell.append(&mark);
        }
        item.set_child(Some(&cell));
    });
    let view = gtk::GridView::new(Some(model), Some(factory));
    view.set_max_columns(12);
    view.set_min_columns(2);
    view.set_widget_name("full-shelf");
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&view)
        .build();
    scroller.set_margin_start(26);
    scroller.set_margin_end(26);
    scroller.upcast()
}

pub(crate) fn build(app: &Rc<App>, snapshot: &Rc<Snapshot>) -> gtk::Widget {
    let (filter, full, found, search, statuses, kinds) = {
        let state = app.state.borrow();
        (
            state.filter.clone(),
            state.full_shelf,
            state.found.clone(),
            state.search.clone(),
            Rc::clone(&state.reading_statuses),
            Rc::clone(&state.item_kinds),
        )
    };
    let header = vbox(12);
    header.set_margin_top(16);
    header.set_margin_start(36);
    header.set_margin_end(36);
    header.set_margin_bottom(12);
    let top = hbox(10);
    let with_file = snapshot.books.iter().filter(|b| b.has_file).count();
    let total = snapshot.books.len();
    let books = core::filtered_library(
        snapshot, &filter, found.as_ref(), &statuses, &kinds, &app.state.borrow().reading_dates,
    );
    let subtitle = if total == 0 {
        String::new()
    } else if filter != Filter::All || found.is_some() {
        format!("{} de {total} itens", books.len())
    } else {
        format!("{} · {with_file} com arquivo", core::plural(total, "item", "itens"))
    };
    top.append(&page_title(app.tr("Biblioteca", "Library"), &subtitle));
    header.append(&top);
    let page = vbox(0);
    page.append(&header);
    page.set_vexpand(true);
    let organize = action_menu(app, app.tr("Organizar", "Organize"), &[
        ("manage-shelves", app.tr("Gerenciar estantes…", "Manage shelves…"), super::collections::open),
        ("trash-open", app.tr("Lixeira", "Trash"), super::trash::open),
    ]);
    organize.set_widget_name("library-organize");
    if total == 0 {
        top.append(&organize);
        let column = vbox(0);
        column.append(&super::home::welcome(app));
        page.append(&super::scrolled(&column));
        return page.upcast();
    }
    let next = Rc::clone(app);
    let search_text = button(app.tr("Buscar nos anexos…", "Search attachments…"), &["chip"], move || super::fulltext::open(&next));
    search_text.set_widget_name("search-text");
    top.append(&search_text);
    top.append(&organize);
    let selecting = app.state.borrow().selection.is_active();
    let select = {
        let session = app.session();
        button(if selecting { app.tr("Sair da seleção", "Exit selection") } else { app.tr("Selecionar", "Select") }, &["chip"], move || {
            let Some(app) = session.upgrade() else { return };
            {
                let mut state = app.state.borrow_mut();
                if state.selection.is_active() {
                    state.selection.stop();
                } else {
                    state.selection.start();
                }
            }
            app.render();
        })
    };
    select.set_widget_name("select-mode");
    select.set_tooltip_text(Some(if selecting {
        "Sair e desmarcar os itens"
    } else {
        "Marcar itens para citar, fichar ou exportar"
    }));
    if selecting {
        select.add_css_class("active");
    }
    top.append(&select);
    let add = action_menu(app, "Adicionar", &[
        ("add-book", "Livro…", super::add_book::open),
        ("add-article", "Artigo por DOI ou arXiv…", super::add_article::open),
        ("add-files", "Arquivos…", App::pick_files),
        ("import-goodreads", "Importar CSV do Goodreads…", super::goodreads::choose),
        ("import-references", "Importar referências…", |app| super::interchange::choose(app, None)),
    ]);
    add.set_widget_name("library-add");
    add.add_css_class("library-add");
    top.append(&add);

    let controls = hbox(10);
    controls.append(&widgets::tag("Filtro", &["muted"]));
    controls.append(&library_filter(app, snapshot, &filter));
    controls.append(&widgets::tag("Ordenar por", &["muted"]));
    let order = app.state.borrow().book_order;
    let order_menu = gtk::DropDown::from_strings(&BookOrder::ALL.map(BookOrder::label));
    order_menu.set_widget_name("library-order");
    order_menu.update_property(&[gtk::accessible::Property::Label("Ordenar itens por")]);
    order_menu.set_selected(BookOrder::ALL.iter().position(|&choice| choice == order).unwrap_or_default() as u32);
    let weak = app.session();
    order_menu.connect_selected_notify(move |menu| {
        if let (Some(app), Some(&choice)) = (weak.upgrade(), BookOrder::ALL.get(menu.selected() as usize)) {
            app.state.borrow_mut().book_order = choice;
            gtk::glib::idle_add_local_once(move || app.render());
        }
    });
    controls.append(&order_menu);
    if !selecting {
        for (text, wanted) in [("Prateleiras", false), ("Grade", true)] {
            let app = Rc::clone(app);
            let toggle = button(text, &["chip"], move || {
                app.state.borrow_mut().full_shelf = wanted;
                app.render();
            });
            if full == wanted {
                toggle.add_css_class("active");
            }
            toggle.update_state(&[gtk::accessible::State::Pressed(if full == wanted {
                gtk::AccessibleTristate::True
            } else {
                gtk::AccessibleTristate::False
            })]);
            toggle.set_widget_name(if wanted { "view-grid" } else { "view-shelves" });
            controls.append(&toggle);
        }
    }
    header.append(&controls);
    let bar = selecting.then(|| selection_bar(app, &header, books.iter().map(|b| b.id).collect()));
    if books.is_empty() {
        let column = widgets::panel(app.tr("Nenhum resultado", "No results"));
        column.set_widget_name("no-results");
        column.append(&label(app.tr("Tente outro termo ou remova o filtro.", "Try another search or clear the filter."), &["muted"]));
        let next = app.clone();
        let reset = button(app.tr("Limpar busca e filtro", "Clear search and filter"), &["chip"], move || next.show_library(Filter::All));
        reset.set_halign(gtk::Align::Start);
        column.append(&reset);
        page.append(&super::scrolled(&column));
    } else if full || selecting {
        page.append(&grid(app, books, bar));
    } else if filter == Filter::All && found.is_none() {
        let column = vbox(26);
        for shelf in core::library_shelves_with_statuses(snapshot, &statuses, app.language()) {
            column.append(&widgets::shelf(app, snapshot, &shelf));
        }
        page.append(&super::scrolled(&column));
    } else if books.len() > core::SHELF_LIMIT {
        page.append(&grid(app, books, None));
    } else {
        let title = if found.is_some() { format!("Busca: {search}") } else { "Resultado".into() };
        // Os itens de um grupo têm o nome dele; os de outro filtro podem ser livros e artigos.
        let noun = match filter {
            Filter::Kind(core::Kind::Book) => ("livro", "livros"),
            Filter::Kind(core::Kind::Article) => ("artigo", "artigos"),
            _ => ("item", "itens"),
        };
        let result = Shelf {
            title,
            subtitle: core::plural(books.len(), noun.0, noun.1),
            books: books.iter().map(|b| b.id).collect(),
        };
        let column = vbox(0);
        column.append(&widgets::shelf(app, snapshot, &result));
        page.append(&super::scrolled(&column));
    }
    page.upcast()
}

/// Mantém o contador e as ações disponíveis em sincronia com as caixas da grade.
fn selection_bar(app: &Rc<App>, header: &gtk::Box, visible: Vec<i64>) -> SelectionBar {
    let bar = hbox(10);
    bar.set_widget_name("selection-bar");
    let count = label(&app.state.borrow().selection.summary(), &["strong"]);
    count.set_widget_name("selection-count");
    count.set_wrap(false);
    count.set_width_chars(19);
    bar.append(&count);
    // Entre duas renderizações só os itens visíveis podem mudar de marcação.
    let total = visible.len();
    let outside = {
        let state = app.state.borrow();
        state.selection.len() - visible.iter().filter(|&&id| state.selection.contains(id)).count()
    };
    let all = {
        let session = app.session();
        button(app.tr("Marcar todos", "Select all"), &["chip"], move || {
            let Some(app) = session.upgrade() else { return };
            app.state.borrow_mut().selection.mark_all(visible.iter().copied());
            app.render();
        })
    };
    all.set_widget_name("select-all");
    all.set_tooltip_text(Some("Marcar todos os resultados do filtro e da busca atuais"));
    bar.append(&all);
    let actions = hbox(8);
    bar.append(&actions);
    let clear = {
        let session = app.session();
        button(app.tr("Limpar", "Clear"), &["chip"], move || {
            let Some(app) = session.upgrade() else { return };
            app.state.borrow_mut().selection.clear();
            app.render();
        })
    };
    clear.set_widget_name("select-clear");
    actions.append(&clear);
    let export = action_menu(app, app.tr("Exportar", "Export"), &[
        ("export-bib", app.tr("Exportar .bib…", "Export .bib…"), export_bib),
        ("export-references", app.tr("Outros formatos…", "Other formats…"), |app| {
            let ids = app.state.borrow().selection.ids();
            super::interchange::choose(app, Some(ids));
        }),
    ]);
    export.set_widget_name("selection-export");
    actions.append(&export);
    let research = hbox(8);
    let session = app.session();
    research.append(&button(app.tr("Fichamento…", "Reading notes…"), &["chip"], move || {
        let Some(next) = session.upgrade() else { return };
        let ids = next.state.borrow().selection.ids();
        super::evidence::matrix(&next, ids, String::new(), 0);
    }));
    let session = app.session();
    let cite = button(app.tr("Citar…", "Cite…"), &["chip"], move || {
        let Some(next) = session.upgrade() else { return };
        let ids = next.state.borrow().selection.citation_order();
        super::citation::open(&next, ids);
    });
    cite.set_widget_name("cite-open");
    research.append(&cite);
    actions.append(&research);
    let limit = label(app.tr("Para citar ou fichar, marque até 50 itens.", "Select up to 50 items for citations or notes."), &["muted", "small"]);
    limit.set_wrap(false);
    limit.set_widget_name("selection-limit");
    actions.append(&limit);
    header.append(&bar);
    let controls = SelectionBar { count, outside, visible: total, all, actions, research, limit };
    controls.update(&app.state.borrow().selection);
    controls
}

/// DB-8: pergunta onde gravar e grava o `.bib` dos itens marcados, fora da thread da interface.
fn export_bib(app: &Rc<App>) {
    let ids = app.state.borrow().selection.ids();
    if ids.is_empty() {
        app.fail("Marque ao menos um item para exportar.".into());
        return;
    }
    let session = app.session();
    let dialog = gtk::FileDialog::builder()
        .title("Exportar referências (.bib)")
        .accept_label(app.tr("Exportar", "Export"))
        .initial_name("referencias-mai.bib")
        .build();
    let cancel = app.state.borrow().bib_dialogs.clone();
    dialog.save(Some(app.window()), Some(&cancel), move |picked| {
        let Ok(file) = picked else { return };
        let Some((app, library)) = session.active() else { return };
        let Some(path) = file.path() else { return };
        app.background(async move {
            let shown = path.display().to_string();
            let result = gio::spawn_blocking(move || library.export_bibtex(&ids, &path)).await;
            let Some(handle) = session.upgrade() else { return };
            match result {
                Ok(Ok(output)) => {
                    let entries = output.text.matches("\n@").count() + usize::from(output.text.starts_with('@'));
                    let mut detail = format!("{} em {shown}.", core::plural(entries, "referência", "referências"));
                    if !output.skipped.is_empty() {
                        detail.push_str(&format!(
                            " Ficaram de fora, sem chave de citação válida: {}.",
                            output.skipped.join("; ")
                        ));
                    }
                    gtk::AlertDialog::builder()
                        .message("Arquivo .bib gravado")
                        .detail(detail)
                        .buttons(["Fechar"])
                        .modal(true)
                        .build()
                        .show(Some(handle.window()));
                }
                Ok(Err(error)) => handle.fail(error.message()),
                Err(_) => handle.fail("Falha interna ao exportar.".into()),
            }
        });
    });
}
