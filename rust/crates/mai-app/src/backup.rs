//! Cópia de segurança, restauração e exportação do acervo.
//!
//! Nada aqui altera um acervo existente: a cópia lê o acervo aberto, a restauração cria um acervo
//! NOVO a partir de uma cópia, e a exportação só grava o arquivo pedido.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use mai_core::domain::{BookFilter, EditionDetail};
use mai_core::ports::BookRepository;
use mai_core::reading::{Reading, ReadingStatus};
use mai_db::SqliteBookRepository;
use mai_runtime::catalog;
use serde::Serialize;

use crate::config::create_private_dir;
use crate::{AppDirs, AppError, Library};

const PAGE: usize = 5_000;

/// Formatos de exportação.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// Tudo o que o acervo guarda, sem perdas.
    Json,
    /// Colunas do CSV do Goodreads (os cinco status viram as três estantes dele).
    GoodreadsCsv,
}

/// `AAAAMMDD-HHMMSS` em UTC, para nomes de arquivo.
fn stamp() -> String {
    let digits: String = mai_db::time::now_utc_sqlite().chars().filter(char::is_ascii_digit).collect();
    match (digits.get(..8), digits.get(8..14)) {
        (Some(date), Some(time)) => format!("{date}-{time}"),
        _ => digits,
    }
}

fn short_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_owned()
}

/// Cria `dir/name` novo (`O_EXCL`), `0600`, sem seguir link no último componente.
fn create_private_file(dir: &Path, name: &str) -> std::io::Result<(File, PathBuf)> {
    let path = dir.join(name);
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)?;
    Ok((file, path))
}

impl Library {
    /// Grava uma cópia verificada do acervo aberto em `dir` e devolve o arquivo criado. A pasta
    /// padrão do app é criada (privada) se faltar; outra pasta precisa existir. As recusas são as
    /// da migração: pasta do próprio acervo, pasta em memória, pasta de terceiros, link.
    pub fn backup(&self, dirs: &AppDirs, dir: &Path) -> Result<PathBuf, AppError> {
        if dir == dirs.default_backups() {
            create_private_dir(dir)?;
        }
        catalog::backup(self.pool(), dir).map_err(|e| AppError::Backup(e.code))
    }

    /// Exporta o acervo para um arquivo novo `0600` em `dir` e devolve o caminho.
    pub fn export(&self, dir: &Path, format: ExportFormat) -> Result<PathBuf, AppError> {
        if !dir.is_absolute() || !fs::metadata(dir).is_ok_and(|m| m.is_dir()) {
            return Err(AppError::Export("escolha uma pasta existente"));
        }
        let data = self.export_data()?;
        let (extension, bytes) = match format {
            ExportFormat::Json => (
                "json",
                serde_json::to_vec_pretty(&data).map_err(|_| AppError::Export("falha ao montar o JSON"))?,
            ),
            ExportFormat::GoodreadsCsv => ("csv", goodreads_csv(&data).into_bytes()),
        };
        let name = format!("mai-acervo-{}-{}.{extension}", stamp(), short_id());
        let (file, path) =
            create_private_file(dir, &name).map_err(|_| AppError::Export("não foi possível criar o arquivo nessa pasta"))?;
        let written = (|| {
            let mut out = BufWriter::new(&file);
            out.write_all(&bytes)?;
            out.flush()?;
            file.sync_all()
        })();
        if written.is_err() {
            // Só o arquivo que esta chamada criou.
            let _ = fs::remove_file(&path);
            return Err(AppError::Export("falha ao gravar o arquivo"));
        }
        Ok(path)
    }

