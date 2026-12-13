use crate::{
    app::App,
    widgets::{button, close_on_escape, hbox, label, vbox},
};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use mai_app::{trash::Removed, Library};
use std::{rc::Rc, sync::Arc};

#[derive(Clone)]
enum Action {
    Discard(i64),
    Restore(Removed),
    Purge(Removed),
}
fn perform(app: &Rc<App>, lib: Arc<Library>, action: Action) {
    if !app.library().is_some_and(|l| Arc::ptr_eq(&l, &lib)) {
        return;
    }
    let a = app.clone();
    app.background(async move {
        let source = lib.clone();
        let result = gio::spawn_blocking(move || match action {
            Action::Discard(id) => source.discard(id),
            Action::Restore(item) => source.restore_entry(&item),
            Action::Purge(item) => source.purge_entry(&item),
        })
        .await;
        if !a.library().is_some_and(|l| Arc::ptr_eq(&l, &lib)) {
            return;
        }
        match result {
            Ok(Ok(())) => {
                if let Some(reader) = a.reader.upgrade() {
                    reader.close()
                }
                a.state.borrow_mut().detail = None;
                a.go(mai_desktop_core::Screen::Library);
                a.refresh();
            }
            Ok(Err(e)) => a.fail(e.message()),
            Err(_) => a.fail("Falha ao alterar a lixeira.".into()),
        }
    });
}
fn frame() -> gtk::Box {
    let body = vbox(14);
    body.set_margin_top(20);
    body.set_margin_bottom(20);
    body.set_margin_start(20);
    body.set_margin_end(20);
    body
}
fn confirm(app: &Rc<App>, lib: Arc<Library>, title: &str, action: Action, list: Option<&gtk::Window>) {
    let permanent = matches!(action, Action::Purge(_));
    let w = gtk::Window::builder()
        .title(if permanent {
            "Excluir definitivamente?"
        } else {
            "Mover para a lixeira?"
        })
        .transient_for(list.unwrap_or_else(|| app.window()))
        .modal(true)
        .destroy_with_parent(true)
        .default_width(480)
        .build();
    w.set_widget_name("trash-confirm");
    w.add_css_class("mai");
    close_on_escape(&w);
    let body = frame();
    body.append(&label(title, &["strong"]));
    let detail = if permanent {
        "A MAI vai apagar a referência, as notas, os destaques e o histórico de leitura desta edição. \
         Os arquivos em disco e as cópias de segurança permanecem. Você não poderá desfazer pela lixeira."
    } else {
        "Você pode restaurar esta edição com seus anexos e notas pela lixeira. Os arquivos ficam no disco."
    };
    body.append(&label(detail, &[]));
    let actions = hbox(10);
    actions.set_halign(gtk::Align::End);
    let weak = w.downgrade();
    let cancel = button("Cancelar", &[], move || {
        if let Some(w) = weak.upgrade() {
            w.close()
        }
    });
    cancel.set_widget_name("trash-cancel");
    actions.append(&cancel);
    let a = app.clone();
    let weak = w.downgrade();
    let list = list.map(|w| w.downgrade());
    let accept = button(
        if permanent {
            "Excluir definitivamente"
        } else {
            "Mover para a lixeira"
        },
        &[],
        move || {
            if let Some(w) = weak.upgrade() {
                w.close();
                if let Some(list) = list.as_ref().and_then(|w| w.upgrade()) {
                    list.close();
                }
                perform(&a, lib.clone(), action.clone())
            }
        },
    );
    accept.set_widget_name("trash-accept");
    actions.append(&accept);
    body.append(&actions);
    w.set_child(Some(&body));
    cancel.grab_focus();
    w.present();
}
pub(super) fn discard(app: &Rc<App>, id: i64) {
    let Some(lib) = app.library() else { return };
    let Some(title) = app
        .state
        .borrow()
        .detail
        .as_ref()
        .map(|v| &v.edition)
        .filter(|v| v.edition_id == id)
        .map(|v| v.title.clone())
    else {
        return;
    };
    confirm(app, lib, &format!("{title} · #{id}"), Action::Discard(id), None)
}
pub(super) fn open(app: &Rc<App>) {
    let Some(lib) = app.library() else { return };
    let a = app.clone();
    app.background(async move {
        let source = lib.clone();
        let result = gio::spawn_blocking(move || source.trash()).await;
        if !a.library().is_some_and(|l| Arc::ptr_eq(&l, &lib)) {
            return;
        }
        let entries = match result {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => return a.fail(e.message()),
            Err(_) => return a.fail("Falha ao abrir a lixeira.".into()),
        };
        let w = gtk::Window::builder()
            .title("Lixeira")
            .transient_for(a.window())
            .modal(true)
            .destroy_with_parent(true)
            .default_width(690)
            .default_height(440)
            .build();
        w.set_widget_name("trash-window");
        w.add_css_class("mai");
        close_on_escape(&w);
        let body = frame();
        if entries.is_empty() {
            body.append(&label("A lixeira está vazia.", &["muted"]))
        }
        for item in entries {
            let row = hbox(10);
            let title = format!("{} · #{}", item.title, item.id);
            let text = label(&format!("{title}\n{} UTC", item.removed_at), &[]);
            text.set_hexpand(true);
            row.append(&text);
            let (next, weak, source, entry) = (a.clone(), w.downgrade(), lib.clone(), item.clone());
            let restore = button("Restaurar", &["primary"], move || {
                if let Some(w) = weak.upgrade() {
                    w.close();
                    perform(&next, source.clone(), Action::Restore(entry.clone()))
                }
            });
            restore.set_widget_name("trash-restore");
            row.append(&restore);
            let (next, weak, source) = (a.clone(), w.downgrade(), lib.clone());
            let purge = button("Excluir…", &[], move || {
                if let Some(w) = weak.upgrade() {
                    confirm(&next, source.clone(), &title, Action::Purge(item.clone()), Some(&w))
                }
            });
            purge.set_widget_name("trash-purge");
            row.append(&purge);
            body.append(&row);
        }
        w.set_child(Some(
            &gtk::ScrolledWindow::builder()
                .child(&body)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .build(),
        ));
        w.present();
    });
}
