pub mod bookbrainz;
pub mod covers;
pub mod google_books;
pub mod http;
pub mod openlibrary;
pub mod parsing;
pub mod releases;

use std::time::Duration;

pub use bookbrainz::BookBrainzProvider;
pub use google_books::GoogleBooksProvider;
pub use openlibrary::OpenLibraryProvider;

/// Campos de busca no catálogo online, sem misturar título, autor e ISBN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogField {
    Title,
    Author,
    Isbn,
}

#[derive(Debug, Clone)]
pub struct ProviderConfig {
    pub timeout: Duration,
    pub openlibrary_base_url: String,
    pub google_books_base_url: String,
    pub google_books_key: Option<String>,
    pub bookbrainz_base_url: String,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(15),
            openlibrary_base_url: "https://openlibrary.org".to_string(),
            google_books_base_url: "https://www.googleapis.com/books/v1/volumes".to_string(),
            google_books_key: None,
            bookbrainz_base_url: "https://bookbrainz.org/ws/1".to_string(),
        }
    }
}

impl ProviderConfig {
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(val) = std::env::var("MAI_PROVIDER_TIMEOUT") {
            if let Ok(secs) = val.parse::<f64>() {
                if secs > 0.0 {
                    cfg.timeout = Duration::from_secs_f64(secs);
                }
            }
        }
        if let Ok(val) = std::env::var("MAI_OPENLIBRARY_BASE_URL") {
            if !val.trim().is_empty() {
                cfg.openlibrary_base_url = val;
            }
        }
        if let Ok(val) = std::env::var("MAI_GOOGLEBOOKS_BASE_URL")
            .or_else(|_| std::env::var("MAI_GOOGLE_BOOKS_BASE_URL"))
        {
            if !val.trim().is_empty() {
                cfg.google_books_base_url = val;
            }
        }
        if let Ok(val) = std::env::var("MAI_GOOGLE_BOOKS_KEY") {
            if !val.trim().is_empty() {
                cfg.google_books_key = Some(val);
            }
        }
        if let Ok(val) = std::env::var("MAI_BOOKBRAINZ_BASE_URL") {
            if !val.trim().is_empty() {
                cfg.bookbrainz_base_url = val;
            }
        }
        cfg
    }

    pub fn openlibrary(&self) -> OpenLibraryProvider {
        OpenLibraryProvider::new(self.openlibrary_base_url.clone(), self.timeout)
    }

    pub fn google_books(&self) -> GoogleBooksProvider {
        GoogleBooksProvider::new(
            self.google_books_base_url.clone(),
            self.google_books_key.clone(),
            self.timeout,
        )
    }

    pub fn bookbrainz(&self) -> BookBrainzProvider {
        BookBrainzProvider::new(self.bookbrainz_base_url.clone(), self.timeout)
    }
}

#[cfg(test)]
mod catalog_tests {
    use super::*;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn catalog_search_routes_each_field_to_the_expected_provider_query() {
        let server = MockServer::start().await;
        let config = ProviderConfig {
            openlibrary_base_url: server.uri(),
            google_books_base_url: format!("{}/volumes", server.uri()),
            ..Default::default()
        };
        for (field, term, open_key, open_value, google_value) in [
            (CatalogField::Title, "Dom Casmurro", "title", "Dom Casmurro", "intitle:\"Dom Casmurro\""),
            (CatalogField::Author, "Machado de Assis", "author", "Machado de Assis", "inauthor:\"Machado de Assis\""),
            (CatalogField::Isbn, "9780441569595", "q", "isbn:9780441569595", "isbn:9780441569595"),
        ] {
            Mock::given(method("GET")).and(path("/search.json")).and(query_param(open_key, open_value))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"docs":[{"title":"Open Library"}]})))
                .expect(1).mount(&server).await;
            Mock::given(method("GET")).and(path("/volumes")).and(query_param("q", google_value))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"items":[{"volumeInfo":{"title":"Google Books"}}]})))
                .expect(1).mount(&server).await;
            let (open, google) = (config.openlibrary(), config.google_books());
            let (open, google) = tokio::task::spawn_blocking(move || (
                open.search_catalog(field, term).unwrap(), google.search_catalog(field, term).unwrap(),
            )).await.unwrap();
            assert_eq!(open[0].title.as_deref(), Some("Open Library"));
            assert_eq!(google[0].title.as_deref(), Some("Google Books"));
        }
    }
}
