//! Registro CSL da edição (decisao-csl): o que falta buscar, a gravação só no vazio e a chave de citação.

use mai_core::csl::{citation_key_base, key_suffix, Csl, CslFacts};
use mai_core::ports::PortError;
use rusqlite::{params, Connection, OptionalExtension};

fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}

/// Edições com DOI ou arXiv e sem registro CSL, as mais recentes primeiro (K5).
pub fn csl_pending_conn(conn: &Connection) -> Result<Vec<i64>, PortError> {
    let mut stmt = conn
        .prepare(
            "SELECT e.id FROM edition e
             WHERE e.csl_json IS NULL
               AND NOT EXISTS (SELECT 1 FROM file f WHERE f.edition_id=e.id AND lower(f.ext) IN ('txt','html','htm'))
               AND EXISTS (SELECT 1 FROM identifier i WHERE i.edition_id = e.id AND UPPER(i.scheme) IN ('DOI', 'ARXIV'))
             ORDER BY e.created_at DESC, e.id DESC",
        )
        .map_err(storage)?;
    let ids = stmt.query_map([], |r| r.get(0)).map_err(storage)?;
    ids.collect::<Result<_, _>>().map_err(storage)
}

/// O que a consulta do CSL precisa de uma edição ainda sem registro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CslTarget {
    pub title: String,
    pub item_type: String,
    /// `DOI:<doi>` e `ARXIV:<id>`, como no banco.
    pub identifiers: Vec<(String, String)>,
}

