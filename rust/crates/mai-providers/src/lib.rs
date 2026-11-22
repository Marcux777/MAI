pub mod bookbrainz;
pub mod google_books;
pub mod http;
pub mod openlibrary;
pub mod parsing;

use std::time::Duration;

pub use bookbrainz::BookBrainzProvider;
pub use google_books::GoogleBooksProvider;
pub use openlibrary::OpenLibraryProvider;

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
