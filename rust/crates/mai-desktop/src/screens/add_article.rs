//! Artigo por DOI ou arXiv (SPEC-DB, parte A): busca, conferência, cadastro e, se a pessoa quiser, o PDF aberto.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use mai_app::{
    download_host, find_open_pdf, lookup_work, open_download, parse_work, AppError, AttachOutcome, DownloadError,
    PdfSource, RegisterOutcome, WorkMatch,
};
use mai_desktop_core::{Kind, Screen};

use crate::app::App;
use crate::widgets::{button, close_on_escape, hbox, label, vbox};

/// Pergunta sim ou não, sobre a janela `parent`.
async fn confirm(parent: &gtk::Window, message: String, detail: String, accept: &str) -> bool {
    let dialog = gtk::AlertDialog::builder()
        .message(message)
        .detail(detail)
        .modal(true)
        .buttons(["Cancelar", accept])
        .cancel_button(0)
        .default_button(0)
        .build();
    matches!(dialog.choose_future(Some(parent)).await, Ok(1))
}

fn host_warning(host: &str) -> String {
    let mut detail = "O site do PDF vê o seu endereço IP. Nada do seu acervo é enviado.".to_owned();
    if host.split('.').any(|part| part.starts_with("xn--")) {
        detail.push_str("\n\nAtenção: este endereço usa letras de outro alfabeto.");
    }
    detail
}

fn preview_text(work: &WorkMatch) -> String {
    let mut lines = vec![work.title.clone()];
    if !work.authors.is_empty() {
        let mut names = work.authors.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
        if work.authors.len() > 6 {
            names.push_str(" et al.");
        }
        lines.push(names);
    }
    let mut facts = vec![mai_core::csl::type_label(work.item_type).to_owned()];
    facts.extend(work.container.clone());
    facts.extend(work.year.map(|y| y.to_string()));
    facts.push(format!("fonte: {}", work.source));
    lines.push(facts.join(" · "));
    lines.join("\n")
}

/// Mostra um recado sobre a janela principal (não é erro: o cadastro deu certo).
fn inform(app: &App, message: &str, detail: &str) {
    gtk::AlertDialog::builder().message(message).detail(detail).buttons(["Fechar"]).modal(true).build().show(Some(app.window()));
}

