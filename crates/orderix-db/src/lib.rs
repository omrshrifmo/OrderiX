pub mod error;
pub mod event_bus;
pub mod migrations;
pub mod pragmas;

pub use error::{DbResult, OrderixDbError};
pub use event_bus::{BusEvent, emit_event, list_recent_events};
pub use migrations::{
    LATEST_SCHEMA_VERSION, UpgradeReport, create_pre_upgrade_snapshot,
    ensure_legacy_upgrade_columns, migrate_to_v6, rollback_from_snapshot,
};
pub use pragmas::{RamTier, configure_connection_pragmas, detect_ram_tier, set_synchronous_full};
