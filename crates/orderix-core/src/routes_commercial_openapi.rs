use axum::Router;
use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use base64::Engine as _;
use ed25519_dalek::{Signer as _, SigningKey};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

use crate::psp_registry::hmac_sha256_hex;
use crate::security::AuthenticatedUser;
use crate::server::AppState;

pub fn build_commercial_openapi_router() -> Router<AppState> {
    Router::new()
        .route("/api/openapi.json", get(openapi_spec_handler))
        .route(
            "/api/integrations/webhooks",
            get(list_webhooks_handler).post(register_webhook_handler),
        )
        .route(
            "/api/integrations/webhooks/test",
            post(test_webhook_dispatch_handler),
        )
        .route("/api/commercial/legal/{doc_id}", get(legal_doc_handler))
        .route(
            "/api/commercial/licenses",
            get(list_issued_licenses_handler),
        )
        .route(
            "/api/commercial/licenses/issue",
            post(issue_reseller_license_handler),
        )
        .route(
            "/api/commercial/resellers/commissions",
            get(reseller_commissions_handler),
        )
}

fn require_admin_or_owner(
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

pub fn ensure_commercial_tables(conn: &rusqlite::Connection) -> anyhow::Result<()> {
    if conn.is_readonly(rusqlite::MAIN_DB).unwrap_or(false) {
        return Ok(());
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS integration_webhooks (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            target_url TEXT NOT NULL,
            events_csv TEXT NOT NULL,
            signing_secret TEXT NOT NULL,
            is_active INTEGER NOT NULL DEFAULT 1,
            last_status INTEGER,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS issued_reseller_licenses (
            license_id TEXT PRIMARY KEY,
            customer_name TEXT NOT NULL,
            hwid TEXT NOT NULL,
            tier TEXT NOT NULL,
            edition TEXT NOT NULL,
            expires_at_utc TEXT,
            price_minor INTEGER NOT NULL,
            currency TEXT NOT NULL,
            reseller_id TEXT,
            commission_bps INTEGER NOT NULL DEFAULT 0,
            commission_minor INTEGER NOT NULL DEFAULT 0,
            envelope_json TEXT NOT NULL,
            issued_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

/// Generates a complete OpenAPI 3.1.0 specification covering OrderiX POS, KDS, Fiscal, PSPs,
/// Payroll/EWA, Inventory, GL/Finance, A4 PDFs, OLAP, Blueprints, No-Code, and Webhooks.
pub fn build_openapi_31_spec() -> Value {
    let op = |summary: &str, tag: &str| {
        json!({
            "summary": summary,
            "tags": [tag],
            "responses": { "200": { "description": "Success" } }
        })
    };
    let mut paths = serde_json::Map::new();
    let mut add = |path: &str, val: Value| {
        paths.insert(path.to_string(), val);
    };
    add(
        "/api/health",
        json!({ "get": op("Health & WAL readiness probe", "System") }),
    );
    add(
        "/api/openapi.json",
        json!({ "get": op("OpenAPI 3.1.0 specification", "Integrations") }),
    );
    add(
        "/api/integrations/webhooks",
        json!({
            "get": op("List outbound n8n/Zapier/BI webhook subscriptions", "Integrations"),
            "post": op("Register outbound HMAC-signed webhook subscription", "Integrations")
        }),
    );
    add(
        "/api/integrations/webhooks/test",
        json!({
            "post": op("Dispatch signed test event to webhook endpoint", "Integrations")
        }),
    );
    add(
        "/api/orders",
        json!({
            "get": op("List orders (open visibility across authorized staff)", "POS"),
            "post": op("Create order with compound regional tax & store timezone", "POS")
        }),
    );
    add(
        "/api/bills",
        json!({
            "get": op("Paginated bills ledger", "Billing"),
            "post": op("Issue bill for order", "Billing")
        }),
    );
    add(
        "/api/kds/orders",
        json!({ "get": op("Active Kitchen Display System tickets", "KDS") }),
    );
    add(
        "/api/cash-sessions/current",
        json!({ "get": op("Current shift expected cash & float", "Shifts") }),
    );
    add(
        "/api/cash-closures",
        json!({ "get": op("Paginated Z-report shift closures", "Shifts") }),
    );
    add(
        "/api/currency/catalog",
        json!({ "get": op("All 162 ISO 4217 currencies with 0/2/3 decimals & RTL symbols", "Currency") }),
    );
    add(
        "/api/payments/fx/convert",
        json!({ "post": op("Multi-currency tourist FX conversion & local change", "Currency") }),
    );
    add(
        "/api/payments/fx/checkout",
        json!({ "post": op("Multi-currency tender settlement with realized FX GL posting", "Currency") }),
    );
    add(
        "/api/payments/psps",
        json!({ "get": op("23 regional & global PSP adapters", "PSPs") }),
    );
    add(
        "/api/payments/psps/{provider}/charge",
        json!({ "post": op("Idempotent PSP payment intent / terminal charge", "PSPs") }),
    );
    add(
        "/api/payments/psps/{provider}/refund",
        json!({ "post": op("Partial or full PSP refund", "PSPs") }),
    );
    add(
        "/api/payments/psps/{provider}/provider-payload",
        json!({ "post": op("Native wire-format PSP request builder", "PSPs") }),
    );
    add(
        "/api/payments/reconcile-payouts",
        json!({ "post": op("Auto-reconcile bank/wallet/PSP & Talabat/elmenus aggregator batches", "PSPs") }),
    );
    add(
        "/api/fiscal/eta/v12/submit",
        json!({ "post": op("Egypt ETA e-Receipt v1.2 OAuth2 submission + offline retry queue", "Fiscal") }),
    );
    add(
        "/api/fiscal/global/authorities",
        json!({ "get": op("Supported global fiscal authorities & schemas", "Fiscal") }),
    );
    add(
        "/api/fiscal/global/{country}/build",
        json!({ "post": op("Build & validate global fiscal payload (ZATCA, 54-FZ, NFC-e, CFDI 4.0, GIB, eTIMS, GST, QR-Bill)", "Fiscal") }),
    );
    add(
        "/api/documents/a4/render",
        json!({ "post": op("Render 9 branded A4 EN/AR RTL HTML documents", "Documents") }),
    );
    add(
        "/api/documents/a4/pdf",
        json!({ "post": op("Generate HarfBuzz Cairo-shaped A4 Arabic/English binary PDF 1.4 with QR", "Documents") }),
    );
    add(
        "/api/hr/payroll/egypt-nosi",
        json!({ "post": op("Egypt NOSI social insurance calculator", "Payroll") }),
    );
    add(
        "/api/hr/payroll/egypt-income-tax",
        json!({ "post": op("Egypt unified payroll progressive income tax + NOSI slip", "Payroll") }),
    );
    add(
        "/api/hr/payroll/export/pain001",
        json!({ "post": op("ISO 20022 pain.001.001.03 bank salary bulk XML", "Payroll") }),
    );
    add(
        "/api/hr/payroll/export/wps-sif",
        json!({ "post": op("GCC / KSA Mudad / UAE MOHRE WPS SIF export", "Payroll") }),
    );
    add(
        "/api/hr/payroll/statutory-export/{country}",
        json!({ "post": op("Global statutory payroll export generator", "Payroll") }),
    );
    add(
        "/api/hr/ewa/advance",
        json!({ "post": op("Khazna / NowPay / Axis / Telda earned-wage-access salary advance sync", "Payroll") }),
    );
    add(
        "/api/analytics/olap/summary",
        json!({ "get": op("Multi-year OLAP revenue & channel summary", "Analytics") }),
    );
    add(
        "/api/analytics/olap/query",
        json!({ "post": op("Columnar OLAP P&L, cohorts, menu engineering & co-purchase query", "Analytics") }),
    );
    add(
        "/api/enterprise/storage/compact-cold-tier",
        json!({ "post": op("10-year cold-tier log archival & SQLite compaction", "Storage") }),
    );
    add(
        "/api/enterprise/storage/cold-archives",
        json!({ "get": op("List & search cold-tier archives", "Storage") }),
    );
    add(
        "/api/enterprise/postgres-hq/sync-batch",
        json!({ "post": op("Generate PostgreSQL 17 idempotent HQ replication batch", "Storage") }),
    );
    add(
        "/api/failover/status",
        json!({ "get": op("LAN Primary/Warm-Standby heartbeat & epoch fencing status", "Failover") }),
    );
    add(
        "/api/failover/heartbeat",
        json!({ "post": op("Primary hub heartbeat & split-brain epoch fencing", "Failover") }),
    );
    add(
        "/api/failover/reconcile-events",
        json!({ "post": op("Idempotent failover event replay", "Failover") }),
    );
    add(
        "/api/backup/restore-drill",
        json!({ "post": op("3-2-1 AES-256-GCM encrypted backup & restore verification drill", "Resilience") }),
    );
    add(
        "/api/os/blueprints",
        json!({ "get": op("5 1-click vertical starter blueprints", "BusinessOS") }),
    );
    add(
        "/api/os/modules",
        json!({ "get": op("12 pluggable .orxmod WASI/OS business modules", "BusinessOS") }),
    );
    add(
        "/api/os/nocode/workflows",
        json!({ "get": op("No-code trigger -> condition -> action automations", "BusinessOS") }),
    );
    add(
        "/api/ontology/graph",
        json!({ "get": op("Unified Palantir-grade entity ontology graph", "Ontology") }),
    );
    add(
        "/api/public/pickup-board",
        json!({ "get": op("Public EN/AR Pickup TV Queue Board & 86 ticker", "Moats") }),
    );
    add(
        "/api/security/fraud-alerts",
        json!({ "get": op("Real-time cashier fraud alerts & staff risk scores", "Security") }),
    );
    add(
        "/api/catalog/upsell",
        json!({ "get": op("Margin-aware co-purchase upsell recommendations", "Catalog") }),
    );
    add(
        "/api/fleet/provision-bundle",
        json!({ "post": op("Signed zero-touch fleet provisioning bundle", "Fleet") }),
    );
    add(
        "/api/commercial/licenses/issue",
        json!({ "post": op("Issue Ed25519 .orxlic license & track reseller commission", "Commercial") }),
    );
    add(
        "/api/commercial/legal/{doc_id}",
        json!({ "get": op("EULA, SLA, PDPL/GDPR Privacy Policy & EN/AR Cashier Cheat Sheets", "Commercial") }),
    );
    add(
        "/api/mcp/2026-07-28",
        json!({ "post": op("22-tool offline Arabic/English Owner AI MCP JSON-RPC server", "AI") }),
    );

    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "OrderiX Sovereign Business OS & POS API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Offline-first Unified POS, KDS, ERP, Double-Entry GL, Global Fiscal, Omnichannel PSP, Payroll/EWA, OLAP & No-Code Automation API (ready for n8n, Zapier, Make, Power BI, and Excel Power Query)."
        },
        "servers": [
            { "url": "http://127.0.0.1:3001", "description": "Local Primary Hub (Offline-First)" }
        ],
        "components": {
            "securitySchemes": {
                "bearerAuth": { "type": "http", "scheme": "bearer", "bearerFormat": "JWT" }
            }
        },
        "security": [{ "bearerAuth": [] }],
        "paths": paths
    })
}

async fn openapi_spec_handler() -> impl IntoResponse {
    (StatusCode::OK, Json(build_openapi_31_spec()))
}

#[derive(Deserialize)]
struct RegisterWebhookReq {
    name: String,
    target_url: String,
    events: Vec<String>,
    signing_secret: Option<String>,
}

async fn list_webhooks_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Err(resp) = require_admin_or_owner(user_ext) {
        return resp.into_response();
    }
    match st.db.read(|conn| {
        let _ = ensure_commercial_tables(conn);
        let mut stmt = conn.prepare(
            "SELECT id, name, target_url, events_csv, is_active, last_status, created_at
             FROM integration_webhooks ORDER BY created_at DESC",
        )?;
        let rows: Vec<Value> = stmt
            .query_map([], |r| {
                let ev: String = r.get(3)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "target_url": r.get::<_, String>(2)?,
                    "events": ev.split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>(),
                    "is_active": r.get::<_, i64>(4)? != 0,
                    "last_status": r.get::<_, Option<i64>>(5)?,
                    "created_at": r.get::<_, String>(6)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "count": rows.len(), "webhooks": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn register_webhook_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<RegisterWebhookReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_admin_or_owner(user_ext) {
        return resp.into_response();
    }
    let url = req.target_url.trim().to_string();
    if req.name.trim().is_empty()
        || !(url.starts_with("https://")
            || url.starts_with("http://127.0.0.1")
            || url.starts_with("http://localhost"))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "name is required and target_url must use https:// (or localhost for local n8n)" })),
        )
            .into_response();
    }
    let id = format!("whk-{}", uuid::Uuid::new_v4());
    let events_csv = if req.events.is_empty() {
        "order.completed,shift.closed,inventory.low,fraud.alert".to_string()
    } else {
        req.events.join(",")
    };
    let secret = req
        .signing_secret
        .filter(|s| s.len() >= 12)
        .unwrap_or_else(|| {
            format!(
                "whsec_{}",
                uuid::Uuid::new_v4().to_string().replace('-', "")
            )
        });
    match st
        .db
        .write({
            let id = id.clone();
            let secret = secret.clone();
            let events_csv = events_csv.clone();
            move |conn| {
                ensure_commercial_tables(conn)?;
                conn.execute(
                    "INSERT INTO integration_webhooks (id, name, target_url, events_csv, signing_secret, is_active)
                     VALUES (?1, ?2, ?3, ?4, ?5, 1)",
                    rusqlite::params![id, req.name.trim(), url, events_csv, secret],
                )?;
                Ok(json!({
                    "id": id,
                    "name": req.name.trim(),
                    "target_url": url,
                    "events": events_csv.split(',').collect::<Vec<_>>(),
                    "signing_secret": secret,
                }))
            }
        })
        .await
    {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct TestWebhookReq {
    webhook_id: String,
    event: Option<String>,
}

async fn test_webhook_dispatch_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<TestWebhookReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_admin_or_owner(user_ext) {
        return resp.into_response();
    }
    let hook = st
        .db
        .read({
            let wid = req.webhook_id.clone();
            move |conn| {
                use rusqlite::OptionalExtension as _;
                let _ = ensure_commercial_tables(conn);
                Ok(conn
                    .query_row(
                        "SELECT target_url, signing_secret FROM integration_webhooks WHERE id = ?1",
                        [&wid],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                    )
                    .optional()?)
            }
        })
        .ok()
        .flatten();
    let Some((target_url, secret)) = hook else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Webhook subscription not found" })),
        )
            .into_response();
    };
    let event_name = req.event.unwrap_or_else(|| "order.completed".to_string());
    let payload = json!({
        "event": event_name,
        "delivery_id": uuid::Uuid::new_v4().to_string(),
        "timestamp": chrono::Utc::now().to_rfc3339(),
        "data": { "sample": true, "source": "orderix" }
    })
    .to_string();
    let sig = hmac_sha256_hex(&secret, payload.as_bytes());

    let mut delivered = false;
    let mut status_code: i64 = 0;
    if let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        && let Ok(res) = client
            .post(&target_url)
            .header("Content-Type", "application/json")
            .header("X-OrderiX-Event", &event_name)
            .header("X-OrderiX-Signature-256", format!("sha256={sig}"))
            .body(payload)
            .send()
            .await
    {
        status_code = res.status().as_u16() as i64;
        delivered = res.status().is_success();
    }
    let _ = st
        .db
        .write({
            let wid = req.webhook_id.clone();
            move |conn| {
                let _ = conn.execute(
                    "UPDATE integration_webhooks SET last_status = ?1 WHERE id = ?2",
                    rusqlite::params![status_code, wid],
                );
                Ok(json!({}))
            }
        })
        .await;
    (
        StatusCode::OK,
        Json(json!({
            "webhook_id": req.webhook_id,
            "delivered": delivered,
            "remote_http_status": status_code,
            "signature_header": format!("sha256={sig}"),
        })),
    )
        .into_response()
}

