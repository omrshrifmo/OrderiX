use thiserror::Error;

#[derive(Debug, Error)]
pub enum OrderixDbError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("database integrity check failed: {0}")]
    IntegrityCheckFailed(String),

    #[error(
        "migration checksum mismatch for version {version} ({name}): expected {expected}, found {actual}"
    )]
    ChecksumMismatch {
        version: i64,
        name: String,
        expected: String,
        actual: String,
    },

    #[error("database schema version {found} is newer than supported {supported}")]
    VersionTooNew { found: i64, supported: i64 },

    #[error("snapshot not found: {0}")]
    SnapshotNotFound(String),
}

pub type DbResult<T> = std::result::Result<T, OrderixDbError>;
