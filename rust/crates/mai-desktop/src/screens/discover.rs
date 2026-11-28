use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use mai_desktop_core::{self as core, Shelf, Size, Snapshot};

use crate::app::App;
use crate::widgets::{self, button, classed, hbox, label, panel, vbox};

/// Lista suspensa "Todos" + opções.
fn choice(
    app: &Rc<App>,
    title: &str,
    options: Vec<String>,
    current: Option<String>,
    apply: fn(&mut core::Discover, Option<String>),
) -> gtk::Box {
    let column = vbox(6);
    column.append(&label(title, &["strong", "small"]));
    let mut names = vec!["Todos"];
    names.extend(options.iter().map(String::as_str));
    let dropdown = gtk::DropDown::from_strings(&names);
    let selected = current
        .and_then(|c| options.iter().position(|o| *o == c))
        .map_or(0, |i| i as u32 + 1);
    dropdown.set_selected(selected);
    let weak = Rc::downgrade(app);
    dropdown.connect_selected_notify(move |d| {
        let Some(app) = weak.upgrade() else { return };
        let value = (d.selected() as usize).checked_sub(1).and_then(|i| options.get(i).cloned());
        apply(&mut app.state.borrow_mut().discover, value);
        // A reconstrução destrói esta lista: espera o sinal terminar.
        gtk::glib::idle_add_local_once(move || app.render());
    });
    column.append(&dropdown);
    column
}

pub(crate) fn build(app: &Rc<App>, snapshot: &Rc<Snapshot>) -> gtk::Widget {
    let want = app.state.borrow().discover.clone();
    let found: Vec<i64> = core::discover(snapshot, &want).iter().map(|b| b.id).collect();
    let column = vbox(24);

    let box_ = panel("");
    let head = hbox(12);
    let words = vbox(4);
    words.set_hexpand(true);
    words.append(&label("Qual a próxima leitura?", &["h1"]));
    words.append(&label("Sugestões entre os livros não lidos do seu acervo.", &["muted"]));
    head.append(&words);
    let random = {
        let (app, ids) = (Rc::clone(app), found.clone());
        button("Sortear um não lido", &["yellow"], move || super::home::draw(&app, &ids))
    };
    random.set_sensitive(!found.is_empty());
    head.append(&random);
    box_.append(&head);
    // Humor: o lugar do protótipo, ainda sem dado.
    let mood = hbox(10);
    mood.append(&widgets::tag("Humor", &["strong", "small"]));
    mood.append(&widgets::tag("Ainda não disponível", &["badge"]));
    mood.set_widget_name("unavailable");
    mood.set_margin_top(10);
    box_.append(&mood);
    // Tamanho, etiqueta e idioma numa linha, que quebra em janela estreita.
    let filters = widgets::flow(24);
    let size_group = vbox(6);
    size_group.append(&label("Tamanho", &["strong", "small"]));
    let sizes = hbox(8);
    for size in Size::ALL {
        let app = Rc::clone(app);
        let chip = button(size.label(), &["chip"], move || {
            app.state.borrow_mut().discover.size = size;
            app.render();
        });
        if want.size == size {
            chip.add_css_class("active");
        }
        sizes.append(&chip);
    }
    size_group.append(&sizes);
    filters.append(&size_group);
    let tags = core::tags(snapshot).into_iter().map(|(t, _)| t).collect();
    filters.append(&choice(app, "Etiqueta", tags, want.tag.clone(), |d, v| d.tag = v));
    filters.append(&choice(app, "Idioma", core::languages(snapshot), want.language.clone(), |d, v| {
        d.language = v
    }));
    box_.append(&filters);
    column.append(&box_);

    if found.is_empty() {
        column.append(&classed(
            label("Nenhum livro não lido combina com esses filtros.", &["muted"]),
            &["panel"],
        ));
    } else {
        let subtitle = if found.len() > core::SHELF_LIMIT {
            format!("{} combinam; mostrando {}", found.len(), core::SHELF_LIMIT)
        } else {
            core::plural(found.len(), "livro combina", "livros combinam")
        };
        let result = Shelf {
            title: "Combina com você agora".into(),
            subtitle,
            books: found.into_iter().take(core::SHELF_LIMIT).collect(),
        };
        column.append(&widgets::shelf(app, snapshot, &result));
    }
    column.append(&label("Autores e séries que você acompanha", &["h2"]));
    column.append(&widgets::soon_grid(
        &[
            ("Acompanhar autor ou série", "Quantos você tem na estante e quantos faltam."),
            ("Lançamentos", "Novos livros de quem você acompanha, quando estiver online."),
            ("Lista personalizada", "Livros que ainda não estão no seu acervo."),
        ],
        3,
    ));
    super::scrolled(&column)
}
