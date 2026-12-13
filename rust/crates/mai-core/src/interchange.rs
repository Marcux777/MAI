//! Intercâmbio restrito aos campos públicos do editor. Nunca encaminha o JSON bruto.
use crate::bibliography::{apply, date_text, is_role, names, Fields, FIELDS};
use serde_json::{json, Value};

pub const LIMIT: usize = 16 * 1024 * 1024;
pub const MAX_ITEMS: usize = 5000;

#[derive(Debug)]
pub struct Reference {
    pub fields: Fields,
    pub record: Value,
}
#[derive(Debug)]
pub struct Row {
    pub item: Result<Reference, &'static str>,
    pub warnings: Vec<String>,
}

fn label(key: &str) -> String {
    key.chars()
        .take(60)
        .map(|c| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '?'
            }
        })
        .collect()
}

fn clean_names(role: &str, v: &Value, warnings: &mut Vec<String>) -> Result<Value, &'static str> {
    let mut result = Vec::new();
    for person in v.as_array().ok_or("Lista de nomes inválida.")? {
        let obj = person.as_object().ok_or("Nome inválido.")?;
        let mut clean = json!({});
        for key in ["literal", "family", "given"] {
            if let Some(value) = obj.get(key) {
                let text = value.as_str().ok_or("Nome inválido.")?.trim();
                if text.chars().any(char::is_control) {
                    return Err("Nome inválido.");
                }
                if !text.is_empty() {
                    clean[key] = json!(text);
                }
            }
        }
        let len = clean.as_object().unwrap().len();
        if len == 0 || (clean.get("literal").is_some() && len > 1) {
            return Err("Nome ausente ou ambíguo.");
        }
        for key in obj.keys().filter(|k| clean.get(k.as_str()).is_none()) {
            warnings.push(format!(
                "{role}[{}].{} omitido por estar vazio ou fora dos campos de nome.",
                result.len() + 1,
                label(key)
            ));
        }
        result.push(clean);
    }
    Ok(Value::Array(result))
}

fn project(source: &Value, warnings: &mut Vec<String>) -> Result<Reference, &'static str> {
    let map = source.as_object().ok_or("Esperado objeto CSL.")?;
    if !map.contains_key("title") || !map.contains_key("type") {
        return Err("Informe título e tipo.");
    }
    let mut patch = Fields::new();
    let mut roles = Vec::new();
    for (raw, v) in map {
        let key = match raw.as_str() {
            "citation-key" => "citation_key",
            "id" => {
                warnings.push("ID do arquivo será renumerado.".into());
                continue;
            }
            k if k != "citation_key" && FIELDS.iter().any(|(f, _)| *f == k) => k,
            _ => {
                warnings.push(format!(
                    "{} omitido por não pertencer à ficha bibliográfica.",
                    label(raw)
                ));
                continue;
            }
        };
        let text = match key {
            k if is_role(k) => {
                let clean = clean_names(k, v, warnings)?;
                let text = names(&clean);
                if !text.is_empty() {
                    roles.push((k, clean));
                }
                text
            }
            "issued" | "accessed" => {
                let parts = v["date-parts"].as_array().ok_or("Data sem date-parts.")?;
                let first = parts
                    .first()
                    .and_then(Value::as_array)
                    .ok_or("Data inválida.")?;
                if !(1..=3).contains(&first.len()) || !first.iter().all(Value::is_u64) {
                    return Err("Data inválida.");
                }
                if parts.len() > 1 || v.as_object().unwrap().len() > 1 {
                    warnings.push(format!("{key}: somente a primeira data foi mantida."));
                }
                date_text(v)
            }
            "volume" | "issue" | "page" | "PMID" if v.is_u64() => v.to_string(),
            _ => v.as_str().ok_or("Campo de texto inválido.")?.to_owned(),
        };
        patch.insert(key.into(), text);
    }
    let mut fields: Fields = FIELDS
        .iter()
        .map(|(k, _)| (k.to_string(), String::new()))
        .collect();
    let mut record = json!({});
    apply(&mut fields, &mut record, &patch)?;
    for (k, n) in roles {
        record[k] = n;
    }
    if record.to_string().len() > crate::csl::MAX_CSL_BYTES {
        return Err("Registro acima de 64 KiB.");
    }
    if ["DOI", "ISBN", "PMID", "citation_key"]
        .iter()
        .all(|k| fields[*k].is_empty())
    {
        warnings.push("Sem identificador ou chave. Pode gerar duplicata.".into());
    }
    Ok(Reference { fields, record })
}

pub fn read_csl(bytes: &[u8]) -> Result<Vec<Row>, &'static str> {
    if bytes.len() > LIMIT {
        return Err("Arquivo acima de 16 MiB.");
    }
    let input: Vec<Value> =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
            .map_err(|_| "Informe uma lista CSL-JSON válida.")?;
    if input.len() > MAX_ITEMS {
        return Err("Máximo de 5 mil referências.");
    }
    Ok(input
        .iter()
        .map(|v| {
            let mut warnings = Vec::new();
            let item = project(v, &mut warnings);
            Row { item, warnings }
        })
        .collect())
}

