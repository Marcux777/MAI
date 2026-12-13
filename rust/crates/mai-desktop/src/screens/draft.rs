//! Proteção de saída dos formulários de referência e destaque. O serviço continua dono da revisão.
use crate::widgets::close_on_escape;
use gtk::{gio, glib, prelude::*};
use gtk4 as gtk;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Editing,
    Confirming,
    Saving,
    Closed,
}

pub(super) enum SaveWhen {
    Changed,
    Selection,
    Title(gtk::Entry),
}

pub(super) struct Draft {
    window: glib::WeakRef<gtk::Window>,
    save: glib::WeakRef<gtk::Button>,
    phase: Cell<Phase>,
    save_when: SaveWhen,
    changed: Box<dyn Fn() -> bool>,
}

/// Consome o pedido agora. Não deixa um fechamento pendente para depois do salvamento.
pub(crate) fn blocks_close(ancestor: &gtk::Window) -> bool {
    gtk::Window::list_toplevels().iter().any(|widget| {
        let Some(editor) = widget.downcast_ref::<gtk::Window>() else {
            return false;
        };
        if !editor.is_visible() || !editor.has_css_class("draft-editor") {
            return false;
        }
        let mut current = editor.transient_for();
        while let Some(parent) = current {
            if &parent == ancestor {
                return true;
            }
            current = parent.transient_for();
        }
        false
    })
}

pub(super) fn protect_parent(parent: &gtk::Window) {
    parent.connect_close_request(|window| {
        if blocks_close(window) {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
}

impl Draft {
    pub(super) fn new(
        window: &gtk::Window,
        save: &gtk::Button,
        save_when: SaveWhen,
        changed: impl Fn() -> bool + 'static,
    ) -> Rc<Self> {
        let draft = Rc::new(Self {
            window: window.downgrade(),
            save: save.downgrade(),
            phase: Cell::new(Phase::Editing),
            save_when,
            changed: Box::new(changed),
        });
        draft.refresh();
        close_on_escape(window);
        window.add_css_class("draft-editor");
        let guard = draft.clone();
        window.connect_close_request(move |window| {
            if guard.phase.get() == Phase::Editing {
                if !(guard.changed)() {
                    guard.phase.set(Phase::Closed);
                    return glib::Propagation::Proceed;
                }
                guard.confirm(window);
            }
            glib::Propagation::Stop
        });
        draft
    }

    fn can_save(&self) -> bool {
        match &self.save_when {
            SaveWhen::Changed => (self.changed)(),
            SaveWhen::Selection => true,
            SaveWhen::Title(entry) => !entry.text().trim().is_empty(),
        }
    }

    fn refresh(&self) {
        if let Some(save) = self.save.upgrade() {
            save.set_sensitive(self.can_save());
        }
    }

    pub(super) fn listener<T>(self: &Rc<Self>) -> impl Fn(&T) + 'static {
        let weak = Rc::downgrade(self);
        move |_| {
            if let Some(draft) = weak.upgrade() {
                draft.refresh();
            }
        }
    }

    fn confirm(self: &Rc<Self>, window: &gtk::Window) {
        self.phase.set(Phase::Confirming);
        window.set_sensitive(false);
        let draft = self.clone();
        gtk::AlertDialog::builder()
            .message("Descartar alterações?")
            .detail("Há alterações que ainda não foram salvas.")
            .buttons(["Continuar editando", "Descartar alterações"])
            .cancel_button(0)
            .default_button(0)
            .modal(true)
            .build()
            .choose(Some(window), gio::Cancellable::NONE, move |answer| {
                if draft.phase.get() == Phase::Confirming {
                    draft.finish(matches!(answer, Ok(1)));
                }
            });
    }

    pub(super) fn begin(&self) -> bool {
        let Some(window) = self.window.upgrade() else {
            return false;
        };
        if self.phase.get() != Phase::Editing || !window.is_visible() || !self.can_save() {
            return false;
        }
        self.phase.set(Phase::Saving);
        window.set_sensitive(false);
        window.set_deletable(false);
        true
    }

    pub(super) fn finish(&self, close: bool) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if close {
            self.phase.set(Phase::Closed);
            window.destroy();
        } else {
            self.phase.set(Phase::Editing);
            window.set_deletable(true);
            window.set_sensitive(true);
            self.refresh();
        }
    }
}
