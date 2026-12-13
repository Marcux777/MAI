//! Sessão de leitura vinculada a uma versão local de um anexo.
use crate::{fulltext::open, AppError, Library};
use mai_db::{fulltext::Source, reader as db};
use std::fs::File;

pub struct Document {
    pub(crate) source: Source,
    pub(crate) stamp: String,
    pages: Vec<String>,
    pub title: String,
    pub position: u32,
}
impl Document {
    pub fn id(&self) -> i64 {
        self.source.id
    }
    pub fn edition(&self) -> i64 {
        self.source.edition
    }
    pub fn pdf(&self) -> bool {
        self.source.ext == "pdf"
    }
    pub fn text(&self, unit: u32) -> Option<&str> {
        self.pages
            .get(unit.checked_sub(1)? as usize)
            .map(String::as_str)
    }
    pub fn contents(&self) -> Vec<String> {
        self.pages
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let head = p
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("Sem texto");
                format!("{} · {}", i + 1, head.chars().take(46).collect::<String>())
            })
            .collect()
    }
    pub(crate) fn checked(&self, lib: &Library) -> Result<File, AppError> {
        let (file, stamp) = open(lib, &self.source).map_err(AppError::BookInput)?;
        if stamp != self.stamp {
            return Err(AppError::BookInput("Anexo alterado. Abra novamente."));
        }
        Ok(file)
    }
}
pub struct View {
    pub marks: Vec<u32>,
    pub png: Option<Vec<u8>>,
    pub recognized: Option<String>,
}
impl Library {
    pub fn document(&self, edition: i64, id: i64) -> Result<Document, AppError> {
        let source = self.pool().read(|c| db::source(c, edition, id))?;
        let title = self.detail(edition)?.title;
        let (file, stamp) = open(self, &source).map_err(AppError::BookInput)?;
        let pages = mai_extract::content::extract(file, &source.sha, &source.ext)
            .map_err(AppError::BookInput)?;
        if pages.is_empty() {
            return Err(AppError::BookInput("Anexo vazio."));
        }
        let position = self
            .pool()
            .read(|c| db::position(c, id))?
            .clamp(1, pages.len() as u32);
        let doc = Document {
            source,
            stamp,
            pages,
            title,
            position,
        };
        doc.checked(self)?;
        let live = self.pool().read(|c| db::source(c, edition, id))?;
        if live.path != doc.source.path || live.ext != doc.source.ext || live.sha != doc.source.sha
        {
            return Err(AppError::NotFound);
        }
        Ok(doc)
    }
    pub fn read_unit(
        &self,
        doc: &Document,
        unit: u32,
        mark: Option<bool>,
        ocr: Option<&str>,
    ) -> Result<View, AppError> {
        if doc.text(unit).is_none() || (!doc.pdf() && ocr.is_some()) {
            return Err(AppError::BookInput(
                "Unidade de leitura ou OCR indisponível.",
            ));
        }
        let file = doc.checked(self)?;
        let (png, recognized) = if doc.pdf() {
            let page = mai_extract::page::render(file, &doc.source.sha, unit, ocr)
                .map_err(AppError::BookInput)?;
            (Some(page.png), page.recognized)
        } else {
            (None, None)
        };
        doc.checked(self)?;
        let marks = self
            .pool()
            .write_immediate(|c| db::visit(c, &doc.source, unit, mark))?;
        Ok(View {
            png,
            recognized,
            marks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reader_resumes_without_index_and_forgets_unlinked_content() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = crate::AppDirs {
            home: home.clone(),
            config: home.join("config"),
            data: home.join("data"),
        };
        let lib = Library::create(&dirs, dirs.default_db()).unwrap();
        let input = home.join("navegação.txt");
        std::fs::write(&input, format!("{}Capítulo dois", "a".repeat(4000))).unwrap();
        lib.import_selected_file(&input, &crate::local_extractor(), &[]);
        let s = lib
            .pool()
            .read(mai_db::fulltext::sources)
            .unwrap()
            .remove(0);
        let doc = lib.document(s.edition, s.id).unwrap();
        assert_eq!(doc.text(2), Some("Capítulo dois"));
        assert!(lib.read_unit(&doc, 3, None, None).is_err());
        assert_eq!(lib.read_unit(&doc, 2, Some(true), None).unwrap().marks, [2]);
        let config = lib.config().clone();
        drop(lib);
        let lib = Library::open(&dirs, config).unwrap();
        let doc = lib.document(s.edition, s.id).unwrap();
        assert_eq!(doc.position, 2);
        assert_eq!(lib.read_unit(&doc, 2, None, None).unwrap().marks, [2]);
        assert_eq!(lib.text_coverage().unwrap().indexed, 0);
        lib.pool()
            .write_immediate(|c| {
                c.execute("UPDATE file SET edition_id=NULL WHERE id=?1", [s.id])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        assert!(lib.read_unit(&doc, 2, None, None).is_err());
        assert_eq!(lib.pool().read(|c| db::position(c, s.id)).unwrap(), 1);
        std::fs::write(s.path, "mudança").unwrap();
        assert!(doc.checked(&lib).is_err());
    }
}
