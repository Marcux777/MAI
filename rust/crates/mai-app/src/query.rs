//! Consultas e gravações de nota e status de leitura usadas pelas telas.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use mai_core::csl::Kind;
use mai_core::domain::{BookFilter, BookPatch, EditionDetail, LibraryStats};
use mai_core::ports::{BookRepository, TaskStore};
use mai_core::reading::ReadingStatus;
use mai_db::fts::FtsIndexer;
use mai_db::tasks::SqliteTaskStore;
use mai_db::SqliteBookRepository;

use crate::{AppError, Library};
use crate::catalog_entry::{catalogue_isbn, legacy_isbn10};

const PAGE: usize = 5_000;
/// Mesmo padrão da API (`MAI_READING_PAGES_PER_HOUR`); a interface não usa o tempo estimado.
const PAGES_PER_HOUR: f64 = 40.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Book {
    pub id: i64,
    pub title: String,
    pub authors: String,
    pub year: Option<i32>,
    pub pages: Option<i32>,
    pub language: Option<String>,
    pub tags: Vec<String>,
    pub read: bool,
    pub rating: Option<f64>,
    pub cover_path: Option<String>,
    pub has_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    pub id: i64,
    pub name: String,
    pub books: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: i64,
    pub kind: String,
    pub status: String,
    pub created_at: Option<String>,
}

/// Retrato do acervo para as telas. `books` vem do mais recente para o mais antigo.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub books: Vec<Book>,
    pub collections: Vec<Collection>,
    pub stats: LibraryStats,
    pub tasks: Vec<Task>,
    pub db_path: PathBuf,
    pub db_bytes: u64,
}

/// Estado atual por edição, separado do contrato binário de `Snapshot`.
pub type ReadingStatuses = HashMap<i64, ReadingStatus>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadingProgress {
    pub current_page: Option<i32>,
    pub percentage: Option<i32>,
}

pub type ReadingProgresses = HashMap<i64, ReadingProgress>;

#[derive(Debug, Default, Clone)]
pub struct ReadingDates {
    pub start: Option<String>,
    pub finish: Option<String>,
}

pub type EditionDates = HashMap<i64, ReadingDates>;

/// Grupo do tipo CSL por edição, também fora de `Snapshot`; edição ausente é `Kind::Book` (o padrão da coluna).
pub type ItemKinds = HashMap<i64, Kind>;

