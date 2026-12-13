//! Pacotes privados. Somente a seleção explícita deste modo habilita notas e arquivos.
use super::*;
use mai_extract::zotero::{self, package::Extras};
use mai_runtime::fs_anchored::open_regular_in_roots;
use std::{
    collections::{BTreeMap, HashMap},
    fs::{DirBuilder, File},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Component, PathBuf},
};
const BUDGET: u64 = 1024 * 1024 * 1024;
const MAX_PDF: u64 = mai_providers::download::MAX_PDF_BYTES;

struct Pdf {
    relative: PathBuf,
    identity: (u64, u64, u64, i64, i64),
}
pub(super) struct Plan {
    root: PathBuf,
    extras: Vec<Extras>,
    files: Vec<Vec<Pdf>>,
}
fn open(root: &Path, relative: &Path) -> Option<(File, Pdf)> {
    if !relative.starts_with("files")
        || relative
            .components()
            .any(|p| !matches!(p, Component::Normal(_)))
        || !relative.extension()?.eq_ignore_ascii_case("pdf")
    {
        return None;
    }
    let (file, _) = open_regular_in_roots(&[root.into()], &root.join(relative)).ok()?;
    let m = file.metadata().ok()?;
    if m.nlink() != 1 || m.len() > MAX_PDF {
        return None;
    }
    Some((
        file,
        Pdf {
            relative: relative.into(),
            identity: (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec()),
        },
    ))
}

pub(super) fn preview(dir: &Path, bytes: &[u8]) -> Result<(Vec<Row>, Plan), AppError> {
    let (mut rows, extras) = zotero::package::parse(bytes).map_err(AppError::BookInput)?;
    let mut budget = BUDGET;
    let mut files = vec![];
    for (row, ext) in rows.iter_mut().zip(&extras) {
        let mut accepted = vec![];
        for name in &ext.files {
            if let Some((_, pdf)) = open(dir, Path::new(name)) {
                budget = budget
                    .checked_sub(pdf.identity.2)
                    .ok_or(AppError::BookInput("PDFs acima de 1 GiB."))?;
                accepted.push(pdf);
            } else {
                row.warnings
                    .push("PDF ausente, externo, inseguro ou acima de 50 MiB.".into());
            }
        }
        row.warnings.push(format!(
            "Pacote com {} estante(s), {} nota(s) e {} PDF(s) disponíveis.",
            ext.shelves.len(),
            ext.notes.len(),
            accepted.len()
        ));
        files.push(accepted);
    }
    Ok((
        rows,
        Plan {
            root: dir.into(),
            extras,
            files,
        },
    ))
}

impl Plan {
    pub(super) fn metadata(&self, index: usize) -> &Extras {
        &self.extras[index]
    }
    pub(super) fn attach(&self, lib: &Library, index: usize, id: i64, warnings: &mut Vec<String>) {
        for pdf in &self.files[index] {
            let Some((file, _)) =
                open(&self.root, &pdf.relative).filter(|(_, v)| v.identity == pdf.identity)
            else {
                warnings.push("PDF alterado ou ausente depois da prévia.".into());
                continue;
            };
            match lib.attach_migrated_pdf(id, file) {
                Ok(crate::AttachOutcome::Attached) => (),
                Ok(crate::AttachOutcome::SameFile(_)) => {
                    warnings.push("PDF duplicado. Cópia omitida.".into())
                }
                Err(e) => warnings.push(format!("PDF não anexado. {}", e.message())),
            }
        }
    }
}

fn folder(path: &Path) -> Result<(), AppError> {
    let parent = open_dir_anchored(path.parent().ok_or(AppError::Io)?, &[], false)
        .map_err(|_| AppError::Io)?;
    use std::os::fd::AsRawFd;
    let target = PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd()))
        .join(path.file_name().ok_or(AppError::Io)?);
    DirBuilder::new()
        .mode(0o700)
        .create(target)
        .map_err(|_| AppError::Export("escolha um nome novo para o pacote em uma pasta privada"))
}

