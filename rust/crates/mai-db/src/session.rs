//! Persistência de sessões de leitura (RF-PRG-02).

use chrono::NaiveDate;
use mai_core::{
    ports::PortError,
    session::{validate_session, ReadingSession, SessionError},
};
use rusqlite::{params, Connection, OptionalExtension};

type ReadingContext = (i64, Option<i32>, Option<String>, Option<String>);

fn storage(error: rusqlite::Error) -> PortError {
    PortError::Storage(error.to_string())
}

fn valid_date(value: &str) -> Result<NaiveDate, PortError> {
    if value.len() != 10 {
        return Err(SessionError::InvalidDate.into());
    }
    NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| SessionError::InvalidDate.into())
}

/// Insere a sessão e atualiza o progresso por página na mesma transação.
/// Não altera status, datas ou `stopped_at_page`.
pub fn create_session_conn(
    conn: &Connection,
    edition_id: i64,
    reading_number: i32,
    date: &str,
    start_page: i32,
    end_page: i32,
    duration_seconds: i64,
) -> Result<i64, PortError> {
    let session_date = valid_date(date)?;
    crate::reading::in_immediate_tx(conn, || {
        let reading: Option<ReadingContext> = conn.query_row(
            "SELECT r.id, e.pages, r.started_on, r.finished_on FROM reading r JOIN edition e ON e.id=r.edition_id WHERE r.edition_id=?1 AND r.number=?2",
            params![edition_id, reading_number],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).optional().map_err(storage)?;
        let (reading_id, total, started_on, finished_on) =
            reading.ok_or_else(|| PortError::NotFound("reading".into()))?;
        validate_session(start_page, end_page, duration_seconds, total)?;
        if started_on
            .as_deref()
            .is_some_and(|value| valid_date(value).map_or(true, |start| session_date < start))
            || finished_on
                .as_deref()
                .is_some_and(|value| valid_date(value).map_or(true, |finish| session_date > finish))
        {
            return Err(SessionError::InvalidDate.into());
        }
        conn.execute(
            "INSERT INTO reading_session(reading_id,session_date,start_page,end_page,duration_seconds) VALUES(?1,?2,?3,?4,?5)",
            params![reading_id, date, start_page, end_page, duration_seconds],
        ).map_err(storage)?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "UPDATE reading SET current_page=?1, progress_percentage=NULL, updated_at=CURRENT_TIMESTAMP
             WHERE id=?2 AND (current_page IS NULL OR current_page < ?1)
               AND NOT EXISTS (SELECT 1 FROM reading_session WHERE reading_id=?2 AND session_date > ?3)",
            params![end_page, reading_id, date],
        ).map_err(storage)?;
        Ok(id)
    })
}

/// Histórico da leitura indicada, mesmo quando o status já mudou.
pub fn sessions_for_reading_conn(
    conn: &Connection,
    edition_id: i64,
    reading_number: i32,
) -> Result<Vec<ReadingSession>, PortError> {
    query_sessions(conn, Some(edition_id), Some(reading_number))
}

pub fn sessions_for_edition_conn(
    conn: &Connection,
    edition_id: i64,
) -> Result<Vec<ReadingSession>, PortError> {
    query_sessions(conn, Some(edition_id), None)
}

pub fn all_sessions_conn(conn: &Connection) -> Result<Vec<ReadingSession>, PortError> {
    query_sessions(conn, None, None)
}

fn query_sessions(conn: &Connection, edition_id: Option<i64>, number: Option<i32>) -> Result<Vec<ReadingSession>, PortError> {
    let filter = if edition_id.is_some() { "r.edition_id=?1" } else { "?1 IS NULL" };
    let mut statement = conn.prepare(&format!(
        "SELECT s.id, r.edition_id, r.number, s.session_date, s.start_page, s.end_page, s.duration_seconds
         FROM reading_session s JOIN reading r ON r.id=s.reading_id
         WHERE {filter} AND (?2 IS NULL OR r.number=?2) ORDER BY r.edition_id, r.number, s.session_date, s.id"
    )).map_err(storage)?;
    let rows = statement
        .query_map(params![edition_id, number], |row| {
            Ok(ReadingSession {
                id: row.get(0)?,
                edition_id: row.get(1)?,
                reading_number: row.get(2)?,
                date: row.get(3)?,
                start_page: row.get(4)?,
                end_page: row.get(5)?,
                duration_seconds: row.get(6)?,
            })
        })
        .map_err(storage)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(storage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema;

    fn fixture() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::apply_migrations(&conn).unwrap();
        conn.execute_batch("INSERT INTO work(id,title) VALUES(1,'Livro'); INSERT INTO edition(id,work_id,pages) VALUES(2,1,200); INSERT INTO reading(id,edition_id,number,status,started_on) VALUES(3,2,1,'reading','2026-12-01');").unwrap();
        conn
    }

    #[test]
    fn backdated_session_keeps_progress_and_both_history_entries() {
        let conn = fixture();
        create_session_conn(&conn, 2, 1, "2026-12-10", 50, 120, 900).unwrap();
        create_session_conn(&conn, 2, 1, "2026-12-03", 0, 50, 600).unwrap();
        let sessions = sessions_for_reading_conn(&conn, 2, 1).unwrap();
        assert_eq!(sessions.iter().map(|s| s.end_page).collect::<Vec<_>>(), [50, 120]);
        let page: i32 = conn.query_row("SELECT current_page FROM reading WHERE id=3", [], |r| r.get(0)).unwrap();
        assert_eq!(page, 120);
    }

    #[test]
    fn session_and_progress_are_atomic_and_status_changes_preserve_history() {
        let conn = fixture();
        conn.execute("UPDATE reading SET progress_percentage=40 WHERE id=3", [])
            .unwrap();
        let id = create_session_conn(&conn, 2, 1, "2026-12-10", 50, 75, 1800).unwrap();
        assert!(id > 0);
        let progress: (Option<i32>, Option<i32>, String) = conn
            .query_row(
                "SELECT current_page,progress_percentage,status FROM reading WHERE id=3",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(progress, (Some(75), None, "reading".into()));
        conn.execute("UPDATE reading SET status='read' WHERE id=3", [])
            .unwrap();
        let sessions = sessions_for_reading_conn(&conn, 2, 1).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].end_page, 75);
        assert!(crate::reading::set_date_conn(
            &conn,
            2,
            1,
            crate::reading::ReadingDateField::Started,
            Some("2026-12-11")
        )
        .is_err());
        assert_eq!(
            crate::reading::reading_conn(&conn, 2, 1)
                .unwrap()
                .started_on
                .as_deref(),
            Some("2026-12-01")
        );
    }

    #[test]
    fn rejected_sessions_do_not_change_progress() {
        let conn = fixture();
        for (date, start, end, duration) in [
            ("2026-02-30", 0, 10, 60),
            ("2026-11-30", 0, 10, 60),
            ("2026-12-10", 20, 10, 60),
            ("2026-12-10", 0, 201, 60),
            ("2026-12-10", 0, 10, 0),
        ] {
            assert!(create_session_conn(&conn, 2, 1, date, start, end, duration).is_err());
        }
        assert!(sessions_for_reading_conn(&conn, 2, 1).unwrap().is_empty());
        let page: Option<i32> = conn
            .query_row("SELECT current_page FROM reading WHERE id=3", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(page, None);
    }
}