fn legal_doc_content(
    doc_id: &str,
) -> Option<(&'static str, &'static str, &'static str, &'static str)> {
    match doc_id.trim().to_ascii_lowercase().as_str() {
        "eula" => Some((
            "OrderiX End-User License Agreement (EULA)",
            "اتفاقية ترخيص المستخدم النهائي لنظام OrderiX",
            "1. Perpetual Offline Operation: Customer retains full local ownership of their SQLite database and business records without mandatory cloud fees.\n2. Hardware-Bound Activation: Each .orxlic Ed25519 license activates the licensed terminal/branch tier (Trial, Monthly, Annual, or Perpetual).\n3. Anti-Tamper & Reverse Engineering: Modifying cryptographic license verification or redistributing proprietary binaries is prohibited.\n4. Data Safety Guarantee: Upgrades preserve local customer data via automatic pre-migration snapshots.",
            "١. التشغيل المحلي الدائم دون إنترنت: يحتفظ العميل بملكية كاملة لقاعدة بياناته وسجلاته المالية محلياً دون أي رسوم سحابية إلزامية.\n٢. التفعيل المرتبط بالجهاز: كل ملف ترخيص (.orxlic) موقع رقمياً بـ Ed25519 يفعّل الفئة المحددة (تجريبي، شهري، سنوي، أو مدى الحياة).\n٣. الحماية الفكرية: يُحظر التلاعب بآليات التحقق التشفيري أو إعادة توزيع النسخ التجارية دون ترخيص.\n٤. ضمان سلامة البيانات: تحافظ التحديثات على كافة بيانات العميل عبر نسخ احتياطي تلقائي قبل أي ترقية.",
        )),
        "sla" => Some((
            "OrderiX Service Level & Support Agreement (SLA)",
            "اتفاقية مستوى الخدمة والدعم الفني (SLA)",
            "1. Local POS Uptime Target: 99.99% offline local availability (zero dependency on external internet).\n2. LAN Warm-Standby Recovery: Automatic <5s standby failover promotion on primary hardware loss.\n3. Backup RPO/RTO: 3-2-1 AES-256-GCM encrypted snapshots on shift close; <3 minute local restore time verified by automated restore drills.\n4. Support Response Tiers: P0 Store-Down < 1 hour (with 1-click scrubbed diagnostic bundle); P1 Fiscal/Payment < 4 hours; P2 General < 24 hours.",
            "١. جاهزية نقطة البيع المحلية: استمرارية عمل محلي ٩٩.٩٩٪ بدون إنترنت.\n٢. التعافي التلقائي عبر الشبكة المحلية: ترقية الجهاز الاحتياطي خلال أقل من ٥ ثوانٍ عند تعطل الجهاز الرئيسي.\n٣. النسخ الاحتياطي والاستعادة: تشفير AES-256-GCM بنظام 3-2-1 مع فحص استعادة آلي في أقل من ٣ دقائق.\n٤. أوقات استجابة الدعم: الحالات الحرجة P0 خلال أقل من ساعة باستخدام حزمة التشخيص المنقّاة من البيانات الشخصية.",
        )),
        "privacy_pdpl_gdpr" => Some((
            "OrderiX Privacy Policy (Egypt Law 151/2020 PDPL & EU GDPR Compliant)",
            "سياسة الخصوصية وحماية البيانات الشخصية (قانون ١٥١ لسنة ٢٠٢٠ و GDPR)",
            "1. Data Minimization & Local Sovereignty: Guest names, phone numbers, and loyalty balances stay on the merchant's encrypted local hardware by default.\n2. Subject Access Right (Export): Full machine-readable JSON export via GET /api/customers/{id}/pdpl-export.\n3. Right to Erasure (Anonymization): One-click PII scrubbing via POST /api/customers/{id}/pdpl-erase anonymizes name/phone/email while preserving immutable statutory tax & GL totals.\n4. Scrubbed Telemetry: Diagnostic bundles strip all customer PII, tokens, and API secrets prior to export.",
            "١. السيادة المحلية للبيانات: تُحفظ بيانات العملاء وأرقام الهواتف ونقاط الولاء محلياً داخل منشأة التاجر بشكل افتراضي.\n٢. حق الحصول على البيانات: تصدير كامل لملف العميل بصيغة JSON عبر مسار pdpl-export.\n٣. حق المحو وإخفاء الهوية: مسح البيانات الشخصية بضغطة واحدة عبر مسار pdpl-erase مع الحفاظ على سلامة القيود المحاسبية والضريبية الإلزامية.\n٤. تنقية حزم الدعم: خلوّ تام لحزم التشخيص من أي أرقام هواتف أو بريد إلكتروني أو مفاتيح سرية.",
        )),
        "cashier_cheatsheet_en_ar" => Some((
            "OrderiX Cashier & Shift Manager Quick-Start Cheat Sheet",
            "الدليل السريع للكاشير ومدير الوردية — OrderiX",
            "• Open Shift: Enter opening cash float -> Verify Store Doctor green check.\n• Fast Order: Scan barcode or search in Arabic/Arabizi (e.g. 'ahwa', 'shisha', 'latte') -> Select Dine-In (12% Svc + 14% VAT) or Takeaway (14% VAT).\n• Split / Hold / Transfer: Park ticket on Hold, Split by Equal/Amount/Seat, or Transfer table in 2 taps.\n• Multi-Currency & Gift Cards: Accept EGP, USD, EUR, GBP, SAR (auto local-currency change) or scan QR Gift Card.\n• End of Shift (24/7): Count drawer blind -> Submit Z-Report (supports 3+ shifts per day) -> USB encrypted backup runs automatically.",
            "• فتح الوردية: أدخل عهدة الكاش الافتتاحية وتأكد من علامة الفحص الأخضر (Store Doctor).\n• تسجيل طلب سريع: امسح الباركود أو ابحث بالعربية أو الفرانكو (مثل ahwa أو shisha) ← اختر صالة (١٢٪ خدمة + ١٤٪ ضريبة) أو تيك أواي (١٤٪ ضريبة).\n• تقسيم / تعليق / نقل طاولة: تعليق الفاتورة أو تقسيمها أو نقلها لطاولة أخرى بضغطتين.\n• العملات المتعددة وبطاقات الهدايا: قبول الجنيه والدولار واليورو والريال مع حساب الباقي بالجنيه تلقائياً.\n• إغلاق الوردية (٢٤/٧): جرد الكاش الأعمى ← إصدار تقرير Z (يدعم ٣ ورديات أو أكثر يومياً) مع نسخ احتياطي مشفر تلقائياً.",
        )),
        "hardware_checklist" => Some((
            "OrderiX Physical Hardware Certification Checklist",
            "قائمة فحص واعتماد الأجهزة الطرفية — OrderiX",
            "[ ] 58mm / 76mm / 80mm Thermal Printer (TCP :9100 / USB / Spooler) — Arabic Cairo HarfBuzz GS v 0 test receipt crisp\n[ ] RJ11 Cash Drawer Kick — Opens reliably on cash settlement, logs no-sale opens\n[ ] USB HID Barcode Scanner — Instant SKU & weight-embedded EAN-13 add (<10ms)\n[ ] RS-232 / USB Scale — Live gram/kilogram tare & weight capture\n[ ] Customer Display / Kiosk / Pickup TV — RTL Arabic contrast & >=48px touch targets\n[ ] PKCS#11 USB Fiscal e-Seal Token & RTSP DVR Bookmarking — Run scripts/bench/*.sh on target terminal",
            "[ ] طابعة حرارية 58/76/80 مم (شبكة 9100 أو USB) — طباعة عربية متصلة واضحة بخط Cairo\n[ ] درج النقدية RJ11 — فتح تلقائي عند الدفع النقدي مع تسجيل الفتح بدون بيع\n[ ] قارئ الباركود USB — إضافة فورية للأصناف وباركود الميزان EAN-13\n[ ] الميزان الإلكتروني — قراءة الوزن الصافي بالجرام والكيلوجرام\n[ ] شاشة العميل والكشك وشاشة استلام الطلبات — وضوح التباين وأزرار لمس أكبر من ٤٨ بكسل\n[ ] ختم الفاتورة الإلكترونية USB PKCS#11 وربط كاميرات المراقبة RTSP",
        )),
        _ => None,
    }
}

