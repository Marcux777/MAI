//! Reprodução da ficha por revisão, sem incluir histórico, notas e anexos no contrato de edição.
use crate::{AppError, Library};
use mai_core::bibliography::{apply, Fields};
use mai_core::ports::PortError;
use mai_db::bibliography::{read, save_tx, State};
pub use mai_db::bibliography::Overview;
use ring::digest::{digest, SHA256};

#[derive(Debug, serde::Serialize)]
pub struct Card {
    pub edition_id: i64,
    pub revision: String,
    pub fields: Fields,
}

impl Library {
    pub fn overview(&self, id: i64) -> Result<Overview, AppError> {
        self.pool().read(|conn| mai_db::bibliography::overview(conn, id)).map_err(Into::into)
    }

    fn revision(&self, id: i64, state: &State) -> Result<String, PortError> {
        let db = self.pool().catalog_lock().dev_ino();
        let input =
            serde_json::to_vec(&(db, id, state)).map_err(|_| PortError::Storage("CSL".into()))?;
        Ok(digest(&SHA256, &input)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }

    pub fn bibliography(&self, id: i64) -> Result<Card, AppError> {
        self.pool()
            .read(|conn| {
                let state = read(conn, id)?;
                Ok(Card {
                    edition_id: id,
                    revision: self.revision(id, &state)?,
                    fields: state.fields,
                })
            })
            .map_err(Into::into)
    }

    pub fn edit_bibliography(
        &self,
        id: i64,
        revision: &str,
        patch: &Fields,
    ) -> Result<Card, AppError> {
        let mut invalid = None;
        self.pool()
            .write_immediate(|conn| {
                let mut state = read(conn, id)?;
                if self.revision(id, &state)? != revision {
                    return Err(PortError::Conflict("stale".into()));
                }
                apply(&mut state.fields, &mut state.record, patch).map_err(|msg| {
                    invalid = Some(msg);
                    PortError::InvalidInput(msg.into())
                })?;
                let legacy = patch
                    .contains_key("ISBN")
                    .then(|| crate::catalog_entry::legacy_isbn10(&state.fields["ISBN"]))
                    .flatten();
                save_tx(conn, id, &state, patch, legacy.as_deref())?;
                let state = read(conn, id)?;
                Ok(Card {
                    edition_id: id,
                    revision: self.revision(id, &state)?,
                    fields: state.fields,
                })
            })
            .map_err(|error| match error {
                PortError::InvalidInput(_) if invalid.is_some() => {
                    AppError::BookInput(invalid.unwrap())
                }
                PortError::Conflict(key) => match key.as_str() {
                    "stale" => AppError::BookInput(
                        "A ficha mudou. Reabra a edição para conferir os dados atuais.",
                    ),
                    "doi" => AppError::DuplicateDoi,
                    "isbn" => AppError::DuplicateIsbn,
                    "key" => AppError::BookInput("Outra edição já usa esta chave de citação."),
                    _ => AppError::BookInput("Um identificador já está associado a outra edição."),
                },
                other => other.into(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppDirs, BookDraft};
    use std::fs;

    fn changes(pairs: &[(&str, &str)]) -> Fields {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn bibliography_updates_index_and_csl_preserving_sibling_and_revision() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = AppDirs {
            config: home.join("config"),
            data: home.join("data"),
            home,
        };
        let lib = Library::create(&dirs, dirs.default_db()).unwrap();
        let id = lib
            .register_book(BookDraft {
                title: "Inicial".into(),
                authors: vec!["Autoria original".into()],
                doi: "10.1000/inicial".into(),
                ..Default::default()
            })
            .unwrap();
        let sibling=lib.pool().write_immediate(|conn|{
            conn.execute("INSERT INTO edition(work_id,title,citation_key) SELECT work_id,title,'ocupada' FROM edition WHERE id=?1",[id]).unwrap();
            let sibling=conn.last_insert_rowid();
            conn.execute("INSERT INTO identifier(edition_id,scheme,value) VALUES(?1,'OCLC','1001')",[id]).unwrap();
            conn.execute("UPDATE edition SET csl_json='{\"custom\":42,\"author\":[{\"family\":\"Outra\",\"given\":\"Ana\"}]}' WHERE id=?1",[id]).unwrap();
            Ok(sibling)
        }).unwrap();
        let old = lib.bibliography(id).unwrap();
        assert_eq!(old.fields["author"], "Outra, Ana");
        let patch = changes(&[
            ("type", "article-journal"),
            ("title", "Redes neurais"),
            ("subtitle", "Experiências"),
            ("author", "Santos, João\nSilva, Ana"),
            ("editor", "Maria"),
            ("supervisor", "Carlos"),
            ("translator", "Equipe"),
            ("issued", "2024-02-29"),
            ("accessed", "2026-12-11"),
            ("container-title", "Revista Ciência"),
            ("volume", "2"),
            ("page", "11-14"),
            ("issue", "3"),
            ("citation_key", "Santos2024"),
            ("PMID", "12345"),
            ("ISSN", "0378-5955"),
            ("URL", "https://example.org/estudo"),
            ("abstract", "Métodos\nResultados"),
            ("keyword", "RNA, grafos"),
        ]);
        let saved = lib.edit_bibliography(id, &old.revision, &patch).unwrap();
        for (k, v) in &patch {
            assert_eq!(&saved.fields[k], v, "{k}");
        }
        assert_ne!(saved.revision, old.revision);
        assert!(lib.edit_bibliography(id, &old.revision, &patch).is_err());
        assert!(lib.search("neurais").unwrap().contains(&id));
        assert!(lib.search("Santos").unwrap().contains(&id));
        assert_eq!(lib.detail(sibling).unwrap().authors, ["Autoria original"]);
        assert_eq!(lib.detail(sibling).unwrap().title, "Inicial");
        assert!(lib
            .detail(id)
            .unwrap()
            .identifiers
            .iter()
            .any(|v| v.scheme == "OCLC"));
        let bib = lib
            .export_bibtex(&[id], &dirs.home.join("test.bib"))
            .unwrap()
            .text;
        assert!(
            bib.contains("@article{Santos2024")
                && bib.contains("neurais")
                && bib.contains("Santos"),
            "{bib}"
        );
        let config = lib.config().clone();
        drop(lib);
        let lib = Library::open(&dirs, config).unwrap();
        let read = lib.bibliography(id).unwrap();
        assert_eq!(read.revision, saved.revision);
        assert_eq!(read.fields, saved.fields);
        let duplicate = lib
            .register_book(BookDraft {
                title: "Outro".into(),
                doi: "10.1000/outro".into(),
                isbn: "9780306406157".into(),
                ..Default::default()
            })
            .unwrap();
        for (k, v) in [
            ("DOI", "10.1000/OUTRO"),
            ("ISBN", "0-306-40615-2"),
            ("citation_key", "ocupada"),
            ("unknown", "x"),
            ("issued", "2025-02-29"),
        ] {
            assert!(lib
                .edit_bibliography(id, &read.revision, &changes(&[("title", "Perda"), (k, v)]))
                .is_err());
            assert_eq!(lib.bibliography(id).unwrap().revision, read.revision);
        }
        let cleared = lib
            .edit_bibliography(
                id,
                &read.revision,
                &changes(&[("issued", ""), ("DOI", ""), ("keyword", "")]),
            )
            .unwrap();
        assert_eq!(cleared.fields["keyword"], "");
        assert_eq!(cleared.fields["DOI"], "");
        assert_eq!(lib.detail(id).unwrap().year, None);
        assert_eq!(lib.pool().read(|c| read_state(c, id)).unwrap(), 42);
        assert_eq!(lib.detail(duplicate).unwrap().title, "Outro");
        assert!(fs::metadata(dirs.home.join("test.bib")).is_ok());
    }

    #[test]
    fn legacy_issn_moves_to_csl_only_on_explicit_edit_and_can_be_shared() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = AppDirs {
            config: home.join("config"),
            data: home.join("data"),
            home,
        };
        let lib = Library::create(&dirs, dirs.default_db()).unwrap();
        let add = |title: &str| {
            lib.register_book(BookDraft {
                title: title.into(),
                ..Default::default()
            })
            .unwrap()
        };
        let a = add("Artigo A");
        let b = add("Artigo B");
        lib.pool()
            .write_immediate(|conn| {
                conn.execute(
                    "INSERT INTO identifier(edition_id,scheme,value) VALUES(?1,'ISSN','0317-8471')",
                    [a],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let edit = |id, k, v| {
            lib.edit_bibliography(
                id,
                &lib.bibliography(id).unwrap().revision,
                &changes(&[(k, v)]),
            )
            .unwrap()
        };
        assert_eq!(edit(a, "volume", "3").fields["ISSN"], "0317-8471");
        assert!(lib
            .detail(a)
            .unwrap()
            .identifiers
            .iter()
            .any(|i| i.scheme == "ISSN"));
        for id in [a, b] {
            assert_eq!(edit(id, "ISSN", "03785955").fields["ISSN"], "0378-5955");
            assert!(!lib
                .detail(id)
                .unwrap()
                .identifiers
                .iter()
                .any(|i| i.scheme == "ISSN"));
        }
        assert_eq!(edit(a, "ISSN", "").fields["ISSN"], "");
        assert_eq!(lib.bibliography(b).unwrap().fields["ISSN"], "0378-5955");
    }

    fn read_state(c: &rusqlite::Connection, id: i64) -> Result<serde_json::Value, PortError> {
        Ok(read(c, id)?.record["custom"].clone())
    }
}
