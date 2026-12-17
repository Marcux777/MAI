//! Título, descrição e assuntos de uma estante (docs/specs/estantes-mcp.md, E1 e E3).
use std::collections::BTreeSet;

use crate::text::fold;

pub const MAX_NAME: usize = 100;
pub const MAX_DESCRIPTION: usize = 500;
pub const MAX_TAGS: usize = 20;
pub const MAX_TAG: usize = 60;

/// Uma linha sem caracteres de controle, com espaços repetidos reunidos, dentro de `max` caracteres.
fn line(text: &str, max: usize) -> Option<String> {
    if text.chars().any(char::is_control) {
        return None;
    }
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (clean.chars().count() <= max).then_some(clean)
}

pub fn name(text: &str) -> Result<String, &'static str> {
    line(text, MAX_NAME).filter(|s| !s.is_empty())
        .ok_or("O título da estante precisa ter de 1 a 100 caracteres, sem caracteres de controle.")
}

/// Vazia limpa a descrição.
pub fn description(text: &str) -> Result<String, &'static str> {
    line(text, MAX_DESCRIPTION).ok_or("A descrição da estante aceita até 500 caracteres, sem caracteres de controle.")
}

/// Assuntos de mesma chave (`text::fold`) contam como um, com a primeira grafia.
pub fn tags(list: &[String]) -> Result<Vec<String>, &'static str> {
    let mut seen = BTreeSet::new();
    let mut kept = Vec::new();
    for tag in list {
        let tag = line(tag, MAX_TAG).filter(|s| !s.is_empty())
            .ok_or("Cada assunto precisa ter de 1 a 60 caracteres, sem caracteres de controle.")?;
        if seen.insert(fold(&tag)) {
            kept.push(tag);
        }
    }
    if kept.len() > MAX_TAGS {
        return Err("Uma estante aceita até 20 assuntos.");
    }
    Ok(kept)
}

/// Palavras da chave de um texto. `+` e `#` fazem parte da palavra, para distinguir C, C++ e C#.
fn words(text: &str) -> Vec<String> {
    fold(text)
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '+' | '#')))
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(str::to_string)
        .collect()
}

/// Termos de uma consulta por assunto.
pub struct Terms(Vec<String>);

impl Terms {
    pub fn parse(query: &str) -> Option<Self> {
        let terms = words(query);
        (!terms.is_empty()).then_some(Self(terms))
    }

    /// Todo termo inicia alguma palavra de algum dos textos.
    pub fn found_in<'a>(&self, texts: impl IntoIterator<Item = &'a str>) -> bool {
        let words: Vec<_> = texts.into_iter().flat_map(words).collect();
        self.0.iter().all(|term| words.iter().any(|word| word.starts_with(term.as_str())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn fields_are_trimmed_bounded_and_single_line() {
        assert_eq!(name("  Redes   neurais "), Ok("Redes neurais".into()));
        assert_eq!(name(&"é".repeat(100)), Ok("é".repeat(100)));
        for bad in ["", "   ", "a\nb", "a\u{7}", &"é".repeat(101)] {
            assert!(name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(description("  "), Ok(String::new()));
        assert!(description(&"a".repeat(500)).is_ok());
        assert!(description(&"a".repeat(501)).is_err());
        assert!(description("a\tb").is_err());
    }

    #[test]
    fn subjects_merge_by_case_and_accent_but_keep_symbols() {
        assert_eq!(
            tags(&list(&["IA", " Visão  computacional ", "ia", "visao computacional", "C", "C++", "c#", "C#"])),
            Ok(list(&["IA", "Visão computacional", "C", "C++", "c#"]))
        );
        assert_eq!(tags(&[]), Ok(vec![]));
        assert!(tags(&list(&["ok", " "])).is_err());
        assert!(tags(&list(&["a\nb"])).is_err());
        assert!(tags(&[String::from("a").repeat(60)]).is_ok());
        assert!(tags(&[String::from("a").repeat(61)]).is_err());
        let many: Vec<_> = (0..21).map(|n| format!("t{n}")).collect();
        assert!(tags(&many[..20]).is_ok());
        assert!(tags(&many).is_err());
        // O limite vale para os assuntos distintos.
        let repeated: Vec<_> = (0..30).map(|_| "IA".to_string()).collect();
        assert_eq!(tags(&repeated), Ok(list(&["IA"])));
    }

    #[test]
    fn every_query_term_must_start_some_word() {
        let shelf = ["Pesquisa › Aprendizado-de-máquina", "Modelos para visão", "C++", "Grafos"];
        for (query, found) in [
            ("maquina", true), ("APREND graf", true), ("visão c++", true), ("c", true),
            ("quina", false), ("grafos bio", false), ("c#", false),
        ] {
            assert_eq!(Terms::parse(query).unwrap().found_in(shelf), found, "{query}");
        }
        assert!(!Terms::parse("c++").unwrap().found_in(["C"]));
        for empty in ["", "  ", "++", "›!?"] {
            assert!(Terms::parse(empty).is_none(), "{empty:?}");
        }
        // Termo sem letra nem número é ignorado.
        assert!(Terms::parse("grafos ++").unwrap().found_in(shelf));
    }
}
