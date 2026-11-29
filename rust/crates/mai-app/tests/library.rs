//! R1–R5 da SPEC-UI-1, sempre com acervos sintéticos em pasta temporária.

use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use mai_app::{
    candidates, suggest_folders, AppDirs, AppError, DesktopConfig, FileRefusal, ImportStatus,
    Library, LibraryConfig,
};
use mai_core::domain::ExtractedMetadata;
use mai_core::ports::{FileExtractor, PortError};
use rusqlite::{params, Connection};
use tempfile::TempDir;

struct Home {
    _tmp: TempDir,
    dirs: AppDirs,
    root: PathBuf,
}

fn home() -> Home {
    // Em disco e com permissões privadas, como a proteção do acervo exige.
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    let dirs = AppDirs {
        config: home.join(".config/MAI"),
        data: home.join(".local/share/MAI"),
        home,
    };
    Home { _tmp: tmp, dirs, root }
}

fn new_library(h: &Home) -> Library {
    Library::create(&h.dirs, h.dirs.default_db()).unwrap()
}

/// Extrator que não roda auxiliar nenhum.
struct Plain;
impl FileExtractor for Plain {
    fn extract(&self, _path: &str) -> Result<ExtractedMetadata, PortError> {
        Ok(ExtractedMetadata {
            title: None,
            authors: vec![],
            identifiers: vec![],
            language: None,
            year: None,
            pages: None,
            format: Some("pdf".into()),
            drm: false,
        })
    }
}

struct Broken;
impl FileExtractor for Broken {
    fn extract(&self, _path: &str) -> Result<ExtractedMetadata, PortError> {
        Err(PortError::Storage("falha injetada".into()))
    }
}

fn book_file(dir: &Path, name: &str, content: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, format!("%PDF-1.4\n{content}\n%%EOF\n")).unwrap();
    path
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn stamp(path: &Path) -> (u64, u64, i64, i64, Vec<u8>) {
    let m = fs::metadata(path).unwrap();
    (m.ino(), m.len(), m.mtime(), m.mtime_nsec(), fs::read(path).unwrap())
}

#[test]
fn config_is_private_and_an_unreadable_one_is_never_rewritten() {
    let h = home();
    let path = h.dirs.config_file();
    assert_eq!(DesktopConfig::load(&path).unwrap(), DesktopConfig::default());
    let config = DesktopConfig {
        dark: Some(true),
        library: Some(LibraryConfig {
            db_path: h.dirs.default_db(),
            uploads_dir: h.dirs.default_uploads(),
            source_dirs: vec![h.root.clone()],
            library_dirs: vec![],
        }),
    };
    config.save(&path).unwrap();
    assert_eq!(DesktopConfig::load(&path).unwrap(), config);
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(&h.dirs.config).unwrap().mode() & 0o777, 0o700);

    fs::write(&path, "isto = [não é toml").unwrap();
    assert!(matches!(DesktopConfig::load(&path), Err(AppError::ConfigUnreadable(_))));
    assert!(config.save(&path).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "isto = [não é toml");

    let target = h.root.join("alheio.toml");
    fs::write(&target, "dark = false\n").unwrap();
    fs::remove_file(&path).unwrap();
    symlink(&target, &path).unwrap();
    assert!(DesktopConfig::load(&path).is_err());
    assert!(config.save(&path).is_err());
    assert_eq!(fs::read_to_string(&target).unwrap(), "dark = false\n");
}

#[test]
fn folders_never_cover_the_home_or_pass_through_links() {
    let h = home();
    let inside = h.dirs.home.join("Livros");
    fs::create_dir(&inside).unwrap();
    let link = h.root.join("atalho");
    symlink(&inside, &link).unwrap();
    assert!(mai_app::validate_folder(&inside, &h.dirs.home).is_ok());
    for refused in [
        PathBuf::from("/"),
        h.dirs.home.clone(),
        h.root.clone(),
        PathBuf::from("Livros"),
        inside.join("../Livros"),
        link,
        h.root.join("ausente"),
    ] {
        assert!(
            mai_app::validate_folder(&refused, &h.dirs.home).is_err(),
            "{}",
            refused.display()
        );
    }
}

