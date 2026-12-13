//! Aplicar e desfazer a organização pela tela (SPEC P2.2 a P2.6): confirmação, barra de progresso lida do banco
//! a cada 300 ms, resultado e a pergunta ao fechar a janela no meio. Tudo roda por `app.background`.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::sync::Arc;

use mai_app::{AppError, OrganizationRecord, OrganizeOutcome, OrganizePhase, OrganizeReport, UndoReport};
use mai_desktop_core::organize as words;

use crate::app::App;
use crate::widgets::{button, close_on_escape, hbox, label, vbox};

/// Intervalo da leitura do progresso no banco.
const POLL: Duration = Duration::from_millis(300);

/// A janela de uma operação: o corpo é trocado a cada etapa.
#[derive(Clone)]
struct Stage {
    window: gtk::Window,
    body: gtk::Box,
}

impl Stage {
    fn open(app: &App, title: &str) -> Self {
        let window = gtk::Window::builder().title(title).transient_for(app.window()).modal(true)
            .destroy_with_parent(true).default_width(520).build();
        window.add_css_class("mai");
        window.set_widget_name("organize-run");
        close_on_escape(&window);
        let body = vbox(14);
        body.set_margin_top(18);
        body.set_margin_bottom(18);
        body.set_margin_start(20);
        body.set_margin_end(20);
        window.set_child(Some(&body));
        window.present();
        Self { window, body }
    }

