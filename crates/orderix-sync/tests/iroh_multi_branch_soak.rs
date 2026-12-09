#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use orderix_iroh::{IrohEnvelope, OrderixIrohNode};
use orderix_sync::{BranchPnlSnapshot, CRDT_FORBIDDEN_TABLES, CrdtRecord, SyncError, SyncMeshNode};

fn current_rss_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb_str = rest.split_whitespace().next()?;
            return kb_str.parse::<u64>().ok();
        }
    }
    None
}

#[tokio::test]
async fn test_8_node_multi_branch_iroh_p2p_soak_zero_loss_bounded_ram() {
    let node_count = 8usize;
    let rounds = 15usize;
    let rss_before_kb = current_rss_kb().unwrap_or(0);

    let base_dir = std::env::temp_dir().join(format!(
        "orderix_iroh_soak_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis()
    ));
    std::fs::create_dir_all(&base_dir).unwrap();

    // 1. Bind 8 concurrent Iroh P2P branch nodes with accept loops
    let mut iroh_nodes = Vec::with_capacity(node_count);
    let mut mesh_states = Vec::with_capacity(node_count);
    let mut addrs = Vec::with_capacity(node_count);

    for i in 0..node_count {
        let key_path = base_dir.join(format!("branch_{i}.key"));
        let node = Arc::new(OrderixIrohNode::bind(&key_path).await.unwrap());
        let state = Arc::new(Mutex::new(SyncMeshNode::new(&format!("branch-{i}"))));

        let state_for_handler = Arc::clone(&state);
        Arc::clone(&node).spawn_accept_loop(move |env| {
            if env.action == "crdt_gossip"
                && let Ok(batch) = serde_json::from_value::<Vec<CrdtRecord>>(env.payload)
            {
                let mut guard = state_for_handler.lock().unwrap();
                return match guard.merge_peer_batch(&batch) {
                    Ok(()) => serde_json::json!({ "ok": true }),
                    Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
                };
            }
            serde_json::json!({ "ok": false, "error": "unknown action" })
        });

        addrs.push(node.endpoint.addr());
        iroh_nodes.push(node);
        mesh_states.push(state);
    }

    // 2. Verify strict consistency firewall blocks CRDT writes on fiscal/GL tables
    {
        let mut guard = mesh_states[0].lock().unwrap();
        for forbidden in CRDT_FORBIDDEN_TABLES {
            let err = guard.apply_local(forbidden, "k1", "v1", 100).unwrap_err();
            assert!(matches!(err, SyncError::CrdtForbiddenTable(_)));
        }
    }

    // 3. Concurrently push menus, stock transfers, and branch P&L snapshots across all 8 branches
    let mut tasks = Vec::with_capacity(node_count);
    for i in 0..node_count {
        let state = Arc::clone(&mesh_states[i]);
        let sender = Arc::clone(&iroh_nodes[i]);
        let peer_addrs = addrs.clone();
        tasks.push(tokio::spawn(async move {
            let mut local_ops = Vec::new();
            for r in 0..rounds {
                let mut guard = state.lock().unwrap();
                // Conflicting menu updates with deliberate HLC collisions
                let menu_key = format!("menu-item-{}", (i + r) % 10);
                let hlc = 10_000 + (r as u64) * 10 + ((i as u64) % 3);
                let menu_rec = guard
                    .apply_local(
                        "products",
                        &menu_key,
                        &format!("price:{}:b{}", 500 + r, i),
                        hlc,
                    )
                    .unwrap();
                local_ops.push(menu_rec);

                // Unique inter-branch stock transfers (must never be lost)
                let to_branch = (i + 1) % node_count;
                let xfer_key = format!("xfer-b{i}-to-b{to_branch}-r{r}");
                let xfer_rec = guard
                    .apply_local(
                        "stock_transfers",
                        &xfer_key,
                        &format!("sku:ESP-01,qty_micro:5000000,from:{i},to:{to_branch}"),
                        hlc + 1,
                    )
                    .unwrap();
                local_ops.push(xfer_rec);

                // Branch P&L snapshot (monotonically increasing per round)
                let snap = BranchPnlSnapshot {
                    branch_id: format!("branch-{i}"),
                    revenue_minor: ((i + 1) as i64) * 100_000 + (r as i64) * 1_000,
                    cogs_minor: ((i + 1) as i64) * 40_000,
                    expenses_minor: ((i + 1) as i64) * 20_000,
                };
                let pnl_rec = guard
                    .apply_local(
                        "branch_pnl",
                        &format!("branch-{i}"),
                        &serde_json::to_string(&snap).unwrap(),
                        20_000 + r as u64,
                    )
                    .unwrap();
                local_ops.push(pnl_rec);
            }

            // Gossip to all peers over real Iroh QUIC P2P streams (ring + cross-mesh)
            let env = IrohEnvelope {
                action: "crdt_gossip".to_string(),
                payload: serde_json::to_value(&local_ops).unwrap(),
                timestamp_ms: 99_000,
            };
            for (p_idx, peer_addr) in peer_addrs.into_iter().enumerate() {
                if p_idx == i {
                    continue;
                }
                let resp = sender.send_request_to_addr(peer_addr, &env).await.unwrap();
                assert_eq!(resp.get("ok").and_then(|v| v.as_bool()), Some(true));
            }
        }));
    }

    for t in tasks {
        t.await.unwrap();
    }

    // 4. Verify zero data loss, exact CRDT convergence, and exact consolidated P&L across all 8 nodes
    let expected_transfers = node_count * rounds;
    let expected_pnl_final_round = (rounds - 1) as i64;
    let expected_rev: i64 = (0..node_count)
        .map(|i| ((i + 1) as i64) * 100_000 + expected_pnl_final_round * 1_000)
        .sum();
    let expected_cogs: i64 = (0..node_count).map(|i| ((i + 1) as i64) * 40_000).sum();
    let expected_exp: i64 = (0..node_count).map(|i| ((i + 1) as i64) * 20_000).sum();

    let reference_state = mesh_states[0].lock().unwrap().state.clone();
    for state in &mesh_states {
        let guard = state.lock().unwrap();
        assert_eq!(guard.state, reference_state, "CRDT convergence mismatch");
        assert_eq!(guard.count_table_records("products"), 10);
        assert_eq!(
            guard.count_table_records("stock_transfers"),
            expected_transfers,
            "stock transfer data loss detected"
        );
        let pnl = guard.consolidate_pnl();
        assert_eq!(pnl.branch_count, node_count);
        assert_eq!(pnl.total_revenue_minor, expected_rev);
        assert_eq!(pnl.total_cogs_minor, expected_cogs);
        assert_eq!(pnl.total_expenses_minor, expected_exp);
        assert_eq!(
            pnl.net_profit_minor,
            expected_rev - expected_cogs - expected_exp
        );
    }

    // 5. Verify bounded RAM growth (< 64 MB RSS delta for 8 live Iroh QUIC endpoints)
    if let Some(rss_after_kb) = current_rss_kb()
        && rss_before_kb > 0
    {
        let delta_kb = rss_after_kb.saturating_sub(rss_before_kb);
        assert!(
            delta_kb < 65_536,
            "8-node Iroh soak RSS delta exceeded 64 MB: {delta_kb} KB"
        );
    }

    for node in iroh_nodes {
        node.endpoint.close().await;
    }
    let _ = std::fs::remove_dir_all(base_dir);
}
