//! Projeções da edição para leitura e gravação do editor bibliográfico.
use crate::{books, shelf};
use mai_core::bibliography::{self, Fields, FIELDS};
use mai_core::domain::{BookPatch, EditionDetail, IdentifierRow};
use mai_core::ports::PortError;
use rusqlite::{params, Connection};
use serde_json::Value;

fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}

#[derive(serde::Serialize)]
pub struct State {
    pub work: i64,
    pub fields: Fields,
    pub record: Value,
    identifiers: Vec<IdentifierRow>,
}

fn scheme(name: &str) -> String {
    match name.to_ascii_uppercase().as_str() {
        "ISBN10" | "ISBN13" => "ISBN".into(),
        other => other.into(),
    }
}

fn detail_and_record(conn: &Connection, id: i64) -> Result<(EditionDetail, Value), PortError> {
    let detail =
        books::get_detail_conn(conn, id)?.ok_or_else(|| PortError::NotFound("edição".into()))?;
    let raw: String = conn
        .query_row(
            "SELECT COALESCE(csl_json,'{}') FROM edition WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .map_err(storage)?;
    let record: Value = serde_json::from_str(&raw).map_err(|_| PortError::Storage("CSL".into()))?;
    Ok((detail, record))
}

/// A ficha local distingue o resumo da edição da sinopse da obra. Não inclui o JSON de origem.
pub struct Overview {
    pub edition: EditionDetail,
    pub abstract_text: Option<String>,
    pub keywords: Option<String>,
}

pub fn overview(conn: &Connection, id: i64) -> Result<Overview, PortError> {
    let (edition, record) = detail_and_record(conn, id)?;
    let text = |key: &str| {
        record[key].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| s.replace('\0', "�"))
    };
    Ok(Overview { edition, abstract_text: text("abstract"), keywords: text("keyword") })
}

pub fn read(conn: &Connection, id: i64) -> Result<State, PortError> {
    let (detail, record) = detail_and_record(conn, id)?;
    let mut fields = Fields::new();
    for &(key, _) in FIELDS {
        let v = &record[key];
        let text = match key {
            "type" => detail.csl.item_type.clone(),
            "title" => detail.title.clone(),
            "subtitle" => detail.subtitle.clone(),
            "publisher" => detail.publisher.clone().unwrap_or_default(),
            "container-title" => detail.csl.container_title.clone().unwrap_or_default(),
            "volume" => detail.csl.volume.clone().unwrap_or_default(),
            "issue" => detail.csl.issue.clone().unwrap_or_default(),
            "page" => detail.csl.page.clone().unwrap_or_default(),
            "citation_key" => detail.csl.citation_key.clone().unwrap_or_default(),
            "issued" => detail
                .csl
                .issued
                .clone()
                .or_else(|| detail.year.map(|y| format!("{y:04}")))
                .unwrap_or_default(),
            "accessed" => bibliography::date_text(v),
            "author" if !v.is_array() => detail.authors.join("\n"),
            k if bibliography::is_role(k) => bibliography::names(v),
            "DOI" | "ISBN" | "PMID" | "ISSN" => detail
                .identifiers
                .iter()
                .find(|i| scheme(&i.scheme) == key)
                .map(|i| i.value.clone())
                .unwrap_or_else(|| v.as_str().unwrap_or_default().to_owned()),
            _ => v.as_str().unwrap_or_default().to_owned(),
        };
        fields.insert(key.into(), text);
    }
    Ok(State {
        work: detail.work_id,
        fields,
        record,
        identifiers: detail.identifiers,
    })
}

fn separate_work(conn: &Connection, id: i64, work: i64) -> Result<(), PortError> {
    let shared: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM edition WHERE work_id=?1 AND id<>?2)",
            params![work, id],
            |r| r.get(0),
        )
        .map_err(storage)?;
    if !shared {
        return Ok(());
    }
    conn.execute("INSERT INTO work(title,sort_title,language,description) SELECT title,sort_title,language,description FROM work WHERE id=?1",[work]).map_err(storage)?;
    let new = conn.last_insert_rowid();
    conn.execute("INSERT INTO work_author(work_id,author_id,role) SELECT ?1,author_id,role FROM work_author WHERE work_id=?2",[new,work]).map_err(storage)?;
    conn.execute("INSERT INTO series_entry(series_id,work_id,position) SELECT series_id,?1,position FROM series_entry WHERE work_id=?2",[new,work]).map_err(storage)?;
    conn.execute("UPDATE edition SET work_id=?1 WHERE id=?2", [new, id])
        .map_err(storage)?;
    Ok(())
}

