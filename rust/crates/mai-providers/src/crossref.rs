//! Crossref, só por DOI. A rota de um DOI não aceita `select=`; o payload guarda só o que é usado.

use mai_core::domain::{Candidate, LocalMetadata};
use mai_core::ids::doi_of;
use mai_core::ports::{MetadataProvider, PortError};
use serde_json::{json, Value};

use crate::http::{get_json_with_retry, HttpRetryConfig};
use crate::scholarly::{article_categories, candidate, doi_url, kept_fields};

const USED_FIELDS: [&str; 14] = [
    "DOI", "title", "author", "issued", "publisher", "language", "type", "abstract", "ISBN", "container-title", "volume",
    "issue", "page", "ISSN",
];

#[derive(Debug, Clone)]
pub struct CrossrefProvider {
    pub base_url: String,
    pub retry_config: HttpRetryConfig,
}

impl MetadataProvider for CrossrefProvider {
    fn name(&self) -> &'static str {
        "crossref"
    }

    fn search(&self, local: &LocalMetadata) -> Result<Vec<Candidate>, PortError> {
        let Some(doi) = doi_of(&local.identifiers) else {
            return Ok(Vec::new());
        };
        let url = doi_url(&self.base_url, &doi)?;
        let Some(data) = get_json_with_retry(url, Vec::new(), self.retry_config.clone())? else {
            return Ok(Vec::new());
        };
        Ok(parse(&data["message"]).into_iter().collect())
    }
}

fn parse(work: &Value) -> Option<Candidate> {
    let mut found = candidate("crossref", work["title"][0].as_str()?, work["DOI"].as_str());
    found.authors = work["author"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|author| {
            let parts: Vec<&str> = [author["given"].as_str(), author["family"].as_str()].into_iter().flatten().collect();
            if parts.is_empty() {
                author["name"].as_str().map(str::to_string)
            } else {
                Some(parts.join(" "))
            }
        })
        .collect();
    found.year = work["issued"]["date-parts"][0][0].as_i64().and_then(|y| i32::try_from(y).ok());
    found.publisher = work["publisher"].as_str().map(str::to_string);
    found.language = work["language"].as_str().map(str::to_string);
    if let Some(isbn) = work["ISBN"].as_array().into_iter().flatten().find_map(|v| mai_core::isbn::isbn13(v.as_str()?)) {
        found.ids.insert("ISBN13".into(), isbn);
    }
    found.categories = article_categories(matches!(
        work["type"].as_str(),
        Some("journal-article" | "proceedings-article" | "posted-content")
    ));
    // Do autor, só os nomes (sem ORCID nem afiliação).
    let mut kept = work.clone();
    if let Some(authors) = kept["author"].as_array_mut() {
        *authors = authors
            .iter()
            .take(50)
            .map(|a| json!({"family": a["family"], "given": a["given"], "name": a["name"]}))
            .collect();
    }
    found.payload_json = kept_fields(&kept, &USED_FIELDS);
    Some(found)
}
