//! Importação por identificador e exportação BibTeX (SPEC-DB): duplicata por arXiv, anexo do PDF baixado,
//! chave de citação de edição sem registro e as linhas da exportação.

use mai_core::bibtex::BibRef;
use mai_core::csl::citation_key_base;
use mai_core::matching::UNKNOWN_AUTHOR;
use mai_core::ports::PortError;
use rusqlite::{params, Connection, OptionalExtension};

use crate::csl::{ensure_citation_key_tx, ensure_key_from_record_tx};
use crate::time::now_utc_sqlite;

fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}

/// Edições com o id do arXiv `id` (normalizado).
pub fn edition_ids_by_arxiv_conn(conn: &Connection, id: &str) -> Result<Vec<i64>, PortError> {
    let mut stmt = conn
        .prepare("SELECT DISTINCT edition_id FROM identifier WHERE UPPER(scheme) = 'ARXIV' AND LOWER(value) = LOWER(?1)")
        .map_err(storage)?;
    let rows = stmt.query_map(params![id], |r| r.get(0)).map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}

/// A chave de citação da edição, se já houver.
pub fn citation_key_conn(conn: &Connection, edition_id: i64) -> Result<Option<String>, PortError> {
    conn.query_row("SELECT citation_key FROM edition WHERE id = ?1", params![edition_id], |r| r.get(0))
        .optional()
        .map_err(storage)
        .map(Option::flatten)
}

/// Resultado de [`attach_pdf_tx`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachRow {
    Inserted,
    /// O mesmo arquivo (hash) já está no acervo, na edição indicada (ou solto).
    SameHash(Option<i64>),
}

/// DB-6: liga o PDF baixado à edição, sem extração. `format` vira `pdf` se estiver vazio.
pub fn attach_pdf_tx(conn: &Connection, edition_id: i64, path: &str, size: u64, sha256: &str) -> Result<AttachRow, PortError> {
    attach_file_tx(conn, edition_id, path, size, sha256, "pdf")
}

fn attach_file_tx(conn: &Connection, edition_id: i64, path: &str, size: u64, sha256: &str, ext: &str) -> Result<AttachRow, PortError> {
    let mime = if ext == "epub" { "application/epub+zip" } else { "application/pdf" };
    let existing: Option<Option<i64>> = conn
        .query_row("SELECT edition_id FROM file WHERE sha256 = ?1 LIMIT 1", params![sha256], |r| r.get(0))
        .optional()
        .map_err(storage)?;
    if let Some(owner) = existing {
        return Ok(AttachRow::SameHash(owner));
    }
    let exists: bool = conn
        .query_row("SELECT 1 FROM edition WHERE id = ?1", params![edition_id], |_| Ok(true))
        .optional()
        .map_err(storage)?
        .unwrap_or(false);
    if !exists {
        return Err(PortError::NotFound(format!("edição {edition_id}")));
    }
    let now = now_utc_sqlite();
    conn.execute(
        "INSERT INTO file(edition_id, path, ext, size_bytes, sha256, mime, drm, added_at, last_seen)
         VALUES (?1, ?2, ?6, ?3, ?4, ?7, 0, ?5, ?5)",
        params![edition_id, path, size as i64, sha256, now, ext, mime],
    )
    .map_err(storage)?;
    conn.execute("UPDATE edition SET format = ?2 WHERE id = ?1 AND (format IS NULL OR format = '')", params![edition_id, ext])
        .map_err(storage)?;
    Ok(AttachRow::Inserted)
}

pub fn set_origin_tx(conn: &Connection, path: &str, kind: &str, host: Option<&str>) -> Result<(), PortError> {
    let n = conn.execute(
        "INSERT INTO file_origin(file_id, kind, host) SELECT id, ?2, ?3 FROM file WHERE path = ?1",
        params![path, kind, host],
    ).map_err(storage)?;
    if n != 1 { return Err(PortError::NotFound("anexo".into())); }
    Ok(())
}

pub fn link_original_tx(conn: &Connection, edition: i64, path: &str, size: u64, sha: &str) -> Result<AttachRow, PortError> {
    let reserved: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM organize_op WHERE status NOT IN ('reverted', 'skipped')
         AND ?1 IN (src_path, dst_path, displaced_keep_path, staging_tmp_path))", [path], |r| r.get(0)
    ).map_err(storage)?;
    if reserved { return Err(PortError::Conflict("organizador".into())); }
    if relink_pdf_tx(conn, edition, path, sha, true)? { return Ok(AttachRow::Inserted); }
    let ext = if path.to_ascii_lowercase().ends_with(".epub") { "epub" } else { "pdf" };
    let row = attach_file_tx(conn, edition, path, size, sha, ext)?;
    if row == AttachRow::Inserted { set_origin_tx(conn, path, "linked", None)?; }
    Ok(row)
}

