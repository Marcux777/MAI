//! Campos bibliográficos da edição. O registro de origem nunca é entregue ao agente.
use crate::{bibtex, csl, ids, isbn};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub type Fields = BTreeMap<String, String>;
pub const FIELDS: &[(&str, &str)] = &[
    ("type", "Tipo CSL"),
    ("title", "Título"),
    ("subtitle", "Subtítulo"),
    ("author", "Autores"),
    ("editor", "Editores"),
    ("translator", "Tradutores"),
    ("supervisor", "Orientadores"),
    ("abstract", "Resumo"),
    ("keyword", "Palavras-chave"),
    ("container-title", "Periódico ou publicação"),
    ("event-title", "Evento"),
    ("publisher", "Editora"),
    ("issued", "Publicação"),
    ("volume", "Volume"),
    ("issue", "Número"),
    ("page", "Páginas"),
    ("DOI", "DOI"),
    ("ISBN", "ISBN"),
    ("ISSN", "ISSN"),
    ("PMID", "PMID"),
    ("URL", "URL"),
    ("accessed", "Acesso"),
    ("citation_key", "Chave de citação"),
];

pub fn is_role(key: &str) -> bool {
    matches!(key, "author" | "editor" | "translator" | "supervisor")
}

pub fn names(value: &Value) -> String {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            if let Some(name) = v["literal"].as_str() {
                return Some(name.to_owned());
            }
            let family = v["family"].as_str().unwrap_or("");
            let given = v["given"].as_str().unwrap_or("");
            Some(match (family, given) {
                ("", _) => given.to_owned(),
                (_, "") => family.to_owned(),
                _ => format!("{family}, {given}"),
            })
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_names(text: &str) -> Result<Value, &'static str> {
    let mut names = Vec::new();
    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if line.chars().count() > 400 || names.len() >= 200 {
            return Err("Use até 200 nomes de até 400 caracteres por papel.");
        }
        names.push(match line.split_once(',') {
            Some((family, given)) if !family.trim().is_empty() && !given.trim().is_empty() => {
                json!({"family":family.trim(),"given":given.trim()})
            }
            _ => json!({"literal":line}),
        });
    }
    Ok(Value::Array(names))
}

fn date(text: &str, full: bool) -> Option<Value> {
    let parts = text
        .split('-')
        .enumerate()
        .map(|(i, s)| {
            (s.len() == if i == 0 { 4 } else { 2 } && s.bytes().all(|b| b.is_ascii_digit()))
                .then(|| s.parse::<u32>().ok())
                .flatten()
        })
        .collect::<Option<Vec<_>>>()?;
    if parts.len() > 3 || (full && parts.len() != 3) {
        return None;
    }
    let y = parts[0];
    let m = parts.get(1).copied().unwrap_or(1);
    let d = parts.get(2).copied().unwrap_or(1);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let last = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    (y > 0 && (1..=last).contains(&d)).then(|| json!({"date-parts":[parts]}))
}

pub fn date_text(value: &Value) -> String {
    value["date-parts"][0]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, v)| {
            v.as_u64().map(|n| {
                if i == 0 {
                    format!("{n:04}")
                } else {
                    format!("{n:02}")
                }
            })
        })
        .collect::<Vec<_>>()
        .join("-")
}

fn issn(text: &str) -> Option<String> {
    let code = text.replace('-', "").to_ascii_uppercase();
    if !code.is_ascii() || code.len() != 8 {
        return None;
    }
    let mut sum = 0;
    for (i, c) in code.chars().enumerate() {
        let n = if i == 7 && c == 'X' {
            10
        } else {
            c.to_digit(10)?
        };
        sum += (8 - i as u32) * n;
    }
    (sum % 11 == 0).then(|| format!("{}-{}", &code[..4], &code[4..]))
}

