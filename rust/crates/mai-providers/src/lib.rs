pub mod bookbrainz;
pub mod covers;
pub mod download;
pub mod europe_pmc;
pub mod net;
pub mod crossref;
pub mod datacite;
pub mod google_books;
pub mod http;
pub mod openlibrary;
pub mod parsing;
pub mod plugins;
pub mod releases;
mod scholarly;

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

pub use bookbrainz::BookBrainzProvider;
pub use crossref::CrossrefProvider;
pub use datacite::DataCiteProvider;
pub use google_books::GoogleBooksProvider;
pub use http::{is_busy, HttpRetryConfig, PluginHttp};
pub use scholarly::{candidate_csl, candidate_description};
pub use openlibrary::OpenLibraryProvider;

/// Campos de busca no catálogo online, sem misturar título, autor, ISBN e DOI.
/// O DOI vai só ao Crossref e ao DataCite; o Open Library e o Google Books não o recebem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogField {
    Title,
    Author,
    Isbn,
    Doi,
}

#[derive(Debug, Clone)]
pub struct ProviderConfig {
    pub timeout: Duration,
    pub openlibrary_base_url: String,
    pub google_books_base_url: String,
    pub google_books_key: Option<String>,
    pub bookbrainz_base_url: String,
    pub crossref_base_url: String,
    pub datacite_base_url: String,
    pub openalex_base_url: String,
    /// Cliente da interface (M4). O `mai-api`, a CLI e a busca manual seguem sem ele.
    pub strict: bool,
    /// Chave do modo online, conferida antes de cada pedido do cliente `strict`.
    pub online: Option<Arc<AtomicBool>>,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(15),
            openlibrary_base_url: "https://openlibrary.org".to_string(),
            google_books_base_url: "https://www.googleapis.com/books/v1/volumes".to_string(),
            google_books_key: None,
            bookbrainz_base_url: "https://bookbrainz.org/ws/1".to_string(),
            crossref_base_url: "https://api.crossref.org/works".to_string(),
            datacite_base_url: "https://api.datacite.org/dois".to_string(),
            openalex_base_url: "https://api.openalex.org/works".to_string(),
            strict: false,
            online: None,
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

    fn tuned(&self, mut config: HttpRetryConfig) -> HttpRetryConfig {
        if self.strict {
            config.strict = true;
            config.timeout = http::STRICT_TIMEOUT;
            config.max_retries = 0;
            config.online = self.online.clone();
        }
        config
    }

    /// Os catálogos novos não repetem pedidos.
    fn single_attempt(&self) -> HttpRetryConfig {
        self.tuned(HttpRetryConfig { timeout: self.timeout, max_retries: 0, ..HttpRetryConfig::default() })
    }

    pub fn crossref(&self) -> CrossrefProvider {
        CrossrefProvider { base_url: self.crossref_base_url.clone(), retry_config: self.single_attempt() }
    }

    pub fn datacite(&self) -> DataCiteProvider {
        DataCiteProvider { base_url: self.datacite_base_url.clone(), retry_config: self.single_attempt() }
    }

    pub fn openlibrary(&self) -> OpenLibraryProvider {
        let mut provider = OpenLibraryProvider::new(self.openlibrary_base_url.clone(), self.timeout);
        provider.retry_config = self.tuned(provider.retry_config);
        provider
    }

    pub fn google_books(&self) -> GoogleBooksProvider {
        let mut provider = GoogleBooksProvider::new(
            self.google_books_base_url.clone(),
            self.google_books_key.clone(),
            self.timeout,
        );
        provider.retry_config = self.tuned(provider.retry_config);
        provider
    }