fn split_tags(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Termos literais com prefixo: o texto do usuário nunca vira sintaxe do FTS.
pub(crate) fn literal_query(text: &str) -> Option<String> {
    let terms: Vec<String> = text
        .split_whitespace()
        .map(|t| t.replace(['"', '\0'], ""))
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .map(|t| format!("\"{t}\"*"))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// Prefixos em título, autor e editora, sem as etiquetas privadas.
pub(crate) fn bibliographic_query(text: &str) -> Result<String, AppError> {
    let terms = literal_query(text).ok_or(AppError::BookInput("Informe termos de busca."))?;
    Ok(format!("{{title authors publisher}} : ({terms})"))
}

fn isbn_digits(text: &str) -> Option<String> {
    if !text.chars().all(|c| c.is_ascii_digit() || matches!(c, '-' | ' ' | 'x' | 'X')) {
        return None;
    }
    let digits: String = text.chars().filter(|c| !matches!(c, '-' | ' ')).collect();
    matches!(digits.len(), 10 | 13).then_some(digits)
}

impl Library {
    pub fn snapshot(&self) -> Result<Snapshot, AppError> {
        self.snapshot_with_reading_statuses().map(|(snapshot, _)| snapshot)
    }

    pub fn snapshot_with_reading_statuses(&self) -> Result<(Snapshot, ReadingStatuses), AppError> {
        self.snapshot_with_reading_progress()
            .map(|(snapshot, statuses, _)| (snapshot, statuses))
    }

    /// O progresso acompanha o status no mesmo lote, sem uma consulta por livro.
    pub fn snapshot_with_reading_progress(&self) -> Result<(Snapshot, ReadingStatuses, ReadingProgresses), AppError> {
        self.snapshot_for_library().map(|(snapshot, statuses, progress, _)| (snapshot, statuses, progress))
    }

    pub fn snapshot_for_library(&self) -> Result<(Snapshot, ReadingStatuses, ReadingProgresses, EditionDates), AppError> {
        let repo = SqliteBookRepository::new(self.pool());
        let mut rows = Vec::new();
        loop {
            let (total, page) = repo.list_books(&BookFilter {
                limit: PAGE,
                offset: rows.len(),
                ..Default::default()
            })?;
            let got = page.len();
            rows.extend(page);
            if got == 0 || rows.len() as i64 >= total {
                break;
            }
        }
        let (extras, pairs, readings) = self.pool().read(|conn| {
            Ok((
                mai_db::shelf::shelf_extras_conn(conn)?,
                mai_db::shelf::collection_pairs_conn(conn)?,
                mai_db::reading::all_readings_conn(conn)?,
            ))
        })?;
        let extras: HashMap<i64, (Option<f64>, Option<String>)> = extras
            .into_iter()
            .map(|(id, rating, cover)| (id, (rating, cover)))
            .collect();
        // A consulta ordena por edição e número: a última entrada de cada edição prevalece.
        let mut statuses = ReadingStatuses::new();
        let mut progresses = ReadingProgresses::new();
        let mut dates = EditionDates::new();
        for reading in readings {
            dates.insert(reading.edition_id, ReadingDates {
                start: reading.started_on,
                finish: reading.finished_on,
            });
            statuses.insert(reading.edition_id, reading.status);
            progresses.insert(reading.edition_id, ReadingProgress {
                current_page: reading.current_page,
                percentage: reading.progress_percentage,
            });
        }
        let books = rows
            .into_iter()
            .map(|row| {
                let (rating, cover_path) = extras.get(&row.edition_id).cloned().unwrap_or_default();
                let status = *statuses.entry(row.edition_id).or_insert_with(|| {
                    ReadingStatus::from_legacy(&row.read_status).unwrap_or(ReadingStatus::WantToRead)
                });
                Book {
                    id: row.edition_id,
                    title: row.title,
                    authors: row.authors,
                    year: row.year,
                    pages: row.pages,
                    language: row.language,
                    tags: split_tags(&row.tags),
                    read: status == ReadingStatus::Read,
                    rating,
                    cover_path,
                    has_file: row.file_path.is_some(),
                }
            })
            .collect();
        let mut members: HashMap<i64, Vec<i64>> = HashMap::new();
        for (collection, edition) in pairs {
            members.entry(collection).or_default().push(edition);
        }
        let collections = repo
            .list_collections()?
            .items
            .into_iter()
            .map(|c| Collection {
                books: members.remove(&c.id).unwrap_or_default(),
                id: c.id,
                name: c.name,
            })
            .collect();
        let tasks = SqliteTaskStore::new(self.pool())
            .list_tasks(20)?
            .into_iter()
            .map(|t| Task {
                id: t.id,
                kind: t.kind,
                status: t.status,
                created_at: t.created_at,
            })
            .collect();
        let db_path = self.config.db_path.clone();
        // Em WAL, parte dos dados ainda está no arquivo lateral.
        let mut wal = db_path.clone().into_os_string();
        wal.push("-wal");
        let db_bytes = [db_path.as_os_str(), wal.as_os_str()]
            .iter()
            .filter_map(|p| std::fs::symlink_metadata(p).ok())
            .map(|m| m.len())
            .sum();
        let snapshot = Snapshot {
            books,
            collections,
            stats: repo.get_library_stats(PAGES_PER_HOUR)?,
            tasks,
            db_path,
            db_bytes,
        };
        Ok((snapshot, statuses, progresses, dates))
    }

    pub fn detail(&self, edition_id: i64) -> Result<EditionDetail, AppError> {
        SqliteBookRepository::new(self.pool())
            .get_detail(edition_id)?
            .ok_or(AppError::NotFound)
    }

    /// Busca por título, autor, série, editora, etiqueta (FTS) ou ISBN.
    pub fn search(&self, text: &str) -> Result<BTreeSet<i64>, AppError> {
        let mut found = BTreeSet::new();
        let query = literal_query(text);
        let isbn = isbn_digits(text.trim());
        self.pool().read(|conn| {
            if let Some(query) = &query {
                found.extend(FtsIndexer::search_edition_ids_conn(conn, query, i32::MAX as usize)?);
            }
            if let Some(isbn) = &isbn {
                found.extend(mai_db::shelf::edition_ids_by_isbn_conn(conn, isbn)?);
                if let Some(canonical) = catalogue_isbn(isbn) {
                    if canonical != *isbn {
                        found.extend(mai_db::shelf::edition_ids_by_isbn_conn(conn, &canonical)?);
                    } else if let Some(legacy) = legacy_isbn10(&canonical) {
                        found.extend(mai_db::shelf::edition_ids_by_isbn_conn(conn, &legacy)?);
                    }
                }
            }
            Ok(())
        })?;
        Ok(found)
    }

    /// Nota de 0,5 a 5 em passos de meia estrela, ou `None` para retirar.
    pub fn set_rating(&self, edition_id: i64, rating: Option<f64>) -> Result<(), AppError> {
        if let Some(value) = rating {
            if !(0.5..=5.0).contains(&value) || (value * 2.0).fract() != 0.0 {
                return Err(AppError::InvalidRating);
            }
        }
        self.patch(edition_id, BookPatch { rating: Some(rating), ..Default::default() })
    }

    pub fn set_read(&self, edition_id: i64, read: bool) -> Result<(), AppError> {
        let status = if read { ReadingStatus::Read } else { ReadingStatus::WantToRead };
        self.set_reading_status(edition_id, status)
    }

    pub fn set_reading_status(&self, edition_id: i64, status: ReadingStatus) -> Result<(), AppError> {
        self.pool().write_immediate(|conn| mai_db::reading::set_catalog_status_tx(conn, edition_id, status))?;
        Ok(())
    }

    /// O grupo (Livro, Artigo, Outro) de cada edição, para o filtro da biblioteca (LA-2).
    pub fn item_kinds(&self) -> Result<ItemKinds, AppError> {
        let rows = self.pool().read(mai_db::csl::item_types_conn)?;
        Ok(rows.into_iter().map(|(id, item_type)| (id, mai_core::csl::kind(&item_type))).collect())
    }

    /// LA-5: marca a edição como artigo (`article`) ou como livro (`book`).
    pub fn set_article(&self, edition_id: i64, article: bool) -> Result<(), AppError> {
        let found = self.pool().write_immediate(|conn| mai_db::csl::set_article_tx(conn, edition_id, article))?;
        if found { Ok(()) } else { Err(AppError::NotFound) }
    }

    fn patch(&self, edition_id: i64, patch: BookPatch) -> Result<(), AppError> {
        SqliteBookRepository::new(self.pool()).update_edition(edition_id, &patch)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use mai_core::csl::Kind;
    use mai_core::reading::ReadingStatus;

    use crate::{AppDirs, AppError, BookDraft, Library};

    #[test]
    fn library_dates_do_not_mix_a_reread_with_the_previous_finish() {
        use std::os::unix::fs::DirBuilderExt;
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        std::fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let id = library.register_book(BookDraft { title: "Releitura".into(), ..Default::default() }).unwrap();
        library.set_reading_status(id, ReadingStatus::Read).unwrap();
        library.set_reading_finish(id, 1, Some("2024-12-31")).unwrap();
        library.pool().write_immediate(|conn| mai_db::reading::start_reread_conn(conn, id)).unwrap();
        library.set_reading_start(id, 2, Some("2025-01-02")).unwrap();
        let (_, _, _, dates) = library.snapshot_for_library().unwrap();
        assert_eq!(dates[&id].start.as_deref(), Some("2025-01-02"));
        assert_eq!(dates[&id].finish, None);
        assert_eq!(library.reading(id, 1).unwrap().finished_on.as_deref(), Some("2024-12-31"));
    }

    #[test]
    fn snapshot_reads_progress_with_status_in_one_batch() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let id = library.register_book(BookDraft { title: "Em leitura".into(), pages: Some(200), ..Default::default() }).unwrap();
        library.set_reading_status(id, ReadingStatus::Reading).unwrap();
        library.set_reading_progress(id, 1, Some(50), None).unwrap();
        let (_, statuses, progresses) = library.snapshot_with_reading_progress().unwrap();
        assert_eq!(statuses.get(&id), Some(&ReadingStatus::Reading));
        assert_eq!(progresses.get(&id).and_then(|p| p.current_page), Some(50));
    }

    /// LA-2 e LA-5: o grupo de cada edição e a troca manual, que leva junto o `type` do registro CSL.
    #[test]
    fn la5_marking_an_article_updates_the_column_and_the_csl_record() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let book = library.register_book(BookDraft { title: "Um livro".into(), ..Default::default() }).unwrap();
        let paper = library.register_book(BookDraft { title: "Um artigo".into(), ..Default::default() }).unwrap();
        library
            .pool()
            .write_immediate(|conn| mai_db::csl::mark_csl_done_tx(conn, paper, &mai_core::csl::minimal("book", None)))
            .unwrap();
        assert_eq!(library.item_kinds().unwrap().get(&paper), Some(&Kind::Book));

        library.set_article(paper, true).unwrap();
        let kinds = library.item_kinds().unwrap();
        assert_eq!((kinds.get(&book), kinds.get(&paper)), (Some(&Kind::Book), Some(&Kind::Article)));
        let types: (String, Option<String>, Option<String>) = library
            .pool()
            .read(|conn| {
                conn.query_row(
                    "SELECT item_type, json_extract(csl_json, '$.type'),
                            (SELECT csl_json FROM edition WHERE id = ?2) FROM edition WHERE id = ?1",
                    [paper, book],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
            })
            .unwrap();
        // O livro sem registro continua sem registro.
        assert_eq!(types, ("article".into(), Some("article".into()), None));

        library.set_article(paper, false).unwrap();
        assert_eq!(library.item_kinds().unwrap().get(&paper), Some(&Kind::Book));
        assert_eq!(library.set_article(9_999, true), Err(AppError::NotFound));
    }

    /// LA-5: marcar como livro e de novo como artigo devolve o subtipo que o catálogo deu, não `article`.
    #[test]
    fn la5_round_trip_keeps_the_article_subtype() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let paper = library.register_book(BookDraft { title: "Um artigo".into(), ..Default::default() }).unwrap();
        let journal = r#"{"type":"article-journal","title":"Um artigo","container-title":"Revista"}"#;
        library
            .pool()
            .write_immediate(|conn| {
                conn.execute("UPDATE edition SET item_type = 'article-journal', csl_json = ?2 WHERE id = ?1", rusqlite::params![paper, journal])
                    .map(drop)
                    .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
            })
            .unwrap();
        let types = || -> (String, Option<String>, Option<String>) {
            library
                .pool()
                .read(|conn| {
                    conn.query_row(
                        "SELECT item_type, json_extract(csl_json, '$.type'), json_extract(csl_json, '$.container-title')
                         FROM edition WHERE id = ?1",
                        [paper],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
                })
                .unwrap()
        };
        let revista = Some("Revista".to_string());

        library.set_article(paper, false).unwrap();
        assert_eq!(types(), ("book".into(), Some("book".into()), revista.clone()));
        library.set_article(paper, false).unwrap();
        library.set_article(paper, true).unwrap();
        assert_eq!(types(), ("article-journal".into(), Some("article-journal".into()), revista.clone()));
        // Marcar de novo como artigo não rebaixa o subtipo para `article`.
        library.set_article(paper, true).unwrap();
        assert_eq!(types().0, "article-journal");
    }
}

impl Library {
    /// Busca bibliográfica local, sem incluir etiquetas privadas no índice consultado.
    pub fn bibliographic_search(&self, text: &str) -> Result<(i64, Vec<mai_core::domain::BookRow>), AppError> {
        let filter = BookFilter {
            query: Some(bibliographic_query(text)?),
            limit: 20,
            ..Default::default()
        };
        self.pool().read(|conn| mai_db::books::list_books_conn(conn, &filter)).map_err(AppError::from)
    }
}