#[test]
fn folders_never_cover_the_real_home_behind_a_link() {
    let h = home();
    let link = h.root.join("home-link");
    symlink(&h.dirs.home, &link).unwrap();
    // a pasta pessoal chega como link: a pasta real e as acima dela continuam recusadas
    for refused in [h.dirs.home.clone(), h.root.clone()] {
        assert!(
            mai_app::validate_folder(&refused, &link).is_err(),
            "{}",
            refused.display()
        );
    }
    let inside = h.dirs.home.join("Livros");
    fs::create_dir(&inside).unwrap();
    assert!(mai_app::validate_folder(&inside, &link).is_ok());
    // sem pasta pessoal conferível, nada é autorizado
    assert!(mai_app::validate_folder(&inside, &h.root.join("ausente")).is_err());
}

#[test]
fn candidates_are_listed_by_metadata_only_and_folders_never_come_from_relative_paths() {
    let h = home();
    let old = h.dirs.home.join(".mai/data/mai.db");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, "não é um banco").unwrap();
    fs::create_dir(h.dirs.home.join(".mai/uploads")).unwrap();
    let before = stamp(&old);
    let env = |key: &str| match key {
        "MAI_DB_PATH" => Some("var/data/mai.db".to_string()),
        "MAI_UPLOAD_DIR" => Some("var/uploads".to_string()),
        "MAI_LIBRARY_DIR" => Some(format!("relativo:{}", h.root.display())),
        _ => None,
    };
    let found = candidates(&h.dirs, env, None);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, old);
    let suggestion = suggest_folders(&h.dirs, &old, env);
    assert_eq!(suggestion.uploads_dir, h.dirs.home.join(".mai/uploads"));
    assert_eq!(suggestion.library_dirs, vec![h.root.clone()]);
    assert!(suggestion.source_dirs.is_empty());
    assert_eq!(stamp(&old), before);
}

#[test]
fn creating_never_replaces_an_existing_file() {
    let h = home();
    let taken = h.root.join("ocupado.db");
    fs::write(&taken, "conteúdo").unwrap();
    assert!(matches!(
        Library::create(&h.dirs, taken.clone()),
        Err(AppError::AlreadyExists(_))
    ));
    assert_eq!(fs::read_to_string(&taken).unwrap(), "conteúdo");
    let library = new_library(&h);
    assert_eq!(library.snapshot().unwrap().books.len(), 0);
    assert_eq!(fs::metadata(h.dirs.default_db()).unwrap().mode() & 0o777, 0o600);
}

#[test]
fn a_configured_library_that_is_missing_is_an_error_and_nothing_is_created() {
    let h = home();
    let library = new_library(&h);
    let config = library.config().clone();
    drop(library);
    let missing = LibraryConfig { db_path: h.root.join("sumiu.db"), ..config };
    let error = Library::open(&h.dirs, missing.clone()).unwrap_err();
    assert_eq!(error, AppError::Catalog("db_not_found"));
    assert!(!missing.db_path.exists());
}

#[test]
fn a_library_needing_migration_is_refused_untouched_even_with_authorization_in_the_environment() {
    let h = home();
    let library = new_library(&h);
    let config = library.config().clone();
    drop(library);
    let conn = Connection::open(&config.db_path).unwrap();
    let mode: String = conn
        .query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "delete");
    drop(conn);
    // Autorização verdadeira e pasta de backup no ambiente: a interface não pode usá-las.
    let token = mai_runtime::catalog::check(&config.db_path, None).unwrap().token;
    let backups = h.root.join("backups");
    fs::create_dir(&backups).unwrap();
    std::env::set_var("MAI_AUTHORIZE_DB_UPGRADE", &token);
    std::env::set_var("MAI_BACKUP_DIR", &backups);
    let before = stamp(&config.db_path);
    let error = Library::open(&h.dirs, config.clone()).unwrap_err();
    assert_eq!(error, AppError::Catalog("db_upgrade_requires_authorization"));
    assert!(error.message().contains("Nada foi alterado"));
    assert_eq!(stamp(&config.db_path), before);
    assert!(entries(&backups).is_empty());
}

#[test]
fn a_symlinked_database_and_a_second_owner_are_refused() {
    let h = home();
    let library = new_library(&h);
    let config = library.config().clone();
    assert!(Library::open(&h.dirs, config.clone()).is_err());
    drop(library);
    let link = h.dirs.data.join("data/atalho.db");
    symlink(&config.db_path, &link).unwrap();
    let error = Library::open(&h.dirs, LibraryConfig { db_path: link, ..config.clone() }).unwrap_err();
    assert_eq!(error, AppError::Catalog("db_path_symlink"));
    assert!(Library::open(&h.dirs, config).is_ok());
}

