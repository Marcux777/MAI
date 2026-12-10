//! RF-PRG-01. All database work runs through Library on the blocking worker.
use crate::{
    app::App,
    widgets::{button, hbox, label, panel, vbox},
};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use mai_core::progress::{page_from_percentage, percentage_from_page};
use mai_core::reading::{Reading, ReadingStatus, UiLanguage};
use mai_app::ReadingProgress;
use std::rc::Rc;

fn text(lang: UiLanguage, pt: &'static str, en: &'static str) -> &'static str {
    match lang {
        UiLanguage::Pt => pt,
        UiLanguage::En => en,
    }
}

/// Resumo visível na ficha quando a edição está sendo lida.
pub(super) fn summary(app: &Rc<App>, total: Option<i32>, progress: Option<ReadingProgress>) -> gtk::Box {
    let lang = app.language();
    let card = vbox(8);
    card.add_css_class("reading-summary");
    card.set_widget_name("book-progress-summary");
    let page = progress.and_then(|p| p.current_page);
    let percent = progress.and_then(|p| p.percentage)
        .or_else(|| percentage_from_page(page, total));
    let description = match (percent, page) {
        (Some(percent), _) => format!("{percent}% {}", text(lang, "lido", "read")),
        (None, Some(page)) => format!("{} {page}", text(lang, "Página", "Page")),
        (None, None) => text(lang, "Comece a registrar seu progresso", "Start tracking your progress").into(),
    };
    let row = hbox(12);
    let title = label(&description, &["strong"]);
    title.set_hexpand(true);
    row.append(&title);
    let next = Rc::clone(app);
    let action = button(text(lang, "Atualizar progresso", "Update progress"), &["primary"], move || {
        next.state.borrow_mut().book_tab = "sessoes".into();
        next.render();
    });
    action.set_widget_name("book-update-progress");
    row.append(&action);
    card.append(&row);
    let bar = gtk::ProgressBar::new();
    bar.set_fraction(f64::from(percent.unwrap_or(0)) / 100.0);
    bar.set_widget_name("book-progress-bar");
    bar.update_property(&[gtk::accessible::Property::Label(text(lang, "Progresso da leitura", "Reading progress"))]);
    card.append(&bar);
    card
}

pub(super) fn build(app: &Rc<App>, edition_id: i64, total: Option<i32>) -> gtk::Box {
    let lang = app.language();
    let column = panel(text(lang, "Progresso de leitura", "Reading progress"));
    column.set_widget_name("reading-progress");
    column.append(&label(
        text(lang, "Carregando leituras…", "Loading readings…"),
        &["muted"],
    ));
    let Some(library) = app.library() else {
        return column;
    };
    let weak_column = column.downgrade();
    let next = Rc::clone(app);
    app.background(async move {
        let result = gio::spawn_blocking(move || library.readings(edition_id)).await;
        let Some(column) = weak_column.upgrade() else {
            return;
        };
        while let Some(child) = column.first_child() {
            column.remove(&child);
        }
        column.append(&label(
            text(lang, "Progresso de leitura", "Reading progress"),
            &["h2"],
        ));
        match result {
            Ok(Ok(readings)) if !readings.iter().any(|reading| reading.status == ReadingStatus::Reading) => column.append(&label(
                text(
                    lang,
                    "Nenhuma leitura em andamento.",
                    "No reading in progress.",
                ),
                &["muted"],
            )),
            Ok(Ok(readings)) => {
                for reading in readings.into_iter().filter(|reading| reading.status == ReadingStatus::Reading) {
                    column.append(&editor(&next, reading, total));
                }
            }
            _ => column.append(&label(
                text(
                    lang,
                    "Não foi possível carregar as leituras.",
                    "Could not load readings.",
                ),
                &["error"],
            )),
        }
    });
    column
}

