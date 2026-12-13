//! Escolha, criação e abertura do acervo.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use mai_db::DbPool;
use mai_runtime::catalog::{self, LockedCatalog, OpenRequest};
use mai_runtime::{AuthorizedRoots, OperationLock};

use crate::config::{create_private_dir, validate_folder};
use crate::import::ImportSession;
use crate::{AppDirs, AppError, LibraryConfig};

/// Banco que a tela de escolha oferece. Só metadados (`lstat`): nada é aberto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    pub origin: &'static str,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Candidatos conhecidos, sem varrer o disco e sem marcar nenhum.
pub fn candidates(
    dirs: &AppDirs,
    get: impl Fn(&str) -> Option<String>,
    configured: Option<&LibraryConfig>,
) -> Vec<Candidate> {
    let mut wanted: Vec<(PathBuf, &'static str)> = Vec::new();
    if let Some(library) = configured {
        wanted.push((library.db_path.clone(), "acervo configurado"));
    }
    wanted.push((dirs.default_db(), "acervo desta interface"));
    wanted.push((dirs.home.join(".mai/data/mai.db"), "app antigo instalado"));
    if let Some(path) = get("MAI_DB_PATH").map(PathBuf::from).filter(|p| p.is_absolute()) {
        wanted.push((path, "variável MAI_DB_PATH"));
    }
    let mut out: Vec<Candidate> = Vec::new();
    for (path, origin) in wanted {
        if out.iter().any(|c| c.path == path) {
            continue;
        }
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() => out.push(Candidate {
                path,
                origin,
                size: m.len(),
                modified: m.modified().ok(),
            }),
            _ => {}
        }
    }
    out
}

fn path_list(raw: Option<String>) -> Vec<PathBuf> {
    let Some(raw) = raw else { return Vec::new() };
    raw.split([',', ';', ':'])
        .map(|s| PathBuf::from(s.trim()))
        .filter(|p| p.is_absolute())
        .collect()
}

/// Sugestão de pastas para um acervo existente; o usuário confirma antes de abrir.
/// Só caminhos absolutos; nada relativo à pasta atual.
pub fn suggest_folders(
    dirs: &AppDirs,
    db_path: &Path,
    get: impl Fn(&str) -> Option<String>,
) -> LibraryConfig {
    let sibling = db_path
        .parent()
        .filter(|p| p.file_name().is_some_and(|n| n == "data"))
        .and_then(Path::parent)
        .map(|p| p.join("uploads"))
        .filter(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()));
    let uploads_dir = get("MAI_UPLOAD_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or(sibling)
        .unwrap_or_else(|| dirs.default_uploads());
    let mut source_dirs = path_list(get("MAI_WATCH_PATHS"));
    source_dirs.extend(path_list(get("MAI_ALLOWED_SOURCE_ROOTS")));
    let mut library_dirs = path_list(get("MAI_LIBRARY_DIR"));
    library_dirs.extend(path_list(get("MAI_ORGANIZER_ROOTS")));
    source_dirs.dedup();
    library_dirs.dedup();
    LibraryConfig {
        db_path: db_path.to_path_buf(),
        uploads_dir,
        source_dirs,
        library_dirs,
    }
}

/// Um acervo aberto. A trava do banco dura enquanto este valor existir.
pub struct Library {
    pub(crate) catalog: LockedCatalog,
    pub(crate) config: LibraryConfig,
    pub(crate) roots: AuthorizedRoots,
    pub(crate) op_lock: OperationLock,
    pub(crate) import: Mutex<ImportSession>,
    /// Uma troca de capa por vez (arquivo e banco andam juntos).
    pub(crate) cover_lock: Mutex<()>,
    pub(crate) index_lock: Mutex<()>,
    pub(crate) visibility: std::sync::RwLock<()>,
    /// A reconciliação das organizações interrompidas já rodou neste acervo aberto (P2.1).
    pub(crate) reconciled: AtomicBool,
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Library").field("config", &self.config).finish_non_exhaustive()
    }
}

/// Resultado de [`Library::upgrade_plan`]. A autorização fica guardada aqui dentro e só serve
/// para o acervo no estado em que foi lido.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradePlan {
    /// Quantos itens da estrutura mudam (tabelas, índices, modo de gravação).
    pub changes: usize,
    /// Edições no acervo, para a pessoa reconhecer qual acervo é.
    pub books: i64,
    token: String,
}

