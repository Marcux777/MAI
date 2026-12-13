//! Exportação BibTeX (SPEC-DB DB-9 e DB-10). Puro: recebe o que a edição tem e devolve o texto do `.bib`.
//!
//! O registro CSL da edição tem prioridade; as colunas da edição preenchem o que faltar. Todo valor passa
//! por `escape`, de modo que nada vindo de um catálogo abre ou fecha uma entrada.

use serde_json::Value;

/// O que a exportação sabe de uma edição.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BibRef {
    pub key: String,
    pub item_type: String,
    pub csl_json: Option<String>,
    pub title: String,
    /// Autores da edição, na forma literal ("Nome Sobrenome"); usados se o registro não tiver autores.
    pub authors: Vec<String>,
    pub year: Option<i32>,
    pub publisher: Option<String>,
    pub container_title: Option<String>,
    pub volume: Option<String>,
    pub issue: Option<String>,
    pub page: Option<String>,
    pub doi: Option<String>,
    pub isbn: Option<String>,
    pub issn: Option<String>,
    pub arxiv: Option<String>,
}

/// O texto do arquivo e as chaves recusadas (fora de `[A-Za-z0-9:_-]+`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BibOutput {
    pub text: String,
    pub skipped: Vec<String>,
}

pub fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 200 && key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn invisible(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// DB-10: escape de um valor de texto.
pub fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\textbackslash{}"),
            // O BibTeX clássico conta toda chave, mesmo depois de `\`: `\}` fecharia o campo.
            '{' => out.push_str("\\textbraceleft{}"),
            '}' => out.push_str("\\textbraceright{}"),
            '&' | '%' | '$' | '#' | '_' => {
                out.push('\\');
                out.push(c);
            }
            '~' => out.push_str("\\textasciitilde{}"),
            '^' => out.push_str("\\textasciicircum{}"),
            c if invisible(c) => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// DB-10: em `doi` e `url` os estilos leem o valor literalmente, então `\ { }` saem (um identificador
/// real não os tem) e só `%` é escapado.
pub(crate) fn escape_verbatim(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '%' => out.push_str("\\%"),
            '\\' | '{' | '}' => {}
            c if invisible(c) || c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

/// Título: palavras com maiúscula depois da primeira letra ficam entre chaves (`{BERT}`, `{iPhone}`).
pub(crate) fn title_value(title: &str) -> String {
    title
        .split(' ')
        .map(|word| {
            let escaped = escape(word);
            if word.chars().skip(1).any(char::is_uppercase) {
                format!("{{{escaped}}}")
            } else {
                escaped
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Uma parte de nome que o BibTeX partiria (espaço, vírgula ou a palavra "and") vai entre chaves.
fn name_part(part: &str, protect_spaces: bool) -> String {
    let escaped = escape(part.trim());
    let risky = part.contains(',')
        || part.split_whitespace().any(|w| w.eq_ignore_ascii_case("and"))
        || (protect_spaces && part.trim().contains(char::is_whitespace));
    if risky {
        format!("{{{escaped}}}")
    } else {
        escaped
    }
}

pub(crate) fn csl_name(name: &Value) -> Option<String> {
    let text = |k: &str| name[k].as_str().map(str::trim).filter(|s| !s.is_empty());
    match (text("family"), text("given"), text("literal")) {
        (Some(family), Some(given), _) => Some(format!("{}, {}", name_part(family, true), name_part(given, false))),
        (Some(family), None, _) => Some(name_part(family, true)),
        (None, _, Some(literal)) => Some(format!("{{{}}}", escape(literal))),
        (None, Some(given), None) => Some(format!("{{{}}}", escape(given))),
        _ => None,
    }
}

pub(crate) fn pages_value(page: &str) -> String {
    let unified = page.trim().replace(['\u{2013}', '\u{2014}'], "-");
    let mut out = String::new();
    let mut chars = unified.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '-' {
            while chars.peek() == Some(&'-') {
                chars.next();
            }
            out.push_str("--");
        } else {
            out.push(c);
        }
    }
    escape(&out)
}

struct Fields {
    record: Value,
}

impl Fields {
    fn text(&self, key: &str) -> Option<String> {
        match &self.record[key] {
            Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }
    fn date_part(&self, i: usize) -> Option<i64> {
        let part = &self.record["issued"]["date-parts"][0][i];
        part.as_i64().or_else(|| part.as_str()?.parse().ok())
    }
}

fn pick(first: Option<String>, fallback: &Option<String>) -> Option<String> {
    first.or_else(|| fallback.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
}

/// Uma entrada `@tipo{chave, ...}`. A chave tem de ter passado por `valid_key`.
fn entry(r: &BibRef) -> String {
    let fields = Fields { record: r.csl_json.as_deref().and_then(|j| serde_json::from_str(j).ok()).unwrap_or(Value::Null) };
    let item_type = fields.text("type").unwrap_or_else(|| r.item_type.clone());
    let container = pick(fields.text("container-title"), &r.container_title);
    let publisher = pick(fields.text("publisher"), &r.publisher);
    let arxiv = r.arxiv.as_deref().map(str::trim).filter(|s| !s.is_empty());

    let article = matches!(item_type.as_str(), "article-journal" | "article-magazine" | "article-newspaper" | "article");
    let (kind, container_field, publisher_field) = match item_type.as_str() {
        _ if article && container.is_some() => ("article", Some("journal"), None),
        "paper-conference" if container.is_some() => ("inproceedings", Some("booktitle"), Some("publisher")),
        "chapter" if container.is_some() => ("incollection", Some("booktitle"), Some("publisher")),
        "book" | "classic" | "collection" => ("book", None, Some("publisher")),
        "thesis" if publisher.is_some() => ("phdthesis", None, Some("school")),
        "report" if publisher.is_some() => ("techreport", None, Some("institution")),
        _ => ("misc", None, Some("publisher")),
    };

    let mut lines: Vec<(&str, String)> = Vec::new();
    let title = pick(fields.text("title"), &Some(r.title.clone()));
    if let Some(title) = title {
        lines.push(("title", format!("{{{}}}", title_value(&title))));
    }
    let csl_authors: Vec<String> = fields.record["author"].as_array().map(|a| a.iter().filter_map(csl_name).collect()).unwrap_or_default();
    let authors = if csl_authors.is_empty() {
        r.authors.iter().map(|a| a.trim()).filter(|a| !a.is_empty()).map(|a| format!("{{{}}}", escape(a))).collect()
    } else {
        csl_authors
    };
    if !authors.is_empty() {
        lines.push(("author", format!("{{{}}}", authors.join(" and "))));
    }
    if let (Some(field), Some(c)) = (container_field, &container) {
        lines.push((field, format!("{{{}}}", escape(c))));
    }
    for (field, key, fallback) in [("volume", "volume", &r.volume), ("number", "issue", &r.issue)] {
        if let Some(v) = pick(fields.text(key), fallback) {
            lines.push((field, format!("{{{}}}", escape(&v))));
        }
    }
    if let Some(p) = pick(fields.text("page"), &r.page) {
        lines.push(("pages", format!("{{{}}}", pages_value(&p))));
    }
    let year = fields.date_part(0).or(r.year.map(i64::from)).filter(|y| (1..=9999).contains(y));
    if let Some(y) = year {
        lines.push(("year", format!("{{{y}}}")));
        if let Some(m) = fields.date_part(1).filter(|m| (1..=12).contains(m)) {
            lines.push(("month", MONTHS[(m - 1) as usize].to_string()));
        }
    }
    if let (Some(field), Some(p)) = (publisher_field, &publisher) {
        lines.push((field, format!("{{{}}}", escape(p))));
    }
    if let Some(doi) = pick(fields.text("DOI"), &r.doi) {
        lines.push(("doi", format!("{{{}}}", escape_verbatim(&doi))));
    }
    for (field, key, fallback) in [("isbn", "ISBN", &r.isbn), ("issn", "ISSN", &r.issn)] {
        if let Some(v) = pick(fields.text(key), fallback) {
            lines.push((field, format!("{{{}}}", escape(&v))));
        }
    }
    if let (Some(id), "misc") = (arxiv, kind) {
        lines.push(("eprint", format!("{{{}}}", escape_verbatim(id))));
        lines.push(("archivePrefix", "{arXiv}".to_string()));
        lines.push(("url", format!("{{https://arxiv.org/abs/{}}}", escape_verbatim(id))));
    }

    let body: Vec<String> = lines.iter().map(|(field, value)| format!("  {field} = {value}")).collect();
    format!("@{kind}{{{},\n{}\n}}\n", r.key, body.join(",\n"))
}

/// DB-9: as entradas em ordem de chave, separadas por uma linha em branco.
pub fn entries(refs: &[BibRef]) -> BibOutput {
    let mut ordered: Vec<&BibRef> = refs.iter().collect();
    ordered.sort_by(|a, b| a.key.cmp(&b.key));
    let mut out = BibOutput::default();
    let mut texts = Vec::new();
    for r in ordered {
        if valid_key(&r.key) {
            texts.push(entry(r));
        } else {
            out.skipped.push(r.title.clone());
        }
    }
    out.text = texts.join("\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn article() -> BibRef {
        BibRef {
            key: "vaswani2017attention".into(),
            item_type: "paper-conference".into(),
            csl_json: Some(
                r#"{"type":"paper-conference","title":"Attention is All you Need","author":[{"family":"Vaswani","given":"Ashish"},{"family":"van der Berg","given":"Ana"},{"literal":"Google Brain"}],"container-title":"Advances in Neural Information Processing Systems","volume":"30","page":"5998-6008","issued":{"date-parts":[[2017,12]]},"publisher":"Curran","DOI":"10.5555/3295222.3295349"}"#
                    .into(),
            ),
            title: "ignorado".into(),
            ..Default::default()
        }
    }

    #[test]
    fn db9_conference_paper_golden() {
        let text = entries(&[article()]).text;
        assert_eq!(
            text,
            "@inproceedings{vaswani2017attention,
  title = {Attention is All you Need},
  author = {Vaswani, Ashish and {van der Berg}, Ana and {Google Brain}},
  booktitle = {Advances in Neural Information Processing Systems},
  volume = {30},
  pages = {5998--6008},
  year = {2017},
  month = dec,
  publisher = {Curran},
  doi = {10.5555/3295222.3295349}
}
"
        );
    }

    #[test]
    fn db9_types_and_fallback_to_misc() {
        let mut r = BibRef { key: "k".into(), title: "T".into(), ..Default::default() };
        let kind = |r: &BibRef| entries(std::slice::from_ref(r)).text.split('{').next().unwrap().to_string();
        r.item_type = "article-journal".into();
        assert_eq!(kind(&r), "@misc", "artigo sem periódico");
        r.container_title = Some("Nature".into());
        assert_eq!(kind(&r), "@article");
        r.item_type = "book".into();
        assert_eq!(kind(&r), "@book");
        r.item_type = "chapter".into();
        assert_eq!(kind(&r), "@incollection");
        r.item_type = "thesis".into();
        assert_eq!(kind(&r), "@misc", "tese sem escola");
        r.publisher = Some("USP".into());
        assert_eq!(kind(&r), "@phdthesis");
        assert!(entries(&[r.clone()]).text.contains("school = {USP}"));
        r.item_type = "report".into();
        assert!(entries(&[r.clone()]).text.contains("@techreport{k,") && entries(&[r.clone()]).text.contains("institution = {USP}"));
        r.item_type = "webpage".into();
        assert_eq!(kind(&r), "@misc");
    }

    #[test]
    fn db9_arxiv_preprint_and_edition_fallback() {
        let r = BibRef {
            key: "smith2024deep".into(),
            item_type: "article".into(),
            title: "Deep RL for DNA & 50% of BERT_x".into(),
            authors: vec!["John Smith".into()],
            year: Some(2024),
            arxiv: Some("2401.12345".into()),
            doi: Some("10.48550/arxiv.2401.12345".into()),
            ..Default::default()
        };
        let text = entries(&[r]).text;
        assert!(text.starts_with("@misc{smith2024deep,\n"), "{text}");
        assert!(text.contains("title = {Deep {RL} for {DNA} \\& 50\\% of {BERT\\_x}}"), "{text}");
        assert!(text.contains("author = {{John Smith}}"));
        assert!(text.contains("year = {2024}"));
        assert!(text.contains("eprint = {2401.12345}"));
        assert!(text.contains("archivePrefix = {arXiv}"));
        assert!(text.contains("url = {https://arxiv.org/abs/2401.12345}"));
        assert!(text.contains("doi = {10.48550/arxiv.2401.12345}"));
    }

    #[test]
    fn db9_order_by_key_and_invalid_keys_skipped() {
        let mk = |key: &str| BibRef { key: key.into(), title: key.into(), item_type: "book".into(), ..Default::default() };
        let out = entries(&[mk("b"), mk("a"), mk("x y"), mk("c},@misc{")]);
        assert_eq!(out.skipped, ["c},@misc{", "x y"]);
        let a = out.text.find("@book{a,").unwrap();
        let b = out.text.find("@book{b,").unwrap();
        assert!(a < b);
    }

    #[test]
    fn db10_escape_examples() {
        assert_eq!(
            escape("a\\b{c}~^\u{202E}\n"),
            "a\\textbackslash{}b\\textbraceleft{}c\\textbraceright{}\\textasciitilde{}\\textasciicircum{}  "
        );
        assert_eq!(escape("Ação é ü"), "Ação é ü");
        assert_eq!(escape_verbatim("10.1/a_b%c}{\\"), "10.1/a_b\\%c");
        // `\}` não fecha o campo: o BibTeX clássico contaria a chave.
        let text = entries(&[BibRef { key: "k".into(), title: "x\\}, note = {pwn".into(), ..Default::default() }]).text;
        assert!(!text.contains("note = {"), "{text}");
    }

    #[test]
    fn db9_year_out_of_range_dropped() {
        let r = BibRef { key: "k".into(), title: "T".into(), year: Some(0), ..Default::default() };
        assert!(!entries(&[r]).text.contains("year"));
    }

    /// Profundidade de chaves como o BibTeX clássico conta: toda chave, com ou sem `\` antes.
    fn depths(text: &str) -> Vec<i32> {
        let mut depth = 0;
        let mut out = Vec::new();
        for c in text.chars() {
            if c == '{' {
                depth += 1;
            } else if c == '}' {
                depth -= 1;
            }
            out.push(depth);
        }
        out
    }

    /// Valores densos em metacaracteres do BibTeX, além de qualquer texto.
    fn nasty() -> impl Strategy<Value = String> {
        prop_oneof!["[{}\\\\,@%\"=#~^&$_ aZ\n]{0,24}", any::<String>()]
    }

    proptest! {
        #[test]
        fn db10_no_field_value_breaks_the_entry(
            title in nasty(), author in nasty(), journal in nasty(), page in nasty(), doi in nasty(), publisher in nasty(),
        ) {
            let json = serde_json::json!({
                "type": "article-journal", "title": title, "author": [{"family": author, "given": author}, {"literal": author}],
                "container-title": journal, "page": page, "DOI": doi, "publisher": publisher, "volume": page, "issue": journal,
                "issued": {"date-parts": [[2020, 5]]},
            });
            let refs = vec![
                BibRef { key: "a1".into(), item_type: "article-journal".into(), csl_json: Some(json.to_string()), title: title.clone(), ..Default::default() },
                BibRef { key: "b2".into(), item_type: "book".into(), title: title.clone(), authors: vec![author.clone()], publisher: Some(publisher.clone()), isbn: Some(page.clone()), ..Default::default() },
                BibRef { key: "c3".into(), item_type: "article".into(), title: title.clone(), authors: vec![author.clone()], year: Some(2024), arxiv: Some(doi.clone()), doi: Some(doi.clone()), ..Default::default() },
            ];
            let text = entries(&refs).text;
            // Um `@` no começo de linha por entrada.
            prop_assert_eq!(text.lines().filter(|l| l.starts_with('@')).count(), 3);
            for chunk in text.split("\n\n") {
                let lines: Vec<&str> = chunk.trim_end().lines().collect();
                prop_assert!(lines.len() >= 2 && lines[lines.len() - 1] == "}", "{}", chunk);
                // Cada linha de campo é `  nome = valor`, começa e termina na profundidade 1 (dentro da entrada)
                // e o valor nunca volta à profundidade 1 antes do fim da linha: nenhum valor abre outro campo.
                for line in &lines[1..lines.len() - 1] {
                    let (name, value) = line.trim_start().split_once(" = ").unwrap_or(("", ""));
                    prop_assert!(line.starts_with("  ") && !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic()), "{}", line);
                    let value = value.strip_suffix(',').unwrap_or(value);
                    if value.starts_with('{') {
                        let d = depths(value);
                        prop_assert_eq!(*d.last().unwrap(), 0, "{}", line);
                        prop_assert!(d[..d.len() - 1].iter().all(|&x| x >= 1), "{}", line);
                    } else {
                        prop_assert!(value.bytes().all(|b| b.is_ascii_alphanumeric()), "{}", line);
                    }
                }
                let all = depths(chunk.trim_end());
                prop_assert_eq!(*all.last().unwrap(), 0);
            }
        }
    }
}
