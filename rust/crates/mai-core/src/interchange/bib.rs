//! Leitor de dados bibliográficos UTF-8. Sem expansão de macros ou comandos TeX.
use super::{Reference, Row, MAX_ITEMS};
use crate::{
    bibliography::{apply, Fields},
    bibtex,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const TYPES: &[(&str, &str)] = &[
    ("article", "article-journal"),
    ("book", "book"),
    ("incollection", "chapter"),
    ("inproceedings", "paper-conference"),
    ("phdthesis", "thesis"),
    ("techreport", "report"),
    ("misc", "document"),
    ("online", "webpage"),
    ("dataset", "dataset"),
    ("software", "software"),
    ("inbook", "chapter"),
    ("conference", "paper-conference"),
    ("mastersthesis", "thesis"),
    ("thesis", "thesis"),
    ("report", "report"),
    ("proceedings", "collection"),
    ("unpublished", "manuscript"),
];
const KEYS: &[(&str, &str)] = &[
    ("title", "title"),
    ("subtitle", "subtitle"),
    ("author", "author"),
    ("editor", "editor"),
    ("translator", "translator"),
    ("journal", "container-title"),
    ("journaltitle", "container-title"),
    ("booktitle", "container-title"),
    ("eventtitle", "event-title"),
    ("date", "issued"),
    ("year", "issued"),
    ("urldate", "accessed"),
    ("volume", "volume"),
    ("number", "issue"),
    ("pages", "page"),
    ("publisher", "publisher"),
    ("school", "publisher"),
    ("institution", "publisher"),
    ("doi", "DOI"),
    ("url", "URL"),
    ("isbn", "ISBN"),
    ("issn", "ISSN"),
    ("keywords", "keyword"),
    ("abstract", "abstract"),
    ("pmid", "PMID"),
];
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
type Error = &'static str;
struct Parser<'a>(&'a str);
impl<'a> Parser<'a> {
    fn skip(&mut self) {
        loop {
            self.0 = self.0.trim_start();
            if !self.0.starts_with('%') {
                break;
            }
            self.0 = self.0.split_once('\n').map(|p| p.1).unwrap_or("");
        }
    }
    fn eat(&mut self, c: char) -> bool {
        self.skip();
        if let Some(rest) = self.0.strip_prefix(c) {
            self.0 = rest;
            true
        } else {
            false
        }
    }
    fn token(&mut self) -> Result<&'a str, Error> {
        self.skip();
        let n = self
            .0
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || b"_:-./+".contains(c))
            .count();
        if n == 0 {
            return Err("Esperado nome, chave ou número BibTeX.");
        }
        let (word, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(word)
    }
    fn value(&mut self) -> Result<&'a str, Error> {
        let delimiter = if self.eat('{') {
            '}'
        } else if self.eat('"') {
            '"'
        } else {
            let word = self.token()?;
            return if word.bytes().all(|b| b.is_ascii_digit())
                || MONTHS.contains(&word.to_ascii_lowercase().as_str())
            {
                Ok(word)
            } else {
                Err("Macro BibTeX não suportada. Exporte os valores completos.")
            };
        };
        let mut depth = 0usize;
        let mut escaped = false;
        for (i, c) in self.0.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if c == delimiter && depth == 0 {
                let value = &self.0[..i];
                self.0 = &self.0[i + 1..];
                return Ok(value);
            }
            match c {
                '\\' => escaped = true,
                '{' => depth += 1,
                '}' => depth = depth.checked_sub(1).ok_or("Chaves desbalanceadas.")?,
                _ => (),
            }
        }
        Err("Valor BibTeX sem fechamento.")
    }
}

fn decode(s: &str, warnings: &mut Vec<String>, key: &str) -> String {
    let mut text = String::new();
    let mut rest = s;
    let mut unknown = false;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        if c == '\\' {
            let mut matched = false;
            for (cmd, decoded) in [
                ("textbackslash{}", '\\'),
                ("textbraceleft{}", '{'),
                ("textbraceright{}", '}'),
                ("textasciitilde{}", '~'),
                ("textasciicircum{}", '^'),
            ] {
                if let Some(tail) = rest.strip_prefix(cmd) {
                    rest = tail;
                    text.push(decoded);
                    matched = true;
                    break;
                }
            }
            if matched {
                continue;
            }
            if let Some(next) = rest.chars().next().filter(|c| "&%$#_{}".contains(*c)) {
                text.push(next);
                rest = &rest[1..];
                continue;
            }
            unknown = true;
            text.push(c);
        } else if !matches!(c, '{' | '}') {
            text.push(if c.is_whitespace() { ' ' } else { c });
        }
    }
    if unknown {
        warnings.push(format!(
            "{key} contém comandos TeX preservados como texto sem formatação."
        ));
    }
    text.trim().to_owned()
}

