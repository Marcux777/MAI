//! Leitura e gravação da tabela `reading` (RF-EST-03/04).
//!
//! As regras puras (status do livro = leitura mais recente, numeração de releituras) ficam em
//! `mai_core::reading`. Aqui só o I/O: converter linhas em `Reading` e aplicar mudanças.

use mai_core::ports::PortError;
use mai_core::reading::{self, Reading, ReadingStatus};
use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension};

fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}

/// Quantos caracteres do código inválido entram na mensagem de erro (o texto vem do banco).
const MAX_CODE_IN_ERROR: usize = 40;

fn row_to_reading(row: &rusqlite::Row<'_>) -> rusqlite::Result<Reading> {
    let code: String = row.get(2)?;
    let status = ReadingStatus::parse(&code).ok_or_else(|| {
        let shown: String = code.chars().take(MAX_CODE_IN_ERROR).collect();
        let cut = if code.chars().count() > MAX_CODE_IN_ERROR {
            "…"
        } else {
            ""
        };
        rusqlite::Error::FromSqlConversionFailure(
            2,
            rusqlite::types::Type::Text,
            format!("status de leitura inválido no banco: {shown:?}{cut}").into(),
        )
    })?;
    Ok(Reading {
        edition_id: row.get(0)?,
        number: row.get(1)?,
        status,
        started_on: row.get(3)?,
        finished_on: row.get(4)?,
        stopped_at_page: row.get(5)?,
        current_page: row.get(6)?,
        progress_percentage: row.get(7)?,
    })
}

const SELECT_COLS: &str =
    "edition_id, number, status, started_on, finished_on, stopped_at_page, current_page, progress_percentage FROM reading";

/// Consulta uma leitura pela chave estável (edição, número), sem criar uma leitura.
pub fn reading_conn(conn: &Connection, edition_id: i64, number: i32) -> Result<Reading, PortError> {
    conn.query_row(
        &format!("SELECT {SELECT_COLS} WHERE edition_id = ?1 AND number = ?2"),
        params![edition_id, number],
        row_to_reading,
    )
    .optional()
    .map_err(storage)?
    .ok_or_else(|| PortError::NotFound("reading".into()))
}

/// Valida contra o total atual dentro da mesma transação da escrita. Os dois campos
/// são substituídos juntos; (None, None) remove o progresso, sem mudar status ou datas.
pub fn set_progress_conn(
    conn: &Connection,
    edition_id: i64,
    number: i32,
    page: Option<i32>,
    percentage: Option<i32>,
) -> Result<(), PortError> {
    in_immediate_tx(conn, || {
        let total: Option<i32> = conn.query_row(
            "SELECT e.pages FROM edition e JOIN reading r ON r.edition_id = e.id WHERE r.edition_id = ?1 AND r.number = ?2",
            params![edition_id, number], |r| r.get(0),
        ).optional().map_err(storage)?.ok_or_else(|| PortError::NotFound("reading".into()))?;
        mai_core::progress::validate_progress(page, percentage, total)?;
        conn.execute(
            "UPDATE reading SET current_page = ?1, progress_percentage = ?2, updated_at = CURRENT_TIMESTAMP WHERE edition_id = ?3 AND number = ?4",
            params![page, percentage, edition_id, number],
        ).map_err(storage)?;
        Ok(())
    })
}

#[derive(Debug, Clone, Copy)]
pub enum ReadingDateField { Started, Finished }

/// Atualiza uma data da leitura sem alterar status ou progresso.
pub fn set_date_conn(conn: &Connection, edition_id: i64, number: i32, field: ReadingDateField, date: Option<&str>) -> Result<(), PortError> {
    in_immediate_tx(conn, || {
        let mut reading = reading_conn(conn, edition_id, number)?;
        if let Some(value) = date {
            if value.len() != 10 || NaiveDate::parse_from_str(value, "%Y-%m-%d").is_err() {
                return Err(PortError::InvalidInput("data de leitura inválida".into()));
            }
        }
        match field {
            ReadingDateField::Started => reading.started_on = date.map(str::to_owned),
            ReadingDateField::Finished => reading.finished_on = date.map(str::to_owned),
        }
        if let (Some(start), Some(finish)) = (&reading.started_on, &reading.finished_on) {
            let start = NaiveDate::parse_from_str(start, "%Y-%m-%d")
                .map_err(|_| PortError::InvalidInput("data de início inválida".into()))?;
            let finish = NaiveDate::parse_from_str(finish, "%Y-%m-%d")
                .map_err(|_| PortError::InvalidInput("data de término inválida".into()))?;
            if finish < start {
                return Err(PortError::InvalidInput("término anterior ao início".into()));
            }
        }
        let (first_session, last_session): (Option<String>, Option<String>) = conn.query_row(
            "SELECT MIN(session_date), MAX(session_date) FROM reading_session WHERE reading_id=(SELECT id FROM reading WHERE edition_id=?1 AND number=?2)",
            params![edition_id, number],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).map_err(storage)?;
        if first_session.as_ref().zip(reading.started_on.as_ref()).is_some_and(|(first, start)| first < start)
            || last_session.as_ref().zip(reading.finished_on.as_ref()).is_some_and(|(last, finish)| last > finish) {
            return Err(PortError::InvalidInput("data da leitura não inclui as sessões registradas".into()));
        }
        conn.execute(
            "UPDATE reading SET started_on=?1, finished_on=?2, updated_at=CURRENT_TIMESTAMP WHERE edition_id=?3 AND number=?4",
            params![reading.started_on, reading.finished_on, edition_id, number],
        ).map_err(storage)?;
        Ok(())
    })
}