fn editor(app: &Rc<App>, reading: Reading, total: Option<i32>) -> gtk::Box {
    let lang = app.language();
    let column = vbox(10);
    column.set_widget_name(&format!("progress-reading-{}", reading.number));
    column.append(&label(
        &format!(
            "{} #{} · {}",
            text(lang, "Leitura", "Reading"),
            reading.number,
            reading.status.label(lang)
        ),
        &["strong"],
    ));
    let percent = reading
        .progress_percentage
        .or_else(|| percentage_from_page(reading.current_page, total));
    let description = match (reading.current_page, reading.progress_percentage) {
        (Some(page), _) => format!(
            "{}: {page}{}",
            text(lang, "Página", "Page"),
            total
                .filter(|t| *t > 0)
                .map(|t| format!(" / {t}"))
                .unwrap_or_default()
        ),
        (_, Some(p)) => format!(
            "{p}%{}",
            page_from_percentage(Some(p), total)
                .map(|n| format!(
                    " · {} {n}",
                    text(lang, "página aproximada", "approximate page")
                ))
                .unwrap_or_default()
        ),
        _ => text(lang, "Sem progresso registrado", "No progress recorded").into(),
    };
    column.append(&label(&description, &["muted"]));
    if let Some(p) = percent {
        let bar = gtk::ProgressBar::new();
        bar.set_fraction(f64::from(p) / 100.0);
        bar.set_show_text(true);
        bar.set_text(Some(&format!("{p}%")));
        column.append(&bar);
    }
    let row = hbox(10);
    let mode = gtk::DropDown::from_strings(&[
        text(lang, "Página", "Page"),
        text(lang, "Porcentagem", "Percentage"),
    ]);
    mode.set_selected(u32::from(reading.progress_percentage.is_some()));
    mode.set_widget_name(&format!("progress-mode-{}", reading.number));
    mode.update_property(&[gtk::accessible::Property::Label(text(
        lang,
        "Formato do progresso",
        "Progress format",
    ))]);
    let input = gtk::Entry::builder().max_length(11).hexpand(true).build();
    input.set_widget_name(&format!("progress-value-{}", reading.number));
    input.set_placeholder_text(Some(text(lang, "Número inteiro", "Whole number")));
    input.update_property(&[gtk::accessible::Property::Label(text(
        lang,
        "Valor do progresso",
        "Progress value",
    ))]);
    input.set_text(
        &reading
            .current_page
            .or(reading.progress_percentage)
            .map(|n| n.to_string())
            .unwrap_or_default(),
    );
    let weak_input = input.downgrade();
    mode.connect_selected_notify(move |_| {
        if let Some(input) = weak_input.upgrade() {
            input.set_text("");
        }
    });
    row.append(&mode);
    row.append(&input);
    column.append(&row);
    let error = label("", &["error"]);
    error.set_widget_name(&format!("progress-error-{}", reading.number));
    error.set_visible(false);
    let actions = hbox(10);
    let (weak_app, weak_column, weak_error) =
        (Rc::downgrade(app), column.downgrade(), error.downgrade());
    let (id, number) = (reading.edition_id, reading.number);
    let save = button(
        text(lang, "Salvar progresso", "Save progress"),
        &["primary"],
        move || {
            let (Some(app), Some(column), Some(error)) = (
                weak_app.upgrade(),
                weak_column.upgrade(),
                weak_error.upgrade(),
            ) else {
                return;
            };
            let raw = input.text();
            let value = match raw.trim().parse::<i32>() {
                Ok(value) => value,
                Err(_) => {
                    error.set_text(text(
                        lang,
                        "Informe um número inteiro válido.",
                        "Enter a valid whole number.",
                    ));
                    error.set_visible(true);
                    return;
                }
            };
            let (page, percentage) = if mode.selected() == 0 {
                (Some(value), None)
            } else {
                (None, Some(value))
            };
            save_progress(&app, &column, &error, id, number, page, percentage);
        },
    );
    save.set_widget_name(&format!("progress-save-{number}"));
    actions.append(&save);
    let (weak_app, weak_column, weak_error) =
        (Rc::downgrade(app), column.downgrade(), error.downgrade());
    let clear = button(
        text(lang, "Remover progresso", "Remove progress"),
        &[],
        move || {
            if let (Some(app), Some(column), Some(error)) = (
                weak_app.upgrade(),
                weak_column.upgrade(),
                weak_error.upgrade(),
            ) {
                save_progress(&app, &column, &error, id, number, None, None);
            }
        },
    );
    clear.set_widget_name(&format!("progress-clear-{number}"));
    actions.append(&clear);
    column.append(&actions);
    column.append(&error);
    column
}

fn save_progress(
    app: &Rc<App>,
    column: &gtk::Box,
    error: &gtk::Label,
    id: i64,
    number: i32,
    page: Option<i32>,
    percentage: Option<i32>,
) {
    let Some(library) = app.library() else { return };
    column.set_sensitive(false);
    error.set_visible(false);
    let (column, error, next, lang) = (
        column.downgrade(),
        error.downgrade(),
        Rc::clone(app),
        app.language(),
    );
    app.background(async move {
        let result =
            gio::spawn_blocking(move || library.set_reading_progress(id, number, page, percentage))
                .await;
        if let Ok(Ok(())) = result {
            next.refresh();
            return;
        }
        let (Some(column), Some(error)) = (column.upgrade(), error.upgrade()) else {
            return;
        };
        column.set_sensitive(true);
        let message = match result {
            Ok(Err(mai_app::AppError::Progress(problem))) => match lang {
                UiLanguage::Pt => mai_app::AppError::Progress(problem).message(),
                UiLanguage::En => problem.to_string(),
            },
            Ok(Err(mai_app::AppError::NotFound)) => text(
                lang,
                "Essa leitura não existe mais.",
                "This reading no longer exists.",
            )
            .into(),
            _ => text(
                lang,
                "Não foi possível salvar o progresso.",
                "Could not save progress.",
            )
            .into(),
        };
        error.set_text(&message);
        error.set_visible(true);
    });
}
