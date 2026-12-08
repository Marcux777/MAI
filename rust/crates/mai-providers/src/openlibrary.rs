use std::collections::BTreeMap;
use std::time::Duration;

use mai_core::domain::{Candidate, LocalMetadata};
use mai_core::ids::isbn_of;
use mai_core::ports::{MetadataProvider, PortError};
use serde_json::Value;

use crate::http::{get_json_with_retry, HttpRetryConfig};
use crate::CatalogField;
use crate::parsing::{
    add_identifier_str, as_string_list, coerce_float, coerce_int, extract_isbn_from_list,
    extract_series, infer_series_from_title, merge_categories, normalize_openlibrary_key,
    openlibrary_cover_url, parse_page_count,
};

pub type RatingSummary = (Option<f64>, Option<i64>);

#[derive(Debug, Clone)]
pub struct OpenLibraryProvider {
    pub base_url: String,
    pub retry_config: HttpRetryConfig,
}

impl OpenLibraryProvider {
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

    pub fn get_by_isbn(&self, isbn: &str) -> Result<Option<Candidate>, PortError> {
        let url = format!("{}/search.json", self.base_url);
        let query = vec![
            ("q".to_string(), format!("isbn:{isbn}")),
            ("limit".to_string(), "1".to_string()),
        ];
        let Some(data) = get_json_with_retry(url, query, self.retry_config.clone())? else {
            return Ok(None);
        };
        let docs = data.get("docs").and_then(|v| v.as_array());
        let Some(doc) = docs.and_then(|d| d.first()) else {
            return Ok(None);
        };
        let mut candidate = doc_to_candidate(doc, Some(isbn));
        // A busca devolve a obra; a editora e as páginas certas estão na ficha da edição deste ISBN. Se a
        // ficha falhar, fica o que a busca trouxe.
        if let Ok(Some(edition)) = self.edition_by_isbn(isbn) {
            apply_edition(&mut candidate, &edition);
            // A sinopse fica na ficha da edição ou, mais comum, na da obra.
            let description = text_of(edition.get("description")).or_else(|| {
                let work = edition.get("works")?.as_array()?.first()?.get("key")?.as_str()?;
                self.work(work).ok().flatten().and_then(|work| text_of(work.get("description")))
            });
            if let Some(description) = description {
                set_payload_description(&mut candidate, description);
            }
        }
        Ok(Some(candidate))
    }

    /// A ficha da obra (`/works/OL…W.json`). A chave vem do catálogo: só passa no formato esperado.
    fn work(&self, key: &str) -> Result<Option<Value>, PortError> {
        let id = key.strip_prefix("/works/").unwrap_or_default();
        let valid = id.len() > 3
            && id.starts_with("OL")
            && id.ends_with('W')
            && id[2..id.len() - 1].bytes().all(|b| b.is_ascii_digit());
        if !valid {
            return Ok(None);
        }
        let url = format!("{}/works/{id}.json", self.base_url);
        get_json_with_retry(url, Vec::new(), self.retry_config.clone())
    }

    /// A ficha da edição (`/isbn/{isbn}.json`, que redireciona para `/books/OL…M.json`).
    fn edition_by_isbn(&self, isbn: &str) -> Result<Option<Value>, PortError> {
        let url = format!("{}/isbn/{}.json", self.base_url, isbn.trim());
        get_json_with_retry(url, Vec::new(), self.retry_config.clone())
    }

    pub fn search_query(&self, query_text: &str) -> Result<Vec<Candidate>, PortError> {
        self.search_parameter("q", query_text)
    }

    pub fn search_catalog(&self, field: CatalogField, text: &str) -> Result<Vec<Candidate>, PortError> {
        match field {
            CatalogField::Title => self.search_parameter("title", text),
            CatalogField::Author => self.search_parameter("author", text),
            CatalogField::Isbn => Ok(self.get_by_isbn(text)?.into_iter().collect()),
            CatalogField::Doi => Ok(Vec::new()),
        }
    }

    fn search_parameter(&self, key: &str, query_text: &str) -> Result<Vec<Candidate>, PortError> {
        let url = format!("{}/search.json", self.base_url);
        let query = vec![
            (key.to_string(), query_text.to_string()),
            ("limit".to_string(), "5".to_string()),
        ];
        let Some(data) = get_json_with_retry(url, query, self.retry_config.clone())? else {
            return Ok(Vec::new());
        };
        let Some(docs) = data.get("docs").and_then(|v| v.as_array()) else {
            return Ok(Vec::new());
        };
        Ok(docs
            .iter()
            .take(5)
            .map(|doc| doc_to_candidate(doc, None))
            .collect())
    }