/// Todas as leituras de uma edição, da mais antiga para a mais recente (menor número primeiro).
pub fn readings_for_edition_conn(
    conn: &Connection,
    edition_id: i64,
) -> Result<Vec<Reading>, PortError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {SELECT_COLS} WHERE edition_id = ?1 ORDER BY number"
        ))
        .map_err(storage)?;
    let rows = stmt
        .query_map(params![edition_id], row_to_reading)
        .map_err(storage)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(rows)
}

/// Todas as leituras do acervo, ordenadas por edição e número. Útil para a interface montar o
/// status de cada livro de uma vez só (sem N+1).
pub fn all_readings_conn(conn: &Connection) -> Result<Vec<Reading>, PortError> {
    let mut stmt = conn
        .prepare(&format!("SELECT {SELECT_COLS} ORDER BY edition_id, number"))
        .map_err(storage)?;
    let rows = stmt
        .query_map([], row_to_reading)
        .map_err(storage)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(rows)
}

/// Status do livro: o da leitura mais recente (RN-02), ou `None` se o livro não tem leitura
/// (a interface trata `None` como "want_to_read").
pub fn status_for_edition_conn(
    conn: &Connection,
    edition_id: i64,
) -> Result<Option<ReadingStatus>, PortError> {
    Ok(reading::book_status(&readings_for_edition_conn(
        conn, edition_id,
    )?))
}

/// Roda `f` numa transação de escrita. Se a conexão já está numa transação, usa a do chamador
/// (sem `COMMIT` nem `ROLLBACK` aqui); quem chama deve tê-la aberto com `BEGIN IMMEDIATE`.
/// Se o `COMMIT` falhar, desfaz a transação para não deixar a conexão presa nela.
pub(crate) fn in_immediate_tx<T>(
    conn: &Connection,
    f: impl FnOnce() -> Result<T, PortError>,
) -> Result<T, PortError> {
    let own_tx = conn.is_autocommit();
    if own_tx {
        conn.execute_batch("BEGIN IMMEDIATE;").map_err(storage)?;
    }
    let result = f();
    if !own_tx {
        return result;
    }
    match result {
        Ok(value) => match conn.execute_batch("COMMIT;") {
            Ok(()) => Ok(value),
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK;");
                Err(storage(err))
            }
        },
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(err)
        }
    }
}

/// Define o status atual do livro: muda o status da leitura mais recente ou, se não houver
/// nenhuma, cria a primeira leitura (número 1) com esse status. Devolve o número da leitura
/// afetada.
pub fn set_status_conn(
    conn: &Connection,
    edition_id: i64,
    status: ReadingStatus,
) -> Result<i32, PortError> {
    in_immediate_tx(conn, || {
        let readings = readings_for_edition_conn(conn, edition_id)?;
        match reading::most_recent(&readings) {
            Some(latest) => {
                let number = latest.number;
                conn.execute(
                    "UPDATE reading SET status = ?1, updated_at = CURRENT_TIMESTAMP,
                       current_page = CASE WHEN ?1='reading' AND status IN ('paused','abandoned')
                         AND current_page IS NULL AND progress_percentage IS NULL THEN stopped_at_page ELSE current_page END,
                       stopped_at_page = CASE WHEN ?1 IN ('paused','abandoned') THEN
                         CASE WHEN current_page > 0 THEN current_page
                              WHEN progress_percentage IS NOT NULL THEN NULLIF((SELECT pages FROM edition WHERE id=?2 AND pages>0)*progress_percentage/100,0)
                              WHEN status IN ('paused','abandoned') AND current_page IS NULL THEN stopped_at_page END
                         ELSE stopped_at_page END
                       WHERE edition_id = ?2 AND number = ?3",
                    params![status.as_str(), edition_id, number],
                )
                .map_err(storage)?;
                Ok(number)
            }
            None => {
                conn.execute(
                    "INSERT INTO reading (edition_id, number, status) VALUES (?1, 1, ?2)",
                    params![edition_id, status.as_str()],
                )
                .map_err(storage)?;
                // A edição pode ter recebido uma nota antes de iniciar a primeira leitura.
                conn.execute(
                    "INSERT INTO reading_rating(reading_id, rating)
                     SELECT ?1, rating FROM edition WHERE id = ?2 AND rating IS NOT NULL",
                    params![conn.last_insert_rowid(), edition_id],
                ).map_err(storage)?;
                Ok(1)
            }
        }
    })
}

