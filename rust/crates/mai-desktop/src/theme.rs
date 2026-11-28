//! Tema do protótipo (cores do Brasil) em claro e escuro.

use gtk4 as gtk;
use gtk::gdk;

const DARK: &str = "
@define-color bg #07130d;
@define-color panel #0f2318;
@define-color raised #173524;
@define-color line #24442f;
@define-color strong_line #3d6b4e;
@define-color ink #f2f7f3;
@define-color soft #a9bcb0;
@define-color accent #00a651;
@define-color accent_ink #04140a;
@define-color bright #3ddc84;
@define-color star #ffdf00;
@define-color star_empty #5f7f6b;
@define-color blue #8fb0ff;
@define-color plank_top #1d3f8f;
@define-color plank_front #0a1f55;
@define-color scrim rgba(0,0,0,.72);
@define-color focus #ffdf00;
";

const LIGHT: &str = "
@define-color bg #f4f8f3;
@define-color panel #ffffff;
@define-color raised #e6f1e8;
@define-color line #cfddd2;
@define-color strong_line #8aa694;
@define-color ink #0b1f14;
@define-color soft #44574b;
@define-color accent #00843d;
@define-color accent_ink #ffffff;
@define-color bright #00763a;
@define-color star #a16207;
@define-color star_empty #6f8276;
@define-color blue #002776;
@define-color plank_top #3d66c9;
@define-color plank_front #002776;
@define-color scrim rgba(5,20,10,.55);
@define-color focus #002776;
";