pub(crate) fn open(app: &Rc<App>) {
    let Some(library) = app.library() else { return };
    let window = gtk::Window::builder()
        .title("Adicionar artigo")
        .transient_for(app.window())
        .modal(true)
        .destroy_with_parent(true)
        .default_width(560)
        .build();
    window.set_widget_name("add-article-window");
    window.add_css_class("mai");
    close_on_escape(&window);
    let content = vbox(12);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(20);
    content.set_margin_end(20);
    content.append(&label("Artigo por DOI ou arXiv", &["h2"]));

    if !app.allows(mai_app::LookupKind::Articles) {
        let reason = if app.environment.online {
            "A busca por identificador está desligada em Configurações → Internet."
        } else {
            "A busca por identificador está indisponível nesta sessão offline."
        };
        content.append(&label(reason, &[]));
        content.append(&label("Você pode importar referências de um arquivo sem acessar a internet.", &["muted"]));
        let actions = hbox(8);
        actions.set_halign(gtk::Align::End);
        let weak = window.downgrade();
        actions.append(&button("Fechar", &[], move || {
            if let Some(w) = weak.upgrade() { w.close(); }
        }));
        if app.environment.online {
            let (next, weak) = (app.clone(), window.downgrade());
            actions.append(&button("Configurações", &[], move || {
                if let Some(w) = weak.upgrade() {
                    w.close();
                    next.go(Screen::Data);
                }
            }));
        }
        let (next, weak) = (app.clone(), window.downgrade());
        actions.append(&button("Importar referências…", &["primary"], move || {
            if let Some(w) = weak.upgrade() {
                w.close();
                super::interchange::choose(&next, None);
            }
        }));
        content.append(&actions);
        window.set_child(Some(&content));
        window.present();
        return;
    }

    let row = hbox(8);
    let term = gtk::Entry::builder().hexpand(true).max_length(400).build();
    term.set_widget_name("work-id");
    term.set_placeholder_text(Some("10.1000/xyz123, arXiv:1706.03762 ou o link"));
    term.update_property(&[gtk::accessible::Property::Label("DOI ou arXiv")]);
    let search = gtk::Button::with_label("Buscar");
    search.set_widget_name("work-lookup");
    row.append(&term);
    row.append(&search);
    content.append(&row);
    content.append(&label(
        "O identificador vai ao Crossref e, se preciso, ao DataCite. Nada do seu acervo é enviado.",
        &["muted", "small"],
    ));

    let preview = label("", &["panel"]);
    preview.set_widget_name("work-preview");
    preview.set_selectable(true);
    preview.set_visible(false);
    content.append(&preview);

    let pdf = gtk::CheckButton::with_label("Baixar o PDF aberto, se houver");
    pdf.set_widget_name("work-pdf");
    pdf.set_active(true);
    content.append(&pdf);
    let europe = gtk::CheckButton::with_label("Usar Europe PMC (versão 1) para DOI fora do arXiv");
    europe.set_widget_name("work-europe-pmc");
    pdf.bind_property("active", &europe, "sensitive").sync_create().build();
    content.append(&europe);
    content.append(&label(
        "Por padrão, o DOI vai ao OpenAlex. Com Europe PMC, www.ebi.ac.uk recebe o DOI e pmc-oa-opendata.s3.amazonaws.com recebe o PMCID. Os sites consultados veem seu IP.",
        &["muted", "small"],
    ));

    let feedback = label("", &["muted"]);
    feedback.set_widget_name("work-feedback");
    feedback.set_visible(false);
    content.append(&feedback);

    let actions = hbox(8);
    actions.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancelar");
    let weak_window = window.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(window) = weak_window.upgrade() {
            window.close();
        }
    });
    let add = gtk::Button::with_label("Adicionar");
    add.add_css_class("suggested-action");
    add.set_widget_name("work-add");
    add.set_sensitive(false);
    actions.append(&cancel);
    actions.append(&add);
    content.append(&actions);
    window.set_child(Some(&content));

    let say = {
        let feedback = feedback.downgrade();
        move |text: &str| {
            if let Some(feedback) = feedback.upgrade() {
                feedback.set_text(text);
                feedback.set_visible(!text.is_empty());
            }
        }
    };
    let found: Rc<RefCell<Option<WorkMatch>>> = Rc::new(RefCell::new(None));
    {
        let weak_search = search.downgrade();
        term.connect_activate(move |_| {
            if let Some(button) = weak_search.upgrade().filter(|b| b.is_sensitive()) {
                button.emit_clicked();
            }
        });
        let (found, add, preview, say) = (Rc::clone(&found), add.downgrade(), preview.downgrade(), say.clone());
        term.connect_changed(move |_| {
            *found.borrow_mut() = None;
            if let Some(add) = add.upgrade() {
                add.set_sensitive(false);
            }
            if let Some(preview) = preview.upgrade() {
                preview.set_visible(false);
            }
            say("");
        });
    }

    let weak_app = Rc::downgrade(app);
    let (found_slot, weak_term, weak_add, weak_preview) = (Rc::clone(&found), term.downgrade(), add.downgrade(), preview.downgrade());
    let say_lookup = say.clone();
    search.connect_clicked(move |search| {
        let (Some(app), Some(term), Some(add), Some(preview)) =
            (weak_app.upgrade(), weak_term.upgrade(), weak_add.upgrade(), weak_preview.upgrade()) else { return };
        let id = match parse_work(&term.text()) {
            Ok(id) => id,
            Err(error) => return say_lookup(&error.message()),
        };
        say_lookup("Buscando…");
        search.set_sensitive(false);
        term.set_sensitive(false);
        let online = Arc::clone(&app.article_online);
        let (search, found, say) = (search.clone(), Rc::clone(&found_slot), say_lookup.clone());
        app.background(async move {
            let answer = gio::spawn_blocking(move || lookup_work(&id, &online)).await;
            search.set_sensitive(true);
            term.set_sensitive(true);
            match answer {
                Ok(Ok(work)) => {
                    preview.set_text(&preview_text(&work));
                    preview.set_visible(true);
                    say(if mai_core::csl::kind(work.item_type) == Kind::Article {
                        "Confira os dados e use \"Adicionar\"."
                    } else {
                        "Confira os dados: o catálogo não diz que é um artigo. \"Adicionar\" cadastra mesmo assim."
                    });
                    *found.borrow_mut() = Some(work);
                    add.set_sensitive(true);
                }
                Ok(Err(error)) => say(&error.message()),
                Err(_) => say("Falha interna ao consultar os catálogos."),
            }
        });
    });

    let weak_app = Rc::downgrade(app);
    let (weak_window, weak_content, weak_pdf) = (window.downgrade(), content.downgrade(), pdf.downgrade());
    add.connect_clicked(move |_| {
        let (Some(app), Some(window), Some(content), Some(pdf)) =
            (weak_app.upgrade(), weak_window.upgrade(), weak_content.upgrade(), weak_pdf.upgrade()) else { return };
        let Some(work) = found.borrow().clone() else { return };
        // Um fluxo por vez: a janela fica travada até o fim.
        content.set_sensitive(false);
        window.set_deletable(false);
        let want_pdf = pdf.is_active();
        let use_europe = europe.is_active() && matches!(work.id, mai_app::WorkId::Doi(_));
        let (library, say, handle) = (library.clone(), say.clone(), Rc::clone(&app));
        handle.background(async move {
            say("Cadastrando…");
            let registered = {
                let (library, work) = (library.clone(), work.clone());
                gio::spawn_blocking(move || library.register_work(&work)).await
            };
            let id = match registered {
                Ok(Ok(RegisterOutcome::Added(id))) => id,
                Ok(Ok(RegisterOutcome::Exists(id))) => {
                    window.set_deletable(true);
                    window.close();
                    app.go(Screen::Book(id));
                    inform(&app, "Esse artigo já está no seu acervo", "Nada foi gravado. A ficha dele está aberta.");
                    return;
                }
                Ok(Err(error)) => {
                    say(&error.message());
                    content.set_sensitive(true);
                    window.set_deletable(true);
                    return;
                }
                Err(_) => {
                    say("Falha interna ao cadastrar.");
                    content.set_sensitive(true);
                    window.set_deletable(true);
                    return;
                }
            };
            app.refresh();
            let note = if want_pdf { fetch_pdf(&app, &window, &library, id, &work, use_europe, &say).await } else { None };
            window.set_deletable(true);
            window.close();
            app.refresh();
            app.go(Screen::Book(id));
            if let Some((message, detail)) = note {
                inform(&app, &message, &detail);
            }
        });
    });
    window.present();
    term.grab_focus();
}

