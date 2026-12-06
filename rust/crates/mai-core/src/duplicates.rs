//! Sugestão de duplicatas por título e primeiro autor normalizados (SPEC P3.4). Pura: sem banco, sem rede.

use crate::text::normalize;

/// Um livro como a sugestão o vê.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookKey {
    pub id: i64,
    pub title: String,
    pub authors: Vec<String>,
}

/// Chave de comparação: título e primeiro autor normalizados. `None` se o título não tem letra nem número.
pub fn duplicate_key(title: &str, authors: &[String]) -> Option<(String, String)> {
    let title = normalize(title);
    if title.is_empty() {
        return None;
    }
    let author = authors.first().map(|name| normalize(name)).unwrap_or_default();
    Some((title, author))
}

/// Os livros de `others` que parecem o mesmo que `target`: mesmo título e mesmo primeiro autor. Sem autor de um
/// dos lados, vale só o título. O próprio `target` nunca entra. A ordem de `others` é mantida.
pub fn suggest_duplicates(target: &BookKey, others: &[BookKey]) -> Vec<i64> {
    let Some((title, author)) = duplicate_key(&target.title, &target.authors) else { return Vec::new() };
    others
        .iter()
        .filter(|other| other.id != target.id)
        .filter(|other| {
            duplicate_key(&other.title, &other.authors)
                .is_some_and(|(t, a)| t == title && (author.is_empty() || a.is_empty() || a == author))
        })
        .map(|other| other.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(id: i64, title: &str, authors: &[&str]) -> BookKey {
        BookKey { id, title: title.into(), authors: authors.iter().map(|a| (*a).into()).collect() }
    }

    #[test]
    fn suggests_same_title_and_first_author_ignoring_accents_case_and_punctuation() {
        let target = book(1, "Dom Casmurro", &["Machado de Assis"]);
        let others = [
            book(1, "Dom Casmurro", &["Machado de Assis"]),
            book(2, "DOM  CASMURRO!", &["machado de assís", "Outro"]),
            book(3, "Dom Casmurro", &["Outra Pessoa"]),
            book(4, "Memórias Póstumas", &["Machado de Assis"]),
            book(5, "dom casmurro", &[]),
            book(6, "!!!", &["Machado de Assis"]),
        ];
        assert_eq!(suggest_duplicates(&target, &others), vec![2, 5]);
        assert!(suggest_duplicates(&book(7, "?!", &[]), &others).is_empty());
    }
}
