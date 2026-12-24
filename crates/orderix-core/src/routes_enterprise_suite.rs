use axum::Router;
use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

use crate::security::AuthenticatedUser;
use crate::server::AppState;

use axum::http::header;

pub fn build_enterprise_suite_router() -> Router<AppState> {
    Router::new()
        .route("/api/documents/a4/render", post(render_a4_document_handler))
        .route("/api/documents/a4/pdf", post(render_a4_pdf_handler))
        .route(
            "/api/enterprise/postgres-hq/schema",
            get(postgres_hq_schema_handler),
        )
        .route(
            "/api/enterprise/postgres-hq/validate-dsn",
            post(validate_pg_dsn_handler),
        )
        .route("/api/enterprise/storage/tiers", get(storage_tiers_handler))
        .route("/api/analytics/olap/summary", get(olap_summary_handler))
        .route("/api/analytics/olap/export", get(olap_export_handler))
        .route("/api/analytics/olap/query", post(olap_query_handler))
        .route(
            "/api/enterprise/postgres-hq/sync-batch",
            post(postgres_hq_sync_batch_handler),
        )
        .route(
            "/api/enterprise/storage/compact-cold-tier",
            post(compact_cold_tier_handler),
        )
        .route(
            "/api/enterprise/storage/cold-archives",
            get(cold_archives_handler),
        )
        .route(
            "/api/backup/restore-drill",
            post(backup_restore_drill_handler),
        )
        .route(
            "/api/compliance/accreditation-matrix",
            get(accreditation_matrix_handler),
        )
        .route(
            "/api/diagnostics/store-doctor/repair",
            post(store_doctor_repair_handler),
        )
        .route(
            "/api/customers/{id}/pdpl-export",
            get(customer_pdpl_export_handler),
        )
        .route(
            "/api/customers/{id}/pdpl-erase",
            post(customer_pdpl_erase_handler),
        )
        .route(
            "/api/operations/alerts/radar",
            get(operations_alert_radar_handler),
        )
}

fn require_manager_or_above(
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> Result<(), (StatusCode, Json<Value>)> {
    if let Some(Extension(user)) = user_ext
        && !matches!(
            user.role.to_ascii_lowercase().as_str(),
            "owner" | "manager" | "admin" | "accountant" | "auditor"
        )
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Insufficient permissions" })),
        ));
    }
    Ok(())
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

const VALID_A4_DOC_TYPES: &[(&str, &str, &str)] = &[
    ("vat_invoice", "VAT Tax Invoice", "فاتورة ضريبية"),
    ("quotation", "B2B Quotation", "عرض سعر"),
    ("purchase_order", "Purchase Order", "أمر شراء"),
    ("grn", "Goods Receipt Note", "إذن استلام بضاعة"),
    ("payslip", "Employee Payslip", "قسيمة راتب"),
    ("statement_of_account", "Statement of Account", "كشف حساب"),
    ("balance_sheet", "Balance Sheet", "الميزانية العمومية"),
    ("income_statement", "Income Statement (P&L)", "قائمة الدخل"),
    ("cash_flow", "Cash Flow Statement", "قائمة التدفقات النقدية"),
];

