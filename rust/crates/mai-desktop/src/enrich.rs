//! Busca automática de metadados na interface (SPEC-META M1): começa ao abrir o acervo ou ao ligar
//! as consultas, anda em lotes fora da thread da tela e para entre um livro e outro.

use std::collections::VecDeque;
use std::future::Future;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib};
use mai_desktop_core::enrich as words;

use crate::app::App;
use crate::widgets::{self, classed, hbox, label, vbox};

const BATCH: usize = 10;
/// Capas por lote: cada uma pode levar até 10 s.
const COVER_BATCH: usize = 5;

/// Uma passada sobre o acervo aberto.
#[derive(Clone, Default)]
pub(crate) struct MetadataRun {
    queue: VecDeque<i64>,
    total: usize,
    /// Livros já tratados; o trabalho em segundo plano o avança.
    done: Arc<AtomicUsize>,
    /// Acervo trocado ou fechado: nada mais desta passada.
    cancel: Arc<AtomicBool>,
    /// Há importação: o lote para depois do livro em curso e volta quando ela acabar.
    pause: Arc<AtomicBool>,
    batch_running: bool,
}

impl MetadataRun {
    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

impl App {
    fn metadata_background(self: &Rc<Self>, work: impl Future<Output = ()> + 'static) {
        self.metadata_jobs.set(self.metadata_jobs.get() + 1);
        let app = Rc::clone(self);
        self.background(async move {
            work.await;
            app.metadata_jobs.set(app.metadata_jobs.get() - 1);
        });
    }

    /// Baixa, em lotes pequenos, as capas que os provedores indicaram e que ainda não estão no acervo. A tela
    /// recarrega a cada lote com capa nova; um lote cheio puxa o seguinte.
    pub(crate) fn fetch_covers(self: &Rc<Self>) {
        let Some(library) = self.library() else { return };
        if !self.allows(mai_app::LookupKind::Covers) {
            return;
        }
        let session = Arc::clone(&self.enrich);
        let origin = self.session();
        self.background(async move {
            let saved = gio::spawn_blocking(move || library.download_missing_covers(&session, COVER_BATCH))
                .await
                .unwrap_or(0);
            let Some(app) = origin.upgrade() else { return };
            if saved > 0 {
                app.refresh();
            }
            if saved == COVER_BATCH {
                app.fetch_covers();
            }
        });
    }

    /// "Buscar metadados" de um livro, pelos detalhes rápidos (botão direito). Uma busca por vez; o recado
    /// aparece no próprio painel.
    pub(crate) fn research_metadata(self: &Rc<Self>, id: i64) {
        let Some(library) = self.library() else { return };
        if !self.allows(mai_app::LookupKind::Manual) || self.research_running() {
            return;
        }
        self.state.borrow_mut().research = Some((id, None));
        self.render_quick();
        let session = Arc::clone(&self.enrich);
        let key = self.environment.google_key.clone();
        let busy = Arc::clone(&self.research_busy);
        busy.store(true, Ordering::SeqCst);
        let origin = self.session();
        let on_error = Arc::clone(&busy);
        self.background(async move {
            let found = gio::spawn_blocking(move || {
                let extractor = mai_app::local_extractor();
                let providers = mai_app::online_providers(key, session.online_flag());
                let refs: Vec<_> = providers.iter().map(|p| p.as_ref()).collect();
                let found = library.research_book(id, &extractor, &refs, &session);
                // A trava do acervo sai antes de avisar que a busca acabou.
                drop(library);
                busy.store(false, Ordering::SeqCst);
                found
            })
            .await;
            if found.is_err() {
                on_error.store(false, Ordering::SeqCst);
            }
            let Some(app) = origin.upgrade() else { return };
            let message = match found {
                Ok(Ok(mai_app::SearchState::Identified)) => {
                    "Livro identificado. Só os campos que estavam vazios foram preenchidos.".to_string()
                }
                Ok(Ok(mai_app::SearchState::Review)) => {
                    "Resultado incerto: o livro foi para a fila de revisão, na tela Configurações.".to_string()
                }
                Ok(Ok(mai_app::SearchState::NotFound)) => "Nenhum catálogo encontrou este livro. Nada mudou.".to_string(),
                Ok(Ok(mai_app::SearchState::None)) => {
                    "Os catálogos não responderam. Nada mudou; tente de novo mais tarde.".to_string()
                }
                Ok(Err(e)) => e.message(),
                Err(_) => "Falha interna na busca de metadados.".to_string(),
            };
            app.state.borrow_mut().research = Some((id, Some(message)));
            app.refresh();
            app.fetch_covers();
        });
    }

    /// Há uma busca de livro em curso?
    pub(crate) fn research_running(&self) -> bool {
        self.state.borrow().research.as_ref().is_some_and(|(_, message)| message.is_none())
    }

    pub(crate) fn start_metadata(self: &Rc<Self>) {
        let Some(library) = self.library() else { return };
        if !self.allows(mai_app::LookupKind::Automatic) || self.enrich.halted() || self.state.borrow().metadata.is_some() {
            return;
        }
        let run = MetadataRun::default();
        let cancel = Arc::clone(&run.cancel);
        self.state.borrow_mut().metadata = Some(run);
        let app = Rc::clone(self);
        self.metadata_background(async move {
            let pending = gio::spawn_blocking(move || library.pending_metadata()).await;
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            let ids = pending.ok().and_then(Result::ok).unwrap_or_default();
            if let Some(run) = app.state.borrow_mut().metadata.as_mut() {
                run.total = ids.len();
                run.queue = ids.into();
            }
            app.step_metadata();
        });
    }