/// Solta somente a versão que a pessoa viu. A linha reserva caminho e hash para o vigia.
pub fn unlink_tx(conn: &Connection, edition: i64, file: &mai_core::domain::FileRow) -> Result<(), PortError> {
    let changed = conn.execute(
        "UPDATE file SET edition_id = NULL WHERE edition_id = ?1 AND id = ?2 AND path = ?3 AND sha256 IS ?4
         AND NOT EXISTS (SELECT 1 FROM organize_op WHERE (src_path = ?3 OR dst_path = ?3 OR displaced_file_id = ?2)
                         AND status IN ('moving', 'rolling_back', 'done'))",
        params![edition, file.id, file.path, file.sha256],
    ).map_err(storage)?;
    if changed != 1 {
        return Err(PortError::Conflict("vínculo alterado ou protegido pelo organizador".into()));
    }
    Ok(())
}

/// Só recupera o próprio arquivo solto, conferido novamente pelo serviço.
pub fn relink_pdf_tx(conn: &Connection, edition: i64, path: &str, sha: &str, linked: bool) -> Result<bool, PortError> {
    let changed = conn.execute(
        "UPDATE file SET edition_id = ?1 WHERE edition_id IS NULL AND path = ?2 AND sha256 = ?3
         AND EXISTS (SELECT 1 FROM file_origin WHERE file_id = file.id AND kind = 'linked') = ?4",
        params![edition, path, sha, linked],
    ).map_err(storage)?;
    if changed == 1 {
        conn.execute("UPDATE edition SET format = (SELECT ext FROM file WHERE path = ?2) WHERE id = ?1 AND COALESCE(format, '') = ''", params![edition, path])
            .map_err(storage)?;
    }
    Ok(changed == 1)
}

/// Desfaz [`attach_pdf_tx`] quando o arquivo não pôde ser publicado.
pub fn detach_file_tx(conn: &Connection, path: &str) -> Result<(), PortError> {
    conn.execute("DELETE FROM file WHERE path = ?1", params![path]).map_err(storage)?;
    Ok(())
}

/// O marcador de autor ausente ("Desconhecido") não é autor: não vai para a chave nem para o `.bib`.
fn real_author(name: &str) -> bool {
    !name.trim().is_empty() && !name.trim().eq_ignore_ascii_case(UNKNOWN_AUTHOR)
}

fn first_author(conn: &Connection, edition_id: i64) -> Result<Option<String>, PortError> {
    conn.query_row(
        "SELECT a.name FROM edition e JOIN work_author wa ON wa.work_id = e.work_id JOIN author a ON a.id = wa.author_id
         WHERE e.id = ?1 AND trim(a.name) <> '' AND lower(trim(a.name)) <> lower(?2) ORDER BY a.id LIMIT 1",
        params![edition_id, UNKNOWN_AUTHOR],
        |r| r.get(0),
    )
    .optional()
    .map_err(storage)
}