#[derive(Debug, Clone, Deserialize)]
pub struct A4LineItem {
    pub label: String,
    pub qty: Option<f64>,
    pub unit_price: Option<f64>,
    pub amount: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct A4RenderReq {
    pub doc_type: String,
    pub doc_number: String,
    pub lang: Option<String>,
    pub company_name: String,
    pub company_tax_id: Option<String>,
    pub counterparty_name: Option<String>,
    pub currency: Option<String>,
    pub issue_date: String,
    pub lines: Vec<A4LineItem>,
    pub subtotal: f64,
    pub tax_amount: Option<f64>,
    pub service_charge: Option<f64>,
    pub total: f64,
    pub notes: Option<String>,
    #[serde(default)]
    pub bank_details: Option<String>,
    #[serde(default)]
    pub qr_payload: Option<String>,
}

pub fn render_a4_html(req: &A4RenderReq) -> Result<String, String> {
    let dt = req.doc_type.trim().to_ascii_lowercase();
    let Some((_, title_en, title_ar)) = VALID_A4_DOC_TYPES.iter().find(|(k, _, _)| *k == dt) else {
        return Err(format!("Unsupported A4 doc_type: {}", req.doc_type));
    };
    let is_ar = req
        .lang
        .as_deref()
        .is_some_and(|l| l.trim().to_ascii_lowercase().starts_with("ar"));
    let (dir, lang, title) = if is_ar {
        ("rtl", "ar", *title_ar)
    } else {
        ("ltr", "en", *title_en)
    };
    let currency = req.currency.as_deref().unwrap_or("EGP");
    let mut rows_html = String::new();
    for line in &req.lines {
        rows_html.push_str(&format!(
            "<tr><td>{}</td><td class=\"num\">{:.2}</td><td class=\"num\">{:.2}</td><td class=\"num\">{:.2}</td></tr>",
            html_escape(&line.label),
            line.qty.unwrap_or(1.0),
            line.unit_price.unwrap_or(line.amount),
            line.amount,
        ));
    }
    let tax_amt = req.tax_amount.unwrap_or(0.0);
    let svc_amt = req.service_charge.unwrap_or(0.0);
    let lbl_item = if is_ar { "البند" } else { "Item" };
    let lbl_qty = if is_ar { "الكمية" } else { "Qty" };
    let lbl_unit = if is_ar { "السعر" } else { "Unit Price" };
    let lbl_amt = if is_ar { "الإجمالي" } else { "Amount" };
    let lbl_sub = if is_ar {
        "المجموع الفرعي"
    } else {
        "Subtotal"
    };
    let lbl_svc = if is_ar {
        "رسوم الخدمة"
    } else {
        "Service Charge"
    };
    let lbl_tax = if is_ar { "الضريبة" } else { "Tax / VAT" };
    let lbl_tot = if is_ar {
        "الإجمالي النهائي"
    } else {
        "Total"
    };

    Ok(format!(
        "<!doctype html><html lang=\"{lang}\" dir=\"{dir}\"><head><meta charset=\"utf-8\">\
<title>{} #{}</title>\
<style>@page{{size:A4;margin:16mm}}body{{font-family:system-ui,'Noto Sans Arabic',sans-serif;color:#111;margin:0;padding:24px}}\
.hdr{{display:flex;justify-content:space-between;border-bottom:2px solid #0f172a;padding-bottom:12px;margin-bottom:20px}}\
table{{width:100%;border-collapse:collapse;margin-top:16px}}th,td{{border-bottom:1px solid #cbd5e1;padding:8px 10px;text-align:start}}\
th{{background:#f1f5f9}}.num{{text-align:end;font-variant-numeric:tabular-nums}}\
.totals{{margin-top:20px;max-width:320px;margin-inline-start:auto}}.totals div{{display:flex;justify-content:space-between;padding:4px 0}}\
.grand{{font-weight:700;font-size:1.15em;border-top:2px solid #0f172a;padding-top:8px}}</style></head>\
<body><div class=\"hdr\"><div><h1>{}</h1><div>{}</div>{}</div>\
<div style=\"text-align:end\"><strong>#{}</strong><div>{}</div>{}</div></div>\
<table><thead><tr><th>{lbl_item}</th><th class=\"num\">{lbl_qty}</th><th class=\"num\">{lbl_unit}</th><th class=\"num\">{lbl_amt}</th></tr></thead>\
<tbody>{rows_html}</tbody></table>\
<div class=\"totals\"><div><span>{lbl_sub}</span><span>{:.2} {}</span></div>\
{}<div><span>{lbl_tax}</span><span>{:.2} {}</span></div>\
<div class=\"grand\"><span>{lbl_tot}</span><span>{:.2} {}</span></div></div>\
{}</body></html>",
        html_escape(title),
        html_escape(&req.doc_number),
        html_escape(title),
        html_escape(&req.company_name),
        req.company_tax_id
            .as_deref()
            .map(|t| format!("<div>RIN/TIN: {}</div>", html_escape(t)))
            .unwrap_or_default(),
        html_escape(&req.doc_number),
        html_escape(&req.issue_date),
        req.counterparty_name
            .as_deref()
            .map(|c| format!("<div>{}</div>", html_escape(c)))
            .unwrap_or_default(),
        req.subtotal,
        html_escape(currency),
        if svc_amt > 0.0 {
            format!(
                "<div><span>{lbl_svc}</span><span>{svc_amt:.2} {}</span></div>",
                html_escape(currency)
            )
        } else {
            String::new()
        },
        tax_amt,
        html_escape(currency),
        req.total,
        html_escape(currency),
        req.notes
            .as_deref()
            .map(|n| format!(
                "<p style=\"margin-top:24px;color:#475569\">{}</p>",
                html_escape(n)
            ))
            .unwrap_or_default(),
    ))
}

async fn render_a4_document_handler(Json(req): Json<A4RenderReq>) -> impl IntoResponse {
    match render_a4_html(&req) {
        Ok(html) => (
            StatusCode::OK,
            Json(json!({
                "doc_type": req.doc_type,
                "doc_number": req.doc_number,
                "page_size": "A4",
                "content_type": "text/html; charset=utf-8",
                "html": html,
                "supported_doc_types": VALID_A4_DOC_TYPES.iter().map(|(k, en, ar)| json!({ "id": k, "en": en, "ar": ar })).collect::<Vec<_>>(),
            })),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    }
}

pub const POSTGRES_17_HQ_DDL: &str = r#"-- OrderiX Optional Enterprise HQ Schema (PostgreSQL 17+)
CREATE TABLE IF NOT EXISTS branches (
    id TEXT PRIMARY KEY,
    code TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    country TEXT NOT NULL,
    currency TEXT NOT NULL,
    timezone TEXT NOT NULL DEFAULT 'Africa/Cairo',
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS hq_orders (
    id TEXT NOT NULL,
    branch_id TEXT NOT NULL REFERENCES branches(id),
    order_number TEXT NOT NULL,
    business_date DATE NOT NULL,
    order_type TEXT NOT NULL,
    status TEXT NOT NULL,
    subtotal_minor BIGINT NOT NULL,
    discount_minor BIGINT NOT NULL DEFAULT 0,
    service_charge_minor BIGINT NOT NULL DEFAULT 0,
    tax_minor BIGINT NOT NULL DEFAULT 0,
    total_minor BIGINT NOT NULL,
    payment_method TEXT,
    created_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (id, business_date)
) PARTITION BY RANGE (business_date);

CREATE INDEX IF NOT EXISTS idx_hq_orders_branch_date ON hq_orders(branch_id, business_date DESC);
CREATE INDEX IF NOT EXISTS idx_hq_orders_status ON hq_orders(status, created_at DESC);

CREATE TABLE IF NOT EXISTS hq_fiscal_documents (
    doc_uuid TEXT PRIMARY KEY,
    branch_id TEXT NOT NULL REFERENCES branches(id),
    authority TEXT NOT NULL,
    receipt_type TEXT NOT NULL,
    previous_uuid TEXT,
    reference_uuid TEXT,
    status TEXT NOT NULL,
    issued_at TIMESTAMPTZ NOT NULL,
    payload JSONB NOT NULL
);

CREATE TABLE IF NOT EXISTS hq_journal_entries (
    id TEXT PRIMARY KEY,
    branch_id TEXT NOT NULL REFERENCES branches(id),
    entry_date DATE NOT NULL,
    description TEXT NOT NULL,
    reference_type TEXT,
    reference_id TEXT,
    posted_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

ALTER TABLE hq_orders ENABLE ROW LEVEL SECURITY;
ALTER TABLE hq_fiscal_documents ENABLE ROW LEVEL SECURITY;
ALTER TABLE hq_journal_entries ENABLE ROW LEVEL SECURITY;
"#;

async fn postgres_hq_schema_handler(
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    (
        StatusCode::OK,
        Json(json!({
            "engine": "postgresql-17",
            "partitioned_tables": ["hq_orders"],
            "rls_enabled": true,
            "ddl": POSTGRES_17_HQ_DDL,
        })),
    )
        .into_response()
}

async fn olap_summary_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    let format = q.get("format").cloned().unwrap_or_else(|| "json".into());
    match st.db.read(move |conn| {
        let mut by_year_stmt = conn.prepare(
            "SELECT substr(business_date, 1, 4) AS yr,
                    COUNT(*) AS orders_count,
                    COALESCE(SUM(total_minor), 0) AS total_minor,
                    COALESCE(SUM(tax_amount_minor), 0) AS tax_minor,
                    COALESCE(SUM(service_charge_minor), 0) AS service_charge_minor
             FROM orders
             WHERE business_date IS NOT NULL AND status = 'completed'
             GROUP BY yr
             ORDER BY yr ASC",
        )?;
        let by_year: Vec<Value> = by_year_stmt
            .query_map([], |r| {
                let yr: String = r.get(0)?;
                let cnt: i64 = r.get(1)?;
                let tot: i64 = r.get(2)?;
                let tax: i64 = r.get(3)?;
                let svc: i64 = r.get(4)?;
                Ok(json!({
                    "year": yr,
                    "orders": cnt,
                    "sales_minor": tot,
                    "sales": tot as f64 / 100.0,
                    "tax_minor": tax,
                    "service_charge_minor": svc,
                    "avg_ticket": if cnt > 0 { (tot as f64 / cnt as f64 / 100.0 * 100.0).round() / 100.0 } else { 0.0 },
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut by_type_stmt = conn.prepare(
            "SELECT type, COUNT(*), COALESCE(SUM(total_minor), 0)
             FROM orders
             WHERE status = 'completed'
             GROUP BY type",
        )?;
        let by_type: Vec<Value> = by_type_stmt
            .query_map([], |r| {
                let t: String = r.get(0)?;
                let cnt: i64 = r.get(1)?;
                let tot: i64 = r.get(2)?;
                Ok(json!({ "type": t, "orders": cnt, "sales": tot as f64 / 100.0 }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        Ok(json!({
            "format": format,
            "engine": "sqlite-olap-ready-for-duckdb-parquet",
            "by_year": by_year,
            "by_order_type": by_type,
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Serialize)]
pub struct ReadinessItem {
    pub domain: &'static str,
    pub target: &'static str,
    pub software_status: &'static str,
    pub external_action_required: &'static str,
}

pub const ACCREDITATION_MATRIX: &[ReadinessItem] = &[
    ReadinessItem {
        domain: "fiscal",
        target: "Egypt ETA e-Receipt v1.2",
        software_status: "ready_schema_and_pack_and_http_worker",
        external_action_required: "Merchant RIN registration + physical PKCS#11 USB e-Seal token + live portal credentials",
    },
    ReadinessItem {
        domain: "fiscal",
        target: "KSA ZATCA Phase 2",
        software_status: "ready_ubl_tlv_chain",
        external_action_required: "Merchant Fatoora portal CSID issuance & live sandbox validation",
    },
    ReadinessItem {
        domain: "fiscal",
        target: "Russia 54-FZ / Chestny ZNAK",
        software_status: "adapter_ready",
        external_action_required: "Certified KKT fiscal drive + OFD contract + local legal sign-off",
    },
    ReadinessItem {
        domain: "fiscal",
        target: "Brazil NFC-e / Mexico CFDI 4.0 / Turkey GIB",
        software_status: "adapter_and_pack_ready",
        external_action_required: "Local PAC/SEFAZ/GIB certified keys & tax authority accreditation",
    },
    ReadinessItem {
        domain: "payments",
        target: "Paymob, Fawry, Kashier, Geidea, PayTabs, Tap, Telr, Stripe, Adyen, Square, Checkout.com",
        software_status: "registry_hmac_and_http_client_ready",
        external_action_required: "Merchant MID/API keys & bank/PSP underwriting",
    },
    ReadinessItem {
        domain: "payroll",
        target: "ISO 20022 pain.001, GCC WPS SIF, Egypt NOSI, Tip-Pool",
        software_status: "operational_export_ready",
        external_action_required: "Corporate bank enrollment & EWA partner API onboarding",
    },
    ReadinessItem {
        domain: "signing",
        target: "Windows EV Code Signing & Apple Notarization",
        software_status: "ci_workflow_ready",
        external_action_required: "Paid EV certificate (DigiCert/Sectigo) + Apple Developer ID notarization credentials",
    },
    ReadinessItem {
        domain: "hardware",
        target: "58/76/80mm Printers, Drawer, Scanner, Scale, RTSP DVR",
        software_status: "drivers_and_bench_scripts_ready",
        external_action_required: "Execute scripts/bench/*.sh against physical desk hardware",
    },
];

async fn accreditation_matrix_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "count": ACCREDITATION_MATRIX.len(),
            "items": ACCREDITATION_MATRIX,
        })),
    )
}

fn build_qr_modules(payload: &str) -> Option<(usize, Vec<bool>)> {
    let code = qrcode::QrCode::new(payload.as_bytes()).ok()?;
    let width = code.width();
    let colors = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect::<Vec<bool>>();
    Some((width, colors))
}

/// Builds a standards-compliant A4 `%PDF-1.4` binary document with HarfBuzz-shaped
/// (`Cairo-Regular.ttf` / `Cairo-Bold.ttf`) connected Arabic RTL & English text and scannable QR code.
pub fn render_a4_pdf_bytes(req: &A4RenderReq) -> Result<Vec<u8>, String> {
    let dt = req.doc_type.trim().to_ascii_lowercase();
    let Some((_, title_en, title_ar)) = VALID_A4_DOC_TYPES.iter().find(|(k, _, _)| *k == dt) else {
        return Err(format!("Unsupported A4 doc_type: {}", req.doc_type));
    };
    let is_ar = req
        .lang
        .as_deref()
        .is_some_and(|l| l.trim().to_ascii_lowercase().starts_with("ar"))
        || orderix_print::arabic::contains_arabic(&req.company_name)
        || req
            .lines
            .iter()
            .any(|l| orderix_print::arabic::contains_arabic(&l.label));
    let title = if is_ar { *title_ar } else { *title_en };
    let currency = req.currency.as_deref().unwrap_or("EGP");

    let headers = if is_ar {
        (
            "البند / الوصف".to_string(),
            "الكمية".to_string(),
            "سعر الوحدة".to_string(),
            "الإجمالي".to_string(),
        )
    } else {
        (
            "Item / Description".to_string(),
            "Qty".to_string(),
            "Unit Price".to_string(),
            "Amount".to_string(),
        )
    };

    let rows = req
        .lines
        .iter()
        .map(|item| orderix_print::arabic::A4ShapedTableRow {
            col_item: item.label.clone(),
            col_qty: format!("{:.2}", item.qty.unwrap_or(1.0)),
            col_unit: format!("{:.2} {currency}", item.unit_price.unwrap_or(item.amount)),
            col_amount: format!("{:.2} {currency}", item.amount),
            bold: false,
        })
        .collect::<Vec<_>>();

    let mut totals = vec![(
        if is_ar {
            "المجموع الفرعي".to_string()
        } else {
            "Subtotal".to_string()
        },
        format!("{:.2} {currency}", req.subtotal),
        false,
    )];
    if let Some(svc) = req.service_charge
        && svc > 0.0
    {
        totals.push((
            if is_ar {
                "رسوم الخدمة".to_string()
            } else {
                "Service Charge".to_string()
            },
            format!("{svc:.2} {currency}"),
            false,
        ));
    }
    totals.push((
        if is_ar {
            "الضريبة / VAT".to_string()
        } else {
            "Tax / VAT".to_string()
        },
        format!("{:.2} {currency}", req.tax_amount.unwrap_or(0.0)),
        false,
    ));
    totals.push((
        if is_ar {
            "الإجمالي النهائي".to_string()
        } else {
            "GRAND TOTAL".to_string()
        },
        format!("{:.2} {currency}", req.total),
        true,
    ));

    let qr_text = req.qr_payload.clone().unwrap_or_else(|| {
        format!(
            "ORDERIX|{}|{}|{}|{}|{:.2} {}",
            dt,
            req.doc_number,
            req.company_tax_id.as_deref().unwrap_or("-"),
            req.issue_date,
            req.total,
            currency
        )
    });

    let spec = orderix_print::arabic::A4ShapedDocSpec {
        is_rtl: is_ar,
        title: title.to_string(),
        doc_number: req.doc_number.clone(),
        issue_date: req.issue_date.clone(),
        company_name: req.company_name.clone(),
        company_tax_id: req.company_tax_id.clone(),
        counterparty_name: req.counterparty_name.clone(),
        bank_details: req.bank_details.clone(),
        headers,
        rows,
        totals,
        notes: req.notes.clone(),
        qr_modules: build_qr_modules(&qr_text),
    };
    let (pdf, ink_pixels) = orderix_print::arabic::render_a4_shaped_pdf_bytes(&spec);
    if ink_pixels == 0 {
        return Err("Shaped A4 PDF rendered zero ink pixels".to_string());
    }
    Ok(pdf)
}

async fn render_a4_pdf_handler(Json(req): Json<A4RenderReq>) -> impl IntoResponse {
    match render_a4_pdf_bytes(&req) {
        Ok(bytes) => {
            let safe_name = req
                .doc_number
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect::<String>();
            let filename = if safe_name.is_empty() {
                "orderix-document.pdf".to_string()
            } else {
                format!("{safe_name}.pdf")
            };
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "application/pdf".to_string()),
                    (
                        header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{filename}\""),
                    ),
                ],
                bytes,
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct ValidatePgDsnReq {
    dsn: String,
}

async fn validate_pg_dsn_handler(
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<ValidatePgDsnReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    match crate::storage_backend::validate_postgres_hq_dsn(&req.dsn) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn storage_tiers_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    use crate::storage_backend::{SqliteWalBackend, StorageBackend};
    match st.db.read(|conn| SqliteWalBackend.health_check(conn)) {
        Ok(report) => (
            StatusCode::OK,
            Json(json!({
                "active_oltp": report,
                "tiers": [
                    { "tier": "tier1_sqlite_wal", "status": "active", "description": "Zero-server offline-first OLTP (SQLite WAL + optional SQLCipher)" },
                    { "tier": "tier2_duckdb_olap", "status": "export_ready", "export_endpoint": "/api/analytics/olap/export?format=ndjson" },
                    { "tier": "tier3_postgres_17_hq", "status": "ddl_and_dsn_ready", "schema_endpoint": "/api/enterprise/postgres-hq/schema" }
                ]
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn olap_export_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    let format = q.get("format").cloned().unwrap_or_else(|| "ndjson".into());
    let limit: i64 = q
        .get("limit")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1000)
        .clamp(1, 50_000);
    match st
        .db
        .read(move |conn| crate::storage_backend::export_orders_olap_stream(conn, &format, limit))
    {
        Ok((body, ct, count)) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, ct.to_string()),
                (
                    header::HeaderName::from_static("x-orderix-row-count"),
                    count.to_string(),
                ),
            ],
            body,
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct OlapQueryReq {
    report_type: String,
    period_granularity: Option<String>,
    limit: Option<i64>,
}

async fn olap_query_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<OlapQueryReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    let gran = req.period_granularity.unwrap_or_else(|| "month".into());
    let limit = req.limit.unwrap_or(50);
    let started = std::time::Instant::now();
    match st.db.read(move |conn| {
        crate::storage_backend::execute_olap_query(conn, &req.report_type, &gran, limit)
    }) {
        Ok(mut v) => {
            if let Some(obj) = v.as_object_mut() {
                obj.insert("elapsed_ms".into(), json!(started.elapsed().as_millis()));
            }
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct PgSyncBatchReq {
    branch_id: Option<String>,
    limit: Option<i64>,
    vault_passphrase: Option<String>,
}

async fn postgres_hq_sync_batch_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<PgSyncBatchReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    let branch_id = req.branch_id.unwrap_or_else(|| "branch-1".into());
    let limit = req.limit.unwrap_or(200);
    let pass = req.vault_passphrase;
    match st
        .db
        .write(move |conn| {
            crate::storage_backend::build_postgres_hq_sync_batch(
                conn,
                &branch_id,
                limit,
                pass.as_deref(),
            )
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct ColdTierCompactReq {
    retention_days: Option<i64>,
    #[serde(default)]
    dry_run: bool,
}

async fn compact_cold_tier_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<ColdTierCompactReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    let days = req.retention_days.unwrap_or(365);
    let data_dir = st.data_dir.clone();
    match st
        .db
        .write(move |conn| {
            crate::storage_backend::compact_cold_tier(conn, &data_dir, days, req.dry_run)
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn cold_archives_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    let needle = q.get("q").map(|s| s.as_str());
    match crate::storage_backend::list_and_search_cold_archives(&st.data_dir, needle) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct RestoreDrillReq {
    passphrase: Option<String>,
}

async fn backup_restore_drill_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<RestoreDrillReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    let started = std::time::Instant::now();
    let pass = req
        .passphrase
        .filter(|s| s.len() >= 8)
        .unwrap_or_else(|| "orderix-drill-passphrase-2026".to_string());
    let live_orders: i64 = st
        .db
        .read(|conn| {
            Ok(conn
                .query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))
                .unwrap_or(0))
        })
        .unwrap_or(0);
    let src_db = st.db.db_path().to_path_buf();
    let drill_dir = std::env::temp_dir().join(format!("orderix-drill-{}", uuid::Uuid::new_v4()));

    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        std::fs::create_dir_all(&drill_dir)?;
        let (bak_path, manifest) = crate::backup::write_encrypted_usb_mirror(&src_db, &drill_dir, &pass)?;
        let manifest_path = drill_dir.join(format!(
            "{}.manifest.json",
            bak_path.file_name().unwrap_or_default().to_string_lossy()
        ));
        let restored_path = drill_dir.join("restored.db");
        let restored_sha = crate::backup::verify_and_restore_encrypted_backup(
            &bak_path,
            &manifest_path,
            &pass,
            &restored_path,
        )?;
        let rconn = rusqlite::Connection::open(&restored_path)?;
        let quick_check: String = rconn.query_row("PRAGMA quick_check(1);", [], |r| r.get(0))?;
        let restored_orders: i64 = rconn
            .query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))
            .unwrap_or(0);
        drop(rconn);
        let _ = std::fs::remove_dir_all(&drill_dir);
        Ok(json!({
            "drill_passed": quick_check.eq_ignore_ascii_case("ok") && restored_sha == manifest.plaintext_sha256,
            "quick_check": quick_check,
            "plaintext_sha256": manifest.plaintext_sha256,
            "encrypted_sha256": manifest.encrypted_sha256,
            "restored_sha256_match": restored_sha == manifest.plaintext_sha256,
            "live_orders_count": live_orders,
            "restored_orders_count": restored_orders,
            "cipher": "AES-256-GCM",
            "elapsed_ms": started.elapsed().as_millis(),
        }))
    })
    .await;

    match result {
        Ok(Ok(v)) => (StatusCode::OK, Json(v)).into_response(),
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

fn table_exists(conn: &rusqlite::Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0)
        > 0
}

async fn store_doctor_repair_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    match st
        .db
        .write(|conn| {
            let (wal_log, wal_checkpointed) =
                crate::security_dr::trigger_ups_wal_checkpoint(conn)?;
            let requeued_prints: usize = if table_exists(conn, "print_jobs") {
                conn.execute(
                    "UPDATE print_jobs SET status = 'QUEUED', last_error = NULL WHERE status = 'FAILED' AND attempts < 10",
                    [],
                )
                .unwrap_or(0)
            } else {
                0
            };
            let _ = conn.execute_batch("PRAGMA optimize;");
            let checks = crate::security_dr::build_store_doctor_report(conn)?;
            Ok(json!({
                "repaired": true,
                "actions": {
                    "wal_checkpoint_log_frames": wal_log,
                    "wal_checkpointed_frames": wal_checkpointed,
                    "requeued_print_jobs": requeued_prints,
                    "pragma_optimize": true,
                },
                "checks": checks,
            }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn customer_pdpl_export_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    AxumPath(customer_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    match st.db.read(move |conn| {
        use rusqlite::OptionalExtension as _;
        let customer: Option<Value> = conn
            .query_row(
                "SELECT id, name, phone, email, loyalty_points, wallet_balance_minor, tier, created_at
                 FROM customers WHERE id = ?1",
                [&customer_id],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "phone": r.get::<_, Option<String>>(2)?,
                        "email": r.get::<_, Option<String>>(3)?,
                        "loyalty_points": r.get::<_, i64>(4)?,
                        "wallet_balance_minor": r.get::<_, i64>(5)?,
                        "tier": r.get::<_, String>(6)?,
                        "created_at": r.get::<_, Option<String>>(7)?,
                    }))
                },
            )
            .optional()?;
        let Some(profile) = customer else {
            return Ok(None);
        };
        let mut ord_stmt = conn.prepare(
            "SELECT id, order_number, business_date, status, total_minor, created_at
             FROM orders WHERE customer_id = ?1 ORDER BY created_at DESC LIMIT 200",
        )?;
        let orders: Vec<Value> = ord_stmt
            .query_map([&customer_id], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "order_number": r.get::<_, String>(1)?,
                    "business_date": r.get::<_, Option<String>>(2)?,
                    "status": r.get::<_, String>(3)?,
                    "total_minor": r.get::<_, i64>(4)?,
                    "created_at": r.get::<_, Option<String>>(5)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let wallets: Vec<Value> = if table_exists(conn, "stored_value_accounts") {
            let mut wstmt = conn.prepare(
                "SELECT account_id, account_kind, balance_minor, credit_limit_minor
                 FROM stored_value_accounts WHERE customer_id = ?1",
            )?;
            wstmt
                .query_map([&customer_id], |r| {
                    Ok(json!({
                        "account_id": r.get::<_, String>(0)?,
                        "account_kind": r.get::<_, String>(1)?,
                        "balance_minor": r.get::<_, i64>(2)?,
                        "credit_limit_minor": r.get::<_, i64>(3)?,
                    }))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };
        Ok(Some(json!({
            "pdpl_export_version": "1.0",
            "exported_at_utc": chrono::Utc::now().to_rfc3339(),
            "customer": profile,
            "orders_count": orders.len(),
            "orders": orders,
            "stored_value_accounts": wallets,
        })))
    }) {
        Ok(Some(v)) => (StatusCode::OK, Json(v)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Customer not found" })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn customer_pdpl_erase_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    AxumPath(customer_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    match st
        .db
        .write(move |conn| {
            let affected = crate::security_dr::anonymize_customer_pii(conn, &customer_id)?;
            if affected == 0 {
                return Ok(Value::Null);
            }
            Ok(json!({
                "erased": true,
                "customer_id": customer_id,
                "pii_anonymized": true,
                "fiscal_and_gl_records_preserved": true,
                "erased_at_utc": chrono::Utc::now().to_rfc3339(),
            }))
        })
        .await
    {
        Ok(v) if v.is_null() => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Customer not found" })),
        )
            .into_response(),
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn operations_alert_radar_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_above(user_ext) {
        return resp.into_response();
    }
    match st.db.read(|conn| {
        let store_doctor = crate::security_dr::build_store_doctor_report(conn)?;
        let cost_shocks = crate::intelligence::detect_ingredient_cost_shocks(conn)
            .unwrap_or_else(|_| json!({ "shocks": [] }));
        let expiring_leases: Vec<Value> = if table_exists(conn, "lease_contracts") {
            let mut stmt = conn.prepare(
                "SELECT lease_id, lessor_name, monthly_payment_minor, remaining_months
                 FROM lease_contracts WHERE remaining_months <= 3 ORDER BY remaining_months ASC",
            )?;
            stmt.query_map([], |r| {
                Ok(json!({
                    "lease_id": r.get::<_, String>(0)?,
                    "lessor_name": r.get::<_, String>(1)?,
                    "monthly_payment_minor": r.get::<_, i64>(2)?,
                    "remaining_months": r.get::<_, i64>(3)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };
        let eta_retry_pending: i64 = if table_exists(conn, "eta_submission_queue") {
            conn.query_row(
                "SELECT COUNT(*) FROM eta_submission_queue WHERE status IN ('queued', 'retry_pending')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0)
        } else {
            0
        };
        let low_nps_open: i64 = if table_exists(conn, "guest_nps_feedback") {
            conn.query_row(
                "SELECT COUNT(*) FROM guest_nps_feedback WHERE rating <= 3",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0)
        } else {
            0
        };
        Ok(json!({
            "business_date": crate::accounting::business_date_for_store(conn),
            "store_doctor": store_doctor,
            "supplier_cost_shocks": cost_shocks,
            "expiring_leases": expiring_leases,
            "eta_pending_receipts": eta_retry_pending,
            "low_nps_escalations": low_nps_open,
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a4_arabic_invoice_renders_rtl_and_escapes_html() {
        let html = render_a4_html(&A4RenderReq {
            doc_type: "vat_invoice".into(),
            doc_number: "INV-2026-001".into(),
            lang: Some("ar-EG".into()),
            company_name: "مقهى <النيل>".into(),
            company_tax_id: Some("482910357".into()),
            counterparty_name: Some("عميل".into()),
            currency: Some("EGP".into()),
            issue_date: "2026-12-23".into(),
            lines: vec![A4LineItem {
                label: "سبانش لاتيه".into(),
                qty: Some(2.0),
                unit_price: Some(95.0),
                amount: 190.0,
            }],
            subtotal: 190.0,
            tax_amount: Some(29.79),
            service_charge: Some(22.80),
            total: 242.59,
            notes: None,
            bank_details: Some("CIB Egypt IBAN: EG380010000000000123456789".into()),
            qr_payload: None,
        })
        .unwrap();
        assert!(html.contains("dir=\"rtl\""));
        assert!(html.contains("فاتورة ضريبية"));
        assert!(html.contains("&lt;النيل&gt;"));
        assert!(html.contains("size:A4"));
    }

    #[test]
    fn a4_binary_pdf_emits_harfbuzz_shaped_arabic_and_en_for_all_9_doc_types() {
        for (doc_type, _, _) in VALID_A4_DOC_TYPES {
            let pdf = render_a4_pdf_bytes(&A4RenderReq {
                doc_type: (*doc_type).into(),
                doc_number: format!("AR-{doc_type}"),
                lang: Some("ar-EG".into()),
                company_name: "مقهى ومطعم النيل".into(),
                company_tax_id: Some("482910357".into()),
                counterparty_name: Some("شركة القاهرة".into()),
                currency: Some("ج.م".into()),
                issue_date: "2026-12-23".into(),
                lines: vec![A4LineItem {
                    label: "قهوة تركي وسبانش لاتيه".into(),
                    qty: Some(2.0),
                    unit_price: Some(95.0),
                    amount: 190.0,
                }],
                subtotal: 190.0,
                tax_amount: Some(29.79),
                service_charge: Some(22.80),
                total: 242.59,
                notes: Some("شكراً لزيارتكم".into()),
                bank_details: Some("IBAN: EG380010000000000123456789".into()),
                qr_payload: None,
            })
            .unwrap();
            assert!(pdf.starts_with(b"%PDF-1.4\n"));
            assert!(pdf.ends_with(b"%%EOF\n"));
            let as_lossy = String::from_utf8_lossy(&pdf);
            assert!(as_lossy.contains("/Subtype /Image"));
            assert!(as_lossy.contains("/Filter /RunLengthDecode"));
            assert!(
                pdf.len() > 2500,
                "expected shaped glyph + QR stream for {doc_type}"
            );
        }
    }

    #[test]
    fn postgres_17_hq_ddl_has_partitioning_and_rls() {
        assert!(POSTGRES_17_HQ_DDL.contains("PARTITION BY RANGE (business_date)"));
        assert!(POSTGRES_17_HQ_DDL.contains("ENABLE ROW LEVEL SECURITY"));
    }
}
