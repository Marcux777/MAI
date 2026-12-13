//! Estado da busca automática de metadados e a gravação dela (SPEC-META M7, M8). Sem tabela nem
//! coluna nova: o estado sai de `identify_result`, e o único valor novo é `chosen_provider = 'none'`.
//! A gravação automática nunca mexe em `updated_at`.

use mai_core::domain::{candidates_to_json, Candidate, ScoredCandidate};
use mai_core::matching::{is_provisional_title, REVIEW_MIN_SCORE, UNKNOWN_AUTHOR};
use mai_core::ports::PortError;
use mai_core::text::normalize;
use rusqlite::{params, Connection, OptionalExtension};

use crate::books::set_work_series_tx;
use crate::fts::FtsIndexer;

/// A busca foi completa e não achou nada: não se repete até a pessoa editar o livro.
pub const NO_RESULT: &str = "none";

fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}

/// (`edition.updated_at`, `work.updated_at`): muda quando a pessoa edita, mescla ou troca a capa.
pub type EditStamp = (Option<String>, Option<String>);

#[derive(Debug, Clone)]
pub struct PendingBook {
    pub edition_id: i64,
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<i32>,
    pub language: Option<String>,
    pub identifiers: Vec<(String, String)>,
    pub file_path: Option<String>,
    pub stamp: EditStamp,
}

const PENDING: &str = "(ir.edition_id IS NULL
    OR (ir.auto_accepted = 0 AND ir.chosen_provider IS NULL AND ir.top_score < ?1))";

/// As edições pendentes, as mais recentes primeiro.
pub fn pending_editions_conn(conn: &Connection) -> Result<Vec<i64>, PortError> {
    let sql = format!(
        "SELECT e.id FROM edition e LEFT JOIN identify_result ir ON ir.edition_id = e.id
         WHERE {PENDING} AND NOT EXISTS (SELECT 1 FROM file f WHERE f.edition_id=e.id AND lower(f.ext) IN ('txt','html','htm')) ORDER BY e.created_at DESC, e.id DESC"
    );
    let mut stmt = conn.prepare(&sql).map_err(storage)?;
    let ids = stmt.query_map(params![REVIEW_MIN_SCORE], |r| r.get(0)).map_err(storage)?;
    ids.collect::<Result<_, _>>().map_err(storage)
}

/// `None` se a edição não existe mais ou deixou de estar pendente.
pub fn pending_book_conn(conn: &Connection, edition_id: i64) -> Result<Option<PendingBook>, PortError> {
    let sql = format!(
        "SELECT COALESCE(NULLIF(e.title, ''), w.title, ''), e.pub_year, NULLIF(e.language, ''),
                e.updated_at, w.updated_at, w.id
         FROM edition e JOIN work w ON w.id = e.work_id
         LEFT JOIN identify_result ir ON ir.edition_id = e.id
         WHERE {PENDING} AND e.id = ?2"
    );
    let row = conn
        .query_row(&sql, params![REVIEW_MIN_SCORE, edition_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, (r.get(3)?, r.get(4)?), r.get::<_, i64>(5)?))
        })
        .optional()
        .map_err(storage)?;
    let Some((title, year, language, stamp, work_id)) = row else {
        return Ok(None);
    };
    let identifiers = {
        let mut stmt = conn
            .prepare("SELECT scheme, value FROM identifier WHERE edition_id = ?1 ORDER BY id")
            .map_err(storage)?;
        let rows = stmt.query_map(params![edition_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(storage)?;
        rows.collect::<Result<_, _>>().map_err(storage)?
    };
    let file_path = conn
        .query_row("SELECT path FROM file WHERE edition_id = ?1 ORDER BY id LIMIT 1", params![edition_id], |r| r.get(0))
        .optional()
        .map_err(storage)?;
    Ok(Some(PendingBook {
        edition_id,
        title,
        authors: work_authors(conn, work_id)?,
        year,
        language,
        identifiers,
        file_path,
        stamp,
    }))
}

fn work_authors(conn: &Connection, work_id: i64) -> Result<Vec<String>, PortError> {
    let mut stmt = conn
        .prepare("SELECT a.name FROM work_author wa JOIN author a ON a.id = wa.author_id WHERE wa.work_id = ?1 ORDER BY wa.rowid")
        .map_err(storage)?;
    let names = stmt.query_map(params![work_id], |r| r.get(0)).map_err(storage)?;
    names.collect::<Result<_, _>>().map_err(storage)
}

/// O resultado de uma busca, já pontuado e saneado.
pub struct SearchResult<'a> {
    pub ranked: &'a [ScoredCandidate],
    pub chosen: Option<&'a Candidate>,
    pub top_score: f64,
    /// Todos os provedores consultados responderam.
    pub complete: bool,
    /// Descrição do candidato escolhido.
    pub description: Option<&'a str>,
    /// Marcadores do candidato escolhido, já separados e limpos.
    pub tags: &'a [String],
    /// Nome do arquivo sem extensão, para reconhecer título provisório.
    pub file_stem: Option<&'a str>,
}

