//! Paleta brasileira em dois modos, com azul de fundo, verde nas ações e amarelo nos destaques.

use gtk4 as gtk;
use gtk::gdk;

const DARK: &str = "
@define-color bg #0b192d;
@define-color panel #112640;
@define-color raised #1b3552;
@define-color line #31506b;
@define-color strong_line #537995;
@define-color ink #f4f8ff;
@define-color soft #b7cce0;
@define-color accent #006847;
@define-color accent_ink #ffffff;
@define-color bright #ffe172;
@define-color gilt #f6cc45;
@define-color gilt_ink #112139;
@define-color star #ffd95a;
@define-color star_empty #8297aa;
@define-color leather #00543d;
@define-color walnut #123559;
@define-color on_leather #ffffff;
@define-color plank_top #34608b;
@define-color plank_front #173552;
@define-color glow #102e43;
@define-color scrim rgba(3,12,25,.75);
@define-color focus #ffdf64;
";

const LIGHT: &str = "
@define-color bg #edf5fa;
@define-color panel #ffffff;
@define-color raised #e1edf5;
@define-color line #b4cddf;
@define-color strong_line #6d92ab;
@define-color ink #072344;
@define-color soft #3a536b;
@define-color accent #006644;
@define-color accent_ink #ffffff;
@define-color bright #005739;
@define-color gilt #ffdf61;
@define-color gilt_ink #112139;
@define-color star #805400;
@define-color star_empty #6b8094;
@define-color leather #00533e;
@define-color walnut #134974;
@define-color on_leather #ffffff;
@define-color plank_top #377592;
@define-color plank_front #1c4968;
@define-color glow #f8fcff;
@define-color scrim rgba(8,25,48,.55);
@define-color focus #004595;
";

/// Títulos em serifa (a primeira instalada da lista; Noto Serif existe na máquina); texto corrido em sans.
const BASE: &str = "
window.mai { background-color: @bg; background-image: radial-gradient(ellipse at 50% 0%, @glow, @bg 70%); color: @ink; font-family: Inter, Cantarell, sans-serif; font-size: 14px; }
window.mai scrolledwindow, window.mai viewport, window.mai gridview, window.mai stack { background: transparent; }
.topbar { background: @bg; border-bottom: 3px double @strong_line; padding: 12px 28px; }
.brand { font-family: 'EB Garamond', 'Libre Baskerville', 'Noto Serif', Georgia, serif; font-size: 24px; font-weight: 700; letter-spacing: 3px; }
.logo { border: 1px solid @gilt; border-radius: 6px; min-width: 34px; min-height: 34px; }

button { background: @panel; color: @ink; border: 1px solid @line; border-radius: 6px; padding: 7px 16px; box-shadow: none; text-shadow: none; min-height: 24px; }
button:hover { background: @raised; border-color: @strong_line; }
button:active { background: @line; }
button:focus-visible { outline: 3px solid @focus; outline-offset: 2px; }
button:disabled { opacity: .55; }
button.nav { background: transparent; border: none; border-radius: 0; border-bottom: 3px solid transparent; color: @soft; font-weight: 600; padding: 8px 10px; }
button.nav:hover { color: @ink; border-bottom-color: @line; background: transparent; }
button.nav.active { color: @ink; font-weight: 700; border-bottom-color: @gilt; }
button.nav:focus-visible { outline-offset: -3px; border-radius: 6px; }
button.primary { background: @accent; color: @accent_ink; border-color: shade(@accent, .8); font-weight: 700; padding: 10px 22px; }
button.primary:hover { background: shade(@accent, 1.15); border-color: shade(@accent, .9); }
button.yellow { background: @gilt; color: @gilt_ink; border-color: shade(@gilt, .8); font-weight: 700; padding: 10px 22px; }
button.yellow:hover { background: shade(@gilt, 1.1); border-color: shade(@gilt, .85); }
button.yellow:focus-visible { outline-color: @ink; }
button.chip { padding: 6px 14px; font-size: 13px; border-radius: 4px; }
button.chip.active { background: @accent; color: @accent_ink; border-color: @accent; font-weight: 700; }
button.segment { border: none; background: transparent; padding: 8px 18px; border-radius: 4px; }
button.segment.active { background: @accent; color: @accent_ink; font-weight: 700; }
.segmented { background: @raised; border: 1px solid @line; border-radius: 6px; padding: 4px; }
button.card { background: transparent; border: none; border-radius: 8px; padding: 0; outline-offset: 4px; }
button.card:hover, button.card:active { background: transparent; border: none; }
button.card:hover .cover { box-shadow: 0 16px 30px rgba(0,0,0,.55); filter: brightness(1.12); }
button.arrow { min-width: 20px; min-height: 20px; padding: 8px 12px; }
button.star { background: transparent; border: none; color: @star_empty; font-size: 30px; padding: 0 4px; border-radius: 8px; }
button.star:hover { color: @star; background: transparent; }
button.star.full { color: @star; }
button.star.half { color: alpha(@star, .6); }
button.link { background: transparent; border: none; color: @bright; font-weight: 600; padding: 4px 0; }
button.link:hover { background: transparent; text-decoration: underline; }
button.close { min-width: 24px; min-height: 24px; padding: 8px 12px; font-size: 16px; }
button.ghost-on-dark { background: transparent; color: @on_leather; border-color: alpha(@on_leather, .55); }
button.ghost-on-dark:hover { background: alpha(@on_leather, .1); }
button.ghost-on-dark:focus-visible { outline-color: @gilt; }

