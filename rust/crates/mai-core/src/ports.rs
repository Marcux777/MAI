use thiserror::Error;

use crate::domain::{
    BookFilter, BookPatch, BookRow, BulkUpdate, Candidate, CollectionRow, CollectionsSummary,
    EditionDetail, ExtractedMetadata, LibraryStats, LocalMetadata, OrganizeManifestRecord,
    OrganizeOpRecord, TaskRecord,
};
use crate::plugin::MetadataPolicy;
use crate::social::{GoodreadsRow, GoodreadsSyncOptions, GoodreadsSyncResult};

#[derive(Debug, Error)]
pub enum PortError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("invalid progress: {0}")]
    Progress(#[from] crate::progress::ProgressError),
    #[error("invalid reading session: {0}")]
    Session(#[from] crate::session::SessionError),
    #[error("storage error: {0}")]
    Storage(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("external error: {0}")]
    External(String),
    /// C4: a helper could not be handed the pinned source descriptor (carries no path).
    #[error("E_SOURCE_PIN_UNAVAILABLE")]
    SourcePinUnavailable,
}

pub trait BookRepository: Send + Sync {
    fn list_books(&self, filter: &BookFilter) -> Result<(i64, Vec<BookRow>), PortError>;
    fn get_detail(&self, edition_id: i64) -> Result<Option<EditionDetail>, PortError>;
    fn update_edition(
        &self,
        edition_id: i64,
        patch: &BookPatch,
    ) -> Result<EditionDetail, PortError>;
    fn update_editions_bulk(&self, bulk: &BulkUpdate) -> Result<usize, PortError>;
    fn delete_editions(&self, edition_ids: &[i64]) -> Result<(usize, Vec<String>), PortError>;
    fn get_library_stats(&self, pages_per_hour: f64) -> Result<LibraryStats, PortError>;
    fn list_collections(&self) -> Result<CollectionsSummary, PortError>;
    fn create_collection(
        &self,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<CollectionRow, PortError>;
    fn rename_collection(&self, collection_id: i64, name: &str) -> Result<(), PortError>;
    fn delete_collection(&self, collection_id: i64) -> Result<bool, PortError>;
    fn add_collection_items(
        &self,
        collection_id: i64,
        edition_ids: &[i64],
    ) -> Result<usize, PortError>;
    fn remove_collection_items(
        &self,
        collection_id: i64,
        edition_ids: &[i64],
    ) -> Result<usize, PortError>;
    fn sync_goodreads(
        &self,
        rows: &[GoodreadsRow],
        options: &GoodreadsSyncOptions,
    ) -> Result<GoodreadsSyncResult, PortError>;
}

pub trait SearchIndex: Send + Sync {
    fn upsert_for_edition(&self, edition_id: i64) -> Result<(), PortError>;
    fn delete_for_edition(&self, edition_id: i64) -> Result<(), PortError>;
    fn search_edition_ids(&self, query: &str, limit: usize) -> Result<Vec<i64>, PortError>;
}

pub trait MetadataProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn search(&self, local: &LocalMetadata) -> Result<Vec<Candidate>, PortError>;

    /// Política declarada do plugin (SPEC-PLG-1 PLG-4). `None`: provedor ainda não migrado, regido por nome.
    fn policy(&self) -> Option<&MetadataPolicy> {
        None
    }
}

pub trait FileExtractor: Send + Sync {
    fn extract(&self, path: &str) -> Result<ExtractedMetadata, PortError>;

    /// N16.5/C4: extraction of a PINNED source: `path` is the `/proc/self/fd/<n>` alias of
    /// `source`, the typed descriptor that helper processes must hold under the same number.
    /// The default ignores `source` (an in-process extractor just reads `path`).
    fn extract_pinned(
        &self,
        path: &str,
        source: std::os::fd::BorrowedFd<'_>,
    ) -> Result<ExtractedMetadata, PortError> {
        let _ = source;
        self.extract(path)
    }

    /// LA-3: `extract_pinned` mais o palpite de tipo CSL tirado do conteúdo, numa só leitura do arquivo.
    /// O padrão não dá palpite.
    fn extract_pinned_with_type(
        &self,
        path: &str,
        source: std::os::fd::BorrowedFd<'_>,
    ) -> Result<(ExtractedMetadata, Option<&'static str>), PortError> {
        self.extract_pinned(path, source).map(|meta| (meta, None))
    }
}

pub trait FileSystem: Send + Sync {
    fn exists(&self, path: &str) -> bool;
    fn safe_move(&self, src: &str, dst: &str) -> Result<(), PortError>;
    fn remove_file(&self, path: &str) -> Result<(), PortError>;
}

pub trait FileWatcher: Send + Sync {
    fn start(&self, paths: &[String]) -> Result<(), PortError>;
    fn stop(&self) -> Result<(), PortError>;
    fn status(&self) -> &'static str;
}

pub trait TaskStore: Send + Sync {
    fn enqueue(&self, kind: &str, payload_json: Option<&str>) -> Result<TaskRecord, PortError>;
    fn get_task(&self, id: i64) -> Result<Option<TaskRecord>, PortError>;
    fn list_tasks(&self, limit: usize) -> Result<Vec<TaskRecord>, PortError>;
    fn claim_next(&self) -> Result<Option<TaskRecord>, PortError>;
    fn complete(&self, id: i64, status: &str, result_json: Option<&str>) -> Result<(), PortError>;
    fn boot_recover(&self, max_attempts: i32) -> Result<usize, PortError>;
}

pub trait OrganizeStore: Send + Sync {
    fn create_manifest(
        &self,
        template: &str,
        root: &str,
        watcher_state: Option<&str>,
    ) -> Result<OrganizeManifestRecord, PortError>;
    fn get_manifest(
        &self,
        id: i64,
    ) -> Result<Option<(OrganizeManifestRecord, Vec<OrganizeOpRecord>)>, PortError>;
    fn update_op_status(
        &self,
        op_id: i64,
        status: &str,
        error: Option<&str>,
    ) -> Result<(), PortError>;
}
