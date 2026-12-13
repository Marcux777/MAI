//! Mesclar dois livros (SPEC P3.4 e P3.8): escolher o outro livro, ver lado a lado o que fica, o que vem e o que
//! se perde, e confirmar. A cópia de segurança e a mudança no banco rodam fora da tela, sob a trava das operações.

use std::{cell::RefCell, rc::Rc};

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use mai_app::{merge_backup_dir, AppError, MergeTarget};
use mai_core::domain::EditionDetail;
use mai_desktop_core::review as words;
use mai_desktop_core::{Generation, Screen};

use crate::app::App;
use crate::widgets::{button, classed, close_on_escape, hbox, label, panel, vbox};

type Done = Rc<dyn Fn()>;

/// Uma janela da mesclagem: o corpo é trocado a cada etapa.
#[derive(Clone)]
struct Stage {
    window: gtk::Window,
    body: gtk::Box,
}

impl Stage {
    fn open(app: &App, title: &str) -> Self {
        let window = gtk::Window::builder().title(title).transient_for(app.window()).modal(true)
            .destroy_with_parent(true).default_width(760).default_height(560).build();
        window.add_css_class("mai");
        close_on_escape(&window);
        window.set_widget_name("merge-window");
        let body = vbox(14);
        body.set_margin_top(18);
        body.set_margin_bottom(18);
        body.set_margin_start(20);
        body.set_margin_end(20);
        let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&body).build();
        window.set_child(Some(&scroll));
        window.present();
        Self { window, body }
    }

    fn clear(&self) {
        // A etapa seguinte substitui inclusive o botão que acabou de receber o clique.
        gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
        while let Some(child) = self.body.first_child() {
            self.body.remove(&child);
        }
    }

    fn close_button(&self, text: &str) -> gtk::Button {
        let window = self.window.downgrade();
        let close = button(text, &[], move || {
            if let Some(window) = window.upgrade() {
                window.close();
            }
        });
        close.set_halign(gtk::Align::End);
        close
    }

    fn note(&self, app: &App, text: &str) {
        self.clear();
        self.body.append(&label(text, &[]));
        self.body.append(&self.close_button(words::texts(app.language()).close));
    }
}

fn target_label(target: &MergeTarget) -> String {
    let mut text = target.title.clone();
    if !target.author.is_empty() {
        text.push_str(&format!(" — {}", target.author));
    }
    if let Some(year) = target.year {
        text.push_str(&format!(" · {year}"));
    }
    text
}

fn fail_text(app: &App, error: &AppError) -> String {
    match error {
        AppError::Merge(refusal) => words::refusal(app.language(), *refusal).to_owned(),
        other => other.message(),
    }
}