fn copy(
    lib: &Library,
    row: &mai_core::domain::FileRow,
    dest: &Path,
    budget: &mut u64,
) -> Result<(), AppError> {
    let source = lib
        .open_in_folders(Path::new(&row.path))
        .map_err(|_| AppError::Io)?;
    let mut bytes = vec![];
    source
        .take(MAX_PDF.min(*budget) + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| AppError::Io)?;
    if row.drm || !bytes.starts_with(b"%PDF-") || bytes.len() as u64 > MAX_PDF.min(*budget) {
        return Err(AppError::Io);
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
    let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    if row.sha256.as_ref() != Some(&hex) {
        return Err(AppError::Io);
    }
    save_new(dest, &bytes)?;
    *budget -= bytes.len() as u64;
    Ok(())
}

pub(super) fn export(
    lib: &Library,
    ids: &[i64],
    dest: &Path,
) -> Result<Vec<(usize, String)>, AppError> {
    folder(dest)?;
    let write = || {
        let files = dest.join("files");
        folder(&files)?;
        let mut budget = BUDGET;
        let mut warnings = vec![];
        let mut xml = zotero::start();
        let mut collections: BTreeMap<Vec<String>, Vec<String>> = BTreeMap::new();
        let mut memberships = lib.pool().read(|c| mai_db::notes::paths(c, ids))?;
        for (i, &id) in ids.iter().enumerate() {
            let position = i + 1;
            let (state, notes) = lib
                .pool()
                .read(|c| Ok((bibliography::read(c, id)?, mai_db::notes::bodies(c, id)?)))?;
            let (record, mut report) =
                interchange::csl_item(position, &state.fields, &state.record)
                    .map_err(AppError::Export)?;
            let reference = interchange::Reference {
                fields: state.fields,
                record,
            };
            let mut item = zotero::item(position, &reference, &mut report);
            let mut extras = Extras {
                notes,
                ..Default::default()
            };
            for path in memberships.remove(&id).unwrap_or_default() {
                for depth in 1..path.len() {
                    collections.entry(path[..depth].to_vec()).or_default();
                }
                collections
                    .entry(path)
                    .or_default()
                    .push(format!("#item_{position}"));
            }
            let detail = lib.detail(id)?;
            let pdfs = crate::pdf_ids(&detail.files);
            for (j, row) in detail.files.iter().enumerate() {
                if !pdfs.contains(&row.id) {
                    report.push("Anexo não PDF omitido.".into());
                    continue;
                }
                let file = format!("files/{position}-{}.pdf", j + 1);
                if copy(lib, row, &dest.join(&file), &mut budget).is_ok() {
                    extras.files.push(file);
                } else {
                    report.push(format!(
                        "Anexo {} omitido. Confira tamanho, acesso, DRM e integridade.",
                        j + 1
                    ));
                }
            }
            zotero::package::extend_item(&mut item, position, &extras);
            xml.push_str(&item);
            if xml.len() > LIMIT {
                return Err(AppError::Export("Pacote RDF acima de 16 MiB."));
            }
            warnings.extend(report.into_iter().map(|m| (position, m)));
        }
        let numbers: HashMap<_, _> = collections
            .keys()
            .cloned()
            .enumerate()
            .map(|(i, p)| (p, i + 1))
            .collect();
        for (path, num) in &numbers {
            if path.len() > 1 {
                collections
                    .get_mut(&path[..path.len() - 1])
                    .ok_or(AppError::Io)?
                    .push(format!("#collection_{num}"));
            }
        }
        for (path, links) in collections {
            xml.push_str(&zotero::package::collection(
                numbers[&path],
                path.last().ok_or(AppError::Io)?,
                &links,
            ));
        }
        xml.push_str("</rdf:RDF>");
        zotero::package::parse(xml.as_bytes()).map_err(AppError::Export)?;
        save_new(&dest.join("referencias.rdf"), xml.as_bytes())?;
        Ok(warnings)
    };
    write().map_err(|_: AppError| {
        AppError::Export(
            "pacote incompleto. Confira a pasta criada e as permissões antes de repetir",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{symlink, PermissionsExt},
    };
    #[test]
    fn private_package_and_changed_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = crate::AppDirs {
            home: home.clone(),
            config: home.join("config"),
            data: home.join("data"),
        };
        let make = |name: &str| Library::create(&dirs, home.join(name)).unwrap();
        let lib = make("a.db");
        let id = lib
            .register_book(crate::BookDraft {
                title: "Exemplo".into(),
                doi: "10.1000/abc".into(),
                ..Default::default()
            })
            .unwrap();
        let path = vec![vec!["Grupo".to_string(), "Artigos".to_string()]];
        lib.pool()
            .write_immediate(|c| {
                mai_db::notes::restore_tx(
                    c,
                    id,
                    &[("Nota privada <b>á</b>".into(), "agent".into())],
                    &path,
                )
            })
            .unwrap();
        let src = home.join("original.pdf");
        fs::write(&src, b"%PDF-artigo").unwrap();
        lib.attach_local_pdf(id, &src, None).unwrap();
        let public = home.join("simple.rdf");
        lib.export_references(FileFormat::Zotero, &[id], &public)
            .unwrap();
        let text = fs::read_to_string(public).unwrap();
        for private in ["Nota privada", "Grupo", "original.pdf", "Attachment"] {
            assert!(!text.contains(private));
        }
        let dest = home.join("pacote");
        let warnings = lib
            .export_references(FileFormat::Package, &[id], &dest)
            .unwrap();
        assert!(
            !warnings.iter().any(|(_, m)| m.contains("Anexo")),
            "{warnings:?}"
        );
        assert!(lib
            .export_references(FileFormat::Package, &[id], &dest)
            .is_err());
        let rdf = dest.join("referencias.rdf");
        let pdf = dest.join("files/1-1.pdf");
        for (p, mode) in [(&dest, 0o700), (&rdf, 0o600), (&pdf, 0o600)] {
            assert_eq!(fs::metadata(p).unwrap().permissions().mode() & 0o777, mode);
        }
        let other = make("b.db");
        let preview = other.preview_references(FileFormat::Package, &rdf).unwrap();
        let report = other.import_references(preview).unwrap();
        let new = report[0].result.unwrap();
        assert_eq!(
            other.detail(new).unwrap().files.len(),
            1,
            "{:?}",
            report[0].warnings
        );
        assert_eq!(
            other
                .pool()
                .read(|c| mai_db::notes::bodies(c, new))
                .unwrap(),
            [("Nota privada <b>á</b>".to_string(), "agent".to_string())]
        );
        assert_eq!(
            other
                .pool()
                .read(|c| mai_db::notes::paths(c, &[new])
                    .map(|mut paths| paths.remove(&new).unwrap_or_default()))
                .unwrap(),
            path
        );
        let note = other.private_notes(new).unwrap().remove(0);
        assert_eq!(note.origin, "agent");
        other
            .change_note(new, Some(&note), Some("Alterada"))
            .unwrap();
        assert!(other.change_note(new, Some(&note), None).is_err());
        let changed = other.private_notes(new).unwrap().remove(0);
        assert!(other.change_note(new + 1, Some(&changed), None).is_err());
        other.change_note(new, Some(&changed), None).unwrap();
        assert!(other.private_notes(new).unwrap().is_empty());
        other.change_note(new, None, Some("Nova")).unwrap();
        assert_eq!(other.private_notes(new).unwrap()[0].origin, "user");
        let third = make("c.db");
        let preview = third.preview_references(FileFormat::Package, &rdf).unwrap();
        fs::write(&pdf, b"%PDF-alterado").unwrap();
        let report = third.import_references(preview).unwrap();
        assert!(report[0].warnings.iter().any(|m| m.contains("alterado")));
        assert!(third
            .detail(report[0].result.unwrap())
            .unwrap()
            .files
            .is_empty());
        let link = dest.join("files/link.pdf");
        symlink(&src, &link).unwrap();
        assert!(open(&dest, Path::new("files/link.pdf")).is_none());
        assert!(open(&dest, Path::new("files/../../original.pdf")).is_none());
        let malicious = fs::read_to_string(&rdf)
            .unwrap()
            .replace("files/1-1.pdf", "../../original.pdf");
        fs::write(&rdf, malicious).unwrap();
        let preview = lib.preview_references(FileFormat::Package, &rdf).unwrap();
        assert!(preview.rows()[0]
            .warnings
            .iter()
            .any(|m| m.contains("inseguro")));
    }
}
