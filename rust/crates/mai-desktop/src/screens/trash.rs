use crate::{
    app::App,
    widgets::{button, hbox, label, vbox},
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
fn confirm(app: &Rc<App>, lib: Arc<Library>, title: &str, action: Action) {
    let permanent = matches!(action, Action::Purge(_));
    let w = gtk::Window::builder()
        .title(if permanent {
            "Excluir definitivamente?"
        } else {
            "Mover para a lixeira?"
        })
        .transient_for(app.window())
        .modal(true)
        .destroy_with_parent(true)
        .default_width(480)
        .build();
    w.set_widget_name("trash-confirm");
    let body = frame();
    body.append(&label(title, &["strong"]));
    body.append(&label(if permanent{"Remove a referência, notas, destaques e histórico de leitura do banco atual. Os arquivos em disco e backups anteriores permanecem. A lixeira não poderá restaurar esta edição."}else{"A edição sairá da biblioteca ativa. Você pode restaurá-la com seus anexos e notas pela lixeira. Os arquivos permanecem no disco."},&[]));
    let actions = hbox(10);
    let weak = w.downgrade();
    actions.append(&button("Cancelar", &[], move || {
        if let Some(w) = weak.upgrade() {
            w.close()
        }
    }));
    let a = app.clone();
    let weak = w.downgrade();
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
                perform(&a, lib.clone(), action.clone())
            }
        },
    );
    accept.set_widget_name("trash-accept");
    actions.append(&accept);
    body.append(&actions);
    w.set_child(Some(&body));
    w.present();
}
pub(super) fn discard(app: &Rc<App>, id: i64) {
    let Some(lib) = app.library() else { return };
    let Some(title) = app
        .state
        .borrow()
        .detail
        .as_ref()
        .filter(|v| v.edition_id == id)
        .map(|v| v.title.clone())
    else {
        return;
    };
    confirm(app, lib, &format!("{title} · #{id}"), Action::Discard(id))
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
                    w.close();
                    confirm(&next, source.clone(), &title, Action::Purge(item.clone()))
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
