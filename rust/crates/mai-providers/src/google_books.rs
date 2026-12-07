use std::collections::BTreeMap;
use std::time::Duration;

use mai_core::domain::{Candidate, LocalMetadata};
use mai_core::ids::isbn_of;
use mai_core::ports::{MetadataProvider, PortError};
use serde_json::Value;

use crate::http::{get_json_with_retry, HttpRetryConfig};
use crate::CatalogField;
use crate::parsing::{
    add_identifier, add_identifier_str, as_string_list, extract_series, infer_series_from_title,
    parse_page_count, year_from_date,
};

#[derive(Debug, Clone)]
pub struct GoogleBooksProvider {
    pub base_url: String,
    pub api_key: Option<String>,
    pub retry_config: HttpRetryConfig,
}

impl GoogleBooksProvider {
    pub fn new(base_url: String, api_key: Option<String>, timeout: Duration) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
            retry_config: HttpRetryConfig {
                timeout,
                max_retries: 2,
                ..HttpRetryConfig::default()
            },
        }
    }

    fn request(&self, mut params: Vec<(String, String)>) -> Result<Option<Value>, PortError> {
        if let Some(ref key) = self.api_key {
            if !key.trim().is_empty() {
                params.push(("key".to_string(), key.trim().to_string()));
            }
        }
        get_json_with_retry(self.base_url.clone(), params, self.retry_config.clone())
    }

    pub fn get_by_isbn(&self, isbn: &str) -> Result<Option<Candidate>, PortError> {
        let Some(data) = self.request(vec![
            ("q".to_string(), format!("isbn:{isbn}")),
            ("maxResults".to_string(), "1".to_string()),
        ])?
        else {
            return Ok(None);
        };
        let Some(item) = data
            .get("items")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
        else {
            return Ok(None);
        };
        Ok(Some(item_to_candidate(item, Some(isbn))))
    }

    pub fn search_query(&self, query_text: &str) -> Result<Vec<Candidate>, PortError> {
        let Some(data) = self.request(vec![
            ("q".to_string(), query_text.to_string()),
            ("maxResults".to_string(), "5".to_string()),
        ])?
        else {
            return Ok(Vec::new());
        };
        let Some(items) = data.get("items").and_then(|v| v.as_array()) else {
            return Ok(Vec::new());
        };
        Ok(items
            .iter()
            .take(5)
            .map(|item| item_to_candidate(item, None))
            .collect())
    }

    pub fn search_catalog(&self, field: CatalogField, text: &str) -> Result<Vec<Candidate>, PortError> {
        let prefix = match field {
            CatalogField::Title => "intitle",
            CatalogField::Author => "inauthor",
            CatalogField::Isbn => return Ok(self.get_by_isbn(text)?.into_iter().collect()),
            CatalogField::Doi => return Ok(Vec::new()),
        };
        let phrase = text.replace('"', " ");
        self.search_query(&format!("{prefix}:\"{phrase}\""))
    }
}

impl MetadataProvider for GoogleBooksProvider {
    fn name(&self) -> &'static str {
        "google_books"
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

fn item_to_candidate(item: &Value, isbn_hint: Option<&str>) -> Candidate {
    let info = item.get("volumeInfo").unwrap_or(&Value::Null);
    let title = info
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let authors = as_string_list(info.get("authors"));
    let year = year_from_date(info.get("publishedDate").and_then(|v| v.as_str()));
    let pages = parse_page_count(info.get("pageCount"));
    let publisher = info
        .get("publisher")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let language = info
        .get("language")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let cover_url = info
        .get("imageLinks")
        .and_then(|v| v.get("thumbnail"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let categories = as_string_list(info.get("categories"));

    let (mut series, mut series_position) = extract_series(info.get("seriesInfo"));
    if series.is_none() {
        (series, series_position) = extract_series(info.get("series"));
    }
    if series.is_none() {
        (series, series_position) = infer_series_from_title(title.as_deref());
    }

    let mut ids = BTreeMap::new();
    add_identifier(&mut ids, Some("GBID"), item.get("id"));
    if let Some(idents) = info.get("industryIdentifiers").and_then(|v| v.as_array()) {
        for ident in idents {
            let Some(obj) = ident.as_object() else {
                continue;
            };
            let scheme = obj.get("type").and_then(|v| v.as_str());
            let val = obj.get("identifier");
            add_identifier(&mut ids, scheme, val);
        }
    }
    if let Some(isbn) = isbn_hint {
        add_identifier_str(&mut ids, Some("ISBN13"), Some(isbn));
    }

    Candidate {
        source: "google_books".to_string(),
        title,
        authors,
        year,
        publisher,
        language,
        ids,
        cover_url,
        pages,
        author_ids: BTreeMap::new(),
        categories,
        series,
        series_position,
        payload_json: serde_json::to_string(item).ok(),
    }
}