    fn export_data(&self) -> Result<ExportData, AppError> {
        let repo = SqliteBookRepository::new(self.pool());
        let mut added: Vec<(i64, Option<String>)> = Vec::new();
        loop {
            let (total, page) = repo.list_books(&BookFilter { limit: PAGE, offset: added.len(), ..Default::default() })?;
            let got = page.len();
            added.extend(page.into_iter().map(|row| (row.edition_id, row.added_at)));
            if got == 0 || added.len() as i64 >= total {
                break;
            }
        }
        // Ordem estável no arquivo: a do cadastro.
        added.sort_unstable_by_key(|(id, _)| *id);
        let (details, readings, shelves, pairs) = self.pool().read(|conn| {
            let mut details: Vec<EditionDetail> = Vec::with_capacity(added.len());
            for (id, _) in &added {
                // Um livro apagado entre a listagem e a leitura simplesmente não entra.
                if let Some(detail) = mai_db::books::get_detail_conn(conn, *id)? {
                    details.push(detail);
                }
            }
            Ok((
                details,
                mai_db::reading::all_readings_conn(conn)?,
                mai_db::collections::list_collections_conn(conn)?.items,
                mai_db::shelf::collection_pairs_conn(conn)?,
            ))
        })?;
        let added: HashMap<i64, Option<String>> = added.into_iter().collect();
        let mut by_edition: BTreeMap<i64, Vec<Reading>> = BTreeMap::new();
        for reading in readings {
            by_edition.entry(reading.edition_id).or_default().push(reading);
        }
        let mut shelves_of: HashMap<i64, Vec<i64>> = HashMap::new();
        for (shelf, edition) in pairs {
            shelves_of.entry(edition).or_default().push(shelf);
        }
        let books = details
            .into_iter()
            .map(|d| {
                let readings = by_edition.remove(&d.edition_id).unwrap_or_default();
                // A mesma regra da tela: a leitura mais recente, senão a coluna antiga.
                let status = mai_core::reading::book_status(&readings)
                    .or_else(|| ReadingStatus::from_legacy(&d.read_status))
                    .unwrap_or(ReadingStatus::WantToRead);
                let mut shelves = shelves_of.remove(&d.edition_id).unwrap_or_default();
                shelves.sort_unstable();
                ExportBook {
                    id: d.edition_id,
                    added_at: added.get(&d.edition_id).cloned().flatten(),
                    title: d.title,
                    subtitle: d.subtitle,
                    authors: d.authors,
                    publisher: d.publisher,
                    year: d.year,
                    pages: d.pages,
                    format: d.format,
                    language: d.language,
                    description: d.description,
                    series: d.series,
                    series_position: d.series_position,
                    tags: d.tags,
                    identifiers: d
                        .identifiers
                        .into_iter()
                        .map(|i| ExportIdentifier { scheme: i.scheme, value: i.value })
                        .collect(),
                    rating: d.rating,
                    status: status.as_str(),
                    readings,
                    shelves,
                    files: d
                        .files
                        .into_iter()
                        .map(|f| ExportFile { path: f.path, ext: f.ext, size: f.size, sha256: f.sha256, drm: f.drm })
                        .collect(),
                }
            })
            .collect();
        Ok(ExportData {
            format: "mai-export/1",
            exported_at: mai_db::time::now_utc_iso(),
            books,
            shelves: shelves
                .into_iter()
                .map(|s| ExportShelf { id: s.id, name: s.name, parent_id: s.parent_id })
                .collect(),
        })
    }
}

/// Cria um acervo NOVO a partir de uma cópia de segurança e devolve o caminho dele. O acervo em
/// uso e a própria cópia não são alterados; quem chama decide se passa a usar o novo.
pub fn restore_as_new(dirs: &AppDirs, backup: &Path) -> Result<PathBuf, AppError> {
    copy_catalog(dirs, backup, false).map(|copy| copy.path)
}

pub struct CatalogImport {
    pub path: PathBuf,
    pub works: i64,
    pub editions: i64,
    pub files: i64,
    pub collections: i64,
}

/// RF-IMP-05. Migra apenas uma cópia privada do SQLite fechado.
pub fn import_catalog(dirs: &AppDirs, source: &Path) -> Result<CatalogImport, AppError> {
    copy_catalog(dirs, source, true)
}

fn check_sidecars(path: &Path) -> Result<(), AppError> {
    for suffix in ["-wal", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match fs::symlink_metadata(name) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Ok(m) if m.is_file() && m.len() == 0 => {}
            _ => return Err(AppError::Restore(
                "feche o MAI de origem ou use uma cópia de segurança íntegra, há um diário SQLite pendente",
            )),
        }
    }
    Ok(())
}

