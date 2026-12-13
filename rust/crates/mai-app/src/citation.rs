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
        mai_extract::citation::render(styles, style, &data, ids.len()).map_err(AppError::BookInput)
    }
}
