pub use orderix_iroh;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("CRDT replication is forbidden on strict linear table '{0}'")]
    CrdtForbiddenTable(String),
}

pub type SyncResult<T> = std::result::Result<T, SyncError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeTopologyRole {
    PrimaryHub,
    ThinClient,
    WarmStandby,
}

/// Strict consistency firewall: CRDT merges are NEVER allowed on fiscal chains or double-entry GL.
pub const CRDT_FORBIDDEN_TABLES: &[&str] = &[
    "fiscal_sequences",
    "fiscal_documents",
    "journal_entries",
    "journal_lines",
    "payments",
    "payment_reversals",
];

pub fn is_crdt_allowed(table_name: &str) -> bool {
    !CRDT_FORBIDDEN_TABLES.contains(&table_name)
}
