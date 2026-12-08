//! OpenAlex, só por título (artigo sem identificador). Primeiro plugin nativo (SPEC-PLG-1 §6).

use mai_core::domain::{Candidate, LocalMetadata};
use mai_core::plugin::{MetadataPolicy, PluginDescriptor, TitleUse, PLUGIN_API};
use mai_core::ports::{MetadataProvider, PortError};
use mai_core::version::Version;
use serde_json::{json, Value};

use crate::http::PluginHttp;
use crate::scholarly::{article_categories, candidate};

/// O comportamento da v0.5.1: nunca por identificador; por título só para PDF sem identificador; o
/// escolhido vai para a revisão, porque o OpenAlex chama livros de "article".
pub static DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "openalex",
    name: "OpenAlex",
    version: Version { major: 1, minor: 0, patch: 0 },
    api: PLUGIN_API,
    network_hosts: &["api.openalex.org"],
    default_enabled: true,
    metadata: Some(MetadataPolicy { identifiers: &[], by_title: TitleUse::PdfWithoutIdentifiers, auto_apply: false }),
};

const USED_FIELDS: [&str; 8] = [
    "id", "doi", "title", "authorships", "publication_year", "type", "biblio", "primary_location",
];

#[derive(Debug, Clone)]
pub struct OpenAlexProvider {
    base_url: String,
    http: PluginHttp,
}

impl OpenAlexProvider {
    pub(crate) fn new(base_url: String, http: PluginHttp) -> Self {
        Self { base_url, http }
    }
}

impl MetadataProvider for OpenAlexProvider {
    // O `name()` do provedor é o `id` do descritor (PLG-1), não o nome de exibição.
    #[allow(clippy::misnamed_getters)]
    fn name(&self) -> &'static str {
        DESCRIPTOR.id
    }

    fn policy(&self) -> Option<&MetadataPolicy> {
        DESCRIPTOR.metadata.as_ref()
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
        let Some(data) = self.http.get_json(&self.base_url, query)? else {
            return Ok(Vec::new());
        };
        Ok(data["results"].as_array().into_iter().flatten().take(5).filter_map(parse).collect())
    }
}

fn parse(work: &Value) -> Option<Candidate> {
    let mut found = candidate(DESCRIPTOR.id, work["title"].as_str()?, work["doi"].as_str());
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
