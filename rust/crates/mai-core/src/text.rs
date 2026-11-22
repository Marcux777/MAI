use unicode_general_category::{get_general_category, GeneralCategory};
use unicode_normalization::UnicodeNormalization;

fn is_mark(ch: char) -> bool {
    matches!(
        get_general_category(ch),
        GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::EnclosingMark
    )
}

/// Normalizes text using NFKD decomposition, stripping combining marks,
/// keeping alphanumeric/whitespace characters, lowercasing, and collapsing whitespace.
pub fn normalize(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let filtered: String = text
        .nfkd()
        .filter(|&ch| !is_mark(ch))
        .filter(|&ch| ch.is_alphanumeric() || ch.is_whitespace())
        .collect();

    filtered
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn normalize_strips_accents_punctuation_and_collapses_spaces() {
        assert_eq!(normalize("  José   Saramago!  "), "jose saramago");
        assert_eq!(normalize("Dune: Messiah (1969)"), "dune messiah 1969");
        assert_eq!(normalize(""), "");
        assert_eq!(normalize("   \t\n  "), "");
    }
}