/// Pedido sem autorização e sem pasta de backup, montado à mão: o ambiente nunca autoriza migração.
fn request(db_path: &Path, create: bool) -> OpenRequest {
    OpenRequest {
        db_path: db_path.to_path_buf(),
        create,
        external_sql: None,
        authorization: None,
        backup_dir: None,
        readers: 4,
    }
}

impl Library {
    fn assemble(catalog: LockedCatalog, config: LibraryConfig) -> Self {
        let mut source = vec![config.uploads_dir.clone()];
        source.extend(config.source_dirs.iter().cloned());
        let roots = AuthorizedRoots::new(source, config.library_dirs.clone());
        Self {
            catalog,
            config,
            roots,
            op_lock: OperationLock::new(),
            import: Mutex::new(ImportSession::default()),
            cover_lock: Mutex::new(()),
            index_lock: Mutex::new(()),
            visibility: std::sync::RwLock::new(()),
            reconciled: AtomicBool::new(false),
        }
    }

    /// Cria um acervo novo num caminho que não existe.
    pub fn create(dirs: &AppDirs, db_path: PathBuf) -> Result<Self, AppError> {
        if !db_path.is_absolute() {
            return Err(AppError::Folder(db_path, "o caminho precisa ser absoluto"));
        }
        match fs::symlink_metadata(&db_path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(AppError::AlreadyExists(db_path)),
        }
        let parent = db_path.parent().ok_or(AppError::Io)?;
        create_private_dir(parent)?;
        let uploads_dir = dirs.default_uploads();
        create_private_dir(&uploads_dir)?;
        validate_folder(&uploads_dir, &dirs.home)?;
        let catalog = catalog::open(&request(&db_path, true))?;
        let config = LibraryConfig {
            db_path,
            uploads_dir,
            source_dirs: Vec::new(),
            library_dirs: Vec::new(),
        };
        Ok(Self::assemble(catalog, config))
    }

    /// Abre um acervo existente, sem migrar nada.
    pub fn open(dirs: &AppDirs, config: LibraryConfig) -> Result<Self, AppError> {
        Self::check_folders(dirs, &config)?;
        let catalog = catalog::open(&request(&config.db_path, false))?;
        Ok(Self::assemble(catalog, config))
    }

    fn check_folders(dirs: &AppDirs, config: &LibraryConfig) -> Result<(), AppError> {
        for dir in std::iter::once(&config.uploads_dir)
            .chain(&config.source_dirs)
            .chain(&config.library_dirs)
        {
            // A pasta de importação deste app é criada se faltar; as outras precisam existir.
            if *dir == dirs.default_uploads() {
                create_private_dir(dir)?;
            }
            validate_folder(dir, &dirs.home)?;
        }
        Ok(())
    }

    /// O que a atualização de estrutura mudaria neste acervo, lido por cópia: o acervo não é
    /// aberto pelo SQLite nem alterado. `None` quando ele já está atualizado.
    pub fn upgrade_plan(config: &LibraryConfig) -> Result<Option<UpgradePlan>, AppError> {
        let inspection = catalog::check(&config.db_path, None)?;
        if inspection.needs.is_empty() {
            return Ok(None);
        }
        let books = inspection.counts.iter().find(|(table, _)| table == "edition").map_or(0, |(_, n)| *n);
        Ok(Some(UpgradePlan { changes: inspection.needs.len(), books, token: inspection.token }))
    }

    /// Atualiza a estrutura do acervo e o abre, a pedido explícito da pessoa na tela. Antes de
    /// qualquer mudança o catálogo grava e confere uma cópia de segurança em `backup_dir`; o plano
    /// só vale para o acervo exatamente como estava quando foi lido (senão, nada muda).
    /// Devolve também o caminho da cópia feita.
    pub fn open_upgrading(
        dirs: &AppDirs,
        config: LibraryConfig,
        plan: &UpgradePlan,
        backup_dir: &Path,
    ) -> Result<(Self, PathBuf), AppError> {
        Self::check_folders(dirs, &config)?;
        if backup_dir == dirs.default_backups() {
            create_private_dir(backup_dir)?;
        }
        let asked = OpenRequest {
            authorization: Some(plan.token.clone()),
            backup_dir: Some(backup_dir.to_path_buf()),
            ..request(&config.db_path, false)
        };
        let catalog = catalog::open(&asked).map_err(|e| {
            let about_the_folder = [
                catalog::DB_BACKUP_DIR_IS_DB_DIR.code,
                catalog::DB_BACKUP_DIR_VOLATILE.code,
                catalog::DB_DIR_INSECURE.code,
                catalog::DB_PATH_SYMLINK.code,
            ];
            if about_the_folder.contains(&e.code) { AppError::Backup(e.code) } else { AppError::Catalog(e.code) }
        })?;
        let backup = catalog.backup.clone().ok_or(AppError::Catalog("db_migration_failed"))?;
        Ok((Self::assemble(catalog, config), backup))
    }

