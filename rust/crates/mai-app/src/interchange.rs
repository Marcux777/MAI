//! Prévia imutável, gravação por referência e saída sem substituir arquivos.
mod package;
mod web;
use crate::{AppError, Library};
use mai_core::{
    domain::BookPatch,
    interchange::{self, Format, Row, LIMIT, MAX_ITEMS},
    ports::PortError,
};
use mai_db::{bibliography, books};
use mai_runtime::fs_anchored::{open_dir_anchored, open_regular_in_roots, StagedUploadFile};
use std::{io::Read, path::Path};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    Text(Format),
    Zotero,
    Package,
    Web,
}

impl From<Format> for FileFormat {
    fn from(value: Format) -> Self {
        Self::Text(value)
    }
}

pub struct Preview {
    catalog: (u64, u64),
    rows: Vec<Row>,
    plan: Option<package::Plan>,
    capture: Option<web::Extras>,
}

impl Preview {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }
}
pub struct Outcome {
    pub position: usize,
    pub result: Result<i64, &'static str>,
    pub warnings: Vec<String>,
}

impl Library {
    pub fn preview_references(
        &self,
        format: impl Into<FileFormat>,
        path: &Path,
    ) -> Result<Preview, AppError> {
        let dir = path.parent().ok_or(AppError::Io)?;
        let (file, info) = open_regular_in_roots(&[dir.into()], path)
            .map_err(|_| AppError::BookInput("Escolha um arquivo regular sem links."))?;
        if info.size > LIMIT as u64 {
            return Err(AppError::BookInput("Arquivo acima de 16 MiB."));
        }
        let mut bytes = Vec::new();
        file.take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| AppError::Io)?;
        let mut plan = None;
        let mut capture = None;
        let rows = match format.into() {
            FileFormat::Web => {
                let (rows, extras) = web::parse(&bytes).map_err(AppError::BookInput)?;
                capture = Some(extras);
                Ok(rows)
            }
            FileFormat::Package => {
                let (rows, private) = package::preview(dir, &bytes)?;
                plan = Some(private);
                Ok(rows)
            }
            FileFormat::Text(f) => f.parse(&bytes),
            FileFormat::Zotero => mai_extract::zotero::parse(&bytes),
        }
        .map_err(AppError::BookInput)?;
        Ok(Preview {
            plan,
            capture,
            catalog: self.pool().catalog_lock().dev_ino(),
            rows,
        })
    }

    pub fn import_references(&self, preview: Preview) -> Result<Vec<Outcome>, AppError> {
        let lock = self.pool().catalog_lock();
        if lock.dev_ino() != preview.catalog || lock.verify_path_identity().is_err() {
            return Err(AppError::BookInput("O acervo mudou. Refaça a prévia."));
        }
        Ok(preview
            .rows
            .into_iter()
            .enumerate()
            .map(|(index, mut row)| {
                let result = row.item.and_then(|item| {
                    let f = &item.fields;
                    let legacy = crate::catalog_entry::legacy_isbn10(&f["ISBN"]);
                    self.pool()
                        .write_immediate(|conn| {
                            let id = books::register_edition_tx(
                                conn,
                                &f["title"],
                                &BookPatch::default(),
                            )?;
                            let mut state = bibliography::read(conn, id)?;
                            state.fields = f.clone();
                            state.record = item.record.clone();
                            bibliography::save_tx(conn, id, &state, f, legacy.as_deref())?;
                            if let Some(plan) = &preview.plan {
                                let ext = plan.metadata(index);
                                mai_db::notes::restore_tx(conn, id, &ext.notes, &ext.shelves)?;
                            }
                            if let Some(note) = preview.capture.as_ref().and_then(|v|v.note.as_deref()) {
                                mai_db::notes::add_tx(conn,id,note,"user")?;
                            }
                            if let Some(capture)=&preview.capture{
                                for note in &capture.notes {
                                    mai_db::notes::group_note_tx(conn,id,note.page,&note.body)?;
                                }
                            }
                            Ok(id)
                        })
                        .map_err(|e| match e {
                            PortError::Conflict(k) => match k.as_str() {
                                "doi" => "DOI em uso.",
                                "isbn" => "ISBN em uso.",
                                "key" => "Chave em uso.",
                                _ if k.contains("PMID=") => "PMID em uso.",
                                _ => "Identificador em uso.",
                            },
                            _ => "Falha ao gravar a referência.",
                        })
                });
                if let (Some(plan), Ok(id)) = (&preview.plan, result) {
                    plan.attach(self, index, id, &mut row.warnings);
                }
                if let (Some(capture), Ok(id)) = (&preview.capture, result) {
                    if !capture.pdf.is_empty() {
                        match self.attach_capture(id,&capture.pdf) {
                            Ok(crate::AttachOutcome::Attached) => (),
                            Ok(crate::AttachOutcome::SameFile(_)) => row.warnings.push("PDF duplicado. Cópia omitida.".into()),
                            Err(e) => row.warnings.push(format!("PDF não anexado. {}",e.message())),
                        }
                    }
                }
                Outcome {
                    position: index + 1,
                    result,
                    warnings: row.warnings,
                }
            })
            .collect())
    }

    pub fn export_references(
        &self,
        format: impl Into<FileFormat>,
        ids: &[i64],
        dest: &Path,
    ) -> Result<Vec<(usize, String)>, AppError> {
        if ids.is_empty() || ids.len() > MAX_ITEMS {
            return Err(AppError::Export("selecione de 1 a 5 mil referências"));
        }
        let format = format.into();
        if format == FileFormat::Package {
            return package::export(self, ids, dest);
        }
        if matches!(format, FileFormat::Text(Format::BibTex | Format::BibLaTex)) {
            self.pool().write_immediate(|conn| {
                for &id in ids {
                    mai_db::article::ensure_key_from_edition_tx(conn, id)?;
                }
                Ok(())
            })?;
        }
        let mut output = Vec::new();
        let mut warnings = Vec::new();
        for (index, &id) in ids.iter().enumerate() {
            let state = self.pool().read(|conn| bibliography::read(conn, id))?;
            let notes = match format {
                FileFormat::Web => return Err(AppError::Export("Captura é somente para importação.")),
                FileFormat::Text(f) => f
                    .encode(index, &state.fields, &state.record, &mut output)
                    .map_err(AppError::Export)?,
                FileFormat::Zotero | FileFormat::Package => {
                    if index == 0 {
                        output.extend_from_slice(mai_extract::zotero::start().as_bytes());
                    }
                    let (record, mut notes) =
                        interchange::csl_item(index + 1, &state.fields, &state.record)
                            .map_err(AppError::Export)?;
                    let reference = interchange::Reference {
                        fields: state.fields,
                        record,
                    };
                    let xml = mai_extract::zotero::item(index + 1, &reference, &mut notes);
                    output.extend_from_slice(xml.as_bytes());
                    if output.len() > LIMIT {
                        return Err(AppError::Export("RDF acima de 16 MiB."));
                    }
                    notes
                }
            };
            warnings.extend(notes.into_iter().map(|msg| (index + 1, msg)));
        }
        match format {
            FileFormat::Web => return Err(AppError::Export("Captura é somente para importação.")),
            FileFormat::Text(f) => f.finish(&mut output),
            FileFormat::Zotero | FileFormat::Package => output.extend_from_slice(b"</rdf:RDF>"),
        }
        if output.len() > LIMIT {
            return Err(AppError::Export("Arquivo acima de 16 MiB."));
        }
        save_new(dest, &output)?;
        Ok(warnings)
    }
}

