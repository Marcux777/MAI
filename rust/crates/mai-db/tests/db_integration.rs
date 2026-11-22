use std::sync::Arc;
use std::thread;

use mai_core::domain::{BookFilter, BookPatch, BulkUpdate};
use mai_core::ports::{BookRepository, OrganizeStore, PortError, SearchIndex, TaskStore};
use mai_core::social::{parse_goodreads_csv, GoodreadsSyncOptions};
use mai_db::fts::SqliteSearchIndex;
use mai_db::organize::SqliteOrganizeStore;
use mai_db::schema::SCHEMA_SQL;
use mai_db::tasks::SqliteTaskStore;
use mai_db::{DbPool, SqliteBookRepository};
use rusqlite::{params, Connection};
use tempfile::TempDir;

#[test]
fn opens_legacy_db_creates_verified_backup_and_migrates_fts_and_columns() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("legacy.db");

    // Build a legacy DB without contentless_delete=1 and without rating/read_status/attempts/displaced_*
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE work (
               id INTEGER PRIMARY KEY,
               title TEXT NOT NULL,
               sort_title TEXT,
               language TEXT,
               description TEXT,
               created_at TEXT DEFAULT CURRENT_TIMESTAMP,
               updated_at TEXT
             );
             CREATE TABLE edition (
               id INTEGER PRIMARY KEY,
               work_id INTEGER NOT NULL REFERENCES work(id) ON DELETE CASCADE,
               title TEXT,
               subtitle TEXT,
               publisher TEXT,
               pub_year INTEGER,
               pages INTEGER,
               format TEXT,
               language TEXT,
               cover_path TEXT,
               cover_url TEXT,
               created_at TEXT DEFAULT CURRENT_TIMESTAMP,
               updated_at TEXT
             );
             CREATE TABLE author (id INTEGER PRIMARY KEY, name TEXT NOT NULL, sort_name TEXT);
             CREATE TABLE work_author (work_id INTEGER NOT NULL, author_id INTEGER NOT NULL, role TEXT DEFAULT 'author', PRIMARY KEY (work_id, author_id, role));
             CREATE TABLE series (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE);
             CREATE TABLE series_entry (series_id INTEGER NOT NULL, work_id INTEGER NOT NULL, position REAL, PRIMARY KEY (series_id, work_id));
             CREATE TABLE tag (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE);
             CREATE TABLE book_tag (edition_id INTEGER NOT NULL, tag_id INTEGER NOT NULL, PRIMARY KEY (edition_id, tag_id));
             CREATE TABLE task (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, payload_json TEXT, status TEXT NOT NULL DEFAULT 'pending', result_json TEXT, created_at TEXT DEFAULT CURRENT_TIMESTAMP, started_at TEXT, finished_at TEXT);
             CREATE TABLE organize_manifest (id INTEGER PRIMARY KEY, created_at TEXT DEFAULT CURRENT_TIMESTAMP, template TEXT NOT NULL, root TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'preview', watcher_state TEXT, notes TEXT);
             CREATE TABLE organize_op (id INTEGER PRIMARY KEY, manifest_id INTEGER NOT NULL, edition_id INTEGER NOT NULL, src_path TEXT NOT NULL, dst_path TEXT NOT NULL, reason TEXT, status TEXT NOT NULL DEFAULT 'planned', error TEXT, src_sha256 TEXT, dst_sha256 TEXT);
             CREATE VIRTUAL TABLE search USING fts5(title, authors, series, publisher, tags, content='', tokenize='unicode61 remove_diacritics 2');
             CREATE VIEW vw_edition_search AS
             SELECT e.id AS edition_id, COALESCE(e.title, w.title) AS title,
               (SELECT GROUP_CONCAT(a.name, ', ') FROM work_author wa JOIN author a ON a.id = wa.author_id WHERE wa.work_id = w.id) AS authors,
               (SELECT GROUP_CONCAT(s.name, ', ') FROM series_entry se JOIN series s ON s.id = se.series_id WHERE se.work_id = w.id) AS series,
               e.publisher,
               (SELECT GROUP_CONCAT(t.name, ', ') FROM book_tag bt JOIN tag t ON t.id = bt.tag_id WHERE bt.edition_id = e.id) AS tags
             FROM edition e JOIN work w ON w.id = e.work_id;
             INSERT INTO work(id, title, sort_title) VALUES (1, 'Legacy Alpha', 'legacy alpha');
             INSERT INTO edition(id, work_id, title, created_at) VALUES (1, 1, 'Legacy Alpha', '2024-01-01 12:00:00');",
        )
        .unwrap();
    }

    let pool = DbPool::open(&db_path, 2).unwrap();
    let backup = pool.last_backup_path().expect("backup should be created");
    assert!(backup.exists());

    // Verify backup integrity
    let bconn = Connection::open(backup).unwrap();
    let ok: String = bconn
        .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ok, "ok");

    // Verify FTS was rebuilt and old term is searchable
    let search = SqliteSearchIndex::new(&pool);
    assert_eq!(search.search_edition_ids("alpha", 10).unwrap(), vec![1]);

    // Verify additive columns & legacy timestamp compatibility
    let repo = SqliteBookRepository::new(&pool);
    let detail = repo.get_detail(1).unwrap().unwrap();
    assert_eq!(detail.read_status, "unread");
    assert_eq!(detail.rating, None);

    let (_total, rows) = repo.list_books(&BookFilter::default()).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].added_at.as_deref().unwrap().starts_with("2024-01-01T12:00:00"));

    // Verify idempotency on second open (no extra backup)
    drop(pool);
    let pool2 = DbPool::open(&db_path, 2).unwrap();
    assert!(pool2.last_backup_path().is_none());
}

