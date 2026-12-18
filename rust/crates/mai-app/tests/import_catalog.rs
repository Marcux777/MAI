//! RF-IMP-05. Monta bancos históricos fora do código de produção.
use mai_app::{import_catalog, AppDirs, BookDraft, Library, LibraryConfig};
use mai_core::reading::ReadingStatus;
use std::{fs, path::PathBuf, os::unix::fs::{DirBuilderExt, PermissionsExt}};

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

fn current_library(h: &Home) -> Library {
    let library = Library::create(&h.dirs, h.dirs.default_db()).unwrap();
    for title in ["Primeiro", "Segundo"] {
        library.register_book(BookDraft { title: title.into(), ..Default::default() }).unwrap();
    }
    library
}

#[test]
fn import_migrates_the_061_schema_without_changing_either_existing_catalog() {
    let h = home();
    let current = current_library(&h);
    let source = h.root.join("anterior.sqlite");
    let conn = rusqlite::Connection::open(&source).unwrap();
    // Esquema original de v0.6.1, também usado em v0.5.3.
    conn.execute_batch(include_str!("fixtures/schema-v0.6.1.sql")).unwrap();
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
    assert_eq!(fs::metadata(&report.path).unwrap().permissions().mode() & 0o777, 0o600);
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
    let library = current_library(&h);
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