/// Grava o resultado numa transação do chamador. Devolve `false` sem gravar nada quando a edição
/// sumiu, deixou de estar pendente, foi editada desde a leitura (`stamp`) ou quando a busca ficou
/// incompleta e abaixo da faixa de revisão.
pub fn record_search_tx(
    conn: &Connection,
    edition_id: i64,
    stamp: &EditStamp,
    result: &SearchResult<'_>,
) -> Result<bool, PortError> {
    let Some(book) = pending_book_conn(conn, edition_id)? else {
        return Ok(false);
    };
    if book.stamp != *stamp {
        return Ok(false);
    }
    let (accepted, provider) = match result.chosen {
        Some(chosen) => (true, Some(chosen.source.as_str())),
        None if result.top_score >= REVIEW_MIN_SCORE => (false, None),
        None if result.complete => (false, Some(NO_RESULT)),
        None => return Ok(false),
    };
    if let Some(chosen) = result.chosen {
        fill_empty_tx(conn, &book, chosen, result)?;
    }
    conn.execute(
        "INSERT INTO identify_result(edition_id, auto_accepted, chosen_provider, top_score, candidates_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, CURRENT_TIMESTAMP)
         ON CONFLICT(edition_id) DO UPDATE SET
           auto_accepted = excluded.auto_accepted, chosen_provider = excluded.chosen_provider,
           top_score = excluded.top_score, candidates_json = excluded.candidates_json",
        params![edition_id, accepted, provider, result.top_score, candidates_to_json(result.ranked)],
    )
    .map_err(storage)?;
    Ok(true)
}

/// M7: preenche só o que está vazio, acrescenta identificadores e marcadores, e só troca título e
/// autores provisórios de um livro que a pessoa nunca editou.
fn fill_empty_tx(
    conn: &Connection,
    book: &PendingBook,
    chosen: &Candidate,
    result: &SearchResult<'_>,
) -> Result<(), PortError> {
    let edition_id = book.edition_id;
    let work_id: i64 = conn
        .query_row("SELECT work_id FROM edition WHERE id = ?1", params![edition_id], |r| r.get(0))
        .map_err(storage)?;
    conn.execute(
        "UPDATE edition SET
           publisher = COALESCE(NULLIF(publisher, ''), ?2),
           pub_year  = COALESCE(pub_year, ?3),
           pages     = COALESCE(pages, ?4),
           language  = COALESCE(NULLIF(language, ''), ?5),
           cover_url = COALESCE(NULLIF(cover_url, ''), ?6)
         WHERE id = ?1",
        params![edition_id, chosen.publisher, chosen.year, chosen.pages, chosen.language, chosen.cover_url],
    )
    .map_err(storage)?;
    conn.execute(
        "UPDATE work SET description = COALESCE(NULLIF(description, ''), ?2),
                         language = COALESCE(NULLIF(language, ''), ?3)
         WHERE id = ?1",
        params![work_id, result.description, chosen.language],
    )
    .map_err(storage)?;
    let has_series: bool = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM series_entry WHERE work_id = ?1)", params![work_id], |r| r.get(0))
        .map_err(storage)?;
    if let (false, Some(series)) = (has_series, chosen.series.as_deref()) {
        set_work_series_tx(conn, work_id, Some(series), chosen.series_position)?;
    }
    for (scheme, value) in &chosen.ids {
        if matches!(scheme.as_str(), "ISBN13" | "ISBN10" | "DOI" | "ARXIV") {
            conn.execute(
                "INSERT OR IGNORE INTO identifier(edition_id, scheme, value) VALUES (?1, ?2, ?3)",
                params![edition_id, scheme, value],
            )
            .map_err(storage)?;
        }
    }
    for tag in result.tags {
        conn.execute("INSERT OR IGNORE INTO tag(name) VALUES (?1)", params![tag]).map_err(storage)?;
        conn.execute(
            "INSERT OR IGNORE INTO book_tag(edition_id, tag_id) SELECT ?1, id FROM tag WHERE name = ?2",
            params![edition_id, tag],
        )
        .map_err(storage)?;
    }

    crate::books::save_candidate_rating_tx(conn, edition_id, chosen)?;

    // Título e autores pertencem à obra: com outras edições nela, ficam como estão.
    let editions: i64 = conn
        .query_row("SELECT COUNT(*) FROM edition WHERE work_id = ?1", params![work_id], |r| r.get(0))
        .map_err(storage)?;
    if book.stamp == (None, None) && editions == 1 {
        if let Some(title) = chosen.title.as_deref().filter(|t| !t.is_empty()) {
            if is_provisional_title(&book.title, result.file_stem) {
                conn.execute("UPDATE edition SET title = ?2 WHERE id = ?1", params![edition_id, title]).map_err(storage)?;
                conn.execute(
                    "UPDATE work SET title = ?2, sort_title = ?3 WHERE id = ?1",
                    params![work_id, title, normalize(title)],
                )
                .map_err(storage)?;
            }
        }
    }
    // Autor vazio ou "Desconhecido" não é dado da pessoa: preenche mesmo num livro editado.
    if editions == 1 && !chosen.authors.is_empty() && book.authors.iter().all(|a| a == UNKNOWN_AUTHOR) {
        crate::books::set_work_authors_tx(conn, work_id, &chosen.authors)?;
    }
    let siblings: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM edition WHERE work_id = ?1").map_err(storage)?;
        let rows = stmt.query_map(params![work_id], |r| r.get(0)).map_err(storage)?;
        rows.collect::<Result<_, _>>().map_err(storage)?
    };
    for sibling in siblings {
        FtsIndexer::upsert_for_edition_tx(conn, sibling)?;
    }
    Ok(())
}

