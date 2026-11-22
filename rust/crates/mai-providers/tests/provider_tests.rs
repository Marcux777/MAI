use std::time::Duration;

use mai_core::domain::LocalMetadata;
use mai_core::ports::{MetadataProvider, PortError};
use mai_providers::{BookBrainzProvider, GoogleBooksProvider, OpenLibraryProvider};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn openlibrary_extracts_ids_cover_and_ratings_inside_spawn_blocking() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/search.json"))
        .and(query_param("q", "teste"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "docs": [{
                "title": "Teste",
                "author_name": ["Autor"],
                "first_publish_year": 2021,
                "publisher": ["Editora"],
                "language": ["pt"],
                "isbn": ["9781234567890", "1234567890"],
                "edition_key": ["OL123M"],
                "key": "/works/OL456W",
                "id_librarything": [67890],
                "oclc": ["ocn123456"],
                "lccn": ["2001023456"],
                "doi": ["10.1000/XYZ123"]
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/works/OL456W/ratings.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "summary": { "average": 4.25, "count": 120 }
        })))
        .mount(&server)
        .await;

    let base_url = server.uri();
    tokio::task::spawn_blocking(move || {
        let provider = OpenLibraryProvider::new(base_url, Duration::from_secs(5));
        let hits = provider.search_query("teste").unwrap();
        assert_eq!(hits.len(), 1);
        let ids = &hits[0].ids;
        assert_eq!(ids.get("ISBN13").map(String::as_str), Some("9781234567890"));
        assert_eq!(ids.get("OLID").map(String::as_str), Some("OL123M"));
        assert_eq!(ids.get("OLWORK").map(String::as_str), Some("OL456W"));
        assert_eq!(ids.get("LIBRARYTHING").map(String::as_str), Some("67890"));
        assert_eq!(ids.get("OCLC").map(String::as_str), Some("ocn123456"));
        assert_eq!(ids.get("LCCN").map(String::as_str), Some("2001023456"));
        assert_eq!(ids.get("DOI").map(String::as_str), Some("10.1000/xyz123"));
        assert_eq!(
            hits[0].cover_url.as_deref(),
            Some("https://covers.openlibrary.org/b/isbn/9781234567890-L.jpg")
        );

        let rating = provider.fetch_rating("OL456W").unwrap();
        assert_eq!(rating, Some((Some(4.25), Some(120))));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn google_books_lookup_by_isbn_uses_key_and_parses_series() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(query_param("q", "isbn:9780306406157"))
        .and(query_param("key", "secret-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [{
                "id": "gb-1",
                "volumeInfo": {
                    "title": "Dune (Dune Chronicles #1)",
                    "authors": ["Frank Herbert"],
                    "publishedDate": "1965-08-01",
                    "publisher": "Chilton",
                    "language": "en",
                    "pageCount": 412,
                    "categories": ["Fiction / Science Fiction"],
                    "imageLinks": { "thumbnail": "http://example.com/thumb.jpg" },
                    "industryIdentifiers": [
                        { "type": "ISBN_13", "identifier": "978-0-306-40615-7" }
                    ]
                }
            }]
        })))
        .mount(&server)
        .await;

    let base_url = server.uri();
    tokio::task::spawn_blocking(move || {
        let provider = GoogleBooksProvider::new(
            base_url,
            Some("secret-key".to_string()),
            Duration::from_secs(5),
        );
        let local = LocalMetadata {
            title: Some("Ignored".to_string()),
            authors: vec![],
            identifiers: vec!["9780306406157".to_string()],
            language: None,
            year: None,
            pages: None,
        };
        let hits = provider.search(&local).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].ids.get("GBID").map(String::as_str), Some("gb-1"));
        assert_eq!(hits[0].ids.get("ISBN13").map(String::as_str), Some("9780306406157"));
        assert_eq!(hits[0].year, Some(1965));
        assert_eq!(hits[0].pages, Some(412));
        assert_eq!(hits[0].series.as_deref(), Some("Dune Chronicles"));
        assert_eq!(hits[0].series_position, Some(1.0));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn bookbrainz_extracts_author_mbid_and_bbid() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/search/edition"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "entity": {
                    "bbid": "bbid-123",
                    "title": "Livro Externo",
                    "publicationDate": "2020-01-01",
                    "defaultAlias": { "language": "en" },
                    "publisherSet": { "publishers": [{ "name": "Editora" }] },
                    "creatorCredits": [{
                        "name": "Alice Example",
                        "creator": {
                            "identifierSet": {
                                "identifiers": [{ "type": "MusicBrainz", "value": "MBID-123" }]
                            }
                        }
                    }]
                }
            }]
        })))
        .mount(&server)
        .await;

    let base_url = server.uri();
    tokio::task::spawn_blocking(move || {
        let provider = BookBrainzProvider::new(base_url, Duration::from_secs(5));
        let hits = provider.search_query("Livro Externo").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].ids.get("BBID").map(String::as_str), Some("bbid-123"));
        assert_eq!(
            hits[0]
                .author_ids
                .get("Alice Example")
                .and_then(|m| m.get("MBID"))
                .map(String::as_str),
            Some("mbid-123")
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn retries_on_429_and_500_then_succeeds() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/search.json"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/search.json"))
        .respond_with(ResponseTemplate::new(500))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/search.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "docs": [{ "title": "Recovered Book" }]
        })))
        .mount(&server)
        .await;

    let base_url = server.uri();
    tokio::task::spawn_blocking(move || {
        let provider = OpenLibraryProvider::new(base_url, Duration::from_secs(5));
        let hits = provider.search_query("recovered").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title.as_deref(), Some("Recovered Book"));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn malformed_json_and_timeout_return_port_error_external() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/search.json"))
        .and(query_param("q", "badjson"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{not-json"))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/search.json"))
        .and(query_param("q", "slow"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "docs": [] }))
                .set_delay(Duration::from_millis(500)),
        )
        .mount(&server)
        .await;

    let base_url = server.uri();
    tokio::task::spawn_blocking(move || {
        let provider = OpenLibraryProvider::new(base_url, Duration::from_millis(120));
        let bad = provider.search_query("badjson");
        assert!(matches!(bad, Err(PortError::External(_))));

        let slow = provider.search_query("slow");
        assert!(matches!(slow, Err(PortError::External(_))));
    })
    .await
    .unwrap();
}
