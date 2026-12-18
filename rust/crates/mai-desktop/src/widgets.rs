//! Peças reutilizadas pelas telas. Todo texto do acervo entra como texto puro (sem markup).

use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use mai_desktop_core::{self as core, Book, Shelf, Snapshot};

use crate::app::App;

pub fn vbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

pub fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

pub fn classed<W: IsA<gtk::Widget>>(widget: W, classes: &[&str]) -> W {
    for class in classes {
        widget.add_css_class(class);
    }
    widget
}

pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(text)
        .use_markup(false)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .build();
    classed(label, classes)
}

/// Rótulo curto que nunca quebra.
pub fn tag(text: &str, classes: &[&str]) -> gtk::Label {
    let tag = gtk::Label::new(Some(text));
    tag.set_use_markup(false);
    classed(tag, classes)
}

/// Nomes do acervo podem ocupar várias linhas na lista, mas o botão precisa caber na barra.
pub fn text_menu(values: &[&str], searchable: bool) -> gtk::DropDown {
    let menu = gtk::DropDown::from_strings(values);
    // Definir a expressão reinstala a fábrica padrão do GTK. Personalize as linhas depois.
    menu.set_expression(Some(gtk::StringObject::this_expression("string")));
    menu.set_enable_search(searchable);
    menu.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
    for popup in [false, true] {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(value) = item.item().and_downcast::<gtk::StringObject>() else { return };
            let name = value.string();
            let text = label(&name, &[]);
            if popup {
                text.set_width_chars(44);
                text.set_max_width_chars(48);
            } else {
                text.set_wrap(false);
                text.set_max_width_chars(30);
                text.set_ellipsize(pango::EllipsizeMode::End);
                text.set_tooltip_text(Some(&name));
            }
            item.set_child(Some(&text));
        });
        if popup {
            menu.set_list_factory(Some(&factory));
        } else {
            menu.set_factory(Some(&factory));
        }
    }
    menu
}

pub fn button(text: &str, classes: &[&str], clicked: impl Fn() + 'static) -> gtk::Button {
    let button = gtk::Button::with_label(text);
    button.set_valign(gtk::Align::Center);
    button.connect_clicked(move |_| clicked());
    classed(button, classes)
}

/// Feche o menu antes de abrir outra janela, para devolver o foco ao controle correto.
pub fn menu_entry(popover: &gtk::Popover, name: &str, text: &str, action: impl Fn() + 'static) -> gtk::Button {
    let pop = popover.downgrade();
    let entry = button(text, &["flat"], move || {
        if let Some(pop) = pop.upgrade() {
            pop.popdown();
            action();
        }
    });
    entry.set_widget_name(name);
    entry
}

/// Menu de ações que não precisam ocupar a barra inteira.
pub fn action_menu(app: &Rc<App>, title: &str, entries: &[(&str, &str, fn(&Rc<App>))]) -> gtk::MenuButton {
    let popover = gtk::Popover::new();
    let column = vbox(4);
    for &(name, text, action) in entries {
        let app = app.session();
        column.append(&menu_entry(&popover, name, text, move || {
            if let Some(app) = app.upgrade() {
                action(&app);
            }
        }));
    }
    popover.set_child(Some(&column));
    gtk::MenuButton::builder().label(title).popover(&popover).valign(gtk::Align::Center).build()
}

/// Esc só fecha a janela se o controle em foco não consumiu a tecla.
pub fn close_on_escape(window: &gtk::Window) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Bubble);
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            if let Some(window) = weak.upgrade().filter(|w| w.is_deletable()) {
                window.close();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
}

/// Linha que quebra quando falta largura.
pub fn flow(spacing: u32) -> gtk::FlowBox {
    gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(spacing)
        .row_spacing(spacing)
        .max_children_per_line(40)
        .min_children_per_line(1)
        .halign(gtk::Align::Fill)
        .build()
}

pub fn page_title(title: &str, subtitle: &str) -> gtk::Box {
    let column = vbox(4);
    column.set_hexpand(true);
    column.append(&label(title, &["h1"]));
    if !subtitle.is_empty() {
        column.append(&label(subtitle, &["muted"]));
    }
    column
}

pub fn panel(title: &str) -> gtk::Box {
    let column = classed(vbox(12), &["panel"]);
    if !title.is_empty() {
        column.append(&label(title, &["h2"]));
    }
    column
}