/// O que a busca usa de um livro: título, autores e ISBN.
pub(crate) fn search_key_conn(conn: &Connection, edition_id: i64) -> Result<String, PortError> {
    conn.query_row(
        "SELECT json_array(
            e.title, w.title,
            (SELECT group_concat(name, char(10)) FROM (SELECT a.name AS name FROM work_author wa
               JOIN author a ON a.id = wa.author_id WHERE wa.work_id = w.id ORDER BY a.name)),
            (SELECT group_concat(value, char(10)) FROM (SELECT value FROM identifier
               WHERE edition_id = e.id AND scheme LIKE 'ISBN%' ORDER BY value)))
         FROM edition e JOIN work w ON w.id = e.work_id WHERE e.id = ?1",
        params![edition_id],
        |r| r.get(0),
    )
    .map_err(storage)
}

/// M8: um livro "sem resultado" que a pessoa corrigiu volta a pendente.
pub(crate) fn back_to_pending_tx(conn: &Connection, edition_id: i64) -> Result<(), PortError> {
    conn.execute(
        "UPDATE identify_result SET chosen_provider = NULL
         WHERE edition_id = ?1 AND auto_accepted = 0 AND chosen_provider = ?2",
        params![edition_id, NO_RESULT],
    )
    .map_err(storage)?;
    Ok(())
}

/// O resultado anterior de um livro, guardado enquanto a pessoa pede uma busca nova.
pub struct StoredResult {
    auto_accepted: i64,
    chosen_provider: Option<String>,
    top_score: f64,
    candidates_json: String,
    created_at: Option<String>,
}

impl StoredResult {
    /// O resultado era uma identificação (aceita ou escolhida na revisão): o título do livro veio de um catálogo.
    pub fn identified(&self) -> bool {
        self.auto_accepted != 0 || self.chosen_provider.as_deref().is_some_and(|p| p != NO_RESULT)
    }
}

/// O que a última busca gravou para o livro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchState {
    /// Nenhuma busca gravada (o livro segue pendente).
    None,
    Identified,
    Review,
    NotFound,
}

/// "Buscar metadados" de um livro: tira o resultado anterior, e o livro volta a pendente para a busca.
/// Devolve o que foi tirado, para `restore_search_tx` repor se a busca nova não gravar nada.
pub fn reopen_search_tx(conn: &Connection, edition_id: i64) -> Result<Option<StoredResult>, PortError> {
    let stored = conn
        .query_row(
            "SELECT auto_accepted, chosen_provider, top_score, candidates_json, created_at
             FROM identify_result WHERE edition_id = ?1",
            params![edition_id],
            |r| {
                Ok(StoredResult {
                    auto_accepted: r.get(0)?,
                    chosen_provider: r.get(1)?,
                    top_score: r.get(2)?,
                    candidates_json: r.get(3)?,
                    created_at: r.get(4)?,
                })
            },
        )
        .optional()
        .map_err(storage)?;
    conn.execute("DELETE FROM identify_result WHERE edition_id = ?1", params![edition_id]).map_err(storage)?;
    Ok(stored)
}