entry, dropdown > button { background: @panel; color: @ink; border: 1px solid @line; border-radius: 6px; padding: 6px 14px; min-height: 26px; }
entry:hover, dropdown > button:hover { border-color: @strong_line; }
entry:focus-within { border-color: @bright; outline: 2px solid alpha(@bright, .5); outline-offset: 0; }
popover contents { background: @panel; color: @ink; border: 1px solid @line; }
popover modelbutton:hover, popover row:hover { background: @raised; }

.h1 { font-family: 'EB Garamond', 'Libre Baskerville', 'Noto Serif', Georgia, serif; font-size: 36px; font-weight: 700; letter-spacing: 0; }
.h2 { font-family: 'EB Garamond', 'Libre Baskerville', 'Noto Serif', Georgia, serif; font-size: 21px; font-weight: 700; letter-spacing: 0; }
.h3 { font-size: 16px; font-weight: 700; }
.hero-title { font-family: 'EB Garamond', 'Libre Baskerville', 'Noto Serif', Georgia, serif; font-size: 40px; font-weight: 700; font-style: italic; letter-spacing: 0; }
.big-number { font-family: 'EB Garamond', 'Libre Baskerville', 'Noto Serif', Georgia, serif; font-size: 30px; font-weight: 700; }
.muted { color: @soft; }
.small { font-size: 12px; }
.strong { font-weight: 700; }
.mono { font-family: monospace; font-size: 13px; }
.eyebrow { color: @bright; font-size: 11px; font-weight: 700; letter-spacing: 2.5px; }
.panel { background: @panel; border: 1px solid @line; border-radius: 8px; padding: 20px 24px; }
.panel.yellow-left { border-left: 6px solid @gilt; }
.pathbox { background: @raised; border-radius: 6px; padding: 10px 14px; }
.hero { background: @raised; border-radius: 8px; border: 3px double @strong_line; padding: 28px; }
.hero-wrap { background: @raised; border-radius: 8px; border: 3px double @strong_line; }
.hero-main { padding: 28px; }
.hero-side { border-left: 1px solid @line; }
.hero-side > box { padding: 18px 22px; border-bottom: 1px solid @line; }
.hero-side > box:last-child { border-bottom: none; }
.book-hero { background: @raised; border-radius: 8px; border: 1px solid @line; border-bottom: 3px double @gilt; padding: 28px 28px 0 28px; }
.book-hero stackswitcher { border-bottom: none; margin-top: 18px; }
.reading-summary { background: alpha(@gilt, .10); border: 1px solid @line; border-radius: 6px; padding: 12px 14px; }
.reading-summary progressbar trough, .reading-summary progressbar progress { min-height: 12px; border-radius: 6px; }
.banner { background: @leather; color: @on_leather; border: 3px double alpha(@gilt, .7); border-radius: 8px; padding: 22px 28px; }
.banner .h2 { color: @on_leather; }
.goal { background: @walnut; color: @on_leather; border-radius: 8px 0 0 8px; padding: 30px 32px; }
.pages-goal { background: @leather; color: @on_leather; border-radius: 0 8px 8px 0; padding: 30px 32px; }
.goal .eyebrow { color: @on_leather; }
.pages-goal .eyebrow { color: @gilt; }
.goal .on-color, .pages-goal .on-color { color: @on_leather; }
.ring { border: 10px solid alpha(@on_leather, .28); border-radius: 999px; min-width: 112px; min-height: 112px; }
.ring label { color: @on_leather; font-family: 'EB Garamond', 'Libre Baskerville', 'Noto Serif', Georgia, serif; font-size: 30px; font-weight: 700; }
.slot { border: 2px dashed @strong_line; border-radius: 3px 6px 6px 3px; min-width: 22px; min-height: 52px; }
.medal { background: @raised; color: @soft; border: 1px solid @strong_line; border-radius: 999px; min-width: 46px; min-height: 46px; font-weight: 800; font-size: 16px; }
.unavailable { background: transparent; border: 1px dashed @strong_line; border-radius: 8px; padding: 16px 20px; }
.soon { background: transparent; border: 1px dashed @strong_line; border-radius: 8px; padding: 16px 18px; }
.badge { background: @raised; color: @soft; border: 1px solid @line; border-radius: 4px; padding: 2px 10px; font-size: 11px; font-weight: 700; }
.pill { background: @raised; color: @ink; border-radius: 4px; padding: 5px 12px; font-size: 12px; }
.error { background: #7f1d1d; color: #ffffff; border-radius: 6px; padding: 12px 16px; }
.notice { background: @raised; border-radius: 6px; padding: 10px 16px; }
.statusbar { background: @raised; border-top: 1px solid @line; padding: 10px 28px; }
.stat { background: @panel; border: 1px solid @line; border-top: 4px solid @accent; border-radius: 8px; padding: 16px 20px; }
.stat.yellow-top { border-top-color: @gilt; }
.stat.blue-top { border-top-color: @strong_line; }
.stat-value { font-family: 'EB Garamond', 'Libre Baskerville', 'Noto Serif', Georgia, serif; font-size: 30px; font-weight: 700; }
progressbar trough { min-height: 8px; background: @line; border: none; border-radius: 4px; }
progressbar progress { min-height: 8px; margin: 0; background: @gilt; border: none; border-radius: 4px; }
.plank { background: linear-gradient(to bottom, shade(@plank_top, 1.15) 0px, @plank_top 5px, @plank_front 5px, shade(@plank_front, .75)); min-height: 14px; border-radius: 2px; box-shadow: 0 8px 14px rgba(0,0,0,.4); }
.plank.thin { min-height: 10px; }
.cover { border-radius: 2px 5px 5px 2px; border-left: 8px solid rgba(0,0,0,.3); box-shadow: inset 0 3px alpha(@gilt, .45), inset 0 -3px alpha(@gilt, .45), 0 8px 18px rgba(0,0,0,.4); }
.cover-title { color: #f6ead0; font-family: 'EB Garamond', 'Libre Baskerville', 'Noto Serif', Georgia, serif; font-weight: 700; font-size: 15px; }
.cover-author { color: #f6ead0; font-size: 10px; }
.cover-text { padding: 12px; }
.c0 { background: #6b1e1e; } .c1 { background: #7a3b1c; } .c2 { background: #23344d; } .c3 { background: #5c1f2e; }
.c4 { background: #2f4a3a; } .c5 { background: #3d4447; } .c6 { background: #4a2b3f; } .c7 { background: #2b2a28; }
.c8 { background: #7d2a20; } .c9 { background: #3f4a2a; } .c10 { background: #6e5228; } .c11 { background: #2a3550; }
gridview > child { padding: 10px; background: transparent; }
gridview > child:focus-visible { outline: 3px solid @focus; border-radius: 10px; }
separator { background: @line; min-height: 1px; margin: 4px 0; }
stackswitcher { border-bottom: 2px solid @line; }
stackswitcher > button { background: transparent; border: none; border-radius: 0; border-bottom: 3px solid transparent; color: @soft; padding: 10px 16px; }
stackswitcher > button:hover { color: @ink; background: transparent; }
stackswitcher > button:checked { color: @ink; font-weight: 700; border-bottom-color: @gilt; }
stackswitcher > button:focus-visible { outline-offset: -3px; border-radius: 6px; }
.scrim { background: @scrim; }
.dialog { background: @panel; border: 1px solid @strong_line; border-radius: 10px; box-shadow: 0 30px 60px rgba(0,0,0,.5); }
.dialog-top { background: @raised; border-radius: 10px 10px 0 0; border-bottom: 3px double @gilt; padding: 32px; }
.dialog-body { padding: 22px 32px 28px 32px; }
.update-card { background: @panel; color: @ink; border: 1px solid @strong_line; border-left: 6px solid @gilt; border-radius: 8px; padding: 16px 18px; box-shadow: 0 14px 30px rgba(0,0,0,.5); }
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