fn people(s: &str, warnings: &mut Vec<String>, key: &str) -> Value {
    let mut list = vec![];
    let mut depth = 0usize;
    let mut start = 0;
    let mut escaped = false;
    let mut emit = |part: &str| {
        let text = decode(part, warnings, key);
        let name =
            if part.trim().starts_with('{') && part.trim().ends_with('}') && !part.contains("},") {
                json!({"literal":text})
            } else if text.matches(',').count() > 1 {
                warnings.push(format!(
                    "{key} com sufixo ou vírgulas adicionais mantido como nome literal."
                ));
                json!({"literal":text})
            } else if let Some((family, given)) = text.split_once(',') {
                json!({"family":family.trim(),"given":given.trim()})
            } else {
                json!({"literal":text})
            };
        list.push(name);
    };
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ if depth == 0
                && i >= start
                && s[i..]
                    .get(..5)
                    .is_some_and(|v| v.eq_ignore_ascii_case(" and ")) =>
            {
                emit(&s[start..i]);
                start = i + 5;
            }
            _ => (),
        }
    }
    emit(&s[start..]);
    Value::Array(list)
}

fn reference(
    kind: &str,
    id: &str,
    pairs: BTreeMap<String, &str>,
    warnings: &mut Vec<String>,
) -> Result<Reference, Error> {
    let ty = TYPES
        .iter()
        .find(|(k, _)| *k == kind)
        .ok_or("Tipo BibTeX não reconhecido.")?
        .1;
    if kind != ty {
        warnings.push(format!("Tipo {kind} convertido para {ty}."));
    }
    let mut fields = Fields::from([
        ("type".into(), ty.into()),
        ("citation_key".into(), id.to_owned()),
    ]);
    let mut roles = vec![];
    for (tag, &raw) in &pairs {
        if tag == "month" {
            continue;
        }
        let Some((_, key)) = KEYS.iter().find(|(k, _)| *k == tag) else {
            warnings.push(format!(
                "{} sem correspondência na ficha.",
                super::label(tag)
            ));
            continue;
        };
        if fields.contains_key(*key) {
            warnings.push(format!("{tag} omitido por campo repetido."));
            continue;
        }
        let text = if crate::bibliography::is_role(key) {
            let names = people(raw, warnings, tag);
            let text = crate::bibliography::names(&names);
            roles.push((*key, names));
            text
        } else {
            let mut text = decode(raw, warnings, tag);
            if *key == "page" {
                text = text.replace("--", "-");
            }
            if tag == "year" {
                if let Some(m) = pairs.get("month") {
                    if let Some(n) = MONTHS
                        .iter()
                        .position(|v| v.eq_ignore_ascii_case(m))
                        .map(|i| i + 1)
                        .or_else(|| m.parse().ok())
                    {
                        text.push_str(&format!("-{n:02}"));
                    } else {
                        warnings.push("Mês não reconhecido.".into());
                    }
                }
            }
            text
        };
        fields.insert(key.to_string(), text);
    }
    if !fields.contains_key("title") {
        return Err("Título ausente.");
    }
    let mut record = json!({});
    apply(&mut Fields::new(), &mut record, &fields)?;
    for (key, value) in roles {
        record[key] = value;
    }
    record["citation-key"] = json!(id);
    if let Some(sub) = fields.get("subtitle") {
        record["subtitle"] = json!(sub);
    }
    super::project(&record, warnings)
}

pub(super) fn parse(input: &str) -> Result<Vec<Row>, Error> {
    let mut p = Parser(input.trim_start_matches('\u{feff}'));
    let mut rows = vec![];
    while p.eat('@') {
        if rows.len() >= MAX_ITEMS {
            return Err("Máximo de 5 mil referências.");
        }
        let kind = p.token()?.to_ascii_lowercase();
        let close = if p.eat('{') {
            '}'
        } else if p.eat('(') {
            ')'
        } else {
            return Err("Esperada abertura do registro BibTeX.");
        };
        let id = p.token()?;
        let mut pairs = BTreeMap::new();
        while p.eat(',') {
            if p.0.trim_start().starts_with(close) {
                break;
            }
            let key = p.token()?.to_ascii_lowercase();
            if !p.eat('=') {
                return Err("Campo BibTeX sem sinal de igualdade.");
            }
            if pairs.insert(key, p.value()?).is_some() {
                return Err("Campo BibTeX repetido.");
            }
        }
        if !p.eat(close) {
            return Err("Fechamento ausente ou expressão BibTeX não suportada.");
        }
        let mut warnings = vec![];
        let item = reference(&kind, id, pairs, &mut warnings);
        rows.push(Row { item, warnings });
    }
    if !p.0.is_empty() {
        return Err("Texto fora de registro BibTeX.");
    }
    Ok(rows)
}

