//! Cartão de atualização no canto inferior esquerdo (SPEC-UPD R13). Não é modal e não toma o foco.
//! Todo texto entra como texto puro; as novidades vêm do manifesto assinado.

use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use mai_desktop_core::update::{card_texts, state_line, CardState};

use crate::app::App;
use crate::updates::UpdateCard;
use crate::widgets::{button, classed, hbox, label, vbox};

/// O cartão pronto e os pedaços que o progresso atualiza no lugar.
pub(crate) struct Built {
    pub widget: gtk::Widget,
    /// Primeiro botão: recebe o foco só quando a pessoa acabou de agir no cartão.
    pub first: Option<gtk::Widget>,
    pub progress: Option<(gtk::Label, gtk::ProgressBar)>,
}

pub(crate) fn build(app: &Rc<App>, card: &UpdateCard, restart_blocked: bool) -> Built {
    let language = app.language();
    let texts = card_texts(language, &card.offer.version);
    let outer = classed(vbox(10), &["update-card"]);
    outer.set_widget_name("update-card");
    outer.set_halign(gtk::Align::Start);
    outer.set_valign(gtk::Align::End);
    outer.set_margin_start(20);
    outer.set_margin_bottom(20);
    outer.set_width_request(380);
    outer.update_property(&[gtk::accessible::Property::Label(&texts.title)]);

    let title = label(&texts.title, &["h3"]);
    title.set_widget_name("update-title");
    outer.append(&title);
    if matches!(card.state, CardState::Offer) {
        let notes = label(&card.offer.notes, &["muted", "small"]);
        notes.set_widget_name("update-notes");
        outer.append(&notes);
    }

    let mut progress = None;
    let line = state_line(language, &card.state);
    if !line.is_empty() {
        let status = label(&line, &["small"]);
        status.set_widget_name("update-status");
        outer.append(&status);
        if matches!(card.state, CardState::Downloading { .. }) {
            let bar = gtk::ProgressBar::new();
            bar.set_widget_name("update-progress");
            if let CardState::Downloading { done, total } = card.state {
                bar.set_fraction(fraction(done, total));
            }
            outer.append(&bar);
            progress = Some((status, bar));
        }
    }

    let buttons = hbox(8);
    buttons.set_halign(gtk::Align::End);
    let named = |name: &str, button: gtk::Button| {
        button.set_widget_name(name);
        button
    };
    let mut first: Option<gtk::Widget> = None;
    let mut add = |button: gtk::Button| {
        first.get_or_insert_with(|| button.clone().upcast());
        buttons.append(&button);
    };
    let skip = |app: &Rc<App>| {
        let handle = Rc::clone(app);
        named("update-skip", button(texts.skip, &[], move || handle.skip_update()))
    };
    let later = |app: &Rc<App>| {
        let handle = Rc::clone(app);
        named("update-later", button(texts.later, &[], move || handle.dismiss_update()))
    };
    let install_or_page = |app: &Rc<App>| {
        let handle = Rc::clone(app);
        if card.target.is_some() {
            named("update-install", button(texts.install, &["primary"], move || handle.install_update()))
        } else {
            named("update-page", button(texts.open_page, &["primary"], move || handle.open_update_page()))
        }
    };
    match &card.state {
        CardState::Offer => {
            add(install_or_page(app));
            add(later(app));
            add(skip(app));
        }
        CardState::Downloading { .. } => {
            let handle = Rc::clone(app);
            add(named("update-cancel", button(texts.cancel, &[], move || handle.cancel_update())));
        }
        CardState::Finishing => {}
        CardState::Ready => {
            let handle = Rc::clone(app);
            let restart = named("update-restart", button(texts.restart, &["primary"], move || handle.restart_now()));
            restart.set_sensitive(!restart_blocked);
            add(restart);
            add(later(app));
            if restart_blocked {
                let why = label(texts.restart_busy, &["muted", "small"]);
                why.set_widget_name("update-restart-why");
                outer.append(&why);
            }
        }
        CardState::Failed(_) => {
            add(install_or_page(app));
            add(later(app));
        }
    }
    outer.append(&buttons);
    Built { widget: outer.upcast(), first, progress }
}

pub(crate) fn fraction(done: u64, total: u64) -> f64 {
    if total == 0 { 0.0 } else { (done as f64 / total as f64).clamp(0.0, 1.0) }
}