/// "Mesclar com…": sugestões por título e autor, mais a busca manual. `keep_id` é o livro que fica.
pub(crate) fn open(app: &Rc<App>, keep_id: i64, done: Done) {
    let texts = words::texts(app.language());
    let stage = Stage::open(app, texts.merge_title);
    stage.body.append(&label(texts.suggestions, &["h2"]));
    let suggestions = vbox(4);
    stage.body.append(&suggestions);
    let row = hbox(8);
    let term = gtk::Entry::builder().hexpand(true).max_length(200).placeholder_text(texts.search_hint).build();
    term.update_property(&[gtk::accessible::Property::Label(texts.search_hint)]);
    let search = gtk::Button::with_label(texts.search);
    search.set_sensitive(false);
    row.append(&term);
    row.append(&search);
    stage.body.append(&row);
    let found = vbox(4);
    stage.body.append(&found);
    stage.body.append(&stage.close_button(texts.cancel));

    let fill = {
        let (app, stage, done) = (Rc::clone(app), stage.clone(), Rc::clone(&done));
        move |into: &gtk::Box, targets: Vec<MergeTarget>, empty: &'static str| {
            while let Some(child) = into.first_child() {
                into.remove(&child);
            }
            if targets.is_empty() {
                into.append(&label(empty, &["muted", "small"]));
            }
            for target in targets {
                let (app, stage, done, id) = (Rc::clone(&app), stage.clone(), Rc::clone(&done), target.edition_id);
                let pick = button(&target_label(&target), &[], move || compare(&app, &stage, keep_id, id, Rc::clone(&done)));
                if let Some(child) = pick.child().and_downcast::<gtk::Label>() {
                    child.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    child.set_max_width_chars(70);
                }
                into.append(&pick);
            }
        }
    };
    let fill = Rc::new(fill);

    if let Some(library) = app.library() {
        let (fill, suggestions, weak) = (Rc::clone(&fill), suggestions.clone(), stage.window.downgrade());
        let next = Rc::clone(app);
        app.background(async move {
            let got = gio::spawn_blocking(move || library.merge_suggestions(keep_id)).await;
            if weak.upgrade().is_none_or(|w| !w.is_visible()) {
                return;
            }
            match got {
                Ok(Ok(list)) => fill(&suggestions, list, words::texts(next.language()).no_suggestions),
                Ok(Err(error)) => suggestions.append(&label(&fail_text(&next, &error), &["muted"])),
                Err(_) => {}
            }
        });
    }
    let turn = Rc::new(RefCell::new(Generation::default()));
    let (changed, old, trigger) = (turn.clone(), found.clone(), search.downgrade());
    term.connect_changed(move |entry| {
        changed.borrow_mut().next();
        while let Some(child) = old.first_child() {
            old.remove(&child);
        }
        if let Some(search) = trigger.upgrade() {
            search.set_sensitive(!entry.text().trim().is_empty());
        }
    });
    let trigger = search.downgrade();
    term.connect_activate(move |_| {
        if let Some(button) = trigger.upgrade().filter(|b| b.is_sensitive()) {
            button.emit_clicked();
        }
    });
    let (app, term) = (app.clone(), term.downgrade());
    search.connect_clicked(move |button| {
        let (Some(library), Some(term)) = (app.library(), term.upgrade()) else { return };
        let query = term.text().trim().to_string();
        if !button.is_sensitive() || query.is_empty() { return; }
        let ticket = turn.borrow_mut().next();
        button.set_sensitive(false);
        let (found, fill, turn, next) = (found.clone(), fill.clone(), turn.clone(), app.clone());
        let trigger = button.downgrade();
        app.background(async move {
            let got = gio::spawn_blocking(move || library.merge_search(keep_id, &query)).await;
            let Some(button) = trigger.upgrade().filter(|b| b.root().is_some()) else { return };
            if !turn.borrow().is_current(ticket) { return; }
            button.set_sensitive(true);
            match got {
                Ok(Ok(list)) => fill(&found, list, words::texts(next.language()).no_results),
                Ok(Err(error)) => next.fail(fail_text(&next, &error)),
                Err(_) => next.fail("Falha ao buscar itens para mesclar.".into()),
            }
        });
    });
}

/// Janela direta da comparação (usada pela revisão, que já sabe os dois livros).
pub(crate) fn open_compare(app: &Rc<App>, keep_id: i64, drop_id: i64, done: Done) {
    let stage = Stage::open(app, words::texts(app.language()).merge_title);
    compare(app, &stage, keep_id, drop_id, done);
}

/// Lado a lado: o que fica, o que vem do outro e o que se perde. Só "Mesclar" muda alguma coisa.
fn compare(app: &Rc<App>, stage: &Stage, keep_id: i64, drop_id: i64, done: Done) {
    let Some(library) = app.library() else { return };
    stage.clear();
    stage.body.append(&label("…", &["muted"]));
    let (app, stage, weak) = (Rc::clone(app), stage.clone(), stage.window.downgrade());
    let app_for_job = Rc::clone(&app);
    app_for_job.background(async move {
        let got = gio::spawn_blocking(move || Ok::<_, AppError>((library.detail(keep_id)?, library.detail(drop_id)?))).await;
        if weak.upgrade().is_none_or(|w| !w.is_visible()) {
            return;
        }
        match got {
            Ok(Ok((keep, drop))) => show(&app, &stage, keep, drop, done),
            Ok(Err(error)) => stage.note(&app, &fail_text(&app, &error)),
            Err(_) => stage.note(&app, words::refusal(app.language(), mai_app::MergeRefusal::Missing)),
        }
    });
}

