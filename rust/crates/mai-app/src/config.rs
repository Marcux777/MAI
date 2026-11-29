//! Preferências do desktop em `$XDG_CONFIG_HOME/MAI/desktop.toml`.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::AppError;

/// Pastas do usuário, montadas pela raiz de composição (nunca lidas aqui do ambiente).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
}

impl AppDirs {
    /// XDG: variável relativa é ignorada. `None` sem `HOME` absoluto.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let absolute = |key: &str| get(key).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = absolute("HOME")?;
        Some(Self {
            config: absolute("XDG_CONFIG_HOME")
                .unwrap_or_else(|| home.join(".config"))
                .join("MAI"),
            data: absolute("XDG_DATA_HOME")
                .unwrap_or_else(|| home.join(".local/share"))
                .join("MAI"),
            home,
        })
    }

    pub fn config_file(&self) -> PathBuf {
        self.config.join("desktop.toml")
    }

    pub fn default_db(&self) -> PathBuf {
        self.data.join("data/mai.db")
    }

    pub fn default_uploads(&self) -> PathBuf {
        self.data.join("uploads")
    }
}

/// Um acervo escolhido e as pastas em que a interface pode ler e importar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryConfig {
    pub db_path: PathBuf,
    pub uploads_dir: PathBuf,
    #[serde(default)]
    pub source_dirs: Vec<PathBuf>,
    #[serde(default)]
    pub library_dirs: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dark: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LibraryConfig>,
}

impl DesktopConfig {
    /// Ausente é configuração vazia; link, tipo estranho ou conteúdo ilegível é erro.
    pub fn load(path: &Path) -> Result<Self, AppError> {
        let unreadable = || AppError::ConfigUnreadable(path.to_path_buf());
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err(unreadable()),
            Ok(m) if !m.is_file() || m.len() > 64 * 1024 => return Err(unreadable()),
            Ok(_) => {}
        }
        let text = fs::read_to_string(path).map_err(|_| unreadable())?;
        toml::from_str(&text).map_err(|_| unreadable())
    }

    /// Grava por arquivo temporário `0600` e `rename`. Nunca substitui uma configuração ilegível.
    pub fn save(&self, path: &Path) -> Result<(), AppError> {
        Self::load(path)?;
        let dir = path.parent().ok_or(AppError::Io)?;
        create_private_dir(dir)?;
        let text = toml::to_string_pretty(self).map_err(|_| AppError::Io)?;
        let tmp = dir.join(format!(".desktop.toml.{}", uuid::Uuid::new_v4().simple()));
        let written = (|| {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&tmp, path)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        written.map_err(|_| AppError::Io)
    }
}

/// Cria (se faltar) uma pasta privada `0700`, sem seguir link em nenhum componente.
pub(crate) fn create_private_dir(dir: &Path) -> Result<(), AppError> {
    let refused = |why| AppError::Folder(dir.to_path_buf(), why);
    if !dir.is_absolute() {
        return Err(refused("o caminho precisa ser absoluto"));
    }
    if fs::symlink_metadata(dir).is_err() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|_| refused("não foi possível criar"))?;
    }
    mai_runtime::fs_anchored::open_dir_nofollow_chain(dir)
        .map_err(|_| refused("não é uma pasta real ou passa por um link"))?;
    Ok(())
}

/// Pasta autorizável: absoluta, existente, sem link, e nunca `/`, a pasta pessoal inteira ou uma acima dela.
pub fn validate_folder(dir: &Path, home: &Path) -> Result<(), AppError> {
    let refused = |why| AppError::Folder(dir.to_path_buf(), why);
    if !dir.is_absolute() {
        return Err(refused("o caminho precisa ser absoluto"));
    }
    if dir
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(refused("não use `.` ou `..`"));
    }
    // `dir` não pode passar por link, mas a pasta pessoal pode ser um: compara também o caminho real.
    let real_home =
        fs::canonicalize(home).map_err(|_| refused("não foi possível conferir a pasta pessoal"))?;
    if home.starts_with(dir) || real_home.starts_with(dir) {
        return Err(refused("não pode ser `/`, a pasta pessoal inteira ou uma pasta acima dela"));
    }
    mai_runtime::fs_anchored::open_dir_nofollow_chain(dir)
        .map_err(|_| refused("não existe, não é pasta ou passa por um link"))?;
    Ok(())
}
