//! Escolha, criação e abertura do acervo.

use std::fs;
use std::path::{Path, PathBuf};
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
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Library").field("config", &self.config).finish_non_exhaustive()
    }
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
        let catalog = catalog::open(&request(&config.db_path, false))?;
        Ok(Self::assemble(catalog, config))
    }

    pub fn config(&self) -> &LibraryConfig {
        &self.config
    }

    pub(crate) fn pool(&self) -> &Arc<DbPool> {
        &self.catalog.pool
    }
}
