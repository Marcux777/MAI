//! SPEC-UPD R11, R13, R14: textos PT/EN do cartão e de Dados, estado do cartão e a tradução dos erros.
//! Sem GTK e sem banco.

use mai_app::update::{GateClosed, InstallError, ReleaseError, UpdateError};
use mai_core::reading::UiLanguage;
use mai_core::version::{OfferRefusal, Version};
use mai_desktop_core::update::{
    card_texts, check_option_texts, failure_of, failure_text, internet_note, size_text, state_line,
    CardFailure, CardState,
};
use mai_desktop_core::language_from_locale;

fn v(text: &str) -> Version {
    Version::parse(text).unwrap()
}

#[test]
fn card_texts_name_the_version_in_both_languages() {
    let pt = card_texts(UiLanguage::Pt, &v("0.2.0"));
    let en = card_texts(UiLanguage::En, &v("0.2.0"));
    assert_eq!(pt.title, "MAI 0.2.0 disponível");
    assert_eq!(en.title, "MAI 0.2.0 available");
    assert_eq!(pt.install, "Baixar e instalar");
    assert_eq!(en.install, "Download and install");
    assert_eq!(pt.open_page, "Abrir página da versão");
    assert_eq!(en.open_page, "Open the release page");
    assert_eq!(pt.later, "Agora não");
    assert_eq!(en.later, "Not now");
    assert_eq!(pt.skip, "Pular esta versão");
    assert_eq!(en.skip, "Skip this version");
    assert_eq!(pt.restart, "Reiniciar agora");
    assert_eq!(en.restart, "Restart now");
}

#[test]
fn every_text_is_filled_and_differs_between_languages() {
    let pt = card_texts(UiLanguage::Pt, &v("1.2.3"));
    let en = card_texts(UiLanguage::En, &v("1.2.3"));
    for (name, a, b) in [
        ("title", &pt.title, &en.title),
        ("install", &pt.install.to_string(), &en.install.to_string()),
        ("open_page", &pt.open_page.to_string(), &en.open_page.to_string()),
        ("later", &pt.later.to_string(), &en.later.to_string()),
        ("skip", &pt.skip.to_string(), &en.skip.to_string()),
        ("cancel", &pt.cancel.to_string(), &en.cancel.to_string()),
        ("restart", &pt.restart.to_string(), &en.restart.to_string()),
        ("restart_busy", &pt.restart_busy.to_string(), &en.restart_busy.to_string()),
    ] {
        assert!(!a.is_empty() && !b.is_empty(), "{name}");
        assert_ne!(a, b, "{name} igual nos dois idiomas");
    }
}

#[test]
fn language_follows_the_system_locale_and_defaults_to_portuguese() {
    let lang = |locale: Option<&str>| language_from_locale(|key| (key == "LANG").then(|| locale.map(str::to_string)).flatten());
    assert_eq!(card_texts(lang(None), &v("0.2.0")).title, "MAI 0.2.0 disponível");
    assert_eq!(card_texts(lang(Some("en_US.UTF-8")), &v("0.2.0")).title, "MAI 0.2.0 available");
    assert_eq!(card_texts(lang(Some("pt_BR.UTF-8")), &v("0.2.0")).title, "MAI 0.2.0 disponível");
    assert_eq!(card_texts(lang(Some("de_DE")), &v("0.2.0")).title, "MAI 0.2.0 disponível");
}

#[test]
fn sizes_use_the_decimal_mark_of_the_language() {
    assert_eq!(size_text(UiLanguage::Pt, 14_052_816), "13,4 MB");
    assert_eq!(size_text(UiLanguage::En, 14_052_816), "13.4 MB");
    assert_eq!(size_text(UiLanguage::Pt, 1_572_864), "1,5 MB");
    assert_eq!(size_text(UiLanguage::Pt, 2048), "2,0 KB");
    assert_eq!(size_text(UiLanguage::En, 999), "999 B");
    assert_eq!(size_text(UiLanguage::En, 0), "0 B");
}