pub fn csl_item(
    position: usize,
    fields: &Fields,
    source: &Value,
) -> Result<(Value, Vec<String>), &'static str> {
    let mut record = json!({});
    let mut normalized = fields.clone();
    apply(&mut normalized, &mut record, fields)?;
    let mut warnings = Vec::new();
    for (key, original) in source.as_object().ok_or("Registro CSL inválido.")? {
        if is_role(key) && names(original) == fields[key] && !fields[key].is_empty() {
            record[key] = clean_names(key, original, &mut warnings)?;
        } else if !FIELDS.iter().any(|(k, _)| *k == key)
            || (matches!(key.as_str(), "issued" | "accessed") && &record[key] != original)
        {
            let reason = if matches!(key.as_str(), "issued" | "accessed") {
                "apenas a data normalizada é exportada"
            } else {
                "campo fora da ficha bibliográfica"
            };
            warnings.push(format!("{} omitido porque {reason}.", label(key)));
        }
    }
    record["id"] = json!(position);
    for (key, output) in [("subtitle", "subtitle"), ("citation_key", "citation-key")] {
        if !fields[key].is_empty() {
            record[output] = json!(fields[key]);
        }
    }
    Ok((record, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_dates_and_shapes() {
        let empty = read_csl(b"[]").unwrap();
        assert!(empty.is_empty());
        assert!(read_csl(&vec![b' '; LIMIT + 1]).is_err());
        assert!(read_csl(
            serde_json::to_string(&vec![0; MAX_ITEMS + 1])
                .unwrap()
                .as_bytes()
        )
        .is_err());
        let rows=read_csl(br#"[
            {"type":"book","title":"A","issued":{"date-parts":[[2022,2,29]]}},
            {"type":"book","title":"B","editor":[{"literal":"A","family":"B"}]},
            {"type":"book","title":"C","issued":{"date-parts":[[2022],[2023]]},"citation-key":"teste","volume":12},
            {"type":"book","title":"D","issued":{"date-parts":[[2022,"June"]]}}
        ]"#).unwrap();
        assert!(rows[0].item.is_err() && rows[1].item.is_err() && rows[3].item.is_err());
        let third = rows[2].item.as_ref().unwrap();
        assert_eq!(third.fields["volume"], "12");
        assert_eq!(third.fields["issued"], "2022");
        assert_eq!(rows[2].warnings.len(), 1);
        let (_, warnings) = csl_item(
            1,
            &third.fields,
            &json!({"note":"privado","file":"privado"}),
        )
        .unwrap();
        assert!(warnings.iter().any(|w| w.starts_with("note ")));
        assert!(warnings.iter().any(|w| w.starts_with("file ")));
        assert!(!warnings.join(" ").contains("privado"));
    }
}

mod bib;
mod ris;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csl,
    Ris,
    BibTex,
    BibLaTex,
}

impl Format {
    pub fn parse(self, bytes: &[u8]) -> Result<Vec<Row>, &'static str> {
        if bytes.len() > LIMIT {
            return Err("Arquivo acima de 16 MiB.");
        }
        match self {
            Self::Csl => read_csl(bytes),
            Self::BibTex | Self::BibLaTex => {
                bib::parse(std::str::from_utf8(bytes).map_err(|_| "Use arquivo .bib em UTF-8.")?)
            }
            Self::Ris => {
                ris::parse(std::str::from_utf8(bytes).map_err(|_| "Use arquivo RIS em UTF-8.")?)
            }
        }
    }

    pub fn encode(
        self,
        index: usize,
        fields: &Fields,
        source: &Value,
        output: &mut Vec<u8>,
    ) -> Result<Vec<String>, &'static str> {
        let (value, mut warnings) = csl_item(index + 1, fields, source)?;
        match self {
            Self::Csl => {
                output.push(if index == 0 { b'[' } else { b',' });
                serde_json::to_writer(&mut *output, &value).map_err(|_| "Erro de serialização.")?;
            }
            Self::BibTex | Self::BibLaTex => output.extend_from_slice(
                bib::write(self == Self::BibLaTex, &value, fields, &mut warnings)?.as_bytes(),
            ),
            Self::Ris => output.extend_from_slice(ris::write(fields, &mut warnings).as_bytes()),
        }
        if output.len() >= LIMIT {
            return Err("Saída acima de 16 MiB.");
        }
        Ok(warnings)
    }
    pub fn finish(self, output: &mut Vec<u8>) {
        if self == Self::Csl {
            output.push(b']');
        }
    }
}

impl Reference {
    pub fn from_fields(input: &Fields) -> Result<Self, &'static str> {
        if !input.contains_key("title") || !input.contains_key("type") {
            return Err("Informe tipo e título.");
        }
        let mut fields = FIELDS
            .iter()
            .map(|(k, _)| (k.to_string(), String::new()))
            .collect();
        let mut record = json!({});
        apply(&mut fields, &mut record, input)?;
        Ok(Self { fields, record })
    }
}