/// Repõe o resultado anterior no lugar do que a busca nova gravou, se o livro ainda existe.
pub fn restore_search_tx(conn: &Connection, edition_id: i64, stored: &StoredResult) -> Result<(), PortError> {
    conn.execute(
        "INSERT OR REPLACE INTO identify_result(edition_id, auto_accepted, chosen_provider, top_score, candidates_json, created_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE EXISTS (SELECT 1 FROM edition WHERE id = ?1)",
        params![
            edition_id,
            stored.auto_accepted,
            stored.chosen_provider,
            stored.top_score,
            stored.candidates_json,
            stored.created_at
        ],
    )
    .map_err(storage)?;
    Ok(())
}

pub fn search_state_conn(conn: &Connection, edition_id: i64) -> Result<SearchState, PortError> {
    let row: Option<(i64, Option<String>, f64)> = conn
        .query_row(
            "SELECT auto_accepted, chosen_provider, top_score FROM identify_result WHERE edition_id = ?1",
            params![edition_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(storage)?;
    Ok(match row {
        None => SearchState::None,
        Some((accepted, _, _)) if accepted != 0 => SearchState::Identified,
        Some((_, Some(provider), _)) if provider == NO_RESULT => SearchState::NotFound,
        Some((_, Some(_), _)) => SearchState::Identified,
        Some((_, None, score)) if score >= REVIEW_MIN_SCORE => SearchState::Review,
        Some(_) => SearchState::NotFound,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::books::{register_edition_tx, update_edition_tx};
    use mai_core::domain::BookPatch;

    fn candidate() -> Candidate {
        Candidate {
            source: "openlibrary".into(),
            title: Some("Título do catálogo".into()),
            authors: vec!["Autora do Catálogo".into()],
            year: Some(1999),
            publisher: Some("Editora".into()),
            language: Some("pt".into()),
            ids: [("DOI".to_string(), "10.1000/x".to_string())].into_iter().collect(),
            cover_url: None,
            pages: Some(120),
            author_ids: Default::default(),
            categories: Vec::new(),
            series: None,
            series_position: None,
            payload_json: None,
        }
    }

    fn state(conn: &Connection, id: i64) -> (String, Option<String>, Option<String>, Option<String>) {
        conn.query_row(
            "SELECT e.title, e.publisher, e.updated_at, w.updated_at FROM edition e JOIN work w ON w.id = e.work_id WHERE e.id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    }

    #[test]
    fn t5_the_automatic_write_keeps_updated_at_and_user_edits_block_it_or_reopen_the_search() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::configure_connection(&conn).unwrap();
        crate::schema::apply_structure(&conn).unwrap();
        let conn = &conn;
        let chosen = candidate();
        let accepted = SearchResult {
            ranked: &[],
            chosen: Some(&chosen),
            top_score: 1.0,
            complete: true,
            description: Some("Resumo"),
            tags: &[],
            file_stem: Some("livro"),
        };
        let nothing = SearchResult { chosen: None, top_score: 0.1, description: None, ..accepted };

        (|| -> Result<(), PortError> {
            let id = register_edition_tx(conn, "livro", &BookPatch::default())?;
            let stale = pending_book_conn(conn, id)?.unwrap().stamp;
            assert!(record_search_tx(conn, id, &stale, &accepted)?);
            assert_eq!(state(conn, id), ("Título do catálogo".into(), Some("Editora".into()), None, None));
            assert!(pending_book_conn(conn, id)?.is_none());

            // A pessoa edita entre a leitura e a gravação (só os autores): nada é gravado.
            let id = register_edition_tx(conn, "outro", &BookPatch::default())?;
            let read_before = pending_book_conn(conn, id)?.unwrap().stamp;
            update_edition_tx(conn, id, &BookPatch { authors: Some(vec!["Eu".into()]), ..Default::default() })?;
            assert!(state(conn, id).2.is_some(), "editar autores marca updated_at");
            assert!(!record_search_tx(conn, id, &read_before, &accepted)?);
            assert_eq!(state(conn, id).1, None);

            // "Sem resultado" volta a pendente quando o título muda, não quando muda só a nota.
            let stamp = pending_book_conn(conn, id)?.unwrap().stamp;
            let partial = SearchResult { complete: false, ..nothing };
            assert!(!record_search_tx(conn, id, &stamp, &partial)?);
            assert!(record_search_tx(conn, id, &stamp, &nothing)?);
            update_edition_tx(conn, id, &BookPatch { rating: Some(Some(4.0)), ..Default::default() })?;
            assert!(!pending_editions_conn(conn)?.contains(&id));
            update_edition_tx(conn, id, &BookPatch { title: Some("Outro título".into()), ..Default::default() })?;
            assert!(pending_editions_conn(conn)?.contains(&id));
            Ok(())
        })()
        .unwrap();
    }
}