    /// O próximo lote, se nada o impede.
    pub(crate) fn step_metadata(self: &Rc<Self>) {
        let Some(library) = self.library() else { return };
        // Lido antes do `borrow_mut`: `online()` também lê o estado, e o pânico do empréstimo duplo
        // matava a tarefa e deixava a barra parada em "0 de N".
        let stop = !self.allows(mai_app::LookupKind::Automatic) || self.enrich.halted();
        let next = {
            let mut state = self.state.borrow_mut();
            let importing = state.imports.running;
            let Some(run) = state.metadata.as_mut() else { return };
            if run.batch_running {
                return;
            }
            run.pause.store(importing, Ordering::SeqCst);
            if stop || run.queue.is_empty() {
                let handled = run.done.load(Ordering::SeqCst);
                state.metadata = None;
                Err(handled > 0)
            } else if importing {
                return;
            } else {
                let size = run.queue.len().min(BATCH);
                run.batch_running = true;
                Ok((run.queue.drain(..size).collect::<Vec<i64>>(), run.clone()))
            }
        };
        self.render_status();
        let (batch, run) = match next {
            Ok(next) => next,
            Err(changed) => {
                if changed {
                    self.refresh();
                }
                self.fetch_covers();
                return;
            }
        };
        let session = Arc::clone(&self.enrich);
        let key = self.environment.google_key.clone();
        let busy = Arc::clone(&self.metadata_busy);
        busy.store(true, Ordering::SeqCst);
        let (done, cancel, pause) = (Arc::clone(&run.done), Arc::clone(&run.cancel), Arc::clone(&run.pause));
        let ids = batch.clone();
        self.watch_progress(Arc::clone(&run.done));
        let app = Rc::clone(self);
        let cancelled = Arc::clone(&run.cancel);
        self.metadata_background(async move {
            let handled = gio::spawn_blocking(move || {
                let extractor = mai_app::local_extractor();
                let providers = mai_app::online_providers(key, session.online_flag());
                let refs: Vec<_> = providers.iter().map(|p| p.as_ref()).collect();
                let handled = library.enrich_books(
                    &ids,
                    &extractor,
                    &refs,
                    &session,
                    &|| !cancel.load(Ordering::SeqCst) && !pause.load(Ordering::SeqCst),
                    &|| {
                        done.fetch_add(1, Ordering::SeqCst);
                    },
                );
                // A trava do acervo sai antes de avisar que o lote acabou.
                drop(library);
                busy.store(false, Ordering::SeqCst);
                handled
            })
            .await
            .unwrap_or_else(|_| {
                app.metadata_busy.store(false, Ordering::SeqCst);
                batch.len()
            });
            if cancelled.load(Ordering::SeqCst) {
                return;
            }
            if let Some(run) = app.state.borrow_mut().metadata.as_mut() {
                run.batch_running = false;
                for &id in batch.iter().skip(handled).rev() {
                    run.queue.push_front(id);
                }
            }
            app.step_metadata();
        });
    }

    /// Atualiza "X de N" enquanto o lote corre.
    fn watch_progress(self: &Rc<Self>, done: Arc<AtomicUsize>) {
        let weak = Rc::downgrade(self);
        let mut shown = done.load(Ordering::SeqCst);
        glib::spawn_future_local(async move {
            loop {
                glib::timeout_future(Duration::from_millis(500)).await;
                let Some(app) = weak.upgrade() else { return };
                let running = app.state.borrow().metadata.as_ref().is_some_and(|run| {
                    run.batch_running && Arc::ptr_eq(&run.done, &done)
                });
                if !running {
                    return;
                }
                let now = done.load(Ordering::SeqCst);
                if now != shown {
                    shown = now;
                    app.render_status();
                }
            }
        });
    }

    /// Importação em curso: o lote para depois do livro atual.
    pub(crate) fn pause_metadata(&self) {
        if let Some(run) = self.state.borrow().metadata.as_ref() {
            run.pause.store(true, Ordering::SeqCst);
        }
    }

    /// Acervo fechado ou trocado, ou app saindo: a passada para depois do livro em curso.
    pub(crate) fn drop_metadata(&self) {
        if let Some(run) = self.state.borrow_mut().metadata.take() {
            run.cancel();
        }
    }

    pub(crate) fn append_metadata_status(self: &Rc<Self>) {
        if !self.allows(mai_app::LookupKind::Automatic) {
            return;
        }
        let (handled, total) = {
            let state = self.state.borrow();
            match state.metadata.as_ref() {
                Some(run) if run.total > 0 && !state.imports.running => (run.done.load(Ordering::SeqCst), run.total),
                _ => return,
            }
        };
        let language = self.language();
        let bar = classed(vbox(6), &["statusbar"]);
        bar.set_widget_name("metadata-status");
        let head = hbox(12);
        let line = label(&words::progress_line(language, handled, total), &["strong"]);
        line.set_hexpand(true);
        head.append(&line);
        let weak = Rc::downgrade(self);
        head.append(&widgets::button(words::texts(language).stop, &[], move || {
            if let Some(app) = weak.upgrade() {
                app.enrich.halt();
                app.drop_metadata();
                app.render_status();
                app.refresh();
            }
        }));
        bar.append(&head);
        let progress = gtk::ProgressBar::new();
        progress.set_fraction(handled as f64 / total as f64);
        bar.append(&progress);
        self.status.append(&bar);
    }
}
