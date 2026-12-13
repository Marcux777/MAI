//! Perfil RIS de referências. As etiquetas sem correspondência ficam no relatório.
use super::{Row, MAX_ITEMS};
use crate::bibliography::{apply, Fields};
use serde_json::json;

const TYPES: &[(&str, &str)] = &[
    ("JOUR", "article-journal"),
    ("BOOK", "book"),
    ("CHAP", "chapter"),
    ("CONF", "paper-conference"),
    ("THES", "thesis"),
    ("RPRT", "report"),
    ("ELEC", "webpage"),
    ("DATA", "dataset"),
    ("NEWS", "article-newspaper"),
    ("MGZN", "article-magazine"),
    ("PAT", "patent"),
    ("COMP", "software"),
    ("GEN", "document"),
    ("EJOUR", "article-journal"),
    ("EBOOK", "book"),
    ("CPAPER", "paper-conference"),
    ("ECHAP", "chapter"),
];
const TAGS: &[(&str, &str)] = &[
    ("TI", "title"),
    ("AU", "author"),
    ("ED", "editor"),
    ("T2", "container-title"),
    ("PY", "issued"),
    ("VL", "volume"),
    ("IS", "issue"),
    ("SP", "page"),
    ("AB", "abstract"),
    ("KW", "keyword"),
    ("PB", "publisher"),
    ("DO", "DOI"),
    ("UR", "URL"),
    ("ID", "citation_key"),
    ("SN", "ISBN"),
    ("SN", "ISSN"),
    ("T1", "title"),
    ("JO", "container-title"),
    ("JF", "container-title"),
    ("A1", "author"),
    ("Y1", "issued"),
    ("DA", "issued"),
    ("N2", "abstract"),
];

fn date(value: &str) -> Option<String> {
    let mut parts = value.trim_end_matches('/').split(['/', '-']);
    let mut output = parts.next()?.to_string();
    for part in parts {
        if part.is_empty() {
            break;
        }
        output.push_str(&format!("-{:02}", part.parse::<u32>().ok()?));
    }
    Some(output)
}

fn reference(
    tags: Vec<(String, String)>,
    warnings: &mut Vec<String>,
) -> Result<super::Reference, &'static str> {
    let mut fields = Fields::new();
    let mut end = None;
    for (tag, text) in tags {
        let value = text.trim();
        if value.is_empty() {
            continue;
        }
        if tag == "TY" {
            let kind = TYPES
                .iter()
                .find(|(t, _)| *t == value)
                .ok_or("Tipo RIS não reconhecido.")?
                .1;
            fields.insert("type".into(), kind.into());
            continue;
        }
        if tag == "EP" {
            end = Some(value.to_owned());
            continue;
        }
        let key = if tag == "SN" && value.replace([' ', '-'], "").len() == 8 {
            "ISSN"
        } else if let Some((_, key)) = TAGS.iter().find(|(t, _)| *t == tag) {
            *key
        } else {
            warnings.push(format!(
                "{tag} omitido por não ter correspondência na ficha."
            ));
            continue;
        };
        let value = match key {
            "issued" => date(value).ok_or("Data RIS inválida.")?,
            "citation_key" if !crate::bibtex::valid_key(value) => {
                warnings.push("ID incompatível com chave de citação.".into());
                continue;
            }
            _ => value.to_owned(),
        };
        if let Some(old) = fields.get_mut(key) {
            match key {
                "author" | "editor" => {
                    old.push('\n');
                    old.push_str(&value);
                }
                "keyword" => {
                    old.push_str("; ");
                    old.push_str(&value);
                }
                "issued" if value.starts_with(old.as_str()) => *old = value,
                _ if *old != value => {
                    warnings.push(format!("{tag} repetido. Mantido o primeiro valor."))
                }
                _ => (),
            }
        } else {
            fields.insert(key.into(), value);
        }
    }
    if let Some(end) = end {
        match fields.get_mut("page") {
            Some(start) if *start != end => {
                start.push('-');
                start.push_str(&end);
            }
            None => {
                fields.insert("page".into(), end);
            }
            _ => (),
        }
    }
    if !fields.contains_key("type") || !fields.contains_key("title") {
        return Err("Informe tipo e título.");
    }
    let mut record = json!({});
    let mut normalized = Fields::new();
    apply(&mut normalized, &mut record, &fields)?;
    if let Some(key) = fields.get("citation_key") {
        record["citation-key"] = json!(key);
    }
    super::project(&record, warnings)
}