    pub fn fetch_rating(&self, olid: &str) -> Result<Option<RatingSummary>, PortError> {
        if olid.trim().is_empty() {
            return Ok(None);
        }
        let url = format!("{}/works/{}/ratings.json", self.base_url, olid.trim());
        let mut cfg = self.retry_config.clone();
        cfg.timeout = cfg.timeout.min(Duration::from_secs(8));

        let Some(data) = get_json_with_retry(url, Vec::new(), cfg)? else {
            return Ok(None);
        };
        let summary = data.get("summary").and_then(|v| v.as_object());
        let average = coerce_float(
            summary
                .and_then(|s| s.get("average").or_else(|| s.get("avg")))
                .or_else(|| data.get("average")),
        );
        let count = coerce_int(
            summary
                .and_then(|s| {
                    s.get("count")
                        .or_else(|| s.get("ratings_count"))
                        .or_else(|| s.get("total"))
                })
                .or_else(|| data.get("count"))
                .or_else(|| data.get("ratings_count")),
        );
        if average.is_none() && count.is_none() {
            Ok(None)
        } else {
            Ok(Some((average, count)))
        }
    }
}

impl MetadataProvider for OpenLibraryProvider {
    fn name(&self) -> &'static str {
        "openlibrary"
    }

    fn search(&self, local: &LocalMetadata) -> Result<Vec<Candidate>, PortError> {
        if let Some(isbn) = isbn_of(&local.identifiers) {
            if let Some(cand) = self.get_by_isbn(&isbn)? {
                return Ok(vec![cand]);
            }
        }
        let title = local.title.as_deref().map(str::trim).filter(|t| !t.is_empty());
        let author = local.authors.first().map(|a| a.trim()).filter(|a| !a.is_empty());
        let both = match (title, author) {
            (Some(title), Some(author)) => format!("{title} {author}"),
            (Some(only), None) | (None, Some(only)) => return self.search_query(only),
            (None, None) => return Ok(Vec::new()),
        };
        let found = self.search_query(&both)?;
        // O Open Library exige todas as palavras: um autor diferente do registro (comum em PDF) zera a
        // busca. Sem resultado, tenta só o título, que já tinha saído no pedido anterior.
        match (found.is_empty(), title) {
            (true, Some(title)) => self.search_query(title),
            _ => Ok(found),
        }
    }
}

