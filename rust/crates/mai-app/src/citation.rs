use crate::{AppError, Library};
pub use mai_extract::citation::STYLES;
use std::{collections::HashSet, path::Path};
impl Library {
    pub fn cite(
        &self,
        ids: &[i64],
        style: usize,
        styles: &Path,
    ) -> Result<(String, String), AppError> {
        if !(1..=50).contains(&ids.len()) || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
            return Err(AppError::BookInput(
                "Selecione de 1 a 50 edições distintas.",
            ));
        }
        let data = self.csl_data(ids)?;
        mai_extract::citation::render(styles, style, &data, ids.len()).map_err(AppError::BookInput)
    }
    fn csl_data(&self, ids: &[i64]) -> Result<Vec<u8>, AppError> {
        let mut data = vec![b'['];
        {
            let _gate = self.visibility.read().map_err(|_| AppError::Storage)?;
            for (i, &id) in ids.iter().enumerate() {
                if !self.active(id)? {
                    return Err(AppError::NotFound);
                }
                let state = self.pool().read(|c| mai_db::bibliography::read(c, id))?;
                let (mut record, _) =
                    mai_core::interchange::csl_item(i + 1, &state.fields, &state.record)
                        .map_err(AppError::Export)?;
                record["id"] = serde_json::json!(format!("mai{}", i + 1));
                if record["URL"]
                    .as_str()
                    .is_some_and(|url| url.contains(['?', '#', '@']))
                {
                    if let Some(obj) = record.as_object_mut() {
                        obj.remove("URL");
                    }
                }
                for key in ["abstract", "keyword", "citation-key"] {
                    if let Some(obj) = record.as_object_mut() {
                        obj.remove(key);
                    }
                }
                if i > 0 {
                    data.push(b',')
                }
                serde_json::to_writer(&mut data, &record).map_err(|_| AppError::Storage)?;
                if data.len() >= 1024 * 1024 {
                    return Err(AppError::BookInput("Referências acima de 1 MiB."));
                }
            }
        }
        data.push(b']');
        Ok(data)
    }
}

impl Library {
    pub fn editor_citations(
        &self,
        request: &str,
        style: usize,
        styles: &Path,
    ) -> Result<String, AppError> {
        let bad = AppError::BookInput("Confira as chaves e a quantidade de referências.");
        let lines: Vec<_> = request.lines().collect();
        if request.len() > 65536 || !(1..=200).contains(&lines.len()) {
            return Err(bad);
        }
        let mut keys = Vec::new();
        let mut groups = Vec::new();
        for &line in &lines {
            let mut group = Vec::new();
            for key in line.split(',') {
                if !mai_core::bibtex::valid_key(key) || key == "bib" {
                    return Err(bad);
                }
                let pos = keys.iter().position(|k| *k == key).unwrap_or_else(|| {
                    keys.push(key);
                    keys.len() - 1
                });
                if keys.len() > 50 || group.contains(&(pos + 1)) {
                    return Err(bad);
                }
                group.push(pos + 1);
            }
            groups.push(group);
        }
        let ids = self.pool().read(|c| {
            keys.iter()
                .map(|k| mai_db::bibliography::by_key(c, k))
                .collect::<Result<Vec<_>, _>>()
        })?;
        let data = self.csl_data(&ids)?;
        let (cite, bib) =
            mai_extract::citation::render_groups(styles, style, &data, ids.len(), &groups)
                .map_err(AppError::BookInput)?;
        if [&cite, &bib].iter().any(|s| {
            s.contains(['|', '¶'])
                || s.contains("[[")
                || s.contains("]]")
                || s.chars().any(|c| c.is_control() && c != '\n')
        }) {
            return Err(AppError::BookInput(
                "A saída contém delimitadores reservados pelo editor.",
            ));
        }
        let mut response = String::from("MAI1\n");
        for (group, value) in lines.iter().zip(cite.lines()) {
            response.push_str(&format!("{group}|{value}\n"));
        }
        response.push_str("bib|");
        response.push_str(&bib.replace("\n\n", "¶").replace('\n', " "));
        if response.len() > 256 * 1024 {
            return Err(AppError::BookInput("Resposta acima de 256 KiB."));
        }
        Ok(response)
    }
}
