//! Busca automática de metadados (SPEC-META): os livros pendentes, um de cada vez. A rede corre sem
//! a trava das operações; só a gravação a toma, e confere de novo o livro antes de escrever.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use mai_core::domain::LocalMetadata;
use mai_core::ids::{ARXIV_PREFIX, DOI_PREFIX};
use mai_core::matching::{is_provisional_title, UNKNOWN_AUTHOR, UNTITLED};
use mai_core::ports::{FileExtractor, MetadataProvider, PortError};
use mai_core::text::clean_remote;
use mai_db::identify::{pending_book_conn, pending_editions_conn, record_search_tx, PendingBook, SearchResult};
use mai_providers::{candidate_description, is_busy};
use mai_runtime::ingest::{extract_in_roots, normalize_categories};
use mai_runtime::lookup::{search_catalogs, SearchGate, SearchQuery};

use crate::{AppError, Library};

/// M2: três falhas seguidas param o provedor.
const MAX_FAILURES: u32 = 3;
const STOPPED: u32 = u32::MAX;
const MAX_DESCRIPTION_CHARS: usize = 8000;
/// Na pasta do acervo: os livros que estavam sendo lidos quando o app caiu.
const READING_FILE: &str = "metadata-reading";

/// O que vale até o app fechar: o modo online, o "Parar" e os provedores parados.
pub struct EnrichSession {
    online: Arc<AtomicBool>,
    halted: AtomicBool,
    failures: Mutex<HashMap<String, u32>>,
    reading: Mutex<Reading>,
}

/// O marcador de leitura em aberto, para que fechar o app não pareça uma queda.
#[derive(Default)]
struct Reading {
    closing: bool,
    current: Option<(PathBuf, i64)>,
}

impl Reading {
    fn clear(&mut self) {
        if let Some((file, id)) = self.current.take() {
            let mut ids = reading_ids(&file);
            ids.remove(&id);
            write_ids(&file, &ids);
        }
    }
}

impl EnrichSession {
    pub fn new(online: bool) -> Self {
        Self {
            online: Arc::new(AtomicBool::new(online)),
            halted: AtomicBool::new(false),
            failures: Mutex::default(),
            reading: Mutex::default(),
        }
    }

    /// O app está fechando: a leitura em curso deixa de estar marcada e nenhuma outra começa.
    pub fn shut_down(&self) {
        let mut reading = self.reading.lock().unwrap_or_else(|e| e.into_inner());
        reading.closing = true;
        reading.clear();
        self.halt();
    }

    /// Marca o livro antes de abrir o arquivo. `false` se o app já está fechando.
    fn begin_reading(&self, file: PathBuf, id: i64) -> bool {
        let mut reading = self.reading.lock().unwrap_or_else(|e| e.into_inner());
        if reading.closing {
            return false;
        }
        let mut ids = reading_ids(&file);
        ids.insert(id);
        write_ids(&file, &ids);
        reading.current = Some((file, id));
        true
    }

    fn end_reading(&self) {
        self.reading.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// A chave que o cliente de metadados confere antes de cada pedido.
    pub fn online_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.online)
    }

    pub fn set_online(&self, on: bool) {
        self.online.store(on, Ordering::SeqCst);
    }

    pub fn online(&self) -> bool {
        self.online.load(Ordering::SeqCst)
    }

    /// "Parar": vale até a próxima abertura.
    pub fn halt(&self) {
        self.halted.store(true, Ordering::SeqCst);
    }

    pub fn halted(&self) -> bool {
        self.halted.load(Ordering::SeqCst)
    }
}

impl SearchGate for EnrichSession {
    fn allows(&self, provider: &str) -> bool {
        let failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        self.online() && failures.get(provider).is_none_or(|count| *count < MAX_FAILURES)
    }

    fn report(&self, provider: &str, failure: Option<&PortError>) {
        let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let count = failures.entry(provider.to_string()).or_default();
        *count = match failure {
            _ if *count == STOPPED => STOPPED,
            None => 0,
            Some(error) if is_busy(error) => STOPPED,
            Some(_) => count.saturating_add(1),
        };
    }
}

fn reading_ids(file: &Path) -> BTreeSet<i64> {
    fs::read_to_string(file).unwrap_or_default().lines().filter_map(|l| l.parse().ok()).collect()
}

fn write_ids(file: &Path, ids: &BTreeSet<i64>) {
    // Sem o marcador a busca segue: ele só evita repetir uma queda.
    let _ = if ids.is_empty() {
        fs::remove_file(file)
    } else {
        fs::write(file, ids.iter().map(|id| format!("{id}\n")).collect::<String>())
    };
}