#[test]
fn import_copies_into_the_import_folder_and_keeps_the_original() {
    let h = home();
    let library = new_library(&h);
    let downloads = h.root.join("downloads");
    fs::create_dir(&downloads).unwrap();
    let source = book_file(&downloads, "Meu Livro (1).pdf", "um");
    let before = stamp(&source);
    let first = library.import_file(&source, &Plain, &[]);
    assert_eq!(first.status, ImportStatus::Added, "{first:?}");
    assert_eq!(stamp(&source), before);
    let uploads = h.dirs.default_uploads();
    let copies = entries(&uploads);
    assert_eq!(copies.len(), 1);
    assert!(copies[0].ends_with("_Meu_Livro__1_.pdf"), "{copies:?}");
    // O mesmo conteúdo não vira outro livro nem deixa cópia sobrando.
    assert_eq!(library.import_file(&source, &Plain, &[]).status, ImportStatus::AlreadyThere);
    assert_eq!(entries(&uploads), copies);
    let snapshot = library.snapshot().unwrap();
    assert_eq!(snapshot.books.len(), 1);
    assert!(snapshot.books[0].has_file);
}

#[test]
fn import_keeps_the_extension_of_a_name_without_latin_letters() {
    let h = home();
    let library = new_library(&h);
    let source = book_file(&h.root, "книга.pdf", "três");
    let result = library.import_file(&source, &Plain, &[]);
    assert_eq!(result.status, ImportStatus::Added, "{result:?}");
    let copies = entries(&h.dirs.default_uploads());
    assert!(copies[0].ends_with("_upload.pdf"), "{copies:?}");
}

#[test]
fn import_refuses_links_other_formats_and_removes_a_copy_that_was_not_catalogued() {
    let h = home();
    let library = new_library(&h);
    let real = book_file(&h.root, "real.pdf", "dois");
    let link = h.root.join("link.pdf");
    symlink(&real, &link).unwrap();
    let text = h.root.join("nota.txt");
    fs::write(&text, "x").unwrap();
    for refused in [&link, &text, &h.root.join("ausente.pdf")] {
        let result = library.import_file(refused, &Plain, &[]);
        assert!(matches!(result.status, ImportStatus::Failed(_)), "{result:?}");
    }
    let result = library.import_file(&real, &Broken, &[]);
    assert!(matches!(result.status, ImportStatus::Failed(_)), "{result:?}");
    assert!(entries(&h.dirs.default_uploads()).is_empty());
    assert_eq!(library.snapshot().unwrap().books.len(), 0);
}

#[test]
fn an_interrupted_organization_is_repaired_before_importing_and_its_failure_blocks_the_import() {
    let h = home();
    let library = new_library(&h);
    let conn = Connection::open(h.dirs.default_db()).unwrap();
    conn.execute(
        "INSERT INTO organize_manifest(id, template, root, status) VALUES (1, 't', ?1, 'applying')",
        params![h.root.to_str().unwrap()],
    )
    .unwrap();
    conn.execute_batch(
        "CREATE TRIGGER bloqueia BEFORE UPDATE ON organize_manifest BEGIN SELECT RAISE(ABORT, 'x'); END;",
    )
    .unwrap();
    let status = |conn: &Connection| -> String {
        conn.query_row("SELECT status FROM organize_manifest WHERE id = 1", [], |r| r.get(0))
            .unwrap()
    };
    // Abrir e navegar não reparam nada.
    library.snapshot().unwrap();
    assert_eq!(status(&conn), "applying");
    let source = book_file(&h.root, "a.pdf", "tres");
    let blocked = library.import_file(&source, &Plain, &[]);
    let ImportStatus::Failed(message) = &blocked.status else {
        panic!("{blocked:?}")
    };
    assert!(message.contains("organização"), "{message}");
    assert!(entries(&h.dirs.default_uploads()).is_empty());
    conn.execute_batch("DROP TRIGGER bloqueia").unwrap();
    assert_eq!(library.import_file(&source, &Plain, &[]).status, ImportStatus::Added);
    assert_ne!(status(&conn), "applying");
}

#[test]
fn rating_and_read_status_are_validated_and_saved() {
    let h = home();
    let library = new_library(&h);
    let source = book_file(&h.root, "nota.pdf", "quatro");
    library.import_file(&source, &Plain, &[]);
    let id = library.snapshot().unwrap().books[0].id;
    for bad in [0.0, 0.25, 4.7, 5.5, -1.0, f64::NAN] {
        assert_eq!(library.set_rating(id, Some(bad)), Err(AppError::InvalidRating), "{bad}");
    }
    library.set_rating(id, Some(4.5)).unwrap();
    library.set_read(id, true).unwrap();
    let book = library.snapshot().unwrap().books.remove(0);
    assert_eq!((book.rating, book.read), (Some(4.5), true));
    library.set_rating(id, None).unwrap();
    library.set_read(id, false).unwrap();
    let book = library.snapshot().unwrap().books.remove(0);
    assert_eq!((book.rating, book.read), (None, false));
    assert_eq!(library.set_read(id + 1000, true), Err(AppError::NotFound));
}

