//! Atualização na interface (SPEC-UPD §3): busca ao abrir, cartão, instalação e pedido de reinício.
//! Rede e disco rodam fora da thread da interface; o `exec` fica na raiz de composição.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib};
use mai_app::update::{
    check_for_update, install, installable, InstallControl, InstallTarget, Offer, UpdateError,
};
use mai_app::UpdatesConfig;
use mai_core::version::Version;
use mai_desktop_core::update::{failure_of, CardFailure, CardState};

use crate::app::App;
use crate::screens;

/// Onde "Reiniciar agora" deixa a instalação que a raiz de composição vai reexecutar depois do laço.
pub type RestartSlot = Rc<RefCell<Option<Arc<InstallTarget>>>>;

/// O cartão de uma oferta e o que ele precisa para instalar.
#[derive(Clone)]
pub(crate) struct UpdateCard {
    pub offer: Offer,
    /// `None`: sem pasta de instalação conferida (R5); o cartão só abre a página.
    pub target: Option<Arc<InstallTarget>>,
    pub state: CardState,
    pub cancel: Arc<AtomicBool>,
}

impl App {
    /// Liga a busca ao abrir. `exe` é o `current_exe()` resolvido na abertura. Sem a condição de R1, não faz nada.
    pub fn enable_updates(self: &Rc<Self>, exe: Option<PathBuf>, restart: RestartSlot) {
        *self.restart.borrow_mut() = Some(restart);
        let Some(current) = Version::parse(env!("CARGO_PKG_VERSION")) else { return };
        let (online, privacy) = (self.environment.online, self.online_lookups());
        let path = self.environment.dirs.updates_file();
        let app = Rc::clone(self);
        self.update_background(async move {
            let found = gio::spawn_blocking(move || {
                let offer = check_for_update(online, privacy, UpdatesConfig::load(&path), current)?;
                let target = exe.and_then(|exe| installable(&exe).ok()).map(Arc::new);
                Ok::<_, UpdateError>((offer, target))
            })
            .await;
            match found {
                Ok(Ok((offer, target))) => app.show_update_offer(offer, target),
                Ok(Err(error)) if error.is_quiet() => {}
                Ok(Err(error)) => eprintln!("mai-desktop: atualização: {}", error.class()),
                Err(_) => eprintln!("mai-desktop: atualização: falha interna"),
            }
        });
    }

    /// Mostra o cartão de uma oferta já validada (a busca e os testes chamam aqui).
    pub fn show_update_offer(self: &Rc<Self>, offer: Offer, target: Option<Arc<InstallTarget>>) {
        self.state.borrow_mut().update =
            Some(UpdateCard { offer, target, state: CardState::Offer, cancel: Arc::default() });
        self.render_update(false);
    }

    fn update_background(self: &Rc<Self>, work: impl Future<Output = ()> + 'static) {
        self.update_jobs.set(self.update_jobs.get() + 1);
        let app = Rc::clone(self);
        self.background(async move {
            work.await;
            app.update_jobs.set(app.update_jobs.get() - 1);
        });
    }

    /// Reinício bloqueado por trabalho em andamento (R14), sem contar a própria atualização.
    fn restart_blocked(&self) -> bool {
        // A busca de metadados não prende o reinício: ao fechar, ela para onde está.
        !self.settled_except(self.update_jobs.get() + self.metadata_jobs.get())
    }

    pub(crate) fn render_update(self: &Rc<Self>, focus: bool) {
        if let Some(old) = self.update_layer.borrow_mut().take() {
            self.overlay.remove_overlay(&old);
        }
        *self.update_progress.borrow_mut() = None;
        let Some(card) = self.state.borrow().update.clone() else { return };
        let built = screens::update::build(self, &card, self.restart_blocked());
        self.overlay.add_overlay(&built.widget);
        *self.update_layer.borrow_mut() = Some(built.widget);
        *self.update_progress.borrow_mut() = built.progress;
        if let (true, Some(first)) = (focus, built.first) {
            first.grab_focus();
        }
    }

    /// Troca o estado do cartão; durante o download só os números mudam, no lugar, para não perder o foco.
    fn set_card_state(self: &Rc<Self>, next: CardState) {
        let same_kind = {
            let mut state = self.state.borrow_mut();
            let Some(card) = state.update.as_mut() else { return };
            let same = std::mem::discriminant(&card.state) == std::mem::discriminant(&next)
                && matches!(next, CardState::Downloading { .. });
            card.state = next.clone();
            same
        };
        if same_kind {
            if let (CardState::Downloading { done, total }, Some((status, bar))) =
                (&next, self.update_progress.borrow().as_ref())
            {
                status.set_text(&mai_desktop_core::update::state_line(self.language(), &next));
                bar.set_fraction(screens::update::fraction(*done, *total));
            }
        } else {
            self.render_update(true);
        }
    }

    pub(crate) fn dismiss_update(self: &Rc<Self>) {
        self.state.borrow_mut().update = None;
        self.render_update(false);
    }

    pub(crate) fn open_update_page(self: &Rc<Self>) {
        let url = self.state.borrow().update.as_ref().map(|card| card.offer.page_url.clone());
        if let Some(url) = url {
            self.launch_uri(&url);
        }
    }