/// Títulos: Space Grotesk se estiver instalada; senão Inter Display, que existe na máquina.
const BASE: &str = "
window.mai { background: @bg; color: @ink; font-family: Inter, Cantarell, sans-serif; font-size: 14px; }
window.mai scrolledwindow, window.mai viewport, window.mai gridview, window.mai stack { background: transparent; }
.topbar { background: @bg; border-bottom: 1px solid @line; padding: 12px 28px; }
.brand { font-family: 'Space Grotesk', 'Inter Display', Inter, sans-serif; font-size: 22px; font-weight: 800; letter-spacing: -0.5px; }
.logo { background: #009739; border-radius: 9px; min-width: 34px; min-height: 34px; color: #ffdf00; font-size: 22px; }

button { background: @panel; color: @ink; border: 1px solid @line; border-radius: 999px; padding: 7px 16px; box-shadow: none; text-shadow: none; min-height: 24px; }
button:hover { background: @raised; border-color: @strong_line; }
button:active { background: @line; }
button:focus-visible { outline: 3px solid @focus; outline-offset: 2px; }
button:disabled { opacity: .55; }
button.nav { background: transparent; border: none; border-radius: 0; border-bottom: 3px solid transparent; color: @soft; font-weight: 600; padding: 8px 10px; }
button.nav:hover { color: @ink; border-bottom-color: @line; background: transparent; }
button.nav.active { color: @ink; font-weight: 700; border-bottom-color: #ffdf00; }
button.nav:focus-visible { outline-offset: -3px; border-radius: 6px; }
button.primary { background: @accent; color: @accent_ink; border-color: @accent; font-weight: 700; padding: 10px 22px; }
button.primary:hover { background: shade(@accent, 1.12); border-color: shade(@accent, 1.12); }
button.yellow { background: #ffdf00; color: #002776; border-color: #ffdf00; font-weight: 700; padding: 10px 22px; }
button.yellow:hover { background: #ffe94d; border-color: #ffe94d; }
button.yellow:focus-visible { outline-color: @ink; }
button.chip { padding: 6px 14px; font-size: 13px; }
button.chip.active { background: @accent; color: @accent_ink; border-color: @accent; font-weight: 700; }
button.segment { border: none; background: transparent; padding: 8px 18px; }
button.segment.active { background: @accent; color: @accent_ink; font-weight: 700; }
.segmented { background: @raised; border: 1px solid @line; border-radius: 999px; padding: 4px; }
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
button.ghost-on-dark { background: transparent; color: #ffffff; border-color: #6f86bd; }
button.ghost-on-dark:hover { background: rgba(255,255,255,.1); }
button.ghost-on-dark:focus-visible { outline-color: #ffdf00; }

entry, dropdown > button { background: @panel; color: @ink; border: 1px solid @line; border-radius: 999px; padding: 6px 14px; min-height: 26px; }
entry:hover, dropdown > button:hover { border-color: @strong_line; }
entry:focus-within { border-color: @bright; outline: 2px solid alpha(@bright, .5); outline-offset: 0; }
popover contents { background: @panel; color: @ink; border: 1px solid @line; }
popover modelbutton:hover, popover row:hover { background: @raised; }

.h1 { font-family: 'Space Grotesk', 'Inter Display', Inter, sans-serif; font-size: 34px; font-weight: 800; letter-spacing: -0.6px; }
.h2 { font-family: 'Space Grotesk', 'Inter Display', Inter, sans-serif; font-size: 20px; font-weight: 700; letter-spacing: -0.2px; }
.h3 { font-size: 16px; font-weight: 700; }
.hero-title { font-family: 'Space Grotesk', 'Inter Display', Inter, sans-serif; font-size: 40px; font-weight: 800; letter-spacing: -0.8px; }
.big-number { font-family: 'Space Grotesk', 'Inter Display', Inter, sans-serif; font-size: 30px; font-weight: 800; letter-spacing: -0.5px; }
.muted { color: @soft; }
.small { font-size: 12px; }
.strong { font-weight: 700; }
.mono { font-family: monospace; font-size: 13px; }
.eyebrow { color: @bright; font-size: 11px; font-weight: 800; letter-spacing: 1.5px; }
.panel { background: @panel; border: 1px solid @line; border-radius: 14px; padding: 20px 24px; }
.panel.yellow-left { border-left: 6px solid #ffdf00; }
.pathbox { background: @raised; border-radius: 10px; padding: 10px 14px; }
.hero { background: @raised; border-radius: 14px; border-left: 5px solid #009739; padding: 28px; }
.hero-wrap { background: @raised; border-radius: 14px; border-left: 5px solid #009739; }
.hero-main { padding: 28px; }
.hero-side { border-left: 1px solid @line; }
.hero-side > box { padding: 18px 22px; border-bottom: 1px solid @line; }
.hero-side > box:last-child { border-bottom: none; }
.book-hero { background: @raised; border-radius: 14px; border-bottom: 4px solid #ffdf00; padding: 28px 28px 0 28px; }
.book-hero stackswitcher { border-bottom: none; margin-top: 18px; }
.banner { background: #002776; color: #ffffff; border-radius: 14px; padding: 22px 28px; }
.banner .h2 { color: #ffffff; }
.goal { background: #00843d; color: #ffffff; border-radius: 14px 0 0 14px; padding: 30px 32px; }
.pages-goal { background: #002776; color: #ffffff; border-radius: 0 14px 14px 0; padding: 30px 32px; }
.goal .eyebrow { color: #ffffff; }
.pages-goal .eyebrow { color: #ffdf00; }
.goal .on-color, .pages-goal .on-color { color: #ffffff; }
.ring { border: 10px solid rgba(255,255,255,.28); border-radius: 999px; min-width: 112px; min-height: 112px; }
.ring label { color: #ffffff; font-size: 30px; font-weight: 800; }
.slot { border: 2px dashed @strong_line; border-radius: 3px 6px 6px 3px; min-width: 22px; min-height: 52px; }
.medal { background: @raised; color: @soft; border-radius: 999px; min-width: 46px; min-height: 46px; font-weight: 800; font-size: 16px; }
.unavailable { background: transparent; border: 1px dashed @strong_line; border-radius: 14px; padding: 16px 20px; }
.soon { background: transparent; border: 1px dashed @strong_line; border-radius: 14px; padding: 16px 18px; }
.badge { background: @raised; color: @soft; border-radius: 999px; padding: 2px 10px; font-size: 11px; font-weight: 700; }
.pill { background: @raised; color: @ink; border-radius: 999px; padding: 5px 12px; font-size: 12px; }
.error { background: #7f1d1d; color: #ffffff; border-radius: 10px; padding: 12px 16px; }
.notice { background: @raised; border-radius: 10px; padding: 10px 16px; }
.statusbar { background: @raised; border-top: 1px solid @line; padding: 10px 28px; }
.stat { background: @panel; border: 1px solid @line; border-top: 4px solid #009739; border-radius: 14px; padding: 16px 20px; }
.stat.yellow-top { border-top-color: #ffdf00; }
.stat.blue-top { border-top-color: #002776; }
.stat-value { font-family: 'Space Grotesk', 'Inter Display', Inter, sans-serif; font-size: 30px; font-weight: 800; letter-spacing: -0.5px; }
progressbar trough { min-height: 8px; background: @line; border: none; border-radius: 4px; }
progressbar progress { min-height: 8px; margin: 0; background: #00c853; border: none; border-radius: 4px; }
.plank { background: linear-gradient(to bottom, @plank_top 0px, @plank_top 5px, @plank_front 5px); min-height: 14px; border-radius: 3px; box-shadow: 0 8px 14px rgba(0,0,0,.35); }
.plank.thin { min-height: 10px; }
.cover { border-radius: 3px 7px 7px 3px; border-left: 8px solid rgba(0,0,0,.28); box-shadow: 0 8px 18px rgba(0,0,0,.4); }
.cover-title { color: #ffffff; font-family: 'Space Grotesk', 'Inter Display', Inter, sans-serif; font-weight: 800; font-size: 14px; }
.cover-author { color: #ffffff; font-size: 10px; }
.cover-text { padding: 12px; }
.c0 { background: #7c2d12; } .c1 { background: #b45309; } .c2 { background: #1e40af; } .c3 { background: #9d174d; }
.c4 { background: #065f46; } .c5 { background: #374151; } .c6 { background: #be185d; } .c7 { background: #1f2937; }
.c8 { background: #991b1b; } .c9 { background: #166534; } .c10 { background: #a16207; } .c11 { background: #312e81; }
gridview > child { padding: 10px; background: transparent; }
gridview > child:focus-visible { outline: 3px solid @focus; border-radius: 10px; }
separator { background: @line; min-height: 1px; margin: 4px 0; }
stackswitcher { border-bottom: 2px solid @line; }
stackswitcher > button { background: transparent; border: none; border-radius: 0; border-bottom: 3px solid transparent; color: @soft; padding: 10px 16px; }
stackswitcher > button:hover { color: @ink; background: transparent; }
stackswitcher > button:checked { color: @ink; font-weight: 700; border-bottom-color: #00c853; }
stackswitcher > button:focus-visible { outline-offset: -3px; border-radius: 6px; }
.scrim { background: @scrim; }
.dialog { background: @panel; border-radius: 16px; box-shadow: 0 30px 60px rgba(0,0,0,.5); }
.dialog-top { background: @raised; border-radius: 16px 16px 0 0; border-bottom: 4px solid #ffdf00; padding: 32px; }
.dialog-body { padding: 22px 32px 28px 32px; }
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

pub fn apply(provider: &gtk::CssProvider, dark: bool) {
    provider.load_from_string(&css(dark));
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(dark);
    }
}