fn copy_catalog(dirs: &AppDirs, backup: &Path, importing: bool) -> Result<CatalogImport, AppError> {
    use std::os::unix::fs::MetadataExt;
    if !backup.is_absolute() {
        return Err(AppError::Restore("o caminho da cópia precisa ser absoluto"));
    }
    if !fs::symlink_metadata(backup).is_ok_and(|m| m.is_file()) {
        return Err(AppError::Restore("a cópia não é um arquivo comum (links não são aceitos)"));
    }
    // Um banco em uso tem dados no `-wal` ao lado: copiar só o arquivo principal perderia esses dados.
    check_sidecars(backup)?;
    let mut source = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(backup)
        .map_err(|_| AppError::Restore("não foi possível ler a cópia"))?;
    if !source.metadata().is_ok_and(|m| m.is_file()) {
        return Err(AppError::Restore("a cópia não é um arquivo comum (links não são aceitos)"));
    }
    if importing {
        source.try_lock_shared().map_err(|_| AppError::Restore("feche o acervo de origem antes de importar"))?;
    }
    let stamp_source = |m: fs::Metadata| (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec());
    let before = stamp_source(source.metadata().map_err(|_| AppError::Io)?);
    let folder = dirs.default_db().parent().map(Path::to_path_buf).ok_or(AppError::Io)?;
    create_private_dir(&folder)?;
    let kind = if importing { "importado" } else { "restaurado" };
    let name = format!("mai-{kind}-{}-{}.db", stamp(), short_id());
    let (mut target, path) = create_private_file(&folder, &name)
        .map_err(|_| AppError::Restore("não foi possível criar o acervo novo"))?;
    // Daqui em diante, qualquer falha apaga só o que esta chamada criou.
    let copied = std::io::copy(&mut source, &mut target).and_then(|n| target.sync_all().map(|_| n));
    drop(target);
    let ready = (|| {
        let bytes = copied.map_err(|_| AppError::Restore("falha ao copiar"))?;
        check_sidecars(backup)?;
        if bytes != before.2 || fs::symlink_metadata(backup).map(stamp_source).ok() != Some(before) {
            return Err(AppError::Restore("a origem mudou durante a cópia"));
        }
        make_openable(dirs, &path, importing)
    })();
    ready.inspect_err(|_| {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let _ = fs::remove_file(format!("{}{suffix}", path.display()));
        }
    })
}

/// Confere o acervo recém-copiado e o deixa pronto para abrir. Uma cópia de segurança é um arquivo
/// único (sem WAL), então o acervo novo passa pela atualização de estrutura normal do catálogo,
/// com a autorização calculada aqui mesmo: o arquivo acabou de ser criado por esta chamada, e a
/// cópia de origem continua intacta.
fn make_openable(dirs: &AppDirs, path: &Path, importing: bool) -> Result<CatalogImport, AppError> {
    let broken = AppError::Restore("o arquivo não é uma cópia íntegra de um acervo da MAI");
    // Inspeção por cópia, a mesma do `mai-init-db --check`: recusa o que não é um acervo íntegro.
    let inspection = catalog::check(path, None).map_err(|_| broken.clone())?;
    let count = |table: &str| inspection.counts.iter().find(|(name, _)| name == table).map(|(_, n)| *n);
    let report = CatalogImport {
        path: path.to_owned(),
        works: count("work").ok_or_else(|| broken.clone())?,
        editions: count("edition").ok_or_else(|| broken.clone())?,
        files: count("file").unwrap_or_default(),
        collections: count("collection").unwrap_or_default(),
    };
    if inspection.needs.is_empty() {
        return Ok(report);
    }
    let backups = dirs.default_backups();
    create_private_dir(&backups)?;
    let opened = catalog::open(&catalog::OpenRequest {
        db_path: path.to_path_buf(),
        create: false,
        external_sql: None,
        authorization: Some(inspection.token),
        backup_dir: Some(backups),
        readers: 1,
    })
    .map_err(|_| broken.clone())?;
    // O catálogo exige uma cópia antes de migrar; aqui ela duplica a cópia de origem. Sai só
    // o arquivo que esta chamada acabou de criar.
    let duplicate = opened.backup.clone();
    drop(opened);
    if let Some(duplicate) = duplicate {
        let _ = fs::remove_file(duplicate);
    }
    if importing {
        let after = catalog::check(path, None).map_err(|_| broken.clone())?;
        if !after.needs.is_empty() || !inspection.counts.iter().all(|entry| after.counts.contains(entry)) {
            return Err(AppError::Restore("a conferência do acervo após a atualização falhou"));
        }
    }
    Ok(report)
}

