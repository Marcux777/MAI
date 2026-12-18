//! Serviços de aplicação da interface desktop, sem HTTP e sem GTK.
//!
//! O único caminho até o banco é `mai_runtime::catalog::open`, sem autorização de migração: um acervo
//! que precise mudar de estrutura não é aberto e nada nele muda.
#[cfg(not(target_os = "linux"))]
compile_error!("mai-app is Linux-only: it relies on mai-runtime (MP-1)");

mod backup;
pub mod bibliography;
pub mod interchange;
mod catalog_entry;
pub mod goodreads;
mod config;
mod covers;
mod enrich;
mod error;
mod files;
pub mod fulltext;
pub mod reader;
pub mod annotations;
pub mod trash;
pub mod graph;
pub mod text_query;
mod import;
mod library;
pub mod mcp;
mod organize;
mod organize_preview;
mod progress;
mod query;
mod review;
mod shelves;
pub mod update;
mod work_import;

#[cfg(feature = "fixtures")]
pub mod fixtures;

pub use backup::{import_catalog, restore_as_new, CatalogImport, ExportFormat};
pub use catalog_entry::{lookup_books, BookDraft, BookMatch, CatalogField, LookupResults};
pub use config::{validate_folder, AppDirs, Appearance, DesktopConfig, LibraryConfig, Privacy, UpdatesConfig, Preferences, LookupKind};
pub use covers::{
    check_cover_bytes, fetch_online_cover, read_cover_file, CoverImage, CoverRefusal,
};
pub use enrich::EnrichSession;
pub use error::AppError;
pub use files::{image_dimensions, pdf_ids, FileRefusal, MAX_COVER_BYTES, MAX_COVER_SIDE};
pub use import::{local_extractor, online_providers, ImportResult, ImportStatus};
pub use library::{candidates, suggest_folders, Candidate, Library, UpgradePlan};
pub use mai_core::ids::WorkId;
pub use mai_db::identify::SearchState;
pub use mai_providers::download::{download_host, DownloadError, OpenDownload};
pub use organize::{
    OrganizationRecord, OrganizeOutcome, OrganizePhase, OrganizeReport, UndoReport,
};
pub use organize_preview::{
    OrganizationPreview, ProposedPath, ProposedStatus, DEFAULT_ORGANIZE_TEMPLATE,
};
pub use query::{Book, Collection, EditionDates, ReadingDates, ItemKinds, ReadingProgress, ReadingProgresses, ReadingStatuses, Snapshot, Task};
pub use review::{
    merge_backup_dir, MergeRefusal, MergeReport, MergeTarget, ReviewAction, ReviewCandidate,
    ReviewEntry, ReviewOutcome, ReviewQueue, QUEUE_PAGE,
};
pub use shelves::{ShelfChoice, ShelfEdit, ShelfRecord};
pub use work_import::{
    find_europe_pmc_pdf, find_open_pdf, lookup_work, open_download, parse_work, AttachOutcome, PdfFetcher, PdfSource,
    RegisterOutcome, WorkMatch,
};
pub mod citation;
