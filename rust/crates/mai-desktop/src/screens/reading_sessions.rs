//! RF-PRG-02: sessões manuais vinculadas a cada leitura. Banco sempre fora da thread GTK.

use std::rc::Rc;

use gtk::{gio, prelude::*};
use gtk4 as gtk;
use mai_core::{
    reading::{Reading, ReadingStatus, UiLanguage},
    session::ReadingSession,
};

use crate::{
    app::App,
    widgets::{button, hbox, label, panel, vbox},
};

fn text(lang: UiLanguage, pt: &'static str, en: &'static str) -> &'static str {
    match lang {
        UiLanguage::Pt => pt,
        UiLanguage::En => en,
    }
}

pub(super) fn build(app: &Rc<App>, edition_id: i64, editable: bool) -> gtk::Box {
    let lang = app.language();
    let card = panel(text(lang, "Sessões de leitura", "Reading sessions"));
    card.set_widget_name("reading-sessions");
    card.append(&label(
        text(lang, "Carregando sessões…", "Loading sessions…"),
        &["muted"],
    ));
    let Some(library) = app.library() else {
        return card;
    };
    let weak = card.downgrade();
    let next = Rc::clone(app);
    app.background(async move {
        let result = gio::spawn_blocking(move || {
            Ok::<_, mai_app::AppError>((
                library.readings(edition_id)?,
                library.sessions_for_edition(edition_id)?,
            ))
        })
        .await;
        let Some(card) = weak.upgrade() else { return };
        while let Some(child) = card.first_child() {
            card.remove(&child);
        }
        card.append(&label(
            text(lang, "Sessões de leitura", "Reading sessions"),
            &["h2"],
        ));
        let Ok(Ok((readings, sessions))) = result else {
            card.append(&label(
                text(
                    lang,
                    "Não foi possível carregar as sessões.",
                    "Could not load sessions.",
                ),
                &["error"],
            ));
            return;
        };
        let visible: Vec<_> = readings
            .into_iter()
            .filter(|r| {
                if editable {
                    r.status == ReadingStatus::Reading
                } else {
                    r.status == ReadingStatus::Read
                }
            })
            .collect();
        if visible.is_empty() {
            card.append(&label(
                text(lang, "Nenhuma leitura para mostrar.", "No reading to show."),
                &["muted"],
            ));
        }
        for reading in visible {
            let entries: Vec<_> = sessions
                .iter()
                .filter(|s| s.reading_number == reading.number)
                .cloned()
                .collect();
            card.append(&reading_panel(&next, reading, &entries, editable));
        }
    });
    card
}

fn field(
    lang: UiLanguage,
    pt: &'static str,
    en: &'static str,
    name: &str,
    limit: i32,
    hint: &str,
) -> (gtk::Box, gtk::Entry) {
    let row = hbox(8);
    let title = text(lang, pt, en);
    let caption = label(title, &["small"]);
    caption.set_size_request(120, -1);
    row.append(&caption);
    let input = gtk::Entry::builder()
        .max_length(limit)
        .hexpand(true)
        .build();
    input.set_widget_name(name);
    input.set_placeholder_text(Some(hint));
    input.update_property(&[gtk::accessible::Property::Label(title)]);
    row.append(&input);
    (row, input)
}

fn reading_panel(
    app: &Rc<App>,
    reading: Reading,
    sessions: &[ReadingSession],
    editable: bool,
) -> gtk::Box {
    let lang = app.language();
    let group = vbox(8);
    group.set_widget_name(&format!("sessions-reading-{}", reading.number));
    group.append(&label(
        &format!("{} #{}", text(lang, "Leitura", "Reading"), reading.number),
        &["strong"],
    ));
    if sessions.is_empty() {
        group.append(&label(
            text(lang, "Nenhuma sessão registrada.", "No sessions recorded."),
            &["muted"],
        ));
    } else {
        for session in sessions {
            let minutes = session.duration_seconds / 60;
            let seconds = session.duration_seconds % 60;
            let duration = if seconds == 0 {
                format!("{minutes} min")
            } else {
                format!("{minutes} min {seconds} s")
            };
            let item = label(
                &format!(
                    "{} · {} {}–{} · {duration}",
                    session.date,
                    text(lang, "páginas", "pages"),
                    session.start_page,
                    session.end_page
                ),
                &["muted"],
            );
            item.set_widget_name(&format!("reading-session-{}", session.id));
            group.append(&item);
        }
    }
    if !editable {
        return group;
    }
    let (date_row, date) = field(
        lang,
        "Data",
        "Date",
        &format!("session-date-{}", reading.number),
        10,
        "AAAA-MM-DD",
    );
    let (start_row, start) = field(
        lang,
        "Página inicial",
        "Start page",
        &format!("session-start-{}", reading.number),
        11,
        "0",
    );
    let (end_row, end) = field(
        lang,
        "Página final",
        "End page",
        &format!("session-end-{}", reading.number),
        11,
        "0",
    );
    let (duration_row, duration) = field(
        lang,
        "Duração (min)",
        "Duration (min)",
        &format!("session-duration-{}", reading.number),
        9,
        "30",
    );
    for row in [date_row, start_row, end_row, duration_row] {
        group.append(&row);
    }
    let error = label("", &["error"]);
    error.set_widget_name(&format!("session-error-{}", reading.number));
    error.set_visible(false);
    let feedback = error.clone();
    let (id, number) = (reading.edition_id, reading.number);
    let next = Rc::clone(app);
    let save = button(
        text(lang, "Salvar sessão", "Save session"),
        &["primary"],
        move || {
            let date = date.text().trim().to_owned();
            let parsed = (
                start.text().trim().parse::<i32>(),
                end.text().trim().parse::<i32>(),
                duration.text().trim().parse::<i64>(),
            );
            let (Ok(start_page), Ok(end_page), Ok(minutes)) = parsed else {
                feedback.set_text(text(
                    lang,
                    "Informe data, páginas inteiras e duração em minutos.",
                    "Enter a date, whole-number pages, and duration in minutes.",
                ));
                feedback.set_visible(true);
                return;
            };
            let Some(seconds) = minutes.checked_mul(60) else {
                feedback.set_text(text(
                    lang,
                    "Duração fora do limite.",
                    "Duration is out of range.",
                ));
                feedback.set_visible(true);
                return;
            };
            feedback.set_visible(false);
            next.write(move |library| {
                library
                    .create_reading_session(id, number, &date, start_page, end_page, seconds)
                    .map(|_| ())
            });
        },
    );
    save.set_widget_name(&format!("session-save-{}", reading.number));
    group.append(&save);
    group.append(&error);
    group.append(&label(
        text(
            lang,
            "Salvar a sessão também coloca o progresso na página final. Use AAAA-MM-DD.",
            "Saving a session also sets progress to its end page. Use YYYY-MM-DD.",
        ),
        &["muted", "small"],
    ));
    group
}
