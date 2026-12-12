use mai_core::ports::PortError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("E_NOT_FOUND")]
    NotFound,
    #[error("E_FORBIDDEN_ROOT")]
    ForbiddenRoot,
    #[error("E_UNTRUSTED_DIR")]
    UntrustedDir,
    #[error("E_PATH_TRAVERSAL_OR_SYMLINK")]
    PathTraversalOrSymlink,
    #[error("E_CONCURRENT_INODE_CHANGE")]
    UnexpectedConcurrentInodeChange,
    /// A0 (DECISAO.md r5, §3.3 T5): a task queue already runs on this database in this process
    /// (internal; never reaches the API).
    #[error("E_QUEUE_ALREADY_RUNNING")]
    QueueAlreadyRunning,
    #[error("E_IDENTITY_MISMATCH")]
    IdentityMismatch,
    #[error("E_ALREADY_EXISTS")]
    AlreadyExists,
    #[error("E_INVALID_INPUT")]
    InvalidInput,
    #[error("E_STORAGE")]
    Storage,
    #[error("E_SOURCE_PIN_UNAVAILABLE")]
    SourcePinUnavailable,
    #[error("E_ATOMIC_RENAME_UNAVAILABLE")]
    AtomicRenameUnavailable,
    #[error("E_IO")]
    Io,
    #[error("E_INJECTED_CRASH:{0}")]
    InjectedCrash(String),
}

impl RuntimeError {
    pub fn sanitized_code(&self) -> &'static str {
        match self {
            Self::NotFound => "E_NOT_FOUND",
            Self::ForbiddenRoot => "E_FORBIDDEN_ROOT",
            Self::UntrustedDir => "E_UNTRUSTED_DIR",
            Self::PathTraversalOrSymlink => "E_PATH_TRAVERSAL_OR_SYMLINK",
            Self::UnexpectedConcurrentInodeChange => "E_CONCURRENT_INODE_CHANGE",
            Self::QueueAlreadyRunning => "E_QUEUE_ALREADY_RUNNING",
            Self::IdentityMismatch => "E_IDENTITY_MISMATCH",
            Self::AlreadyExists => "E_ALREADY_EXISTS",
            Self::InvalidInput => "E_INVALID_INPUT",
            Self::Storage => "E_STORAGE",
            Self::SourcePinUnavailable => "E_SOURCE_PIN_UNAVAILABLE",
            Self::AtomicRenameUnavailable => "E_ATOMIC_RENAME_UNAVAILABLE",
            Self::Io => "E_IO",
            Self::InjectedCrash(_) => "E_INJECTED_CRASH",
        }
    }

    pub fn organize_reason(&self) -> &'static str {
        match self {
            Self::ForbiddenRoot | Self::PathTraversalOrSymlink => "path_traversal_or_symlink",
            Self::UntrustedDir => "untrusted_dir_permissions",
            Self::UnexpectedConcurrentInodeChange => "unexpected_concurrent_inode_change",
            Self::AlreadyExists => "destination_already_exists",
            Self::NotFound => "source_not_found",
            Self::InjectedCrash(_) => "injected_crash",
            _ => "io_or_storage_error",
        }
    }
}

impl From<PortError> for RuntimeError {
    fn from(err: PortError) -> Self {
        match err {
            PortError::Progress(_) | PortError::Session(_) => Self::InvalidInput,
            PortError::NotFound(_) => Self::NotFound,
            PortError::Conflict(_) => Self::AlreadyExists,
            PortError::InvalidInput(_) => Self::InvalidInput,
            PortError::Storage(_) => Self::Storage,
            PortError::Io(_) | PortError::External(_) => Self::Io,
            PortError::SourcePinUnavailable => Self::SourcePinUnavailable,
        }
    }
}
