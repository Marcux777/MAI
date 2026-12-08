//! Serviços de aplicação da interface desktop, sem HTTP e sem GTK.
//!
//! O único caminho até o banco é `mai_runtime::catalog::open`, sem autorização de migração: um acervo
//! que precise mudar de estrutura não é aberto e nada nele muda.
#[cfg(not(target_os = "linux"))]
compile_error!("mai-app is Linux-only: it relies on mai-runtime (MP-1)");

mod backup;
mod organize;
mod review;
mod organize_preview;
mod config;
mod covers;
mod catalog_entry;
mod enrich;
mod error;
mod files;
mod import;
mod library;
mod query;
mod shelves;
pub mod update;
mod work_import;

#[cfg(feature = "fixtures")]
pub mod fixtures;

pub use config::{validate_folder, AppDirs, DesktopConfig, LibraryConfig, Privacy, UpdatesConfig};
pub use catalog_entry::{lookup_books, BookDraft, BookMatch, CatalogField, LookupResults};
pub use backup::{restore_as_new, ExportFormat};
pub use enrich::EnrichSession;
pub use mai_db::identify::SearchState;
pub use error::AppError;
pub use covers::{check_cover_bytes, fetch_online_cover, read_cover_file, CoverImage, CoverRefusal};
pub use files::{image_dimensions, FileRefusal, MAX_COVER_BYTES, MAX_COVER_SIDE};
pub use review::{
    merge_backup_dir, MergeRefusal, QUEUE_PAGE, MergeReport, MergeTarget, ReviewAction, ReviewCandidate, ReviewEntry, ReviewOutcome,
    ReviewQueue,
};
pub use organize::{OrganizationRecord, OrganizeOutcome, OrganizePhase, OrganizeReport, UndoReport};
pub use organize_preview::{OrganizationPreview, ProposedPath, ProposedStatus, DEFAULT_ORGANIZE_TEMPLATE};
pub use import::{local_extractor, online_providers, ImportResult, ImportStatus};
pub use shelves::ShelfChoice;
pub use library::{candidates, suggest_folders, Candidate, Library, UpgradePlan};
pub use work_import::{find_open_pdf, lookup_work, open_download, parse_work, AttachOutcome, PdfFetcher, PdfSource, RegisterOutcome, WorkMatch};
pub use mai_core::ids::WorkId;
pub use mai_providers::download::{download_host, DownloadError, OpenDownload};
pub use query::{Book, Collection, ItemKinds, ReadingStatuses, Snapshot, Task};