#[test]
fn state_line_reports_progress_and_each_failure() {
    for lang in UiLanguage::ALL {
        assert_eq!(state_line(lang, &CardState::Offer), "");
        let downloading = state_line(lang, &CardState::Downloading { done: 3_145_728, total: 14_052_816 });
        assert!(downloading.contains("3") && downloading.contains("13"), "{lang:?}: {downloading}");
        assert!(!state_line(lang, &CardState::Finishing).is_empty());
        assert!(!state_line(lang, &CardState::Ready).is_empty());
        for failure in [
            CardFailure::Network,
            CardFailure::Rejected,
            CardFailure::NotRunnable,
            CardFailure::Disk,
            CardFailure::Swap,
            CardFailure::Cancelled,
        ] {
            let line = state_line(lang, &CardState::Failed(failure));
            assert!(!line.is_empty(), "{failure:?}");
            assert_eq!(line, failure_text(lang, failure));
        }
    }
    let pt = state_line(UiLanguage::Pt, &CardState::Downloading { done: 1_048_576, total: 2_097_152 });
    assert_eq!(pt, "Baixando… 1,0 de 2,0 MB");
    let en = state_line(UiLanguage::En, &CardState::Downloading { done: 1_048_576, total: 2_097_152 });
    assert_eq!(en, "Downloading… 1.0 of 2.0 MB");
    assert_eq!(
        failure_text(UiLanguage::Pt, CardFailure::NotRunnable),
        "Esta versão não roda neste sistema. Nada foi trocado."
    );
}

#[test]
fn errors_become_one_of_the_card_failures() {
    use CardFailure::*;
    let table: &[(UpdateError, CardFailure)] = &[
        (UpdateError::Release(ReleaseError::Network), Network),
        (UpdateError::Release(ReleaseError::Timeout), Network),
        (UpdateError::Release(ReleaseError::Status(500)), Network),
        (UpdateError::Release(ReleaseError::RedirectRefused), Rejected),
        (UpdateError::Release(ReleaseError::BadUrl), Rejected),
        (UpdateError::Release(ReleaseError::TooLarge), Rejected),
        (UpdateError::BadSignature, Rejected),
        (UpdateError::ManifestInvalid, Rejected),
        (UpdateError::Install(InstallError::SizeMismatch), Rejected),
        (UpdateError::Install(InstallError::HashMismatch), Rejected),
        (UpdateError::Install(InstallError::ProbeFailed), NotRunnable),
        (UpdateError::Install(InstallError::ProbeTimeout), NotRunnable),
        (UpdateError::Install(InstallError::Io), Disk),
        (UpdateError::Install(InstallError::Swap), Swap),
        (UpdateError::Install(InstallError::NotInstallable), Swap),
        (UpdateError::Install(InstallError::Cancelled), Cancelled),
        (UpdateError::Release(ReleaseError::Cancelled), Cancelled),
        (UpdateError::GateClosed(GateClosed::CheckOff), Rejected),
        (UpdateError::Refused(OfferRefusal::NotNewer), Rejected),
    ];
    for (error, expected) in table {
        assert_eq!(failure_of(error), *expected, "{error:?}");
    }
}

#[test]
fn internet_note_cites_github_and_the_ip_address() {
    let pt = internet_note(UiLanguage::Pt);
    assert_eq!(pt, "GitHub (busca de atualizações: o GitHub vê o seu endereço IP)");
    let en = internet_note(UiLanguage::En);
    assert_eq!(en, "GitHub (update check: GitHub sees your IP address)");
}

#[test]
fn check_option_texts_exist_in_both_languages() {
    let pt = check_option_texts(UiLanguage::Pt);
    let en = check_option_texts(UiLanguage::En);
    assert_eq!(pt.label, "Buscar atualizações ao abrir");
    assert_eq!(en.label, "Check for updates on open");
    for texts in [&pt, &en] {
        for line in [texts.help_on, texts.help_off, texts.unreadable, texts.no_channel, texts.on, texts.off] {
            assert!(!line.is_empty());
        }
    }
    assert!(pt.unreadable.contains("updates.toml") && en.unreadable.contains("updates.toml"));
}

#[test]
fn update_screen_has_no_database_imports() {
    let screen = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../mai-desktop/src/screens/update.rs"))
        .unwrap();
    for forbidden in ["mai_db", "rusqlite", "Catalog", "open_catalog"] {
        assert!(!screen.contains(forbidden), "screens/update.rs não pode usar {forbidden}");
    }
}
