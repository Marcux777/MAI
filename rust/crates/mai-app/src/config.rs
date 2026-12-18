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

    /// Preferências de rede, em arquivo próprio ao lado de `desktop.toml`.
    pub fn privacy_file(&self) -> PathBuf {
        self.config.join("privacy.toml")
    }

    /// Busca de atualizações ao abrir e versão pulada: arquivo próprio, fora de `privacy.toml` (que recusa
    /// campos desconhecidos e faria uma versão anterior desligar as consultas online ao lê-lo).
    pub fn updates_file(&self) -> PathBuf {
        self.config.join("updates.toml")
    }

    pub fn default_db(&self) -> PathBuf {
        self.data.join("data/mai.db")
    }

    pub fn default_uploads(&self) -> PathBuf {
        self.data.join("uploads")
    }

    /// Pasta padrão das cópias de segurança: ao lado da pasta do acervo, nunca dentro dela.
    pub fn default_backups(&self) -> PathBuf {
        self.data.join("backups")
    }

    /// Cria (privada) a pasta padrão das cópias, se faltar, e a devolve.
    pub fn ensure_default_backups(&self) -> Result<PathBuf, AppError> {
        let dir = self.default_backups();
        create_private_dir(&dir)?;
        Ok(dir)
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
        let text = toml::to_string_pretty(self).map_err(|_| AppError::Io)?;
        write_private(path, &text)
    }
}

/// Grava `text` em `path` por arquivo temporário `0600` e `rename`, numa pasta privada.
fn write_private(path: &Path, text: &str) -> Result<(), AppError> {
    let dir = path.parent().ok_or(AppError::Io)?;
    let name = path.file_name().and_then(|n| n.to_str()).ok_or(AppError::Io)?;
    create_private_dir(dir)?;
    let tmp = dir.join(format!(".{name}.{}", uuid::Uuid::new_v4().simple()));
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

/// O que a MAI pode consultar na internet. Fica em `privacy.toml`, separado de `desktop.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Privacy {
    /// Catálogos online: identificação dos arquivos importados e busca no cadastro de livro.
    pub online_lookups: bool,
}

impl Default for Privacy {
    /// Ligado, como a decisão D11 do projeto; a pessoa desliga em Dados.
    fn default() -> Self {
        Self { online_lookups: true }
    }
}

impl Privacy {
    /// Ausente é o padrão. Link, tipo estranho ou conteúdo ilegível é erro, e quem chama deve
    /// tratar o erro como "desligado": na dúvida, nada sai para a rede.
    pub fn load(path: &Path) -> Result<Self, AppError> {
        let unreadable = || AppError::ConfigUnreadable(path.to_path_buf());
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err(unreadable()),
            Ok(m) if !m.is_file() || m.len() > 4 * 1024 => return Err(unreadable()),
            Ok(_) => {}
        }
        let text = fs::read_to_string(path).map_err(|_| unreadable())?;
        toml::from_str(&text).map_err(|_| unreadable())
    }

    /// Substitui o arquivo, inclusive um ilegível: a escolha feita na tela passa a valer.
    pub fn save(&self, path: &Path) -> Result<(), AppError> {
        let text = toml::to_string_pretty(self).map_err(|_| AppError::Io)?;
        write_private(path, &text)
    }
}

/// Preferências por finalidade, independentes da chave global de privacidade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LookupKind { Books, Articles, Covers, Import, Automatic, Manual }

/// Opções visuais independentes. Ausência preserva a aparência clássica.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub modern_theme: bool,
    pub modern_navigation: bool,
    pub modern_shelves: bool,
}

impl Appearance {
    fn is_classic(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub language: Option<String>,
    pub disabled: Vec<LookupKind>,
    #[serde(skip_serializing_if = "Appearance::is_classic")]
    pub appearance: Appearance,
}

impl Preferences {
    pub fn load(dirs: &AppDirs) -> Result<Self, AppError> {
        let path = dirs.config.join("preferences.toml");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Ok(meta) if meta.is_file() && meta.len() <= 4096 => {}
            _ => return Err(AppError::ConfigUnreadable(path)),
        }
        fs::read_to_string(&path).ok().and_then(|t| toml::from_str(&t).ok())
            .ok_or(AppError::ConfigUnreadable(path))
    }

    pub fn save(&self, dirs: &AppDirs) -> Result<(), AppError> {
        write_private(&dirs.config.join("preferences.toml"), &toml::to_string_pretty(self).map_err(|_| AppError::Io)?)
    }
}

