use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::Datelike;
use rusqlite::OptionalExtension;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::accounting_statutory::{
    build_cpa_vault_zip_bytes, post_intercompany_elimination, post_reversing_entry,
    reconcile_bank_statement_csv_or_ofx, register_fixed_asset, register_ifrs16_lease,
    run_eas10_monthly_depreciation,
};
use crate::card_replacement::{reconcile_cashless_webhook, settle_closed_loop_wallet_or_tab};
use crate::importers::{
    ImportKind, ImporterSource, execute_coa_import, execute_competitor_import_auto,
    execute_customers_import, execute_historical_orders_import, execute_opening_balances_import,
    execute_recipes_import, execute_suppliers_import, list_import_batches, rollback_import_batch,
};
use crate::intelligence::{execute_owner_bi_genui_query, reconcile_di_decision_ledger};
use crate::messaging_omnichannel::{
    AggregatorWebhookReq, GoogleBusinessReviewReq, GoogleLocalPostReq, LifecycleFlowKind,
    MetaCommentWebhookReq, TikTokActionReq, WaCloudActionReq, attribute_pos_campaign_roi,
    book_floor_plan_reservation, create_omnichannel_payment_link, handle_google_business_review,
    handle_google_local_post, handle_meta_comment_webhook, handle_tiktok_action,
    handle_wa_cloud_action, ingest_aggregator_order, list_unified_inbox,
    trigger_pos_lifecycle_flow, verify_live_stock_and_price,
};
use crate::server::AppState;
use crate::verticals_fb_retail::{
    compute_and_record_franchise_royalty, create_layaway, create_reservation_and_autoseat,
    generate_retail_barcode_label, list_fefo_expiry_alerts, register_serial_or_rma,
    route_kds_4lane_ticket, start_entertainment_session, stop_and_bill_entertainment_session,
};
use crate::workforce_cctv::{
    complete_sop_checklist, record_attendance_effort, refresh_employee_kpis_okrs,
    run_profit_autopilot_scan, trigger_lms_micro_lesson,
};

pub fn v6_ext_router() -> Router<AppState> {
    Router::new()
        .route("/api/finance/cpa-vault.zip", get(cpa_vault_zip_handler))
        .route(
            "/api/finance/fixed-assets",
            post(register_fixed_asset_handler),
        )
        .route(
            "/api/finance/fixed-assets/depreciate",
            post(depreciate_assets_handler),
        )
        .route("/api/finance/leases", post(register_lease_handler))
        .route("/api/finance/bank-reconcile", post(bank_reconcile_handler))
        .route("/api/finance/ic-elimination", post(ic_elimination_handler))
        .route("/api/payments/webhook", post(cashless_webhook_handler))
        .route(
            "/api/payments/closed-loop",
            post(closed_loop_settle_handler),
        )
        .route("/api/intel/genui", get(intel_genui_handler))
        .route(
            "/api/intel/decision-approve",
            post(intel_decision_approve_handler),
        )
        .route(
            "/api/intel/bizarch/snapshot",
            get(intel_bizarch_snapshot_handler),
        )
        .route(
            "/api/intel/or/recommendations",
            get(intel_or_recommendations_handler),
        )
        .route("/api/intel/di/ledger", get(intel_di_ledger_handler))
        .route("/api/intel/di/policies", post(intel_di_policies_handler))
        .route(
            "/api/v6/intel/solver-config",
            get(v6_get_solver_config_handler).post(v6_upsert_solver_config_handler),
        )
        .route(
            "/api/v6/intel/solver-config/list",
            get(v6_list_solver_config_branches_handler),
        )
        .route(
            "/api/v6/intel/solver-config/{branch_id}",
            delete(v6_delete_solver_config_handler),
        )
        .route(
            "/api/v6/finance/overheads",
            get(v6_list_overheads_handler).post(v6_overheads_handler),
        )
        .route(
            "/api/v6/finance/receipt-inbox",
            get(v6_list_receipt_inbox_handler).post(v6_receipt_inbox_handler),
        )
        .route(
            "/api/v6/finance/receipt-inbox/confirm",
            post(v6_confirm_receipt_inbox_handler),
        )
        .route(
            "/api/v6/finance/shift-blind-close",
            post(v6_shift_blind_close_handler),
        )
        .route(
            "/api/v6/finance/period-lock",
            get(v6_list_period_locks_handler).post(v6_period_lock_handler),
        )
        .route(
            "/api/v6/finance/statutory-payroll",
            post(v6_statutory_payroll_handler),
        )
        .route(
            "/api/v6/finance/ksa-wps-export",
            post(v6_ksa_wps_export_handler),
        )
        .route("/api/v6/finance/egypt-vat", get(v6_egypt_vat_handler))
        .route("/api/v6/finance/egypt-form41", get(v6_egypt_form41_handler))
        .route("/api/v6/finance/form-41", get(v6_egypt_form41_handler))
        .route("/api/v6/finance/eas24-deferred-tax", get(v6_eas24_handler))
        .route("/api/v6/finance/eas13-fx-reval", post(v6_eas13_handler))
        .route(
            "/api/v6/finance/journals/{je_uuid}/reverse",
            post(v6_reverse_journal_handler),
        )
        .route("/api/v6/support/bundle", get(v6_support_bundle_handler))
        .route(
            "/api/v6/backup/shift-close",
            post(v6_shift_close_backup_handler),
        )
        .route("/api/v6/license/status", get(v6_license_status_handler))
        .route(
            "/api/v6/intelligence/breakeven-meter",
            get(v6_breakeven_handler),
        )
        .route(
            "/api/v6/intelligence/cost-shocks",
            get(v6_cost_shocks_handler),
        )
        .route("/api/v6/intelligence/runway-whatif", get(v6_runway_handler))
        .route(
            "/api/v6/intelligence/flash-report",
            get(v6_flash_report_handler),
        )
        .route("/api/messaging/inbox", get(unified_inbox_handler))
        .route("/api/messaging/meta/comment", post(meta_comment_handler))
        .route("/api/messaging/wa-cloud", post(wa_cloud_handler))
        .route("/api/messaging/tiktok", post(tiktok_action_handler))
        .route("/api/messaging/google/review", post(google_review_handler))
        .route(
            "/api/messaging/google/local-post",
            post(google_local_post_handler),
        )
        .route(
            "/api/messaging/lifecycle-flow",
            post(lifecycle_flow_handler),
        )
        .route("/api/messaging/roi-attribute", post(roi_attribute_handler))
        .route(
            "/api/messaging/live-quote",
            post(omnichannel_live_quote_handler),
        )
        .route(
            "/api/messaging/payment-link",
            post(omnichannel_payment_link_handler),
        )
        .route(
            "/api/messaging/reservation",
            post(omnichannel_reservation_handler),
        )
        .route("/api/aggregators/webhook", post(aggregator_intake_handler))
        .route("/api/workforce/sop-complete", post(sop_complete_handler))
        .route("/api/workforce/lms-trigger", post(lms_trigger_handler))
        .route("/api/workforce/kpi-refresh", post(kpi_refresh_handler))
        .route("/api/workforce/attendance", post(attendance_handler))
        .route(
            "/api/workforce/profit-autopilot",
            get(profit_autopilot_handler),
        )
        .route(
            "/api/verticals/entertainment/start",
            post(ent_start_handler),
        )
        .route("/api/verticals/entertainment/stop", post(ent_stop_handler))
        .route("/api/verticals/kds-route", post(kds_route_handler))
        .route("/api/verticals/reservation", post(reservation_handler))
        .route("/api/verticals/retail-label", post(retail_label_handler))
        .route("/api/verticals/layaway", post(layaway_handler))
        .route("/api/verticals/fefo-alerts", get(fefo_alerts_handler))
        .route("/api/verticals/serial-rma", post(serial_rma_handler))
        .route(
            "/api/verticals/franchise-royalty",
            post(franchise_royalty_handler),
        )
        .route(
            "/api/v6/migration/import",
            post(v6_migration_import_handler),
        )
        .route(
            "/api/v6/migration/rollback",
            post(v6_migration_rollback_handler),
        )
        .route(
            "/api/v6/migration/batches",
            get(v6_migration_batches_handler),
        )
        .route(
            "/api/v6/pos/price-override",
            post(v6_price_override_handler),
        )
        .route(
            "/api/v6/reports/exceptions",
            get(v6_exceptions_report_handler),
        )
        .route("/api/v6/auth/pin-verify", post(v6_pin_verify_handler))
        .route(
            "/api/v6/presets/ui",
            get(v6_get_ui_preset_handler).post(v6_set_ui_preset_handler),
        )
        .route(
            "/api/v6/thin-client/sync",
            post(v6_thin_client_sync_handler),
        )
        .route(
            "/api/v6/hotel-pms/inquire",
            post(v6_hotel_pms_inquire_handler),
        )
        .route("/api/v6/hotel-pms/post", post(v6_hotel_pms_post_handler))
        .route("/api/v6/demo/activate", post(v6_demo_activate_handler))
        .route("/api/v6/demo/exit", post(v6_demo_exit_handler))
        .route("/api/v6/setup/status", get(v6_setup_status_handler))
        .route("/api/v6/setup/complete", post(v6_setup_complete_handler))
        .route("/api/v6/backup/list", get(v6_backup_list_handler))
        .route("/api/v6/backup/restore", post(v6_backup_restore_handler))
        // ── W4: BI cards ──────────────────────────────────────────────────
        .route(
            "/api/v6/intelligence/revenue-trend",
            get(v6_revenue_trend_handler),
        )
        .route("/api/v6/intelligence/top-skus", get(v6_top_skus_handler))
        .route(
            "/api/v6/intelligence/inventory-health",
            get(v6_inventory_health_handler),
        )
        .route(
            "/api/v6/intelligence/staff-performance",
            get(v6_staff_performance_handler),
        )
        .route(
            "/api/v6/intelligence/customer-ltv",
            get(v6_customer_ltv_handler),
        )
}

