//! Tema do protótipo (cores do Brasil) em claro e escuro.

use gtk4 as gtk;
use gtk::gdk;

const DARK: &str = "
@define-color bg #07140d;
@define-color panel #102319;
@define-color raised #173425;
@define-color line #24412f;
@define-color ink #f2f7f3;
@define-color soft #a7b8ad;
@define-color accent #00a651;
@define-color accent_ink #04130a;
@define-color bright #3ee082;
";

const LIGHT: &str = "
@define-color bg #f3f8f4;
@define-color panel #ffffff;
@define-color raised #e6f2ea;
@define-color line #d3e2d8;
@define-color ink #0c1f14;
@define-color soft #4f6356;
@define-color accent #00843d;
@define-color accent_ink #ffffff;
@define-color bright #00763a;
";

const BASE: &str = "
window.mai { background: @bg; color: @ink; font-family: Inter, Cantarell, sans-serif; font-size: 14px; }
window.mai scrolledwindow, window.mai viewport, window.mai gridview, window.mai stack { background: transparent; }
.topbar { background: @bg; border-bottom: 1px solid @line; padding: 12px 36px; }
.brand { font-size: 22px; font-weight: 800; }
.logo { background: #009739; border-radius: 9px; min-width: 34px; min-height: 34px; color: #ffdf00; font-size: 22px; }
button { background: @panel; color: @ink; border: 1px solid @line; border-radius: 999px; padding: 7px 16px; box-shadow: none; text-shadow: none; }
button:hover { background: @raised; }
button:focus-visible { outline: 2px solid @bright; outline-offset: 1px; }
button:disabled { opacity: .55; }
button.nav { background: transparent; border: none; border-radius: 0; border-bottom: 3px solid transparent; color: @soft; font-weight: 600; }
button.nav.active { color: @ink; border-bottom-color: #ffdf00; }
button.primary { background: @accent; color: @accent_ink; border-color: @accent; font-weight: 700; padding: 10px 22px; }
button.yellow { background: #ffdf00; color: #002776; border-color: #ffdf00; font-weight: 700; padding: 10px 22px; }
button.chip.active { background: @accent; color: @accent_ink; border-color: @accent; font-weight: 700; }
button.card { background: transparent; border: none; border-radius: 8px; padding: 0; }
button.card:hover { background: transparent; }
button.card:hover .cover { box-shadow: 0 14px 28px rgba(0,0,0,.55); }
button.arrow { min-width: 20px; padding: 8px 12px; }
button.star { background: transparent; border: none; color: @line; font-size: 30px; padding: 0 4px; }
button.star.full { color: #f5c400; }
button.star.half { color: alpha(#f5c400, .5); }
button.link { background: transparent; border: none; color: @bright; font-weight: 600; padding: 4px 0; }
entry, dropdown > button { background: @panel; color: @ink; border: 1px solid @line; border-radius: 999px; padding: 6px 14px; min-height: 26px; }
popover contents { background: @panel; color: @ink; }
.h1 { font-size: 32px; font-weight: 800; }
.h2 { font-size: 20px; font-weight: 700; }
.hero-title { font-size: 38px; font-weight: 800; }
.muted { color: @soft; }
.small { font-size: 12px; }
.strong { font-weight: 700; }
.eyebrow { color: @bright; font-size: 11px; font-weight: 800; letter-spacing: 1.5px; }
.panel { background: @panel; border: 1px solid @line; border-radius: 14px; padding: 20px 24px; }
.hero { background: @raised; border-radius: 14px; border-left: 5px solid #009739; padding: 28px; }
.banner { background: #002776; color: #ffffff; border-radius: 14px; padding: 22px 28px; }
.banner button { background: transparent; color: #ffffff; border-color: #6f86bd; }
.banner button.yellow { background: #ffdf00; color: #002776; border-color: #ffdf00; }
.unavailable { background: transparent; border: 1px dashed @line; border-radius: 14px; padding: 16px 20px; }
.badge { background: @raised; color: @soft; border-radius: 999px; padding: 2px 10px; font-size: 11px; font-weight: 700; }
.error { background: #7f1d1d; color: #ffffff; border-radius: 10px; padding: 12px 16px; }
.notice { background: @raised; border-radius: 10px; padding: 10px 16px; }
.statusbar { background: @raised; border-top: 1px solid @line; padding: 10px 36px; }
.stat { background: @panel; border: 1px solid @line; border-top: 4px solid #009739; border-radius: 14px; padding: 16px 20px; }
.stat.yellow-top { border-top-color: #ffdf00; }
.stat.blue-top { border-top-color: #002776; }
.stat-value { font-size: 28px; font-weight: 800; }
progressbar trough { min-height: 8px; background: @line; border: none; border-radius: 4px; }
progressbar progress { min-height: 8px; margin: 0; background: #00c853; border: none; border-radius: 4px; }
.plank { background: linear-gradient(to bottom, #2c55b8 0px, #2c55b8 5px, #0a1f5c 5px); min-height: 14px; border-radius: 3px; box-shadow: 0 8px 14px rgba(0,0,0,.35); }
.cover { border-radius: 3px 7px 7px 3px; border-left: 8px solid rgba(0,0,0,.28); box-shadow: 0 8px 18px rgba(0,0,0,.4); }
.cover-title { color: #ffffff; font-weight: 800; font-size: 14px; }
.cover-author { color: rgba(255,255,255,.82); font-size: 10px; }
.cover-text { padding: 12px; }
.c0 { background: #7c2d12; } .c1 { background: #b45309; } .c2 { background: #1e40af; } .c3 { background: #9d174d; }
.c4 { background: #065f46; } .c5 { background: #374151; } .c6 { background: #be185d; } .c7 { background: #1f2937; }
.c8 { background: #991b1b; } .c9 { background: #166534; } .c10 { background: #a16207; } .c11 { background: #312e81; }
gridview > child { padding: 10px; background: transparent; }
stackswitcher { border-bottom: 2px solid @line; }
stackswitcher > button { background: transparent; border: none; border-radius: 0; border-bottom: 3px solid transparent; color: @soft; }
stackswitcher > button:checked { color: @ink; font-weight: 700; border-bottom-color: #009739; }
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

pub fn apply(provider: &gtk::CssProvider, dark: bool) {
    provider.load_from_string(&css(dark));
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(dark);
    }
}
