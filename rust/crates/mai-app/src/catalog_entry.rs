//! Cadastro manual e busca explícita em catálogos públicos.

use std::time::Duration;

use mai_core::domain::{BookPatch, Candidate, LocalMetadata};
use mai_core::ids::{normalize_doi, DOI_PREFIX};
use mai_core::isbn::isbn13;
use mai_core::ports::MetadataProvider;
use mai_core::text::clean_remote;
use mai_core::ports::PortError;
use mai_providers::ProviderConfig;
pub use mai_providers::CatalogField;

use crate::{AppError, Library};

#[derive(Debug, Default)]
pub struct BookDraft {
    pub title: String,
    pub authors: Vec<String>,
    pub isbn: String,
    /// DOI de artigo ou livro; gravado como identificador `DOI`, em minúsculas.
    pub doi: String,
    pub publisher: String,
    pub year: Option<i32>,
    pub pages: Option<i32>,
    pub language: String,
}

pub struct BookMatch {
    pub draft: BookDraft,
    /// Capa oferecida pelo provedor; só é baixada se a pessoa escolher "usar esta capa".
    pub cover_url: Option<String>,
    pub source: &'static str,
}

pub struct LookupResults {
    pub books: Vec<BookMatch>,
    pub partial: bool,
}

pub(crate) fn optional_text(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

pub(crate) fn catalogue_isbn(text: &str) -> Option<String> {
    if text.chars().any(|c| !(c.is_ascii_digit() || matches!(c, 'X' | 'x' | '-' | ' '))) {
        return None;
    }
    isbn13(text).filter(|code| code.starts_with("978") || code.starts_with("979"))
}

/// O mesmo ISBN pode já existir na forma de 10 dígitos nas edições antigas.
pub(crate) fn legacy_isbn10(canonical: &str) -> Option<String> {
    let stem = canonical.strip_prefix("978")?.get(..9)?;
    let sum: u32 = stem.bytes().enumerate().map(|(i, b)| (10 - i as u32) * u32::from(b - b'0')).sum();
    let check = (11 - sum % 11) % 11;
    let suffix = if check == 10 { 'X' } else { char::from(b'0' + check as u8) };
    Some(format!("{stem}{suffix}"))
}

/// O que o formulário conferido devolve: título sem espaços nas pontas, ISBN e DOI canônicos, se informados.
pub(crate) type CheckedDraft = (String, Option<String>, Option<String>);

fn doi_input(text: &str) -> Result<String, AppError> {
    normalize_doi(text).ok_or(AppError::BookInput("Informe um DOI válido, como 10.1000/xyz123."))
}

/// Confere o formulário.
pub(crate) fn checked_draft(draft: &BookDraft) -> Result<CheckedDraft, AppError> {
    let title = draft.title.trim();
    if title.is_empty() {
        return Err(AppError::BookInput("Informe o título do livro."));
    }
    // Os mesmos limites dos campos da tela, para quem chama o serviço por outro caminho.
    let fits = |text: &str, max: usize| text.chars().count() <= max && !text.chars().any(char::is_control);
    if !fits(title, 400)
        || !fits(draft.publisher.trim(), 200)
        || !fits(draft.language.trim(), 32)
        || draft.authors.len() > 50
        || draft.authors.iter().any(|name| !fits(name.trim(), 400))
    {
        return Err(AppError::BookInput("Um dos campos é longo demais ou tem caracteres de controle."));
    }
    if draft.year.is_some_and(|year| !(1..=9999).contains(&year)) {
        return Err(AppError::BookInput("Informe um ano entre 1 e 9999 ou deixe o campo em branco."));
    }
    if draft.pages.is_some_and(|pages| pages < 1) {
        return Err(AppError::BookInput("Informe um número positivo de páginas ou deixe o campo em branco."));
    }
    let isbn = optional_text(&draft.isbn).map(|text| {
        catalogue_isbn(&text).ok_or(AppError::BookInput("Informe um ISBN de 10 ou 13 dígitos válido."))
    }).transpose()?;
    let doi = optional_text(&draft.doi).map(|text| doi_input(&text)).transpose()?;
    Ok((title.to_owned(), isbn, doi))
}

impl Library {
    /// Persiste a edição e seu índice juntos, sem importar arquivo nem consultar a rede.
    pub fn register_book(&self, draft: BookDraft) -> Result<i64, AppError> {
        let (title, isbn, doi) = checked_draft(&draft)?;
        let title = title.as_str();
        let identifiers: Vec<(String, String)> = isbn.iter().map(|code| ("ISBN13".into(), code.clone()))
            .chain(doi.iter().map(|code| ("DOI".into(), code.clone())))
            .collect();
        let patch = BookPatch {
            authors: Some(draft.authors),
            identifiers: (!identifiers.is_empty()).then_some(identifiers),
            publisher: optional_text(&draft.publisher),
            pub_year: draft.year,
            pages: draft.pages,
            language: optional_text(&draft.language),
            ..Default::default()
        };

        self.pool().write_immediate(|conn| {
            if let Some(code) = &isbn {
                let legacy = legacy_isbn10(code);
                for form in std::iter::once(code.as_str()).chain(legacy.as_deref()) {
                    if !mai_db::shelf::edition_ids_by_isbn_conn(conn, form)?.is_empty() {
                        return Err(PortError::Conflict("isbn".into()));
                    }
                }
            }
            if let Some(code) = &doi {
                if !mai_db::shelf::edition_ids_by_doi_conn(conn, code)?.is_empty() {
                    return Err(PortError::Conflict("doi".into()));
                }
            }
            mai_db::books::register_edition_tx(conn, title, &patch)
        }).map_err(|error| match error {
            PortError::Conflict(which) if which == "doi" => AppError::DuplicateDoi,
            PortError::Conflict(_) => AppError::DuplicateIsbn,
            other => other.into(),
        })
    }
}

/// Busca os dois provedores em paralelo. Somente o termo digitado segue para a rede.
/// Um DOI vai só ao Crossref e, se ele não conhecer, ao DataCite, pelo cliente restrito (HTTPS e lista fechada).
pub fn lookup_books(field: CatalogField, term: &str, google_key: Option<String>) -> Result<LookupResults, AppError> {
    let term = term.trim();
    if term.is_empty() || term.chars().count() > 200 || term.chars().any(char::is_control) {
        return Err(AppError::BookInput("Informe um termo de busca de até 200 caracteres."));
    }
    if field == CatalogField::Doi {
        let doi = doi_input(term)?;
        let config = ProviderConfig { strict: true, ..ProviderConfig::default() };
        return lookup_doi(&config, &doi);
    }
    let isbn = if field == CatalogField::Isbn {
        Some(catalogue_isbn(term).ok_or(AppError::BookInput("Informe um ISBN de 10 ou 13 dígitos válido."))?)
    } else {
        None
    };
    let term = isbn.as_deref().unwrap_or(term);
    // Sem chave, o Google Books fica de fora, como na importação: a cota sem chave responde 429 quase o dia
    // todo, e a recusa dele somada a um Open Library lento virava "busca indisponível" (QA F8).
    let google_key = google_key.filter(|key| !key.trim().is_empty());
    let with_google = google_key.is_some();
    // Com ISBN, o Open Library faz até três pedidos (busca, edição e obra).
    let config = ProviderConfig { google_books_key: google_key, timeout: Duration::from_secs(10), ..ProviderConfig::default() };
    let mut open = config.openlibrary();
    let mut google = config.google_books();
    // A leitora pode tentar de novo pelo botão. Uma consulta não prende o formulário em tentativas.
    open.retry_config.max_retries = 0;
    google.retry_config.max_retries = 0;
    let (open, google) = std::thread::scope(|scope| {
        let open = scope.spawn(|| open.search_catalog(field, term));
        let google = with_google.then(|| google.search_catalog(field, term).ok());
        (open.join().ok().and_then(Result::ok), google)
    });
    match google {
        Some(google) => combine_matches(open, google, isbn.as_deref()),
        None => match open {
            Some(open) => combine_matches(Some(open), Some(Vec::new()), isbn.as_deref()),
            None => Err(AppError::CatalogLookup),
        },
    }
}

/// Crossref primeiro; sem resposta útil dele, DataCite (que também cobre os DOIs do arXiv).
fn lookup_doi(config: &ProviderConfig, doi: &str) -> Result<LookupResults, AppError> {
    let local = LocalMetadata {
        title: None,
        authors: Vec::new(),
        identifiers: vec![format!("{DOI_PREFIX}{doi}")],
        language: None,
        year: None,
        pages: None,
    };
    let crossref = config.crossref().search(&local);
    if let Ok(found) = &crossref {
        if !found.is_empty() {
            return Ok(scholarly_results(found.clone(), doi, "Crossref"));
        }
    }
    match (crossref, config.datacite().search(&local)) {
        (_, Ok(found)) if !found.is_empty() => Ok(scholarly_results(found, doi, "DataCite")),
        (Err(_), Err(_)) => Err(AppError::CatalogLookup),
        (crossref, datacite) => Ok(LookupResults { books: Vec::new(), partial: crossref.is_err() || datacite.is_err() }),
    }
}

/// O texto do provedor chega limpo e nos limites do formulário, para o cadastro não recusá-lo.
fn scholarly_results(found: Vec<Candidate>, doi: &str, source: &'static str) -> LookupResults {
    let clean = |text: Option<String>, max: usize| text.map(|t| clean_remote(&t, max, false)).unwrap_or_default();
    let books = found.into_iter().filter_map(|candidate| {
        let title = optional_text(&clean(candidate.title, 400))?;
        let draft = BookDraft {
            title,
            authors: candidate.authors.into_iter().map(|name| clean(Some(name), 400))
                .filter(|name| !name.is_empty()).take(50).collect(),
            isbn: candidate.ids.get("ISBN13").and_then(|value| catalogue_isbn(value)).unwrap_or_default(),
            doi: candidate.ids.get("DOI").cloned().unwrap_or_else(|| doi.to_owned()),
            publisher: clean(candidate.publisher, 200),
            year: candidate.year.filter(|year| (1..=9999).contains(year)),
            pages: candidate.pages.filter(|pages| *pages > 0),
            language: clean(candidate.language, 32),
        };
        Some(BookMatch { draft, cover_url: None, source })
    }).collect();
    LookupResults { books, partial: false }
}

fn combine_matches(open: Option<Vec<Candidate>>, google: Option<Vec<Candidate>>, isbn: Option<&str>) -> Result<LookupResults, AppError> {
    if open.is_none() && google.is_none() {
        return Err(AppError::CatalogLookup);
    }
    let partial = open.is_none() || google.is_none();
    let books = google.into_iter().flatten().filter_map(|c| book_match(c, isbn, true))
        .chain(open.into_iter().flatten().filter_map(|c| book_match(c, isbn, false)))
        .collect();
    Ok(LookupResults { books, partial })
}

fn book_match(candidate: Candidate, isbn: Option<&str>, is_google: bool) -> Option<BookMatch> {
    let title = optional_text(candidate.title.as_deref()?)?;
    // Na busca por título ou autor, o Open Library devolve a obra com as editoras de todas as edições: só o ano
    // (da primeira publicação, como na importação) é da obra. Com o ISBN, a editora, as páginas e o idioma vêm
    // da ficha daquela edição.
    let mut draft = BookDraft {
        title,
        authors: candidate.authors,
        isbn: isbn.unwrap_or_default().to_owned(),
        ..Default::default()
    };
    draft.year = candidate.year.filter(|year| (1..=9999).contains(year));
    if is_google || isbn.is_some() {
        draft.publisher = candidate.publisher.unwrap_or_default();
        draft.pages = candidate.pages.filter(|pages| *pages > 0);
        draft.language = candidate.language.unwrap_or_default();
    }
    if is_google && isbn.is_none() {
        draft.isbn = ["ISBN13", "ISBN10"].into_iter()
            .filter_map(|key| candidate.ids.get(key))
            .find_map(|value| catalogue_isbn(value)).unwrap_or_default();
    }
    Some(BookMatch { draft, cover_url: candidate.cover_url, source: if is_google { "Google Books" } else { "Open Library" } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mai_core::reading::ReadingStatus;

    #[test]
    fn registers_a_searchable_edition_without_a_file_and_rejects_the_same_isbn() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = crate::AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let id = library.register_book(BookDraft {
            title: "  Biblioteca de Babel  ".into(),
            authors: vec!["Jorge Luis Borges".into()],
            isbn: "0441569595".into(),
            pages: Some(20),
            ..Default::default()
        }).unwrap();
        let detail = library.detail(id).unwrap();
        assert_eq!(detail.title, "Biblioteca de Babel");
        assert_eq!(detail.authors, ["Jorge Luis Borges"]);
        assert_eq!(detail.pages, Some(20));
        assert!(detail.files.is_empty());
        assert_eq!(library.search("Borges").unwrap(), [id].into());
        assert_eq!(library.search("0441569595").unwrap(), [id].into());
        assert_eq!(library.search("9780441569595").unwrap(), [id].into());
        assert_eq!(library.register_book(BookDraft {
            title: "Outra tentativa".into(), isbn: "978-0-441-56959-5".into(), ..Default::default()
        }), Err(AppError::DuplicateIsbn));
        assert!(matches!(library.register_book(BookDraft {
            title: "Outro livro".into(), isbn: "texto0441569595".into(), ..Default::default()
        }), Err(AppError::BookInput(_))));
        let article = library.register_book(BookDraft {
            title: "Um artigo".into(), doi: "https://doi.org/10.1000/ABC.1".into(), ..Default::default()
        }).unwrap();
        assert!(library.detail(article).unwrap().identifiers.iter().any(|row| row.scheme == "DOI" && row.value == "10.1000/abc.1"));
        assert_eq!(library.register_book(BookDraft {
            title: "O mesmo artigo".into(), doi: "10.1000/abc.1".into(), ..Default::default()
        }), Err(AppError::DuplicateDoi));
        assert!(matches!(library.register_book(BookDraft {
            title: "DOI ruim".into(), doi: "10.1000/../x".into(), ..Default::default()
        }), Err(AppError::BookInput(_))));
        for bad in [
            BookDraft { title: "t".repeat(401), ..Default::default() },
            BookDraft { title: "linha\nnova".into(), ..Default::default() },
            BookDraft { title: "nulo\0".into(), ..Default::default() },
            BookDraft { title: "Ok".into(), authors: vec!["a".repeat(401)], ..Default::default() },
            BookDraft { title: "Ok".into(), publisher: "p".repeat(201), ..Default::default() },
        ] {
            assert!(matches!(library.register_book(bad), Err(AppError::BookInput(_))));
        }
        let (snapshot, statuses) = library.snapshot_with_reading_statuses().unwrap();
        // O livro e o artigo cadastrado por DOI.
        assert_eq!(snapshot.books.len(), 2);
        assert_eq!(snapshot.stats.work_count, 2);
        assert_eq!(statuses.get(&id), Some(&ReadingStatus::WantToRead));
    }

    #[tokio::test]
    async fn a_doi_unknown_to_crossref_is_looked_up_in_datacite_and_cleaned_for_the_form() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/works/10.48550%2Farxiv.1706.03762"))
            .respond_with(ResponseTemplate::new(404)).expect(1).mount(&server).await;
        Mock::given(method("GET")).and(path("/dois/10.48550%2Farxiv.1706.03762"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {"attributes": {
                "doi": "10.48550/arxiv.1706.03762", "titles": [{"title": "Attention\nis all"}],
                "creators": [{"givenName": "Ashish", "familyName": "Vaswani"}], "publicationYear": 2017,
                "publisher": {"name": "arXiv"}
            }}}))).expect(1).mount(&server).await;
        let config = ProviderConfig {
            crossref_base_url: format!("{}/works", server.uri()),
            datacite_base_url: format!("{}/dois", server.uri()),
            ..ProviderConfig::default()
        };
        let found = tokio::task::spawn_blocking(move || lookup_doi(&config, "10.48550/arxiv.1706.03762"))
            .await.unwrap().unwrap();
        let book = &found.books[0];
        assert_eq!((book.source, book.draft.title.as_str(), book.draft.year), ("DataCite", "Attention is all", Some(2017)));
        assert_eq!((book.draft.doi.as_str(), book.draft.authors.as_slice()), ("10.48550/arxiv.1706.03762", &["Ashish Vaswani".to_string()][..]));
        assert!(checked_draft(&book.draft).is_ok());
    }

    #[test]
    fn a_failing_provider_preserves_successful_results_and_differs_from_no_results() {
        assert!(combine_matches(Some(vec![]), None, None).unwrap().partial);
        assert!(!combine_matches(Some(vec![]), Some(vec![]), None).unwrap().partial);
        assert!(matches!(combine_matches(None, None, None), Err(AppError::CatalogLookup)));
    }
}