    pub fn config(&self) -> &LibraryConfig {
        &self.config
    }

    pub(crate) fn pool(&self) -> &Arc<DbPool> {
        &self.catalog.pool
    }
}

#[cfg(test)]
mod upgrade_tests {
    use super::*;
    use mai_core::reading::ReadingStatus;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    /// Acervo no formato anterior aos cinco status (sem a tabela `reading`), com um livro lido.
    fn old_library() -> (tempfile::TempDir, AppDirs, LibraryConfig) {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        library
            .pool()
            .write_immediate(|conn| {
                conn.execute_batch(
                    "DROP INDEX idx_reading_edition; DROP TABLE reading;
                     INSERT INTO work(id, title) VALUES (1, 'Lido');
                     INSERT INTO edition(id, work_id, title, read_status) VALUES (1, 1, 'Lido', 'read');",
                )
                .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
            })
            .unwrap();
        let config = library.config().clone();
        drop(library);
        (tmp, dirs, config)
    }

    #[test]
    fn an_old_library_is_upgraded_only_on_request_with_a_backup_made_first() {
        let (_tmp, dirs, config) = old_library();
        assert!(matches!(
            Library::open(&dirs, config.clone()),
            Err(AppError::Catalog("db_upgrade_requires_authorization"))
        ));
        let plan = Library::upgrade_plan(&config).unwrap().unwrap();
        assert!(plan.changes >= 1);
        assert_eq!(plan.books, 1);
        let before = fs::read(&config.db_path).unwrap();

        // Pasta de cópia recusada: nada muda.
        let db_dir = config.db_path.parent().unwrap().to_path_buf();
        assert!(matches!(
            Library::open_upgrading(&dirs, config.clone(), &plan, &db_dir),
            Err(AppError::Backup("db_backup_dir_is_db_dir"))
        ));
        assert_eq!(fs::read(&config.db_path).unwrap(), before);

        let backups = dirs.default_backups();
        let (library, backup) = Library::open_upgrading(&dirs, config.clone(), &plan, &backups).unwrap();
        assert!(backup.starts_with(&backups));
        assert_eq!(fs::metadata(&backup).unwrap().permissions().mode() & 0o777, 0o600);
        // A cópia guarda o acervo como era: ela mesma ainda pede a atualização.
        let as_it_was = LibraryConfig { db_path: backup.clone(), ..config.clone() };
        assert!(Library::upgrade_plan(&as_it_was).unwrap().is_some());
        // O acervo atualizado abre e traz o livro lido já na tabela nova.
        let (snapshot, statuses) = library.snapshot_with_reading_statuses().unwrap();
        assert_eq!(snapshot.books.len(), 1);
        assert_eq!(statuses.get(&1), Some(&ReadingStatus::Read));
        drop(library);
        assert_eq!(Library::upgrade_plan(&config), Ok(None));
        assert!(Library::open(&dirs, config).is_ok());
    }

    #[test]
    fn a_plan_is_void_once_the_library_changes() {
        let (_tmp, dirs, config) = old_library();
        let plan = Library::upgrade_plan(&config).unwrap().unwrap();
        // Qualquer mudança no arquivo (aqui, a data) invalida o plano.
        let file = fs::File::options().write(true).open(&config.db_path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400)).unwrap();
        drop(file);
        let before = fs::read(&config.db_path).unwrap();
        let backups = dirs.default_backups();
        assert!(matches!(
            Library::open_upgrading(&dirs, config.clone(), &plan, &backups),
            Err(AppError::Catalog("db_identity_mismatch"))
        ));
        assert_eq!(fs::read(&config.db_path).unwrap(), before);
        assert_eq!(fs::read_dir(&backups).map(|d| d.count()).unwrap_or(0), 0, "sem cópia quando nada é feito");
    }
}
