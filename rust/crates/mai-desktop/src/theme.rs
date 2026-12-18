//! Paleta brasileira em dois modos, com azul de fundo, verde nas ações e amarelo nos destaques.

use gtk4 as gtk;
use gtk::gdk;

const DARK: &str = "
@define-color bg #101a2b;
@define-color panel #192840;
@define-color raised #233955;
@define-color line #31445d;
@define-color strong_line #6584a3;
@define-color ink #f4f8ff;
@define-color soft #b7c9e0;
@define-color accent #08775c;
@define-color accent_ink #ffffff;
@define-color bright #72e9c3;
@define-color gilt #ffd36a;
@define-color gilt_ink #112139;
@define-color star #ffd95a;
@define-color star_empty #8297aa;
@define-color leather #00543d;
@define-color walnut #123559;
@define-color on_leather #ffffff;
@define-color plank_top #34608b;
@define-color plank_front #173552;
@define-color glow #13253d;
@define-color scrim rgba(3,12,25,.75);
@define-color focus #ffdf64;
";

const LIGHT: &str = "
@define-color bg #f2f6fc;
@define-color panel #ffffff;
@define-color raised #e7effb;
@define-color line #dbe5f1;
@define-color strong_line #87a5c7;
@define-color ink #142b49;
@define-color soft #48617e;
@define-color accent #00755a;
@define-color accent_ink #ffffff;
@define-color bright #05694f;
@define-color gilt #ffda70;
@define-color gilt_ink #112139;
@define-color star #805400;
@define-color star_empty #6b8094;
@define-color leather #00533e;
@define-color walnut #134974;
@define-color on_leather #ffffff;
@define-color plank_top #377592;
@define-color plank_front #1c4968;
@define-color glow #f7fbff;
@define-color scrim rgba(8,25,48,.55);
@define-color focus #004595;
";

/// Hierarquia em sans-serif e títulos das capas em serifa.
const BASE: &str = "
window.mai { background-color: @bg; background-image: radial-gradient(ellipse at 50% 0%, @glow, @bg 70%); color: @ink; font-family: Inter, Cantarell, sans-serif; font-size: 14px; }
window.mai scrolledwindow, window.mai viewport, window.mai gridview, window.mai stack { background: transparent; }
window.reader notebook, window.reader notebook > header, window.reader notebook > header tab,
window.reader textview, window.reader textview text { background: @panel; color: @ink; }
window.reader notebook > header tab:checked { box-shadow: inset 0 -3px @gilt; }
window.reader stackswitcher > button { padding: 6px 10px; }
.topbar { background: @panel; border-bottom: 1px solid @line; padding: 10px 14px; box-shadow: 0 2px 10px rgba(14,38,68,.05); }
.brand { font-size: 22px; font-weight: 800; letter-spacing: 1px; color: @ink; }
.logo { border-radius: 11px; min-width: 34px; min-height: 34px; }

button { background: @panel; color: @ink; border: 1px solid @line; border-radius: 14px; padding: 7px 16px; box-shadow: none; text-shadow: none; min-height: 24px; }
button:hover { background: @raised; border-color: @strong_line; }
button:active { background: @line; }
button:focus-visible { outline: 3px solid @focus; outline-offset: 2px; }
button:disabled { opacity: .55; }
button.nav { background: transparent; border: none; border-radius: 24px; color: @soft; font-size: 13px; font-weight: 600; padding: 8px 8px; }
button.nav:hover { color: @ink; background: @raised; }
button.nav.active { background: @accent; color: @accent_ink; font-weight: 700; }
button.nav:focus-visible { outline-offset: -3px; border-radius: 14px; }
button.primary { background: @accent; color: @accent_ink; border-color: transparent; border-radius: 25px; font-weight: 700; padding: 9px 20px; }
button.primary:hover { background: shade(@accent, 1.15); border-color: shade(@accent, .9); }
.library-add > button, button.yellow { background: @gilt; color: @gilt_ink; border-color: transparent; border-radius: 24px; font-weight: 700; padding: 9px 20px; }
.library-add > button:hover, button.yellow:hover { background: shade(@gilt, 1.1); border-color: shade(@gilt, .85); }
button.yellow:focus-visible { outline-color: @ink; }
button.chip { padding: 6px 14px; font-size: 13px; border-radius: 20px; }
button.chip.active { background: @accent; color: @accent_ink; border-color: @accent; font-weight: 700; }
button.segment { border: none; background: transparent; padding: 8px 18px; border-radius: 20px; }
button.segment.active { background: @accent; color: @accent_ink; font-weight: 700; }
.segmented { background: @raised; border: 1px solid @line; border-radius: 14px; padding: 4px; }
button.card { background: transparent; border: none; border-radius: 20px; padding: 0; outline-offset: 4px; }
button.card:hover, button.card:active { background: transparent; border: none; }
button.card:hover .cover { box-shadow: 0 5px 12px rgba(10,28,54,.24); filter: brightness(1.09); }
button.arrow { min-width: 34px; min-height: 34px; padding: 0; font-size: 22px; border-radius: 50%; background: @raised; }
button.star { background: transparent; border: none; color: @star_empty; font-size: 30px; padding: 0 4px; border-radius: 20px; }
button.star:hover { color: @star; background: transparent; }
button.star.full { color: @star; }
button.star.half { color: alpha(@star, .6); }
button.link { background: transparent; border: none; color: @bright; font-weight: 600; padding: 4px 0; }
button.link:hover { background: transparent; text-decoration: underline; }
button.close { min-width: 24px; min-height: 24px; padding: 8px 12px; font-size: 16px; }
button.ghost-on-dark { background: transparent; color: @on_leather; border-color: alpha(@on_leather, .55); }
button.ghost-on-dark:hover { background: alpha(@on_leather, .1); }
button.ghost-on-dark:focus-visible { outline-color: @gilt; }