impl Library {
    fn reading_file(&self) -> PathBuf {
        self.config.db_path.with_file_name(READING_FILE)
    }

    /// Os livros a buscar, os mais recentes primeiro, menos os que derrubaram o app numa leitura.
    pub fn pending_metadata(&self) -> Result<Vec<i64>, AppError> {
        let crashed = reading_ids(&self.reading_file());
        let mut ids = self.pool().read(pending_editions_conn)?;
        ids.retain(|id| !crashed.contains(id));
        Ok(ids)
    }

    /// Um lote. `keep_going`, o "Parar" e o modo online são conferidos antes de cada livro.
    /// Devolve quantos livros do lote foram tratados.
    pub fn enrich_books(
        &self,
        ids: &[i64],
        extractor: &dyn FileExtractor,
        providers: &[&dyn MetadataProvider],
        session: &EnrichSession,
        keep_going: &dyn Fn() -> bool,
        progress: &dyn Fn(),
    ) -> usize {
        let mut handled = 0;
        for &id in ids {
            if !keep_going() || session.halted() || !session.online() {
                break;
            }
            // A falha de um livro não para os outros: ele segue pendente.
            let _ = self.enrich_book(id, extractor, providers, session);
            handled += 1;
            progress();
        }
        handled
    }

    fn enrich_book(
        &self,
        edition_id: i64,
        extractor: &dyn FileExtractor,
        providers: &[&dyn MetadataProvider],
        session: &EnrichSession,
    ) -> Result<(), AppError> {
        let Some(book) = self.pool().read(|conn| pending_book_conn(conn, edition_id))? else {
            return Ok(());
        };
        let path = book.file_path.as_deref().map(PathBuf::from);
        let extracted = match &path {
            None => None,
            Some(path) => {
                let roots: Vec<PathBuf> =
                    self.roots.source_roots.iter().chain(&self.roots.organizer_roots).cloned().collect();
                // Se a leitura derrubar o processo, a marca fica e o livro é pulado depois.
                if !session.begin_reading(self.reading_file(), edition_id) {
                    return Ok(());
                }
                let read = extract_in_roots(&roots, path, extractor);
                session.end_reading();
                // Arquivo sumido ou movido: falha passageira deste livro. Ilegível: só o banco.
                read.map_err(|_| AppError::NotFound)?.ok()
            }
        };

        let stem = path.as_deref().and_then(Path::file_stem).and_then(|s| s.to_str());
        let title = searchable_title(&book, extracted.as_ref().and_then(|m| m.title.as_deref()), stem);
        let known = |authors: &[String]| -> Vec<String> {
            authors.iter().filter(|a| !a.trim().is_empty() && *a != UNKNOWN_AUTHOR).cloned().collect()
        };
        let mut authors = known(&book.authors);
        let mut identifiers: Vec<String> = book
            .identifiers
            .iter()
            .filter_map(|(scheme, value)| match scheme.to_ascii_uppercase().as_str() {
                "DOI" => Some(format!("{DOI_PREFIX}{value}")),
                "ARXIV" => Some(format!("{ARXIV_PREFIX}{value}")),
                "ISBN" | "ISBN13" | "ISBN10" => Some(value.clone()),
                _ => None,
            })
            .collect();
        if let Some(meta) = &extracted {
            if authors.is_empty() {
                authors = known(&meta.authors);
            }
            identifiers.extend(meta.identifiers.iter().cloned());
        }
        let local = LocalMetadata {
            title,
            authors,
            identifiers,
            language: book.language.clone(),
            year: book.year,
            pages: None,
        };
        let query = SearchQuery {
            local: &local,
            provisional_title: local.title.is_none(),
            send_title: local.title.is_some(),
            is_pdf: path.as_deref().and_then(Path::extension).is_some_and(|e| e.eq_ignore_ascii_case("pdf")),
        };
        let found = search_catalogs(providers, &query, session);
        let chosen = found.outcome.chosen.as_ref();
        let description = chosen
            .and_then(candidate_description)
            .map(|text| clean_remote(&text, MAX_DESCRIPTION_CHARS, true))
            .filter(|text| !text.is_empty());
        let tags = chosen.map(|c| normalize_categories(&c.categories)).unwrap_or_default();
        let result = SearchResult {
            ranked: &found.outcome.ranked,
            chosen,
            top_score: found.outcome.top_score,
            complete: found.complete,
            description: description.as_deref(),
            tags: &tags,
            file_stem: stem,
        };
        let _guard = self.op_lock.acquire_blocking();
        self.pool().write_immediate(|conn| record_search_tx(conn, edition_id, &book.stamp, &result))?;
        Ok(())
    }
}

