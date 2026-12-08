//! O que Crossref, DataCite e OpenAlex têm em comum.

use std::collections::BTreeMap;

use mai_core::csl::{self, Csl, CslInput, CslName};
use mai_core::domain::Candidate;
use mai_core::ids::normalize_doi;
use mai_core::ports::PortError;
use serde_json::Value;

/// `<base>/<doi>`, com o DOI inteiro num só trecho (a barra vira `%2F`).
pub(crate) fn doi_url(base: &str, doi: &str) -> Result<String, PortError> {
    let invalid = || PortError::InvalidInput("endereço de catálogo inválido".into());
    let mut url = reqwest::Url::parse(base).map_err(|_| invalid())?;
    url.path_segments_mut().map_err(|()| invalid())?.pop_if_empty().push(doi);
    Ok(url.into())
}

/// Candidato vazio; o DOI da resposta só entra se passar pela mesma validação do arquivo.
pub(crate) fn candidate(source: &str, title: &str, doi: Option<&str>) -> Candidate {
    let ids = doi.and_then(normalize_doi).map(|doi| ("DOI".to_string(), doi)).into_iter().collect();
    Candidate {
        source: source.to_string(),
        title: Some(title.to_string()),
        authors: Vec::new(),
        year: None,
        publisher: None,
        language: None,
        ids,
        cover_url: None,
        pages: None,
        author_ids: BTreeMap::new(),
        categories: Vec::new(),
        series: None,
        series_position: None,
        payload_json: None,
    }
}

/// D4: a etiqueta automática de artigos e preprints.
pub(crate) fn article_categories(is_article: bool) -> Vec<String> {
    if is_article {
        vec!["Artigo".to_string()]
    } else {
        Vec::new()
    }
}

pub(crate) fn kept_fields(value: &Value, fields: &[&str]) -> Option<String> {
    let object = value.as_object()?;
    let kept: serde_json::Map<String, Value> = fields
        .iter()
        .filter_map(|field| object.get(*field).map(|v| (field.to_string(), v.clone())))
        .collect();
    serde_json::to_string(&kept).ok()
}

/// A descrição que o candidato traz no payload (o `Candidate` não tem campo para ela).
pub fn candidate_description(candidate: &Candidate) -> Option<String> {
    let payload: Value = serde_json::from_str(candidate.payload_json.as_deref()?).ok()?;
    let text = match candidate.source.as_str() {
        "google_books" => payload["volumeInfo"]["description"].as_str()?.to_string(),
        "datacite" | "openlibrary" => payload["description"].as_str()?.to_string(),
        // O resumo do Crossref vem em XML (JATS): saem as marcas.
        "crossref" => {
            let mut inside_tag = false;
            payload["abstract"]
                .as_str()?
                .chars()
                .filter(|&c| match c {
                    '<' => {
                        inside_tag = true;
                        false
                    }
                    '>' => {
                        inside_tag = false;
                        false
                    }
                    _ => !inside_tag,
                })
                .collect()
        }
        _ => return None,
    };
    Some(text).filter(|t| !t.trim().is_empty())
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Array(list) => list.first().and_then(text),
        _ => None,
    }
}

fn date_parts(value: &Value) -> Option<(i32, Option<u32>, Option<u32>)> {
    let parts = value["date-parts"][0].as_array()?;
    let part = |i: usize| parts.get(i).and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
    let year = i32::try_from(part(0)?).ok()?;
    let small = |i: usize| part(i).and_then(|v| u32::try_from(v).ok());
    Some((year, small(1), small(2)))
}

fn literal_names(names: &[String]) -> Vec<CslName> {
    names.iter().map(|n| CslName { literal: Some(n.clone()), ..Default::default() }).collect()
}

/// O registro CSL do candidato, montado do que o catálogo já mandou (sem pedido novo). Livros do Open Library,
/// Google Books e BookBrainz saem como `book`; Crossref, DataCite e OpenAlex com o tipo e o periódico.
pub fn candidate_csl(candidate: &Candidate) -> Option<Csl> {
    let payload: Value = candidate.payload_json.as_deref().and_then(|p| serde_json::from_str(p).ok()).unwrap_or(Value::Null);
    let mut input = CslInput {
        title: candidate.title.clone(),
        authors: literal_names(&candidate.authors),
        issued: candidate.year.map(|y| (y, None, None)),
        publisher: candidate.publisher.clone(),
        doi: candidate.ids.get("DOI").cloned(),
        isbn: candidate.ids.get("ISBN13").or_else(|| candidate.ids.get("ISBN10")).cloned(),
        ..Default::default()
    };
    // Payload cortado (grande demais na busca) ou sem tipo: sem registro agora; a K5 completa depois pelo DOI.
    let typed = match candidate.source.as_str() {
        "crossref" | "openalex" => payload["type"].is_string(),
        "datacite" => payload.as_object().is_some_and(|o| !o.is_empty()),
        _ => true,
    };
    if !typed {
        return None;
    }
    match candidate.source.as_str() {
        "crossref" => {
            input.item_type = payload["type"].as_str().map(csl::crossref_type);
            input.authors = payload["author"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| CslName {
                    family: a["family"].as_str().map(str::to_string),
                    given: a["given"].as_str().map(str::to_string),
                    literal: a["name"].as_str().map(str::to_string),
                })
                .collect();
            input.issued = date_parts(&payload["issued"]).or(input.issued);
            input.container_title = text(&payload["container-title"]);
            input.volume = text(&payload["volume"]);
            input.issue = text(&payload["issue"]);
            input.page = text(&payload["page"]);
            input.issn = text(&payload["ISSN"]);
        }
        "datacite" => {
            input.item_type = payload["citeproc"].as_str().and_then(csl::csl_type).or(Some("article"));
            let creators: Vec<CslName> = payload["creators"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| match (c["familyName"].as_str(), c["givenName"].as_str()) {
                    (Some(family), given) => CslName { family: Some(family.into()), given: given.map(str::to_string), literal: None },
                    _ => CslName { literal: c["name"].as_str().map(str::to_string), ..Default::default() },
                })
                .collect();
            if !creators.is_empty() {
                input.authors = creators;
            }
            input.container_title = payload["container"]["title"].as_str().map(str::to_string);
            input.volume = text(&payload["container"]["volume"]);
            input.issue = text(&payload["container"]["issue"]);
            input.page = match (text(&payload["container"]["firstPage"]), text(&payload["container"]["lastPage"])) {
                (Some(first), Some(last)) => Some(format!("{first}-{last}")),
                (first, _) => first,
            };
        }
        "openalex" => {
            input.item_type = payload["type"].as_str().map(csl::openalex_type);
            input.container_title = payload["primary_location"]["source"]["display_name"].as_str().map(str::to_string);
            input.volume = text(&payload["biblio"]["volume"]);
            input.issue = text(&payload["biblio"]["issue"]);
            input.page = match (text(&payload["biblio"]["first_page"]), text(&payload["biblio"]["last_page"])) {
                (Some(first), Some(last)) if first != last => Some(format!("{first}-{last}")),
                (first, _) => first,
            };
        }
        _ => {
            input.item_type = Some(csl::DEFAULT_TYPE);
            input.number_of_pages = candidate.pages;
        }
    }
    csl::build(&input)
}