#[derive(Serialize)]
struct ExportData {
    format: &'static str,
    exported_at: String,
    books: Vec<ExportBook>,
    shelves: Vec<ExportShelf>,
}

#[derive(Serialize)]
struct ExportBook {
    id: i64,
    title: String,
    subtitle: String,
    authors: Vec<String>,
    publisher: Option<String>,
    year: Option<i32>,
    pages: Option<i32>,
    format: Option<String>,
    language: Option<String>,
    description: Option<String>,
    series: Option<String>,
    series_position: Option<f64>,
    tags: Vec<String>,
    identifiers: Vec<ExportIdentifier>,
    rating: Option<f64>,
    /// Um dos cinco códigos de `ReadingStatus`.
    status: &'static str,
    readings: Vec<Reading>,
    /// Ids de `shelves`.
    shelves: Vec<i64>,
    files: Vec<ExportFile>,
    added_at: Option<String>,
}

#[derive(Serialize)]
struct ExportIdentifier {
    scheme: String,
    value: String,
}

#[derive(Serialize)]
struct ExportFile {
    path: String,
    ext: Option<String>,
    size: Option<i64>,
    sha256: Option<String>,
    drm: bool,
}

#[derive(Serialize)]
struct ExportShelf {
    id: i64,
    name: String,
    parent_id: Option<i64>,
}

/// Campo de CSV: sempre entre aspas. Um texto que começa com `=`, `+`, `-`, `@`, tab ou CR ganha
/// um apóstrofo na frente, para uma planilha não o tratar como fórmula.
fn csv_field(text: &str) -> String {
    let risky = text.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let body = text.replace('"', "\"\"");
    if risky {
        format!("\"'{body}\"")
    } else {
        format!("\"{body}\"")
    }
}