pub fn save_tx(
    conn: &Connection,
    id: i64,
    state: &State,
    patch: &Fields,
    legacy_isbn: Option<&str>,
) -> Result<(), PortError> {
    let f = &state.fields;
    let changed = |key: &str| patch.contains_key(key);
    let set = |key: &str| changed(key).then(|| f[key].clone());
    if changed("DOI")
        && !f["DOI"].is_empty()
        && shelf::edition_ids_by_doi_conn(conn, &f["DOI"])?
            .iter()
            .any(|&n| n != id)
    {
        return Err(PortError::Conflict("doi".into()));
    }
    if changed("ISBN") && !f["ISBN"].is_empty() {
        for code in std::iter::once(f["ISBN"].as_str()).chain(legacy_isbn) {
            if shelf::edition_ids_by_isbn_conn(conn, code)?
                .iter()
                .any(|&n| n != id)
            {
                return Err(PortError::Conflict("isbn".into()));
            }
        }
    }
    if changed("citation_key") && !f["citation_key"].is_empty() {
        let taken: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM edition WHERE citation_key=?1 AND id<>?2)",
                params![f["citation_key"], id],
                |r| r.get(0),
            )
            .map_err(storage)?;
        if taken {
            return Err(PortError::Conflict("key".into()));
        }
    }
    if changed("author") || changed("title") {
        separate_work(conn, id, state.work)?;
    }
    // ISSN é compartilhado pelo periódico. Quando editado, migra de identifier (único) para CSL.
    let identifiers = ["DOI", "ISBN", "PMID", "ISSN"]
        .iter()
        .any(|k| changed(k))
        .then(|| {
            let mut ids: Vec<_> = state
                .identifiers
                .iter()
                .filter(|i| {
                    let k = scheme(&i.scheme);
                    !matches!(k.as_str(), "DOI" | "ISBN" | "PMID" | "ISSN") || !changed(&k)
                })
                .map(|i| (i.scheme.clone(), i.value.clone()))
                .collect();
            for (key, name) in [("DOI", "DOI"), ("ISBN", "ISBN13"), ("PMID", "PMID")] {
                if changed(key) && !f[key].is_empty() {
                    ids.push((name.to_owned(), f[key].clone()));
                }
            }
            ids
        });
    let authors = changed("author").then(|| {
        bibliography::names(&state.record["author"])
            .lines()
            .map(String::from)
            .collect()
    });
    books::update_edition_tx(
        conn,
        id,
        &BookPatch {
            title: set("title"),
            subtitle: set("subtitle"),
            publisher: set("publisher"),
            authors,
            identifiers,
            ..Default::default()
        },
    )?;
    let year = f["issued"].get(..4).and_then(|y| y.parse::<i32>().ok());
    conn.execute(
        "UPDATE edition SET item_type=?2, csl_json=?3, citation_key=NULLIF(?4,''),
        container_title=NULLIF(?5,''),volume=NULLIF(?6,''),issue=NULLIF(?7,''),page=NULLIF(?8,''),
        issued=CASE WHEN ?11 THEN NULLIF(?9,'') ELSE issued END,
        pub_year=CASE WHEN ?11 THEN ?10 ELSE pub_year END, updated_at=CURRENT_TIMESTAMP WHERE id=?1",
        params![
            id,
            f["type"],
            state.record.to_string(),
            f["citation_key"],
            f["container-title"],
            f["volume"],
            f["issue"],
            f["page"],
            f["issued"],
            year, changed("issued")
        ],
    )
    .map_err(storage)?;
    Ok(())
}

pub fn key_conflict(conn: &Connection, id: i64, key: &str) -> Result<bool, PortError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM active_edition WHERE id<>?1 AND citation_key=?2 COLLATE NOCASE)",
        params![id, key],
        |r| r.get(0),
    ).map_err(storage)
}

pub fn by_key(conn: &Connection, key: &str) -> Result<i64, PortError> {
    conn.query_row("SELECT id FROM active_edition WHERE citation_key=?1", [key], |r| r.get(0))
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => PortError::NotFound("chave".into()),
            other => storage(other),
        })
}
