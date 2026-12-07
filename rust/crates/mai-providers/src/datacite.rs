//! DataCite, por id do arXiv (DOI `10.48550/arXiv.<id>`) ou por DOI.

use mai_core::domain::{Candidate, LocalMetadata};
use mai_core::ids::{arxiv_of, doi_of, normalize_arxiv};
use mai_core::ports::{MetadataProvider, PortError};
use serde_json::{json, Value};

use crate::http::{get_json_with_retry, HttpRetryConfig};
use crate::scholarly::{article_categories, candidate, doi_url};

const ARXIV_DOI_PREFIX: &str = "10.48550/arxiv.";

#[derive(Debug, Clone)]
pub struct DataCiteProvider {
    pub base_url: String,
    pub retry_config: HttpRetryConfig,
}

impl MetadataProvider for DataCiteProvider {
    fn name(&self) -> &'static str {
        "datacite"
    }

    fn search(&self, local: &LocalMetadata) -> Result<Vec<Candidate>, PortError> {
        let doi = arxiv_of(&local.identifiers)
            .map(|id| format!("10.48550/arXiv.{id}"))
            .or_else(|| doi_of(&local.identifiers));
        let Some(doi) = doi else {
            return Ok(Vec::new());
        };
        let url = doi_url(&self.base_url, &doi)?;
        let Some(data) = get_json_with_retry(url, Vec::new(), self.retry_config.clone())? else {
            return Ok(Vec::new());
        };
        Ok(parse(&data["data"]["attributes"]).into_iter().collect())
    }
}

fn parse(attributes: &Value) -> Option<Candidate> {
    let mut found = candidate("datacite", attributes["titles"][0]["title"].as_str()?, attributes["doi"].as_str());
    if let Some(id) = found.ids.get("DOI").and_then(|doi| doi.strip_prefix(ARXIV_DOI_PREFIX)).and_then(normalize_arxiv) {
        found.ids.insert("ARXIV".into(), id);
    }
    found.authors = attributes["creators"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|creator| match (creator["givenName"].as_str(), creator["familyName"].as_str()) {
            (Some(given), Some(family)) => Some(format!("{given} {family}")),
            _ => creator["name"].as_str().map(str::to_string),
        })
        .collect();
    found.year = attributes["publicationYear"].as_i64().and_then(|y| i32::try_from(y).ok());
    found.publisher = attributes["publisher"]
        .as_str()
        .or_else(|| attributes["publisher"]["name"].as_str())
        .map(str::to_string);
    found.language = attributes["language"].as_str().map(str::to_string);
    found.categories = article_categories(matches!(
        attributes["types"]["resourceTypeGeneral"].as_str(),
        Some("Preprint" | "JournalArticle" | "ConferencePaper")
    ));
    let description = attributes["descriptions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|d| d["descriptionType"] == "Abstract")
        .and_then(|d| d["description"].as_str());
    // Para o registro CSL: só nomes dos autores (sem ORCID nem afiliação), tipo, periódico e ano.
    let creators: Vec<Value> = attributes["creators"]
        .as_array()
        .into_iter()
        .flatten()
        .take(50)
        .map(|c| json!({ "familyName": c["familyName"], "givenName": c["givenName"], "name": c["name"] }))
        .collect();
    found.payload_json = serde_json::to_string(&json!({
        "doi": attributes["doi"],
        "description": description,
        "citeproc": attributes["types"]["citeproc"],
        "container": attributes["container"],
        "creators": creators,
        "publicationYear": attributes["publicationYear"],
    }))
    .ok();
    Some(found)
}