fn save_new(dest: &Path, output: &[u8]) -> Result<(), AppError> {
    let dir = open_dir_anchored(dest.parent().ok_or(AppError::Io)?, &[], false)
        .map_err(|_| AppError::Io)?;
    let name = dest
        .file_name()
        .and_then(|x| x.to_str())
        .ok_or(AppError::Export("nome de arquivo inválido"))?;
    let mut staged =
        StagedUploadFile::create_private(dir, &format!("{}.part", uuid::Uuid::new_v4()))
            .map_err(|_| AppError::Io)?;
    staged
        .write_all(output)
        .and_then(|()| staged.sync_all())
        .map_err(|_| AppError::Io)?;
    staged.publish(name).map_err(|_| {
        AppError::Export("escolha um nome novo numa pasta com permissão de escrita")
    })?;
    staged.persist();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{symlink, PermissionsExt},
    };
    #[test]
    fn preview_round_trip_filters_extensions_and_preserves_order() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = crate::AppDirs {
            home: home.clone(),
            config: home.join("config"),
            data: home.join("data"),
        };
        let lib = Library::create(&dirs, dirs.default_db()).unwrap();
        let other = Library::create(&dirs, home.join("other.db")).unwrap();
        let input = home.join("refs.json");
        let output = home.join("out.json");
        let data = serde_json::json!([
            {"id":"externo","type":"article-journal","title":"Evidência","DOI":"10.1000/abc","citation-key":"chave","author":[{"family":"Lima","given":"José","note":"privado"},{"literal":"Rede, Brasil"}],"issued":{"date-parts":[[2024,2,29]]},"note":"privado","file":"/privado"},
            {"title":"Repetida","type":"book","DOI":"10.1000/abc"},
            {"title":"Incompleta"},
            {"title":"Outro","type":"book","PMID":"123"},
            {"title":"PMID repetido","type":"book","PMID":"123"}
        ]);
        fs::write(&input, data.to_string()).unwrap();
        let preview = lib.preview_references(Format::Csl, &input).unwrap();
        assert_eq!(preview.rows().len(), 5);
        assert!(preview.rows()[0].warnings.len() >= 4);
        assert!(other
            .import_references(lib.preview_references(Format::Csl, &input).unwrap())
            .is_err());
        fs::write(&input, "[").unwrap();
        assert!(lib.preview_references(Format::Csl, &input).is_err());
        let report = lib.import_references(preview).unwrap();
        let id = report[0].result.unwrap();
        assert_eq!(report[1].result, Err("DOI em uso."));
        assert_eq!(report[4].result, Err("PMID em uso."));
        assert!(report[2].result.is_err() && report[3].result.is_ok() && report[4].result.is_err());
        assert_eq!(lib.snapshot().unwrap().books.len(), 2);
        assert!(lib.export_references(Format::Csl, &[id], &input).is_err());
        assert_eq!(fs::read_to_string(&input).unwrap(), "[");
        lib.export_references(Format::Csl, &[id], &output).unwrap();
        assert_eq!(
            fs::metadata(&output).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let text = fs::read_to_string(&output).unwrap();
        assert!(!text.contains("privado") && !text.contains("externo"));
        assert!(text.contains(r#""literal":"Rede, Brasil""#));
        let saved = other
            .import_references(other.preview_references(Format::Csl, &output).unwrap())
            .unwrap()[0]
            .result
            .unwrap();
        let config = other.config().clone();
        drop(other);
        let reopened = Library::open(&dirs, config).unwrap();
        assert_eq!(
            lib.bibliography(id).unwrap().fields,
            reopened.bibliography(saved).unwrap().fields
        );
        for query in ["Lima", "Evidência"] {
            assert!(reopened.search(query).unwrap().contains(&saved));
        }
        let ris = home.join("teste.ris");
        lib.export_references(Format::Ris, &[id], &ris).unwrap();
        let imported = lib.preview_references(Format::Ris, &ris).unwrap();
        assert_eq!(
            imported.rows()[0].item.as_ref().unwrap().fields["DOI"],
            "10.1000/abc"
        );
        let rdf = home.join("teste.rdf");
        lib.export_references(FileFormat::Zotero, &[id], &rdf)
            .unwrap();
        let imported = lib.preview_references(FileFormat::Zotero, &rdf).unwrap();
        assert_eq!(
            imported.rows()[0].item.as_ref().unwrap().fields["DOI"],
            "10.1000/abc"
        );
        let link = home.join("link.json");
        symlink(&output, &link).unwrap();
        assert!(lib.preview_references(Format::Csl, &link).is_err());
        assert!(lib.export_references(Format::Csl, &[id], &link).is_err());
    }
}

pub use mai_db::notes::Note;
impl Library {
    pub fn private_notes(&self, edition: i64) -> Result<Vec<Note>, AppError> {
        self.pool()
            .read(|c| mai_db::notes::list(c, edition))
            .map_err(Into::into)
    }
    pub fn change_note(
        &self,
        edition: i64,
        old: Option<&Note>,
        text: Option<&str>,
    ) -> Result<(), AppError> {
        if old.is_some_and(|n| n.edition != edition) || (old.is_none() && text.is_none()) {
            return Err(AppError::BookInput("Escolha a nota desta edição."));
        }
        if text.is_some_and(|v| {
            v.trim().is_empty()
                || v.len() > 65536
                || v.chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
        }) {
            return Err(AppError::BookInput(
                "Informe uma nota de até 64 KiB sem caracteres de controle.",
            ));
        }
        self.pool()
            .write_immediate(|c| match (old, text) {
                (Some(n), _) => mai_db::notes::change_tx(c, n, text),
                (None, Some(body)) => mai_db::notes::add_tx(c, edition, body, "user").map(|_| ()),
                _ => Err(PortError::InvalidInput("Nota ausente.".into())),
            })
            .map_err(|e| match e {
                PortError::Conflict(_) => {
                    AppError::BookInput("A nota mudou. Reabra a ficha antes de continuar.")
                }
                _ => e.into(),
            })
    }
}
