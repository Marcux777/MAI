//! O que Crossref, DataCite e OpenAlex têm em comum.

use std::collections::BTreeMap;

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
        "datacite" => payload["description"].as_str()?.to_string(),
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