async fn legal_doc_handler(
    AxumPath(doc_id): AxumPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let Some((title_en, title_ar, body_en, body_ar)) = legal_doc_content(&doc_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": "Unknown document",
                "available": ["eula", "sla", "privacy_pdpl_gdpr", "cashier_cheatsheet_en_ar", "hardware_checklist"]
            })),
        )
            .into_response();
    };
    if q.get("format")
        .is_some_and(|f| f.eq_ignore_ascii_case("html"))
    {
        let html = format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title_en}</title>\
<style>@page{{size:A4;margin:15mm}}body{{font-family:system-ui,'Cairo',sans-serif;max-width:900px;margin:24px auto;padding:0 16px;color:#0f172a}}\
.grid{{display:grid;grid-template-columns:1fr 1fr;gap:24px}}.box{{border:1px solid #cbd5e1;border-radius:10px;padding:18px;white-space:pre-line;line-height:1.6}}</style></head>\
<body><h1>{title_en}</h1><h2 dir=\"rtl\">{title_ar}</h2>\
<div class=\"grid\"><div class=\"box\" dir=\"ltr\">{body_en}</div><div class=\"box\" dir=\"rtl\">{body_ar}</div></div></body></html>"
        );
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            html,
        )
            .into_response();
    }
    (
        StatusCode::OK,
        Json(json!({
            "doc_id": doc_id,
            "title_en": title_en,
            "title_ar": title_ar,
            "body_en": body_en,
            "body_ar": body_ar,
            "printable_html_url": format!("/api/commercial/legal/{doc_id}?format=html"),
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct IssueLicenseReq {
    customer_name: String,
    hwid: Option<String>,
    tier: String, // trial | 1m | 1y | forever
    edition: Option<String>,
    price_minor: Option<i64>,
    currency: Option<String>,
    reseller_id: Option<String>,
    commission_bps: Option<i64>,
}

async fn issue_reseller_license_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<IssueLicenseReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_admin_or_owner(user_ext) {
        return resp.into_response();
    }
    let tier = req.tier.trim().to_ascii_lowercase();
    let days_opt: Option<i64> = match tier.as_str() {
        "trial" => Some(14),
        "1m" | "monthly" => Some(30),
        "1y" | "annual" => Some(365),
        "forever" | "perpetual" => None,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "tier must be trial, 1m, 1y, or forever" })),
            )
                .into_response();
        }
    };
    if req.customer_name.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "customer_name is required" })),
        )
            .into_response();
    }

    let hwid = req
        .hwid
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(crate::license::get_hardware_fingerprint);
    let edition = req
        .edition
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "enterprise".to_string());
    let currency = req
        .currency
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "EGP".to_string())
        .to_ascii_uppercase();
    let price_minor = req.price_minor.unwrap_or(match tier.as_str() {
        "trial" => 0,
        "1m" | "monthly" => 95_000,
        "1y" | "annual" => 950_000,
        _ => 2_500_000,
    });
    let commission_bps = req.commission_bps.unwrap_or(2000).clamp(0, 8000); // default 20% reseller share
    let commission_minor = ((price_minor as i128 * commission_bps as i128) / 10_000) as i64;
    let expires_at_utc =
        days_opt.map(|d| (chrono::Utc::now() + chrono::Duration::days(d)).to_rfc3339());
    let license_id = format!(
        "ORXLIC-{}",
        uuid::Uuid::new_v4().to_string().replace('-', "")[..12].to_ascii_uppercase()
    );

    // Deterministic vendor signing key derived from ORDERIX_VENDOR_LICENSE_SEED (or local dev seed)
    let seed_phrase = std::env::var("ORDERIX_VENDOR_LICENSE_SEED")
        .unwrap_or_else(|_| "orderix-local-vendor-issuer-ed25519-seed".to_string());
    let digest = <sha2::Sha256 as sha2::Digest>::digest(seed_phrase.as_bytes());
    let mut seed = [0u8; 32];
    seed.copy_from_slice(&digest);
    let sk = SigningKey::from_bytes(&seed);
    let pub_b64 = base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().to_bytes());

    let payload_obj = json!({
        "license_id": license_id,
        "customer_name": req.customer_name.trim(),
        "edition": edition,
        "tier": tier,
        "hwid": hwid,
        "features": crate::license::ALL_V5_FEATURES,
        "issued_at_utc": chrono::Utc::now().to_rfc3339(),
        "expires_at_utc": expires_at_utc,
    });
    let payload_str = payload_obj.to_string();
    let sig = sk.sign(payload_str.as_bytes());
    let envelope = json!({
        "format": "orxlic-v1",
        "payload_b64": base64::engine::general_purpose::STANDARD.encode(payload_str.as_bytes()),
        "signature_b64": base64::engine::general_purpose::STANDARD.encode(sig.to_bytes()),
        "issuer_pubkey_b64": pub_b64,
    });
    let envelope_str = envelope.to_string();

    match st
        .db
        .write({
            let license_id = license_id.clone();
            let customer_name = req.customer_name.trim().to_string();
            let reseller_id = req.reseller_id.clone();
            let expires_clone = expires_at_utc.clone();
            move |conn| {
                ensure_commercial_tables(conn)?;
                conn.execute(
                    "INSERT INTO issued_reseller_licenses
                     (license_id, customer_name, hwid, tier, edition, expires_at_utc, price_minor, currency, reseller_id, commission_bps, commission_minor, envelope_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    rusqlite::params![
                        license_id,
                        customer_name,
                        hwid,
                        tier,
                        edition,
                        expires_clone,
                        price_minor,
                        currency,
                        reseller_id,
                        commission_bps,
                        commission_minor,
                        envelope_str
                    ],
                )?;
                Ok(json!({
                    "license_id": license_id,
                    "customer_name": customer_name,
                    "tier": tier,
                    "edition": edition,
                    "hwid": hwid,
                    "expires_at_utc": expires_clone,
                    "price_minor": price_minor,
                    "currency": currency,
                    "reseller_id": reseller_id,
                    "commission_bps": commission_bps,
                    "commission_minor": commission_minor,
                    "orxlic": envelope,
                }))
            }
        })
        .await
    {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn list_issued_licenses_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Err(resp) = require_admin_or_owner(user_ext) {
        return resp.into_response();
    }
    match st.db.read(|conn| {
        let _ = ensure_commercial_tables(conn);
        let mut stmt = conn.prepare(
            "SELECT license_id, customer_name, hwid, tier, edition, expires_at_utc, price_minor, currency, reseller_id, commission_minor, issued_at
             FROM issued_reseller_licenses ORDER BY issued_at DESC LIMIT 100",
        )?;
        let rows: Vec<Value> = stmt
            .query_map([], |r| {
                Ok(json!({
                    "license_id": r.get::<_, String>(0)?,
                    "customer_name": r.get::<_, String>(1)?,
                    "hwid": r.get::<_, String>(2)?,
                    "tier": r.get::<_, String>(3)?,
                    "edition": r.get::<_, String>(4)?,
                    "expires_at_utc": r.get::<_, Option<String>>(5)?,
                    "price_minor": r.get::<_, i64>(6)?,
                    "currency": r.get::<_, String>(7)?,
                    "reseller_id": r.get::<_, Option<String>>(8)?,
                    "commission_minor": r.get::<_, i64>(9)?,
                    "issued_at": r.get::<_, String>(10)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "count": rows.len(), "licenses": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn reseller_commissions_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Err(resp) = require_admin_or_owner(user_ext) {
        return resp.into_response();
    }
    match st.db.read(|conn| {
        let _ = ensure_commercial_tables(conn);
        let mut stmt = conn.prepare(
            "SELECT COALESCE(reseller_id, 'direct'), COUNT(*), COALESCE(SUM(price_minor), 0), COALESCE(SUM(commission_minor), 0), currency
             FROM issued_reseller_licenses
             GROUP BY COALESCE(reseller_id, 'direct'), currency
             ORDER BY SUM(commission_minor) DESC",
        )?;
        let rows: Vec<Value> = stmt
            .query_map([], |r| {
                let sales: i64 = r.get(2)?;
                let comm: i64 = r.get(3)?;
                Ok(json!({
                    "reseller_id": r.get::<_, String>(0)?,
                    "licenses_sold": r.get::<_, i64>(1)?,
                    "gross_sales_minor": sales,
                    "commission_minor": comm,
                    "commission": comm as f64 / 100.0,
                    "currency": r.get::<_, String>(4)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "resellers": rows }))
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
    fn openapi_31_spec_is_valid_and_covers_core_paths() {
        let spec = build_openapi_31_spec();
        assert_eq!(spec["openapi"], "3.1.0");
        assert!(spec["paths"]["/api/orders"].is_object());
        assert!(spec["paths"]["/api/documents/a4/pdf"].is_object());
        assert!(spec["paths"]["/api/commercial/licenses/issue"].is_object());
    }

    #[test]
    fn legal_kit_serves_bilingual_eula_sla_pdpl_and_cheatsheet() {
        for id in [
            "eula",
            "sla",
            "privacy_pdpl_gdpr",
            "cashier_cheatsheet_en_ar",
            "hardware_checklist",
        ] {
            let (_, title_ar, body_en, body_ar) = legal_doc_content(id).unwrap();
            assert!(!body_en.is_empty());
            assert!(orderix_print::arabic::contains_arabic(title_ar));
            assert!(orderix_print::arabic::contains_arabic(body_ar));
        }
    }
}
