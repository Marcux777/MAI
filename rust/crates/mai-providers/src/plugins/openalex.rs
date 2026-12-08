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

/// Maior URL de PDF aceita (SPEC-DB DB-4).
pub const MAX_PDF_URL: usize = 2048;

/// SPEC-DB DB-4: onde o OpenAlex diz que há PDF aberto de um DOI. Só para a importação por identificador,
/// por ação da pessoa; a busca de metadados continua sem identificadores (`identifiers = []`).
#[derive(Debug, Clone)]
pub struct OaPdfLocator {
    base_url: String,
    http: PluginHttp,
}

impl OaPdfLocator {
    pub(crate) fn new(base_url: String, http: PluginHttp) -> Self {
        Self { base_url, http }
    }

    /// O primeiro `pdf_url` aberto (`best_oa_location`, depois `locations`). `None` sem PDF aberto ou se o
    /// trabalho devolvido não for o do DOI pedido. O DOI vai no caminho, codificado: `,` e `|` não viram filtro.
    pub fn pdf_url(&self, doi: &str) -> Result<Option<String>, PortError> {
        // Só um DOI válido (sem `.`/`..` nem `?#%\\`) vira caminho, qualquer que seja o chamador.
        let Some(doi) = mai_core::ids::normalize_doi(doi) else {
            return Err(PortError::InvalidInput("DOI inválido".into()));
        };
        let doi = doi.as_str();
        let url = format!("{}/doi:{}", self.base_url.trim_end_matches('/'), encode_path(doi));
        let query = vec![("select".to_string(), "doi,best_oa_location,locations".to_string())];
        let Some(work) = self.http.get_json(&url, query)? else {
            return Ok(None);
        };
        let returned = work["doi"].as_str().unwrap_or("");
        let returned = returned.strip_prefix("https://doi.org/").unwrap_or(returned);
        if !returned.eq_ignore_ascii_case(doi) {
            return Ok(None);
        }
        Ok(pick_pdf_url(&work))
    }
}

/// Codifica um segmento de caminho, mantendo só os caracteres não reservados e `/` (parte de todo DOI).
fn encode_path(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// O host de uma URL `https://host[:443]/...`, sem usuário; `None` se a forma não for essa.
fn https_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    if authority.contains('@') {
        return None;
    }
    let host = authority.strip_suffix(":443").unwrap_or(&authority).to_string();
    mai_core::plugin::valid_host(&host).then_some(host)
}

fn usable_pdf_url(url: &str) -> bool {
    url.len() <= MAX_PDF_URL
        && https_host(url).is_some_and(|host| {
            !matches!(host.as_str(), "doi.org" | "dx.doi.org" | "openalex.org") && !host.ends_with(".openalex.org")
        })
}

pub fn pick_pdf_url(work: &Value) -> Option<String> {
    std::iter::once(&work["best_oa_location"])
        .chain(work["locations"].as_array().into_iter().flatten())
        .filter(|place| place["is_oa"].as_bool() == Some(true))
        .filter_map(|place| place["pdf_url"].as_str())
        .find(|url| usable_pdf_url(url))
        .map(str::to_string)
}
