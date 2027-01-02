use thiserror::Error;

/// Structured error type returned by `magnet-core` operations.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("root directory is not selected")]
    RootNotSelected,

    #[error("path is outside the selected root directory: {0}")]
    OutsideRoot(String),

    #[error("invalid path: {0}")]
    InvalidPath(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("already exists: {0}")]
    AlreadyExists(String),

    #[error("operation blocked: {0}")]
    OperationBlocked(String),

    #[error("thumbnail extraction timed out")]
    ThumbnailTimeout,

    #[error("tag hierarchy cycle detected")]
    CycleDetected,

    #[error("graph analysis failed: {0}")]
    GraphAnalysis(String),

    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("internal lock poisoned: {0}")]
    LockPoisoned(&'static str),
}

pub type CoreResult<T> = Result<T, CoreError>;