/// Uma nota discreta no fim da tela, fora da área de ações.
pub fn unavailable(items: &[&str]) -> gtk::Label {
    let note = label(&format!("Ainda não disponível · {}", items.join(" · ")), &["muted", "small"]);
    note.set_widget_name("unavailable");
    note
}

/// Largura da capa na prateleira e tamanho da capa em destaque. Na prateleira a altura vem das
/// páginas (`core::cover_height`).
const SHELF_WIDTH: i32 = 140;
const LARGE: (i32, i32) = (190, 285);

fn fallback_cover(book: &Book, width: i32, height: i32, modern: bool) -> gtk::Box {
    let cover = classed(vbox(2), &["cover", &format!("c{}", core::cover_color(&book.title))]);
    cover.set_size_request(width, height);
    cover.set_overflow(gtk::Overflow::Hidden);
    let text = classed(vbox(3), &["cover-text"]);
    if width == SHELF_WIDTH {
        text.add_css_class("compact");
    }
    text.set_valign(gtk::Align::End);
    let title_lines = if modern && width == SHELF_WIDTH { 3 } else { 5 };
    for (value, class, lines) in
        [(&book.title, "cover-title", title_lines), (&book.authors, "cover-author", 2)]
    {
        let line = label(value, &[class]);
        line.set_ellipsize(pango::EllipsizeMode::End);
        line.set_lines(lines);
        line.set_max_width_chars(1);
        text.append(&line);
    }
    // Sobreposto, o texto não entra na medida: um título longo alargava a capa e abria vãos na prateleira.
    let face = gtk::Overlay::new();
    face.set_vexpand(true);
    if modern {
        // A ilustração acompanha a paleta do título e não interfere na medida da capa.
        let art = gtk::DrawingArea::new();
        art.set_widget_name("generated-cover-art");
        let palette = core::cover_color(&book.title);
        art.set_draw_func(move |_, cr, width, height| {
            let w = f64::from(width);
            let h = f64::from(height);
            let x = w * [0.32, 0.5, 0.68][palette % 3];
            cr.set_source_rgba(1.0, 0.87, 0.61, 0.94);
            cr.arc(x, h * 0.21, w * 0.13, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.42);
            cr.set_line_width(1.2);
            for i in 0..6 {
                let y = h * 0.32 + f64::from(i) * 4.0;
                let rise = if palette % 2 == 0 { 0.12 } else { -0.12 };
                cr.move_to(0.0, y);
                cr.curve_to(w * 0.4, y - h * rise, w * 0.6, y + h * rise, w, y);
                let _ = cr.stroke();
            }
        });
        face.set_child(Some(&art));
    }
    face.add_overlay(&text);
    cover.append(&face);
    cover
}

/// Capa local, se aceitável, carregada fora da thread da interface; senão a de reserva.
pub fn cover(app: &Rc<App>, book: &Book, large: bool) -> gtk::Widget {
    let (width, height) =
        if large { LARGE } else { (SHELF_WIDTH, core::cover_height(book.pages)) };
    let holder = vbox(0);
    holder.set_size_request(width, height);
    holder.set_halign(gtk::Align::Start);
    holder.set_valign(gtk::Align::End);
    holder.set_hexpand(false);
    // O título dentro da capa se estica; a capa não pode empurrar a prateleira.
    holder.set_vexpand(false);
    holder.append(&fallback_cover(book, width, height, app.modern_shelves()));
    if let (Some(path), Some(library)) = (book.cover_path.clone(), app.library()) {
        let holder = holder.clone();
        glib::spawn_future_local(async move {
            let loaded = gtk::gio::spawn_blocking(move || library.cover_bytes(&path)).await;
            let Ok(Some(bytes)) = loaded else { return };
            let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)) else {
                return;
            };
            let picture = gtk::Picture::for_paintable(&texture);
            picture.set_content_fit(gtk::ContentFit::Cover);
            picture.set_size_request(width, height);
            picture.set_can_shrink(true);
            picture.set_overflow(gtk::Overflow::Hidden);
            if let Some(old) = holder.first_child() {
                holder.remove(&old);
            }
            holder.append(&classed(picture, &["cover"]));
        });
    }
    holder.upcast()
}

pub fn card(app: &Rc<App>, book: &Book) -> gtk::Button {
    let id = book.id;
    let handle = Rc::clone(app);
    card_with(app, book, move || handle.go(core::Screen::Book(id)))
}

