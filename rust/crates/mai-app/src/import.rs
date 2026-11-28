//! Importação pela interface: copia o arquivo para a pasta de importação e o cataloga.
//! O original nunca é movido nem apagado.

use std::fs;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mai_core::ports::{FileExtractor, MetadataProvider};
use mai_db::organize::SqliteOrganizeStore;
use mai_extract::LocalFileExtractor;
use mai_providers::ProviderConfig;
use mai_runtime::fs_anchored::{lock_staging_dir_and_clean, StagingDirLock};
use mai_runtime::ingest::ingest_file_blocking;
use mai_runtime::watcher::SUPPORTED_EXTENSIONS;

use crate::{AppError, Library};

#[derive(Default)]
pub(crate) struct ImportSession {
    /// Só existe depois da reconciliação do organizador e da trava da pasta de importação.
    staging: Option<Arc<StagingDirLock>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportStatus {
    Added,
    AlreadyThere,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportResult {
    pub source: PathBuf,
    pub status: ImportStatus,
}

pub fn local_extractor() -> LocalFileExtractor {
    LocalFileExtractor::default()
}

/// Os três provedores com os endereços fixos: o ambiente não redireciona a interface.
pub fn online_providers(google_key: Option<String>) -> Vec<Box<dyn MetadataProvider>> {
    let config = ProviderConfig {
        google_books_key: google_key,
        ..ProviderConfig::default()
    };
    vec![
        Box::new(config.openlibrary()),
        Box::new(config.google_books()),
        Box::new(config.bookbrainz()),
    ]
}

/// Mesmo saneamento do envio pela API.
fn sanitize_filename(raw: &str) -> String {
    let replaced: String = raw
        .trim()
        .replace('\0', "")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = replaced.trim_matches(|c| c == '.' || c == '_');
    if trimmed.is_empty() {
        return "upload.bin".to_string();
    }
    trimmed.chars().take(180).collect()
}

impl Library {
    /// Antes da primeira importação: repara organizações interrompidas e trava a pasta de importação.
    /// Um erro bloqueia a importação e é tentado de novo na próxima.
    fn prepare_import(&self) -> Result<Arc<StagingDirLock>, AppError> {
        let mut session = self.import.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(staging) = &session.staging {
            return Ok(Arc::clone(staging));
        }
        mai_runtime::organizer::boot_reconcile(self.pool(), &self.roots, None)
            .map_err(|e| AppError::Reconcile(e.sanitized_code()))?;
        let (staging, _) =
            lock_staging_dir_and_clean(&self.roots.source_roots, &self.config.uploads_dir)
                .map_err(|_| {
                    AppError::Folder(self.config.uploads_dir.clone(), "pasta de importação indisponível")
                })?;
        let staging = Arc::new(staging);
        session.staging = Some(Arc::clone(&staging));
        Ok(staging)
    }

    pub fn import_file(
        &self,
        source: &Path,
        extractor: &dyn FileExtractor,
        providers: &[&dyn MetadataProvider],
    ) -> ImportResult {
        let status = self
            .copy_and_ingest(source, extractor, providers)
            .unwrap_or_else(ImportStatus::Failed);
        ImportResult {
            source: source.to_path_buf(),
            status,
        }
    }

    fn copy_and_ingest(
        &self,
        source: &Path,
        extractor: &dyn FileExtractor,
        providers: &[&dyn MetadataProvider],
    ) -> Result<ImportStatus, String> {
        let extension = source
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !SUPPORTED_EXTENSIONS.contains(&extension.as_str()) {
            return Err("Formato não suportado.".into());
        }
        let not_regular = || "Não é um arquivo comum (links não são aceitos).".to_string();
        if !fs::symlink_metadata(source).map_err(|_| not_regular())?.is_file() {
            return Err(not_regular());
        }
        // O_NOFOLLOW fecha a troca por link entre o exame e a abertura; O_NONBLOCK não prende em FIFO.
        let mut input = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(source)
            .map_err(|_| not_regular())?;
        if !input.metadata().map_err(|_| not_regular())?.is_file() {
            return Err(not_regular());
        }
        let name = source.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let final_name = format!("{}_{}", uuid::Uuid::new_v4().simple(), sanitize_filename(name));

        let staging = self.prepare_import().map_err(|e| e.message())?;
        let failed = |code: &str| match code {
            "E_INVALID_INPUT" => "Arquivo inválido ou corrompido.".to_string(),
            "E_FORBIDDEN_ROOT" | "E_PATH_TRAVERSAL_OR_SYMLINK" => {
                "Pasta de importação recusada. Confira as pastas em Dados.".to_string()
            }
            other => format!("Falha ao importar ({other})."),
        };
        let mut staged = staging
            .create_staged(&format!(".mai-upload-{}.part", uuid::Uuid::new_v4().simple()))
            .map_err(|e| failed(e.sanitized_code()))?;
        let mut buffer = vec![0u8; 256 * 1024];
        loop {
            let read = input.read(&mut buffer).map_err(|_| failed("leitura"))?;
            if read == 0 {
                break;
            }
            staged
                .write_all(&buffer[..read])
                .map_err(|e| failed(e.sanitized_code()))?;
        }
        staged.sync_all().map_err(|e| failed(e.sanitized_code()))?;
        staged.publish(&final_name).map_err(|e| failed(e.sanitized_code()))?;

        let target = self.config.uploads_dir.join(&final_name);
        let outcome = ingest_file_blocking(
            self.pool(),
            &self.roots,
            &self.op_lock,
            extractor,
            providers,
            &target,
            None,
        );
        // A cópia só sai se o catálogo não a referencia; na dúvida, fica.
        staged.settle_under_lock(&self.op_lock, || {
            target.to_str().is_none_or(|path| {
                SqliteOrganizeStore::new(self.pool())
                    .find_file_by_path(path)
                    .map_or(true, |row| row.is_some())
            })
        });
        match outcome {
            Ok(done) if done.deduplicated => Ok(ImportStatus::AlreadyThere),
            Ok(_) => Ok(ImportStatus::Added),
            Err(e) => Err(failed(e.sanitized_code())),
        }
    }
}
