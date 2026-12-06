//! SPEC-UPD R3b e R4: versão `X.Y.Z`, decisão da oferta e texto das novidades. Puro, sem I/O.

use mai_core::version::{
    decide_offer, validate_notes, NotesError, OfferRefusal, Version, NOTES_MAX_CHARS,
    NOTES_MAX_LINES,
};

fn v(text: &str) -> Version {
    Version::parse(text).unwrap_or_else(|| panic!("versão válida esperada: {text}"))
}

#[test]
fn version_parses_only_the_strict_x_y_z_form() {
    assert_eq!(v("0.2.0").to_string(), "0.2.0");
    assert_eq!(v("10.20.30").to_string(), "10.20.30");
    for bad in [
        "", "1", "1.2", "1.2.3.4", "v1.2.3", "1.2.3-beta", "1.2.3-beta.1", "1.2.3+build", "01.2.3",
        "1.02.3", "1.2.03", "1.2.-3", "+1.2.3", "1.2.3 ", " 1.2.3", "1..3", "a.b.c", "1.2.3\n",
        "１.２.３", "1.2.3\0",
    ] {
        assert!(Version::parse(bad).is_none(), "{bad:?} deveria ser recusada");
    }
}

#[test]
fn version_zero_is_valid_but_leading_zeros_are_not() {
    assert!(Version::parse("0.0.0").is_some());
    assert!(Version::parse("0.10.0").is_some());
    assert!(Version::parse("00.0.0").is_none());
}

#[test]
fn version_rejects_numbers_that_overflow() {
    assert!(Version::parse("4294967295.0.0").is_some());
    assert!(Version::parse("4294967296.0.0").is_none());
    assert!(Version::parse("1.99999999999999999999.0").is_none());
}

#[test]
fn version_compares_numerically_not_as_text() {
    assert!(v("0.10.0") > v("0.9.0"));
    assert!(v("1.0.0") > v("0.99.99"));
    assert!(v("0.2.1") > v("0.2.0"));
    assert!(v("2.0.0") > v("1.99.99"));
    assert_eq!(v("1.2.3"), v("1.2.3"));
    assert!(v("0.1.0") < v("0.1.1"));
}

#[test]
fn tag_must_be_v_then_a_strict_version() {
    assert_eq!(Version::parse_tag("v0.2.0"), Some(v("0.2.0")));
    for bad in ["0.2.0", "V0.2.0", "v0.2.0-beta", "v0.2", "vv0.2.0", "v", "", "v0.2.0 ", "refs/tags/v0.2.0"] {
        assert!(Version::parse_tag(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn offer_requires_manifest_equal_to_tag_and_newer_than_current() {
    let current = v("0.1.0");
    assert_eq!(decide_offer(current, v("0.2.0"), v("0.2.0"), None), Ok(()));
    // Mesma versão e versão mais antiga: nenhuma oferta.
    assert_eq!(decide_offer(current, v("0.1.0"), v("0.1.0"), None), Err(OfferRefusal::NotNewer));
    assert_eq!(decide_offer(v("0.3.0"), v("0.2.0"), v("0.2.0"), None), Err(OfferRefusal::NotNewer));
    // Manifesto de outra versão que a da tag: recusado, mesmo que seja mais novo que a atual.
    assert_eq!(
        decide_offer(current, v("0.2.0"), v("0.3.0"), None),
        Err(OfferRefusal::TagMismatch)
    );
    assert_eq!(
        decide_offer(current, v("0.3.0"), v("0.2.0"), None),
        Err(OfferRefusal::TagMismatch)
    );
}

#[test]
fn skipped_version_hides_only_that_version() {
    let current = v("0.1.0");
    assert_eq!(
        decide_offer(current, v("0.2.0"), v("0.2.0"), Some(v("0.2.0"))),
        Err(OfferRefusal::Skipped)
    );
    assert_eq!(decide_offer(current, v("0.2.1"), v("0.2.1"), Some(v("0.2.0"))), Ok(()));
    assert_eq!(decide_offer(current, v("0.2.0"), v("0.2.0"), Some(v("0.1.5"))), Ok(()));
}

#[test]
fn notes_accept_accents_emoji_and_newlines() {
    assert_eq!(validate_notes(""), Ok(()));
    assert_eq!(validate_notes("Correções e melhorias: açúcar, coração, über 📚\nSegunda linha"), Ok(()));
    assert_eq!(validate_notes("日本語のノート ✓"), Ok(()));
}

#[test]
fn notes_refuse_bidi_zero_width_and_other_format_characters() {
    for (name, c) in [
        ("U+202E", '\u{202E}'),
        ("U+2066", '\u{2066}'),
        ("U+2069", '\u{2069}'),
        ("U+200B", '\u{200B}'),
        ("U+200F", '\u{200F}'),
        ("U+FEFF", '\u{FEFF}'),
        ("U+00AD", '\u{00AD}'),
    ] {
        let text = format!("antes{c}depois");
        assert_eq!(validate_notes(&text), Err(NotesError::ForbiddenChar(c)), "{name}");
    }
}

#[test]
fn notes_refuse_control_characters_except_the_newline() {
    for c in ['\r', '\t', '\u{0}', '\u{1B}', '\u{7F}', '\u{85}', '\u{9B}'] {
        assert_eq!(
            validate_notes(&format!("a{c}b")),
            Err(NotesError::ForbiddenChar(c)),
            "U+{:04X}",
            c as u32
        );
    }
    assert_eq!(validate_notes("a\nb"), Ok(()));
}

#[test]
fn notes_refuse_the_unicode_line_and_paragraph_separators() {
    for c in ['\u{2028}', '\u{2029}'] {
        assert_eq!(validate_notes(&format!("a{c}b")), Err(NotesError::ForbiddenChar(c)));
    }
}

#[test]
fn notes_are_limited_to_600_characters_and_8_lines() {
    assert_eq!(NOTES_MAX_CHARS, 600);
    assert_eq!(NOTES_MAX_LINES, 8);
    // Conta caracteres, não bytes: 600 letras acentuadas passam, 601 não.
    assert_eq!(validate_notes(&"é".repeat(600)), Ok(()));
    assert_eq!(validate_notes(&"é".repeat(601)), Err(NotesError::TooLong));
    let eight = ["x"; 8].join("\n");
    assert_eq!(validate_notes(&eight), Ok(()));
    let nine = ["x"; 9].join("\n");
    assert_eq!(validate_notes(&nine), Err(NotesError::TooManyLines));
}