/// O cartão de um livro com outra ação no clique (no modo "Selecionar", marcar em vez de abrir a ficha).
pub fn card_with(app: &Rc<App>, book: &Book, on_click: impl Fn() + 'static) -> gtk::Button {
    let column = vbox(0);
    column.append(&cover(app, book, false));
    let button = classed(gtk::Button::new(), &["card"]);
    button.set_child(Some(&column));
    button.set_valign(gtk::Align::End);
    button.set_halign(gtk::Align::Start);
    button.set_tooltip_text(Some(&format!(
        "{}\nClique: ficha · botão direito ou tecla Menu: detalhes rápidos",
        book.title
    )));
    button.update_property(&[
        gtk::accessible::Property::Label(&format!("{} — {}", book.title, book.authors)),
        gtk::accessible::Property::Description("Abre a ficha. Shift+F10 mostra os detalhes rápidos."),
    ]);
    button.set_widget_name(&format!("book-{}", book.id));
    button.connect_clicked(move |_| on_click());
    quick_details_on(app, &button, book.id);
    button
}

/// Botão direito, toque longo, tecla Menu ou Shift+F10 abrem os detalhes rápidos do livro.
fn quick_details_on(app: &Rc<App>, widget: &gtk::Button, id: i64) {
    let right = gtk::GestureClick::new();
    right.set_button(gdk::BUTTON_SECONDARY);
    let weak = Rc::downgrade(app);
    let target = widget.downgrade();
    right.connect_pressed(move |gesture, _, _, _| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        if let (Some(app), Some(from)) = (weak.upgrade(), target.upgrade()) {
            app.quick(id, Some(from.upcast()));
        }
    });
    widget.add_controller(right);
    let press = gtk::GestureLongPress::new();
    press.set_touch_only(true);
    let weak = Rc::downgrade(app);
    let target = widget.downgrade();
    press.connect_pressed(move |_, _, _| {
        if let (Some(app), Some(from)) = (weak.upgrade(), target.upgrade()) {
            app.quick(id, Some(from.upcast()));
        }
    });
    widget.add_controller(press);
    let keys = gtk::ShortcutController::new();
    let weak = Rc::downgrade(app);
    let target = widget.downgrade();
    let action = gtk::CallbackAction::new(move |_, _| {
        if let (Some(app), Some(from)) = (weak.upgrade(), target.upgrade()) {
            app.quick(id, Some(from.upcast()));
        }
        glib::Propagation::Stop
    });
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Menu|<Shift>F10"),
        Some(action),
    ));
    widget.add_controller(keys);
}

/// Prateleira: título, setas, livros apoiados na tábua e a legenda de cada um.
pub fn shelf(app: &Rc<App>, snapshot: &Snapshot, shelf: &Shelf) -> gtk::Box {
    let modern = app.modern_shelves();
    let outer = if modern { classed(vbox(12), &["shelf-section"]) } else { vbox(8) };
    let head = hbox(8);
    let titles = vbox(2);
    titles.set_hexpand(true);
    titles.append(&label(&shelf.title, &["h2"]));
    titles.append(&label(&shelf.subtitle, &["muted", "small"]));
    head.append(&titles);

    let books = hbox(18);
    if modern {
        books.set_margin_top(7);
    }
    books.set_margin_start(14);
    books.set_margin_end(14);
    let captions = hbox(18);
    captions.set_margin_start(14);
    for id in &shelf.books {
        let Some(book) = core::find(snapshot, *id) else { continue };
        let card = card(app, book);
        books.append(&card);
        let text = app.book_caption(book);
        let caption = if modern {
            tag(&text, &["shelf-caption"])
        } else {
            label(&text, &["muted", "small", "strong"])
        };
        caption.set_size_request(SHELF_WIDTH, -1);
        // A capa tem a borda da lombada além da largura; a legenda segue a largura real do cartão.
        let pair = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        pair.add_widget(&card);
        pair.add_widget(&caption);
        caption.set_max_width_chars(1);
        caption.set_ellipsize(pango::EllipsizeMode::End);
        caption.set_wrap(false);
        captions.append(&caption);
    }
    let stack = vbox(0);
    stack.append(&books);
    let plank = classed(hbox(0), &["plank"]);
    stack.append(&plank);
    captions.set_margin_top(10);
    stack.append(&captions);
    let scroller = gtk::ScrolledWindow::builder()
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hscrollbar_policy(gtk::PolicyType::External)
        .child(&stack)
        .build();
    for (text, name, sign) in [("‹", "Rolar para a esquerda", -1.0), ("›", "Rolar para a direita", 1.0)] {
        let adjustment = scroller.hadjustment();
        let arrow = button(text, &["arrow"], move || {
            adjustment.set_value(adjustment.value() + sign * adjustment.page_size() * 0.8);
        });
        arrow.set_tooltip_text(Some(name));
        arrow.update_property(&[gtk::accessible::Property::Label(name)]);
        let weak = arrow.downgrade();
        let update = move |range: &gtk::Adjustment| {
            let Some(arrow) = weak.upgrade() else { return };
            let end = range.upper() - range.page_size();
            arrow.set_visible(end > range.lower() + 0.5);
            arrow.set_sensitive(if sign < 0.0 {
                range.value() > range.lower() + 0.5
            } else {
                range.value() < end - 0.5
            });
        };
        let range = scroller.hadjustment();
        update(&range);
        range.connect_changed(update.clone());
        range.connect_value_changed(update);
        head.append(&arrow);
    }
    outer.append(&head);
    outer.append(&scroller);
    outer
}