/// DB-9: garante a chave de citação. Com registro CSL, pela regra de sempre; sem ele, pelo primeiro autor,
/// ano e título da própria edição. Nunca troca uma chave existente.
pub fn ensure_key_from_edition_tx(conn: &Connection, edition_id: i64) -> Result<(), PortError> {
    ensure_key_from_record_tx(conn, edition_id)?;
    let row: Option<(String, Option<i32>)> = conn
        .query_row(
            "SELECT title, pub_year FROM edition WHERE id = ?1 AND citation_key IS NULL",
            params![edition_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((title, year)) = row else { return Ok(()) };
    let author = first_author(conn, edition_id)?;
    let family = author.as_deref().and_then(|a| a.split_whitespace().last());
    ensure_citation_key_tx(conn, edition_id, &citation_key_base(family, year, Some(&title)))
}

/// As linhas da exportação, na ordem de `ids`; ids que não existem são ignorados.
pub fn bib_refs_conn(conn: &Connection, ids: &[i64]) -> Result<Vec<BibRef>, PortError> {
    let mut edition = conn
        .prepare(
            "SELECT citation_key, item_type, csl_json, title, pub_year, publisher, container_title, volume, issue, page
             FROM edition WHERE id = ?1",
        )
        .map_err(storage)?;
    let mut identifiers = conn.prepare("SELECT UPPER(scheme), value FROM identifier WHERE edition_id = ?1 ORDER BY id").map_err(storage)?;
    let mut authors = conn
        .prepare(
            "SELECT a.name FROM edition e JOIN work_author wa ON wa.work_id = e.work_id JOIN author a ON a.id = wa.author_id
             WHERE e.id = ?1 ORDER BY a.id",
        )
        .map_err(storage)?;
    let mut out = Vec::new();
    for &id in ids {
        let Some(mut r) = edition
            .query_row(params![id], |row| {
                Ok(BibRef {
                    key: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    item_type: row.get(1)?,
                    csl_json: row.get(2)?,
                    title: row.get(3)?,
                    year: row.get(4)?,
                    publisher: row.get(5)?,
                    container_title: row.get(6)?,
                    volume: row.get(7)?,
                    issue: row.get(8)?,
                    page: row.get(9)?,
                    ..Default::default()
                })
            })
            .optional()
            .map_err(storage)?
        else {
            continue;
        };
        let ids: Vec<(String, String)> =
            identifiers.query_map(params![id], |row| Ok((row.get(0)?, row.get(1)?))).map_err(storage)?.collect::<Result<_, _>>().map_err(storage)?;
        for (scheme, value) in ids {
            let slot = match scheme.as_str() {
                "DOI" => &mut r.doi,
                "ISBN13" | "ISBN10" | "ISBN" => &mut r.isbn,
                "ISSN" => &mut r.issn,
                "ARXIV" => &mut r.arxiv,
                _ => continue,
            };
            slot.get_or_insert(value);
        }
        let names: Vec<String> = authors.query_map(params![id], |row| row.get(0)).map_err(storage)?.collect::<Result<_, _>>().map_err(storage)?;
        r.authors = names.into_iter().filter(|n| real_author(n)).collect();
        out.push(r);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::configure_connection(&conn).unwrap();
        crate::schema::apply_structure(&conn).unwrap();
        conn
    }

    #[test]
    fn keys_without_record_and_bib_rows() {
        let conn = db();
        conn.execute_batch(
            "INSERT INTO work(id, title) VALUES (1, 'Dom Casmurro'), (2, 'Dom Casmurro');
             INSERT INTO edition(id, work_id, title, pub_year, publisher) VALUES (1, 1, 'Dom Casmurro', 1899, 'Garnier'), (2, 2, 'Dom Casmurro', 1899, NULL);
             INSERT INTO author(id, name) VALUES (1, 'Machado de Assis');
             INSERT INTO work_author(work_id, author_id) VALUES (1, 1), (2, 1);
             INSERT INTO identifier(edition_id, scheme, value) VALUES (1, 'ISBN13', '9788535910663'), (1, 'ARXIV', '2401.12345');",
        )
        .unwrap();
        ensure_key_from_edition_tx(&conn, 1).unwrap();
        ensure_key_from_edition_tx(&conn, 2).unwrap();
        ensure_key_from_edition_tx(&conn, 1).unwrap();
        let refs = bib_refs_conn(&conn, &[1, 2, 99]).unwrap();
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].key, "assis1899dom");
        assert_eq!(refs[1].key, "assis1899doma", "mesma base ganha sufixo");
        assert_eq!(refs[0].authors, ["Machado de Assis"]);
        assert_eq!(refs[0].isbn.as_deref(), Some("9788535910663"));
        assert_eq!(refs[0].arxiv.as_deref(), Some("2401.12345"));
        assert_eq!(edition_ids_by_arxiv_conn(&conn, "2401.12345").unwrap(), [1]);
    }

    #[test]
    fn placeholder_author_is_not_an_author() {
        let conn = db();
        conn.execute_batch(
            "INSERT INTO work(id, title) VALUES (1, 'Guia prático');
             INSERT INTO edition(id, work_id, title, pub_year) VALUES (1, 1, 'Guia prático', 2020);
             INSERT INTO author(id, name) VALUES (1, 'Desconhecido');
             INSERT INTO work_author(work_id, author_id) VALUES (1, 1);",
        )
        .unwrap();
        ensure_key_from_edition_tx(&conn, 1).unwrap();
        let refs = bib_refs_conn(&conn, &[1]).unwrap();
        assert!(refs[0].authors.is_empty());
        assert!(!refs[0].key.contains("desconhecido"), "{}", refs[0].key);
    }

    #[test]
    fn attach_inserts_once_and_reports_same_hash() {
        let conn = db();
        conn.execute_batch("INSERT INTO work(id, title) VALUES (1, 'A'); INSERT INTO edition(id, work_id, title) VALUES (1, 1, 'A'), (2, 1, 'B');").unwrap();
        assert_eq!(attach_pdf_tx(&conn, 1, "/u/a.pdf", 10, "abc").unwrap(), AttachRow::Inserted);
        assert_eq!(attach_pdf_tx(&conn, 2, "/u/b.pdf", 10, "abc").unwrap(), AttachRow::SameHash(Some(1)));
        let format: String = conn.query_row("SELECT format FROM edition WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(format, "pdf");
        assert!(attach_pdf_tx(&conn, 99, "/u/c.pdf", 10, "def").is_err());
        detach_file_tx(&conn, "/u/a.pdf").unwrap();
        let files: i64 = conn.query_row("SELECT COUNT(*) FROM file", [], |r| r.get(0)).unwrap();
        assert_eq!(files, 0);
    }
}