/// DB-4 a DB-6: acha o PDF, pede confirmação do host (e de cada troca de host) e anexa. Devolve o recado final,
/// se houver; o cadastro já está gravado e não depende disto.
async fn fetch_pdf(
    app: &Rc<App>,
    window: &gtk::Window,
    library: &std::sync::Arc<mai_app::Library>,
    id: i64,
    work: &WorkMatch,
    europe: bool,
    say: &impl Fn(&str),
) -> Option<(String, String)> {
    let saved = "Artigo cadastrado sem arquivo".to_owned();
    say("Procurando o PDF aberto…");
    // A chave viva: desligar a busca online em Configurações impede novos pedidos e para o download no próximo pedaço.
    let online = Arc::clone(&app.article_online);
    let (work_id, flag) = (work.id.clone(), Arc::clone(&online));
    let provider = if europe { "Europe PMC" } else { "OpenAlex" };
    let source = gio::spawn_blocking(move || {
        if europe { mai_app::find_europe_pmc_pdf(&work_id.doi(), &flag) } else { find_open_pdf(&work_id, &flag) }
    }).await;
    let mut url = match source {
        Ok(Ok(PdfSource::Url(url))) => url,
        Ok(Ok(PdfSource::NoPdf)) => return Some((saved, format!("O {provider} não conhece um PDF aberto direto para esse DOI."))),
        Ok(Ok(PdfSource::PluginOff)) => {
            return Some((saved, "O plugin OpenAlex está desligado em Configurações, então o PDF aberto não foi procurado.".into()))
        }
        Ok(Ok(PdfSource::Unavailable)) => return Some((saved, format!("O {provider} não respondeu agora. Tente de novo mais tarde."))),
        Ok(Err(error)) => return Some((saved, error.message())),
        Err(_) => return Some((saved, "Falha interna ao procurar o PDF.".into())),
    };
    let host = match download_host(&url) {
        Ok(host) => host,
        Err(error) => return Some((saved, format!("O endereço do PDF foi recusado: {error}."))),
    };
    if host != "arxiv.org" && !confirm(window, format!("Baixar o PDF de {host}?"), host_warning(&host), "Baixar").await {
        return Some((saved, "Você preferiu não baixar o PDF.".into()));
    }
    loop {
        say("Baixando o PDF…");
        let (library, target, flag) = (library.clone(), url.clone(), Arc::clone(&online));
        let attached = gio::spawn_blocking(move || library.attach_pdf(id, &open_download(&flag), &target)).await;
        match attached {
            Ok(Ok(AttachOutcome::Attached)) => return None,
            Ok(Ok(AttachOutcome::SameFile(owner))) => {
                let detail = match owner {
                    Some(other) if other != id => format!("Esse mesmo PDF já está no acervo, no item {other}. Nada foi gravado."),
                    _ => "Esse mesmo PDF já está no acervo. Nada foi gravado.".into(),
                };
                return Some((saved, detail));
            }
            Ok(Err(AppError::Download(DownloadError::Redirect { from, to, url: next }))) => {
                let asked = format!("{from} mandou para {to}. Baixar de {to}?");
                if !confirm(window, asked, host_warning(&to), "Baixar").await {
                    return Some((saved, "Você preferiu não seguir para o outro site.".into()));
                }
                url = next;
            }
            Ok(Err(error)) => return Some((saved, error.message())),
            Err(_) => return Some((saved, "Falha interna ao baixar o PDF.".into())),
        }
    }
}