pub(super) fn parse(input: &str) -> Result<Vec<Row>, &'static str> {
    let mut rows = vec![];
    let mut tags: Vec<(String, String)> = vec![];
    for line in input
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|l| !l.trim().is_empty())
    {
        let tag = line.get(..2).filter(|s| {
            s.bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        });
        let value = line
            .get(2..)
            .and_then(|s| s.strip_prefix("  -").or_else(|| s.strip_prefix(" -")));
        let (Some(tag), Some(value)) = (tag, value) else {
            let (key, old) = tags.last_mut().ok_or("Linha fora de registro RIS.")?;
            old.push(if key == "AB" || key == "N2" {
                '\n'
            } else {
                ' '
            });
            old.push_str(line.trim());
            continue;
        };
        match tag {
            "TY" if !tags.is_empty() => return Err("Registro RIS sem ER."),
            "ER" if !tags.is_empty() && value.trim().is_empty() => {
                if rows.len() == MAX_ITEMS {
                    return Err("Máximo de 5 mil referências.");
                }
                let mut warnings = vec![];
                let item = reference(std::mem::take(&mut tags), &mut warnings);
                rows.push(Row { item, warnings });
            }
            "ER" => return Err("Fim de registro RIS inválido."),
            _ if tags.is_empty() && tag != "TY" => return Err("Registro RIS sem TY."),
            _ => tags.push((tag.to_owned(), value.trim().to_owned())),
        }
    }
    if !tags.is_empty() {
        return Err("Registro RIS sem ER.");
    }
    Ok(rows)
}

pub(super) fn write(f: &Fields, warnings: &mut Vec<String>) -> String {
    let ty = TYPES
        .iter()
        .find(|(_, k)| *k == f["type"])
        .map(|p| p.0)
        .unwrap_or_else(|| {
            warnings.push("Tipo exportado como GEN sem equivalente exato.".into());
            "GEN"
        });
    let mut out = format!("TY  - {ty}\r\n");
    let mut emit = |tag: &str, value: &str| {
        out.push_str(&format!("{tag}  - {value}\r\n"));
    };
    for (key, value) in f {
        if key == "type" || value.is_empty() {
            continue;
        }
        let Some((tag, _)) = TAGS.iter().find(|(_, k)| *k == key) else {
            warnings.push(format!(
                "{key} omitido por não ter etiqueta RIS neste perfil."
            ));
            continue;
        };
        match key.as_str() {
            "author" | "editor" => {
                for name in value.lines() {
                    emit(tag, name);
                }
            }
            "issued" => emit(tag, &value.replace('-', "/")),
            "page" if value.contains(['-', '–']) => {
                let (a, b) = value.split_once(['-', '–']).unwrap();
                emit("SP", a);
                emit("EP", b);
            }
            "abstract" => {
                if value.contains('\n') {
                    warnings.push("Quebras de linha do resumo convertidas em espaços.".into());
                }
                emit(tag, &value.replace('\n', " "));
            }
            _ => emit(tag, value),
        }
    }
    out.push_str("ER  - \r\n\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_and_export() {
        let input="TY  - JOUR\r\nT1  - Ciência\r\nAU  - Silva, André\nAU  - Santos, Ana\nSP  - 23\nEP  - 32\nPY  - 2024/2/29/\nDO  - 10.1000/x\nKW  - Saúde\nKW  - Vida\nSN  - 0378-5955\nL1  - /secreto\nAB  - Texto\n  TY  - JOUR\nER  - \n";
        let rows = parse(input).unwrap();
        let f = &rows[0].item.as_ref().unwrap().fields;
        assert_eq!(f["page"], "23-32");
        assert_eq!(f["issued"], "2024-02-29");
        assert_eq!(f["author"], "Silva, André\nSantos, Ana");
        assert_eq!(f["keyword"], "Saúde; Vida");
        assert_eq!(rows[0].warnings.len(), 1);
        let out = write(f, &mut vec![]);
        assert!(!out.contains("secreto"));
        let again = parse(&out).unwrap();
        assert_eq!(again.len(), 1);
        let other = &again[0].item.as_ref().unwrap().fields;
        assert_eq!(other["abstract"], "Texto TY  - JOUR");
        for (k, v) in f {
            if k != "abstract" {
                assert_eq!(&other[k], v);
            }
        }
        assert!(parse("TY  - BOOK\nTI  - Incompleto").is_err());
        assert!(parse("TI  - Fora\nER  - ").is_err());
    }
}

#[test]
fn supported_types_and_fallback() {
    for &(code, kind) in TYPES {
        let rows = parse(&format!("TY  - {code}\nTI  - Exemplo\nER  - \n")).unwrap();
        let fields = &rows[0].item.as_ref().unwrap().fields;
        assert_eq!(fields["type"], kind);
        let again = parse(&write(fields, &mut vec![])).unwrap();
        assert_eq!(again[0].item.as_ref().unwrap().fields["type"], kind);
    }
    let rows = parse("TY  - OTHER\nTI  - A\nER  - \nTY  - BOOK\nTI  - B\nER  - \n").unwrap();
    assert!(rows[0].item.is_err());
    let mut f = rows[1].item.as_ref().unwrap().fields.clone();
    f.insert("type".into(), "speech".into());
    let mut warnings = vec![];
    assert!(write(&f, &mut warnings).starts_with("TY  - GEN"));
    assert!(warnings.iter().any(|s| s.contains("GEN")));
}