entry, dropdown > button { background: @panel; color: @ink; border: 1px solid @line; border-radius: 14px; padding: 6px 14px; min-height: 26px; }
/* O seletor nativo soma o espaçamento de vários botões e pode empurrar Abrir para fora da tela. */
filechooser button, filechooser entry { padding: 6px 4px; }
entry:hover, dropdown > button:hover { border-color: @strong_line; }
entry:focus-within { border-color: @bright; outline: 2px solid alpha(@bright, .5); outline-offset: 0; }
popover contents { background: @panel; color: @ink; border: 1px solid @line; }
popover modelbutton:hover, popover row:hover { background: @raised; }

.h1 { font-size: 30px; font-weight: 800; letter-spacing: -0.6px; }
.h2 { font-size: 20px; font-weight: 700; letter-spacing: -0.3px; }
.h3 { font-size: 16px; font-weight: 700; }
.hero-title { font-size: 34px; font-weight: 800; letter-spacing: -0.7px; }
.muted { color: @soft; }
.small { font-size: 12px; }
.strong { font-weight: 700; }
.mono { font-family: monospace; font-size: 13px; }
.eyebrow { color: @bright; font-size: 11px; font-weight: 700; letter-spacing: 2.5px; }
.panel { background: @panel; border: 1px solid @line; border-radius: 22px; padding: 20px 24px; box-shadow: 0 3px 10px rgba(14,38,68,.04); }
.panel.yellow-left { border-left: 6px solid @gilt; }
.pathbox { background: @raised; border-radius: 14px; padding: 10px 14px; }
.hero { background: linear-gradient(120deg, @panel, @raised); border: 1px solid @line; padding: 28px; border-radius: 26px; }
.hero-wrap { background: linear-gradient(115deg, @raised, @panel 62%, alpha(@accent,.12)); border-radius: 26px; border: 1px solid @line; box-shadow: 0 5px 18px rgba(11,36,69,.06); }
.hero-main { padding: 24px 28px; }
.hero-side { margin: 18px 20px 18px 0; background: alpha(@panel,.82); border-radius: 20px; }
.hero-side > box { padding: 10px 18px; border-bottom: 1px solid @line; }
.hero-side > box:last-child { border-bottom: none; }
.book-hero { background: linear-gradient(110deg, @raised, @panel); border: 1px solid @line; border-radius: 24px; padding: 20px 22px 14px; }
.book-hero .hero-title { font-size: 32px; }
.book-hero stackswitcher { border-bottom: none; margin-top: 12px; }
.reading-summary { background: alpha(@gilt, .10); border: 1px solid @line; border-radius: 14px; padding: 12px 14px; }
.reading-summary progressbar trough, .reading-summary progressbar progress { min-height: 12px; border-radius: 14px; }
.banner { background: linear-gradient(110deg, @leather, @walnut); color: @on_leather; border-radius: 22px; padding: 22px 28px; }
.banner .h2 { color: @on_leather; }
.pill { background: @raised; color: @ink; border-radius: 20px; padding: 5px 12px; font-size: 12px; }
.error { background: #7f1d1d; color: #ffffff; border-radius: 14px; padding: 12px 16px; }
box.error { padding: 6px 8px 6px 16px; }
box.error button { background: transparent; color: white; border-color: alpha(white, .55); padding: 4px; min-width: 24px; }
box.error button:hover { background: alpha(white, .14); }
box.error button:focus-visible { outline-color: white; }
.notice { background: @raised; border-radius: 14px; padding: 10px 16px; }
.statusbar { background: @raised; border-top: 1px solid @line; padding: 10px 28px; }
.stat { background: @panel; border: 1px solid @line; border-top: 4px solid @accent; border-radius: 20px; padding: 16px 20px; }
.stat.yellow-top { border-top-color: @gilt; }
.stat.blue-top { border-top-color: @strong_line; }
.stat-value { font-size: 26px; font-weight: 800; }
progressbar trough { min-height: 8px; background: @line; border: none; border-radius: 20px; }
progressbar progress { min-height: 8px; margin: 0; background: @gilt; border: none; border-radius: 20px; }
.plank { background: linear-gradient(to bottom, alpha(@strong_line,.52), alpha(@strong_line,.24)); min-height: 6px; border-radius: 4px; }
.plank.thin { min-height: 5px; }
.shelf-section { background: @panel; border: 1px solid @line; border-radius: 22px; padding: 16px 18px; }
.shelf-caption { color: @soft; font-size: 12px; font-weight: 600; }
.hero-status { background: alpha(@bright,.11); color: @bright; padding: 5px 12px; border-radius: 18px; font-weight: 700; font-size: 12px; }
.topbar #network-status { color: @soft; font-size: 12px; font-weight: 600; }
.topbar entry { background: @raised; border-radius: 24px; padding: 5px 10px; }
.topbar button:not(.nav) { border-radius: 20px; padding: 6px 10px; }
popover contents { border-radius: 16px; }
popover modelbutton { border-radius: 10px; }
button.arrow:hover { background: @accent; color: @accent_ink; }
.cover { border-radius: 7px 14px 14px 7px; box-shadow: 0 4px 10px rgba(9,27,52,.18); }
.cover-title { color: #ffffff; font-family: 'EB Garamond', 'Libre Baskerville', 'Noto Serif', Georgia, serif; font-weight: 700; font-size: 15px; }
.cover-author { color: #ffffff; font-size: 11px; }
.cover-text { padding: 12px; }
.cover-text.compact { padding: 10px 11px; }
.cover-text.compact .cover-title { font-size: 14px; }
.c0 { background: #773554; } .c1 { background: #98452e; } .c2 { background: #214787; } .c3 { background: #683874; }
.c4 { background: #116257; } .c5 { background: #245a70; } .c6 { background: #833457; } .c7 { background: #44396e; }
.c8 { background: #923937; } .c9 { background: #425c37; } .c10 { background: #80512d; } .c11 { background: #304882; }
gridview > child { padding: 10px; background: transparent; }
/* A margem do tema em cada caixa aninhada da grade aperta as capas e afasta a legenda. */
gridview#full-shelf > child box { margin: 0; }
gridview > child:focus-visible { outline: 3px solid @focus; border-radius: 10px; }
separator { background: @line; min-height: 1px; margin: 4px 0; }
stackswitcher { background: @raised; padding: 4px; border-radius: 22px; }
stackswitcher > button { background: transparent; border: none; border-radius: 20px; color: @soft; padding: 7px 13px; }
stackswitcher > button:hover { color: @ink; background: alpha(@panel,.65); }
stackswitcher > button:checked { color: @accent_ink; font-weight: 700; background: @accent; }
stackswitcher > button:focus-visible { outline-offset: -3px; border-radius: 14px; }
.scrim { background: @scrim; }
.dialog { background: @panel; border: 1px solid @line; border-radius: 24px; box-shadow: 0 22px 56px rgba(0,0,0,.28); }
.dialog-top { background: @raised; border-radius: 24px 24px 0 0; border-bottom: 1px solid @line; padding: 28px; }
.dialog-body { padding: 22px 32px 28px 32px; }
.update-card { background: @panel; color: @ink; border: 1px solid @strong_line; border-left: 6px solid @gilt; border-radius: 20px; padding: 16px 18px; box-shadow: 0 14px 30px rgba(0,0,0,.5); }
.update-card progressbar trough { min-height: 8px; }
.star-text { color: @star; font-weight: 700; font-size: 15px; }
";

pub fn css(dark: bool) -> String {
    format!("{}{BASE}", if dark { DARK } else { LIGHT })
}

/// Instala o provedor no monitor atual; `apply` troca o conteúdo.
pub fn install() -> gtk::CssProvider {
    let provider = gtk::CssProvider::new();
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    provider
}

pub fn system_dark() -> bool {
    use gtk::prelude::*;
    gtk::Settings::default().is_some_and(|s| {
        s.property::<bool>("gtk-application-prefer-dark-theme")
            || s.property::<Option<String>>("gtk-theme-name").is_some_and(|n| n.to_lowercase().contains("dark"))
    })
}

pub fn apply(provider: &gtk::CssProvider, dark: bool) {
    provider.load_from_string(&css(dark));
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(dark);
    }
}
