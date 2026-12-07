//! Fila de revisão manual e mesclagem de edições (SPEC P3). A lógica de banco fica em `mai-db`
//! (`resolve_review_tx`, `merge_editions_tx`); aqui ficam a leitura da fila, a oferta de mesclagem por ISBN
//! repetido, a cópia de segurança antes de mesclar e a trava da importação.

use std::fs;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use mai_core::duplicates::{suggest_duplicates, BookKey};
use mai_core::matching::REVIEW_MIN_SCORE;
use mai_core::ports::PortError;
use mai_db::books::{MERGE_BUSY_ORGANIZER, MERGE_SAME_EDITION};
use mai_runtime::catalog;
use mai_runtime::fs_anchored::{
    fsync_dir_fd, fstatat_regular_nofollow, list_dir_fd, open_dir_nofollow_chain, unlinkat_verified,
    verify_trusted_dir,
};

use crate::catalog_entry::{checked_draft, legacy_isbn10, optional_text};
use crate::config::create_private_dir;
use crate::{AppDirs, AppError, BookDraft, Library};

/// Quantos livros a tela pede de cada vez.
pub const QUEUE_PAGE: usize = 50;
const MERGE_SEARCH_LIMIT: usize = 20;

/// Um candidato guardado em `identify_result`. Já está no banco: ver a fila não usa rede.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewCandidate {
    pub provider: String,
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<i32>,
    pub isbn: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewEntry {
    pub edition_id: i64,
    pub title: String,
    /// Só o nome do arquivo, sem a pasta.
    pub file: Option<String>,
    /// Pontuação em milésimos (700 = 0,70).
    pub score_thousandths: i64,
    pub candidates: Vec<ReviewCandidate>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewQueue {
    pub total: i64,
    pub items: Vec<ReviewEntry>,
}

pub enum ReviewAction {
    Candidate(usize),
    Reject,
    /// Correção à mão, com os campos do cadastro.
    Manual(BookDraft),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewOutcome {
    Resolved,
    /// O ISBN digitado já é de outro livro: nada foi gravado, a tela oferece "Mesclar com esse livro".
    DuplicateIsbn { other_edition_id: i64 },
}

/// Por que uma mesclagem não aconteceu. Nunca altera nada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeRefusal {
    SameEdition,
    /// Uma das edições não existe mais.
    Missing,
    /// Uma organização de arquivos está rodando ou ficou pela metade para uma delas.
    OrganizerBusy,
    /// A cópia de segurança antes da mesclagem falhou.
    BackupFailed,
}

impl MergeRefusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::SameEdition => "Escolha dois livros diferentes. Nada foi alterado.",
            Self::Missing => "Um dos livros não existe mais. Nada foi alterado.",
            Self::OrganizerBusy => {
                "Uma organização de arquivos está em andamento para um destes livros. Espere ela terminar. Nada foi alterado."
            }
            Self::BackupFailed => {
                "Não foi possível guardar a cópia de segurança antes de mesclar. A mesclagem não foi feita."
            }
        }
    }
}

/// Outro livro que pode ser mesclado: sugerido por título e autor, ou achado pela busca.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeTarget {
    pub edition_id: i64,
    pub title: String,
    pub author: String,
    pub year: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeReport {
    pub kept: i64,
    pub files: usize,
    pub readings: usize,
    pub identifiers: usize,
    /// A cópia de segurança feita antes da mudança. A tela diz onde ela está e que pode ser apagada.
    pub backup: PathBuf,
}

/// Pasta da cópia de segurança automática: `<pasta de dados>/copias/antes-de-mesclar/`.
pub fn merge_backup_dir(dirs: &AppDirs) -> PathBuf {
    dirs.data.join("copias").join("antes-de-mesclar")
}

