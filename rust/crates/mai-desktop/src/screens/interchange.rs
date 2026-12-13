//! A confirmação usa a prévia original, mesmo se o arquivo mudar enquanto a janela está aberta.
use crate::{
    app::App,
    widgets::{button, close_on_escape, hbox, label, vbox},
};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use mai_app::interchange::FileFormat;
use mai_app::interchange::Preview;
use mai_core::interchange::Format;
use std::{path::PathBuf, rc::Rc};

const FORMATS: [(FileFormat, &str, &str); 5] = [
    (FileFormat::Text(Format::Csl), "CSL-JSON", "json"),
    (FileFormat::Text(Format::Ris), "RIS", "ris"),
    (FileFormat::Text(Format::BibTex), "BibTeX", "bib"),
    (FileFormat::Text(Format::BibLaTex), "BibLaTeX", "bib"),
    (FileFormat::Zotero, "Zotero RDF", "rdf"),
];

pub(super) fn choose(app: &Rc<App>, ids: Option<Vec<i64>>) {
    if ids.as_ref().is_some_and(Vec::is_empty) {
        app.fail("Marque ao menos um item para exportar.".into());
        return;
    }
    if app.library().is_none() {
        return;
    }
    let export = ids.is_some();
    let title = if export {
        "Exportar referências"
    } else {
        "Importar referências"
    };
    let detail = if export {
        "Escolha um nome novo. Os arquivos podem incluir resumos e URLs. Só o pacote privado inclui notas, estantes e PDFs. Os formatos .bib geram chaves de citação para os itens sem chave."
    } else {
        "Escolha o formato do arquivo em UTF-8. Você poderá conferir os registros antes de importar."
    };
    let mut choices = FORMATS.to_vec();
    choices.push((FileFormat::Package, "Pacote privado…", ""));
    if !export {
        choices.push((FileFormat::Web, "Captura do navegador…", "maiweb"));
    }
    let dialog = gtk::Window::builder()
        .title(title)
        .transient_for(app.window())
        .destroy_with_parent(true)
        .default_width(440)
        .modal(true)
        .build();
    dialog.add_css_class("mai");
    close_on_escape(&dialog);
    let list = vbox(6);
    list.set_margin_top(16);
    list.set_margin_bottom(16);
    list.set_margin_start(20);
    list.set_margin_end(20);
    let help = label(detail, &["muted"]);
    help.set_margin_bottom(6);
    list.append(&help);
    let ids = Rc::new(ids);
    for choice in choices {
        let weak = dialog.downgrade();
        let app = app.session();
        let ids = ids.clone();
        list.append(&button(choice.1, &[], move || {
            let (Some(app), Some(window)) = (app.upgrade(), weak.upgrade()) else {
                return;
            };
            window.close();
            let ids = ids.as_ref().clone();
            if choice.0 == FileFormat::Web {
                pick(&app, None, title, (FileFormat::Web, "Captura MAI", "maiweb"));
            } else if choice.0 == FileFormat::Package {
                let detail = if export {
                    "As notas privadas, estantes e cópias dos PDFs selecionados sairão do acervo. Escolha um nome novo para a pasta. Compartilhe somente com quem pode ler o material."
                } else {
                    "Escolha o RDF da pasta do pacote. A prévia incluirá notas, estantes e PDFs da subpasta files. Só confirme se confiar na origem."
                };
                let confirm = gtk::AlertDialog::builder()
                    .message("Transferir também dados privados?")
                    .detail(detail)
                    .buttons(["Cancelar", "Incluir notas, estantes e PDFs"])
                    .cancel_button(0)
                    .default_button(0)
                    .modal(true)
                    .build();
                let session = app.session();
                confirm.choose(Some(app.window()), gio::Cancellable::NONE, move |reply| {
                    if let (Some(next), Ok(1)) = (session.upgrade(), reply) {
                        pick(
                            &next,
                            ids,
                            title,
                            (FileFormat::Package, "Pacote Zotero RDF", ""),
                        );
                    }
                });
            } else {
                pick(&app, ids, title, choice);
            }
        }));
    }
    let weak = dialog.downgrade();
    let cancel = button("Cancelar", &[], move || {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    cancel.set_halign(gtk::Align::End);
    cancel.set_margin_top(8);
    list.append(&cancel);
    dialog.set_child(Some(&list));
    dialog.present();
}

fn pick(
    app: &Rc<App>,
    ids: Option<Vec<i64>>,
    title: &str,
    (format, name, ext): (FileFormat, &'static str, &str),
) {
    let file = gtk::FileDialog::builder()
        .title(format!("{title} · {name}"))
        .build();
    let session = app.session();
    if let Some(ids) = ids {
        let suggested = if format == FileFormat::Package {
            "pacote-mai".to_owned()
        } else {
            format!("referencias-mai.{ext}")
        };
        file.set_initial_name(Some(&suggested));
        file.save(Some(app.window()), gio::Cancellable::NONE, move |picked| {
            let (Some((next, lib)), Ok(file)) = (session.active(), picked) else { return };
            let Some(path) = file.path() else {
                next.fail("Escolha uma pasta local.".into());
                return;
            };
            next.background(async move {
                let count = ids.len();
                let destination = path.display().to_string();
                let result =
                    gio::spawn_blocking(move || lib.export_references(format, &ids, &path))
                        .await;
                let Some(handle) = session.upgrade() else { return };
                match result {
                    Ok(Ok(notes)) if notes.is_empty() => {
                        let total = mai_desktop_core::plural(count, "referência", "referências");
                        gtk::AlertDialog::builder()
                            .message("Exportação concluída")
                            .detail(format!("{total} em {name}\n{destination}"))
                            .modal(true)
                            .build()
                            .show(Some(handle.window()));
                    }
                    Ok(Ok(notes)) => {
                        let text = notes
                            .into_iter()
                            .map(|(i, n)| format!("{i} · {n}\n"))
                            .collect::<String>();
                        report(
                            &handle,
                            &format!("Referências exportadas em {name} · {count}"),
                            &text,
                            None,
                        );
                    }
                    Ok(Err(e)) => handle.fail(e.message()),
                    Err(_) => handle.fail("Erro interno na exportação.".into()),
                }
            });
        });
    } else {
        file.open(Some(app.window()), gio::Cancellable::NONE, move |picked| {
            let (Some(next), Ok(file)) = (session.upgrade(), picked) else { return };
            let Some(path) = file.path() else {
                next.fail("Escolha um arquivo local.".into());
                return;
            };
            preview(&next, format, path);
        });
    }
}

pub(crate) fn preview(app: &Rc<App>, format: FileFormat, path: PathBuf) {
    let Some(lib) = app.library() else {
        return;
    };
    let session = app.session();
    app.background(async move {
        let result = gio::spawn_blocking(move || lib.preview_references(format, &path)).await;
        let Some(next) = session.upgrade() else { return };
        match result {
            Ok(Ok(batch)) => {
                let mut text = String::new();
                let mut valid = 0;
                for (i, row) in batch.rows().iter().enumerate() {
                    let description = match &row.item {
                        Ok(item) => {
                            valid += 1;
                            item.fields["title"].clone()
                        }
                        Err(error) => format!("Recusado · {error}"),
                    };
                    text.push_str(&format!("{}   {description}\n", i + 1));
                    for note in &row.warnings {
                        text.push_str(&format!("     {note}\n"));
                    }
                    text.push('\n');
                }
                let total = batch.rows().len();
                let confirm = (valid > 0).then_some(batch);
                report(
                    &next,
                    &format!("Prévia · {valid} de {total} para importar"),
                    &text,
                    confirm,
                );
            }
            Ok(Err(e)) => next.fail(e.message()),
            Err(_) => next.fail("Erro interno ao abrir a prévia.".into()),
        }
    });
}

fn report(app: &Rc<App>, title: &str, text: &str, confirm: Option<Preview>) {
    let window = gtk::Window::builder()
        .title(title)
        .transient_for(app.window())
        .modal(true)
        .destroy_with_parent(true)
        .default_width(660)
        .default_height(470)
        .build();
    window.add_css_class("mai");
    close_on_escape(&window);
    window.set_widget_name(if confirm.is_some() {
        "import-preview"
    } else {
        "exchange-report"
    });
    let frame = vbox(14);
    frame.set_margin_top(16);
    frame.set_margin_bottom(16);
    frame.set_margin_start(18);
    frame.set_margin_end(18);
    if confirm.is_some() {
        frame.append(&label("Só os registros válidos serão importados. A MAI verifica conflitos ao gravar e preserva as referências existentes.",&["muted"]));
    }
    let view = gtk::TextView::builder()
        .editable(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(10)
        .right_margin(10)
        .top_margin(10)
        .bottom_margin(10)
        .build();
    view.buffer().set_text(if text.is_empty() {
        "Nenhum registro ou aviso."
    } else {
        text
    });
    view.set_widget_name("exchange-content");
    frame.append(
        &gtk::ScrolledWindow::builder()
            .child(&view)
            .has_frame(true)
            .vexpand(true)
            .build(),
    );
    let actions = hbox(8);
    actions.set_halign(gtk::Align::End);
    let weak = window.downgrade();
    actions.append(&button(
        if confirm.is_some() {
            "Cancelar"
        } else {
            "Fechar"
        },
        &[],
        move || {
            if let Some(w) = weak.upgrade() {
                w.close();
            }
        },
    ));
    if let Some(batch) = confirm {
        let pending = std::cell::RefCell::new(Some(batch));
        let weak = window.downgrade();
        let origin = app.session();
        let commit = button("Importar referências válidas", &["primary"], move || {
            let (Some(window), Some(batch)) =
                (weak.upgrade().filter(|w| w.is_visible()), pending.borrow_mut().take())
            else {
                return;
            };
            window.close();
            let Some((app, source)) = origin.active() else { return };
            let session = origin.clone();
            app.background(async move {
                let result = gio::spawn_blocking(move || source.import_references(batch)).await;
                let Some(next) = session.upgrade() else { return };
                match result {
                    Ok(Ok(rows)) => {
                        let mut text = String::new();
                        let mut count = 0;
                        for row in &rows {
                            let result = match row.result {
                                Ok(id) => {
                                    count += 1;
                                    format!("Edição {id} criada")
                                }
                                Err(reason) => format!("Recusado · {reason}"),
                            };
                            text.push_str(&format!("{}   {result}\n", row.position));
                            for note in &row.warnings {
                                text.push_str(&format!("     {note}\n"));
                            }
                        }
                        next.refresh();
                        report(
                            &next,
                            &format!("Importadas · {count} de {}", rows.len()),
                            &text,
                            None,
                        );
                    }
                    Ok(Err(e)) => next.fail(e.message()),
                    Err(_) => next
                        .fail("Importação interrompida. Confira o acervo antes de repetir.".into()),
                }
            });
        });
        commit.set_widget_name("import-confirm");
        actions.append(&commit);
    }
    frame.append(&actions);
    window.set_child(Some(&frame));
    window.present();
}
