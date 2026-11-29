use std::path::Path;
use std::sync::{Arc, RwLock};

use anyhow::Result;
use rusqlite::Connection;
use rusqlite::backup::Backup;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeTopologyRole {
    PrimaryHub,
    ThinClient,
    WarmStandby,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplicationStatus {
    pub role: NodeTopologyRole,
    pub primary_hub_url: Option<String>,
    pub last_snapshot_sha256: Option<String>,
    pub last_sync_utc: Option<String>,
    pub sync_count: u64,
    pub promoted_at_utc: Option<String>,
}

#[derive(Clone)]
pub struct TopologyCoordinator {
    state: Arc<RwLock<ReplicationStatus>>,
}

impl TopologyCoordinator {
    pub fn new(role: NodeTopologyRole, primary_hub_url: Option<String>) -> Self {
        Self {
            state: Arc::new(RwLock::new(ReplicationStatus {
                role,
                primary_hub_url,
                last_snapshot_sha256: None,
                last_sync_utc: None,
                sync_count: 0,
                promoted_at_utc: None,
            })),
        }
    }

    pub fn status(&self) -> ReplicationStatus {
        self.state
            .read()
            .map(|g| g.clone())
            .unwrap_or(ReplicationStatus {
                role: NodeTopologyRole::PrimaryHub,
                primary_hub_url: None,
                last_snapshot_sha256: None,
                last_sync_utc: None,
                sync_count: 0,
                promoted_at_utc: None,
            })
    }

    pub fn export_verified_replica_bytes(db_path: &Path) -> Result<(Vec<u8>, String)> {
        let tmp = db_path.with_extension("replica.tmp");
        {
            let src = Connection::open(db_path)?;
            let mut dst = Connection::open(&tmp)?;
            let bkp = Backup::new(&src, &mut dst)?;
            bkp.run_to_completion(256, std::time::Duration::from_millis(2), None)?;
        }
        let bytes = std::fs::read(&tmp)?;
        let _ = std::fs::remove_file(&tmp);
        let sha = hex::encode(Sha256::digest(&bytes));
        Ok((bytes, sha))
    }

    pub fn apply_standby_snapshot(
        &self,
        standby_db_path: &Path,
        snapshot_bytes: &[u8],
        expected_sha256: &str,
    ) -> Result<()> {
        let actual = hex::encode(Sha256::digest(snapshot_bytes));
        anyhow::ensure!(
            actual == expected_sha256,
            "standby snapshot SHA-256 mismatch"
        );
        let tmp = standby_db_path.with_extension("incoming.tmp");
        std::fs::write(&tmp, snapshot_bytes)?;
        {
            let conn = Connection::open(&tmp)?;
            let integrity: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
            anyhow::ensure!(integrity == "ok", "incoming replica failed integrity_check");
        }
        std::fs::rename(&tmp, standby_db_path)?;
        if let Ok(mut guard) = self.state.write() {
            guard.last_snapshot_sha256 = Some(actual);
            guard.last_sync_utc = Some(chrono::Utc::now().to_rfc3339());
            guard.sync_count += 1;
        }
        Ok(())
    }

    /// Manual 1-click failover: promotes a Warm Standby terminal to Primary Hub.
    pub fn promote_to_primary(&self) -> ReplicationStatus {
        if let Ok(mut guard) = self.state.write() {
            guard.role = NodeTopologyRole::PrimaryHub;
            guard.primary_hub_url = None;
            guard.promoted_at_utc = Some(chrono::Utc::now().to_rfc3339());
            return guard.clone();
        }
        self.status()
    }
}
