//! Importação pela interface: copia o arquivo para a pasta de importação e o cataloga.
//! O original nunca é movido nem apagado.

use std::fs;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use mai_core::ports::{FileExtractor, MetadataProvider, PortError};
use mai_db::organize::SqliteOrganizeStore;
use mai_extract::LocalFileExtractor;
use mai_providers::{plugins, ProviderConfig};
use mai_runtime::fs_anchored::{lock_staging_dir_and_clean, StagingDirLock};
use mai_runtime::ingest::ingest_file_searching_blocking;
use mai_runtime::lookup::SearchGate;
use mai_runtime::names::upload_file_name;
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

/// Os catálogos com os endereços fixos (o ambiente não redireciona a interface) e o cliente
/// restrito. Crossref vem antes do DataCite: este só é consultado quando aquele não tem o DOI.
/// `online` é conferida antes de cada pedido. Sem chave, o Google Books fica de fora: a cota sem chave é
/// dividida entre todos os usuários e responde 429 quase o dia todo, o que deixava todo livro pendente.
pub fn online_providers(google_key: Option<String>, online: Arc<AtomicBool>) -> Vec<Box<dyn MetadataProvider>> {
    let google_key = google_key.filter(|key| !key.trim().is_empty());
    let with_google = google_key.is_some();
    let config = ProviderConfig {
        google_books_key: google_key,
        strict: true,
        online: Some(online.clone()),
        ..ProviderConfig::default()
    };
    let mut providers: Vec<Box<dyn MetadataProvider>> = vec![
        Box::new(config.crossref()),
        Box::new(config.datacite()),
        Box::new(config.openlibrary()),
        Box::new(config.bookbrainz()),
    ];
    if with_google {
        providers.insert(3, Box::new(config.google_books()));
    }
    // Os plugins (SPEC-PLG-1) vêm depois dos catálogos não migrados, na ordem do registro (na fatia 1, só o OpenAlex).
    let registry = plugins::registry();
    let (enabled, _) = registry.enabled(&[]);
    providers.extend(enabled.into_iter().map(|plugin| plugin.build(&config, online.clone())));
    providers
}

/// A importação é um pedido da pessoa: nenhum provedor fica de fora. O modo online é conferido
/// pelo próprio cliente.
struct EveryProvider;

impl SearchGate for EveryProvider {
    fn allows(&self, _: &str) -> bool {
        true
    }

    fn report(&self, _: &str, _: Option<&PortError>) {}
}


// A cópia gerenciada recebe um UUID. O título deve vir do nome escolhido na origem.
struct TextTitle<'a>(&'a Path);

impl FileExtractor for TextTitle<'_> {
    fn extract(&self, _: &str) -> Result<mai_core::domain::ExtractedMetadata, PortError> {
        Ok(mai_core::domain::ExtractedMetadata {
            title: self.0.file_stem().and_then(|s| s.to_str()).map(str::to_owned),
            authors: Vec::new(), identifiers: Vec::new(), language: None,
            year: None, pages: None, format: None, drm: false,
        })
    }
}

impl Library {
    /// Antes da primeira importação: repara organizações interrompidas e trava a pasta de importação.
    /// Um erro bloqueia a importação e é tentado de novo na próxima.
    pub(crate) fn prepare_import(&self) -> Result<Arc<StagingDirLock>, AppError> {
        let mut session = self.import.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(staging) = &session.staging {
            return Ok(Arc::clone(staging));
        }
        self.reconcile_on_open()?;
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
        if !mai_runtime::watcher::is_supported_ebook_path(source) {
            return ImportResult {
                source: source.to_path_buf(),
                status: ImportStatus::Failed("Formato não suportado.".into()),
            };
        }
        self.import_selected_file(source, extractor, providers)
    }

    /// Seleção explícita pelo usuário. Inclui TXT e HTML sem consulta a provedores.
    pub fn import_selected_file(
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
        let local_text = matches!(extension.as_str(), "txt" | "html" | "htm");
        if !local_text && !SUPPORTED_EXTENSIONS.contains(&extension.as_str()) {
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
        let final_name = format!("{}_{}", uuid::Uuid::new_v4().simple(), upload_file_name(name));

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
        let title = TextTitle(source);
        let extractor = if local_text { &title as &dyn FileExtractor } else { extractor };
        let providers = if local_text { &[][..] } else { providers };
        let outcome = ingest_file_searching_blocking(
            self.pool(),
            &self.roots,
            &self.op_lock,
            extractor,
            providers,
            &target,
            &EveryProvider,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// SPEC-PLG-1 §5: com o OpenAlex vindo do registro, a ordem da v0.5.1 não muda.
    #[test]
    fn online_providers_keep_the_v051_order() {
        let names = |key: Option<&str>| {
            online_providers(key.map(str::to_string), Arc::new(AtomicBool::new(false)))
                .iter()
                .map(|p| p.name())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(None), ["crossref", "datacite", "openlibrary", "bookbrainz", "openalex"]);
        assert_eq!(names(Some(" ")), names(None));
        assert_eq!(names(Some("chave")), ["crossref", "datacite", "openlibrary", "google_books", "bookbrainz", "openalex"]);
    }
}

#[test]
fn local_text_files_stay_out_of_automatic_online_jobs() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let dirs = crate::AppDirs { home: home.clone(), config: home.join("config"), data: home.join("data") };
    let library = Library::create(&dirs, dirs.default_db()).unwrap();
    for (ext, data) in [("html", "<p>Um texto</p>"), ("txt", "Outra referência")] {
        let path = home.join(format!("documento.{ext}"));
        std::fs::write(&path, data).unwrap();
        assert!(!mai_runtime::watcher::is_supported_ebook_path(&path));
        assert_eq!(library.import_selected_file(&path, &local_extractor(), &[]).status, ImportStatus::Added);
    }
    assert_eq!(library.snapshot().unwrap().books.len(), 2);
    assert!(library.snapshot().unwrap().books.iter().all(|b| b.title == "documento"));
    assert!(library.pending_metadata().unwrap().is_empty());
}
