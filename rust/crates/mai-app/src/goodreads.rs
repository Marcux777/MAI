//! Prévia local e imutável do CSV selecionado no desktop.
use crate::{catalog_entry::checked_draft, AppError, BookDraft, Library};
use mai_core::social::{parse_goodreads_csv, GoodreadsRow};
use std::{fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

const LIMIT: u64 = 16 * 1024 * 1024;

pub struct Preview {
    rows: Vec<GoodreadsRow>,
    pub skipped: usize,
    pub repeated: usize,
}

impl Preview {
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

impl Library {
    pub fn preview_goodreads(&self, path: &Path) -> Result<Preview, AppError> {
        let file = OpenOptions::new().read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path).map_err(|_| AppError::Io)?;
        let meta = file.metadata().map_err(|_| AppError::Io)?;
        let invalid = AppError::BookInput("Escolha um CSV local do Goodreads de até 16 MiB.");
        if !meta.is_file() || meta.len() > LIMIT {
            return Err(invalid);
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes).map_err(|_| AppError::Io)?;
        if bytes.len() as u64 > LIMIT {
            return Err(invalid);
        }
        let mut rows = parse_goodreads_csv(&bytes).map_err(|_| {
            AppError::BookInput("Não foi possível ler o CSV do Goodreads. Confira o formato e a codificação UTF-8.")
        })?;
        let total = rows.len();
        rows.retain_mut(|row| {
            row.pages = row.pages.filter(|p| *p > 0);
            row.pub_year = row.pub_year.filter(|y| (1..=9999).contains(y));
            row.rating = row.rating.filter(|v| (0.5..=5.0).contains(v) && (v * 2.0).fract() == 0.0);
            row.bookshelves.clear();
            row.desktop_status().is_some()
                && row.goodreads_id.as_ref().is_none_or(|id| id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit()))
                && checked_draft(&BookDraft {
                    title: row.title.clone(), authors: row.authors.clone(),
                    publisher: row.publisher.clone().unwrap_or_default(), ..Default::default()
                }).is_ok()
        });
        if rows.is_empty() {
            return Err(AppError::BookInput("Nenhum livro válido. Confira Title e Exclusive Shelf no CSV do Goodreads."));
        }
        let skipped = total - rows.len();
        let selected = self.pool().read(|conn| mai_db::social::goodreads_candidates(conn, &rows))?;
        let repeated = rows.len() - selected.len();
        let rows = selected.into_iter().map(|i| rows[i].clone()).collect();
        Ok(Preview { rows, skipped, repeated })
    }

    pub fn import_goodreads(&self, preview: Preview) -> Result<usize, AppError> {
        Ok(self.pool().write_immediate(|conn| mai_db::social::insert_goodreads_tx(conn, &preview.rows))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppDirs;
    use mai_core::reading::ReadingStatus::*;
    use std::{fs, os::unix::fs::DirBuilderExt};

    fn library() -> (tempfile::TempDir, AppDirs, Library) {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        (tmp, dirs, library)
    }

    #[test]
    fn imported_and_manual_ratings_survive_the_first_reread() {
        let (tmp, _, lib) = library();
        let manual = lib.register_book(BookDraft { title: "Manual".into(), ..Default::default() }).unwrap();
        lib.set_rating(manual, Some(4.0)).unwrap();
        assert!(lib.readings(manual).unwrap().is_empty());
        let path = tmp.path().join("ratings.csv");
        fs::write(&path, "Title,Exclusive Shelf,My Rating\nImportado,currently-reading,4").unwrap();
        lib.import_goodreads(lib.preview_goodreads(&path).unwrap()).unwrap();
        let imported = *lib.search("Importado").unwrap().first().unwrap();
        for id in [manual, imported] {
            lib.set_reading_status(id, Reading).unwrap();
            lib.set_reading_status(id, Read).unwrap();
            assert_eq!(lib.reading_ratings(id).unwrap().get(&1), Some(&4.0));
            lib.start_reread(id).unwrap();
            lib.set_reading_status(id, Read).unwrap();
            lib.set_rating(id, Some(2.0)).unwrap();
            assert_eq!(lib.reading_ratings(id).unwrap(), [(1, 4.0), (2, 2.0)].into());
        }
    }

    #[test]
    fn preview_is_immutable_and_three_shelves_survive_reopening() {
        let (tmp, dirs, lib) = library();
        let path = tmp.path().join("export.csv");
        let csv = concat!(
            "\u{feff}Book Id,Title,Author,Exclusive Shelf,My Rating,ISBN13\r\n",
            "1,\"Água, terra\",Ana,read,4,\"=\"\"9780306406157\"\"\"\r\n",
            "2,Mar,Beatriz,currently-reading,0,\r\n",
            "3,Sol,Caio,to-read,0,\r\n",
            "4,Outro,David,read,3,9780306406157\r\n",
            "5,Erro,Eva,favorites,0,\r\n",
            "6,,Ana,read,0,\r\n",
        );
        fs::write(&path, csv).unwrap();
        let preview = lib.preview_goodreads(&path).unwrap();
        assert_eq!((preview.len(), preview.repeated, preview.skipped), (3, 1, 2));
        assert!(lib.snapshot().unwrap().books.is_empty());
        fs::write(&path, "Title,Exclusive Shelf\nTroca,read").unwrap();
        assert_eq!(lib.import_goodreads(preview).unwrap(), 3);
        let config = lib.config().clone();
        drop(lib);
        let lib = Library::open(&dirs, config).unwrap();
        let (snapshot, statuses) = lib.snapshot_with_reading_statuses().unwrap();
        assert_eq!(snapshot.books.len(), 3);
        for (title, expected, rating) in [
            ("Água, terra", Read, Some(4.0)), ("Mar", Reading, None), ("Sol", WantToRead, None)
        ] {
            let book = snapshot.books.iter().find(|b| b.title == title).unwrap();
            assert_eq!(statuses[&book.id], expected);
            assert_eq!(book.rating, rating);
            assert_eq!(lib.reading(book.id, 1).unwrap().status, expected);
        }
        assert_eq!(lib.search("Beatriz").unwrap().len(), 1);
        fs::write(&path, csv).unwrap();
        assert!(lib.preview_goodreads(&path).unwrap().is_empty());
    }

    #[test]
    fn rechecks_the_catalog_before_writing_and_preserves_progress() {
        let (tmp, _dirs, lib) = library();
        let path = tmp.path().join("export.csv");
        fs::write(&path, "Title,Author,Exclusive Shelf\nLivro,Ana,read").unwrap();
        let preview = lib.preview_goodreads(&path).unwrap();
        let id = lib.register_book(BookDraft {
            title: "Livro".into(), authors: vec!["Ana".into()], ..Default::default()
        }).unwrap();
        lib.set_reading_status(id, Reading).unwrap();
        lib.set_reading_progress(id, 1, Some(35), None).unwrap();
        assert_eq!(lib.import_goodreads(preview).unwrap(), 0);
        assert_eq!(lib.reading(id, 1).unwrap().current_page, Some(35));
        assert_eq!(lib.reading(id, 1).unwrap().status, Reading);
        fs::write(&path, "Title,Author\nLivro,Ana").unwrap();
        assert!(lib.preview_goodreads(&path).is_err());
    }
}