    pub fn bookbrainz(&self) -> BookBrainzProvider {
        let mut provider = BookBrainzProvider::new(self.bookbrainz_base_url.clone(), self.timeout);
        provider.retry_config = self.tuned(provider.retry_config);
        provider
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

#[cfg(test)]
mod scholarly_tests {
    use super::*;
    use mai_core::domain::{Candidate, LocalMetadata};
    use mai_core::ports::{MetadataProvider, PortError};
    use serde_json::{json, Value};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn local(title: Option<&str>, identifiers: &[&str]) -> LocalMetadata {
        LocalMetadata {
            title: title.map(str::to_string),
            authors: Vec::new(),
            identifiers: identifiers.iter().map(|s| s.to_string()).collect(),
            language: None,
            year: None,
            pages: None,
        }
    }

    async fn run<P: MetadataProvider + 'static>(provider: P, local: LocalMetadata) -> Result<Vec<Candidate>, PortError> {
        tokio::task::spawn_blocking(move || provider.search(&local)).await.unwrap()
    }

    async fn serve(server: &MockServer, at: &str, body: Value) {
        Mock::given(method("GET")).and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server).await;
    }

    #[tokio::test]
    async fn t3_crossref_datacite_and_openalex_are_parsed() {
        let server = MockServer::start().await;
        let config = ProviderConfig {
            crossref_base_url: format!("{}/works", server.uri()),
            datacite_base_url: format!("{}/dois", server.uri()),
            openalex_base_url: format!("{}/openalex", server.uri()),
            ..Default::default()
        };
        serve(&server, "/works/10.1000%2Fabc", json!({"message": {
            "DOI": "10.1000/ABC", "title": ["Um artigo"],
            "author": [{"given": "Ada", "family": "Lovelace", "ORCID": "https://orcid.org/0000", "affiliation": [{"name": "X"}]}],
            "issued": {"date-parts": [[1843]]}, "publisher": "Editora", "language": "en",
            "type": "journal-article", "abstract": "<jats:p>Resumo</jats:p>",
            "reference": (0..200).map(|i| json!({"key": i, "unstructured": "x".repeat(400)})).collect::<Vec<_>>(),
            "container-title": ["Nature"], "volume": "521", "issue": "7553", "page": "436-444", "ISSN": ["0028-0836"]
        }})).await;
        serve(&server, "/dois/10.48550%2FarXiv.1706.03762", json!({"data": {"attributes": {
            "doi": "10.48550/arxiv.1706.03762", "titles": [{"title": "Attention"}],
            "creators": [{"givenName": "Ashish", "familyName": "Vaswani", "name": "Vaswani, Ashish"}],
            "publicationYear": 2017, "publisher": {"name": "arXiv"}, "types": {"resourceTypeGeneral": "Preprint", "citeproc": "article"},
            "descriptions": [{"descriptionType": "Abstract", "description": "Texto"}]
        }}})).await;
        Mock::given(method("GET")).and(path("/openalex")).and(query_param("search", "deep learning"))
            .and(query_param("select", "id,doi,title,authorships,publication_year,type,biblio,primary_location"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": [{
                "title": "Deep Learning", "doi": "https://doi.org/10.1000/DL", "type": "article",
                "authorships": [{"author": {"display_name": "Ian Goodfellow"}}], "publication_year": 2016,
                "biblio": {"volume": "7", "issue": null, "first_page": "10", "last_page": "20"},
                "primary_location": {"source": {"display_name": "Journal of DL"}}
            }]})))
            .expect(1).mount(&server).await;

        let article = &run(config.crossref(), local(None, &["doi:10.1000/abc"])).await.unwrap()[0];
        assert_eq!((article.title.as_deref(), article.authors[0].as_str(), article.year), (Some("Um artigo"), "Ada Lovelace", Some(1843)));
        assert_eq!(article.ids["DOI"], "10.1000/abc");
        assert_eq!(article.categories, ["Artigo"]);
        assert_eq!(candidate_description(article).as_deref(), Some("Resumo"));
        assert!(!article.payload_json.as_deref().unwrap().contains("reference"));
        // TC1: o registro CSL do artigo, sem as referências.
        let csl = candidate_csl(article).unwrap();
        assert_eq!(
            (csl.item_type, csl.container_title.as_deref(), csl.volume.as_deref(), csl.issue.as_deref(), csl.page.as_deref()),
            ("article-journal", Some("Nature"), Some("521"), Some("7553"), Some("436-444"))
        );
        assert!(!csl.json.contains("reference") && csl.json.len() < mai_core::csl::MAX_CSL_BYTES);
        assert!(!article.payload_json.as_deref().unwrap().contains("orcid"), "do autor, só os nomes");

        let preprint = &run(config.datacite(), local(None, &["arxiv:1706.03762"])).await.unwrap()[0];
        assert_eq!((preprint.ids["ARXIV"].as_str(), preprint.publisher.as_deref()), ("1706.03762", Some("arXiv")));
        assert_eq!(preprint.authors, ["Ashish Vaswani"]);
        assert_eq!(candidate_description(preprint).as_deref(), Some("Texto"));
        // TC2: preprint do arXiv é `article`; o OpenAlex traz volume e páginas.
        let csl = candidate_csl(preprint).unwrap();
        assert_eq!((csl.item_type, csl.first_family.as_deref(), csl.issued.as_deref()), ("article", Some("Vaswani"), Some("2017")));

        let openalex = plugins::openalex::OpenAlexProvider::new(
            config.openalex_base_url.clone(),
            PluginHttp::new(&[], Arc::new(AtomicBool::new(true))).with_test_origin(server.uri()),
        );
        let found = &run(openalex, local(Some("Deep: Learning!"), &[])).await.unwrap()[0];
        assert_eq!((found.ids["DOI"].as_str(), found.year), ("10.1000/dl", Some(2016)));
        assert!(!found.payload_json.as_deref().unwrap().contains("authorships"));
        let csl = candidate_csl(found).unwrap();
        assert_eq!(
            (csl.item_type, csl.container_title.as_deref(), csl.volume.as_deref(), csl.issue.as_deref(), csl.page.as_deref()),
            ("article-journal", Some("Journal of DL"), Some("7"), None, Some("10-20"))
        );
        assert!(run(config.crossref(), local(Some("sem DOI"), &[])).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn t3_the_strict_client_refuses_other_hosts_and_http_and_reports_only_the_kind_of_failure() {
        let (server, outside) = (MockServer::start().await, MockServer::start().await);
        serve(&outside, "/x", json!({"message": {"title": ["de fora"]}})).await;
        for (doi, status) in [("redirect", 302), ("busy", 429), ("down", 500), ("missing", 400)] {
            Mock::given(method("GET")).and(path(format!("/works/10.1000%2F{doi}")))
                .respond_with(ResponseTemplate::new(status).insert_header("location", format!("{}/x", outside.uri()).as_str()))
                .mount(&server).await;
        }
        let config = ProviderConfig {
            crossref_base_url: format!("{}/works", server.uri()),
            strict: true,
            ..Default::default()
        };
        let strict = |origin: String| {
            let mut provider = config.crossref();
            provider.retry_config.test_origin = Some(origin);
            provider
        };
        let search = |doi: &str| run(strict(server.uri()), local(None, &[&format!("doi:10.1000/{doi}")]));

        let refused = search("redirect").await.unwrap_err();
        assert_eq!(refused.to_string(), PortError::External("provider failure: redirect refused".into()).to_string());
        assert!(outside.received_requests().await.unwrap().is_empty());
        assert!(is_busy(&search("busy").await.unwrap_err()));
        assert!(!is_busy(&search("down").await.unwrap_err()));
        assert!(search("missing").await.unwrap().is_empty(), "outro 4xx conta como resposta");

        // Sem a exceção de teste, `http` e host fora da lista nem chegam a sair.
        let before = server.received_requests().await.unwrap().len();
        let mut real = config.crossref();
        for base in [format!("{}/works", server.uri()), "http://api.crossref.org/works".into(), "https://example.org/works".into()] {
            real.base_url = base;
            let error = run(real.clone(), local(None, &["doi:10.1000/x"])).await.unwrap_err();
            assert!(error.to_string().contains("address refused"), "{error}");
        }
        assert_eq!(server.received_requests().await.unwrap().len(), before);

        let offline = ProviderConfig { online: Some(Arc::new(AtomicBool::new(false))), ..config.clone() };
        let mut provider = offline.crossref();
        provider.retry_config.test_origin = Some(server.uri());
        let error = run(provider, local(None, &["doi:10.1000/x"])).await.unwrap_err();
        assert!(error.to_string().contains("offline"), "{error}");
        assert_eq!(server.received_requests().await.unwrap().len(), before);
    }
}

