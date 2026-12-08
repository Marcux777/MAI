//! Registro bibliográfico em CSL-JSON (decisao-csl): a lista de tipos, a montagem limpa do registro e a
//! chave de citação. Sem I/O: quem chama traz os campos de um catálogo e grava o resultado.

use serde_json::{json, Map, Value};

use crate::text::clean_remote;

/// Tipos de item do CSL 1.0.2.
pub const CSL_TYPES: [&str; 45] = [
    "article", "article-journal", "article-magazine", "article-newspaper", "bill", "book", "broadcast",
    "chapter", "classic", "collection", "dataset", "document", "entry", "entry-dictionary",
    "entry-encyclopedia", "event", "figure", "graphic", "hearing", "interview", "legal_case", "legislation",
    "manuscript", "map", "motion_picture", "musical_score", "pamphlet", "paper-conference", "patent",
    "performance", "periodical", "personal_communication", "post", "post-weblog", "regulation", "report",
    "review", "review-book", "software", "song", "speech", "standard", "thesis", "treaty", "webpage",
];

/// As colunas CSL de uma edição, para a ficha do livro.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CslFacts {
    pub item_type: String,
    pub container_title: Option<String>,
    pub issued: Option<String>,
    pub volume: Option<String>,
    pub issue: Option<String>,
    pub page: Option<String>,
    pub citation_key: Option<String>,
}

/// O nome do tipo em português, para a tela.
pub fn type_label(item_type: &str) -> &'static str {
    match item_type {
        "article-journal" => "Artigo de periódico",
        "article" => "Artigo",
        "article-magazine" => "Artigo de revista",
        "article-newspaper" => "Artigo de jornal",
        "paper-conference" => "Trabalho de evento",
        "chapter" => "Capítulo",
        "thesis" => "Tese",
        "report" => "Relatório",
        "dataset" => "Conjunto de dados",
        "standard" => "Norma",
        "review" | "review-book" => "Resenha",
        "webpage" | "post" | "post-weblog" => "Página web",
        "software" => "Software",
        "patent" => "Patente",
        "manuscript" => "Manuscrito",
        "book" => "Livro",
        _ => "Outro",
    }
}

/// Grupo de um tipo CSL na biblioteca (LA-1, `docs/specs/livros-e-artigos.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Book,
    Article,
    Other,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Book, Kind::Article, Kind::Other];

    /// Nome do grupo no plural, para o filtro.
    pub fn plural_label(self) -> &'static str {
        match self {
            Kind::Book => "Livros",
            Kind::Article => "Artigos",
            Kind::Other => "Outros",
        }
    }
}

/// O grupo de um tipo CSL; tipo desconhecido é `Other`.
pub fn kind(item_type: &str) -> Kind {
    match item_type {
        "book" | "classic" | "collection" => Kind::Book,
        "article" | "article-journal" | "article-magazine" | "article-newspaper" | "paper-conference" => Kind::Article,
        _ => Kind::Other,
    }
}

/// Maior PDF que o palpite de LA-3 ainda trata como artigo sem identificador arXiv.
pub const ARTICLE_MAX_PAGES: i32 = 60;

/// LA-3: palpite de tipo de um PDF pelo que a extração já leu (páginas, identificadores e texto das
/// primeiras páginas). `Some("article")` quando parece artigo; `None` deixa o tipo padrão.
pub fn guess_pdf_type(pages: Option<i32>, identifiers: &[String], first_pages: &[&str]) -> Option<&'static str> {
    if crate::ids::isbn_of(identifiers).is_some() {
        return None;
    }
    if crate::ids::arxiv_of(identifiers).is_some() {
        return Some("article");
    }
    let short = pages.is_some_and(|p| (1..=ARTICLE_MAX_PAGES).contains(&p));
    (short && first_pages.iter().any(|text| text.lines().any(is_abstract_heading))).then_some("article")
}

/// Uma linha que abre o resumo: a palavra sozinha ou seguida de `:`, `.`, `—`, `–` ou `-`.
fn is_abstract_heading(line: &str) -> bool {
    let lower = line.trim().to_lowercase();
    ["abstract", "resumo", "resumen", "résumé"].iter().any(|word| {
        lower.strip_prefix(word).is_some_and(|rest| {
            let rest = rest.trim_start();
            rest.is_empty() || rest.starts_with([':', '.', '—', '–', '-'])
        })
    })
}

