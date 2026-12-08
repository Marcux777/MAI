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

/// O que a pessoa digitou para importar um trabalho (SPEC-DB DB-1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkId {
    Doi(String),
    Arxiv { id: String, version: Option<u32> },
}

pub const WORK_ID_HELP: &str = "Use um DOI (10.1038/nature12373) ou um id do arXiv (2401.12345 ou hep-th/9901001).";

/// O prefixo de DOI que o DataCite dá aos trabalhos do arXiv.
pub const ARXIV_DOI_PREFIX: &str = "10.48550/arxiv.";

impl WorkId {
    /// O DOI usado para os metadados: o próprio, ou `10.48550/arxiv.<id>` (DataCite).
    pub fn doi(&self) -> String {
        match self {
            WorkId::Doi(doi) => doi.clone(),
            WorkId::Arxiv { id, .. } => format!("{ARXIV_DOI_PREFIX}{}", id.to_ascii_lowercase()),
        }
    }
}

fn arxiv_version(raw: &str) -> Option<u32> {
    let (head, version) = raw.rsplit_once(['v', 'V'])?;
    // `v0` não existe no arXiv: a URL do PDF daria 404.
    (digits(version, 1..=3) && head.ends_with(|c: char| c.is_ascii_digit())).then(|| version.parse().ok().filter(|&v: &u32| v >= 1))?
}

/// DOI ou arXiv, com prefixo, versão ou URL (DB-1). `None` para o resto.
pub fn parse_work_id(raw: &str) -> Option<WorkId> {
    let text = raw.trim();
    let mut arxiv_text = None;
    for prefix in ["https://arxiv.org/abs/", "https://arxiv.org/pdf/", "http://arxiv.org/abs/", "http://arxiv.org/pdf/"] {
        if let Some(rest) = strip_prefix_ci(text, prefix) {
            let rest = rest.trim_end_matches('/');
            arxiv_text = Some(rest.strip_suffix(".pdf").unwrap_or(rest));
        }
    }
    // Tudo o que `normalize_doi` aceita (inclusive `urn:doi:`) é DOI; o resto é tentado como arXiv.
    if arxiv_text.is_none() && normalize_doi(text).is_none() {
        arxiv_text = Some(text);
    }
    if let Some(candidate) = arxiv_text {
        let bare = strip_prefix_ci(candidate, ARXIV_PREFIX).unwrap_or(candidate).trim();
        if let Some(id) = normalize_arxiv(bare) {
            return Some(WorkId::Arxiv { id, version: arxiv_version(bare.trim_end_matches(TRAILING)) });
        }
        return None;
    }
    let doi = normalize_doi(text)?;
    if let Some(rest) = doi.strip_prefix(ARXIV_DOI_PREFIX) {
        if let Some(id) = normalize_arxiv(rest) {
            return Some(WorkId::Arxiv { id, version: arxiv_version(rest) });
        }
    }
    Some(WorkId::Doi(doi))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db1_work_ids_accept_doi_and_arxiv_forms() {
        let doi = |s: &str| Some(WorkId::Doi(s.to_string()));
        let arxiv = |id: &str, version| Some(WorkId::Arxiv { id: id.to_string(), version });
        assert_eq!(parse_work_id(" 10.1038/Nature12373 "), doi("10.1038/nature12373"));
        assert_eq!(parse_work_id("doi:10.1038/nature12373"), doi("10.1038/nature12373"));
        assert_eq!(parse_work_id("https://doi.org/10.1038/nature12373"), doi("10.1038/nature12373"));
        assert_eq!(parse_work_id("https://dx.doi.org/10.1038/nature12373"), doi("10.1038/nature12373"));
        assert_eq!(parse_work_id("urn:doi:10.1038/nature12373"), doi("10.1038/nature12373"));
        assert_eq!(parse_work_id("arXiv:1706.03762v0"), arxiv("1706.03762", None));
        assert_eq!(parse_work_id("1706.03762"), arxiv("1706.03762", None));
        assert_eq!(parse_work_id("arXiv:1706.03762v5"), arxiv("1706.03762", Some(5)));
        assert_eq!(parse_work_id("https://arxiv.org/abs/2401.12345v2"), arxiv("2401.12345", Some(2)));
        assert_eq!(parse_work_id("https://arxiv.org/pdf/2401.12345.pdf"), arxiv("2401.12345", None));
        assert_eq!(parse_work_id("hep-th/9901001"), arxiv("hep-th/9901001", None));
        assert_eq!(parse_work_id("https://doi.org/10.48550/arXiv.1706.03762"), arxiv("1706.03762", None));
        assert_eq!(arxiv("1706.03762", None).unwrap().doi(), "10.48550/arxiv.1706.03762");
        for junk in ["", "abc", "10.12/x", "2113.00001", "https://example.org/abs/1706.03762", "isbn 978-0", "10.1234/a?b"] {
            assert_eq!(parse_work_id(junk), None, "{junk}");
        }
    }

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

    proptest::proptest! {
        /// DB-1: todo DOI bem formado, em qualquer das formas aceitas, vira o mesmo DOI em minúsculas;
        /// nada faz o parser entrar em pânico.
        #[test]
        fn db1_doi_forms_agree(registrant in "[0-9]{4,9}", suffix in "[A-Za-z0-9._;()/:<>-]{1,40}", junk in any_string()) {
            let doi = format!("10.{registrant}/{suffix}");
            proptest::prop_assume!(!suffix.split('/').any(|p| p == "." || p == ".."));
            proptest::prop_assume!(!suffix.ends_with(['.', ',', ';', ':', ')', '>']));
            let want = normalize_doi(&doi);
            proptest::prop_assume!(want.is_some());
            for form in [doi.clone(), format!("doi:{doi}"), format!("https://doi.org/{doi}"), format!("urn:doi:{doi}")] {
                let got = parse_work_id(&form);
                if !want.as_deref().unwrap().starts_with("10.48550/arxiv.") {
                    proptest::prop_assert_eq!(got, Some(WorkId::Doi(want.clone().unwrap())), "{}", form);
                }
            }
            let _ = parse_work_id(&junk);
        }
    }

    fn any_string() -> impl proptest::strategy::Strategy<Value = String> {
        proptest::prelude::any::<String>()
    }
}