/// Editora e páginas da ficha da edição. A editora é a primeira da lista da própria edição.
fn apply_edition(candidate: &mut Candidate, edition: &Value) {
    let publisher = edition
        .get("publishers")
        .and_then(Value::as_array)
        .and_then(|list| list.iter().filter_map(Value::as_str).map(str::trim).find(|v| !v.is_empty()));
    if let Some(publisher) = publisher {
        candidate.publisher = Some(publisher.to_string());
    }
    if let Some(pages) = parse_page_count(edition.get("number_of_pages")) {
        candidate.pages = Some(pages);
    }
    let languages: Vec<Value> = edition
        .get("languages")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| item.get("key")?.as_str()?.strip_prefix("/languages/"))
                .map(|code| Value::String(code.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if let Some(language) = only_value(Some(&Value::Array(languages))) {
        candidate.language = Some(short_language(&language));
    }
}

/// O texto de uma descrição do Open Library: uma string ou `{"type": "/type/text", "value": "..."}`.
fn text_of(value: Option<&Value>) -> Option<String> {
    let value = value?;
    let text = value.as_str().or_else(|| value.get("value")?.as_str())?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// O `Candidate` não tem campo para a sinopse: ela vai no payload, de onde `candidate_description` a lê.
fn set_payload_description(candidate: &mut Candidate, description: String) {
    let mut payload: Value = candidate
        .payload_json
        .as_deref()
        .and_then(|json| serde_json::from_str(json).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Default::default()));
    payload["description"] = Value::String(description);
    candidate.payload_json = serde_json::to_string(&payload).ok();
}

/// O Open Library usa os códigos de três letras (MARC, ISO 639-2/B); o resto do acervo usa os de duas
/// (ISO 639-1), como o Google Books. Um código fora da tabela fica como veio.
fn short_language(code: &str) -> String {
    let code = code.trim().to_ascii_lowercase();
    let short = match code.as_str() {
        "eng" => "en",
        "por" => "pt",
        "spa" => "es",
        "fre" | "fra" => "fr",
        "ger" | "deu" => "de",
        "ita" => "it",
        "dut" | "nld" => "nl",
        "rus" => "ru",
        "jpn" => "ja",
        "chi" | "zho" => "zh",
        "kor" => "ko",
        "ara" => "ar",
        "lat" => "la",
        "gre" | "ell" => "el",
        "pol" => "pl",
        "swe" => "sv",
        "dan" => "da",
        "nor" => "no",
        "fin" => "fi",
        "cat" => "ca",
        "cze" | "ces" => "cs",
        "hun" => "hu",
        "tur" => "tr",
        "heb" => "he",
        "hin" => "hi",
        _ => return code,
    };
    short.to_string()
}

/// O único valor distinto de uma lista de textos; `None` se a lista tem zero ou mais de um.
fn only_value(list: Option<&Value>) -> Option<String> {
    let mut values = list?.as_array()?.iter().filter_map(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
    let first = values.next()?;
    values.all(|v| v.eq_ignore_ascii_case(first)).then(|| first.to_string())
}

fn doc_to_candidate(doc: &Value, isbn_hint: Option<&str>) -> Candidate {
    let mut ids = BTreeMap::new();
    if let Some(isbn) = isbn_hint {
        add_identifier_str(&mut ids, Some("ISBN13"), Some(isbn));
    }
    // A lista `isbn` da busca junta as edições da obra: o primeiro é de uma edição qualquer. Com o ISBN
    // pedido, vale só ele; sem ele, só uma lista de um único livro.
    if isbn_hint.is_none() {
        ids.extend(extract_isbn_from_list(doc.get("isbn")));
    }

    add_identifier_str(
        &mut ids,
        Some("OLID"),
        normalize_openlibrary_key(doc.get("edition_key")).as_deref(),
    );
    add_identifier_str(
        &mut ids,
        Some("OLID"),
        normalize_openlibrary_key(doc.get("cover_edition_key")).as_deref(),
    );
    add_identifier_str(
        &mut ids,
        Some("OLWORK"),
        normalize_openlibrary_key(doc.get("work_key")).as_deref(),
    );
    add_identifier_str(
        &mut ids,
        Some("OLWORK"),
        normalize_openlibrary_key(doc.get("key")).as_deref(),
    );
    crate::parsing::add_identifier(&mut ids, Some("LIBRARYTHING"), doc.get("id_librarything"));
    crate::parsing::add_identifier(&mut ids, Some("OCLC"), doc.get("oclc"));
    crate::parsing::add_identifier(&mut ids, Some("LCCN"), doc.get("lccn"));
    crate::parsing::add_identifier(&mut ids, Some("DOI"), doc.get("doi"));

    let title = doc
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let authors = as_string_list(doc.get("author_name"));
    let year = doc
        .get("first_publish_year")
        .and_then(|v| v.as_i64())
        .map(|y| y as i32);
    let pages = parse_page_count(
        doc.get("number_of_pages_median")
            .or_else(|| doc.get("number_of_pages")),
    );
    // A busca do Open Library devolve a obra com as editoras e idiomas de todas as edições: o primeiro
    // da lista é de uma edição qualquer (Dom Casmurro saía em inglês). Só entra quando há um só.
    let publisher = only_value(doc.get("publisher"));
    let language = only_value(doc.get("language")).map(|code| short_language(&code));

    let categories = merge_categories(&[
        as_string_list(doc.get("subject")),
        as_string_list(doc.get("subject_facet")),
        as_string_list(doc.get("subject_key")),
    ]);

    let (mut series, mut series_position) =
        extract_series(doc.get("series").or_else(|| doc.get("series_name")));
    if series.is_none() {
        (series, series_position) = infer_series_from_title(title.as_deref());
    }

    let cover_url = openlibrary_cover_url(&ids);

    Candidate {
        source: "openlibrary".to_string(),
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
        payload_json: serde_json::to_string(doc).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// QA F2, F3 e F9: a busca agrega as editoras da obra; com o ISBN, a editora, as páginas e o idioma vêm da
    /// ficha da edição, e a sinopse, da ficha da obra. Sem a ficha, fica o resultado da busca. O idioma sai com
    /// duas letras.
    #[tokio::test]
    async fn isbn_lookup_takes_publisher_and_pages_from_the_edition_record() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/search.json")).and(query_param("q", "isbn:9780132350884"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"docs":[{
                "title":"Clean Code","publisher":["Prentice Hall","Pearson"],"number_of_pages_median":431}]})))
            .mount(&server).await;
        Mock::given(method("GET")).and(path("/isbn/9780132350884.json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "publishers":["Prentice Hall"],"number_of_pages":464,
                "languages":[{"key":"/languages/eng"}],"works":[{"key":"/works/OL123W"}]})))
            .mount(&server).await;
        Mock::given(method("GET")).and(path("/works/OL123W.json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "description":{"type":"/type/text","value":"Um guia de código limpo."}})))
            .mount(&server).await;
        Mock::given(method("GET")).and(path("/search.json")).and(query_param("q", "isbn:9781449373320"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"docs":[{
                "title":"DDIA","publisher":["O'Reilly"],"number_of_pages_median":590,"language":["eng"]}]})))
            .mount(&server).await;
        let provider = OpenLibraryProvider::new(server.uri(), Duration::from_secs(5));
        let (with_edition, without) = tokio::task::spawn_blocking(move || {
            (provider.get_by_isbn("9780132350884").unwrap().unwrap(), provider.get_by_isbn("9781449373320").unwrap().unwrap())
        })
        .await
        .unwrap();
        assert_eq!((with_edition.publisher.as_deref(), with_edition.pages), (Some("Prentice Hall"), Some(464)));
        assert_eq!((without.publisher.as_deref(), without.pages), (Some("O'Reilly"), Some(590)));
        assert_eq!((with_edition.language.as_deref(), without.language.as_deref()), (Some("en"), Some("en")));
        assert_eq!(crate::candidate_description(&with_edition).as_deref(), Some("Um guia de código limpo."));
        assert_eq!(crate::candidate_description(&without), None);
    }
}