fn candidate_of(entry: &serde_json::Value) -> ReviewCandidate {
    let flat = mai_core::domain::normalize_candidate_entry(entry);
    let text = |key: &str| flat.get(key).and_then(|v| v.as_str()).map(str::to_owned);
    let isbn = flat.get("ids").and_then(|v| v.as_object()).and_then(|ids| {
        ids.iter()
            .find(|(scheme, _)| scheme.to_ascii_uppercase().starts_with("ISBN"))
            .and_then(|(_, value)| value.as_str().map(str::to_owned))
    });
    ReviewCandidate {
        provider: text("provider").unwrap_or_default(),
        title: text("title").unwrap_or_default(),
        authors: flat
            .get("authors")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
            .unwrap_or_default(),
        year: flat.get("year").and_then(|v| v.as_i64()).map(|n| n as i32),
        isbn,
    }
}

fn merge_error(error: PortError) -> AppError {
    match &error {
        PortError::NotFound(_) => AppError::Merge(MergeRefusal::Missing),
        PortError::InvalidInput(message) if message == MERGE_SAME_EDITION => AppError::Merge(MergeRefusal::SameEdition),
        PortError::Conflict(message) if message == MERGE_BUSY_ORGANIZER => AppError::Merge(MergeRefusal::OrganizerBusy),
        _ => AppError::from(error),
    }
}