    fn clear(&self) {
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

    fn confirm(&self, cancel_text: &str, go: &gtk::Button) {
        let row = hbox(8);
        row.set_halign(gtk::Align::End);
        let cancel = self.close_button(cancel_text);
        row.append(&cancel);
        row.append(go);
        self.body.append(&row);
        self.window.set_deletable(true);
        cancel.grab_focus();
    }

    fn message(&self, app: &App, title: &str, text: &str) {
        self.clear();
        self.window.set_title(Some(title));
        self.window.set_deletable(true);
        let shown = label(text, &[]);
        shown.set_selectable(true);
        self.body.append(&shown);
        let close = self.close_button(words_of(app).close);
        self.body.append(&close);
        close.grab_focus();
    }
}

fn words_of(app: &App) -> words::OrganizeTexts {
    words::texts(app.language())
}

/// "Mover N arquivos": confirma antes de criar o manifesto. Só `plan_organization` o cria.
pub(crate) fn confirm_move(app: &Rc<App>, root: PathBuf, pattern: String, planned: usize) {
    let texts = words_of(app);
    let stage = Stage::open(app, texts.confirm_title);
    let text = words::confirm_move(app.language(), planned, &root.to_string_lossy());
    ask_move(app, &stage, root, pattern, planned, text);
}

fn ask_move(app: &Rc<App>, stage: &Stage, root: PathBuf, pattern: String, planned: usize, text: String) {
    let texts = words_of(app);
    stage.clear();
    stage.body.append(&label(&text, &[]));
    let go = {
        let (app, stage) = (Rc::clone(app), stage.clone());
        button(&words::move_label(app.language(), planned), &["primary"], move || {
            let Some(library) = app.library() else { return };
            if app.state.borrow().imports.running {
                stage.message(&app, words_of(&app).confirm_title, words_of(&app).import_running);
                return;
            }
            // Após a confirmação, nem Esc nem o X podem simular um cancelamento.
            stage.window.set_deletable(false);
            stage.body.set_sensitive(false);
            let (next, stage, root, pattern) = (Rc::clone(&app), stage.clone(), root.clone(), pattern.clone());
            app.background(async move {
                let (path, template) = (root.clone(), pattern.clone());
                let outcome = gio::spawn_blocking(move || library.plan_organization(&path, &template, planned)).await;
                stage.body.set_sensitive(true);
                let texts = words_of(&next);
                match outcome {
                    Ok(Ok(OrganizeOutcome::Planned { manifest_id, .. })) => {
                        progress(&next, &stage, OrganizePhase::Apply, manifest_id);
                    }
                    // O número mudou desde a prévia: mostra o novo e pede a confirmação de novo.
                    Ok(Ok(OrganizeOutcome::Changed { planned: 0 })) => {
                        stage.message(&next, texts.confirm_title, texts.nothing_left);
                    }
                    Ok(Ok(OrganizeOutcome::Changed { planned })) => {
                        let text = words::changed(next.language(), planned, &root.to_string_lossy());
                        ask_move(&next, &stage, root, pattern, planned, text);
                    }
                    Ok(Err(error)) => stage.message(&next, texts.confirm_title, &error.message()),
                    Err(_) => stage.message(&next, texts.confirm_title, &AppError::Io.message()),
                }
            });
        })
    };
    stage.confirm(texts.cancel, &go);
}

/// "Desfazer" de uma linha de "Organizações feitas": pede confirmação e chama `rollback_manifest`.
pub(crate) fn confirm_undo(app: &Rc<App>, record: OrganizationRecord) {
    let texts = words_of(app);
    let stage = Stage::open(app, texts.undo_title);
    stage.body.append(&label(&words::confirm_undo(app.language(), record.moved, &record.folder), &[]));
    let go = {
        let (app, stage) = (Rc::clone(app), stage.clone());
        button(texts.undo, &["primary"], move || {
            if app.state.borrow().imports.running {
                stage.message(&app, words_of(&app).undo_title, words_of(&app).import_running);
                return;
            }
            progress(&app, &stage, OrganizePhase::Undo, record.manifest_id);
        })
    };
    stage.confirm(texts.cancel, &go);
}

enum Finished {
    Apply(OrganizeReport),
    Undo(UndoReport),
}

/// Barra "X de N", lida do banco a cada 300 ms. Não há "Cancelar": o backend não interrompe, e a tela diz isso.
fn progress(app: &Rc<App>, stage: &Stage, phase: OrganizePhase, manifest_id: i64) {
    let Some(library) = app.library() else { return };
    let texts = words_of(app);
    app.organizing.set(true);
    stage.clear();
    stage.window.set_title(Some(texts.working_title));
    stage.window.set_deletable(false);
    let count = label(&words::progress(app.language(), 0, 0), &["strong"]);
    let bar = gtk::ProgressBar::new();
    stage.body.append(&count);
    stage.body.append(&bar);
    stage.body.append(&label(texts.no_cancel, &["muted", "small"]));

    let total = Rc::new(Cell::new(0_i64));
    let finished = Rc::new(Cell::new(false));
    {
        let (app, stage, library, total, finished) =
            (Rc::clone(app), stage.clone(), Arc::clone(&library), Rc::clone(&total), Rc::clone(&finished));
        let worker = Arc::clone(&library);
        app.clone().background(async move {
            let counted = gio::spawn_blocking(move || library.pending_operations(manifest_id, phase)).await;
            total.set(match counted {
                Ok(Ok(n)) => n,
                _ => 0,
            });
            let done = gio::spawn_blocking(move || match phase {
                OrganizePhase::Apply => worker.apply_organization(manifest_id).map(Finished::Apply),
                OrganizePhase::Undo => worker.undo_organization(manifest_id).map(Finished::Undo),
            })
            .await;
            finished.set(true);
            app.organizing.set(false);
            let language = app.language();
            let text = match done {
                Ok(Ok(Finished::Apply(report))) => words::apply_result(language, &report),
                Ok(Ok(Finished::Undo(report))) => words::undo_result(language, &report),
                Ok(Err(error)) => error.message(),
                Err(_) => AppError::Io.message(),
            };
            stage.message(&app, words_of(&app).result_title, &text);
            app.refresh();
        });
    }
    let language = app.language();
    app.background(async move {
        loop {
            glib::timeout_future(POLL).await;
            if finished.get() {
                break;
            }
            let reader = Arc::clone(&library);
            let pending = gio::spawn_blocking(move || reader.pending_operations(manifest_id, phase)).await;
            let (Ok(Ok(pending)), false) = (pending, finished.get()) else { continue };
            let all = total.get();
            if all > 0 {
                let done = (all - pending).clamp(0, all);
                count.set_text(&words::progress(language, done, all));
                bar.set_fraction(done as f64 / all as f64);
            }
        }
    });
}

/// Fechar a janela com aplicar ou desfazer em curso: "Esperar" (padrão) ou "Fechar mesmo assim" (P2.6).
pub(crate) fn ask_to_quit(app: &Rc<App>) {
    let texts = words_of(app);
    let stage = Stage::open(app, texts.quit_title);
    stage.body.append(&label(texts.quit_body, &[]));
    let row = hbox(8);
    row.set_halign(gtk::Align::End);
    let weak_app = Rc::downgrade(app);
    let anyway = button(texts.quit_anyway, &[], move || {
        if let Some(app) = weak_app.upgrade() {
            app.organizing.set(false);
            app.window().close();
        }
    });
    let wait = stage.close_button(texts.quit_wait);
    wait.add_css_class("primary");
    row.append(&anyway);
    row.append(&wait);
    stage.body.append(&row);
    wait.grab_focus();
}