fn side(title: &str, lines: &[String]) -> gtk::Box {
    let column = panel(title);
    column.set_hexpand(true);
    column.set_valign(gtk::Align::Start);
    for line in lines {
        column.append(&label(line, &["small"]));
    }
    column
}

fn show(app: &Rc<App>, stage: &Stage, keep: EditionDetail, other: EditionDetail, done: Done) {
    let language = app.language();
    let texts = words::texts(language);
    stage.clear();
    stage.body.append(&label(&words::confirm_line(language, &keep.title, &other.title), &["h2"]));

    let plan = words::merge_plan(language, &keep, &other);
    let mut kept = vec![keep.title.clone()];
    if !keep.authors.is_empty() {
        kept.push(keep.authors.join(", "));
    }
    kept.extend(keep.publisher.clone().filter(|p| !p.is_empty()));
    kept.extend(keep.year.map(|y| y.to_string()));
    kept.push(words::files_label(language, keep.files.len()));
    let columns = hbox(12);
    columns.append(&side(texts.keeps, &kept));
    columns.append(&side(texts.comes, &words::plan_lines(language, &plan)));
    columns.append(&side(texts.lost, &[words::lost_line(language, &other.title)]));
    stage.body.append(&columns);

    let dirs = app.environment.dirs.clone();
    stage.body.append(&label(texts.backup_plan, &["small"]));
    let place = label(&merge_backup_dir(&dirs).to_string_lossy(), &["small", "muted"]);
    place.set_selectable(true);
    stage.body.append(&place);
    stage.body.append(&label(texts.backup_delete, &["small", "muted"]));
    stage.body.append(&label(texts.no_undo, &["small"]));

    let row = hbox(8);
    row.set_halign(gtk::Align::End);
    let cancel = stage.close_button(texts.cancel);
    row.append(&cancel);
    let swap = {
        let (app, stage, done) = (Rc::clone(app), stage.clone(), Rc::clone(&done));
        let (keep_id, other_id) = (keep.edition_id, other.edition_id);
        button(texts.swap, &[], move || compare(&app, &stage, other_id, keep_id, Rc::clone(&done)))
    };
    row.append(&swap);
    let go = {
        let (app, stage, done) = (Rc::clone(app), stage.clone(), done);
        let (keep_id, other_id) = (keep.edition_id, other.edition_id);
        classed(button(texts.confirm_merge, &["primary"], move || {
            // Desativa tudo ao confirmar: um segundo clique não pode iniciar outra mesclagem.
            stage.body.set_sensitive(false);
            stage.window.set_deletable(false);
            let Some(library) = app.library() else { return };
            let (app, stage, done, dirs) = (Rc::clone(&app), stage.clone(), Rc::clone(&done), dirs.clone());
            let next = Rc::clone(&app);
            next.background(async move {
                let merged = gio::spawn_blocking(move || library.merge_editions(&dirs, keep_id, other_id)).await;
                let texts = words::texts(app.language());
                stage.body.set_sensitive(true);
                stage.window.set_deletable(true);
                match merged {
                    Ok(Ok(report)) => {
                        stage.clear();
                        stage.body.append(&label(texts.merged, &["h2"]));
                        stage.body.append(&label(texts.backup_where, &["small"]));
                        let path = label(&report.backup.to_string_lossy(), &["small", "muted"]);
                        path.set_selectable(true);
                        stage.body.append(&path);
                        stage.body.append(&label(texts.backup_delete, &["small", "muted"]));
                        stage.body.append(&label(texts.no_undo, &["small"]));
                        stage.body.append(&stage.close_button(texts.close));
                        app.refresh();
                        // A ficha aberta era a do livro que sumiu? Vai para o que ficou.
                        if matches!(app.state.borrow().screen, Screen::Book(id) if id == other_id) {
                            app.go(Screen::Book(report.kept));
                        }
                        done();
                    }
                    Ok(Err(error)) => stage.note(&app, &fail_text(&app, &error)),
                    Err(_) => stage.note(&app, words::refusal(app.language(), mai_app::MergeRefusal::BackupFailed)),
                }
            });
        }), &[])
    };
    row.append(&go);
    stage.body.append(&row);
    cancel.grab_focus();
}