/// `None` se a edição não existe ou já tem registro.
pub fn csl_target_conn(conn: &Connection, edition_id: i64) -> Result<Option<CslTarget>, PortError> {
    let head: Option<(String, String)> = conn
        .query_row(
            "SELECT COALESCE(NULLIF(e.title, ''), w.title, ''), e.item_type FROM edition e JOIN work w ON w.id = e.work_id
             WHERE e.id = ?1 AND e.csl_json IS NULL",
            params![edition_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((title, item_type)) = head else { return Ok(None) };
    let mut stmt = conn
        .prepare("SELECT UPPER(scheme), value FROM identifier WHERE edition_id = ?1 AND UPPER(scheme) IN ('DOI', 'ARXIV')")
        .map_err(storage)?;
    let identifiers = stmt
        .query_map(params![edition_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(storage)?
        .collect::<Result<_, _>>()
        .map_err(storage)?;
    Ok(Some(CslTarget { title, item_type, identifiers }))
}

/// Grava o registro se a edição ainda não tem um: o tipo só muda junto com o primeiro registro (K4), as colunas
/// só no vazio, sem `updated_at`. Gera a chave de citação se faltar. Devolve `true` se gravou.
pub fn set_csl_tx(conn: &Connection, edition_id: i64, csl: &Csl) -> Result<bool, PortError> {
    let changed = conn
        .execute(
            "UPDATE edition SET
               item_type = ?2, csl_json = ?3,
               container_title = COALESCE(NULLIF(container_title, ''), ?4),
               issued = COALESCE(issued, ?5),
               volume = COALESCE(NULLIF(volume, ''), ?6),
               issue  = COALESCE(NULLIF(issue, ''), ?7),
               page   = COALESCE(NULLIF(page, ''), ?8)
             WHERE id = ?1 AND csl_json IS NULL",
            params![edition_id, csl.item_type, csl.json, csl.container_title, csl.issued, csl.volume, csl.issue, csl.page],
        )
        .map_err(storage)?;
    if changed == 1 {
        let base = citation_key_base(csl.first_family.as_deref(), csl.year, csl.title.as_deref());
        ensure_citation_key_tx(conn, edition_id, &base)?;
    }
    Ok(changed == 1)
}

/// O tipo CSL de cada edição, para o filtro Livros/Artigos (LA-2).
pub fn item_types_conn(conn: &Connection) -> Result<Vec<(i64, String)>, PortError> {
    let mut stmt = conn.prepare("SELECT id, item_type FROM edition").map_err(storage)?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}

/// Onde o registro CSL guarda o subtipo de artigo enquanto a edição está marcada como livro (`custom`, o
/// campo livre do CSL-JSON 1.0.2).
const SAVED_ARTICLE_TYPE: &str = "$.custom.\"mai-article-type\"";

/// LA-5: marca uma edição como artigo ou como livro, na coluna e no `type` do registro CSL, quando ele
/// existe. Ao virar livro, um subtipo de artigo (`article-journal`, `paper-conference`…) fica guardado no
/// registro; ao voltar a artigo, ele é restaurado, e sem ele o tipo é `article`. Um artigo marcado de novo
/// como artigo fica como está. Devolve `false` se a edição
/// não existe.
pub fn set_article_tx(conn: &Connection, edition_id: i64, article: bool) -> Result<bool, PortError> {
    let current: Option<(String, Option<String>)> = conn
        .query_row(
            &format!("SELECT item_type, json_extract(csl_json, '{SAVED_ARTICLE_TYPE}') FROM edition WHERE id = ?1"),
            params![edition_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((current, saved)) = current else { return Ok(false) };
    let is_article = |t: &str| mai_core::csl::kind(t) == mai_core::csl::Kind::Article;
    let update = |record: &str, item_type: &str, saved: Option<&str>| {
        let sql = format!(
            "UPDATE edition SET item_type = ?2,
               csl_json = CASE WHEN csl_json IS NULL THEN NULL ELSE {record} END
             WHERE id = ?1"
        );
        match saved {
            Some(saved) => conn.execute(&sql, params![edition_id, item_type, saved]),
            None => conn.execute(&sql, params![edition_id, item_type]),
        }
        .map_err(storage)
    };
    if article {
        let restored = saved
            .filter(|t| is_article(t))
            .or_else(|| is_article(&current).then(|| current.clone()))
            .unwrap_or_else(|| "article".into());
        let record = format!("json_remove(json_set(csl_json, '$.type', ?2), '{SAVED_ARTICLE_TYPE}')");
        update(&record, &restored, None)?;
    } else if is_article(&current) && current != "article" {
        let record = format!("json_set(csl_json, '$.type', ?2, '{SAVED_ARTICLE_TYPE}', ?3)");
        update(&record, "book", Some(&current))?;
    } else {
        update("json_set(csl_json, '$.type', ?2)", "book", None)?;
    }
    Ok(true)
}

/// Marca a consulta como feita sem dados (DOI inexistente nos catálogos ou de outra obra): o registro mínimo
/// não muda o tipo nem as colunas, e a edição não é consultada de novo.
pub fn mark_csl_done_tx(conn: &Connection, edition_id: i64, minimal_json: &str) -> Result<bool, PortError> {
    let changed = conn
        .execute("UPDATE edition SET csl_json = ?2 WHERE id = ?1 AND csl_json IS NULL", params![edition_id, minimal_json])
        .map_err(storage)?;
    Ok(changed == 1)
}

/// A chave de uma edição que tem registro completo e ainda não tem chave (depois de uma mesclagem).
pub fn ensure_key_from_record_tx(conn: &Connection, edition_id: i64) -> Result<(), PortError> {
    type Parts = (Option<String>, Option<String>, Option<i32>, Option<String>);
    let parts: Option<Parts> = conn
        .query_row(
            "SELECT json_extract(csl_json, '$.author[0].family'), json_extract(csl_json, '$.author[0].literal'),
                    json_extract(csl_json, '$.issued.\"date-parts\"[0][0]'), json_extract(csl_json, '$.title')
             FROM edition WHERE id = ?1 AND citation_key IS NULL AND json_extract(csl_json, '$.title') IS NOT NULL",
            params![edition_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((family, literal, year, title)) = parts else { return Ok(()) };
    let family = family.or_else(|| literal.and_then(|l| l.split_whitespace().last().map(str::to_string)));
    ensure_citation_key_tx(conn, edition_id, &citation_key_base(family.as_deref(), year, title.as_deref()))
}

/// Chave de citação única: `base`, depois `base` + `a`, `b`… Nunca troca uma chave existente.
pub fn ensure_citation_key_tx(conn: &Connection, edition_id: i64, base: &str) -> Result<(), PortError> {
    let taken: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT citation_key FROM edition WHERE citation_key >= ?1 AND citation_key < ?1 || '{'")
            .map_err(storage)?;
        let keys = stmt.query_map(params![base], |r| r.get(0)).map_err(storage)?;
        keys.collect::<Result<_, _>>().map_err(storage)?
    };
    let free = std::iter::once(base.to_string())
        .chain((0..).map(|n| format!("{base}{}", key_suffix(n))))
        .find(|key| !taken.contains(key))
        .unwrap_or_else(|| base.to_string());
    conn.execute("UPDATE edition SET citation_key = ?2 WHERE id = ?1 AND citation_key IS NULL", params![edition_id, free])
        .map_err(storage)?;
    Ok(())
}

pub fn csl_view_conn(conn: &Connection, edition_id: i64) -> Result<Option<CslFacts>, PortError> {
    conn.query_row(
        "SELECT item_type, NULLIF(container_title, ''), issued, NULLIF(volume, ''), NULLIF(issue, ''), NULLIF(page, ''),
                citation_key
         FROM edition WHERE id = ?1",
        params![edition_id],
        |r| {
            Ok(CslFacts {
                item_type: r.get(0)?,
                container_title: r.get(1)?,
                issued: r.get(2)?,
                volume: r.get(3)?,
                issue: r.get(4)?,
                page: r.get(5)?,
                citation_key: r.get(6)?,
            })
        },
    )
    .optional()
    .map_err(storage)
}