/// Nome de uma cópia automática: `<nome do banco>-<data>-<16 hex>.db`, como `catalog::backup` os cria.
fn is_backup_name(name: &str, stem: &str) -> bool {
    let Some(rest) = name.strip_prefix(stem).and_then(|r| r.strip_prefix('-')).and_then(|r| r.strip_suffix(".db")) else {
        return false;
    };
    rest.rsplit_once('-').is_some_and(|(_, tail)| tail.len() == 16 && tail.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

impl Library {
    /// Os livros pendentes de revisão: toda nota a partir de `REVIEW_MIN_SCORE` que não foi gravada sozinha (nota alta
    /// sem título e autor batendo, ou sem folga sobre outra obra, também vem para cá).
    pub fn review_queue(&self, limit: usize, offset: usize) -> Result<ReviewQueue, AppError> {
        let (total, rows) = self.pool().read(|conn| {
            mai_db::books::list_pending_reviews_conn(conn, REVIEW_MIN_SCORE, 1.0, true, limit, offset)
        })?;
        let items = rows
            .into_iter()
            .map(|row| ReviewEntry {
                edition_id: row.edition_id,
                title: row.edition_title.filter(|t| !t.is_empty()).unwrap_or(row.work_title),
                file: row
                    .file_path
                    .and_then(|path| Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned())),
                score_thousandths: row.top_score_thousandths,
                candidates: serde_json::from_str::<Vec<serde_json::Value>>(&row.candidates_json)
                    .unwrap_or_default()
                    .iter()
                    .map(candidate_of)
                    .collect(),
            })
            .collect();
        Ok(ReviewQueue { total, items })
    }

    /// Quantos livros esperam revisão (o número que Dados mostra).
    pub fn review_pending(&self) -> Result<i64, AppError> {
        Ok(self.review_queue(1, 0)?.total)
    }

    /// Resolve um item: candidato, recusa ou correção à mão. A correção com ISBN de outro livro não grava nada.
    pub fn resolve_review(&self, edition_id: i64, action: ReviewAction) -> Result<ReviewOutcome, AppError> {
        use mai_db::books::{resolve_review_tx, ReviewChoice};
        let manual = match &action {
            ReviewAction::Manual(draft) => Some((checked_draft(draft)?.1, draft)),
            _ => None,
        };
        let outcome = self.pool().write_immediate(|conn| {
            let choice = match (&action, &manual) {
                (ReviewAction::Candidate(index), _) => ReviewChoice::Candidate(*index),
                (ReviewAction::Reject, _) => ReviewChoice::Reject,
                (ReviewAction::Manual(_), Some((isbn, draft))) => {
                    let mut identifiers = None;
                    if let Some(code) = isbn {
                        // O ISBN também vale na forma antiga de 10 dígitos que algum livro pode ter.
                        let legacy = legacy_isbn10(code);
                        for form in std::iter::once(code.as_str()).chain(legacy.as_deref()) {
                            if let Some(other) = mai_db::shelf::edition_ids_by_isbn_conn(conn, form)?
                                .into_iter()
                                .find(|id| *id != edition_id)
                            {
                                return Ok(ReviewOutcome::DuplicateIsbn { other_edition_id: other });
                            }
                        }
                        // Só o ISBN muda; os outros identificadores do livro continuam.
                        let mut kept: Vec<(String, String)> = mai_db::books::get_detail_conn(conn, edition_id)?
                            .map(|d| d.identifiers.into_iter().map(|i| (i.scheme, i.value)).collect())
                            .unwrap_or_default();
                        kept.retain(|(scheme, _)| !scheme.to_ascii_uppercase().starts_with("ISBN"));
                        kept.push(("ISBN13".into(), code.clone()));
                        identifiers = Some(kept);
                    }
                    let patch = mai_core::domain::BookPatch {
                        title: Some(draft.title.trim().to_owned()),
                        publisher: Some(optional_text(&draft.publisher).unwrap_or_default()),
                        language: Some(optional_text(&draft.language).unwrap_or_default()),
                        pub_year: draft.year,
                        pages: draft.pages,
                        authors: Some(draft.authors.clone()),
                        identifiers,
                        ..Default::default()
                    };
                    resolve_review_tx(conn, edition_id, ReviewChoice::Manual(&patch))?;
                    return Ok(ReviewOutcome::Resolved);
                }
                _ => return Err(PortError::InvalidInput("ação inválida".into())),
            };
            resolve_review_tx(conn, edition_id, choice)?;
            Ok(ReviewOutcome::Resolved)
        })?;
        Ok(outcome)
    }

    fn merge_targets(&self, edition_id: i64, only: Option<&std::collections::BTreeSet<i64>>) -> Result<Vec<MergeTarget>, AppError> {
        let keys = self.pool().read(mai_db::books::book_keys_conn)?;
        let Some((target, _)) = keys.iter().find(|(key, _)| key.id == edition_id).cloned() else {
            return Err(AppError::Merge(MergeRefusal::Missing));
        };
        let wanted: Vec<i64> = match only {
            Some(ids) => ids.iter().copied().filter(|id| *id != edition_id).collect(),
            None => {
                let others: Vec<BookKey> = keys.iter().map(|(key, _)| key.clone()).collect();
                suggest_duplicates(&target, &others)
            }
        };
        Ok(keys
            .into_iter()
            .filter(|(key, _)| wanted.contains(&key.id))
            .take(MERGE_SEARCH_LIMIT)
            .map(|(key, year)| MergeTarget {
                edition_id: key.id,
                title: key.title,
                author: key.authors.into_iter().next().unwrap_or_default(),
                year,
            })
            .collect())
    }

    /// Livros que parecem o mesmo: título e primeiro autor iguais depois de normalizar.
    pub fn merge_suggestions(&self, edition_id: i64) -> Result<Vec<MergeTarget>, AppError> {
        self.merge_targets(edition_id, None)
    }

    /// Busca manual de um livro para mesclar (título, autor, série, editora, marcador ou ISBN).
    pub fn merge_search(&self, edition_id: i64, term: &str) -> Result<Vec<MergeTarget>, AppError> {
        let found = self.search(term)?;
        self.merge_targets(edition_id, Some(&found))
    }

    /// Cópia de segurança verificada em `copias/antes-de-mesclar/`. Só a última fica: a anterior sai depois que
    /// a nova foi gravada e conferida, pelo nome exato, sem seguir link.
    fn backup_before_merge(&self, dirs: &AppDirs) -> Result<PathBuf, AppError> {
        let failed = || AppError::Merge(MergeRefusal::BackupFailed);
        let dir = merge_backup_dir(dirs);
        create_private_dir(&dir).map_err(|_| failed())?;
        let stem = self
            .config
            .db_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("mai")
            .to_owned();
        let folder = open_dir_nofollow_chain(&dir).map_err(|_| failed())?;
        verify_trusted_dir(folder.as_raw_fd()).map_err(|_| failed())?;
        let previous: Vec<String> = list_dir_fd(folder.as_raw_fd())
            .map_err(|_| failed())?
            .into_iter()
            .filter(|(name, _, regular)| *regular && is_backup_name(name, &stem))
            .map(|entry| entry.0)
            .collect();
        let backup = catalog::backup(self.pool(), &dir).map_err(|_| failed())?;
        // `catalog::backup` já conferiu a cópia (`integrity_check`); aqui só confirmo que o arquivo está lá.
        if !fs::metadata(&backup).is_ok_and(|m| m.is_file() && m.len() > 0) {
            return Err(failed());
        }
        let new_name = backup.file_name().and_then(|n| n.to_str()).map(str::to_owned).unwrap_or_default();
        for name in previous.iter().filter(|name| **name != new_name) {
            if let Ok(id) = fstatat_regular_nofollow(folder.as_raw_fd(), name) {
                let _ = unlinkat_verified(folder.as_raw_fd(), name, id.dev, id.ino);
            }
        }
        let _ = fsync_dir_fd(folder.as_raw_fd());
        Ok(backup)
    }

    /// Mescla a edição `drop_id` na `keep_id`. Sob a trava das operações (a mesma da importação e do organizador):
    /// confere, guarda a cópia de segurança e só então muda o banco, numa transação. Se a cópia falhar, nada muda.
    /// Bloqueia: chamar fora da thread da interface.
    pub fn merge_editions(&self, dirs: &AppDirs, keep_id: i64, drop_id: i64) -> Result<MergeReport, AppError> {
        let _guard = self.op_lock.acquire_blocking();
        // Recusas antes de qualquer cópia: nada é criado em disco.
        self.pool().read(|conn| mai_db::books::check_mergeable_conn(conn, keep_id, drop_id)).map_err(merge_error)?;
        let backup = self.backup_before_merge(dirs)?;
        let summary = self
            .pool()
            .write_immediate(|conn| mai_db::books::merge_editions_tx(conn, keep_id, drop_id))
            .map_err(merge_error)?;
        Ok(MergeReport {
            kept: keep_id,
            files: summary.files,
            readings: summary.readings,
            identifiers: summary.identifiers,
            backup,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::covers::tests::png;
    use crate::{check_cover_bytes, OrganizeOutcome};
    use mai_core::ports::PortError;
    use rusqlite::params;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    struct Fixture {
        _tmp: tempfile::TempDir,
        dirs: AppDirs,
        destination: PathBuf,
        library: Library,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let destination = home.join("organizados");
        fs::DirBuilder::new().mode(0o700).create(&destination).unwrap();
        let dirs = AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let mut config = library.config().clone();
        config.library_dirs.push(destination.clone());
        drop(library);
        let library = Library::open(&dirs, config).unwrap();
        Fixture { _tmp: tmp, dirs, destination, library }
    }

    fn book(library: &Library, title: &str, author: &str, isbn: &str) -> i64 {
        library
            .register_book(BookDraft { title: title.into(), authors: vec![author.into()], isbn: isbn.into(), ..Default::default() })
            .unwrap()
    }

    fn sql(library: &Library, statements: &str) {
        library
            .pool()
            .write_immediate(|conn| conn.execute_batch(statements).map_err(|e| PortError::Storage(e.to_string())))
            .unwrap();
    }

    fn count(library: &Library, query: &str) -> i64 {
        library
            .pool()
            .read(|conn| conn.query_row(query, [], |r| r.get(0)).map_err(|e| PortError::Storage(e.to_string())))
            .unwrap()
    }

    const REVIEW_JSON: &str = r#"[{"stage":"search","provider":"openlibrary","score":0.72,"title":"Livro Certo","authors":["Ana Souza"],"ids":{"ISBN13":"9780201633610"},"year":2001}]"#;

    fn queue_item(library: &Library, edition_id: i64, score: f64) {
        library
            .pool()
            .write_immediate(|conn| {
                conn.execute(
                    "INSERT INTO identify_result(edition_id, auto_accepted, top_score, candidates_json) VALUES (?1, 0, ?2, ?3)",
                    params![edition_id, score, REVIEW_JSON],
                )
                .map(|_| ())
                .map_err(|e| PortError::Storage(e.to_string()))
            })
            .unwrap();
    }

    /// T7: a fila só tem os livros não gravados com nota a partir de 0,65; resolver por candidato, recusar e corrigir à mão tiram o item
    /// dela; ISBN que já é de outro livro vira oferta de mesclagem e não grava nada.
    #[test]
    fn review_queue_resolves_by_candidate_rejects_corrects_by_hand_and_offers_a_merge_for_a_taken_isbn() {
        let fx = fixture();
        let lib = &fx.library;
        let (by_candidate, rejected, manual) =
            (book(lib, "Livro Errado", "Fulano", ""), book(lib, "Outro", "Fulano", ""), book(lib, "Terceiro", "Fulano", ""));
        let owner = book(lib, "Dono do ISBN", "Beltrano", "9780131103627");
        let (too_low, sure) = (book(lib, "Baixo", "X", ""), book(lib, "Certo", "X", ""));
        for (id, score) in [(by_candidate, 0.7), (rejected, 0.66), (manual, 0.8), (too_low, 0.5), (sure, 0.9)] {
            queue_item(lib, id, score);
        }
        // O gravado sozinho não entra na fila.
        lib.pool()
            .write_immediate(|conn| {
                conn.execute("UPDATE identify_result SET auto_accepted = 1 WHERE edition_id = ?1", params![sure])
                    .map(|_| ())
                    .map_err(|e| PortError::Storage(e.to_string()))
            })
            .unwrap();
        let queue = lib.review_queue(QUEUE_PAGE, 0).unwrap();
        assert_eq!(queue.total, 3);
        let ids: Vec<i64> = queue.items.iter().map(|i| i.edition_id).collect();
        assert_eq!(ids, vec![by_candidate, rejected, manual]);
        let first = &queue.items[0];
        assert_eq!((first.score_thousandths, first.title.as_str()), (700, "Livro Errado"));
        assert_eq!(first.candidates[0].title, "Livro Certo");
        assert_eq!(first.candidates[0].isbn.as_deref(), Some("9780201633610"));
        assert_eq!(lib.review_pending().unwrap(), 3);

        // Candidato: os dados do candidato entram e o item sai da fila.
        assert_eq!(lib.resolve_review(by_candidate, ReviewAction::Candidate(0)).unwrap(), ReviewOutcome::Resolved);
        assert_eq!(lib.detail(by_candidate).unwrap().title, "Livro Certo");
        assert_eq!(count(lib, "SELECT COUNT(*) FROM provider_hit"), 1);
        // Índice fora da lista: recusado e o item continua.
        assert!(lib.resolve_review(rejected, ReviewAction::Candidate(9)).is_err());
        assert_eq!(lib.review_pending().unwrap(), 2);
        // Recusa: o livro fica como está.
        assert_eq!(lib.resolve_review(rejected, ReviewAction::Reject).unwrap(), ReviewOutcome::Resolved);
        assert_eq!(lib.detail(rejected).unwrap().title, "Outro");

        // ISBN de outro livro: oferta, sem gravar e sem tirar da fila.
        let taken = BookDraft { title: "Terceiro Corrigido".into(), authors: vec!["Fulano".into()], isbn: "9780131103627".into(), ..Default::default() };
        assert_eq!(
            lib.resolve_review(manual, ReviewAction::Manual(taken)).unwrap(),
            ReviewOutcome::DuplicateIsbn { other_edition_id: owner }
        );
        assert_eq!(lib.detail(manual).unwrap().title, "Terceiro");
        assert_eq!(lib.review_pending().unwrap(), 1);
        // Correção à mão com ISBN livre: grava, marca `manual` e tira da fila.
        let fixed = BookDraft { title: "Terceiro Corrigido".into(), authors: vec!["Fulano".into()], isbn: "9780306406157".into(), year: Some(1999), ..Default::default() };
        assert_eq!(lib.resolve_review(manual, ReviewAction::Manual(fixed)).unwrap(), ReviewOutcome::Resolved);
        let detail = lib.detail(manual).unwrap();
        assert_eq!((detail.title.as_str(), detail.year), ("Terceiro Corrigido", Some(1999)));
        assert!(detail.identifiers.iter().any(|i| i.value == "9780306406157"));
        assert_eq!(lib.review_pending().unwrap(), 0);
        assert_eq!(
            count(lib, &format!("SELECT COUNT(*) FROM identify_result WHERE edition_id = {manual} AND chosen_provider = 'manual' AND auto_accepted = 1")),
            1
        );
    }

    /// T6 (lado do `mai-app`): a cópia de segurança existe, é privada e abre com o estado de antes; a capa de B
    /// continua válida em A; o desfazer do organizador funciona depois da mesclagem; só a última cópia fica.
    #[test]
    fn merge_backs_up_first_keeps_the_cover_valid_and_leaves_organizer_undo_working() {
        let fx = fixture();
        let lib = &fx.library;
        let a = book(lib, "Alfa", "Ana Souza", "");
        let b = book(lib, "ALFA", "Ana Souza", "9780306406157");
        let c = book(lib, "Gama", "Outro Autor", "");
        let uploads = lib.config().uploads_dir.clone();
        for (edition, name) in [(a, "alfa.pdf"), (b, "alfa-copia.pdf")] {
            let path = uploads.join(name);
            fs::write(&path, format!("bytes de {name}")).unwrap();
            sql(lib, &format!("INSERT INTO file(edition_id, path, ext) VALUES ({edition}, '{}', 'pdf')", path.display()));
        }
        lib.set_cover(b, &check_cover_bytes(png(200, 300, 1)).unwrap()).unwrap();
        let cover = lib.detail(b).unwrap();
        assert!(cover.files.len() == 1);
        let b_cover: String = lib
            .pool()
            .read(|conn| {
                conn.query_row("SELECT cover_path FROM edition WHERE id = ?1", params![b], |r| r.get(0))
                    .map_err(|e| PortError::Storage(e.to_string()))
            })
            .unwrap();

        // As duas viram sugestão uma da outra por título e primeiro autor.
        let suggested: Vec<i64> = lib.merge_suggestions(a).unwrap().into_iter().map(|t| t.edition_id).collect();
        assert_eq!(suggested, vec![b]);
        assert_eq!(lib.merge_search(a, "Gama").unwrap().into_iter().map(|t| t.edition_id).collect::<Vec<_>>(), vec![c]);

        // Organiza os dois arquivos; depois mescla B em A.
        lib.reconcile_on_open().unwrap();
        let OrganizeOutcome::Planned { manifest_id, planned: 2 } =
            lib.plan_organization(&fx.destination, "{title}.{ext}", 2).unwrap()
        else {
            panic!("planejamento inesperado")
        };
        assert_eq!(lib.apply_organization(manifest_id).unwrap().moved, 2);

        let report = lib.merge_editions(&fx.dirs, a, b).unwrap();
        assert_eq!((report.kept, report.files, report.identifiers), (a, 1, 1));
        let folder = merge_backup_dir(&fx.dirs);
        assert_eq!(report.backup.parent(), Some(folder.as_path()));
        assert_eq!(fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&report.backup).unwrap().permissions().mode() & 0o777, 0o600);
        // A cópia é do estado de antes da mudança e abre.
        let inspection = catalog::check(&report.backup, None).unwrap();
        assert!(inspection.counts.contains(&("edition".to_string(), 3)), "{:?}", inspection.counts);
        assert_eq!(count(lib, "SELECT COUNT(*) FROM edition"), 2);

        // A capa de B é a de A agora, e o caminho continua válido.
        let a_cover: Option<String> = lib
            .pool()
            .read(|conn| {
                conn.query_row("SELECT cover_path FROM edition WHERE id = ?1", params![a], |r| r.get(0))
                    .map_err(|e| PortError::Storage(e.to_string()))
            })
            .unwrap();
        assert_eq!(a_cover.as_deref(), Some(b_cover.as_str()));
        assert!(lib.cover_bytes(&b_cover).is_some());
        assert!(lib.detail(a).unwrap().files.len() == 2);

        // O desfazer do organizador sobrevive: as operações de B foram reapontadas para A.
        let undone = lib.undo_organization(manifest_id).unwrap();
        assert_eq!((undone.reverted, undone.failed), (2, 0));
        for name in ["alfa.pdf", "alfa-copia.pdf"] {
            assert_eq!(fs::read(uploads.join(name)).unwrap(), format!("bytes de {name}").into_bytes());
        }
        assert_eq!(count(lib, &format!("SELECT COUNT(*) FROM file WHERE edition_id = {a} AND path LIKE '{}%'", uploads.display())), 2);

        // Uma segunda mesclagem deixa só a cópia mais nova.
        let second = lib.merge_editions(&fx.dirs, a, c).unwrap();
        assert_ne!(second.backup, report.backup);
        let kept: Vec<String> = fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(kept, vec![second.backup.file_name().unwrap().to_string_lossy().into_owned()]);
    }

    /// T8: recusas sob a trava, sem mudar nada e sem criar cópia: A = B, edição inexistente e manifesto `applying`.
    #[test]
    fn merge_refusals_change_nothing_and_make_no_backup() {
        let fx = fixture();
        let lib = &fx.library;
        let (a, b) = (book(lib, "Alfa", "Ana", ""), book(lib, "Beta", "Bia", ""));
        let uploads = lib.config().uploads_dir.clone();
        let path = uploads.join("beta.pdf");
        fs::write(&path, b"beta").unwrap();
        sql(lib, &format!("INSERT INTO file(edition_id, path, ext) VALUES ({b}, '{}', 'pdf')", path.display()));
        let before = count(lib, "SELECT COUNT(*) FROM edition");

        let refused = |keep, drop| lib.merge_editions(&fx.dirs, keep, drop);
        assert_eq!(refused(a, a), Err(AppError::Merge(MergeRefusal::SameEdition)));
        assert_eq!(refused(a, 9999), Err(AppError::Merge(MergeRefusal::Missing)));
        assert_eq!(refused(9999, b), Err(AppError::Merge(MergeRefusal::Missing)));

        lib.reconcile_on_open().unwrap();
        let OrganizeOutcome::Planned { manifest_id, .. } = lib.plan_organization(&fx.destination, "{title}.{ext}", 1).unwrap() else {
            panic!("planejamento inesperado")
        };
        lib.apply_organization(manifest_id).unwrap();
        for status in ["applying", "rolling_back"] {
            sql(lib, &format!("UPDATE organize_manifest SET status = '{status}' WHERE id = {manifest_id}"));
            assert_eq!(refused(a, b), Err(AppError::Merge(MergeRefusal::OrganizerBusy)), "{status}");
        }
        sql(lib, &format!("UPDATE organize_manifest SET status = 'applied' WHERE id = {manifest_id}; UPDATE organize_op SET status = 'moving' WHERE manifest_id = {manifest_id}"));
        assert_eq!(refused(a, b), Err(AppError::Merge(MergeRefusal::OrganizerBusy)));

        assert_eq!(count(lib, "SELECT COUNT(*) FROM edition"), before);
        assert!(!merge_backup_dir(&fx.dirs).exists(), "recusa não cria cópia");
    }
}