fn goodreads_csv(data: &ExportData) -> String {
    let shelf_names: HashMap<i64, &str> = data.shelves.iter().map(|s| (s.id, s.name.as_str())).collect();
    let mut out = String::from(
        "Title,Author,Additional Authors,ISBN,ISBN13,My Rating,Publisher,Number of Pages,Year Published,Date Added,Bookshelves,Exclusive Shelf\r\n",
    );
    for book in &data.books {
        let isbn = |scheme: &str| {
            book.identifiers
                .iter()
                .find(|i| i.scheme.eq_ignore_ascii_case(scheme))
                .map(|i| i.value.chars().filter(|c| c.is_ascii_digit() || matches!(c, 'X' | 'x')).collect::<String>())
                .unwrap_or_default()
        };
        // O Goodreads só tem três estantes exclusivas; Pausado e Abandonado ficam também como estante comum.
        let (exclusive, extra) = match book.status {
            "read" => ("read", None),
            "reading" => ("currently-reading", None),
            "paused" => ("currently-reading", Some("paused")),
            "abandoned" => ("to-read", Some("abandoned")),
            _ => ("to-read", None),
        };
        let mut shelves: Vec<&str> = book.shelves.iter().filter_map(|id| shelf_names.get(id).copied()).collect();
        shelves.extend(book.tags.iter().map(String::as_str));
        shelves.extend(extra);
        let number = |n: Option<i32>| n.map(|n| n.to_string()).unwrap_or_default();
        let fields = [
            csv_field(&book.title),
            csv_field(book.authors.first().map_or("", String::as_str)),
            csv_field(&book.authors.iter().skip(1).cloned().collect::<Vec<_>>().join(", ")),
            csv_field(&isbn("ISBN10")),
            csv_field(&isbn("ISBN13")),
            // O Goodreads usa estrelas inteiras; 0 = sem nota.
            csv_field(&book.rating.map(|r| (r.round() as i64).clamp(0, 5).to_string()).unwrap_or_else(|| "0".into())),
            csv_field(book.publisher.as_deref().unwrap_or("")),
            csv_field(&number(book.pages)),
            csv_field(&number(book.year)),
            csv_field(book.added_at.as_deref().and_then(|d| d.get(..10)).unwrap_or("")),
            csv_field(&shelves.join(", ")),
            csv_field(exclusive),
        ];
        out.push_str(&fields.join(","));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BookDraft, LibraryConfig};
    use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};

    struct Home {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        dirs: AppDirs,
    }

    fn home() -> Home {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let home = root.join("home");
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = AppDirs { config: home.join("config"), data: home.join("data"), home };
        Home { _tmp: tmp, root, dirs }
    }

    fn library_with_books(h: &Home) -> Library {
        let library = Library::create(&h.dirs, h.dirs.default_db()).unwrap();
        let first = library
            .register_book(BookDraft {
                title: "Dom Casmurro".into(),
                authors: vec!["Machado de Assis".into(), "Outra Pessoa".into()],
                isbn: "0441569595".into(),
                publisher: "Garnier".into(),
                year: Some(1899),
                pages: Some(256),
                ..Default::default()
            })
            .unwrap();
        let second = library
            .register_book(BookDraft { title: "=HYPERLINK(\"http://x\")".into(), ..Default::default() })
            .unwrap();
        library.set_reading_status(first, ReadingStatus::Paused).unwrap();
        library.set_rating(first, Some(4.5)).unwrap();
        library.create_shelf("Clássicos \"BR\"", None).unwrap();
        let shelf = library.shelf_choices(None).unwrap()[0].id;
        library.change_book_shelves(first, &[(shelf, true)]).unwrap();
        assert!(second > first);
        library
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_backup_is_a_private_verified_copy_and_the_refusals_write_nothing() {
        let h = home();
        let library = library_with_books(&h);
        let db = library.config().db_path.clone();
        let dir = h.dirs.default_backups();
        let copy = library.backup(&h.dirs, &dir).unwrap();
        assert!(copy.starts_with(&dir));
        assert_eq!(mode(&copy), 0o600);
        assert_eq!(mode(&dir), 0o700);
        // A cópia é um acervo completo: restaurada, traz os mesmos livros.
        let again = library.backup(&h.dirs, &dir).unwrap();
        assert_ne!(copy, again, "uma cópia nunca substitui outra");

        let db_dir = db.parent().unwrap().to_path_buf();
        assert_eq!(library.backup(&h.dirs, &db_dir), Err(AppError::Backup("db_backup_dir_is_db_dir")));
        assert_eq!(library.backup(&h.dirs, Path::new("relativa")), Err(AppError::Backup("db_dir_insecure")));
        let open = h.root.join("aberta");
        fs::DirBuilder::new().mode(0o777).create(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(library.backup(&h.dirs, &open), Err(AppError::Backup("db_dir_insecure")));
        let link = h.root.join("atalho");
        symlink(&dir, &link).unwrap();
        assert!(matches!(library.backup(&h.dirs, &link), Err(AppError::Backup(_))));
        assert_eq!(fs::read_dir(&open).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        // O acervo continua aberto e utilizável.
        assert_eq!(library.snapshot().unwrap().books.len(), 2);
    }

    #[test]
    fn import_migrates_the_061_schema_without_changing_either_existing_catalog() {
        let h = home();
        let current = library_with_books(&h);
        let source = h.root.join("anterior.sqlite");
        let conn = rusqlite::Connection::open(&source).unwrap();
        // Esquema original de v0.6.1, também usado em v0.5.3.
        conn.execute_batch(include_str!("../tests/fixtures/schema-v0.6.1.sql")).unwrap();
        conn.execute_batch("
            INSERT INTO work(id,title) VALUES(1,'Memórias');
            INSERT INTO author(id,name) VALUES(1,'Ana');
            INSERT INTO work_author(work_id,author_id) VALUES(1,1);
            INSERT INTO edition(id,work_id,title,pages,rating,read_status)
                VALUES(7,1,'Memórias',300,4.5,'read'),(8,1,'Memórias II',350,NULL,'unread');
            INSERT INTO identifier(edition_id,scheme,value) VALUES(7,'ISBN13','9780306406157');
            INSERT INTO file(edition_id,path,ext) VALUES(7,'/antigo/livro.epub','epub');
            INSERT INTO collection(id,name) VALUES(1,'Favoritos');
            INSERT INTO collection_item(collection_id,edition_id) VALUES(1,7);
            INSERT INTO reading(edition_id,number,status,finished_on,stopped_at_page)
                VALUES(7,1,'read','2025-06-01',NULL),(7,2,'paused',NULL,86);
        ").unwrap();
        drop(conn);
        let before = fs::read(&source).unwrap();
        let report = import_catalog(&h.dirs, &source).unwrap();
        assert_eq!((report.works, report.editions, report.files, report.collections), (1, 2, 1, 1));
        assert_eq!(fs::read(&source).unwrap(), before);
        assert_eq!(mode(&report.path), 0o600);
        assert_ne!(report.path, current.config().db_path);
        let config = LibraryConfig { db_path: report.path, ..current.config().clone() };
        let imported = Library::open(&h.dirs, config).unwrap();
        let snapshot = imported.snapshot().unwrap();
        assert_eq!(snapshot.books.len(), 2);
        assert_eq!(snapshot.collections[0].books, [7]);
        let book = snapshot.books.iter().find(|book| book.id == 7).unwrap();
        assert_eq!(book.authors, "Ana");
        assert_eq!(book.rating, Some(4.5));
        assert_eq!(imported.detail(7).unwrap().files[0].path, "/antigo/livro.epub");
        assert_eq!(imported.reading(7, 1).unwrap().finished_on.as_deref(), Some("2025-06-01"));
        assert_eq!(imported.reading(7, 2).unwrap().stopped_at_page, Some(86));
        assert_eq!(imported.reading(7, 2).unwrap().status, ReadingStatus::Paused);
        assert!(imported.search("9780306406157").unwrap().contains(&7));
        assert_eq!(current.snapshot().unwrap().books.len(), 2);
    }

    #[test]
    fn import_refuses_active_incomplete_or_unrelated_sources() {
        let h = home();
        let library = library_with_books(&h);
        let source = library.config().db_path.clone();
        assert!(import_catalog(&h.dirs, &source).is_err());
        drop(library);
        let folder = source.parent().unwrap();
        for suffix in ["-wal", "-journal"] {
            let side = PathBuf::from(format!("{}{suffix}", source.display()));
            fs::write(&side, b"pending").unwrap();
            assert!(import_catalog(&h.dirs, &source).is_err());
            fs::remove_file(side).unwrap();
        }
        let other = h.root.join("other.db");
        rusqlite::Connection::open(&other).unwrap().execute_batch("CREATE TABLE unrelated(id INTEGER)").unwrap();
        assert!(import_catalog(&h.dirs, &other).is_err());
        assert!(!fs::read_dir(folder).unwrap().flatten().any(|entry|
            entry.file_name().to_string_lossy().starts_with("mai-importado-")));
    }

    #[test]
    fn restoring_creates_a_new_library_and_leaves_the_current_one_and_the_copy_alone() {
        let h = home();
        let library = library_with_books(&h);
        let config = library.config().clone();
        let copy = library.backup(&h.dirs, &h.dirs.default_backups()).unwrap();
        // Depois da cópia, o acervo em uso muda: a restauração traz o estado da cópia.
        let later = library.register_book(BookDraft { title: "Depois da cópia".into(), ..Default::default() }).unwrap();
        let copy_bytes = fs::read(&copy).unwrap();

        let restored = restore_as_new(&h.dirs, &copy).unwrap();
        assert_ne!(restored, config.db_path);
        assert_eq!(restored.parent(), config.db_path.parent());
        assert_eq!(mode(&restored), 0o600);
        assert_eq!(fs::read(&copy).unwrap(), copy_bytes, "a cópia não muda");
        assert_eq!(library.snapshot().unwrap().books.len(), 3, "o acervo em uso não muda");
        assert!(library.detail(later).is_ok());

        // Só a cópia de origem fica na pasta de cópias.
        assert_eq!(fs::read_dir(h.dirs.default_backups()).unwrap().count(), 1);
        let other = Library::open(&h.dirs, LibraryConfig { db_path: restored, ..config }).unwrap();
        let (snapshot, statuses) = other.snapshot_with_reading_statuses().unwrap();
        assert_eq!(snapshot.books.len(), 2);
        assert!(statuses.values().any(|s| *s == ReadingStatus::Paused));
        assert_eq!(other.shelf_choices(None).unwrap().len(), 1);
    }

    #[test]
    fn restoring_refuses_what_is_not_a_backup_and_leaves_no_file_behind() {
        let h = home();
        let library = library_with_books(&h);
        let db = library.config().db_path.clone();
        let data_dir = db.parent().unwrap().to_path_buf();
        let files_before = fs::read_dir(&data_dir).unwrap().count();

        let garbage = h.root.join("lixo.db");
        fs::write(&garbage, b"isto nao e um banco").unwrap();
        assert!(matches!(restore_as_new(&h.dirs, &garbage), Err(AppError::Restore(_))));
        let link = h.root.join("atalho.db");
        symlink(&garbage, &link).unwrap();
        assert!(matches!(restore_as_new(&h.dirs, &link), Err(AppError::Restore(_))));
        assert!(matches!(restore_as_new(&h.dirs, Path::new("relativa.db")), Err(AppError::Restore(_))));
        assert!(matches!(restore_as_new(&h.dirs, &h.root), Err(AppError::Restore(_))));
        // O próprio acervo em uso (com -wal) não é uma cópia de segurança.
        assert!(matches!(restore_as_new(&h.dirs, &db), Err(AppError::Restore(_))));
        assert_eq!(fs::read_dir(&data_dir).unwrap().count(), files_before);
    }

    #[test]
    fn the_json_export_is_complete_private_and_never_overwrites() {
        let h = home();
        let library = library_with_books(&h);
        let out = h.root.join("saida");
        fs::create_dir(&out).unwrap();
        let path = library.export(&out, ExportFormat::Json).unwrap();
        assert_eq!(mode(&path), 0o600);
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["format"], "mai-export/1");
        let books = json["books"].as_array().unwrap();
        assert_eq!(books.len(), 2);
        let first = &books[0];
        assert_eq!(first["title"], "Dom Casmurro");
        assert_eq!(first["authors"], serde_json::json!(["Machado de Assis", "Outra Pessoa"]));
        assert_eq!(first["status"], "paused");
        assert_eq!(first["readings"][0]["status"], "paused");
        assert_eq!(first["rating"], 4.5);
        assert_eq!(first["identifiers"][0]["value"], "9780441569595");
        assert_eq!(first["shelves"].as_array().unwrap().len(), 1);
        assert_eq!(json["shelves"][0]["name"], "Clássicos \"BR\"");
        assert_eq!(books[1]["status"], "want_to_read");

        let second = library.export(&out, ExportFormat::Json).unwrap();
        assert_ne!(path, second);
        assert!(matches!(library.export(&out.join("nao-existe"), ExportFormat::Json), Err(AppError::Export(_))));
        assert!(matches!(library.export(Path::new("relativa"), ExportFormat::Json), Err(AppError::Export(_))));
    }

    #[test]
    fn the_csv_export_quotes_every_field_and_defuses_spreadsheet_formulas() {
        let h = home();
        let library = library_with_books(&h);
        let out = h.root.join("saida");
        fs::create_dir(&out).unwrap();
        let path = library.export(&out, ExportFormat::GoodreadsCsv).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.split("\r\n").collect();
        assert!(lines[0].starts_with("Title,Author,Additional Authors,ISBN,ISBN13,My Rating"));
        assert!(
            lines[1].starts_with(
                "\"Dom Casmurro\",\"Machado de Assis\",\"Outra Pessoa\",\"\",\"9780441569595\",\"5\",\"Garnier\",\"256\",\"1899\",\""
            ),
            "{}",
            lines[1]
        );
        assert!(lines[1].ends_with(",\"Clássicos \"\"BR\"\", paused\",\"currently-reading\""), "{}", lines[1]);
        assert!(lines[2].starts_with("\"'=HYPERLINK(\"\"http://x\"\")\","), "{}", lines[2]);
        assert!(lines[2].ends_with(",\"to-read\""));
        assert_eq!(csv_field("-1+1"), "\"'-1+1\"");
        assert_eq!(csv_field("normal, com vírgula"), "\"normal, com vírgula\"");
    }
}