pub(super) fn write(
    latex: bool,
    record: &Value,
    f: &Fields,
    warnings: &mut Vec<String>,
) -> Result<String, Error> {
    let id = &f["citation_key"];
    if !bibtex::valid_key(id) {
        return Err("Chave de citação inválida.");
    }
    let kind = match (latex, f["type"].as_str()) {
        (true, "thesis") => "thesis",
        (true, "report") => "report",
        (_, ty) => TYPES
            .iter()
            .find(|(k, v)| *v == ty && (latex || !matches!(*k, "online" | "dataset" | "software")))
            .map(|p| p.0)
            .unwrap_or_else(|| {
                warnings.push("Tipo sem equivalente exato exportado como misc.".into());
                "misc"
            }),
    };
    if kind != f["type"] {
        warnings.push(format!("Tipo {} convertido para {kind}.", f["type"]));
    }
    let mut out = format!("@{kind}{{{id},\n");
    for (key, text) in f {
        if text.is_empty() || matches!(key.as_str(), "citation_key" | "type") {
            continue;
        }
        let Some((tag, _)) = KEYS.iter().find(|(_, k)| *k == key) else {
            warnings.push(format!("{key} omitido por falta de correspondência."));
            continue;
        };
        let name = match (key.as_str(), kind) {
            ("issued", _) if !latex => "year",
            ("container-title", "incollection" | "inproceedings") => "booktitle",
            ("container-title", _) if latex => "journaltitle",
            ("publisher", "phdthesis") => "school",
            ("publisher", "techreport" | "report" | "thesis") => "institution",
            _ => *tag,
        };
        let value = match key.as_str() {
            "title" => bibtex::title_value(text),
            "issued" if !latex => {
                if let Some(month) = text.get(5..7) {
                    let m = month.parse::<usize>().map_err(|_| "Mês inválido.")?;
                    out.push_str(&format!("  month = {},\n", MONTHS[m - 1]));
                }
                if text.len() > 7 {
                    warnings.push("Dia de publicação omitido em BibTeX.".into());
                }
                text[..4].into()
            }
            "DOI" | "URL" => bibtex::escape_verbatim(text),
            "page" => bibtex::pages_value(text),
            k if crate::bibliography::is_role(k) => record[k]
                .as_array()
                .ok_or("Nomes inválidos.")?
                .iter()
                .filter_map(bibtex::csl_name)
                .collect::<Vec<_>>()
                .join(" and "),
            _ => bibtex::escape(text),
        };
        out.push_str(&format!("  {name} = {{{value}}},\n"));
    }
    out.push_str("}\n\n");
    Ok(out)
}

#[test]
fn bib_round_trip() {
    let s = r#"@article{lima2024,
        title = "Ciência e {IA} \& {MAI}", author = {Lima, José and {Research and Science}},
        journal={Revista},year=2024,month=feb,number=2,pages={1--8},doi={10.1000/abc},file={/privado},
    }"#;
    let rows = parse(s).unwrap();
    let item = rows[0].item.as_ref().unwrap();
    assert_eq!(item.fields["issued"], "2024-02");
    assert_eq!(item.fields["author"], "Lima, José\nResearch and Science");
    assert_eq!(item.fields["title"], "Ciência e IA & MAI");
    assert!(rows[0]
        .warnings
        .iter()
        .any(|w| w.contains("article-journal")));
    assert!(rows[0].warnings.iter().any(|w| w.contains("file")));
    let suffix = parse("@book{a,title={A},author={Lima, Jr., José}}").unwrap();
    assert_eq!(
        suffix[0].item.as_ref().unwrap().record["author"][0]["literal"],
        "Lima, Jr., José"
    );
    for latex in [true, false] {
        let out = write(latex, &item.record, &item.fields, &mut vec![]).unwrap();
        assert!(!out.contains("privado"));
        assert_eq!(out.contains("journaltitle"), latex);
        let re = parse(&out).unwrap();
        assert_eq!(re[0].item.as_ref().unwrap().fields, item.fields);
    }
    for bad in [
        "@book{x,title={test}",
        "@book{x,title=macro}",
        "@book{x,title={a} # {b}}",
    ] {
        assert!(parse(bad).is_err());
    }
}