pub fn bar(name: &str, value: i64, max: i64, unit: (&str, &str)) -> gtk::Box {
    let column = vbox(4);
    let line = hbox(8);
    let title = label(name, &[]);
    title.set_hexpand(true);
    line.append(&title);
    line.append(&label(&core::plural(value.max(0) as usize, unit.0, unit.1), &["muted", "small"]));
    column.append(&line);
    let progress = gtk::ProgressBar::new();
    progress.set_fraction((value as f64 / max.max(1) as f64).clamp(0.0, 1.0));
    column.append(&progress);
    column
}

pub fn stat(name: &str, value: &str, class: &str) -> gtk::Box {
    let column = classed(vbox(6), &["stat"]);
    if !class.is_empty() {
        column.add_css_class(class);
    }
    column.set_hexpand(true);
    column.append(&label(name, &["muted", "small"]));
    column.append(&label(value, &["stat-value"]));
    column
}

/// Duas ou mais colunas de mesma largura.
pub fn columns(spacing: i32, children: &[&gtk::Widget]) -> gtk::Box {
    let row = hbox(spacing);
    row.set_homogeneous(true);
    for child in children {
        row.append(*child);
    }
    row
}

/// Botões de escolha única dentro de uma pílula (ex.: Claro | Escuro).
pub fn segmented(options: &[(&str, bool)], pick: impl Fn(usize) + Clone + 'static) -> gtk::Box {
    let group = classed(hbox(2), &["segmented"]);
    group.set_valign(gtk::Align::Center);
    for (i, (name, active)) in options.iter().enumerate() {
        let pick = pick.clone();
        let option = button(name, &["segment"], move || pick(i));
        if *active {
            option.add_css_class("active");
        }
        option.update_property(&[gtk::accessible::Property::Label(name)]);
        group.append(&option);
    }
    group
}

/// O logo da MAI (`packaging/logo/mai-logo.png`, reduzido a 68 px para a barra de 34 px em tela 2x).
pub(crate) const LOGO_PNG: &[u8] = include_bytes!("../assets/mai-logo-68.png");

/// O logo da barra superior. O PNG vem embutido no binário; se não decodificar, fica o losango de antes.
pub(crate) fn logo() -> gtk::Widget {
    let widget: gtk::Widget = match gdk::Texture::from_bytes(&glib::Bytes::from_static(LOGO_PNG)) {
        Ok(texture) => {
            let picture = gtk::Image::from_paintable(Some(&texture));
            picture.set_pixel_size(34);
            picture.set_overflow(gtk::Overflow::Hidden);
            picture.upcast()
        }
        Err(_) => gtk::Label::new(Some("◆")).upcast(),
    };
    widget.add_css_class("logo");
    widget.set_widget_name("brand-logo");
    widget.update_property(&[gtk::accessible::Property::Label("MAI")]);
    widget
}

#[cfg(test)]
mod tests {
    /// O logo embutido é um PNG quadrado de 68 px (dobro da barra).
    #[test]
    fn the_embedded_logo_is_a_square_png() {
        assert_eq!(mai_app::image_dimensions(super::LOGO_PNG), Some((68, 68)));
    }
}