/// Preferências da busca de atualizações (SPEC-UPD R12). Fica em `updates.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdatesConfig {
    /// Buscar ao abrir (padrão: sim).
    #[serde(default = "default_check_on_open")]
    pub check_on_open: bool,
    /// Versão `X.Y.Z` que a pessoa pediu para pular.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
}

fn default_check_on_open() -> bool {
    true
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self { check_on_open: true, skipped: None }
    }
}

impl UpdatesConfig {
    /// Ausente é o padrão. Link, tipo estranho, conteúdo ilegível ou `skipped` fora de `X.Y.Z` é erro, e quem
    /// chama trata o erro como "não buscar": na dúvida, nada sai para a rede.
    pub fn load(path: &Path) -> Result<Self, AppError> {
        let unreadable = || AppError::ConfigUnreadable(path.to_path_buf());
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err(unreadable()),
            Ok(m) if !m.is_file() || m.len() > 4 * 1024 => return Err(unreadable()),
            Ok(_) => {}
        }
        let text = fs::read_to_string(path).map_err(|_| unreadable())?;
        let config: Self = toml::from_str(&text).map_err(|_| unreadable())?;
        let skipped_ok = config.skipped.as_deref().is_none_or(|s| mai_core::version::Version::parse(s).is_some());
        if skipped_ok { Ok(config) } else { Err(unreadable()) }
    }

    /// Substitui o arquivo, inclusive um ilegível ou um link: a escolha feita na tela passa a valer.
    pub fn save(&self, path: &Path) -> Result<(), AppError> {
        let text = toml::to_string_pretty(self).map_err(|_| AppError::Io)?;
        write_private(path, &text)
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

#[cfg(test)]
mod privacy_tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    fn private_dir() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap().join("config");
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        (tmp, dir)
    }

    #[test]
    fn preferences_ignore_future_fields() {
        let prefs: Preferences = toml::from_str("language = 'pt'\nfuture_option = true").unwrap();
        assert_eq!(prefs.language.as_deref(), Some("pt"));
        assert!(prefs.disabled.is_empty());
        assert!(prefs.appearance.is_classic());
    }

    #[test]
    fn preferences_keep_independent_choices_and_reject_invalid_files() {
        let (_dir, home) = private_dir();
        let dirs = AppDirs { config: home.clone(), data: home.join("data"), home };
        assert_eq!(Preferences::load(&dirs).unwrap(), Preferences::default());
        let choices = Preferences {
            language: Some("pt".into()),
            disabled: vec![LookupKind::Books, LookupKind::Automatic],
            appearance: Appearance {
                modern_theme: true,
                modern_navigation: false,
                modern_shelves: true,
            },
        };
        choices.save(&dirs).unwrap();
        assert_eq!(Preferences::load(&dirs).unwrap(), choices);
        fs::write(dirs.config.join("preferences.toml"), "disabled = ['invalid']").unwrap();
        assert!(Preferences::load(&dirs).is_err());
    }

    #[test]
    fn lookups_default_to_on_and_the_choice_survives_a_private_round_trip() {
        let (_tmp, dir) = private_dir();
        let path = dir.join("privacy.toml");
        assert_eq!(Privacy::load(&path), Ok(Privacy { online_lookups: true }));
        Privacy { online_lookups: false }.save(&path).unwrap();
        assert_eq!(Privacy::load(&path), Ok(Privacy { online_lookups: false }));
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "sem temporário esquecido");
    }

    #[test]
    fn an_unreadable_file_is_an_error_and_saving_replaces_it() {
        let (_tmp, dir) = private_dir();
        let path = dir.join("privacy.toml");
        for bad in ["online_lookups = \"talvez\"", "outra = 1", "online_lookups = true\nextra = 2"] {
            fs::write(&path, bad).unwrap();
            assert_eq!(Privacy::load(&path), Err(AppError::ConfigUnreadable(path.clone())), "{bad}");
        }
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(dir.join("alvo.toml"), &path).unwrap();
        assert!(Privacy::load(&path).is_err());
        Privacy { online_lookups: false }.save(&path).unwrap();
        // O link foi trocado pelo arquivo novo; o alvo do link não foi criado.
        assert!(fs::symlink_metadata(&path).unwrap().is_file());
        assert!(!dir.join("alvo.toml").exists());
        assert_eq!(Privacy::load(&path), Ok(Privacy { online_lookups: false }));
    }
}
