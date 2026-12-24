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
    pub node_id: String,
    pub epoch: u64,
    pub last_primary_heartbeat_ms: i64,
    pub auto_failover_timeout_ms: i64,
    pub auto_promoted: bool,
    pub fenced_stale_nodes: Vec<String>,
    pub replayed_events_count: u64,
}

#[derive(Clone)]
pub struct TopologyCoordinator {
    state: Arc<RwLock<ReplicationStatus>>,
}

impl TopologyCoordinator {
    pub fn new(role: NodeTopologyRole, primary_hub_url: Option<String>) -> Self {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let node_id = format!("node-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        Self {
            state: Arc::new(RwLock::new(ReplicationStatus {
                role,
                primary_hub_url,
                last_snapshot_sha256: None,
                last_sync_utc: None,
                sync_count: 0,
                promoted_at_utc: None,
                node_id,
                epoch: 1,
                last_primary_heartbeat_ms: now_ms,
                auto_failover_timeout_ms: 4500,
                auto_promoted: false,
                fenced_stale_nodes: Vec::new(),
                replayed_events_count: 0,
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
                node_id: "node-fallback".to_string(),
                epoch: 1,
                last_primary_heartbeat_ms: 0,
                auto_failover_timeout_ms: 4500,
                auto_promoted: false,
                fenced_stale_nodes: Vec::new(),
                replayed_events_count: 0,
            })
    }

    pub fn configure_node(
        &self,
        role: NodeTopologyRole,
        primary_hub_url: Option<String>,
        timeout_ms: Option<i64>,
    ) -> ReplicationStatus {
        let now_ms = chrono::Utc::now().timestamp_millis();
        if let Ok(mut guard) = self.state.write() {
            guard.role = role;
            guard.primary_hub_url = primary_hub_url;
            if let Some(t) = timeout_ms {
                guard.auto_failover_timeout_ms = t.clamp(100, 60_000);
            }
            guard.last_primary_heartbeat_ms = now_ms;
            guard.auto_promoted = false;
            return guard.clone();
        }
        self.status()
    }

    /// Validates primary heartbeat epoch; rejects stale split-brain primaries and demotes self on higher epoch.
    pub fn receive_heartbeat(
        &self,
        primary_node_id: &str,
        primary_epoch: u64,
        snapshot_sha: Option<String>,
        now_ms: i64,
    ) -> std::result::Result<ReplicationStatus, u64> {
        if let Ok(mut guard) = self.state.write() {
            if primary_epoch < guard.epoch {
                if !guard
                    .fenced_stale_nodes
                    .iter()
                    .any(|n| n == primary_node_id)
                {
                    guard.fenced_stale_nodes.push(primary_node_id.to_string());
                }
                return Err(guard.epoch);
            }
            if primary_epoch > guard.epoch && guard.role == NodeTopologyRole::PrimaryHub {
                guard.role = NodeTopologyRole::WarmStandby;
                guard.auto_promoted = false;
            }
            guard.epoch = primary_epoch;
            guard.last_primary_heartbeat_ms = now_ms;
            guard.last_sync_utc = Some(chrono::Utc::now().to_rfc3339());
            if let Some(sha) = snapshot_sha {
                guard.last_snapshot_sha256 = Some(sha);
            }
            guard.sync_count += 1;
            return Ok(guard.clone());
        }
        Ok(self.status())
    }

    /// Promotes WarmStandby to PrimaryHub when primary heartbeats exceed `auto_failover_timeout_ms` (<5s default).
    pub fn check_auto_failover(&self, now_ms: i64) -> (bool, ReplicationStatus) {
        if let Ok(mut guard) = self.state.write() {
            if guard.role == NodeTopologyRole::WarmStandby
                && now_ms.saturating_sub(guard.last_primary_heartbeat_ms)
                    > guard.auto_failover_timeout_ms
            {
                guard.epoch += 1;
                guard.role = NodeTopologyRole::PrimaryHub;
                guard.primary_hub_url = None;
                guard.auto_promoted = true;
                guard.promoted_at_utc = Some(chrono::Utc::now().to_rfc3339());
                guard.last_primary_heartbeat_ms = now_ms;
                return (true, guard.clone());
            }
            return (false, guard.clone());
        }
        (false, self.status())
    }

    pub fn record_replayed_events(&self, count: u64) {
        if let Ok(mut guard) = self.state.write() {
            guard.replayed_events_count += count;
        }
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
            guard.last_primary_heartbeat_ms = chrono::Utc::now().timestamp_millis();
            guard.sync_count += 1;
        }
        Ok(())
    }

    /// Manual 1-click failover: promotes a Warm Standby terminal to Primary Hub and bumps epoch.
    pub fn promote_to_primary(&self) -> ReplicationStatus {
        if let Ok(mut guard) = self.state.write() {
            guard.epoch += 1;
            guard.role = NodeTopologyRole::PrimaryHub;
            guard.primary_hub_url = None;
            guard.auto_promoted = false;
            guard.promoted_at_utc = Some(chrono::Utc::now().to_rfc3339());
            guard.last_primary_heartbeat_ms = chrono::Utc::now().timestamp_millis();
            return guard.clone();
        }
        self.status()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_failover_promotes_and_fences_stale_epoch() {
        let coord = TopologyCoordinator::new(
            NodeTopologyRole::WarmStandby,
            Some("http://192.168.1.10:3001".into()),
        );
        let st0 = coord.configure_node(
            NodeTopologyRole::WarmStandby,
            Some("http://192.168.1.10:3001".into()),
            Some(1000),
        );
        assert_eq!(st0.epoch, 1);

        let (promoted_early, _) = coord.check_auto_failover(st0.last_primary_heartbeat_ms + 500);
        assert!(!promoted_early);

        let (promoted, st1) = coord.check_auto_failover(st0.last_primary_heartbeat_ms + 1500);
        assert!(promoted);
        assert_eq!(st1.role, NodeTopologyRole::PrimaryHub);
        assert_eq!(st1.epoch, 2);
        assert!(st1.auto_promoted);

        let fenced =
            coord.receive_heartbeat("old-primary", 1, None, st1.last_primary_heartbeat_ms + 100);
        assert_eq!(fenced.unwrap_err(), 2);
        assert!(
            coord
                .status()
                .fenced_stale_nodes
                .contains(&"old-primary".to_string())
        );
    }
}