/// Tipo padrão de uma edição sem registro CSL.
pub const DEFAULT_TYPE: &str = "book";
/// Maior registro gravado.
pub const MAX_CSL_BYTES: usize = 65_536;
const MAX_AUTHORS: usize = 50;
const MAX_TITLE: usize = 1000;
const MAX_CONTAINER: usize = 500;
const MAX_NAME: usize = 200;
const MAX_SHORT: usize = 50;

/// O tipo CSL conhecido, na forma da lista; `None` fora dela.
pub fn csl_type(raw: &str) -> Option<&'static str> {
    let wanted = raw.trim();
    CSL_TYPES.iter().copied().find(|t| *t == wanted)
}

/// Tipo do Crossref (que o CSL do doi.org também usa) para o tipo CSL.
pub fn crossref_type(raw: &str) -> &'static str {
    match raw {
        "journal-article" => "article-journal",
        "proceedings-article" => "paper-conference",
        "book-chapter" | "book-section" | "book-part" | "reference-entry" => "chapter",
        "dissertation" => "thesis",
        "report" | "report-component" => "report",
        "book" | "monograph" | "edited-book" | "reference-book" | "book-set" | "book-series" => "book",
        "dataset" => "dataset",
        "standard" => "standard",
        "peer-review" => "review",
        _ => "article",
    }
}

/// Tipo do OpenAlex para o tipo CSL.
pub fn openalex_type(raw: &str) -> &'static str {
    match raw {
        "book" => "book",
        "book-chapter" => "chapter",
        "dissertation" => "thesis",
        "report" => "report",
        "dataset" => "dataset",
        "standard" => "standard",
        "review" | "peer-review" => "review",
        "preprint" => "article",
        _ => "article-journal",
    }
}

/// Um nome de autor: só sobrenome, nome e forma literal (sem ORCID, afiliação nem e-mail).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CslName {
    pub family: Option<String>,
    pub given: Option<String>,
    pub literal: Option<String>,
}

/// O que um catálogo trouxe, ainda sem limpeza.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CslInput {
    pub item_type: Option<&'static str>,
    pub title: Option<String>,
    pub authors: Vec<CslName>,
    pub container_title: Option<String>,
    /// Ano, mês e dia; mês e dia só se válidos.
    pub issued: Option<(i32, Option<u32>, Option<u32>)>,
    pub volume: Option<String>,
    pub issue: Option<String>,
    pub page: Option<String>,
    pub publisher: Option<String>,
    pub doi: Option<String>,
    pub isbn: Option<String>,
    pub issn: Option<String>,
    pub number_of_pages: Option<i32>,
}

/// O registro pronto: o JSON e as colunas de filtro e ordem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Csl {
    pub item_type: &'static str,
    pub json: String,
    pub container_title: Option<String>,
    pub issued: Option<String>,
    pub volume: Option<String>,
    pub issue: Option<String>,
    pub page: Option<String>,
    /// Sobrenome do primeiro autor, para a chave de citação.
    pub first_family: Option<String>,
    pub title: Option<String>,
    pub year: Option<i32>,
}

