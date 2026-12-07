//! DOI e id do arXiv (M5): normalização e busca em texto. Puro, sem regex.
//!
//! Nas listas de `identifiers` eles vão como `doi:<valor>` e `arxiv:<valor>`, ao lado dos ISBN.

use crate::isbn::isbn13;

pub const DOI_PREFIX: &str = "doi:";
pub const ARXIV_PREFIX: &str = "arxiv:";
pub const MAX_DOI_CHARS: usize = 200;

const TRAILING: [char; 5] = ['.', ',', ';', ')', ']'];

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &text[prefix.len()..])
}

/// `10.<4–9 dígitos>/<sufixo>` em minúsculas. Só ASCII visível, sem `? # % \` e sem trechos
/// `.` ou `..`: o valor vai no caminho de um endereço.
pub fn normalize_doi(raw: &str) -> Option<String> {
    let mut text = raw.trim();
    for prefix in ["urn:", "https://doi.org/", "http://doi.org/", "https://dx.doi.org/", "http://dx.doi.org/", DOI_PREFIX] {
        if let Some(rest) = strip_prefix_ci(text, prefix) {
            text = rest.trim_start();
        }
    }
    let text = text.trim_end_matches(TRAILING);
    if text.len() > MAX_DOI_CHARS
        || !text.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'?' | b'#' | b'%' | b'\\'))
        || text.split('/').any(|part| part == "." || part == "..")
    {
        return None;
    }
    let (registrant, suffix) = text.strip_prefix("10.")?.split_once('/')?;
    if !(4..=9).contains(&registrant.len()) || !registrant.bytes().all(|b| b.is_ascii_digit()) || suffix.is_empty() {
        return None;
    }
    Some(text.to_ascii_lowercase())
}

fn month_ok(yymm: &str) -> bool {
    yymm.len() == 4
        && yymm.bytes().all(|b| b.is_ascii_digit())
        && matches!(yymm[2..].parse::<u8>(), Ok(1..=12))
}

fn digits(text: &str, lengths: std::ops::RangeInclusive<usize>) -> bool {
    lengths.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

/// `AAMM.NNNN(N)` ou `área/AAMMNNN`, sem o `vN`. A subclasse antiga (`math.GT/…`) sai: ela não
/// faz parte do id.
pub fn normalize_arxiv(raw: &str) -> Option<String> {
    let mut text = raw.trim();
    if let Some(rest) = strip_prefix_ci(text, ARXIV_PREFIX) {
        text = rest.trim_start();
    }
    let mut text = text.trim_end_matches(TRAILING);
    if let Some((head, version)) = text.rsplit_once(['v', 'V']) {
        if digits(version, 1..=3) && head.ends_with(|c: char| c.is_ascii_digit()) {
            text = head;
        }
    }
    if let Some((area, number)) = text.split_once('/') {
        let archive = area.split_once('.').map_or(area, |(archive, class)| {
            let class_ok = (2..=20).contains(&class.len()) && class.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-');
            if class_ok { archive } else { "" }
        });
        let archive_ok = (2..=20).contains(&archive.len())
            && archive.starts_with(|c: char| c.is_ascii_alphabetic())
            && archive.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-');
        return (archive_ok && digits(number, 7..=7) && month_ok(&number[..4]))
            .then(|| format!("{}/{number}", archive.to_ascii_lowercase()));
    }
    let (yymm, number) = text.split_once('.')?;
    (month_ok(yymm) && digits(number, 4..=5)).then(|| format!("{yymm}.{number}"))
}

/// O pedaço do texto a partir de `start` até o primeiro espaço ou delimitador; `None` se for
/// longo demais para ser um identificador.
fn token_at(text: &str, start: usize) -> Option<&str> {
    let rest = &text[start..];
    let end = rest
        .char_indices()
        .take(MAX_DOI_CHARS + 8)
        .find(|(_, c)| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | '{' | '}' | '|' | '^' | '`'))
        .map_or(rest.len(), |(index, _)| index);
    (end <= MAX_DOI_CHARS + 8).then(|| &rest[..end])
}

/// O primeiro DOI válido do texto.
pub fn find_doi(text: &str) -> Option<String> {
    text.match_indices("10.")
        .filter(|(start, _)| !text[..*start].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '.'))
        .find_map(|(start, _)| token_at(text, start).and_then(normalize_doi))
}

/// O primeiro carimbo `arXiv:<id>` do texto.
pub fn find_arxiv(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    lower
        .match_indices(ARXIV_PREFIX)
        .find_map(|(start, _)| token_at(text, start + ARXIV_PREFIX.len()).and_then(normalize_arxiv))
}

pub fn doi_of(identifiers: &[String]) -> Option<String> {
    identifiers
        .iter()
        .find_map(|raw| strip_prefix_ci(raw.trim(), DOI_PREFIX).or_else(|| strip_prefix_ci(raw.trim(), "urn:doi:")))
        .and_then(normalize_doi)
}

pub fn arxiv_of(identifiers: &[String]) -> Option<String> {
    identifiers
        .iter()
        .find_map(|raw| strip_prefix_ci(raw.trim(), ARXIV_PREFIX))
        .and_then(normalize_arxiv)
}

/// O primeiro ISBN válido. DOI e arXiv ficam de fora: os dígitos deles poderiam passar por ISBN.
pub fn isbn_of(identifiers: &[String]) -> Option<String> {
    identifiers
        .iter()
        .filter(|raw| {
            let raw = raw.trim();
            ![DOI_PREFIX, ARXIV_PREFIX, "urn:doi:", "10."].iter().any(|p| strip_prefix_ci(raw, p).is_some())
        })
        .find_map(|raw| isbn13(raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t1_doi_and_arxiv_are_normalized_and_junk_is_refused() {
        assert_eq!(find_doi("ver https://doi.org/10.1000/AbC.1.").as_deref(), Some("10.1000/abc.1"));
        assert_eq!(find_doi("(doi:10.1234/first) e 10.1234/second").as_deref(), Some("10.1234/first"));
        assert_eq!(find_arxiv("arXiv:2101.00001v2 [cs.LG] 1 Jan").as_deref(), Some("2101.00001"));
        assert_eq!(find_arxiv("arXiv:hep-th/9711200v2").as_deref(), Some("hep-th/9711200"));
        assert_eq!(normalize_arxiv("math.GT/0309136").as_deref(), Some("math/0309136"));

        for junk in ["10.12/x y", "10.1234/a?b", "10.1234/a%2f", "10.1234/../x", "10.1234/a\\b", "10.1234/é"] {
            assert_eq!(normalize_doi(junk), None, "{junk}");
        }
        assert_eq!(normalize_arxiv("2113.00001"), None, "mês 13");
        assert_eq!(normalize_arxiv("../etc/9711200"), None);
        assert_eq!(find_doi("versão 210.1234/x"), None);
    }

    #[test]
    fn a_doi_or_arxiv_entry_is_never_read_as_an_isbn() {
        let list = vec!["doi:10.9780/306406157".to_string(), "978-0-306-40615-7".to_string()];
        assert_eq!(isbn_of(&list[..1]), None);
        assert_eq!(isbn_of(&list).as_deref(), Some("9780306406157"));
    }
}
