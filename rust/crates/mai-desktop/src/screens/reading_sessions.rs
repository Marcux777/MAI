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
                library.reading_ratings(edition_id)?,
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
        let Ok(Ok((readings, sessions, ratings))) = result else {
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
        let latest = readings.iter().map(|r| r.number).max();
        for reading in readings.into_iter().rev() {
            let active = Some(reading.number) == latest;
            let rating = ratings.get(&reading.number).copied();
            if active && reading.status == ReadingStatus::Read {
                let stars = panel(text(lang,"Sua avaliação","Your rating"));
                stars.set_widget_name("book-reading-rating");
                stars.append(&super::book::stars(&next,edition_id,rating));
                let hint = label(text(
                    lang,
                    "As estrelas avaliam esta leitura. Ao limpar, a estante mostra a última avaliação disponível da obra.",
                    "Stars rate this reading. Clearing them leaves the latest available rating for this work on the shelf.",
                ), &["muted"]);
                hint.set_wrap(true);
                stars.append(&hint);
                card.append(&stars);
            }
            if active && matches!(reading.status,ReadingStatus::Paused | ReadingStatus::Abandoned) {
                let (row,page) = field(lang,"Página de parada","Stopped at","stop-page",10,"");
                if let Some(saved) = reading.stopped_at_page.or(reading.current_page) {
                    page.set_text(&saved.to_string());
                }
                let handle = next.clone();
                let number = reading.number;
                let save = button(text(lang,"Salvar página","Save page"), &["primary"], move || {
                    let Ok(value) = page.text().trim().parse::<i32>() else {
                        handle.fail(text(lang,"Informe uma página inteira.","Enter a whole page number.").into());
                        return;
                    };
                    handle.write(move |library| library.set_stop_page(edition_id,number,value));
                });
                save.set_widget_name("stop-save");
                row.append(&save);
                card.append(&row);
            }
            if !active {
                let summary = format!("{} · {} → {} · ★ {}", reading.status.label(lang),
                    reading.started_on.as_deref().unwrap_or("—"), reading.finished_on.as_deref().unwrap_or("—"),
                    rating.map(mai_desktop_core::decimal).unwrap_or_else(|| "—".into()));
                card.append(&label(&summary,&["muted"]));
            }
            let entries: Vec<_> = sessions
                .iter()
                .filter(|s| s.reading_number == reading.number)
                .cloned()
                .collect();
            let can_edit = active && editable && reading.status == ReadingStatus::Reading;
            card.append(&reading_panel(&next, reading, &entries, can_edit));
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
    let next = Rc::clone(app);
    let number = reading.number;
    let timed_reading = reading.clone();
    let timer = button(
        text(lang, "Iniciar cronômetro", "Start timer"),
        &["primary"],
        move || {
            open_timer(&next, &timed_reading);
        },
    );
    timer.set_widget_name(&format!("session-timer-{number}"));
    group.append(&timer);
    group.append(&label(
        text(lang, "Registro manual", "Manual entry"),
        &["strong"],
    ));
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

fn open_timer(app: &Rc<App>, reading: &Reading) {
    use gtk::glib;
    use mai_desktop_core::timer::SessionTimer;
    use std::{cell::RefCell, time::Instant};

    let lang = app.language();
    let Some(library) = app.library() else { return };
    let dialog = gtk::Window::builder()
        .title(text(lang, "Cronômetro de leitura", "Reading timer"))
        .transient_for(app.window())
        .modal(true)
        .destroy_with_parent(true)
        .default_width(460)
        .build();
    dialog.set_widget_name("reading-timer");
    // A pessoa deve escolher salvar ou descartar antes de fechar.
    dialog.connect_close_request(|_| glib::Propagation::Stop);
    dialog.set_deletable(false);
    let body = panel(text(lang, "Tempo de leitura", "Reading time"));
    dialog.set_child(Some(&body));
    let clock = label("00:00:00", &["h2"]);
    clock.set_widget_name("timer-elapsed");
    body.append(&clock);
    let timer = Rc::new(RefCell::new(SessionTimer::default()));
    timer.borrow_mut().resume(Instant::now());
    let tick = timer.clone();
    let weak = clock.downgrade();
    glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
        let Some(clock) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if tick.borrow().running() {
            clock.set_text(&tick.borrow().display(Instant::now()));
        }
        glib::ControlFlow::Continue
    });
    let pause = text(lang, "Pausar", "Pause");
    let resume = text(lang, "Retomar", "Resume");
    let toggle = gtk::Button::with_label(pause);
    toggle.set_widget_name("timer-toggle");
    let control = timer.clone();
    let display = clock.clone();
    toggle.connect_clicked(move |button| {
        let now = Instant::now();
        let mut state = control.borrow_mut();
        if state.running() {
            state.pause(now);
            button.set_label(resume);
        } else {
            state.resume(now);
            button.set_label(pause);
        }
        display.set_text(&state.display(now));
    });
    body.append(&toggle);
    let (row, date) = field(
        lang,
        "Data",
        "Date",
        "timer-date",
        10,
        text(lang, "AAAA-MM-DD", "YYYY-MM-DD"),
    );
    if let Ok(today) = glib::DateTime::now_local().and_then(|d| d.format("%Y-%m-%d")) {
        date.set_text(&today);
    }
    body.append(&row);
    let (row, start) = field(lang, "Página inicial", "Start page", "timer-start", 11, "0");
    start.set_text(&reading.current_page.unwrap_or(0).to_string());
    body.append(&row);
    let (row, end) = field(lang, "Página atual", "Current page", "timer-end", 11, "");
    body.append(&row);
    body.append(&label(
        text(
            lang,
            "Sessões anteriores à mais recente entram só no histórico. Sem uma página atual, a página final pode substituir o progresso em porcentagem.",
            "Sessions dated before the latest session are added to history only. If no current page is set, the ending page can replace percentage-based progress.",
        ),
        &["muted"],
    ));
    let error = label("", &["error"]);
    error.set_visible(false);
    error.connect_label_notify(|label| label.set_visible(!label.label().is_empty()));
    body.append(&error);
    let actions = hbox(8);
    let weak = dialog.downgrade();
    let discard = button(
        text(lang, "Descartar sessão", "Discard session"),
        &[],
        move || {
            if let Some(window) = weak.upgrade() {
                window.destroy();
            }
        },
    );
    actions.append(&discard);
    let save = gtk::Button::with_label(text(lang, "Salvar sessão", "Save session"));
    save.add_css_class("primary");
    save.set_widget_name("timer-save");
    actions.append(&save);
    body.append(&actions);
    let weak = dialog.downgrade();
    let next = app.clone();
    let (id, number) = (reading.edition_id, reading.number);
    let form = body.downgrade();
    save.connect_clicked(move |_| {
        let Some(window) = weak.upgrade() else { return };
        let Some(form) = form.upgrade() else { return };
        if !form.is_sensitive() {
            return;
        }
        let now = Instant::now();
        timer.borrow_mut().pause(now);
        toggle.set_label(resume);
        clock.set_text(&timer.borrow().display(now));
        let seconds = timer.borrow().elapsed(now).as_secs() as i64;
        if seconds == 0 {
            error.set_text(text(
                lang,
                "Retome a leitura até completar um segundo.",
                "Resume reading for at least one second.",
            ));
            return;
        }
        let (Ok(first), Ok(last)) = (
            start.text().trim().parse::<i32>(),
            end.text().trim().parse::<i32>(),
        ) else {
            error.set_text(text(
                lang,
                "Informe as duas páginas em números inteiros.",
                "Enter both pages as whole numbers.",
            ));
            return;
        };
        let day = date.text().trim().to_owned();
        error.set_text("");
        form.set_sensitive(false);
        let library = library.clone();
        let app = next.clone();
        let error = error.clone();
        next.background(async move {
            match gio::spawn_blocking(move || {
                library.create_reading_session(id, number, &day, first, last, seconds)
            })
            .await
            {
                Ok(Ok(_)) => {
                    window.destroy();
                    app.refresh();
                    return;
                }
                Ok(Err(e)) => error.set_text(&e.message()),
                Err(_) => error.set_text(text(
                    lang,
                    "Falha ao salvar a sessão.",
                    "Failed to save session.",
                )),
            }
            form.set_sensitive(true);
        });
    });
    dialog.present();
}