fn clean(value: Option<&str>, max: usize) -> Option<String> {
    value.map(|v| clean_remote(v, max, false)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn issued_text(issued: Option<(i32, Option<u32>, Option<u32>)>) -> Option<String> {
    let (year, month, day) = issued?;
    if !(1..=9999).contains(&year) {
        return None;
    }
    Some(match (month.filter(|m| (1..=12).contains(m)), day.filter(|d| (1..=31).contains(d))) {
        (Some(m), Some(d)) => format!("{year:04}-{m:02}-{d:02}"),
        (Some(m), None) => format!("{year:04}-{m:02}"),
        _ => format!("{year:04}"),
    })
}

/// Monta o registro limpo. `None` sem tipo conhecido e sem título.
pub fn build(input: &CslInput) -> Option<Csl> {
    let item_type = input.item_type.and_then(csl_type).unwrap_or(DEFAULT_TYPE);
    let title = clean(input.title.as_deref(), MAX_TITLE)?;
    let container_title = clean(input.container_title.as_deref(), MAX_CONTAINER);
    let volume = clean(input.volume.as_deref(), MAX_SHORT);
    let issue = clean(input.issue.as_deref(), MAX_SHORT);
    let page = clean(input.page.as_deref(), MAX_SHORT);
    let issued = issued_text(input.issued);
    let authors: Vec<Value> = input
        .authors
        .iter()
        .filter_map(|name| {
            let mut out = Map::new();
            for (key, value) in [("family", &name.family), ("given", &name.given), ("literal", &name.literal)] {
                if let Some(v) = clean(value.as_deref(), MAX_NAME) {
                    out.insert(key.into(), Value::String(v));
                }
            }
            (!out.is_empty()).then_some(Value::Object(out))
        })
        .take(MAX_AUTHORS)
        .collect();
    let first_family = authors.first().and_then(|a| {
        a["family"].as_str().map(str::to_string).or_else(|| a["literal"].as_str()?.split_whitespace().last().map(str::to_string))
    });

    let mut record = Map::new();
    record.insert("type".into(), json!(item_type));
    record.insert("title".into(), json!(title));
    if !authors.is_empty() {
        record.insert("author".into(), Value::Array(authors));
    }
    let texts = [
        ("container-title", container_title.clone()),
        ("volume", volume.clone()),
        ("issue", issue.clone()),
        ("page", page.clone()),
        ("publisher", clean(input.publisher.as_deref(), MAX_CONTAINER)),
        ("DOI", clean(input.doi.as_deref(), MAX_NAME)),
        ("ISBN", clean(input.isbn.as_deref(), MAX_SHORT)),
        ("ISSN", clean(input.issn.as_deref(), MAX_SHORT)),
    ];
    for (key, value) in texts {
        if let Some(v) = value {
            record.insert(key.into(), Value::String(v));
        }
    }
    if let Some((year, month, day)) = input.issued.filter(|_| issued.is_some()) {
        let parts: Vec<i64> = [Some(year as i64), month.map(i64::from), day.map(i64::from)]
            .into_iter()
            .take(issued.as_deref().map_or(1, |t| t.split('-').count()))
            .flatten()
            .collect();
        record.insert("issued".into(), json!({ "date-parts": [parts] }));
    }
    if let Some(pages) = input.number_of_pages.filter(|p| *p > 0) {
        record.insert("number-of-pages".into(), json!(pages.to_string()));
    }
    let json = serde_json::to_string(&Value::Object(record)).ok().filter(|j| j.len() <= MAX_CSL_BYTES)?;
    Some(Csl {
        item_type,
        json,
        container_title,
        year: input.issued.map(|(y, _, _)| y).filter(|y| (1..=9999).contains(y)),
        issued,
        volume,
        issue,
        page,
        first_family,
        title: Some(title),
    })
}

/// O registro mínimo de um DOI resolvido sem dados (DOI inexistente nos catálogos ou de outra obra): marca a
/// consulta como feita sem mudar o tipo.
pub fn minimal(item_type: &str, doi: Option<&str>) -> String {
    let mut record = Map::new();
    record.insert("type".into(), json!(csl_type(item_type).unwrap_or(DEFAULT_TYPE)));
    if let Some(doi) = clean(doi, MAX_NAME) {
        record.insert("DOI".into(), json!(doi));
    }
    Value::Object(record).to_string()
}

fn ascii_word(text: &str) -> String {
    crate::text::normalize(text).chars().filter(char::is_ascii_alphanumeric).collect()
}

const STOP_WORDS: [&str; 24] = [
    "a", "an", "the", "of", "on", "in", "and", "for", "to", "o", "os", "as", "um", "uma", "de", "do", "da",
    "dos", "das", "e", "em", "no", "na", "el",
];

/// A base da chave de citação: sobrenome + ano + primeira palavra significativa do título, em ASCII minúsculo
/// (`vaswani2017attention`). Parte sem nada em ASCII vira `item`.
pub fn citation_key_base(family: Option<&str>, year: Option<i32>, title: Option<&str>) -> String {
    let name = family.map(ascii_word).filter(|w| !w.is_empty()).unwrap_or_else(|| "item".into());
    let word = title
        .unwrap_or_default()
        .split(|c: char| !c.is_alphanumeric())
        .map(ascii_word)
        .find(|w| !w.is_empty() && !STOP_WORDS.contains(&w.as_str()))
        .unwrap_or_else(|| "item".into());
    let year = year.map(|y| y.to_string()).unwrap_or_default();
    format!("{name}{year}{word}")
}

/// O sufixo de desempate: `a`…`z`, depois `aa`, `ab`…
pub fn key_suffix(mut n: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'a' + (n % 26) as u8);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_csl_type_falls_in_one_group() {
        assert_eq!(kind("book"), Kind::Book);
        assert_eq!(kind("collection"), Kind::Book);
        for t in ["article", "article-journal", "article-magazine", "article-newspaper", "paper-conference"] {
            assert_eq!(kind(t), Kind::Article, "{t}");
        }
        assert_eq!(kind("thesis"), Kind::Other);
        assert_eq!(kind("chapter"), Kind::Other);
        assert_eq!(kind("algo-novo"), Kind::Other);
        assert!(CSL_TYPES.iter().all(|t| Kind::ALL.contains(&kind(t))));
    }

    #[test]
    fn a_short_pdf_with_an_abstract_heading_is_an_article() {
        let ids: Vec<String> = Vec::new();
        for text in [
            "Attention Is All You Need\nAbstract\nThe dominant models",
            "Título\nRESUMO: Este trabalho",
            "Title\nAbstract—This paper presents",
            "Title\n  Abstract. We study",
            "Titre\nRésumé - Nous",
            "Título\nResumen\nEste",
        ] {
            assert_eq!(guess_pdf_type(Some(12), &ids, &["capa", text]), Some("article"), "{text}");
        }
    }

    #[test]
    fn books_and_unclear_pdfs_keep_the_default_type() {
        let none: Vec<String> = Vec::new();
        let abstract_page = ["Title\nAbstract\nWe study"];
        // ISBN manda mais que o resumo e que o arXiv.
        let isbn = vec!["9780131103627".to_string(), "arxiv:1706.03762".to_string()];
        assert_eq!(guess_pdf_type(Some(12), &isbn, &abstract_page), None);
        assert_eq!(guess_pdf_type(Some(ARTICLE_MAX_PAGES + 1), &none, &abstract_page), None);
        assert_eq!(guess_pdf_type(None, &none, &abstract_page), None);
        assert_eq!(guess_pdf_type(Some(0), &none, &abstract_page), None);
        assert_eq!(guess_pdf_type(Some(12), &none, &["Abstract algebra\nChapter 1"]), None);
        assert_eq!(guess_pdf_type(Some(12), &none, &["Resumo do capítulo"]), None);
        assert_eq!(guess_pdf_type(Some(12), &none, &["Summary\nThis report"]), None);
        assert_eq!(guess_pdf_type(Some(12), &none, &[]), None);
        assert_eq!(guess_pdf_type(Some(ARTICLE_MAX_PAGES), &none, &abstract_page), Some("article"));
    }

    #[test]
    fn an_arxiv_identifier_makes_an_article_of_any_length() {
        let ids = vec!["arxiv:1706.03762".to_string()];
        assert_eq!(guess_pdf_type(Some(300), &ids, &[]), Some("article"));
    }

    #[test]
    fn the_record_keeps_only_known_fields_and_the_key_is_ascii() {
        let input = CslInput {
            item_type: Some("article-journal"),
            title: Some("Deep\u{0}  learning".into()),
            authors: vec![CslName { family: Some("LeCun".into()), given: Some("Yann".into()), literal: None }; 60],
            container_title: Some("Nature".into()),
            issued: Some((2015, Some(5), Some(27))),
            volume: Some("521".into()),
            issue: Some("7553".into()),
            page: Some("436-444".into()),
            ..Default::default()
        };
        let csl = build(&input).unwrap();
        let value: Value = serde_json::from_str(&csl.json).unwrap();
        assert_eq!(value["type"], "article-journal");
        assert_eq!(value["author"].as_array().unwrap().len(), 50);
        assert_eq!(value["issued"]["date-parts"][0], json!([2015, 5, 27]));
        assert_eq!((csl.issued.as_deref(), csl.page.as_deref()), (Some("2015-05-27"), Some("436-444")));
        assert_eq!(citation_key_base(csl.first_family.as_deref(), csl.year, csl.title.as_deref()), "lecun2015deep");
        assert_eq!(citation_key_base(Some("Ångström"), None, Some("O Ensaio")), "angstromensaio");
        assert_eq!(citation_key_base(Some("李"), Some(2020), Some("的")), "item2020item");
        assert_eq!((key_suffix(0), key_suffix(25), key_suffix(26), key_suffix(27)), ("a".into(), "z".into(), "aa".into(), "ab".into()));
        assert_eq!(csl_type("journal-article"), None);
        assert_eq!(crossref_type("journal-article"), "article-journal");
        assert_eq!(crossref_type("proceedings-article"), "paper-conference");
    }
}