#[test]
fn search_treats_the_text_literally_and_finds_isbn() {
    let h = home();
    let library = new_library(&h);
    let source = book_file(&h.root, "Torto Arado.pdf", "cinco");
    library.import_file(&source, &Plain, &[]);
    let id = library.snapshot().unwrap().books[0].id;
    Connection::open(h.dirs.default_db())
        .unwrap()
        .execute(
            "INSERT INTO identifier(edition_id, scheme, value) VALUES (?1, 'ISBN13', '9786580309313')",
            params![id],
        )
        .unwrap();
    assert!(library.search("tort").unwrap().contains(&id));
    assert!(library.search("978-65-80309-31-3").unwrap().contains(&id));
    for hostile in ["\"", "a OR (", "title:*", "NEAR(", "-", "*"] {
        library.search(hostile).unwrap();
    }
    assert!(library.search("inexistente").unwrap().is_empty());
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes
}

#[test]
fn files_and_covers_outside_the_authorized_folders_are_refused() {
    let h = home();
    let library = new_library(&h);
    let source = book_file(&h.root, "dentro.pdf", "seis");
    library.import_file(&source, &Plain, &[]);
    let id = library.snapshot().unwrap().books[0].id;
    let file_id = library.detail(id).unwrap().files[0].id;
    let inside = library.openable_file(file_id).unwrap();
    assert!(inside.starts_with(h.dirs.default_uploads()));

    let conn = Connection::open(h.dirs.default_db()).unwrap();
    let outside = book_file(&h.root, "fora.pdf", "sete");
    let point = |path: &Path| {
        conn.execute(
            "UPDATE file SET path = ?1 WHERE id = ?2",
            params![path.to_str().unwrap(), file_id],
        )
        .unwrap();
    };
    point(&outside);
    assert_eq!(library.openable_file(file_id), Err(FileRefusal::OutsideFolders));
    // Dentro das pastas, mas não é livro: um catálogo adulterado não abre um script.
    let script = h.dirs.default_uploads().join("rodar.sh");
    fs::write(&script, "#!/bin/sh\n").unwrap();
    point(&script);
    assert_eq!(library.openable_file(file_id), Err(FileRefusal::NotABook));
    let link = h.dirs.default_uploads().join("atalho.pdf");
    symlink(&outside, &link).unwrap();
    point(&link);
    assert_eq!(library.openable_file(file_id), Err(FileRefusal::Unsafe));
    assert_eq!(library.openable_file(file_id + 99), Err(FileRefusal::NotCatalogued));

    let uploads = h.dirs.default_uploads();
    let write = |dir: &Path, name: &str, bytes: &[u8]| {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().to_string()
    };
    assert!(library.cover_bytes(&write(&uploads, "ok.png", &png(300, 450))).is_some());
    assert!(library.cover_bytes(&write(&h.root, "fora.png", &png(300, 450))).is_none());
    assert!(library.cover_bytes(&write(&uploads, "larga.png", &png(5000, 10))).is_none());
    assert!(library.cover_bytes(&write(&uploads, "texto.png", b"<svg/>")).is_none());
    let mut huge = png(10, 10);
    huge.resize(mai_app::MAX_COVER_BYTES as usize + 1, 0);
    assert!(library.cover_bytes(&write(&uploads, "pesada.png", &huge)).is_none());
    let cover_link = uploads.join("capa.png");
    symlink(h.root.join("fora.png"), &cover_link).unwrap();
    assert!(library.cover_bytes(cover_link.to_str().unwrap()).is_none());
}

#[test]
fn jpeg_dimensions_come_from_the_frame_header() {
    let jpeg = [
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x01, 0x02,
        0x00, 0x03, 0x01, 0x01, 0x11, 0x00,
    ];
    assert_eq!(mai_app::image_dimensions(&jpeg), Some((3, 258)));
    assert_eq!(mai_app::image_dimensions(&jpeg[..10]), None);
    assert_eq!(mai_app::image_dimensions(b"GIF89a"), None);
}