/// M10 e D8: o título que pode sair da máquina. Um título que é só o nome do arquivo não sai na
/// passada automática, a menos que a pessoa tenha editado os dados da obra (`work.updated_at`);
/// nota, status de leitura e capa não contam.
fn searchable_title(book: &PendingBook, from_file: Option<&str>, stem: Option<&str>) -> Option<String> {
    let mine = book.title.trim();
    if !is_provisional_title(mine, stem) {
        return Some(mine.to_string());
    }
    if let Some(title) = from_file.filter(|t| !is_provisional_title(t, stem)) {
        return Some(title.trim().to_string());
    }
    let edited = book.stamp.1.is_some();
    (edited && !mine.is_empty() && mine != UNTITLED).then(|| mine.to_string())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::os::unix::fs::DirBuilderExt;

    use mai_core::domain::{BookPatch, ExtractedMetadata};
    use mai_providers::ProviderConfig;
    use serde_json::json;
    use wiremock::matchers::{method, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::{AppDirs, BookDraft};

    struct NoMetadata;

    impl FileExtractor for NoMetadata {
        fn extract(&self, path: &str) -> Result<ExtractedMetadata, PortError> {
            Ok(ExtractedMetadata {
                title: Path::new(path).file_stem().and_then(|s| s.to_str()).map(str::to_string),
                authors: Vec::new(),
                identifiers: Vec::new(),
                language: None,
                year: None,
                pages: None,
                format: None,
                drm: false,
            })
        }

        fn extract_pinned(&self, path: &str, _: std::os::fd::BorrowedFd<'_>) -> Result<ExtractedMetadata, PortError> {
            self.extract(path)
        }
    }

    fn library() -> (tempfile::TempDir, Library) {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        (tmp, library)
    }

    fn book(library: &Library, title: &str, isbn: &str) -> i64 {
        library
            .register_book(BookDraft { title: title.into(), authors: vec!["Ana Souza".into()], isbn: isbn.into(), ..Default::default() })
            .unwrap()
    }

    fn row(library: &Library, id: i64) -> (String, Option<String>, Option<String>) {
        library
            .pool()
            .read(|conn| {
                conn.query_row(
                    "SELECT e.title, e.publisher, ir.chosen_provider FROM edition e
                     LEFT JOIN identify_result ir ON ir.edition_id = e.id WHERE e.id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|e| PortError::Storage(e.to_string()))
            })
            .unwrap()
    }

    fn sql(library: &Library, statements: &str) {
        library
            .pool()
            .write_immediate(|conn| conn.execute_batch(statements).map_err(|e| PortError::Storage(e.to_string())))
            .unwrap();
    }

    /// Roda uma passada inteira, numa sessão nova, contra o servidor local.
    async fn pass(library: Library, server: &MockServer, online: bool, stop_after: Option<usize>) -> (Library, usize) {
        let uri = server.uri();
        let before = server.received_requests().await.unwrap().len();
        let library = tokio::task::spawn_blocking(move || {
            let config = ProviderConfig { openlibrary_base_url: uri, ..Default::default() };
            let mut openlibrary = config.openlibrary();
            openlibrary.retry_config.max_retries = 0;
            let providers: [&dyn MetadataProvider; 1] = [&openlibrary];
            let session = EnrichSession::new(online);
            let done = Cell::new(0);
            let ids = library.pending_metadata().unwrap();
            library.enrich_books(&ids, &NoMetadata, &providers, &session, &|| true, &|| {
                done.set(done.get() + 1);
                if stop_after == Some(done.get()) {
                    session.halt();
                }
            });
            library
        })
        .await
        .unwrap();
        let asked = server.received_requests().await.unwrap().len() - before;
        (library, asked)
    }

    async fn reply(server: &MockServer, query: (&str, &str), response: ResponseTemplate) {
        Mock::given(method("GET")).and(query_param(query.0, query.1)).respond_with(response).mount(server).await;
    }

    fn docs(value: serde_json::Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({ "docs": value }))
    }

    #[tokio::test]
    async fn t4_a_pass_fills_only_the_empty_fields_and_the_next_one_does_not_repeat_it() {
        let server = MockServer::start().await;
        reply(&server, ("q", "isbn:9780306406157"), docs(json!([{"title": "Do Catálogo", "publisher": ["Plenum"]}]))).await;
        reply(&server, ("q", "Sem Nada Ana Souza"), docs(json!([]))).await;
        reply(&server, ("q", "Fora do Ar Ana Souza"), ResponseTemplate::new(503)).await;
        // Mesmo título, autora diferente e ano ausente: cai na faixa de revisão.
        reply(&server, ("q", "Quase Igual Ana Souza"), docs(json!([
            {"title": "Quase Igual", "author_name": ["Ana Sousa"], "publisher": ["X"]}
        ]))).await;
        let (_tmp, library) = library();
        // O mais antigo fica por último: depois do 503 o provedor para até a próxima abertura.
        let down = book(&library, "Fora do Ar", "");
        let empty = book(&library, "Sem Nada", "");
        sql(&library, &format!("INSERT INTO identify_result(edition_id, auto_accepted, top_score, candidates_json) VALUES ({empty}, 0, 0, '[]')"));
        let review = book(&library, "Quase Igual", "");
        let edited = book(&library, "Antes", "9780306406157");
        library
            .pool()
            .write_immediate(|conn| {
                mai_db::books::update_edition_tx(conn, edited, &BookPatch { title: Some("Meu Título".into()), ..Default::default() })
            })
            .unwrap();

        let (library, asked) = pass(library, &server, false, None).await;
        assert_eq!(asked, 0, "offline não pede nada");

        let (library, _) = pass(library, &server, true, None).await;
        assert_eq!(row(&library, edited), ("Meu Título".into(), Some("Plenum".into()), Some("openlibrary".into())));
        assert_eq!(row(&library, empty).2.as_deref(), Some("none"));
        assert_eq!(row(&library, down).2, None);
        assert_eq!(row(&library, review), ("Quase Igual".into(), None, None));
        let queue = library.review_queue(10, 0).unwrap();
        assert_eq!(queue.items.iter().map(|e| e.edition_id).collect::<Vec<_>>(), [review]);

        let (library, asked) = pass(library, &server, true, None).await;
        assert_eq!(asked, 1, "só o que falhou é buscado de novo");
        assert_eq!(library.pending_metadata().unwrap(), [down]);
    }

    #[test]
    fn a_busy_provider_or_three_failures_in_a_row_stop_it_for_the_session() {
        let session = EnrichSession::new(true);
        let down = PortError::External("provider failure: network".into());
        for _ in 0..2 {
            session.report("a", Some(&down));
        }
        session.report("a", None);
        for _ in 0..3 {
            assert!(session.allows("a"));
            session.report("a", Some(&down));
        }
        session.report("b", Some(&PortError::External("provider failure: busy".into())));
        session.report("b", None);
        assert!(!session.allows("a") && !session.allows("b") && session.allows("c"));
    }

    #[tokio::test]
    async fn t4_stop_file_name_titles_and_a_crashed_read_leave_books_pending_without_requests() {
        let server = MockServer::start().await;
        let (_tmp, library) = library();
        let first = book(&library, "Primeiro", "");
        let second = book(&library, "Segundo", "");
        reply(&server, ("limit", "5"), docs(json!([]))).await;
        let (library, asked) = pass(library, &server, true, Some(1)).await;
        // Título com autor e, sem resultado, só o título: os dois pedidos são do 1º livro.
        assert_eq!(asked, 2, "Parar depois do 1º livro");
        assert_eq!((row(&library, second).2.as_deref(), row(&library, first).2), (Some("none"), None));

        // D8: título que é só o nome do arquivo não sai na passada automática.
        let source = library.config().uploads_dir.join("relatorio_medico_joao.pdf");
        fs::write(&source, b"%PDF-1.4 conteudo").unwrap();
        let from_file = book(&library, "relatorio medico joao", "");
        sql(&library, &format!(
            "UPDATE work SET updated_at = NULL WHERE id = (SELECT work_id FROM edition WHERE id = {from_file});
             UPDATE edition SET updated_at = NULL WHERE id = {from_file};
             INSERT INTO file(edition_id, path, ext) VALUES ({from_file}, '{}', 'pdf');",
            source.display()
        ));
        // Fechar durante uma leitura não deixa marca; uma queda deixa, e o livro é pulado.
        let closing = EnrichSession::new(true);
        assert!(closing.begin_reading(library.reading_file(), first));
        closing.shut_down();
        assert!(!library.reading_file().exists() && !closing.begin_reading(library.reading_file(), first));
        let crashed = EnrichSession::new(true);
        assert!(crashed.begin_reading(library.reading_file(), first));
        drop(crashed);
        assert_eq!(library.pending_metadata().unwrap(), [from_file]);
        // Dar nota não é confirmar o título.
        library
            .pool()
            .write_immediate(|conn| {
                mai_db::books::update_edition_tx(conn, from_file, &BookPatch { rating: Some(Some(5.0)), ..Default::default() })
            })
            .unwrap();
        let (library, asked) = pass(library, &server, true, None).await;
        assert_eq!(asked, 0);
        assert_eq!(row(&library, from_file).2, None);
        assert_eq!(library.pending_metadata().unwrap(), [from_file]);
    }
}