fn normalize(key: &str, text: &str) -> Result<String, &'static str> {
    let text = text.trim();
    let multi = is_role(key) || key == "abstract";
    if text
        .chars()
        .any(|c| c.is_control() && !(multi && c == '\n'))
        || text.len()
            > match key {
                "abstract" => 32768,
                "URL" => 2048,
                "title" => 1600,
                _ if multi => 16384,
                _ => 1024,
            }
    {
        return Err("Um campo é longo demais ou contém caracteres de controle.");
    }
    if text.is_empty() && !matches!(key, "title" | "type") {
        return Ok(String::new());
    }
    match key {
        "title" if text.is_empty() => Err("Informe o título."),
        "type" if !csl::CSL_TYPES.contains(&text) => Err("Tipo CSL inválido."),
        "citation_key" if !bibtex::valid_key(text) => {
            Err("Chave inválida. Use letras ASCII, números, dois-pontos, hífen ou sublinhado.")
        }
        "DOI" => ids::normalize_doi(text).ok_or("DOI inválido."),
        "ISBN" => isbn::isbn13(text)
            .filter(|v| {
                (v.starts_with("978") || v.starts_with("979"))
                    && text
                        .bytes()
                        .all(|c| c.is_ascii_digit() || b" -Xx".contains(&c))
            })
            .ok_or("ISBN inválido."),
        "ISSN" => issn(text).ok_or("ISSN inválido."),
        "PMID"
            if text.starts_with('0')
                || text.len() > 10
                || !text.bytes().all(|b| b.is_ascii_digit()) =>
        {
            Err("PMID inválido.")
        }
        "URL" => {
            let host = text
                .strip_prefix("https://")
                .or_else(|| text.strip_prefix("http://"))
                .and_then(|url| url.split(['/', '?', '#']).next())
                .unwrap_or("");
            if !crate::plugin::valid_host(&host.to_ascii_lowercase())
                || text.contains('\\')
                || text.chars().any(char::is_whitespace)
            {
                return Err(
                    "Use uma URL HTTP ou HTTPS com domínio público, sem credenciais nem porta.",
                );
            }
            Ok(text.into())
        }
        _ => Ok(text.into()),
    }
}

/// Aplica somente os campos recebidos. Não recria nomes estruturados que não foram editados.
pub fn apply(fields: &mut Fields, record: &mut Value, patch: &Fields) -> Result<(), &'static str> {
    let map = record.as_object_mut().ok_or("Registro CSL inválido.")?;
    if patch.is_empty() {
        return Err("Nenhuma alteração informada.");
    }
    for (key, value) in patch {
        if !FIELDS.iter().any(|(k, _)| k == key) {
            return Err("Campo bibliográfico desconhecido.");
        }
        let value = normalize(key, value)?;
        fields.insert(key.clone(), value.clone());
        if matches!(key.as_str(), "subtitle" | "citation_key") {
            continue;
        }
        if value.is_empty() {
            map.remove(key);
            continue;
        }
        let data = match key.as_str() {
            "issued" => date(&value, false)
                .ok_or("Use uma data de publicação válida (AAAA, AAAA-MM ou AAAA-MM-DD).")?,
            "accessed" => {
                date(&value, true).ok_or("Use uma data de acesso válida (AAAA-MM-DD).")?
            }
            k if is_role(k) => parse_names(&value)?,
            _ => json!(value),
        };
        map.insert(key.clone(), data);
    }
    if fields["title"].trim().is_empty() {
        return Err("Informe o título.");
    }
    for key in ["title", "type"] {
        map.insert(key.into(), json!(fields[key]));
    }
    if record.to_string().len() > csl::MAX_CSL_BYTES {
        return Err("Registro acima de 64 KiB.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates_identifiers_names_and_non_editable_fields() {
        assert!(date("1900-02-29", false).is_none());
        assert!(date("2024-02-29", true).is_some());
        assert!(date("2024-00", false).is_none());
        assert!(date("2024", true).is_none());
        assert_eq!(issn("0378-5955").as_deref(), Some("0378-5955"));
        assert!(issn("0378-5954").is_none());
        for (key, input) in [
            ("URL", "https://user@example.org"),
            ("PMID", "-1"),
            ("title", " "),
            ("type", "bad"),
            ("DOI", "abc"),
            ("ISBN", "X"),
            ("citation_key", "a b"),
        ] {
            assert!(normalize(key, input).is_err());
        }
        let mut fields = Fields::from([
            ("title".into(), "Olá".into()),
            ("type".into(), "article".into()),
        ]);
        let mut record = json!({"unknown":42});
        let authors = "Silva, José\nAssociação Nacional";
        apply(
            &mut fields,
            &mut record,
            &Fields::from([("author".into(), authors.into())]),
        )
        .unwrap();
        assert_eq!(names(&record["author"]), authors);
        assert_eq!(record["unknown"], 42);
    }
}