#[test]
fn fts_rename_title_author_tag_removes_old_terms() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("fts.db");
    let pool = DbPool::open(&db_path, 2).unwrap();

    pool.write_immediate(|conn| {
        conn.execute(
            "INSERT INTO work(id, title, sort_title) VALUES (1, 'OldTitle', 'oldtitle')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO edition(id, work_id, title, read_status) VALUES (1, 1, 'OldTitle', 'unread')",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();

    let repo = SqliteBookRepository::new(&pool);
    let search = SqliteSearchIndex::new(&pool);

    // Set initial author and tag
    repo.update_edition(
        1,
        &BookPatch {
            authors: Some(vec!["OldAuthor".to_string()]),
            tags: Some(vec!["OldTag".to_string()]),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(search.search_edition_ids("oldtitle", 10).unwrap(), vec![1]);
    assert_eq!(search.search_edition_ids("oldauthor", 10).unwrap(), vec![1]);
    assert_eq!(search.search_edition_ids("oldtag", 10).unwrap(), vec![1]);

    // Rename title, author, and tag
    repo.update_edition(
        1,
        &BookPatch {
            title: Some("NewTitle".to_string()),
            authors: Some(vec!["NewAuthor".to_string()]),
            tags: Some(vec!["NewTag".to_string()]),
            ..Default::default()
        },
    )
    .unwrap();

    assert!(search.search_edition_ids("oldtitle", 10).unwrap().is_empty());
    assert!(search.search_edition_ids("oldauthor", 10).unwrap().is_empty());
    assert!(search.search_edition_ids("oldtag", 10).unwrap().is_empty());

    assert_eq!(search.search_edition_ids("newtitle", 10).unwrap(), vec![1]);
    assert_eq!(search.search_edition_ids("newauthor", 10).unwrap(), vec![1]);
    assert_eq!(search.search_edition_ids("newtag", 10).unwrap(), vec![1]);
}

#[test]
fn concurrent_readers_and_writer_succeed_without_busy_errors() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("concurrent.db");
    let pool = Arc::new(DbPool::open(&db_path, 4).unwrap());

    let writer_pool = Arc::clone(&pool);
    let writer = thread::spawn(move || {
        for i in 1..=25 {
            writer_pool
                .write_immediate(|conn| {
                    conn.execute(
                        "INSERT INTO work(title, sort_title) VALUES (?1, ?2)",
                        params![format!("Book {i}"), format!("book {i}")],
                    )
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                    let wid = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO edition(work_id, title, read_status) VALUES (?1, ?2, 'unread')",
                        params![wid, format!("Book {i}")],
                    )
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                    Ok(())
                })
                .unwrap();
        }
    });

    let mut readers = Vec::new();
    for _ in 0..4 {
        let rp = Arc::clone(&pool);
        readers.push(thread::spawn(move || {
            let repo = SqliteBookRepository::new(&rp);
            for _ in 0..30 {
                let _ = repo.list_books(&BookFilter::default()).unwrap();
                let _ = repo.get_library_stats(30.0).unwrap();
            }
        }));
    }

    writer.join().unwrap();
    for r in readers {
        r.join().unwrap();
    }

    let repo = SqliteBookRepository::new(&pool);
    let stats = repo.get_library_stats(30.0).unwrap();
    assert_eq!(stats.edition_count, 25);
}

#[test]
fn collections_enforce_root_uniqueness_and_missing_parent_404() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("collections.db");
    let pool = DbPool::open(&db_path, 2).unwrap();
    let repo = SqliteBookRepository::new(&pool);

    let root = repo.create_collection("Sci-Fi", None).unwrap();
    assert_eq!(root.name, "Sci-Fi");
    assert_eq!(root.parent_id, None);

    // Duplicate root collection must return Conflict (409)
    let dup = repo.create_collection("Sci-Fi", None);
    assert!(matches!(dup, Err(PortError::Conflict(_))));

    // Missing parent_id must return NotFound (404)
    let missing_parent = repo.create_collection("Sub", Some(9999));
    assert!(matches!(missing_parent, Err(PortError::NotFound(_))));

    // Empty name must return InvalidInput (400)
    let empty_name = repo.create_collection("   ", None);
    assert!(matches!(empty_name, Err(PortError::InvalidInput(_))));
}

#[test]
fn goodreads_sync_respects_dry_run_and_persists_when_disabled() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("goodreads.db");
    let pool = DbPool::open(&db_path, 2).unwrap();
    let repo = SqliteBookRepository::new(&pool);

    let csv = b"Book Id,Title,Author,ISBN,My Rating,Bookshelves,Exclusive Shelf\n\
                999,Neuromancer,William Gibson,0441569595,5,\"sci-fi, cyberpunk\",to-read\n";
    let rows = parse_goodreads_csv(csv).unwrap();

    // dry_run=true must NOT write to SQLite
    let dry_res = repo
        .sync_goodreads(
            &rows,
            &GoodreadsSyncOptions {
                dry_run: true,
                include_bookshelves: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(dry_res.total, 1);
    assert_eq!(dry_res.created, 1);
    assert!(dry_res.dry_run);
    assert_eq!(repo.get_library_stats(0.0).unwrap().edition_count, 0);

    // dry_run=false persists edition, tags, identifiers, and FTS
    let live_res = repo
        .sync_goodreads(
            &rows,
            &GoodreadsSyncOptions {
                dry_run: false,
                include_bookshelves: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(live_res.created, 1);
    assert_eq!(repo.get_library_stats(0.0).unwrap().edition_count, 1);

    let search = SqliteSearchIndex::new(&pool);
    assert_eq!(
        search.search_edition_ids("neuromancer", 10).unwrap().len(),
        1
    );
}

#[test]
fn review_queue_validation_tasks_and_organize_store_work() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("misc.db");
    let pool = DbPool::open(&db_path, 2).unwrap();
    let repo = SqliteBookRepository::new(&pool);

    // Seed work + edition + identify_result at 0.845 (in [0.65, 0.85))
    pool.write_immediate(|conn| {
        conn.execute(
            "INSERT INTO work(id, title, sort_title) VALUES (1, 'Dune', 'dune')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO edition(id, work_id, title, pages, format) VALUES (1, 1, 'Dune', 412, 'epub')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO identify_result(edition_id, auto_accepted, top_score, candidates_json)
             VALUES (1, 0, 0.845, '[]')",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();

    // Validation rejects invalid rating/read_status
    assert!(matches!(
        repo.update_edition(
            1,
            &BookPatch {
                rating: Some(Some(6.0)),
                ..Default::default()
            }
        ),
        Err(PortError::InvalidInput(_))
    ));
    assert!(matches!(
        repo.update_editions_bulk(&BulkUpdate {
            edition_ids: vec![1],
            tags: None,
            merge_tags: true,
            read_status: Some("invalid".to_string()),
            rating: None,
            rating_set: false,
        }),
        Err(PortError::InvalidInput(_))
    ));

    // Review queue [0.65, 0.85) includes 0.845
    let (total, pending) = repo.list_pending_reviews(0.65, 0.85, false, 50, 0).unwrap();
    assert_eq!(total, 1);
    assert_eq!(pending[0].edition_id, 1);

    // TaskStore enqueue -> claim -> boot_recover
    let tasks = SqliteTaskStore::new(&pool);
    let t = tasks.enqueue("import_scan", Some("{}")).unwrap();
    let claimed = tasks.claim_next().unwrap().unwrap();
    assert_eq!(claimed.id, t.id);
    assert_eq!(claimed.status, "running");
    assert!(tasks.claim_next().unwrap().is_none());

    let recovered = tasks.boot_recover(3).unwrap();
    assert_eq!(recovered, 1);
    let after = tasks.get_task(t.id).unwrap().unwrap();
    assert_eq!(after.status, "pending");
    assert_eq!(after.attempts, 1);

    // OrganizeStore creates manifest with schema.sql embedded
    let org = SqliteOrganizeStore::new(&pool);
    let m = org.create_manifest("{author_last}/{title}.{ext}", "/tmp", Some("stopped")).unwrap();
    let (loaded, ops) = org.get_manifest(m.id).unwrap().unwrap();
    assert_eq!(loaded.id, m.id);
    assert!(ops.is_empty());
    assert!(SCHEMA_SQL.contains("contentless_delete=1"));
}

#[test]
fn backup_integrity_failure_aborts_and_leaves_legacy_db_untouched() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("legacy_abort.db");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE work (id INTEGER PRIMARY KEY, title TEXT NOT NULL, sort_title TEXT);
             CREATE TABLE edition (id INTEGER PRIMARY KEY, work_id INTEGER NOT NULL, title TEXT);
             CREATE VIRTUAL TABLE search USING fts5(title, authors, series, publisher, tags, content='', tokenize='unicode61 remove_diacritics 2');
             INSERT INTO work(id, title, sort_title) VALUES (1, 'Untouched', 'untouched');
             INSERT INTO edition(id, work_id, title) VALUES (1, 1, 'Untouched');",
        )
        .unwrap();
    }
    let before_bytes = std::fs::read(&db_path).unwrap();

    let err = mai_db::schema::open_and_init_with_checker(&db_path, |_| {
        Err(PortError::Storage("simulated integrity_check failure".to_string()))
    })
    .unwrap_err();
    assert!(err.to_string().contains("simulated integrity_check failure"));

    // Original DB bytes remain identical and no .bak.* file is left behind
    let after_bytes = std::fs::read(&db_path).unwrap();
    assert_eq!(before_bytes, after_bytes);
    let backups: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".bak."))
        .collect();
    assert!(backups.is_empty());
}

#[test]
fn review_pending_bounds_exclude_0_85_unless_inclusive() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("review_bounds.db");
    let pool = DbPool::open(&db_path, 2).unwrap();
    let repo = SqliteBookRepository::new(&pool);

    pool.write_immediate(|conn| {
        conn.execute("INSERT INTO work(id, title, sort_title) VALUES (1, 'B1', 'b1'), (2, 'B2', 'b2')", [])
            .unwrap();
        conn.execute("INSERT INTO edition(id, work_id, title) VALUES (1, 1, 'B1'), (2, 2, 'B2')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO identify_result(edition_id, auto_accepted, top_score, candidates_json)
             VALUES (1, 0, 0.845, '[]'), (2, 0, 0.85, '[]')",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();

    let (total_excl, items_excl) = repo.list_pending_reviews(0.65, 0.85, false, 50, 0).unwrap();
    assert_eq!(total_excl, 1);
    assert_eq!(items_excl[0].edition_id, 1);

    let (total_incl, items_incl) = repo.list_pending_reviews(0.65, 0.85, true, 50, 0).unwrap();
    assert_eq!(total_incl, 2);
    assert_eq!(items_incl.len(), 2);
}

#[test]
fn list_books_fts_with_multiple_authors_and_tags_does_not_duplicate() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("fts_dedup.db");
    let pool = DbPool::open(&db_path, 2).unwrap();
    let repo = SqliteBookRepository::new(&pool);

    pool.write_immediate(|conn| {
        conn.execute("INSERT INTO work(id, title, sort_title) VALUES (1, 'Dragon Realm', 'dragon realm')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO edition(id, work_id, title, format, read_status) VALUES (1, 1, 'Dragon Realm', '', 'unread')",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();

    repo.update_edition(
        1,
        &BookPatch {
            authors: Some(vec!["Alice Writer".to_string(), "Bob Coauthor".to_string()]),
            tags: Some(vec!["fantasy".to_string(), "magic".to_string()]),
            ..Default::default()
        },
    )
    .unwrap();

    let (total, rows) = repo
        .list_books(&BookFilter {
            query: Some("dragon".to_string()),
            author: Some("Alice".to_string()),
            tag: Some("fantasy".to_string()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(total, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].edition_id, 1);

    let stats = repo.get_library_stats(0.0).unwrap();
    assert_eq!(stats.format_counts[0].label, "Sem formato");
}

#[test]
fn goodreads_sync_covers_all_10_options_and_match_precedence() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("goodreads_full.db");
    let pool = DbPool::open(&db_path, 2).unwrap();
    let repo = SqliteBookRepository::new(&pool);

    // Seed two books: one with GOODREADS id=101 already marked read/rating=4, one matched only by title+author
    pool.write_immediate(|conn| {
        conn.execute(
            "INSERT INTO work(id, title, sort_title) VALUES (1, 'Book One', 'book one'), (2, 'Dune Messiah', 'dune messiah')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO edition(id, work_id, title, read_status, rating) VALUES (1, 1, 'Book One', 'read', 4.0), (2, 2, 'Dune Messiah', 'unread', NULL)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO author(id, name) VALUES (1, 'Frank Herbert')", []).unwrap();
        conn.execute("INSERT INTO work_author(work_id, author_id, role) VALUES (2, 1, 'author')", []).unwrap();
        conn.execute("INSERT INTO identifier(edition_id, scheme, value) VALUES (1, 'GOODREADS', '101')", []).unwrap();
        Ok(())
    })
    .unwrap();

    let csv = b"Book Id,Title,Author,ISBN,My Rating,Bookshelves,Exclusive Shelf\n\
                101,Ignored Title,Someone Else,,2,\"shelf-a\",to-read\n\
                202,Dune Messiah,Frank Herbert,,5,\"sci-fi\",read\n\
                303,Missing Book,New Author,0441569595,3,\"tag1\",read\n";
    let rows = parse_goodreads_csv(csv).unwrap();

    // First pass: create_missing=false, force_read_status=false, overwrite_rating=false, apply_tags=false, apply_identifiers=false
    let res1 = repo
        .sync_goodreads(
            &rows,
            &GoodreadsSyncOptions {
                create_missing: false,
                apply_read_status: true,
                force_read_status: false,
                apply_rating: true,
                overwrite_rating: false,
                apply_tags: false,
                include_bookshelves: false,
                tag_prefix: None,
                apply_identifiers: false,
                dry_run: false,
            },
        )
        .unwrap();
    assert_eq!(res1.matched_goodreads_id, 1);
    assert_eq!(res1.matched_title, 1);
    assert_eq!(res1.skipped_missing, 1);
    assert_eq!(res1.created, 0);
    // Book 1 stayed read & rating=4 because force_read_status=false & overwrite_rating=false
    let d1 = repo.get_detail(1).unwrap().unwrap();
    assert_eq!(d1.read_status, "read");
    assert_eq!(d1.rating, Some(4.0));
    // Book 2 updated to read & rating=5, no identifiers added because apply_identifiers=false
    let d2 = repo.get_detail(2).unwrap().unwrap();
    assert_eq!(d2.read_status, "read");
    assert_eq!(d2.rating, Some(5.0));
    assert!(d2.identifiers.is_empty());

    // Second pass: force_read_status=true, overwrite_rating=true, apply_tags=true, include_bookshelves=true, tag_prefix="gr:", apply_identifiers=true, create_missing=true
    let res2 = repo
        .sync_goodreads(
            &rows,
            &GoodreadsSyncOptions {
                create_missing: true,
                apply_read_status: true,
                force_read_status: true,
                apply_rating: true,
                overwrite_rating: true,
                apply_tags: true,
                include_bookshelves: true,
                tag_prefix: Some("gr:".to_string()),
                apply_identifiers: true,
                dry_run: false,
            },
        )
        .unwrap();
    assert_eq!(res2.created, 1);
    let d1_after = repo.get_detail(1).unwrap().unwrap();
    assert_eq!(d1_after.read_status, "unread");
    assert_eq!(d1_after.rating, Some(2.0));
    assert!(d1_after.tags.iter().any(|t| t == "gr:shelf-a"));
    let d2_after = repo.get_detail(2).unwrap().unwrap();
    assert!(d2_after.identifiers.iter().any(|i| i.scheme == "GOODREADS" && i.value == "202"));
}

#[test]
fn fts_work_mutation_reindexes_all_sibling_editions() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("siblings.db");
    let pool = DbPool::open(&db_path, 2).unwrap();
    let repo = SqliteBookRepository::new(&pool);
    let search = SqliteSearchIndex::new(&pool);

    pool.write_immediate(|conn| {
        conn.execute(
            "INSERT INTO work(id, title, sort_title) VALUES (1, 'Shared Work', 'shared work')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO edition(id, work_id, title, format, read_status) VALUES
             (1, 1, 'Edition One', 'epub', 'unread'),
             (2, 1, 'Edition Two', 'pdf', 'unread')",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();

    // Set initial author via edition 1 -> both editions searchable by InitialAuthor
    repo.update_edition(
        1,
        &BookPatch {
            authors: Some(vec!["InitialAuthor".to_string()]),
            series: Some(Some("OldSaga".to_string())),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(search.search_edition_ids("initialauthor", 10).unwrap(), vec![1, 2]);
    assert_eq!(search.search_edition_ids("oldsaga", 10).unwrap(), vec![1, 2]);

    // Change author & series via edition 1 -> old terms must vanish from BOTH editions
    repo.update_edition(
        1,
        &BookPatch {
            authors: Some(vec!["UpdatedAuthor".to_string()]),
            series: Some(Some("NewSaga".to_string())),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(search.search_edition_ids("initialauthor", 10).unwrap().is_empty());
    assert!(search.search_edition_ids("oldsaga", 10).unwrap().is_empty());
    assert_eq!(search.search_edition_ids("updatedauthor", 10).unwrap(), vec![1, 2]);
    assert_eq!(search.search_edition_ids("newsaga", 10).unwrap(), vec![1, 2]);
}

#[test]
fn write_immediate_rolls_back_on_commit_failure_and_panic() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("commit_rollback.db");
    let pool = DbPool::open(&db_path, 2).unwrap();

    // Inject a genuine SQLite COMMIT failure via deferred foreign key violation
    let err = pool
        .write_immediate(|conn| {
            conn.execute_batch("PRAGMA defer_foreign_keys = ON;")
                .map_err(|e| PortError::Storage(e.to_string()))?;
            conn.execute(
                "INSERT INTO edition(work_id, title, read_status) VALUES (999999, 'Broken', 'unread')",
                [],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
        .unwrap_err();
    assert!(err.to_string().contains("COMMIT failed"));

    // Inject a panic inside closure; Drop guard must ROLLBACK so subsequent writes work
    let panic_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = pool.write_immediate(|conn| -> Result<(), PortError> {
            conn.execute(
                "INSERT INTO work(title, sort_title) VALUES ('Panicked', 'panicked')",
                [],
            )
            .unwrap();
            panic!("simulated panic before commit");
        });
    }));
    assert!(panic_res.is_err());

    // Subsequent write_immediate must NOT fail with "cannot start a transaction within a transaction"
    let inserted_id = pool
        .write_immediate(|conn| {
            conn.execute(
                "INSERT INTO work(title, sort_title) VALUES ('Recovered', 'recovered')",
                [],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(conn.last_insert_rowid())
        })
        .unwrap();
    assert!(inserted_id > 0);
}
