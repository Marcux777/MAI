//! OpenAlex, só por título (artigo sem identificador).

use mai_core::domain::{Candidate, LocalMetadata};
use mai_core::ports::{MetadataProvider, PortError};
use serde_json::{json, Value};

use crate::http::{get_json_with_retry, HttpRetryConfig};
use crate::scholarly::{article_categories, candidate};

const USED_FIELDS: [&str; 8] = [
    "id", "doi", "title", "authorships", "publication_year", "type", "biblio", "primary_location",
];

#[derive(Debug, Clone)]
pub struct OpenAlexProvider {
    pub base_url: String,
    pub retry_config: HttpRetryConfig,
}

impl MetadataProvider for OpenAlexProvider {
    fn name(&self) -> &'static str {
        "openalex"
    }

    fn search(&self, local: &LocalMetadata) -> Result<Vec<Candidate>, PortError> {
        // A busca do OpenAlex lê pontuação como operador: só vão as palavras do título.
        let words: Vec<&str> = local
            .title
            .as_deref()
            .unwrap_or_default()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let query = vec![
            ("search".to_string(), words.join(" ").to_lowercase()),
            ("per-page".to_string(), "5".to_string()),
            ("select".to_string(), USED_FIELDS.join(",")),
        ];
        let Some(data) = get_json_with_retry(self.base_url.clone(), query, self.retry_config.clone())? else {
            return Ok(Vec::new());
        };
        Ok(data["results"].as_array().into_iter().flatten().take(5).filter_map(parse).collect())
    }
}

fn parse(work: &Value) -> Option<Candidate> {
    let mut found = candidate("openalex", work["title"].as_str()?, work["doi"].as_str());
    found.authors = work["authorships"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["author"]["display_name"].as_str().map(str::to_string))
        .collect();
    found.year = work["publication_year"].as_i64().and_then(|y| i32::try_from(y).ok());
    // O idioma do OpenAlex é detectado pelo título e erra em livros (português lido como francês): não entra.
    found.categories = article_categories(matches!(work["type"].as_str(), Some("article" | "preprint")));
    // Os autores já estão no candidato; do local de publicação, só o nome do periódico.
    let mut kept = json!({"primary_location": {"source": {"display_name": work["primary_location"]["source"]["display_name"]}}});
    for field in USED_FIELDS.iter().filter(|f| !matches!(**f, "authorships" | "primary_location")) {
        if let Some(value) = work.get(*field) {
            kept[*field] = value.clone();
        }
    }
    found.payload_json = serde_json::to_string(&kept).ok();
    Some(found)
}