#[cfg(test)]
mod plugin_tests {
    use super::*;
    use mai_core::domain::LocalMetadata;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn title(text: &str) -> LocalMetadata {
        LocalMetadata { title: Some(text.into()), authors: Vec::new(), identifiers: Vec::new(), language: None, year: None, pages: None }
    }

    #[test]
    fn native_registry_is_valid() {
        let registry = plugins::registry();
        for plugin in registry.all() {
            let provider = plugin.build(&ProviderConfig::default(), Arc::new(AtomicBool::new(false)));
            assert_eq!(provider.name(), plugin.descriptor.id, "PLG-1: o id é o nome do provedor");
            assert_eq!(provider.policy(), plugin.descriptor.metadata.as_ref());
            // Um nome de provedor ainda não migrado misturaria os dois na busca e no portão.
            let legacy = ["crossref", "datacite", "openlibrary", "google_books", "bookbrainz"];
            assert!(!legacy.contains(&plugin.descriptor.id), "{}", plugin.descriptor.id);
        }
    }

    /// SPEC-DB DB-4: o DOI vai no caminho, codificado; a escolha pula `pdf_url` nulo, `is_oa` falso e
    /// resolvedores; um trabalho de outro DOI não serve.
    #[tokio::test]
    async fn db4_openalex_locator_picks_the_first_open_pdf() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/works/doi:10.1038/nature12373"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "doi": "https://doi.org/10.1038/NATURE12373",
                "best_oa_location": {"is_oa": true, "pdf_url": null, "landing_page_url": "https://pmc.example.org/x"},
                "locations": [
                    {"is_oa": false, "pdf_url": "https://closed.example.org/a.pdf"},
                    {"is_oa": true, "pdf_url": "https://doi.org/10.1038/nature12373"},
                    {"is_oa": true, "pdf_url": "http://plain.example.org/a.pdf"},
                    {"is_oa": true, "pdf_url": "https://Repo.Example.org/b.pdf"},
                ]
            })))
            .mount(&server).await;
        // Vírgula e barra vertical vão codificadas; o trabalho devolvido é de outro DOI e é descartado.
        Mock::given(method("GET")).and(path("/works/doi:10.1000/a%2Cb%7Cc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "doi": "https://doi.org/10.1000/other",
                "best_oa_location": {"is_oa": true, "pdf_url": "https://wrong.example.org/x.pdf"},
            })))
            .mount(&server).await;
        let locator = plugins::oa_pdf_locator_for_test(format!("{}/works", server.uri()), server.uri());
        let found = tokio::task::spawn_blocking(move || {
            (locator.pdf_url("10.1038/nature12373"), locator.pdf_url("10.1000/a,b|c"), locator.pdf_url("10.1000/absent"))
        })
        .await
        .unwrap();
        assert_eq!(found.0.unwrap().as_deref(), Some("https://Repo.Example.org/b.pdf"));
        assert_eq!(found.1.unwrap(), None, "outro DOI");
        assert_eq!(found.2.unwrap(), None, "404 do OpenAlex é \"sem PDF\"");

        let none = json!({"best_oa_location": null, "locations": [{"is_oa": true, "pdf_url": null}]});
        assert_eq!(plugins::openalex::pick_pdf_url(&none), None);
        let long = json!({"best_oa_location": {"is_oa": true, "pdf_url": format!("https://a.org/{}", "x".repeat(3000))}});
        assert_eq!(plugins::openalex::pick_pdf_url(&long), None);
        let openalex = json!({"best_oa_location": {"is_oa": true, "pdf_url": "https://content.openalex.org/x.pdf"}});
        assert_eq!(plugins::openalex::pick_pdf_url(&openalex), None);
    }

    /// A política do OpenAlex é a da v0.5.1; os testes de `mai-runtime::lookup` usam este mesmo valor.
    #[test]
    fn openalex_policy_is_pinned() {
        use mai_core::plugin::{MetadataPolicy, TitleUse};
        let pinned = MetadataPolicy { identifiers: &[], by_title: TitleUse::PdfWithoutIdentifiers, auto_apply: false };
        assert_eq!(plugins::openalex::DESCRIPTOR.metadata, Some(pinned));
        assert_eq!(plugins::openalex::DESCRIPTOR.network_hosts, ["api.openalex.org"]);
    }

    /// PLG-7: só os hosts que a v0.5.1 já consultava vêm ligados sem escolha da pessoa.
    #[test]
    fn plg7_default_enabled_plugins_only_reach_the_v051_hosts() {
        const V051: [&str; 6] =
            ["openlibrary.org", "www.googleapis.com", "bookbrainz.org", "api.crossref.org", "api.datacite.org", "api.openalex.org"];
        for plugin in plugins::registry().all().iter().filter(|p| p.descriptor.default_enabled) {
            for host in plugin.descriptor.network_hosts {
                assert!(V051.contains(host), "{}: host novo {host} precisa vir desligado", plugin.descriptor.id);
            }
        }
    }

    /// PLG-3 sem `test_origin`: o `allows()` de verdade recusa antes de qualquer pedido sair.
    #[test]
    fn plg3_the_plugin_client_only_reaches_its_own_hosts_and_respects_offline() {
        let default_host = reqwest::Url::parse(&ProviderConfig::default().openalex_base_url).unwrap();
        assert!(plugins::openalex::DESCRIPTOR.network_hosts.contains(&default_host.host_str().unwrap()));
        let online = Arc::new(AtomicBool::new(true));
        for base in ["https://api.crossref.org/works", "http://api.openalex.org/works", "https://api.openalex.org:8443/works", "https://u:p@api.openalex.org/works"] {
            let config = ProviderConfig { openalex_base_url: base.into(), ..Default::default() };
            let provider = plugins::registry().all()[0].build(&config, online.clone());
            let error = provider.search(&title("Deep Learning")).unwrap_err();
            assert!(error.to_string().contains("address refused"), "{base}: {error}");
        }
        let offline = plugins::registry().all()[0].build(&ProviderConfig::default(), Arc::new(AtomicBool::new(false)));
        let error = offline.search(&title("Deep Learning")).unwrap_err();
        assert!(error.to_string().contains("offline"), "{error}");
    }

    /// Até a regra D6 (SPEC-PLG-1 §5): a rede de um plugin só passa por `PluginHttp`, que só o
    /// `mod.rs` monta. É rede de segurança para código revisado, não barreira: o texto é lido sem
    /// espaços, em todos os arquivos de `plugins/` e subpastas, e todo caminho `crate::`/`super::`
    /// precisa estar na lista de permitidos. Limite conhecido: não vê o que uma macro de outro crate
    /// gera nem o código de uma dependência; essas portas fecham com o D6 (crate próprio por plugin).
    #[test]
    fn plugin_code_has_no_direct_io() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/plugins");
        let forbidden = [
            "reqwest", "std::fs", "std::net", "std::process", "std::os", "std::env", "std::{", "tokio", "ureq",
            "hyper", "libc", "mai_providers", "HttpRetryConfig", "get_json_with_retry", "unsafe", "include!",
            "extern", "asm!", "#[path", "macro_rules!", "usestdas", "use::stdas", "usecrateas", "use::{", "OpenDownload", "download::",
        ];
        let allowed = ["crate::http::PluginHttp", "crate::scholarly::", "crate::ProviderConfig", "super::"];
        let mut files = 0;
        let mut pending = vec![dir.clone()];
        let mut paths = Vec::new();
        while let Some(at) = pending.pop() {
            for entry in std::fs::read_dir(&at).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    paths.push(path);
                }
            }
        }
        for path in paths {
            assert_eq!(path.extension(), Some("rs".as_ref()), "{}: só código Rust em plugins/", path.display());
            let text: String = std::fs::read_to_string(&path).unwrap().split_whitespace().collect();
            for word in forbidden {
                assert!(!text.contains(word), "{}: usa {word}", path.display());
            }
            for (at, _) in text.match_indices("crate::").chain(text.match_indices("super::")) {
                assert!(allowed.iter().any(|ok| text[at..].starts_with(ok)), "{}: {}", path.display(), text[at..].chars().take(40).collect::<String>());
            }
            if path != dir.join("mod.rs") {
                assert!(!text.contains("PluginHttp::new") && !text.contains("PluginHttp{"), "{}", path.display());
            }
            files += 1;
        }
        assert!(files >= 2, "{}", dir.display());
    }
}
