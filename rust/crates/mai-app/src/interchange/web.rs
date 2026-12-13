//! Captura local. Nada no pacote é interpretado como caminho ou comando.
use super::*;
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PageNote {
    pub page: u32,
    pub body: String,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    #[serde(default)]
    notes: Vec<PageNote>,
    version: u8,
    #[serde(default)]
    group_export: bool,
    items: Vec<serde_json::Value>,
    #[serde(default)]
    text: String,
    pdf_bytes: usize,
}
pub(super) struct Extras {
    pub note: Option<String>,
    pub notes: Vec<PageNote>,
    pub pdf: Vec<u8>,
}
pub(super) fn parse(bytes: &[u8]) -> Result<(Vec<Row>, Extras), &'static str> {
    const BAD: &str = "Pacote .maiweb inválido ou acima dos limites.";
    let split = bytes
        .iter()
        .take(4 * 1024 * 1024 + 1)
        .position(|&v| v == b'\n')
        .ok_or(BAD)?;
    let header: Header = serde_json::from_slice(&bytes[..split]).map_err(|_| BAD)?;
    let pdf = &bytes[split + 1..];
    if (!header.group_export && (split > 1024 * 1024 || !header.notes.is_empty()))
        || (header.group_export && header.items.len() != 1)
        || header.notes.len() > 500
        || header.notes.iter().any(|n| {
            !(1..=5000).contains(&n.page)
                || n.body.trim().is_empty()
                || n.body.len() > 4096
                || n.body
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        })
        || header.version != 1
        || !(1..=50).contains(&header.items.len())
        || header.pdf_bytes != pdf.len()
        || pdf.len() > 12 * 1024 * 1024
        || (!pdf.is_empty() && !pdf.starts_with(b"%PDF-"))
        || header.text.len() > 60 * 1024
        || header
            .text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
        || (header.items.len() > 1 && (!header.text.is_empty() || !pdf.is_empty()))
    {
        return Err(BAD);
    }
    let mut rows = interchange::read_csl(&serde_json::to_vec(&header.items).map_err(|_| BAD)?)?;
    for row in &mut rows {
        if let Ok(item) = &row.item {
            let url = &item.fields["URL"];
            if header.group_export {
                row.warnings.push(
                    "Exportação de grupo. Confira a procedência e os campos privados.".into(),
                );
                if !url.is_empty() {
                    row.warnings.push(format!("URL da ficha · {url}"));
                }
                continue;
            }
            if !(url.starts_with("http://") || url.starts_with("https://"))
                || url.contains(['@', '?', '#'])
            {
                return Err("URL de captura inválida.");
            }
            row.warnings.push(format!("Origem declarada · {url}"));
        }
    }
    let source = if header.group_export {
        "Grupo · texto e notas externos"
    } else {
        "Captura de página · texto externo"
    };
    let note = (!header.text.trim().is_empty()).then(|| format!("{source}\n\n{}", header.text));
    if let Some(text) = &note {
        rows[0].warnings.push(format!(
            "Nota privada com texto da página ({} bytes).",
            text.len()
        ));
    }
    if !header.notes.is_empty() {
        rows[0].warnings.push(format!(
            "{} notas de grupo com indicação de página.",
            header.notes.len()
        ));
    }
    if !pdf.is_empty() {
        rows[0].warnings.push(format!(
            "Anexo PDF privado ({} bytes). Confira se pertence à obra.",
            pdf.len()
        ));
    }
    Ok((
        rows,
        Extras {
            note,
            notes: header.notes,
            pdf: pdf.to_vec(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn private_capture_has_immutable_content_and_rejects_bad_lengths() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = crate::AppDirs {
            home: home.clone(),
            config: home.join("config"),
            data: home.join("data"),
        };
        let lib = Library::create(&dirs, dirs.default_db()).unwrap();
        let pdf = include_bytes!("../../../../../tests/fixtures/pdf_parity/acentos.pdf");
        let article = json!({"type":"article-journal","title":"Exemplo","DOI":"10.1000/abc","URL":"https://example.org/p"});
        let mut header =
            json!({"version":1,"items":[article],"text":"Nota particular","pdf_bytes":pdf.len()});
        let encode = |v: &serde_json::Value| [format!("{v}\n").as_bytes(), pdf.as_slice()].concat();
        let bytes = encode(&header);
        let mut group = header.clone();
        group["items"][0].as_object_mut().unwrap().remove("URL");
        assert!(parse(&encode(&group)).is_err());
        group["group_export"] = json!(true);
        assert!(parse(&encode(&group))
            .unwrap()
            .1
            .note
            .unwrap()
            .starts_with("Grupo"));
        let mut minimal = header.clone();
        minimal.as_object_mut().unwrap().remove("text");
        assert!(parse(&encode(&minimal)).unwrap().1.note.is_none());
        assert!(parse(&bytes[..bytes.len() - 1]).is_err());
        header["items"] = json!([article, article]);
        assert!(parse(&encode(&header)).is_err());
        let input = home.join("teste.maiweb");
        group["notes"] = json!([{"page":7,"body":"Nota em grupo"}]);
        std::fs::write(&input, encode(&group)).unwrap();
        let batch = lib.preview_references(FileFormat::Web, &input).unwrap();
        std::fs::write(&input, b"alterado").unwrap();
        let report = lib.import_references(batch).unwrap();
        let id = report[0].result.unwrap();
        let notes = lib.private_notes(id).unwrap();
        assert_eq!(notes[1].page, Some(7));
        assert_eq!(notes[1].body, "Nota em grupo");
        assert!(lib.private_notes(id).unwrap()[0]
            .body
            .contains("Nota particular"));
        assert_eq!(
            lib.pool().read(mai_db::fulltext::sources).unwrap()[0].edition,
            id
        );
    }
}