    /// "Pular esta versão": grava `skipped` e tira o cartão.
    pub(crate) fn skip_update(self: &Rc<Self>) {
        let Some(version) = self.state.borrow().update.as_ref().map(|card| card.offer.version) else { return };
        let config = {
            let mut state = self.state.borrow_mut();
            state.updates.skipped = Some(version.to_string());
            state.update = None;
            state.updates.clone()
        };
        self.render_update(false);
        let path = self.environment.dirs.updates_file();
        let app = Rc::clone(self);
        self.background(async move {
            if !matches!(gio::spawn_blocking(move || config.save(&path)).await, Ok(Ok(()))) {
                app.fail("Não foi possível gravar a escolha de pular esta versão.".into());
            }
        });
    }

    /// "Buscar atualizações ao abrir" em Configurações. Escolher regrava o arquivo, inclusive um ilegível.
    pub(crate) fn set_check_updates(self: &Rc<Self>, on: bool) {
        let config = {
            let mut state = self.state.borrow_mut();
            if state.updates.check_on_open == on && !state.updates_broken {
                return;
            }
            state.updates.check_on_open = on;
            state.updates_broken = false;
            state.updates.clone()
        };
        let path = self.environment.dirs.updates_file();
        let app = Rc::clone(self);
        self.background(async move {
            if !matches!(gio::spawn_blocking(move || config.save(&path)).await, Ok(Ok(()))) {
                app.fail("Não foi possível gravar a preferência de atualizações. Ela vale só até fechar a MAI.".into());
            }
        });
        self.render();
    }

    pub(crate) fn cancel_update(self: &Rc<Self>) {
        if let Some(card) = self.state.borrow().update.as_ref() {
            card.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Baixa, confere e troca (R6 a R9). O cartão mostra o progresso e o fim.
    pub(crate) fn install_update(self: &Rc<Self>) {
        let (offer, target, cancel) = {
            let mut state = self.state.borrow_mut();
            let Some(card) = state.update.as_mut() else { return };
            let Some(target) = card.target.clone() else { return };
            if !matches!(card.state, CardState::Offer | CardState::Failed(_)) {
                return;
            }
            card.cancel = Arc::new(AtomicBool::new(false));
            (card.offer.clone(), target, Arc::clone(&card.cancel))
        };
        let total = offer.size;
        if let Some(card) = self.state.borrow_mut().update.as_mut() {
            card.state = CardState::Downloading { done: 0, total };
        }
        self.render_update(true);
        let Some(current) = Version::parse(env!("CARGO_PKG_VERSION")) else { return };
        let progress = Arc::new(AtomicU64::new(0));
        let finished = Rc::new(Cell::new(false));

        let (app, seen, done) = (Rc::clone(self), Arc::clone(&progress), Rc::clone(&finished));
        self.update_background(async move {
            while !done.get() {
                glib::timeout_future(Duration::from_millis(150)).await;
                if done.get() {
                    break;
                }
                let written = seen.load(Ordering::Relaxed);
                app.set_card_state(if written >= total && total > 0 {
                    CardState::Finishing
                } else {
                    CardState::Downloading { done: written, total }
                });
            }
        });

        let app = Rc::clone(self);
        self.update_background(async move {
            let result = gio::spawn_blocking(move || {
                target.clean_stale_parts();
                let control = InstallControl { cancel, ..InstallControl::default() };
                let mut on_progress = |written: u64| progress.store(written, Ordering::Relaxed);
                install(&target, &offer, &current, &control, &mut on_progress)
            })
            .await;
            finished.set(true);
            let next = match result {
                Ok(Ok(_)) => CardState::Ready,
                Ok(Err(error)) => {
                    let failure = failure_of(&error);
                    if failure != CardFailure::Cancelled {
                        eprintln!("mai-desktop: atualização: {}", error.class());
                    }
                    CardState::Failed(failure)
                }
                Err(_) => {
                    eprintln!("mai-desktop: atualização: falha interna");
                    CardState::Failed(CardFailure::Disk)
                }
            };
            let ready = next == CardState::Ready;
            app.set_card_state(next);
            if ready {
                app.watch_restart();
            }
        });
    }

    /// Enquanto o cartão espera o reinício, ativa ou desativa o botão conforme o trabalho em andamento.
    /// Não conta como trabalho da tela (não segura `settled`).
    fn watch_restart(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let mut shown = self.restart_blocked();
        glib::spawn_future_local(async move {
            loop {
                glib::timeout_future(Duration::from_millis(500)).await;
                let Some(app) = weak.upgrade() else { return };
                let ready = matches!(app.state.borrow().update.as_ref().map(|card| &card.state), Some(CardState::Ready));
                if !ready {
                    return;
                }
                let blocked = app.restart_blocked();
                if blocked != shown {
                    shown = blocked;
                    app.render_update(false);
                }
            }
        });
    }

    /// "Reiniciar agora": fecha a janela pelo caminho normal. O `exec` é feito pela raiz de composição, depois do laço.
    pub(crate) fn restart_now(self: &Rc<Self>) {
        if self.restart_blocked() {
            self.render_update(false);
            return;
        }
        let target = {
            let state = self.state.borrow();
            match state.update.as_ref() {
                Some(card) if card.state == CardState::Ready => card.target.clone(),
                _ => None,
            }
        };
        let (Some(target), Some(slot)) = (target, self.restart.borrow().clone()) else { return };
        *slot.borrow_mut() = Some(target);
        self.window.close();
    }
}