/// Grava o status atual e mantém a projeção binária usada pela API e pelas métricas.
/// As duas gravações vão numa transação só: a do chamador ou, sem ela, uma própria.
pub fn set_catalog_status_tx(
    conn: &Connection,
    edition_id: i64,
    status: ReadingStatus,
) -> Result<(), PortError> {
    in_immediate_tx(conn, || {
        let legacy = if status == ReadingStatus::Read {
            "read"
        } else {
            "unread"
        };
        let changed = conn
            .execute(
                "UPDATE edition SET read_status = ?1, updated_at = CURRENT_TIMESTAMP WHERE id = ?2",
                params![legacy, edition_id],
            )
            .map_err(storage)?;
        if changed == 0 {
            return Err(PortError::NotFound(format!(
                "Edição {edition_id} não encontrada"
            )));
        }
        set_status_conn(conn, edition_id, status)?;
        Ok(())
    })
}

/// Aplica um status do contrato antigo (`read`/`unread`, API e lote) sem apagar os estados
/// intermediários: `read` marca como lido; `unread` só muda um livro que está lido (para
/// "quero ler"). "Não lido" num livro Lendo, Pausado ou Abandonado mantém o status e só
/// confirma a coluna antiga.
pub fn apply_legacy_read_status_tx(
    conn: &Connection,
    edition_id: i64,
    legacy: &str,
) -> Result<(), PortError> {
    in_immediate_tx(conn, || {
        let column: Option<String> = conn
            .query_row(
                "SELECT read_status FROM edition WHERE id = ?1",
                params![edition_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?
            .ok_or_else(|| PortError::NotFound(format!("Edição {edition_id} não encontrada")))?;
        let current = status_for_edition_conn(conn, edition_id)?
            .or_else(|| column.as_deref().and_then(ReadingStatus::from_legacy))
            .unwrap_or(ReadingStatus::WantToRead);
        if legacy == "read" {
            return set_catalog_status_tx(conn, edition_id, ReadingStatus::Read);
        }
        if current == ReadingStatus::Read {
            return set_catalog_status_tx(conn, edition_id, ReadingStatus::WantToRead);
        }
        conn.execute(
            "UPDATE edition SET read_status = 'unread', updated_at = CURRENT_TIMESTAMP WHERE id = ?1",
            params![edition_id],
        )
        .map_err(storage)?;
        Ok(())
    })
}

/// Começa uma releitura (RN-04): cria uma leitura nova com o próximo número e status `reading`.
/// Devolve o número da nova leitura.
pub fn start_reread_conn(conn: &Connection, edition_id: i64) -> Result<i32, PortError> {
    in_immediate_tx(conn, || {
        let number = reading::next_reread_number(&readings_for_edition_conn(conn, edition_id)?)
            .ok_or_else(|| {
                PortError::Conflict(format!(
                    "edição {edition_id}: número de leitura no limite, não cabe outra releitura"
                ))
            })?;
        conn.execute(
            "INSERT INTO reading (edition_id, number, status, started_on)
             VALUES (?1, ?2, 'reading', NULL)",
            params![edition_id, number],
        )
        .map_err(storage)?;
        Ok(number)
    })
}

/// Projeta a última nota informada para consumidores do catálogo antigo.
pub fn save_latest_rating(conn: &Connection, edition: i64, value: Option<f64>) -> Result<(), PortError> {
    let id: Option<i64> = conn.query_row("SELECT id FROM reading WHERE edition_id=?1 ORDER BY number DESC LIMIT 1", [edition], |r| r.get(0)).optional().map_err(storage)?;
    let Some(id) = id else { return Ok(()) };
    if let Some(value) = value {
        conn.execute("INSERT INTO reading_rating(reading_id,rating) VALUES(?1,?2)
            ON CONFLICT(reading_id) DO UPDATE SET rating=excluded.rating", params![id,value]).map_err(storage)?;
    } else {
        conn.execute("DELETE FROM reading_rating WHERE reading_id=?1", [id]).map_err(storage)?;
        conn.execute("UPDATE edition SET rating=(SELECT rr.rating FROM reading r JOIN reading_rating rr ON rr.reading_id=r.id
              WHERE r.edition_id=?1 ORDER BY r.number DESC LIMIT 1) WHERE id=?1", [edition]).map_err(storage)?;
    }
    Ok(())
}

pub fn ratings_conn(conn: &Connection, edition: Option<i64>) -> Result<Vec<(i64,i32,f64)>,PortError> {
    let filter = if edition.is_some() { "r.edition_id=?1" } else { "?1 IS NULL" };
    let mut stmt = conn.prepare(&format!(
        "SELECT r.edition_id,r.number,rr.rating FROM reading r JOIN reading_rating rr ON rr.reading_id=r.id
         WHERE {filter} ORDER BY r.edition_id,r.number"
    )).map_err(storage)?;
    let rows = stmt.query_map([edition], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(storage)?;
    rows.collect::<Result<_,_>>().map_err(storage)
}

pub fn set_stop_conn(conn: &Connection, edition: i64, number: i32, page: i32) -> Result<(),PortError> {
    in_immediate_tx(conn, || {
        let current = reading_conn(conn,edition,number)?;
        if !matches!(current.status, ReadingStatus::Paused | ReadingStatus::Abandoned) || page < 1 {
            return Err(PortError::InvalidInput("página de parada inválida".into()));
        }
        set_progress_conn(conn,edition,number,Some(page),None)?;
        conn.execute("UPDATE reading SET stopped_at_page=?1 WHERE edition_id=?2 AND number=?3",
            params![page,edition,number]).map_err(storage)?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{apply_structure, configure_connection};

    #[test]
    fn changing_reading_status_keeps_book_in_its_collection() {
        let conn = fresh_conn();
        let edition_id = insert_edition(&conn, "unread");
        conn.execute("INSERT INTO collection(name) VALUES ('Favoritos')", []).unwrap();
        let collection_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO collection_item(collection_id, edition_id) VALUES (?1, ?2)",
            params![collection_id, edition_id],
        ).unwrap();
        for status in [ReadingStatus::Reading, ReadingStatus::Read, ReadingStatus::WantToRead] {
            set_catalog_status_tx(&conn, edition_id, status).unwrap();
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM collection_item WHERE collection_id=?1 AND edition_id=?2",
                params![collection_id, edition_id],
                |row| row.get(0),
            ).unwrap();
            assert_eq!(count, 1, "a estante foi alterada ao mudar para {status:?}");
        }
    }

    #[test]
    fn dates_are_validated_and_keep_status_and_progress() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        set_status_conn(&conn, ed, ReadingStatus::Reading).unwrap();
        set_progress_conn(&conn, ed, 1, None, Some(40)).unwrap();
        set_date_conn(&conn, ed, 1, ReadingDateField::Started, Some("2026-12-10")).unwrap();
        assert!(set_date_conn(&conn, ed, 1, ReadingDateField::Finished, Some("2026-12-09")).is_err());
        assert!(set_date_conn(&conn, ed, 1, ReadingDateField::Finished, Some("2026-02-30")).is_err());
        set_date_conn(&conn, ed, 1, ReadingDateField::Finished, Some("2026-12-11")).unwrap();
        let saved = reading_conn(&conn, ed, 1).unwrap();
        assert_eq!((saved.started_on.as_deref(), saved.finished_on.as_deref()), (Some("2026-12-10"), Some("2026-12-11")));
        assert_eq!((saved.status, saved.progress_percentage), (ReadingStatus::Reading, Some(40)));
        set_date_conn(&conn, ed, 1, ReadingDateField::Finished, None).unwrap();
        assert_eq!(reading_conn(&conn, ed, 1).unwrap().finished_on, None);
    }

    #[test]
    fn progress_switch_clear_and_rereads_are_independent() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        assert!(matches!(
            set_progress_conn(&conn, ed, 1, Some(0), None),
            Err(PortError::NotFound(_))
        ));
        assert!(readings_for_edition_conn(&conn, ed).unwrap().is_empty());
        set_status_conn(&conn, ed, ReadingStatus::Paused).unwrap();
        conn.execute("UPDATE edition SET pages=100 WHERE id=?1", [ed])
            .unwrap();
        conn.execute("UPDATE reading SET stopped_at_page=12, started_on='2026-12-01', finished_on='2026-12-02' WHERE edition_id=?1", [ed]).unwrap();
        let before = reading_conn(&conn, ed, 1).unwrap();
        set_progress_conn(&conn, ed, 1, Some(0), None).unwrap();
        assert_eq!(reading_conn(&conn, ed, 1).unwrap().current_page, Some(0));
        assert!(matches!(
            set_progress_conn(&conn, ed, 1, Some(101), None),
            Err(PortError::Progress(_))
        ));
        assert!(set_progress_conn(&conn, ed, 1, Some(1), Some(1)).is_err());
        assert_eq!(reading_conn(&conn, ed, 1).unwrap().current_page, Some(0));
        set_progress_conn(&conn, ed, 1, None, Some(100)).unwrap();
        let first = reading_conn(&conn, ed, 1).unwrap();
        assert_eq!(
            (first.current_page, first.progress_percentage),
            (None, Some(100))
        );
        assert_eq!(
            (
                first.status,
                first.stopped_at_page,
                first.started_on,
                first.finished_on
            ),
            (
                before.status,
                before.stopped_at_page,
                before.started_on,
                before.finished_on
            )
        );
        start_reread_conn(&conn, ed).unwrap();
        set_progress_conn(&conn, ed, 2, Some(100), None).unwrap();
        assert_eq!(
            reading_conn(&conn, ed, 1).unwrap().progress_percentage,
            Some(100)
        );
        set_progress_conn(&conn, ed, 2, None, None).unwrap();
        assert_eq!(reading_conn(&conn, ed, 2).unwrap().current_page, None);
        assert_eq!(
            reading_conn(&conn, ed, 2).unwrap().status,
            ReadingStatus::Reading
        );
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        set_progress_conn(&conn, ed, 1, Some(50), None).unwrap();
        conn.execute_batch("ROLLBACK").unwrap();
        assert_eq!(
            reading_conn(&conn, ed, 1).unwrap().progress_percentage,
            Some(100)
        );
    }

    #[test]
    fn progress_sql_bounds_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.db");
        let conn = Connection::open(&path).unwrap();
        configure_connection(&conn).unwrap();
        apply_structure(&conn).unwrap();
        let ed = insert_edition(&conn, "unread");
        set_status_conn(&conn, ed, ReadingStatus::Reading).unwrap();
        for total in [None, Some(0)] {
            conn.execute(
                "UPDATE edition SET pages=?1 WHERE id=?2",
                params![total, ed],
            )
            .unwrap();
            set_progress_conn(&conn, ed, 1, Some(i32::MAX), None).unwrap();
        }
        for bad in [
            "current_page=1.5",
            "current_page=-1",
            "current_page=2147483648",
            "current_page='abc'",
            "current_page=NULL, progress_percentage=50.5",
            "current_page=NULL, progress_percentage=101",
            "current_page=NULL, progress_percentage=-1",
            "current_page=0, progress_percentage=0",
        ] {
            assert!(
                conn.execute(&format!("UPDATE reading SET {bad}"), [])
                    .is_err(),
                "{bad}"
            );
        }
        drop(conn);
        let conn = Connection::open(&path).unwrap();
        assert_eq!(
            reading_conn(&conn, ed, 1).unwrap().current_page,
            Some(i32::MAX)
        );
    }

    #[test]
    fn legacy_progress_migration_is_lossless_idempotent_and_rejects_fractions() {
        for fractional in [false, true] {
            let conn = fresh_conn();
            let ed = insert_edition(&conn, "unread");
            conn.execute_batch("DROP TABLE reading; CREATE TABLE reading (
                id INTEGER PRIMARY KEY, edition_id INTEGER NOT NULL REFERENCES edition(id) ON DELETE CASCADE,
                number INTEGER NOT NULL DEFAULT 1 CHECK(number>=1), status TEXT NOT NULL,
                started_on TEXT, finished_on TEXT, stopped_at_page INTEGER,
                created_at TEXT DEFAULT CURRENT_TIMESTAMP, updated_at TEXT,
                current_page INTEGER, progress_percentage REAL, UNIQUE(edition_id,number));
                CREATE INDEX idx_reading_edition ON reading(edition_id);").unwrap();
            let value = if fractional { 50.5 } else { 50.0 };
            conn.execute("INSERT INTO reading(id,edition_id,number,status,progress_percentage,stopped_at_page) VALUES(99,?1,1,'paused',?2,12)", params![ed, value]).unwrap();
            if fractional {
                assert!(apply_structure(&conn).is_err());
                let p: f64 = conn
                    .query_row("SELECT progress_percentage FROM reading", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(p, 50.5);
            } else {
                apply_structure(&conn).unwrap();
                let ddl: String = conn
                    .query_row(
                        "SELECT sql FROM sqlite_master WHERE name='reading'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                apply_structure(&conn).unwrap();
                assert_eq!(
                    ddl,
                    conn.query_row::<String, _, _>(
                        "SELECT sql FROM sqlite_master WHERE name='reading'",
                        [],
                        |r| r.get(0)
                    )
                    .unwrap()
                );
                let r = reading_conn(&conn, ed, 1).unwrap();
                assert_eq!(
                    (r.progress_percentage, r.stopped_at_page, r.status),
                    (Some(50), Some(12), ReadingStatus::Paused)
                );
                assert_eq!(
                    conn.query_row::<i64, _, _>("SELECT id FROM reading", [], |r| r.get(0))
                        .unwrap(),
                    99
                );
                assert!(conn
                    .execute("UPDATE reading SET progress_percentage=50.5", [])
                    .is_err());
                assert!(conn
                    .execute("UPDATE reading SET current_page=1", [])
                    .is_err());
            }
        }
    }

    #[test]
    fn pre_progress_database_gets_nullable_integer_columns() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        let schema = crate::schema::SCHEMA_SQL
            .split("CREATE TABLE IF NOT EXISTS reading (")
            .nth(1)
            .unwrap()
            .split("\n);")
            .next()
            .unwrap();
        let old = schema
            .lines()
            .filter(|l| !l.contains("current_page") && !l.contains("progress_percentage"))
            .collect::<Vec<_>>()
            .join("\n");
        conn.execute_batch(&format!(
            "DROP TABLE reading; CREATE TABLE reading ({old}\n);"
        ))
        .unwrap();
        conn.execute(
            "INSERT INTO reading(edition_id,number,status) VALUES(?1,1,'read')",
            [ed],
        )
        .unwrap();
        apply_structure(&conn).unwrap();
        apply_structure(&conn).unwrap();
        let r = reading_conn(&conn, ed, 1).unwrap();
        assert_eq!((r.current_page, r.progress_percentage), (None, None));
        assert!(conn
            .execute("UPDATE reading SET current_page=1.5", [])
            .is_err());
    }

    /// Banco em memória com todo o schema aplicado (inclui a tabela `reading`).
    fn fresh_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        apply_structure(&conn).unwrap();
        conn
    }

    fn insert_edition(conn: &Connection, read_status: &str) -> i64 {
        conn.execute("INSERT INTO work (title) VALUES ('W')", [])
            .unwrap();
        let work_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO edition (work_id, title, read_status) VALUES (?1, 'T', ?2)",
            params![work_id, read_status],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn stop_estimates_pages_without_replacing_percentage_or_reviving_cleared_progress() {
        let conn = fresh_conn();
        let id = insert_edition(&conn, "unread");
        conn.execute("UPDATE edition SET pages=251 WHERE id=?1", [id]).unwrap();
        set_status_conn(&conn, id, ReadingStatus::Reading).unwrap();
        set_progress_conn(&conn, id, 1, None, Some(50)).unwrap();
        set_status_conn(&conn, id, ReadingStatus::Abandoned).unwrap();
        assert_eq!(reading_conn(&conn, id, 1).unwrap().stopped_at_page, Some(125));
        set_status_conn(&conn, id, ReadingStatus::Reading).unwrap();
        assert_eq!(reading_conn(&conn, id, 1).unwrap().progress_percentage, Some(50));
        set_progress_conn(&conn, id, 1, None, None).unwrap();
        set_status_conn(&conn, id, ReadingStatus::Paused).unwrap();
        assert_eq!(reading_conn(&conn, id, 1).unwrap().stopped_at_page, None);
    }

    #[test]
    fn ratings_migrate_once_and_the_shelf_uses_the_latest_rated_reading_per_work() {
        let conn = fresh_conn();
        let id = insert_edition(&conn, "read");
        conn.execute_batch("DROP TABLE reading_rating;
            UPDATE edition SET rating=3;
            INSERT INTO edition(work_id,title,read_status,rating) SELECT work_id,'Outra','read',5 FROM edition;
            INSERT INTO reading(edition_id,status,finished_on) VALUES
                (1,'read','2026-11-20'), (2,'read','2026-10-05');").unwrap();
        apply_structure(&conn).unwrap();
        start_reread_conn(&conn, id).unwrap();
        apply_structure(&conn).unwrap();
        assert_eq!(ratings_conn(&conn,None).unwrap(), vec![(1,1,3.0),(2,1,5.0)]);
        let shelf = crate::shelf::shelf_extras_conn(&conn).unwrap();
        assert_eq!(shelf.len(), 2);
        assert!(shelf.iter().all(|row| row.1 == Some(3.0)));
    }

    #[test]
    fn empty_edition_has_no_status() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        assert_eq!(status_for_edition_conn(&conn, ed).unwrap(), None);
        assert!(readings_for_edition_conn(&conn, ed).unwrap().is_empty());
    }

    #[test]
    fn set_status_creates_then_updates_the_latest_reading() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");

        // Sem leitura: cria a número 1.
        assert_eq!(
            set_status_conn(&conn, ed, ReadingStatus::Reading).unwrap(),
            1
        );
        assert_eq!(
            status_for_edition_conn(&conn, ed).unwrap(),
            Some(ReadingStatus::Reading)
        );

        // Com leitura: atualiza a mesma, não cria outra.
        assert_eq!(set_status_conn(&conn, ed, ReadingStatus::Read).unwrap(), 1);
        assert_eq!(readings_for_edition_conn(&conn, ed).unwrap().len(), 1);
        assert_eq!(
            status_for_edition_conn(&conn, ed).unwrap(),
            Some(ReadingStatus::Read)
        );
    }

    #[test]
    fn reread_adds_a_second_reading_and_drives_the_status() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        set_status_conn(&conn, ed, ReadingStatus::Read).unwrap();

        let n = start_reread_conn(&conn, ed).unwrap();
        assert_eq!(n, 2);
        // Status do livro passa a ser o da releitura em andamento (RN-02).
        assert_eq!(
            status_for_edition_conn(&conn, ed).unwrap(),
            Some(ReadingStatus::Reading)
        );
        assert_eq!(readings_for_edition_conn(&conn, ed).unwrap().len(), 2);
    }

    #[test]
    fn desktop_and_legacy_writes_share_the_current_status() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        for status in ReadingStatus::ALL {
            set_catalog_status_tx(&conn, ed, status).unwrap();
            assert_eq!(status_for_edition_conn(&conn, ed).unwrap(), Some(status));
            let detail = crate::books::get_detail_conn(&conn, ed).unwrap().unwrap();
            assert_eq!(
                detail.read_status,
                if status == ReadingStatus::Read {
                    "read"
                } else {
                    "unread"
                }
            );
        }
        crate::books::update_edition_tx(
            &conn,
            ed,
            &mai_core::domain::BookPatch {
                read_status: Some("read".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            status_for_edition_conn(&conn, ed).unwrap(),
            Some(ReadingStatus::Read)
        );
        assert_eq!(readings_for_edition_conn(&conn, ed).unwrap().len(), 1);
        assert!(matches!(
            set_catalog_status_tx(&conn, -1, ReadingStatus::Read),
            Err(PortError::NotFound(_))
        ));
    }

    #[test]
    fn bulk_and_goodreads_writes_also_update_reading() {
        use mai_core::domain::BulkUpdate;
        use mai_core::social::{GoodreadsRow, GoodreadsSyncOptions};
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        set_status_conn(&conn, ed, ReadingStatus::Paused).unwrap();

        // Atualização em lote (API): grava nas duas pontas.
        let bulk = BulkUpdate {
            edition_ids: vec![ed],
            tags: None,
            merge_tags: false,
            read_status: Some("read".into()),
            rating: None,
            rating_set: false,
        };
        crate::books::update_editions_bulk_tx(&conn, &bulk).unwrap();
        assert_eq!(
            status_for_edition_conn(&conn, ed).unwrap(),
            Some(ReadingStatus::Read)
        );

        // Importador Goodreads: cria lido e depois volta para "quero ler".
        let row = |shelf: &str| GoodreadsRow {
            title: "Livro GR".into(),
            authors: vec!["Autora GR".into()],
            isbn13: Some("9780306406157".into()),
            goodreads_id: Some("42".into()),
            exclusive_shelf: Some(shelf.into()),
            bookshelves: vec![],
            rating: None,
            publisher: None,
            pub_year: None,
            pages: None,
        };
        let opts = GoodreadsSyncOptions {
            create_missing: true,
            apply_read_status: true,
            force_read_status: true,
            dry_run: false,
            ..Default::default()
        };
        crate::social::sync_goodreads_conn(&conn, &[row("read")], &opts).unwrap();
        let gr: i64 = conn
            .query_row("SELECT id FROM edition WHERE title = 'Livro GR'", [], |r| {
                r.get(0)
            })
            .unwrap();
        crate::social::sync_goodreads_conn(&conn, &[row("to-read")], &opts).unwrap();
        assert_eq!(
            status_for_edition_conn(&conn, gr).unwrap(),
            Some(ReadingStatus::WantToRead)
        );
        let legacy: String = conn
            .query_row(
                "SELECT read_status FROM edition WHERE id = ?1",
                params![gr],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(legacy, "unread");
        crate::social::sync_goodreads_conn(&conn, &[row("read")], &opts).unwrap();
        assert_eq!(
            status_for_edition_conn(&conn, gr).unwrap(),
            Some(ReadingStatus::Read)
        );
    }

    #[test]
    fn legacy_unread_keeps_in_between_statuses() {
        use mai_core::domain::{BookPatch, BulkUpdate};
        let conn = fresh_conn();
        let paused = insert_edition(&conn, "unread");
        let abandoned = insert_edition(&conn, "unread");
        let read = insert_edition(&conn, "unread");
        set_catalog_status_tx(&conn, paused, ReadingStatus::Paused).unwrap();
        set_catalog_status_tx(&conn, abandoned, ReadingStatus::Abandoned).unwrap();
        set_catalog_status_tx(&conn, read, ReadingStatus::Read).unwrap();

        // API, um livro: "não lido" num Pausado não muda nada.
        let unread = BookPatch {
            read_status: Some("unread".into()),
            ..Default::default()
        };
        crate::books::update_edition_tx(&conn, paused, &unread).unwrap();
        assert_eq!(
            status_for_edition_conn(&conn, paused).unwrap(),
            Some(ReadingStatus::Paused)
        );

        // API em lote: Abandonado fica; Lido vira "quero ler".
        let bulk = BulkUpdate {
            edition_ids: vec![abandoned, read],
            tags: None,
            merge_tags: false,
            read_status: Some("unread".into()),
            rating: None,
            rating_set: false,
        };
        crate::books::update_editions_bulk_tx(&conn, &bulk).unwrap();
        assert_eq!(
            status_for_edition_conn(&conn, abandoned).unwrap(),
            Some(ReadingStatus::Abandoned)
        );
        assert_eq!(
            status_for_edition_conn(&conn, read).unwrap(),
            Some(ReadingStatus::WantToRead)
        );
        for ed in [paused, abandoned, read] {
            let col: String = conn
                .query_row(
                    "SELECT read_status FROM edition WHERE id = ?1",
                    params![ed],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(col, "unread");
        }

        // "Lido" continua valendo para qualquer status.
        let read_patch = BookPatch {
            read_status: Some("read".into()),
            ..Default::default()
        };
        crate::books::update_edition_tx(&conn, paused, &read_patch).unwrap();
        assert_eq!(
            status_for_edition_conn(&conn, paused).unwrap(),
            Some(ReadingStatus::Read)
        );
    }

    #[test]
    fn migration_seeds_reading_from_old_read_status() {
        let conn = fresh_conn();
        // Duas edições já na árvore antiga: uma 'read', uma 'unread'.
        let read_ed = insert_edition(&conn, "read");
        let unread_ed = insert_edition(&conn, "unread");

        // apply_structure migra; roda de novo para provar idempotência.
        apply_structure(&conn).unwrap();
        apply_structure(&conn).unwrap();

        assert_eq!(
            status_for_edition_conn(&conn, read_ed).unwrap(),
            Some(ReadingStatus::Read)
        );
        assert_eq!(status_for_edition_conn(&conn, unread_ed).unwrap(), None);
        // Idempotente: só uma leitura para a edição migrada.
        assert_eq!(readings_for_edition_conn(&conn, read_ed).unwrap().len(), 1);
    }

    #[test]
    fn all_readings_orders_by_edition_and_number() {
        let conn = fresh_conn();
        let ed1 = insert_edition(&conn, "unread");
        let ed2 = insert_edition(&conn, "unread");
        set_status_conn(&conn, ed2, ReadingStatus::Paused).unwrap();
        set_status_conn(&conn, ed1, ReadingStatus::Read).unwrap();
        start_reread_conn(&conn, ed1).unwrap();

        let all = all_readings_conn(&conn).unwrap();
        let keys: Vec<(i64, i32, ReadingStatus)> = all
            .into_iter()
            .map(|r| (r.edition_id, r.number, r.status))
            .collect();
        assert_eq!(
            keys,
            [
                (ed1, 1, ReadingStatus::Read),
                (ed1, 2, ReadingStatus::Reading),
                (ed2, 1, ReadingStatus::Paused),
            ]
        );
    }

    #[test]
    fn schema_rejects_non_positive_number_and_stopped_page() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        assert!(conn
            .execute(
                "INSERT INTO reading (edition_id, number, status) VALUES (?1, 0, 'reading')",
                params![ed],
            )
            .is_err());
        assert!(conn
            .execute(
                "INSERT INTO reading (edition_id, number, status, stopped_at_page)
                 VALUES (?1, 1, 'paused', 0)",
                params![ed],
            )
            .is_err());
    }

    #[test]
    fn schema_rejects_unknown_status_and_duplicate_number() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        assert!(conn
            .execute(
                "INSERT INTO reading (edition_id, number, status) VALUES (?1, 1, 'lido')",
                params![ed],
            )
            .is_err());
        set_status_conn(&conn, ed, ReadingStatus::Read).unwrap();
        assert!(conn
            .execute(
                "INSERT INTO reading (edition_id, number, status) VALUES (?1, 1, 'reading')",
                params![ed],
            )
            .is_err());
        assert_eq!(readings_for_edition_conn(&conn, ed).unwrap().len(), 1);
    }

    #[test]
    fn deleting_the_edition_deletes_its_readings() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        set_status_conn(&conn, ed, ReadingStatus::Read).unwrap();
        start_reread_conn(&conn, ed).unwrap();
        conn.execute("DELETE FROM edition WHERE id = ?1", params![ed])
            .unwrap();
        assert!(all_readings_conn(&conn).unwrap().is_empty());
    }

    #[test]
    fn writes_join_the_caller_transaction_without_committing_it() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
        set_status_conn(&conn, ed, ReadingStatus::Reading).unwrap();
        start_reread_conn(&conn, ed).unwrap();
        // Continua dentro da transação do chamador.
        assert!(!conn.is_autocommit());
        conn.execute_batch("ROLLBACK;").unwrap();
        assert!(readings_for_edition_conn(&conn, ed).unwrap().is_empty());
    }

    #[test]
    fn failed_write_rolls_back_and_leaves_no_open_transaction() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        conn.execute(
            "INSERT INTO reading (edition_id, number, status) VALUES (?1, ?2, 'read')",
            params![ed, i32::MAX],
        )
        .unwrap();
        let err = start_reread_conn(&conn, ed).unwrap_err();
        assert!(matches!(err, PortError::Conflict(_)), "{err:?}");
        assert!(conn.is_autocommit());
        assert_eq!(readings_for_edition_conn(&conn, ed).unwrap().len(), 1);
        // Edição inexistente: a FK recusa, e a transação própria é desfeita.
        assert!(set_status_conn(&conn, ed + 1000, ReadingStatus::Read).is_err());
        assert!(conn.is_autocommit());
    }

    #[test]
    fn failed_commit_rolls_back_and_frees_the_connection() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        // FK adiada: a edição inexistente só é recusada no COMMIT.
        conn.execute_batch("PRAGMA defer_foreign_keys = ON;")
            .unwrap();
        assert!(set_status_conn(&conn, ed + 1000, ReadingStatus::Read).is_err());
        assert!(conn.is_autocommit());
        assert!(all_readings_conn(&conn).unwrap().is_empty());
        // A conexão segue usável.
        assert_eq!(set_status_conn(&conn, ed, ReadingStatus::Read).unwrap(), 1);
    }

    #[test]
    fn invalid_status_error_does_not_echo_unbounded_text() {
        let conn = fresh_conn();
        let ed = insert_edition(&conn, "unread");
        // Banco editado por fora: tabela sem o CHECK de status.
        conn.execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        let long = "x".repeat(10_000);
        conn.execute(
            "INSERT INTO reading (edition_id, number, status) VALUES (?1, 1, ?2)",
            params![ed, long],
        )
        .unwrap();
        let msg = all_readings_conn(&conn).unwrap_err().to_string();
        assert!(
            msg.len() < 300,
            "mensagem longa demais: {} bytes",
            msg.len()
        );
    }
}
