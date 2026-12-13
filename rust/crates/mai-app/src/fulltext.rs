//! Atualização explícita do índice de texto, fora da thread GTK.
use crate::{AppError, Library};
use mai_db::fulltext::{self as db, Source};
use std::{fs::File, os::unix::fs::MetadataExt, path::Path};

#[derive(Default, Debug)]
pub struct Coverage {
    pub total: usize,
    pub indexed: usize,
    pub has_index: bool,
    pub changed: usize,
    pub refreshed: usize,
    pub units: usize,
    pub blank: usize,
    pub unsupported: usize,
    pub pending: usize,
    pub errors: Vec<(i64, String)>,
}
impl Coverage {
    pub fn summary(&self) -> String {
        let files = if self.total == 1 { "arquivo" } else { "arquivos" };
        let mut summary = format!("{} de {} {files} no índice", self.indexed, self.total);
        for (n, one, many) in [
            (self.units, "página ou bloco", "páginas ou blocos"),
            (self.blank, "sem texto", "sem texto"),
            (self.pending, "pendente", "pendentes"),
            (self.changed, "alterado", "alterados"),
            (self.refreshed, "atualizado", "atualizados"),
            (self.unsupported, "sem suporte", "sem suporte"),
            (self.errors.len(), "com erro", "com erro"),
        ] {
            if n > 0 {
                summary.push_str(&format!(" · {n} {}", if n == 1 { one } else { many }));
            }
        }
        if self.indexed == 0 && self.has_index {
            summary.push_str(" · Há texto indexado fora dos itens ativos");
        }
        summary
    }
}
pub(crate) fn open(lib: &Library, s: &Source) -> Result<(File, String), &'static str> {
    if s.drm || s.sha.len() != 64 {
        return Err("Protegido ou sem hash.");
    }
    let file = lib
        .open_in_folders(Path::new(&s.path))
        .map_err(|e| e.message())?;
    let m = file.metadata().map_err(|_| "Arquivo indisponível.")?;
    let stamp = format!(
        "{}:{}:{}:{}:{}:{}:{}",
        s.edition,
        s.sha,
        m.dev(),
        m.ino(),
        m.len(),
        m.ctime(),
        m.ctime_nsec()
    );
    Ok((file, stamp))
}
impl Library {
    pub fn clear_text_index(&self) -> Result<(), AppError> {
        let _guard = self
            .index_lock
            .try_lock()
            .map_err(|_| AppError::BookInput("A atualização está em andamento."))?;
        self.pool().write_immediate(db::clear).map_err(Into::into)
    }
    pub fn text_coverage(&self) -> Result<Coverage, AppError> {
        self.scan_index(false, |_, _| {})
    }
    pub fn update_text_index(&self, progress: impl Fn(usize, usize)) -> Result<Coverage, AppError> {
        let _guard = self
            .index_lock
            .try_lock()
            .map_err(|_| AppError::BookInput("A atualização está em andamento."))?;
        self.scan_index(true, progress)
    }
    fn scan_index(
        &self,
        update: bool,
        progress: impl Fn(usize, usize),
    ) -> Result<Coverage, AppError> {
        let sources = self.pool().read(db::sources)?;
        let mut result = Coverage {
            total: sources.len(),
            ..Default::default()
        };
        for (i, s) in sources.iter().enumerate() {
            let file = open(self, s);
            if let Some(old) = &s.stamp {
                if file.as_ref().is_ok_and(|(_, stamp)| stamp == old) {
                    result.indexed += 1;
                    result.units += s.units;
                    result.blank += s.blank;
                    progress(i + 1, result.total);
                    continue;
                }
                result.changed += 1;
                self.pool().write_immediate(|c| db::forget(c, s.id, old))?;
            }
            if !matches!(s.ext.as_str(), "pdf" | "epub" | "txt" | "html" | "htm") {
                result.unsupported += 1;
            } else if !update {
                result.pending += 1;
            } else {
                let work = || {
                    let (file, stamp) = file?;
                    let pages = mai_extract::content::extract(file, &s.sha, &s.ext)?;
                    if open(self, s)?.1 != stamp {
                        return Err("Arquivo mudou durante a extração.");
                    }
                    self.pool()
                        .write_immediate(|c| db::store(c, s, &stamp, &pages))
                        .map_err(|_| "Falha ao indexar ou anexo alterado.")?;
                    Ok((
                        pages.len(),
                        pages.iter().filter(|p| p.trim().is_empty()).count(),
                    ))
                };
                match work() {
                    Ok((units, blank)) => {
                        result.refreshed += 1;
                        result.indexed += 1;
                        result.units += units;
                        result.blank += blank;
                    }
                    Err(reason) => result.errors.push((s.id, reason.into())),
                }
            }
            progress(i + 1, result.total);
        }
        result.has_index = result.indexed > 0 || self.pool().read(db::has_index)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_or_removed_files_cannot_keep_pages() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = crate::AppDirs {
            home: home.clone(),
            config: home.join("config"),
            data: home.join("data"),
        };
        let lib = Library::create(&dirs, dirs.default_db()).unwrap();
        let input = home.join("teste.txt");
        std::fs::write(&input, "Ciência de dados").unwrap();
        assert_eq!(
            lib.import_selected_file(&input, &crate::local_extractor(), &[])
                .status,
            crate::ImportStatus::Added
        );
        let s = lib.pool().read(db::sources).unwrap().remove(0);
        let count = || {
            lib.pool()
                .read(|c| {
                    Ok(c.query_row("SELECT COUNT(*) FROM page_fts", [], |r| {
                        r.get::<_, usize>(0)
                    })
                    .unwrap())
                })
                .unwrap()
        };
        assert_eq!(lib.text_coverage().unwrap().pending, 1);
        assert_eq!(
            lib.update_text_index(|i, n| assert_eq!((i, n), (1, 1)))
                .unwrap()
                .indexed,
            1
        );
        assert_eq!(lib.update_text_index(|_, _| {}).unwrap().indexed, 1);
        assert_eq!(count(), 1);
        std::fs::write(&s.path, "Troca de texto").unwrap();
        let stale = lib.update_text_index(|_, _| {}).unwrap();
        assert_eq!(
            (stale.changed, stale.refreshed, stale.errors.len()),
            (1, 0, 1)
        );
        assert_eq!(count(), 0);
        std::fs::copy(input, &s.path).unwrap();
        assert_eq!(lib.update_text_index(|_, _| {}).unwrap().indexed, 1);
        lib.discard(s.edition).unwrap();
        let hidden = lib.text_coverage().unwrap();
        assert_eq!((hidden.total, hidden.indexed), (0, 0));
        assert!(hidden.has_index && hidden.summary().contains("fora dos itens ativos"));
        lib.clear_text_index().unwrap();
        assert!(!lib.text_coverage().unwrap().has_index);
        assert_eq!(count(), 0);
        lib.restore_entry(&lib.trash().unwrap()[0]).unwrap();
        lib.update_text_index(|_, _| {}).unwrap();
        assert_eq!(count(), 1);
        lib.pool()
            .write_immediate(|c| {
                c.execute("UPDATE file SET edition_id=NULL WHERE id=?1", [s.id])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(count(), 0);
    }
}
