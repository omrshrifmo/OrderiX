use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;

use crate::accounting_statutory::{
    build_cpa_vault_zip_bytes, post_intercompany_elimination, reconcile_bank_statement_csv_or_ofx,
    register_fixed_asset, register_ifrs16_lease, run_eas10_monthly_depreciation,
};
use crate::card_replacement::{reconcile_cashless_webhook, settle_closed_loop_wallet_or_tab};
use crate::intelligence::{execute_owner_bi_genui_query, reconcile_di_decision_ledger};
use crate::messaging_omnichannel::{
    AggregatorWebhookReq, ingest_aggregator_order, list_unified_inbox,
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
        .route("/api/messaging/inbox", get(unified_inbox_handler))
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
}

fn err_resp(e: anyhow::Error) -> axum::response::Response {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "error": e.to_string() })),
    )
        .into_response()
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
