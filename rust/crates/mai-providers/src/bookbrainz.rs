use std::collections::BTreeMap;
use std::time::Duration;

use mai_core::domain::{Candidate, LocalMetadata};
use mai_core::ids::isbn_of;
use mai_core::ports::{MetadataProvider, PortError};
use serde_json::Value;

use crate::http::{get_json_with_retry, HttpRetryConfig};
use crate::parsing::{
    add_identifier, as_string_list, extract_bookbrainz_author_ids, extract_series,
    infer_series_from_title, merge_categories, parse_page_count, year_from_date,
};

#[derive(Debug, Clone)]
pub struct BookBrainzProvider {
    pub base_url: String,
    pub retry_config: HttpRetryConfig,
}

impl BookBrainzProvider {
    pub fn new(base_url: String, timeout: Duration) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            retry_config: HttpRetryConfig {
                timeout,
                max_retries: 2,
                ..HttpRetryConfig::default()
            },
        }
    }

    fn search_raw(&self, query: &str, limit: usize) -> Result<Vec<Value>, PortError> {
        let url = format!("{}/search/edition", self.base_url);
        let params = vec![
            ("q".to_string(), query.to_string()),
            ("limit".to_string(), limit.to_string()),
            ("fmt".to_string(), "json".to_string()),
        ];
        let Some(data) = get_json_with_retry(url, params, self.retry_config.clone())? else {
            return Ok(Vec::new());
        };
        Ok(data
            .get("results")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default())
    }

    pub fn get_by_isbn(&self, isbn: &str) -> Result<Option<Candidate>, PortError> {
        let results = self.search_raw(isbn, 1)?;
        Ok(results.first().and_then(build_candidate))
    }

    pub fn search_query(&self, query: &str) -> Result<Vec<Candidate>, PortError> {
        let results = self.search_raw(query, 5)?;
        Ok(results.iter().filter_map(build_candidate).collect())
    }
}

impl MetadataProvider for BookBrainzProvider {
    fn name(&self) -> &'static str {
        "bookbrainz"
    }

    fn search(&self, local: &LocalMetadata) -> Result<Vec<Candidate>, PortError> {
        if let Some(isbn) = isbn_of(&local.identifiers) {
            if let Some(cand) = self.get_by_isbn(&isbn)? {
                return Ok(vec![cand]);
            }
        }
        let mut parts = Vec::new();
        if let Some(ref title) = local.title {
            if !title.trim().is_empty() {
                parts.push(title.trim().to_string());
            }
        }
        if let Some(author) = local.authors.first() {
            if !author.trim().is_empty() {
                parts.push(author.trim().to_string());
            }
        }
        if parts.is_empty() {
            return Ok(Vec::new());
        }
        self.search_query(&parts.join(" "))
    }
}

fn build_candidate(item: &Value) -> Option<Candidate> {
    let entity = item
        .get("entity")
        .or_else(|| item.get("edition"))
        .unwrap_or(item);
    if entity.is_null() {
        return None;
    }

    let alias = match entity.get("defaultAlias") {
        Some(Value::Array(arr)) => arr.first(),
        other => other,
    };

    let title = entity
        .get("title")
        .and_then(|v| v.as_str())
        .or_else(|| alias.and_then(|a| a.get("name")).and_then(|v| v.as_str()))
        .map(|s| s.to_string())?;

    let mut authors = Vec::new();
    if let Some(credits) = entity
        .get("creatorCredits")
        .or_else(|| entity.get("authorCredits"))
        .and_then(|v| v.as_array())
    {
        for credit in credits {
            if let Some(name) = credit
                .get("name")
                .and_then(|v| v.as_str())
                .or_else(|| {
                    credit
                        .get("alias")
                        .and_then(|a| a.get("name"))
                        .and_then(|v| v.as_str())
                })
            {
                authors.push(name.to_string());
            }
        }
    }

    let mut ids = BTreeMap::new();
    add_identifier(&mut ids, Some("BBID"), entity.get("bbid"));
    if let Some(idents) = entity
        .get("identifierSet")
        .and_then(|s| s.get("identifiers"))
        .and_then(|v| v.as_array())
    {
        for ident in idents {
            let Some(obj) = ident.as_object() else {
                continue;
            };
            let scheme = obj
                .get("type")
                .or_else(|| obj.get("scheme"))
                .and_then(|v| v.as_str());
            let value = obj.get("value").or_else(|| obj.get("identifier"));
            add_identifier(&mut ids, scheme, value);
        }
    }

    let publisher = entity
        .get("publisherSet")
        .and_then(|s| s.get("publishers"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|p| p.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let year = year_from_date(
        entity
            .get("publicationDate")
            .or_else(|| entity.get("firstPublicationDate"))
            .and_then(|v| v.as_str()),
    );

    let language = alias
        .and_then(|a| a.get("language"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let pages = parse_page_count(
        entity
            .get("numberOfPages")
            .or_else(|| entity.get("number_of_pages"))
            .or_else(|| entity.get("pages"))
            .or_else(|| entity.get("pageCount")),
    );

    let categories = merge_categories(&[
        as_string_list(entity.get("genres")),
        as_string_list(entity.get("tags")),
        as_string_list(entity.get("subjects")),
        as_string_list(entity.get("subject")),
    ]);

    let (mut series, mut series_position) =
        extract_series(entity.get("seriesSet").or_else(|| entity.get("series")));
    if series.is_none() {
        (series, series_position) = infer_series_from_title(Some(&title));
    }

    let author_ids = extract_bookbrainz_author_ids(entity);

    Some(Candidate {
        source: "bookbrainz".to_string(),
        title: Some(title),
        authors,
        year,
        publisher,
        language,
        ids,
        cover_url: None,
        pages,
        author_ids,
        categories,
        series,
        series_position,
        payload_json: serde_json::to_string(entity).ok(),
    })
}
