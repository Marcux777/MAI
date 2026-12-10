//! Datas da leitura atual, exibidas apenas no status em que são usadas.
use std::rc::Rc;

use gtk::{gio, prelude::*};
use gtk4 as gtk;
use mai_core::reading::{most_recent, ReadingStatus, UiLanguage};

use crate::{app::App, widgets::{button, hbox, label, panel}};

#[derive(Clone, Copy)]
pub(super) enum DateKind { Start, Finish }

impl DateKind {
    fn status(self) -> ReadingStatus {
        match self { Self::Start => ReadingStatus::Reading, Self::Finish => ReadingStatus::Read }
    }

    fn title(self, lang: UiLanguage) -> &'static str {
        match (self, lang) {
            (Self::Start, UiLanguage::Pt) => "Data de início",
            (Self::Start, UiLanguage::En) => "Start date",
            (Self::Finish, UiLanguage::Pt) => "Data de término",
            (Self::Finish, UiLanguage::En) => "Finish date",
        }
    }
}

pub(super) fn build(app: &Rc<App>, edition_id: i64, kind: DateKind) -> gtk::Box {
    let lang = app.language();
    let card = panel(kind.title(lang));
    card.set_widget_name(match kind { DateKind::Start => "reading-start-card", DateKind::Finish => "reading-finish-card" });
    let Some(library) = app.library() else { return card };
    let weak = card.downgrade();
    let next = Rc::clone(app);
    app.background(async move {
        let result = gio::spawn_blocking(move || library.readings(edition_id)).await;
        let Some(card) = weak.upgrade() else { return };
        let Ok(Ok(readings)) = result else {
            card.append(&label(match lang { UiLanguage::Pt => "Não foi possível carregar a data.", UiLanguage::En => "Could not load the date." }, &["error"]));
            return;
        };
        let Some(reading) = most_recent(&readings).filter(|r| r.status == kind.status()) else { return };
        let current = match kind { DateKind::Start => &reading.started_on, DateKind::Finish => &reading.finished_on };
        let input = gtk::Entry::builder().max_length(10).text(current.as_deref().unwrap_or("")).build();
        input.set_placeholder_text(Some("AAAA-MM-DD"));
        input.set_widget_name(match kind { DateKind::Start => "reading-start-date", DateKind::Finish => "reading-finish-date" });
        input.update_property(&[gtk::accessible::Property::Label(kind.title(lang))]);
        let row = hbox(8);
        row.append(&input);
        let id = reading.edition_id;
        let number = reading.number;
        let save = button(match lang { UiLanguage::Pt => "Salvar data", UiLanguage::En => "Save date" }, &["primary"], move || {
            let value = input.text().trim().to_owned();
            let value = (!value.is_empty()).then_some(value);
            next.write(move |library| match kind {
                DateKind::Start => library.set_reading_start(id, number, value.as_deref()),
                DateKind::Finish => library.set_reading_finish(id, number, value.as_deref()),
            });
        });
        save.set_widget_name(match kind { DateKind::Start => "reading-save-start", DateKind::Finish => "reading-save-finish" });
        row.append(&save);
        card.append(&row);
        card.append(&label(match lang {
            UiLanguage::Pt => "Deixe vazio para remover. Use o formato AAAA-MM-DD.",
            UiLanguage::En => "Leave blank to remove. Use YYYY-MM-DD.",
        }, &["muted", "small"]));
    });
    card
}
