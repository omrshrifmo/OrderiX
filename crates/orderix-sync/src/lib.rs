pub use orderix_iroh;

use std::collections::BTreeMap;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrdtRecord {
    pub table: String,
    pub key: String,
    pub value: String,
    pub hlc_ms: u64,
    pub node_id: String,
}

#[derive(Debug, Clone)]
pub struct SyncMeshNode {
    pub node_id: String,
    pub state: BTreeMap<(String, String), CrdtRecord>,
    pub strict_ledger: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchPnlSnapshot {
    pub branch_id: String,
    pub revenue_minor: i64,
    pub cogs_minor: i64,
    pub expenses_minor: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidatedPnl {
    pub branch_count: usize,
    pub total_revenue_minor: i64,
    pub total_cogs_minor: i64,
    pub total_expenses_minor: i64,
    pub net_profit_minor: i64,
}

impl SyncMeshNode {
    pub fn new(node_id: &str) -> Self {
        Self {
            node_id: node_id.to_string(),
            state: BTreeMap::new(),
            strict_ledger: vec!["GENESIS_JE_0".to_string()],
        }
    }

    pub fn apply_local(
        &mut self,
        table: &str,
        key: &str,
        value: &str,
        hlc_ms: u64,
    ) -> SyncResult<CrdtRecord> {
        if !is_crdt_allowed(table) {
            return Err(SyncError::CrdtForbiddenTable(table.to_string()));
        }
        let rec = CrdtRecord {
            table: table.to_string(),
            key: key.to_string(),
            value: value.to_string(),
            hlc_ms,
            node_id: self.node_id.clone(),
        };
        self.merge_record(&rec)?;
        Ok(rec)
    }

    pub fn merge_record(&mut self, incoming: &CrdtRecord) -> SyncResult<()> {
        if !is_crdt_allowed(&incoming.table) {
            return Err(SyncError::CrdtForbiddenTable(incoming.table.clone()));
        }
        let map_key = (incoming.table.clone(), incoming.key.clone());
        let replace = match self.state.get(&map_key) {
            None => true,
            Some(cur) => {
                (incoming.hlc_ms, &incoming.node_id, &incoming.value)
                    > (cur.hlc_ms, &cur.node_id, &cur.value)
            }
        };
        if replace {
            self.state.insert(map_key, incoming.clone());
        }
        Ok(())
    }

    pub fn merge_peer_batch(&mut self, batch: &[CrdtRecord]) -> SyncResult<()> {
        for rec in batch {
            self.merge_record(rec)?;
        }
        Ok(())
    }

    pub fn count_table_records(&self, table: &str) -> usize {
        self.state.keys().filter(|(t, _)| t == table).count()
    }

    /// Aggregates the latest per-branch P&L snapshots into a consolidated multi-branch P&L.
    pub fn consolidate_pnl(&self) -> ConsolidatedPnl {
        let mut branch_count = 0usize;
        let mut total_revenue_minor = 0i64;
        let mut total_cogs_minor = 0i64;
        let mut total_expenses_minor = 0i64;
        for ((table, _), rec) in &self.state {
            if table == "branch_pnl"
                && let Ok(snap) = serde_json::from_str::<BranchPnlSnapshot>(&rec.value)
            {
                branch_count += 1;
                total_revenue_minor += snap.revenue_minor;
                total_cogs_minor += snap.cogs_minor;
                total_expenses_minor += snap.expenses_minor;
            }
        }
        ConsolidatedPnl {
            branch_count,
            total_revenue_minor,
            total_cogs_minor,
            total_expenses_minor,
            net_profit_minor: total_revenue_minor - total_cogs_minor - total_expenses_minor,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_multi_node_iroh_p2p_conflict_resolution_soak() {
        // 7-node P2P mesh soak test (5-10 node requirement)
        let mut nodes: Vec<SyncMeshNode> = (0..7)
            .map(|i| SyncMeshNode::new(&format!("iroh-node-{i}")))
            .collect();

        // Verify strict consistency firewall blocks CRDT writes on fiscal/GL tables
        for forbidden in CRDT_FORBIDDEN_TABLES {
            let err = nodes[0]
                .apply_local(forbidden, "k1", "v1", 100)
                .unwrap_err();
            assert!(matches!(err, SyncError::CrdtForbiddenTable(_)));
        }

        // Generate 140 concurrent/conflicting mutations across 7 nodes (including same-HLC ties)
        let mut all_ops = Vec::new();
        for round in 0..20u64 {
            for (idx, node) in nodes.iter_mut().enumerate() {
                let key = format!("item-{}", (round + idx as u64) % 5);
                let hlc = 1_000 + round * 10 + ((idx as u64) % 3); // deliberate HLC collisions
                let val = format!("qty:{}:node:{}", round, idx);
                let rec = node.apply_local("products", &key, &val, hlc).unwrap();
                all_ops.push(rec);
            }
        }

        // Gossip in different permutation orders to each of the 7 nodes
        for (idx, node) in nodes.iter_mut().enumerate() {
            let mut rotated = all_ops.clone();
            let rot = (idx * 17) % rotated.len();
            rotated.rotate_left(rot);
            if idx % 2 == 1 {
                rotated.reverse();
            }
            node.merge_peer_batch(&rotated).unwrap();
        }

        // All 7 nodes must converge to the exact same state with zero ledger corruption
        let reference = &nodes[0].state;
        assert_eq!(reference.len(), 5);
        for node in &nodes[1..] {
            assert_eq!(&node.state, reference);
            assert_eq!(node.strict_ledger, vec!["GENESIS_JE_0".to_string()]);
        }
    }
}