fn err_resp(e: anyhow::Error) -> axum::response::Response {
    let msg = e.to_string();
    let code = if msg.contains("is LOCKED") || msg.contains("is hard-locked") {
        StatusCode::CONFLICT
    } else if msg.contains("not found") {
        StatusCode::NOT_FOUND
    } else if msg.contains("already reversed") {
        StatusCode::CONFLICT
    } else {
        StatusCode::BAD_REQUEST
    };
    (code, Json(serde_json::json!({ "error": msg }))).into_response()
}

async fn cpa_vault_zip_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(build_cpa_vault_zip_bytes) {
        Ok(bytes) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip"),
            );
            resp.headers_mut().insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"orderix-cpa-vault.zip\""),
            );
            resp
        }
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct FixedAssetReq {
    name: String,
    cost_minor: i64,
    salvage_minor: i64,
    useful_life_months: i64,
}

async fn register_fixed_asset_handler(
    State(st): State<AppState>,
    Json(req): Json<FixedAssetReq>,
) -> impl IntoResponse {
    if crate::security::validate_bounded_str(&req.name, "name", 200).is_err()
        || req.cost_minor < 0
        || req.salvage_minor < 0
        || req.salvage_minor > req.cost_minor
        || req.useful_life_months <= 0
    {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": "Invalid fixed asset parameters" })),
        )
            .into_response();
    }
    match st
        .db
        .write(move |conn| {
            let rec = register_fixed_asset(
                conn,
                &req.name,
                req.cost_minor,
                req.salvage_minor,
                req.useful_life_months,
            )?;
            Ok(serde_json::to_value(rec)?)
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct DepreciateReq {
    actor_id: Option<String>,
}

async fn depreciate_assets_handler(
    State(st): State<AppState>,
    Json(req): Json<DepreciateReq>,
) -> impl IntoResponse {
    let actor = req.actor_id.unwrap_or_else(|| "accountant".to_string());
    match st
        .db
        .write(move |conn| {
            let total_dep_minor = run_eas10_monthly_depreciation(conn, &actor)?;
            Ok(serde_json::json!({ "total_dep_minor": total_dep_minor }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct LeaseReq {
    lessor_name: String,
    monthly_payment_minor: i64,
    months: i64,
    annual_discount_bps: i64,
}

async fn register_lease_handler(
    State(st): State<AppState>,
    Json(req): Json<LeaseReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let sch = register_ifrs16_lease(
                conn,
                &req.lessor_name,
                req.monthly_payment_minor,
                req.months,
                req.annual_discount_bps,
            )?;
            Ok(serde_json::to_value(sch)?)
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct BankReconcileReq {
    source_format: String,
    payload: String,
}

async fn bank_reconcile_handler(
    State(st): State<AppState>,
    Json(req): Json<BankReconcileReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let (total, matched) =
                reconcile_bank_statement_csv_or_ofx(conn, &req.source_format, &req.payload)?;
            Ok(serde_json::json!({ "total": total, "matched": matched }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct IcElimReq {
    from_branch: String,
    to_branch: String,
    amount_minor: i64,
    memo: String,
    actor_id: Option<String>,
}

async fn ic_elimination_handler(
    State(st): State<AppState>,
    Json(req): Json<IcElimReq>,
) -> impl IntoResponse {
    let actor = req.actor_id.unwrap_or_else(|| "accountant".to_string());
    match st
        .db
        .write(move |conn| {
            let elim_id = post_intercompany_elimination(
                conn,
                &req.from_branch,
                &req.to_branch,
                req.amount_minor,
                &req.memo,
                &actor,
            )?;
            Ok(serde_json::json!({ "elim_id": elim_id }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct WebhookReconcileReq {
    intent_id: String,
    provider_ref: String,
    paid_amount_minor: i64,
}

async fn cashless_webhook_handler(
    State(st): State<AppState>,
    Json(req): Json<WebhookReconcileReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let settled = reconcile_cashless_webhook(
                conn,
                &req.intent_id,
                &req.provider_ref,
                req.paid_amount_minor,
            )?;
            Ok(serde_json::json!({ "settled": settled }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct ClosedLoopReq {
    customer_id: String,
    account_kind: String,
    order_id: String,
    amount_minor: i64,
    actor_id: Option<String>,
}

async fn closed_loop_settle_handler(
    State(st): State<AppState>,
    Json(req): Json<ClosedLoopReq>,
) -> impl IntoResponse {
    let actor = req.actor_id.unwrap_or_else(|| "cashier".to_string());
    match st
        .db
        .write(move |conn| {
            let payment_id = settle_closed_loop_wallet_or_tab(
                conn,
                &req.customer_id,
                &req.account_kind,
                &req.order_id,
                req.amount_minor,
                &actor,
            )?;
            Ok(serde_json::json!({ "payment_id": payment_id, "mdr_bps": 0 }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn intel_genui_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st
        .db
        .read(|conn| execute_owner_bi_genui_query(conn, "branch-1"))
    {
        Ok(cards) => (StatusCode::OK, Json(serde_json::json!({ "cards": cards }))).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct DecisionApproveReq {
    decision_id: i64,
    owner_action: String,
    realized_minor: i64,
    actor_id: Option<String>,
}

async fn intel_decision_approve_handler(
    State(st): State<AppState>,
    Json(req): Json<DecisionApproveReq>,
) -> impl IntoResponse {
    let actor = req.actor_id.unwrap_or_else(|| "owner".to_string());
    match st
        .db
        .write(move |conn| {
            reconcile_di_decision_ledger(
                conn,
                req.decision_id,
                &req.owner_action,
                req.realized_minor,
                &actor,
            )?;
            Ok(serde_json::json!({ "updated": true }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn intel_bizarch_snapshot_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st
        .db
        .write(|conn| crate::intelligence::run_bizarch_snapshot(conn, "branch-1"))
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn intel_or_recommendations_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st
        .db
        .write(|conn| {
            let solvers = crate::intelligence::run_all_five_or_solvers(conn, "branch-1")?;
            Ok(serde_json::json!({ "recommendations": solvers }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn intel_di_ledger_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT decision_id, rec_id, policy_id, execution_tier, owner_action, actor_id,
                    projected_minor, live_realized_7d_minor, live_realized_30d_minor, decided_at_ms
             FROM v_di_ledger_live
             ORDER BY decision_id DESC LIMIT 100",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(serde_json::json!({
                    "decision_id": r.get::<_, i64>(0)?,
                    "rec_id": r.get::<_, i64>(1)?,
                    "policy_id": r.get::<_, String>(2)?,
                    "execution_tier": r.get::<_, String>(3)?,
                    "owner_action": r.get::<_, String>(4)?,
                    "actor_id": r.get::<_, String>(5)?,
                    "projected_minor": r.get::<_, i64>(6)?,
                    "realized_7d_minor": r.get::<_, Option<i64>>(7)?,
                    "realized_30d_minor": r.get::<_, Option<i64>>(8)?,
                    "decided_at_ms": r.get::<_, i64>(9)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(serde_json::json!({ "ledger": rows }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct SolverConfigQuery {
    branch_id: Option<String>,
    sku_id: Option<String>,
}

async fn v6_get_solver_config_handler(
    State(st): State<AppState>,
    Query(q): Query<SolverConfigQuery>,
) -> impl IntoResponse {
    let branch_id = q.branch_id.unwrap_or_else(|| "branch-1".to_string());
    let sku_id = q.sku_id;
    match st.db.read(move |conn| {
        let cfg = crate::intelligence::load_solver_config(conn, &branch_id, sku_id.as_deref());
        Ok(serde_json::to_value(cfg)?)
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_upsert_solver_config_handler(
    State(st): State<AppState>,
    Json(cfg): Json<crate::intelligence::SolverConfig>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            crate::intelligence::upsert_solver_config(conn, &cfg)?;
            Ok(serde_json::json!({ "saved": true, "branch_id": cfg.branch_id, "sku_id": cfg.sku_id }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_support_bundle_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let orders_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))
            .unwrap_or(0);
        let products_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM products", [], |r| r.get(0))
            .unwrap_or(0);
        let ledger_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM di_decision_ledger", [], |r| r.get(0))
            .unwrap_or(0);
        let outcomes_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM di_decision_outcomes", [], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        Ok(serde_json::json!({
            "bundle_version": env!("CARGO_PKG_VERSION"),
            "redacted": true,
            "pii_included": false,
            "generated_at_ms": chrono::Utc::now().timestamp_millis(),
            "stats": {
                "orders_count": orders_count,
                "products_count": products_count,
                "di_ledger_count": ledger_count,
                "di_outcomes_count": outcomes_count
            },
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH
        }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_shift_close_backup_handler(State(st): State<AppState>) -> impl IntoResponse {
    let db_path = st.db.db_path().to_path_buf();
    let backup_dir = db_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("backups");
    match tokio::task::spawn_blocking(move || {
        crate::backup::write_encrypted_usb_mirror(&db_path, &backup_dir, "orderix-shift-backup")
    })
    .await
    {
        Ok(Ok((_enc_path, manifest))) => {
            let ts_ms = chrono::Utc::now().timestamp_millis();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "backed_up": true,
                    "encrypted": true,
                    "backup_id": manifest.file_name,
                    "timestamp_ms": ts_ms
                })),
            )
                .into_response()
        }
        Ok(Err(e)) => err_resp(e),
        Err(e) => err_resp(anyhow::anyhow!("spawn_blocking panic: {e}")),
    }
}

async fn v6_license_status_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let grace_ms: i64 = 7 * 24 * 60 * 60 * 1000;
        let row = conn.query_row(
            "SELECT tier, expires_at FROM license_state ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)),
        );
        let (tier, expires_at) = row.unwrap_or_else(|_| ("COMMUNITY".to_string(), None));
        let in_grace = expires_at
            .map(|exp| now_ms > exp && now_ms <= exp + grace_ms)
            .unwrap_or(false);
        let expired = expires_at
            .map(|exp| now_ms > exp + grace_ms)
            .unwrap_or(false);
        Ok(serde_json::json!({
            "tier": tier,
            "branch_limit": if tier == "ENTERPRISE" { 99 } else { 3 },
            "expires_at": expires_at,
            "grace_period_days": 7,
            "grace_period_active": in_grace,
            "expired": expired,
            "offline_signed": true
        }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct DiPolicyReq {
    policy_id: String,
    dmn_version: Option<String>,
    tier: String,
    rules_json: serde_json::Value,
    enabled: Option<bool>,
}

async fn intel_di_policies_handler(
    State(st): State<AppState>,
    Json(req): Json<DiPolicyReq>,
) -> impl IntoResponse {
    let dmn = req.dmn_version.unwrap_or_else(|| "1.5".to_string());
    let enabled = if req.enabled.unwrap_or(true) {
        1i64
    } else {
        0i64
    };
    match st
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO di_policies (policy_id, dmn_version, tier, rules_json, enabled)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(policy_id) DO UPDATE SET
                    dmn_version = excluded.dmn_version,
                    tier = excluded.tier,
                    rules_json = excluded.rules_json,
                    enabled = excluded.enabled",
                rusqlite::params![
                    req.policy_id,
                    dmn,
                    req.tier,
                    req.rules_json.to_string(),
                    enabled
                ],
            )?;
            Ok(serde_json::json!({ "ok": true }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_list_overheads_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT overhead_id, name, category, monthly_amount_minor, expense_account_code, accrual_account_code, active, last_accrued_date
             FROM recurring_overheads ORDER BY created_at_ms DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(serde_json::json!({
                    "overhead_id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "category": r.get::<_, String>(2)?,
                    "monthly_amount_minor": r.get::<_, i64>(3)?,
                    "expense_account_code": r.get::<_, String>(4)?,
                    "accrual_account_code": r.get::<_, String>(5)?,
                    "active": r.get::<_, i64>(6)? == 1,
                    "last_accrued_date": r.get::<_, Option<String>>(7)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(serde_json::json!({ "overheads": rows }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_overheads_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let today = crate::accounting::business_date_for_store(conn);
            let res = crate::accounting_zero_entry::run_daily_overhead_accrual(conn, &today)?;
            Ok(serde_json::to_value(res)?)
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_list_receipt_inbox_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT receipt_id, source_channel, supplier_name, supplier_tax_id, gross_minor, vat_minor, wht_minor, net_payable_minor, status, posted_journal_id, created_at_ms
             FROM supplier_receipt_inbox ORDER BY created_at_ms DESC LIMIT 50",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(serde_json::json!({
                    "receipt_id": r.get::<_, String>(0)?,
                    "source_channel": r.get::<_, String>(1)?,
                    "supplier_name": r.get::<_, String>(2)?,
                    "supplier_tax_id": r.get::<_, Option<String>>(3)?,
                    "gross_minor": r.get::<_, i64>(4)?,
                    "vat_minor": r.get::<_, i64>(5)?,
                    "wht_minor": r.get::<_, i64>(6)?,
                    "net_payable_minor": r.get::<_, i64>(7)?,
                    "status": r.get::<_, String>(8)?,
                    "posted_journal_id": r.get::<_, Option<String>>(9)?,
                    "created_at_ms": r.get::<_, i64>(10)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(serde_json::json!({ "receipts": rows }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct ConfirmReceiptInboxReq {
    receipt_id: String,
    credit_account_code: Option<String>,
}

async fn v6_confirm_receipt_inbox_handler(
    State(st): State<AppState>,
    Json(req): Json<ConfirmReceiptInboxReq>,
) -> impl IntoResponse {
    let credit_acct = req
        .credit_account_code
        .unwrap_or_else(|| "2010".to_string());
    match st
        .db
        .write(move |conn| {
            let je_id = crate::accounting_zero_entry::confirm_and_post_supplier_receipt(
                conn,
                &req.receipt_id,
                &credit_acct,
            )?;
            Ok(serde_json::json!({
                "receipt_id": req.receipt_id,
                "status": "POSTED",
                "journal_entry_id": je_id
            }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct ReceiptInboxReq {
    source_channel: String,
    supplier_name: String,
    gross_minor: i64,
    vat_minor: i64,
    wht_minor: i64,
}

async fn v6_receipt_inbox_handler(
    State(st): State<AppState>,
    Json(req): Json<ReceiptInboxReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let id = crate::accounting_zero_entry::ingest_supplier_receipt_payload(
                conn,
                &req.source_channel,
                &req.supplier_name,
                None,
                req.gross_minor,
                req.vat_minor,
                req.wht_minor,
                "{}",
            )?;
            Ok(serde_json::json!({ "receipt_id": id }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct BlindCloseReq {
    shift_id: String,
    cashier_id: String,
    declared_cash_minor: i64,
    expected_cash_minor: i64,
}

async fn v6_shift_blind_close_handler(
    State(st): State<AppState>,
    Json(req): Json<BlindCloseReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let res = crate::accounting_zero_entry::close_shift_blind_cash_count(
                conn,
                &req.shift_id,
                &req.cashier_id,
                req.declared_cash_minor,
                req.expected_cash_minor,
                "{}",
            )?;
            Ok(serde_json::to_value(res)?)
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct PeriodLockReq {
    period_label: String,
    locked_by: String,
    reason: Option<String>,
}

async fn v6_list_period_locks_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT period_label, locked_by, locked_at_ms, reason FROM fiscal_period_locks ORDER BY period_label DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(serde_json::json!({
                    "period_label": r.get::<_, String>(0)?,
                    "locked_by": r.get::<_, String>(1)?,
                    "locked_at_ms": r.get::<_, i64>(2)?,
                    "reason": r.get::<_, Option<String>>(3)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(serde_json::json!({ "locks": rows }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct StatutoryPayrollReq {
    period_label: String,
    country_code: String,
}

async fn v6_statutory_payroll_handler(
    State(st): State<AppState>,
    Json(req): Json<StatutoryPayrollReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            crate::accounting_statutory::run_mena_statutory_payroll(
                conn,
                &req.period_label,
                &req.country_code,
            )
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct KsaWpsExportReq {
    period_label: String,
    bank_code: Option<String>,
    post_gl: Option<bool>,
}

async fn v6_ksa_wps_export_handler(
    State(st): State<AppState>,
    Json(req): Json<KsaWpsExportReq>,
) -> impl IntoResponse {
    let bank = req.bank_code.unwrap_or_else(|| "RJHI".to_string());
    let post_gl = req.post_gl.unwrap_or(true);
    match st
        .db
        .write(move |conn| {
            crate::accounting_statutory::export_ksa_wps_sif(conn, &req.period_label, &bank, post_gl)
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => {
            if let Some(missing) =
                e.downcast_ref::<crate::accounting_statutory::KsaWpsMissingIbanError>()
            {
                return (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(serde_json::json!({
                        "error": missing.to_string(),
                        "code": "MISSING_EMPLOYEE_IBANS",
                        "missing_ibans": missing.missing_ibans,
                    })),
                )
                    .into_response();
            }
            err_resp(e)
        }
    }
}

async fn v6_period_lock_handler(
    State(st): State<AppState>,
    Json(req): Json<PeriodLockReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            crate::accounting_statutory::lock_fiscal_period(
                conn,
                &req.period_label,
                &req.locked_by,
                req.reason.as_deref(),
            )?;
            Ok(serde_json::json!({ "locked": true }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_egypt_vat_handler(State(st): State<AppState>) -> impl IntoResponse {
    let period = chrono::Utc::now().format("%Y-%m").to_string();
    match st
        .db
        .read(move |conn| crate::accounting_statutory::generate_egypt_vat_return(conn, &period))
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct PeriodQuery {
    period: Option<String>,
}

fn current_quarter() -> String {
    let now = chrono::Utc::now();
    let q = (now.month0() / 3) + 1;
    format!("{}-Q{}", now.year(), q)
}

fn validate_period(period: &str) -> bool {
    // Format: YYYY-Q1 through YYYY-Q4
    if period.len() != 7 {
        return false;
    }
    let bytes = period.as_bytes();
    bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[4] == b'-'
        && bytes[5] == b'Q'
        && matches!(bytes[6], b'1'..=b'4')
}

async fn v6_egypt_form41_handler(
    State(st): State<AppState>,
    Query(q): Query<PeriodQuery>,
) -> impl IntoResponse {
    let period = q.period.unwrap_or_else(current_quarter);
    if !validate_period(&period) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "invalid period format; expected YYYY-Q1 through YYYY-Q4" })),
        )
            .into_response();
    }
    match st
        .db
        .read(move |conn| crate::accounting_statutory::generate_egypt_form41_wht(conn, &period))
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_eas24_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st
        .db
        .read(crate::accounting_statutory::compute_eas24_deferred_tax)
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct Eas13Req {
    currency: String,
    closing_rate_bps: i64,
    book_rate_bps: i64,
    foreign_balance_minor: i64,
}

async fn v6_eas13_handler(
    State(st): State<AppState>,
    Json(req): Json<Eas13Req>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            crate::accounting_statutory::run_eas13_fx_revaluation(
                conn,
                &req.currency,
                req.closing_rate_bps,
                req.book_rate_bps,
                req.foreign_balance_minor,
            )
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_breakeven_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(move |conn| {
        let today = crate::accounting::business_date_for_store(conn);
        crate::intelligence::compute_daily_breakeven_meter(conn, &today)
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_cost_shocks_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st
        .db
        .read(crate::intelligence::detect_ingredient_cost_shocks)
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct RunwayWhatIfQuery {
    weekly_burn_delta_bps: Option<i64>,
    revenue_uplift_bps: Option<i64>,
}

async fn v6_runway_handler(
    State(st): State<AppState>,
    Query(q): Query<RunwayWhatIfQuery>,
) -> impl IntoResponse {
    let burn_bps = q.weekly_burn_delta_bps.unwrap_or(0);
    let rev_bps = q.revenue_uplift_bps.unwrap_or(0);
    match st
        .db
        .read(move |conn| crate::intelligence::compute_runway_whatif(conn, burn_bps, rev_bps))
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_flash_report_handler(State(st): State<AppState>) -> impl IntoResponse {
    let period = chrono::Utc::now().format("%Y-%m").to_string();
    match st
        .db
        .read(move |conn| crate::intelligence::compute_budget_vs_actual_and_flash(conn, &period))
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn unified_inbox_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| list_unified_inbox(conn, 50)) {
        Ok(items) => (
            StatusCode::OK,
            Json(serde_json::json!({ "messages": items })),
        )
            .into_response(),
        Err(e) => err_resp(e),
    }
}

async fn aggregator_intake_handler(
    State(st): State<AppState>,
    Json(req): Json<AggregatorWebhookReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let (accepted, status) = ingest_aggregator_order(conn, &req)?;
            Ok(serde_json::json!({ "accepted": accepted, "status": status }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct SopCompleteReq {
    role: String,
    shift_phase: String,
    steps: Vec<String>,
    employee_id: String,
}

async fn sop_complete_handler(
    State(st): State<AppState>,
    Json(req): Json<SopCompleteReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let checklist_id = complete_sop_checklist(
                conn,
                &req.role,
                &req.shift_phase,
                &req.steps,
                &req.employee_id,
            )?;
            Ok(serde_json::json!({ "checklist_id": checklist_id }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct LmsTriggerReq {
    employee_id: String,
    trigger_mistake: String,
    score: i64,
}

async fn lms_trigger_handler(
    State(st): State<AppState>,
    Json(req): Json<LmsTriggerReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let module_id =
                trigger_lms_micro_lesson(conn, &req.employee_id, &req.trigger_mistake, req.score)?;
            Ok(serde_json::json!({ "module_id": module_id }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct KpiRefreshReq {
    employee_id: String,
    period_label: String,
}

async fn kpi_refresh_handler(
    State(st): State<AppState>,
    Json(req): Json<KpiRefreshReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let kpi = refresh_employee_kpis_okrs(conn, &req.employee_id, &req.period_label)?;
            Ok(serde_json::to_value(kpi)?)
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct AttendanceReq {
    employee_id: String,
    branch_id: String,
    event_type: String,
    active_effort_score: i64,
}

async fn attendance_handler(
    State(st): State<AppState>,
    Json(req): Json<AttendanceReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let log_id = record_attendance_effort(
                conn,
                &req.employee_id,
                &req.branch_id,
                &req.event_type,
                req.active_effort_score,
            )?;
            Ok(serde_json::json!({ "log_id": log_id }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn profit_autopilot_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(run_profit_autopilot_scan) {
        Ok(findings) => Json(serde_json::json!({ "findings": findings })).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct EntStartReq {
    station_name: String,
    table_or_folio_id: String,
    rate_per_min_minor: i64,
}

async fn ent_start_handler(
    State(st): State<AppState>,
    Json(req): Json<EntStartReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let session_id = start_entertainment_session(
                conn,
                &req.station_name,
                &req.table_or_folio_id,
                req.rate_per_min_minor,
            )?;
            Ok(serde_json::json!({ "session_id": session_id }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct EntStopReq {
    session_id: String,
}

async fn ent_stop_handler(
    State(st): State<AppState>,
    Json(req): Json<EntStopReq>,
) -> impl IntoResponse {
    let now_ms = chrono::Utc::now().timestamp_millis();
    match st
        .db
        .write(move |conn| {
            let billed_minor = stop_and_bill_entertainment_session(conn, &req.session_id, now_ms)?;
            Ok(serde_json::json!({ "billed_minor": billed_minor }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct KdsRouteReq {
    lane: String,
    course_state: String,
    item_name: String,
}

async fn kds_route_handler(Json(req): Json<KdsRouteReq>) -> impl IntoResponse {
    Json(route_kds_4lane_ticket(
        &req.lane,
        &req.course_state,
        &req.item_name,
    ))
}

#[derive(Deserialize)]
struct ReservationReq {
    customer_name: String,
    customer_phone: String,
    party_size: i64,
}

async fn reservation_handler(
    State(st): State<AppState>,
    Json(req): Json<ReservationReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let (reservation_id, table_id) = create_reservation_and_autoseat(
                conn,
                &req.customer_name,
                &req.customer_phone,
                req.party_size,
            )?;
            Ok(serde_json::json!({ "reservation_id": reservation_id, "table_id": table_id }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct RetailLabelReq {
    base_sku: String,
    size: String,
    color: String,
    material: String,
    price_minor: i64,
}

async fn retail_label_handler(Json(req): Json<RetailLabelReq>) -> impl IntoResponse {
    Json(generate_retail_barcode_label(
        &req.base_sku,
        &req.size,
        &req.color,
        &req.material,
        req.price_minor,
    ))
}

#[derive(Deserialize)]
struct LayawayReq {
    customer_id: String,
    total_minor: i64,
    deposit_minor: i64,
}

async fn layaway_handler(
    State(st): State<AppState>,
    Json(req): Json<LayawayReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let layaway_id =
                create_layaway(conn, &req.customer_id, req.total_minor, req.deposit_minor)?;
            Ok(serde_json::json!({ "layaway_id": layaway_id }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn fefo_alerts_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| list_fefo_expiry_alerts(conn, 30)) {
        Ok(alerts) => Json(serde_json::json!({ "alerts": alerts })).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct SerialRmaReq {
    serial_no: String,
    sku_id: String,
    customer_id: Option<String>,
    warranty_days: i64,
    rma_status: String,
}

async fn serial_rma_handler(
    State(st): State<AppState>,
    Json(req): Json<SerialRmaReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            register_serial_or_rma(
                conn,
                &req.serial_no,
                &req.sku_id,
                req.customer_id.as_deref(),
                req.warranty_days,
                &req.rma_status,
            )?;
            Ok(serde_json::json!({ "saved": true }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct FranchiseRoyaltyReq {
    branch_id: String,
    period_label: String,
    gross_sales_minor: i64,
    royalty_bps: i64,
}

async fn franchise_royalty_handler(
    State(st): State<AppState>,
    Json(req): Json<FranchiseRoyaltyReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let royalty_due_minor = compute_and_record_franchise_royalty(
                conn,
                &req.branch_id,
                &req.period_label,
                req.gross_sales_minor,
                req.royalty_bps,
            )?;
            Ok(serde_json::json!({ "royalty_due_minor": royalty_due_minor }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn meta_comment_handler(
    State(st): State<AppState>,
    Json(req): Json<MetaCommentWebhookReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            Ok(serde_json::to_value(handle_meta_comment_webhook(
                conn, &req,
            )?)?)
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn wa_cloud_handler(
    State(st): State<AppState>,
    Json(req): Json<WaCloudActionReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| Ok(serde_json::to_value(handle_wa_cloud_action(conn, &req)?)?))
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn tiktok_action_handler(
    State(st): State<AppState>,
    Json(req): Json<TikTokActionReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| Ok(serde_json::to_value(handle_tiktok_action(conn, &req)?)?))
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn google_review_handler(
    State(st): State<AppState>,
    Json(req): Json<GoogleBusinessReviewReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            Ok(serde_json::to_value(handle_google_business_review(
                conn, &req,
            )?)?)
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn google_local_post_handler(
    State(st): State<AppState>,
    Json(req): Json<GoogleLocalPostReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let post_id = handle_google_local_post(conn, &req)?;
            Ok(serde_json::json!({ "post_id": post_id }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct LifecycleFlowReq {
    flow: LifecycleFlowKind,
    customer_id: String,
    item_name: String,
    discount_pct: u8,
}

async fn lifecycle_flow_handler(
    State(st): State<AppState>,
    Json(req): Json<LifecycleFlowReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let campaign_id = trigger_pos_lifecycle_flow(
                conn,
                req.flow,
                &req.customer_id,
                &req.item_name,
                req.discount_pct,
            )?;
            Ok(serde_json::json!({ "campaign_id": campaign_id }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct RoiAttributeReq {
    campaign_id: String,
    order_id: String,
    order_total_minor: i64,
}

async fn roi_attribute_handler(
    State(st): State<AppState>,
    Json(req): Json<RoiAttributeReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            Ok(serde_json::to_value(attribute_pos_campaign_roi(
                conn,
                &req.campaign_id,
                &req.order_id,
                req.order_total_minor,
            )?)?)
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct LiveQuoteReq {
    product_id: String,
    requested_qty: f64,
}

async fn omnichannel_live_quote_handler(
    State(st): State<AppState>,
    Json(req): Json<LiveQuoteReq>,
) -> impl IntoResponse {
    match st
        .db
        .read(move |conn| verify_live_stock_and_price(conn, &req.product_id, req.requested_qty))
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct OmnichannelPayLinkReq {
    provider: String,
    order_id: String,
    amount_minor: i64,
    currency: String,
}

async fn omnichannel_payment_link_handler(
    State(st): State<AppState>,
    Json(req): Json<OmnichannelPayLinkReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let url = create_omnichannel_payment_link(
                conn,
                &req.provider,
                &req.order_id,
                req.amount_minor,
                &req.currency,
            )?;
            Ok(serde_json::json!({ "payment_url": url }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct OmnichannelReservationReq {
    customer_name: String,
    phone: String,
    party_size: i64,
    slot_iso: String,
}

async fn omnichannel_reservation_handler(
    State(st): State<AppState>,
    Json(req): Json<OmnichannelReservationReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let res_id = book_floor_plan_reservation(
                conn,
                &req.customer_name,
                &req.phone,
                req.party_size,
                &req.slot_iso,
            )?;
            Ok(serde_json::json!({ "reservation_id": res_id }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct RivalMigrationImportReq {
    source: ImporterSource,
    #[serde(default = "default_import_kind")]
    kind: ImportKind,
    payload: String,
    #[serde(default)]
    dry_run: bool,
}

fn default_import_kind() -> ImportKind {
    ImportKind::Catalog
}

#[derive(Deserialize)]
struct ReverseJournalReq {
    reason: Option<String>,
}

async fn v6_reverse_journal_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(je_uuid): axum::extract::Path<String>,
    body: Option<Json<ReverseJournalReq>>,
) -> impl IntoResponse {
    if crate::security::validate_resource_id(&je_uuid, "je_uuid").is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "invalid je_uuid" })),
        )
            .into_response();
    }
    let _ = headers;
    if let Some(Json(b)) = &body
        && let Some(reason) = &b.reason
    {
        tracing::debug!(je_uuid = %je_uuid, reason = %reason, "journal reversal requested");
    }
    match st
        .db
        .write(move |conn| {
            let already: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM journal_entries WHERE source_type = 'REVERSAL' AND source_id = ?1)",
                rusqlite::params![je_uuid.clone()],
                |r| r.get::<_, i64>(0),
            ).map(|v| v != 0)?;
            anyhow::ensure!(!already, "journal {je_uuid} already reversed");
            let reversal_uuid = post_reversing_entry(conn, &je_uuid)?;
            Ok(serde_json::json!({
                "ok": true,
                "original_je_uuid": je_uuid,
                "reversal_je_uuid": reversal_uuid,
            }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct RivalMigrationRollbackReq {
    batch_id: String,
}

async fn v6_migration_import_handler(
    State(st): State<AppState>,
    Json(req): Json<RivalMigrationImportReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| match req.kind {
            ImportKind::Catalog => {
                let rep =
                    execute_competitor_import_auto(conn, req.source, &req.payload, req.dry_run)?;
                Ok(serde_json::to_value(rep)?)
            }
            ImportKind::Recipes => {
                let rep = execute_recipes_import(conn, req.source, &req.payload, req.dry_run)?;
                Ok(serde_json::to_value(rep)?)
            }
            ImportKind::Customers => {
                let rep = execute_customers_import(conn, req.source, &req.payload, req.dry_run)?;
                Ok(serde_json::to_value(rep)?)
            }
            ImportKind::Suppliers => {
                let rep = execute_suppliers_import(conn, req.source, &req.payload, req.dry_run)?;
                Ok(serde_json::to_value(rep)?)
            }
            ImportKind::Coa => {
                let rep = execute_coa_import(conn, req.source, &req.payload, req.dry_run)?;
                Ok(serde_json::to_value(rep)?)
            }
            ImportKind::OpeningBalances => {
                let rep =
                    execute_opening_balances_import(conn, req.source, &req.payload, req.dry_run)?;
                Ok(serde_json::to_value(rep)?)
            }
            ImportKind::HistoricalOrders => {
                let rep =
                    execute_historical_orders_import(conn, req.source, &req.payload, req.dry_run)?;
                Ok(serde_json::to_value(rep)?)
            }
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_migration_rollback_handler(
    State(st): State<AppState>,
    Json(req): Json<RivalMigrationRollbackReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let rep = rollback_import_batch(conn, &req.batch_id)?;
            Ok(serde_json::to_value(rep)?)
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_migration_batches_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(move |conn| {
        let batches = list_import_batches(conn)?;
        Ok(serde_json::json!({ "batches": batches }))
    }) {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct PriceOverrideReq {
    order_id: String,
    item_id: String,
    original_price_minor: i64,
    override_price_minor: i64,
    reason: String,
    actor_id: String,
}

async fn v6_price_override_handler(
    State(st): State<AppState>,
    Json(req): Json<PriceOverrideReq>,
) -> impl IntoResponse {
    if crate::security::validate_resource_id(&req.order_id, "order_id").is_err()
        || crate::security::validate_resource_id(&req.item_id, "item_id").is_err()
        || crate::security::validate_bounded_str(&req.reason, "reason", 500).is_err()
        || crate::security::validate_resource_id(&req.actor_id, "actor_id").is_err()
        || req.original_price_minor < 0
        || req.override_price_minor < 0
    {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": "Invalid price override parameters" })),
        )
            .into_response();
    }
    match st
        .db
        .write(move |conn| {
            let now_ms = chrono::Utc::now().timestamp_millis();
            let event_uuid = uuid::Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO event_bus_log (event_uuid, event_type, aggregate_type, aggregate_id, branch_id, terminal_id, payload_json, created_at_ms)
                 VALUES (?1, 'OWNER_PRICE_OVERRIDE', 'ORDER', ?2, 'branch-1', 'pos-1', ?3, ?4)",
                rusqlite::params![
                    event_uuid,
                    req.order_id,
                    serde_json::json!({
                        "item_id": req.item_id,
                        "original_price_minor": req.original_price_minor,
                        "override_price_minor": req.override_price_minor,
                        "reason": req.reason,
                        "actor_id": req.actor_id,
                    })
                    .to_string(),
                    now_ms
                ],
            )?;
            Ok(serde_json::json!({
                "ok": true,
                "event_uuid": event_uuid,
                "override_price_minor": req.override_price_minor
            }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_exceptions_report_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT event_uuid, event_type, aggregate_id, payload_json, created_at_ms
             FROM event_bus_log
             WHERE event_type IN ('OWNER_PRICE_OVERRIDE', 'VOID_ITEM', 'REFUND_ISSUED', 'DRAWER_NO_SALE')
             ORDER BY created_at_ms DESC LIMIT 100",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(serde_json::json!({
                    "event_uuid": r.get::<_, String>(0)?,
                    "event_type": r.get::<_, String>(1)?,
                    "aggregate_id": r.get::<_, String>(2)?,
                    "payload_json": r.get::<_, String>(3)?,
                    "created_at_ms": r.get::<_, i64>(4)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(serde_json::json!({ "exceptions": rows }))
    }) {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct PinVerifyReq {
    pin: String,
}

async fn v6_pin_verify_handler(
    State(st): State<AppState>,
    crate::routes_auth::ClientIp(ip): crate::routes_auth::ClientIp,
    Json(req): Json<PinVerifyReq>,
) -> impl IntoResponse {
    if !st.sentinel_limiter.allow(&ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({
                "ok": false,
                "locked_out": true,
                "lockout_minutes": 15,
                "error": "Per-IP PIN attempt limit exceeded"
            })),
        )
            .into_response();
    }
    let pin = req.pin.trim().to_string();
    if pin.is_empty() || pin.len() > 32 {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                serde_json::json!({ "ok": false, "locked_out": false, "error": "PIN is required" }),
            ),
        )
            .into_response();
    }
    match st.db.read(move |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, role, COALESCE(pin_hash, '') FROM users WHERE is_active = 1 AND pin_hash IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows.flatten() {
            if crate::security::verify_secret(&pin, &row.2) {
                return Ok(Some((row.0, row.1)));
            }
        }
        if let Some(mp_hash) = conn
            .query_row("SELECT pin_hash FROM master_pin_config WHERE id = 1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            && crate::security::verify_secret(&pin, &mp_hash)
        {
            return Ok(Some(("master".to_string(), "owner".to_string())));
        }
        Ok(None)
    }) {
        Ok(Some((user_id, role))) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "locked_out": false,
                "user_id": user_id,
                "role": role
            })),
        )
            .into_response(),
        Ok(None) => (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "ok": false, "locked_out": false, "error": "Invalid PIN" })),
        )
            .into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct UiPresetReq {
    preset: String,
    #[serde(default)]
    locked: bool,
}

async fn v6_get_ui_preset_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let preset: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'turnkey_ui_preset'",
                [],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| "counter_pos".to_string());
        Ok(serde_json::json!({ "preset": preset }))
    }) {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_set_ui_preset_handler(
    State(st): State<AppState>,
    Json(req): Json<UiPresetReq>,
) -> impl IntoResponse {
    let normalized = match req.preset.as_str() {
        "self_ordering_kiosk" | "qr_pay_at_table" | "counter_pos" => req.preset.clone(),
        _ => {
            return err_resp(anyhow::anyhow!(
                "unsupported UI preset: {} (expected counter_pos|self_ordering_kiosk|qr_pay_at_table)",
                req.preset
            ));
        }
    };
    match st
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO settings (key, value) VALUES ('turnkey_ui_preset', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [&normalized],
            )?;
            conn.execute(
                "INSERT INTO settings (key, value) VALUES ('turnkey_ui_locked', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [if req.locked { "1" } else { "0" }],
            )?;
            Ok(serde_json::json!({ "preset": normalized, "locked": req.locked }))
        })
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

/// Executes a ThinClient mutation idempotently using SQLite `idempotency_keys`.
pub fn execute_idempotent_mutation(
    conn: &rusqlite::Connection,
    idempotency_key: &str,
    route: &str,
    payload_json: &str,
) -> anyhow::Result<(u16, serde_json::Value)> {
    let key = idempotency_key.trim();
    anyhow::ensure!(!key.is_empty(), "Idempotency-Key header is required");
    let req_hash = hex::encode(Sha256::digest(payload_json.as_bytes()));

    let existing: Option<(String, i64, String)> = conn
        .query_row(
            "SELECT request_hash, response_status, response_body FROM idempotency_keys WHERE idempotency_key = ?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    if let Some((prev_hash, prev_status, prev_body)) = existing {
        if prev_hash != req_hash {
            return Ok((
                409,
                serde_json::json!({
                    "error": "IDEMPOTENCY_KEY_REUSE_MISMATCH",
                    "idempotency_key": key
                }),
            ));
        }
        let body: serde_json::Value = serde_json::from_str(&prev_body)
            .unwrap_or_else(|_| serde_json::json!({ "replayed": true }));
        return Ok((prev_status as u16, body));
    }

    let now_ms = chrono::Utc::now().timestamp_millis();
    let event_uuid = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO event_bus_log (event_uuid, event_type, aggregate_type, aggregate_id, branch_id, terminal_id, payload_json, created_at_ms)
         VALUES (?1, 'THIN_CLIENT_SYNC', 'IDEMPOTENT_MUTATION', ?2, 'branch-1', 'thin-client', ?3, ?4)",
        rusqlite::params![event_uuid, key, payload_json, now_ms],
    )?;

    let resp_body = serde_json::json!({
        "ok": true,
        "idempotency_key": key,
        "event_uuid": event_uuid,
        "replayed": false
    });
    conn.execute(
        "INSERT INTO idempotency_keys (idempotency_key, route, request_hash, response_status, response_body, created_at_ms)
         VALUES (?1, ?2, ?3, 200, ?4, ?5)",
        rusqlite::params![key, route, req_hash, resp_body.to_string(), now_ms],
    )?;
    Ok((200, resp_body))
}

async fn v6_thin_client_sync_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<serde_json::Value>,
) -> impl IntoResponse {
    let key = headers
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if key.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Missing Idempotency-Key header" })),
        )
            .into_response();
    }
    let payload_str = payload.to_string();
    match st
        .db
        .write(move |conn| {
            let (status, body) =
                execute_idempotent_mutation(conn, &key, "/api/v6/thin-client/sync", &payload_str)?;
            Ok(serde_json::json!({ "status": status, "body": body }))
        })
        .await
    {
        Ok(val) => {
            let code = val["status"].as_u64().unwrap_or(200) as u16;
            let status = StatusCode::from_u16(code).unwrap_or(StatusCode::OK);
            (status, Json(val["body"].clone())).into_response()
        }
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct HotelPmsInquireReq {
    config: crate::hotel_pms::HotelPmsConfig,
    room_number: String,
    #[serde(default)]
    options: crate::hotel_pms::HotelPmsTransportOptions,
}

#[derive(Deserialize)]
struct HotelPmsPostReq {
    config: crate::hotel_pms::HotelPmsConfig,
    room_number: String,
    amount_minor: i64,
    #[serde(default)]
    options: crate::hotel_pms::HotelPmsTransportOptions,
}

async fn v6_hotel_pms_inquire_handler(Json(req): Json<HotelPmsInquireReq>) -> impl IntoResponse {
    match crate::hotel_pms::inquire_room_folio_async(&req.config, &req.room_number, &req.options)
        .await
    {
        Ok(res) => Json(serde_json::json!(res)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_hotel_pms_post_handler(Json(req): Json<HotelPmsPostReq>) -> impl IntoResponse {
    match crate::hotel_pms::post_room_charge_folio_async(
        &req.config,
        &req.room_number,
        req.amount_minor,
        &req.options,
    )
    .await
    {
        Ok(res) => Json(serde_json::json!(res)).into_response(),
        Err(e) => err_resp(e),
    }
}

// ── W1: Solver config DELETE + list ─────────────────────────────────────────

async fn v6_list_solver_config_branches_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let mut stmt =
            conn.prepare("SELECT DISTINCT branch_id FROM di_solver_config ORDER BY branch_id")?;
        let branches: Vec<String> = stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(serde_json::json!({ "branches": branches }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct SolverConfigDeletePath {
    branch_id: String,
}

async fn v6_delete_solver_config_handler(
    State(st): State<AppState>,
    axum::extract::Path(p): axum::extract::Path<SolverConfigDeletePath>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let rows = conn.execute(
                "DELETE FROM di_solver_config WHERE branch_id = ?1 AND sku_id = '*'",
                rusqlite::params![p.branch_id],
            )?;
            if rows == 0 {
                anyhow::bail!("not_found");
            }
            Ok(serde_json::json!({ "deleted": true, "branch_id": p.branch_id }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("not_found") {
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({ "error": "solver config not found for branch" })),
                )
                    .into_response();
            }
            err_resp(e)
        }
    }
}

// ── W1: Demo mode isolated DB ────────────────────────────────────────────────

use std::sync::Mutex as StdMutex;

static DEMO_DB_PATH: std::sync::OnceLock<StdMutex<Option<std::path::PathBuf>>> =
    std::sync::OnceLock::new();

fn demo_db_lock() -> &'static StdMutex<Option<std::path::PathBuf>> {
    DEMO_DB_PATH.get_or_init(|| StdMutex::new(None))
}

async fn v6_demo_activate_handler(
    State(_st): State<AppState>,
    axum::Extension(user): axum::Extension<crate::security::AuthenticatedUser>,
) -> impl IntoResponse {
    if !matches!(
        user.role.trim().to_ascii_lowercase().as_str(),
        "owner" | "admin"
    ) {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "owner role required" })),
        )
            .into_response();
    }
    // Reserve the slot synchronously, then release the guard before awaiting
    // so the handler future stays Send.
    let demo_path = {
        let mut guard = match demo_db_lock().lock() {
            Ok(g) => g,
            Err(_) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": "demo lock poisoned" })),
                )
                    .into_response();
            }
        };
        if guard.is_some() {
            return (
                StatusCode::CONFLICT,
                Json(serde_json::json!({ "error": "demo_already_active" })),
            )
                .into_response();
        }
        let demo_id = uuid::Uuid::new_v4().to_string();
        let path = std::path::PathBuf::from(format!("/tmp/orderix-demo-{demo_id}.db"));
        *guard = Some(path.clone());
        path
    };
    let demo_path_clone = demo_path.clone();
    // Seed demo DB in blocking thread
    let seed_result = tokio::task::spawn_blocking(move || {
        let conn = rusqlite::Connection::open(&demo_path_clone)?;
        crate::schema::init_schema(&conn)?;
        // Minimal seed: 5 products + 1 order
        conn.execute_batch(
            "INSERT OR IGNORE INTO users (id,name,email,role,is_active) VALUES
               ('demo-owner','Demo Owner','demo@example.com','owner',1);
             INSERT OR IGNORE INTO products (id,name,price,price_minor,is_active) VALUES
               ('demo-p1','كابتشينو',28.0,2800,1),
               ('demo-p2','Espresso',18.0,1800,1),
               ('demo-p3','Latte',32.0,3200,1),
               ('demo-p4','Orange Juice',22.0,2200,1),
               ('demo-p5','Waffle',45.0,4500,1);
             INSERT OR IGNORE INTO orders (id,order_number,status,total,total_minor,created_at) VALUES
               ('demo-ord-1','D001','paid',28.0,2800,datetime('now'));
             INSERT OR IGNORE INTO order_items (order_id,product_id,product_name,quantity,unit_price,total,unit_price_minor,total_minor,quantity_micro) VALUES
               ('demo-ord-1','demo-p1','كابتشينو',1.0,28.0,28.0,2800,2800,1000000);",
        )?;
        anyhow::Ok(())
    })
    .await;
    match seed_result {
        Ok(Ok(())) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "demo_active": true,
                "db_path": demo_path.to_string_lossy()
            })),
        )
            .into_response(),
        Ok(Err(e)) => {
            let _ = std::fs::remove_file(&demo_path);
            if let Ok(mut guard) = demo_db_lock().lock() {
                *guard = None;
            }
            let msg = e.to_string();
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
        Err(e) => {
            let _ = std::fs::remove_file(&demo_path);
            if let Ok(mut guard) = demo_db_lock().lock() {
                *guard = None;
            }
            let msg = e.to_string();
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    }
}

async fn v6_demo_exit_handler(
    State(_st): State<AppState>,
    axum::Extension(user): axum::Extension<crate::security::AuthenticatedUser>,
) -> impl IntoResponse {
    if !matches!(
        user.role.trim().to_ascii_lowercase().as_str(),
        "owner" | "admin"
    ) {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "owner role required" })),
        )
            .into_response();
    }
    let mut guard = match demo_db_lock().lock() {
        Ok(g) => g,
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": "demo lock poisoned" })),
            )
                .into_response();
        }
    };
    if let Some(path) = guard.take() {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({ "demo_active": false })),
    )
        .into_response()
}

// ── v6.2.0: setup wizard guard + backup list/restore ───────────────────────

fn is_owner_role(role: &str) -> bool {
    matches!(role.trim().to_ascii_lowercase().as_str(), "owner" | "admin")
}

async fn v6_setup_status_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let completed: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'setup_completed_at'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let has_owner: i64 = conn.query_row(
            "SELECT COUNT(*) FROM users WHERE role = 'owner' AND is_active = 1",
            [],
            |r| r.get(0),
        )?;
        Ok(serde_json::json!({
            "setup_completed": completed.is_some() || has_owner > 0,
            "has_owner": has_owner > 0,
        }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct SetupCompleteReq {
    store_name: String,
}

async fn v6_setup_complete_handler(
    State(st): State<AppState>,
    axum::Extension(user): axum::Extension<crate::security::AuthenticatedUser>,
    Json(req): Json<SetupCompleteReq>,
) -> impl IntoResponse {
    if req.store_name.trim().is_empty() || req.store_name.trim().len() > 120 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "store_name required (1-120 chars)" })),
        )
            .into_response();
    }
    match st
        .db
        .write(move |conn| {
            let completed: Option<String> = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = 'setup_completed_at'",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            let has_owner: i64 = conn.query_row(
                "SELECT COUNT(*) FROM users WHERE role = 'owner' AND is_active = 1",
                [],
                |r| r.get(0),
            )?;
            if completed.is_some() || has_owner > 0 {
                anyhow::bail!("setup_already_completed");
            }
            let now_iso = chrono::Utc::now().to_rfc3339();
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES ('setup_completed_at', ?1, ?2)",
                rusqlite::params![now_iso, now_iso],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES ('store_name', ?1, ?2)",
                rusqlite::params![req.store_name.trim(), now_iso],
            )?;
            tx.commit()?;
            Ok(serde_json::json!({ "setup_completed": true }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => {
            if e.to_string().contains("setup_already_completed") {
                return (
                    StatusCode::CONFLICT,
                    Json(serde_json::json!({ "error": "setup_already_completed" })),
                )
                    .into_response();
            }
            let _ = user;
            err_resp(e)
        }
    }
}

fn backup_dir_for(st: &AppState) -> std::path::PathBuf {
    st.db
        .db_path()
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("backups")
}

fn validate_backup_filename(name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || !name.ends_with(".orxbak")
        || name.len() > 128
    {
        return Err("invalid backup filename".to_string());
    }
    Ok(())
}

async fn v6_backup_list_handler(State(st): State<AppState>) -> impl IntoResponse {
    let backup_dir = backup_dir_for(&st);
    let files = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<serde_json::Value>> {
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&backup_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.ends_with(".orxbak") {
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    out.push(serde_json::json!({ "file_name": name, "size_bytes": size }));
                }
            }
        }
        out.sort_by(|a, b| {
            a["file_name"]
                .as_str()
                .unwrap_or("")
                .cmp(b["file_name"].as_str().unwrap_or(""))
        });
        Ok(out)
    })
    .await;
    match files {
        Ok(Ok(list)) => {
            (StatusCode::OK, Json(serde_json::json!({ "backups": list }))).into_response()
        }
        Ok(Err(e)) => err_resp(e),
        Err(e) => err_resp(anyhow::anyhow!("spawn_blocking panic: {e}")),
    }
}

#[derive(Deserialize)]
struct BackupRestoreReq {
    file_name: String,
    passphrase: Option<String>,
}

async fn v6_backup_restore_handler(
    State(st): State<AppState>,
    axum::Extension(user): axum::Extension<crate::security::AuthenticatedUser>,
    Json(req): Json<BackupRestoreReq>,
) -> impl IntoResponse {
    if !is_owner_role(&user.role) {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "owner role required" })),
        )
            .into_response();
    }
    if let Err(msg) = validate_backup_filename(&req.file_name) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg })),
        )
            .into_response();
    }
    let open_shifts = st.db.read(|conn| {
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM cash_sessions WHERE status = 'open'",
            [],
            |r| r.get::<_, i64>(0),
        )?)
    });
    if let Ok(n) = open_shifts
        && n > 0
    {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "open_cash_session_blocks_restore" })),
        )
            .into_response();
    }
    let backup_dir = backup_dir_for(&st);
    let target_db = st.db.db_path().to_path_buf();
    let file_name = req.file_name.trim().to_string();
    let passphrase = req
        .passphrase
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| "orderix-shift-backup".to_string());
    let staging = target_db.with_extension("restore-staging.db");
    let staging_in = staging.clone();
    let result = tokio::task::spawn_blocking(move || {
        let enc_path = backup_dir.join(&file_name);
        let manifest_path = backup_dir.join(format!("{file_name}.manifest.json"));
        if !enc_path.exists() || !manifest_path.exists() {
            anyhow::bail!("backup_not_found");
        }
        let sha = crate::backup::verify_and_restore_encrypted_backup(
            &enc_path,
            &manifest_path,
            &passphrase,
            &staging_in,
        )?;
        Ok(sha)
    })
    .await;
    match result {
        Ok(Ok(sha)) => {
            // Swap staging DB into place only after MAC + integrity verified.
            let _ = std::fs::remove_file(&target_db);
            match std::fs::rename(&staging, &target_db) {
                Ok(()) => (
                    StatusCode::OK,
                    Json(serde_json::json!({ "restored": true, "sha256": sha })),
                )
                    .into_response(),
                Err(e) => err_resp(anyhow::anyhow!("restore swap failed: {e}")),
            }
        }
        Ok(Err(e)) => {
            let _ = std::fs::remove_file(&staging);
            let msg = e.to_string();
            if msg.contains("backup_not_found") {
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({ "error": msg })),
                )
                    .into_response();
            }
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
        Err(e) => err_resp(anyhow::anyhow!("spawn_blocking panic: {e}")),
    }
}

// ── W4: BI card routes ───────────────────────────────────────────────────────

#[derive(Deserialize)]
struct RevenueTrendQuery {
    days: Option<i64>,
}

async fn v6_revenue_trend_handler(
    State(st): State<AppState>,
    Query(q): Query<RevenueTrendQuery>,
) -> impl IntoResponse {
    let days = q.days.unwrap_or(7).clamp(1, 90);
    match st.db.read(move |conn| {
        let mut stmt = conn.prepare(
            "SELECT date(created_at) as day, COALESCE(SUM(total_minor),0) as revenue_minor
             FROM orders
             WHERE status = 'paid'
               AND created_at >= datetime('now', ?1)
             GROUP BY day
             ORDER BY day",
        )?;
        let interval = format!("-{days} days");
        let rows: Vec<serde_json::Value> = stmt
            .query_map(rusqlite::params![interval], |r| {
                Ok(serde_json::json!({
                    "day": r.get::<_, String>(0)?,
                    "revenue_minor": r.get::<_, i64>(1)?
                }))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(serde_json::json!({ "days": days, "points": rows }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[derive(Deserialize)]
struct TopSkusQuery {
    limit: Option<i64>,
}

async fn v6_top_skus_handler(
    State(st): State<AppState>,
    Query(q): Query<TopSkusQuery>,
) -> impl IntoResponse {
    let limit = q.limit.unwrap_or(10).clamp(1, 50);
    match st.db.read(move |conn| {
        let mut stmt = conn.prepare(
            "SELECT oi.product_name,
                    CAST(SUM(oi.quantity) AS INTEGER) as units_sold,
                    COALESCE(SUM(oi.total_minor), 0) as revenue_minor
             FROM order_items oi
             JOIN orders o ON o.id = oi.order_id
             WHERE o.status = 'paid'
             GROUP BY oi.product_id, oi.product_name
             ORDER BY units_sold DESC
             LIMIT ?1",
        )?;
        let rows: Vec<serde_json::Value> = stmt
            .query_map(rusqlite::params![limit], |r| {
                Ok(serde_json::json!({
                    "name": r.get::<_, String>(0)?,
                    "units_sold": r.get::<_, i64>(1)?,
                    "revenue_minor": r.get::<_, i64>(2)?
                }))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(serde_json::json!({ "skus": rows }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_inventory_health_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let result = conn.query_row(
            "SELECT
               COUNT(*) as total,
               SUM(CASE WHEN quantity_micro <= reorder_level_micro THEN 1 ELSE 0 END) as low_stock
             FROM inventory_items
             WHERE is_active = 1",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        );
        match result {
            Ok((total, low_stock)) => {
                let health_pct = if total > 0 {
                    ((total - low_stock) as f64 / total as f64 * 100.0).round()
                } else {
                    100.0
                };
                Ok(serde_json::json!({
                    "total": total,
                    "low_stock": low_stock,
                    "health_pct": health_pct
                }))
            }
            Err(_) => Ok(serde_json::json!({ "total": 0, "low_stock": 0, "health_pct": 100.0 })),
        }
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_staff_performance_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT
               COALESCE(u.name, o.user_id, 'Unknown') as staff_name,
               COUNT(o.id) as orders_handled,
               CAST(COUNT(o.id) AS REAL) /
                 MAX(1.0,
                   (julianday('now') - julianday(MIN(o.created_at))) * 24.0
                 ) as orders_per_hr
             FROM orders o
             LEFT JOIN users u ON u.id = o.user_id
             WHERE o.created_at >= datetime('now', '-7 days')
             GROUP BY o.user_id
             ORDER BY orders_handled DESC
             LIMIT 10",
        )?;
        let rows: Vec<serde_json::Value> = stmt
            .query_map([], |r| {
                Ok(serde_json::json!({
                    "name": r.get::<_, String>(0)?,
                    "orders_handled": r.get::<_, i64>(1)?,
                    "orders_per_hr": (r.get::<_, f64>(2)? * 100.0).round() / 100.0
                }))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(serde_json::json!({ "staff": rows }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

async fn v6_customer_ltv_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT
               COALESCE(c.name, 'Guest') as cust_name,
               COALESCE(SUBSTR(c.phone_digits, -4), '****') as phone_last4,
               COALESCE(SUM(o.total_minor), 0) as ltv_minor,
               COUNT(o.id) as visit_count
             FROM orders o
             LEFT JOIN customers c ON c.id = o.customer_id
             WHERE o.status = 'paid' AND o.customer_id IS NOT NULL
             GROUP BY o.customer_id
             ORDER BY ltv_minor DESC
             LIMIT 10",
        )?;
        let rows: Vec<serde_json::Value> = stmt
            .query_map([], |r| {
                Ok(serde_json::json!({
                    "name": r.get::<_, String>(0)?,
                    "phone_last4": r.get::<_, String>(1)?,
                    "ltv_minor": r.get::<_, i64>(2)?,
                    "visit_count": r.get::<_, i64>(3)?
                }))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(serde_json::json!({ "customers": rows }))
    }) {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_resp(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_thin_client_idempotency_keys_replay_and_conflict() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::schema::init_schema(&conn).unwrap();
        orderix_db::migrations::migrate_to_v6(&mut conn, None).unwrap();

        let (s1, b1) = execute_idempotent_mutation(
            &conn,
            "tc-key-001",
            "/api/v6/thin-client/sync",
            r#"{"order":"101","total":500}"#,
        )
        .unwrap();
        assert_eq!(s1, 200);
        assert_eq!(b1["ok"], true);

        // Exact replay returns cached response without inserting a second event
        let (s2, b2) = execute_idempotent_mutation(
            &conn,
            "tc-key-001",
            "/api/v6/thin-client/sync",
            r#"{"order":"101","total":500}"#,
        )
        .unwrap();
        assert_eq!(s2, 200);
        assert_eq!(b2["event_uuid"], b1["event_uuid"]);

        // Different payload with same key returns 409 Conflict
        let (s3, b3) = execute_idempotent_mutation(
            &conn,
            "tc-key-001",
            "/api/v6/thin-client/sync",
            r#"{"order":"101","total":999}"#,
        )
        .unwrap();
        assert_eq!(s3, 409);
        assert_eq!(b3["error"], "IDEMPOTENCY_KEY_REUSE_MISMATCH");
    }
}
