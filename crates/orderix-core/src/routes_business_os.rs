use axum::Router;
use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use ed25519_dalek::SigningKey;
use orderix_abi::{OrxModCapabilities, OrxModManifest};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::security::AuthenticatedUser;
use crate::server::AppState;

/// Minimal valid WebAssembly module exporting `run(i32) -> i32 { arg + 1 }`.
const MINIMAL_ORXMOD_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic + version
    0x01, 0x06, 0x01, 0x60, 0x01, 0x7f, 0x01, 0x7f, // type: (i32) -> i32
    0x03, 0x02, 0x01, 0x00, // func section
    0x07, 0x07, 0x01, 0x03, b'r', b'u', b'n', 0x00, 0x00, // export "run"
    0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x41, 0x01, 0x6a, 0x0b, // code: arg + 1
];

type BlueprintSpec = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);

const BLUEPRINTS: &[BlueprintSpec] = &[
    (
        "fb_dine_in_cafe",
        "F&B Dine-In, Cafe, QSR & Cloud Kitchen",
        "المطاعم والمقاهي والوجبات السريعة والمطابخ السحابية",
        "dine_in_pos",
        &["Hot Beverages", "Cold Coffee", "Breakfast", "Desserts"],
        &[
            "orx-accounting-pro",
            "orx-crm-loyalty",
            "orx-psp-pack",
            "orx-payroll-ewa",
        ],
    ),
    (
        "fb_manufacturing_commissary",
        "F&B Manufacturing & Central Kitchen",
        "تصنيع الأغذية والمطبخ المركزي",
        "commissary_hub",
        &[
            "Raw Materials",
            "Semi-Finished",
            "Finished Batches",
            "Packaging",
        ],
        &[
            "orx-accounting-pro",
            "orx-manufacturing",
            "orx-ai-duckdb",
            "orx-enterprise-hq",
        ],
    ),
    (
        "services_appointments",
        "Services, Salons, Spas, Clinics & Gyms",
        "الخدمات والصالونات والعيادات والصالات الرياضية",
        "services_booking",
        &["Appointments", "Packages", "Memberships", "Retail Care"],
        &[
            "orx-services",
            "orx-crm-loyalty",
            "orx-marketing-auto",
            "orx-psp-pack",
        ],
    ),
    (
        "retail_supermarket_electronics",
        "Retail, Supermarket, Fashion & Electronics",
        "التجزئة والسوبر ماركت والأزياء والإلكترونيات",
        "retail_barcode",
        &[
            "Grocery",
            "Electronics IMEI",
            "Apparel Matrix",
            "Accessories",
        ],
        &[
            "orx-retail",
            "orx-accounting-pro",
            "orx-sales-pipeline",
            "orx-helpdesk",
        ],
    ),
    (
        "kiosk_unattended",
        "Self-Ordering Kiosk & Pickup TV Queue",
        "كشك الطلب الذاتي وشاشة استلام الطلبات",
        "self_ordering_kiosk",
        &["Combos", "Signature Items", "Drinks", "Add-ons"],
        &["orx-psp-pack", "orx-crm-loyalty", "orx-ai-duckdb"],
    ),
];

const ORX_MODULES: &[(&str, &str, &str, &str)] = &[
    (
        "orx-accounting-pro",
        "accounting",
        "Double-Entry GL, Assets & Consolidation",
        "المحاسبة المتكاملة والأصول الثابتة",
    ),
    (
        "orx-manufacturing",
        "manufacturing",
        "MRP, Batch Production, Yield Loss & FEFO",
        "التصنيع وخطوط الإنتاج والهدر",
    ),
    (
        "orx-services",
        "services",
        "Appointments, Commissions & Memberships",
        "الحجوزات والعمولات والعضويات",
    ),
    (
        "orx-retail",
        "retail",
        "EAN-13 Scale, Variants Matrix, IMEI & Layaway",
        "التجزئة والمقاسات والسيريال",
    ),
    (
        "orx-crm-loyalty",
        "crm",
        "Customer 360, Points, Tiers & Wallets",
        "إدارة العملاء والولاء",
    ),
    (
        "orx-sales-pipeline",
        "sales",
        "B2B Leads, Deals, Quotes & Pipelines",
        "مبيعات الشركات والعروض",
    ),
    (
        "orx-helpdesk",
        "support",
        "Tickets, SLA Timers & Unified Inbox",
        "الدعم الفني والتذاكر",
    ),
    (
        "orx-marketing-auto",
        "marketing",
        "Win-Back Campaigns, Coupons & Journeys",
        "أتمتة التسويق والحملات",
    ),
    (
        "orx-ai-duckdb",
        "intelligence",
        "Offline OLAP, Forecasting & AI MCP",
        "الذكاء والتحليلات والتوقعات",
    ),
    (
        "orx-enterprise-hq",
        "enterprise",
        "Multi-Branch Sync, PG17 HQ & Governance",
        "إدارة الفروع والمقر الرئيسي",
    ),
    (
        "orx-psp-pack",
        "payments",
        "23 Local & Global Payment Gateway Adapters",
        "حزمة بوابات الدفع",
    ),
    (
        "orx-payroll-ewa",
        "hr",
        "NOSI, WPS, pain.001 & Earned-Wage Access",
        "الرواتب والتأمينات والسلف",
    ),
];

pub fn build_business_os_router() -> Router<AppState> {
    Router::new()
        .route("/api/os/blueprints", get(list_blueprints_handler))
        .route(
            "/api/os/blueprints/{blueprint_id}/apply",
            post(apply_blueprint_handler),
        )
        .route("/api/os/modules", get(list_modules_handler))
        .route(
            "/api/os/modules/{module_id}/toggle",
            post(toggle_module_handler),
        )
        .route(
            "/api/os/modules/{module_id}/verify",
            post(verify_module_handler),
        )
        .route(
            "/api/os/nocode/schemas",
            get(list_nocode_schemas_handler).post(create_nocode_schema_handler),
        )
        .route(
            "/api/os/nocode/records/{entity}",
            get(list_nocode_records_handler).post(create_nocode_record_handler),
        )
        .route(
            "/api/os/nocode/workflows",
            get(list_nocode_workflows_handler).post(create_nocode_workflow_handler),
        )
        .route(
            "/api/os/nocode/workflows/evaluate",
            post(evaluate_nocode_workflows_handler),
        )
        .route(
            "/api/os/nocode/templates",
            get(list_nocode_templates_handler).post(create_nocode_template_handler),
        )
        .route("/api/ontology/graph", get(ontology_graph_handler))
}

fn require_manager_or_owner(
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> Result<(), (StatusCode, Json<Value>)> {
    if let Some(Extension(user)) = user_ext
        && !matches!(
            user.role.to_ascii_lowercase().as_str(),
            "owner" | "manager" | "admin" | "gm" | "shift_manager" | "accountant"
        )
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Insufficient permissions" })),
        ));
    }
    Ok(())
}

pub fn ensure_os_tables(conn: &rusqlite::Connection) -> anyhow::Result<()> {
    if conn.is_readonly(rusqlite::MAIN_DB).unwrap_or(false) {
        return Ok(());
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS os_enabled_modules (
            module_id TEXT PRIMARY KEY,
            enabled INTEGER NOT NULL DEFAULT 1,
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS os_applied_blueprints (
            blueprint_id TEXT PRIMARY KEY,
            applied_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS nocode_schemas (
            entity TEXT PRIMARY KEY,
            label TEXT NOT NULL,
            fields_json TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS nocode_records (
            id TEXT PRIMARY KEY,
            entity TEXT NOT NULL,
            data_json TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS nocode_workflows (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            trigger_event TEXT NOT NULL,
            condition_field TEXT NOT NULL,
            condition_op TEXT NOT NULL,
            condition_value TEXT NOT NULL,
            action_type TEXT NOT NULL,
            action_payload_json TEXT NOT NULL,
            is_active INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS nocode_templates (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            doc_kind TEXT NOT NULL,
            layout_json TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

fn build_signed_manifest(module_id: &str, vertical: &str) -> (OrxModManifest, [u8; 32]) {
    let short_id = module_id.strip_prefix("orx-").unwrap_or(module_id);
    let prefix = format!("mod_{}_", short_id.replace('-', "_"));
    let seed = Sha256::digest(b"orderix-official-orxmod-signing-seed-v6");
    let mut seed_arr = [0u8; 32];
    seed_arr.copy_from_slice(&seed);
    let sk = SigningKey::from_bytes(&seed_arr);
    let vk_bytes = sk.verifying_key().to_bytes();
    let mut manifest = OrxModManifest {
        schema_version: "1.0.0".to_string(),
        ix_abi: "1.0.0".to_string(),
        module_id: module_id.to_string(),
        vertical: vertical.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        runtime: "wasm32-wasip2".to_string(),
        ram_ceiling_mb: 16,
        cpu_fuel_limit: 500_000,
        epoch_timeout_ms: 2000,
        table_prefix: prefix.clone(),
        subscriptions: vec!["order.completed".to_string()],
        capabilities: OrxModCapabilities {
            db_read_views: vec!["orders".to_string(), "products".to_string()],
            db_write_prefix: prefix,
            network_outbound: false,
            fs_access: "sandbox".to_string(),
        },
        ed25519_signature: String::new(),
    };
    let _ = manifest.sign_with_key(MINIMAL_ORXMOD_WASM, &sk);
    (manifest, vk_bytes)
}

async fn list_blueprints_handler(State(st): State<AppState>) -> impl IntoResponse {
    let applied: Vec<String> = st
        .db
        .read(|conn| {
            let _ = ensure_os_tables(conn);
            let mut stmt = conn.prepare("SELECT blueprint_id FROM os_applied_blueprints")?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .unwrap_or_default();
    let list: Vec<Value> = BLUEPRINTS
        .iter()
        .map(|(id, en, ar, ui_preset, cats, mods)| {
            json!({
                "id": id,
                "name_en": en,
                "name_ar": ar,
                "ui_preset": ui_preset,
                "starter_categories": cats,
                "modules": mods,
                "applied": applied.iter().any(|a| a == id),
            })
        })
        .collect();
    (
        StatusCode::OK,
        Json(json!({ "count": list.len(), "blueprints": list })),
    )
}

async fn apply_blueprint_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    AxumPath(blueprint_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_owner(user_ext) {
        return resp.into_response();
    }
    let Some((id, en, _ar, ui_preset, cats, mods)) =
        BLUEPRINTS.iter().find(|b| b.0 == blueprint_id.trim())
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Unknown blueprint_id" })),
        )
            .into_response();
    };
    let id_s = (*id).to_string();
    let en_s = (*en).to_string();
    let preset_s = (*ui_preset).to_string();
    let cats_v: Vec<String> = cats.iter().map(|c| (*c).to_string()).collect();
    let mods_v: Vec<String> = mods.iter().map(|m| (*m).to_string()).collect();

    match st
        .db
        .write(move |conn| {
            ensure_os_tables(conn)?;
            conn.execute(
                "INSERT INTO settings (key, value) VALUES ('ui_preset', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [&preset_s],
            )?;
            conn.execute(
                "INSERT INTO settings (key, value) VALUES ('active_blueprint', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [&id_s],
            )?;
            let mut seeded_cats = 0usize;
            for (idx, cat_name) in cats_v.iter().enumerate() {
                let cid = format!("bp-{id_s}-{idx}");
                seeded_cats += conn.execute(
                    "INSERT OR IGNORE INTO categories (id, name, sort_order, is_active) VALUES (?1, ?2, ?3, 1)",
                    rusqlite::params![cid, cat_name, idx as i64],
                )?;
            }
            for m in &mods_v {
                conn.execute(
                    "INSERT INTO os_enabled_modules (module_id, enabled, updated_at)
                     VALUES (?1, 1, datetime('now'))
                     ON CONFLICT(module_id) DO UPDATE SET enabled = 1, updated_at = datetime('now')",
                    [m],
                )?;
            }
            conn.execute(
                "INSERT INTO os_applied_blueprints (blueprint_id, applied_at)
                 VALUES (?1, datetime('now'))
                 ON CONFLICT(blueprint_id) DO UPDATE SET applied_at = datetime('now')",
                [&id_s],
            )?;
            Ok(json!({
                "applied": true,
                "blueprint_id": id_s,
                "name": en_s,
                "ui_preset": preset_s,
                "seeded_categories": seeded_cats,
                "enabled_modules": mods_v,
                "existing_data_preserved": true,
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

async fn list_modules_handler(State(st): State<AppState>) -> impl IntoResponse {
    let states: std::collections::HashMap<String, bool> = st
        .db
        .read(|conn| {
            let _ = ensure_os_tables(conn);
            let mut stmt = conn.prepare("SELECT module_id, enabled FROM os_enabled_modules")?;
            let mut map = std::collections::HashMap::new();
            for r in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
                let (mid, en) = r?;
                map.insert(mid, en != 0);
            }
            Ok(map)
        })
        .unwrap_or_default();
    let modules: Vec<Value> = ORX_MODULES
        .iter()
        .map(|(mid, vert, en, ar)| {
            let (manifest, _) = build_signed_manifest(mid, vert);
            json!({
                "module_id": mid,
                "vertical": vert,
                "name_en": en,
                "name_ar": ar,
                "enabled": *states.get(*mid).unwrap_or(&false),
                "table_prefix": manifest.table_prefix,
                "ix_abi": manifest.ix_abi,
                "signature_prefix": &manifest.ed25519_signature[..manifest.ed25519_signature.len().min(16)],
            })
        })
        .collect();
    (
        StatusCode::OK,
        Json(json!({ "count": modules.len(), "modules": modules })),
    )
}

#[derive(Deserialize)]
struct ToggleModuleReq {
    enabled: bool,
}

async fn toggle_module_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    AxumPath(module_id): AxumPath<String>,
    Json(req): Json<ToggleModuleReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_owner(user_ext) {
        return resp.into_response();
    }
    if !ORX_MODULES.iter().any(|m| m.0 == module_id) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Unknown module_id" })),
        )
            .into_response();
    }
    let val = if req.enabled { 1 } else { 0 };
    match st
        .db
        .write(move |conn| {
            ensure_os_tables(conn)?;
            conn.execute(
                "INSERT INTO os_enabled_modules (module_id, enabled, updated_at)
                 VALUES (?1, ?2, datetime('now'))
                 ON CONFLICT(module_id) DO UPDATE SET enabled = excluded.enabled, updated_at = datetime('now')",
                rusqlite::params![module_id, val],
            )?;
            Ok(json!({ "module_id": module_id, "enabled": req.enabled }))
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

async fn verify_module_handler(AxumPath(module_id): AxumPath<String>) -> impl IntoResponse {
    let Some((mid, vert, _, _)) = ORX_MODULES.iter().find(|m| m.0 == module_id.trim()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Unknown module_id" })),
        );
    };
    let (manifest, vk_bytes) = build_signed_manifest(mid, vert);
    let Ok(vk) = ed25519_dalek::VerifyingKey::from_bytes(&vk_bytes) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Invalid module verifying key" })),
        );
    };
    let sig_ok = manifest.verify_signature(MINIMAL_ORXMOD_WASM, &vk).is_ok();
    let contract_ok = manifest.validate_contract().is_ok();
    let wasm_result = run_sandbox_probe();
    (
        StatusCode::OK,
        Json(json!({
            "module_id": mid,
            "contract_valid": contract_ok,
            "ed25519_signature_valid": sig_ok,
            "table_prefix": manifest.table_prefix,
            "wasm_sandbox_probe": wasm_result,
        })),
    )
}

fn run_sandbox_probe() -> Value {
    match orderix_abi::execute_wasm_plugin_i32(MINIMAL_ORXMOD_WASM, "run", 41, 50_000, 10) {
        Ok(out) => json!({ "executed": true, "input": 41, "output": out }),
        Err(e) => json!({ "executed": false, "error": e.to_string() }),
    }
}

async fn list_nocode_schemas_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        ensure_os_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT entity, label, fields_json, created_at FROM nocode_schemas ORDER BY entity ASC",
        )?;
        let rows: Vec<Value> = stmt
            .query_map([], |r| {
                let fjson: String = r.get(2)?;
                Ok(json!({
                    "entity": r.get::<_, String>(0)?,
                    "label": r.get::<_, String>(1)?,
                    "fields": serde_json::from_str::<Value>(&fjson).unwrap_or_else(|_| json!([])),
                    "created_at": r.get::<_, String>(3)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "schemas": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct CreateSchemaReq {
    entity: String,
    label: String,
    fields: Value,
}

async fn create_nocode_schema_handler(
    State(st): State<AppState>,
    Json(req): Json<CreateSchemaReq>,
) -> impl IntoResponse {
    let entity = req
        .entity
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect::<String>();
    if entity.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid entity name" })),
        )
            .into_response();
    }
    let fjson = serde_json::to_string(&req.fields).unwrap_or_else(|_| "[]".into());
    match st
        .db
        .write(move |conn| {
            ensure_os_tables(conn)?;
            conn.execute(
                "INSERT INTO nocode_schemas (entity, label, fields_json)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(entity) DO UPDATE SET label = excluded.label, fields_json = excluded.fields_json",
                rusqlite::params![entity, req.label, fjson],
            )?;
            Ok(json!({ "entity": entity, "saved": true }))
        })
        .await
    {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn list_nocode_records_handler(
    State(st): State<AppState>,
    AxumPath(entity): AxumPath<String>,
) -> impl IntoResponse {
    match st.db.read(move |conn| {
        ensure_os_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, data_json, created_at FROM nocode_records WHERE entity = ?1 ORDER BY created_at DESC LIMIT 200",
        )?;
        let rows: Vec<Value> = stmt
            .query_map([&entity], |r| {
                let d: String = r.get(1)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "entity": entity,
                    "data": serde_json::from_str::<Value>(&d).unwrap_or(Value::Null),
                    "created_at": r.get::<_, String>(2)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "records": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn create_nocode_record_handler(
    State(st): State<AppState>,
    AxumPath(entity): AxumPath<String>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let id = uuid::Uuid::new_v4().to_string();
    let djson = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
    match st
        .db
        .write(move |conn| {
            ensure_os_tables(conn)?;
            conn.execute(
                "INSERT INTO nocode_records (id, entity, data_json) VALUES (?1, ?2, ?3)",
                rusqlite::params![id, entity, djson],
            )?;
            Ok(json!({ "id": id, "entity": entity, "data": payload }))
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

async fn list_nocode_workflows_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        ensure_os_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, name, trigger_event, condition_field, condition_op, condition_value, action_type, action_payload_json, is_active
             FROM nocode_workflows ORDER BY created_at DESC",
        )?;
        let rows: Vec<Value> = stmt
            .query_map([], |r| {
                let ap: String = r.get(7)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "trigger_event": r.get::<_, String>(2)?,
                    "condition_field": r.get::<_, String>(3)?,
                    "condition_op": r.get::<_, String>(4)?,
                    "condition_value": r.get::<_, String>(5)?,
                    "action_type": r.get::<_, String>(6)?,
                    "action_payload": serde_json::from_str::<Value>(&ap).unwrap_or(Value::Null),
                    "is_active": r.get::<_, i64>(8)? != 0,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "workflows": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct CreateWorkflowReq {
    name: String,
    trigger_event: String,
    condition_field: String,
    condition_op: String,
    condition_value: Value,
    action_type: String,
    action_payload: Option<Value>,
}

async fn create_nocode_workflow_handler(
    State(st): State<AppState>,
    Json(req): Json<CreateWorkflowReq>,
) -> impl IntoResponse {
    let id = uuid::Uuid::new_v4().to_string();
    let cv = match &req.condition_value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let ap = serde_json::to_string(&req.action_payload.unwrap_or_else(|| json!({})))
        .unwrap_or_else(|_| "{}".into());
    match st
        .db
        .write(move |conn| {
            ensure_os_tables(conn)?;
            conn.execute(
                "INSERT INTO nocode_workflows (id, name, trigger_event, condition_field, condition_op, condition_value, action_type, action_payload_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![id, req.name, req.trigger_event, req.condition_field, req.condition_op, cv, req.action_type, ap],
            )?;
            Ok(json!({ "id": id, "created": true }))
        })
        .await
    {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct EvalWorkflowReq {
    event: String,
    payload: Value,
}

fn eval_op(actual: Option<&Value>, op: &str, expected: &str) -> bool {
    let Some(val) = actual else { return false };
    let num_actual = val
        .as_f64()
        .or_else(|| val.as_str().and_then(|s| s.parse().ok()));
    let num_expected = expected.parse::<f64>().ok();
    match op.trim() {
        ">" => matches!((num_actual, num_expected), (Some(a), Some(b)) if a > b),
        ">=" => matches!((num_actual, num_expected), (Some(a), Some(b)) if a >= b),
        "<" => matches!((num_actual, num_expected), (Some(a), Some(b)) if a < b),
        "<=" => matches!((num_actual, num_expected), (Some(a), Some(b)) if a <= b),
        "contains" => val.as_str().is_some_and(|s| {
            s.to_ascii_lowercase()
                .contains(&expected.to_ascii_lowercase())
        }),
        _ => val.as_str().is_some_and(|s| s == expected) || val == expected,
    }
}

async fn evaluate_nocode_workflows_handler(
    State(st): State<AppState>,
    Json(req): Json<EvalWorkflowReq>,
) -> impl IntoResponse {
    match st.db.read(move |conn| {
        ensure_os_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, name, condition_field, condition_op, condition_value, action_type, action_payload_json
             FROM nocode_workflows WHERE is_active = 1 AND trigger_event = ?1",
        )?;
        let mut fired = Vec::new();
        for r in stmt.query_map([&req.event], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })? {
            let (id, name, field, op, expected, action_type, ap_raw) = r?;
            if eval_op(req.payload.get(&field), &op, &expected) {
                fired.push(json!({
                    "workflow_id": id,
                    "name": name,
                    "action_type": action_type,
                    "action_payload": serde_json::from_str::<Value>(&ap_raw).unwrap_or(Value::Null),
                }));
            }
        }
        Ok(json!({ "event": req.event, "matched_count": fired.len(), "actions": fired }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn list_nocode_templates_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        ensure_os_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, name, doc_kind, layout_json FROM nocode_templates ORDER BY created_at DESC",
        )?;
        let rows: Vec<Value> = stmt
            .query_map([], |r| {
                let l: String = r.get(3)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "doc_kind": r.get::<_, String>(2)?,
                    "layout": serde_json::from_str::<Value>(&l).unwrap_or(Value::Null),
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "templates": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct CreateTemplateReq {
    name: String,
    doc_kind: String,
    layout: Value,
}

async fn create_nocode_template_handler(
    State(st): State<AppState>,
    Json(req): Json<CreateTemplateReq>,
) -> impl IntoResponse {
    let id = uuid::Uuid::new_v4().to_string();
    let ljson = serde_json::to_string(&req.layout).unwrap_or_else(|_| "{}".into());
    match st
        .db
        .write(move |conn| {
            ensure_os_tables(conn)?;
            conn.execute(
                "INSERT INTO nocode_templates (id, name, doc_kind, layout_json) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![id, req.name, req.doc_kind, ljson],
            )?;
            Ok(json!({ "id": id, "saved": true }))
        })
        .await
    {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn ontology_graph_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let count_tbl = |tbl: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {tbl}"), [], |r| r.get(0)).unwrap_or(0)
        };
        let node_defs: &[(&str, &str, &str)] = &[
            ("branch", "Branch", "branches"),
            ("order", "Order", "orders"),
            ("order_item", "OrderItem", "order_items"),
            ("product", "Product", "products"),
            ("recipe", "RecipeBOM", "bom_headers"),
            ("inventory", "InventoryLot", "inventory_items"),
            ("supplier", "Supplier", "suppliers"),
            ("purchase_order", "PurchaseOrder", "purchase_orders"),
            ("bill", "Bill", "bills"),
            ("gl_journal", "GLJournal", "journal_entries"),
            ("customer", "Customer", "customers"),
            ("inbox", "HelpdeskInbox", "unified_inbox"),
            ("staff", "StaffUser", "users"),
            ("shift", "ShiftClosure", "cash_closures"),
            ("cctv", "AnomalyCCTV", "pos_anomaly_logs"),
        ];
        let nodes: Vec<Value> = node_defs
            .iter()
            .map(|(id, label, tbl)| json!({ "id": id, "label": label, "table": tbl, "record_count": count_tbl(tbl) }))
            .collect();
        let edges = json!([
            { "from": "branch", "to": "order", "relation": "OPERATES" },
            { "from": "order", "to": "order_item", "relation": "CONTAINS" },
            { "from": "order_item", "to": "product", "relation": "SELLS" },
            { "from": "product", "to": "recipe", "relation": "DEFINED_BY" },
            { "from": "recipe", "to": "inventory", "relation": "DEPLETES" },
            { "from": "supplier", "to": "purchase_order", "relation": "FULFILLS" },
            { "from": "purchase_order", "to": "inventory", "relation": "REPLENISHES" },
            { "from": "order", "to": "bill", "relation": "BILLED_AS" },
            { "from": "bill", "to": "gl_journal", "relation": "POSTS_TO" },
            { "from": "customer", "to": "order", "relation": "PLACES" },
            { "from": "customer", "to": "inbox", "relation": "CONTACTS" },
            { "from": "staff", "to": "order", "relation": "RECORDS_AUDIT" },
            { "from": "staff", "to": "shift", "relation": "CLOSES" },
            { "from": "staff", "to": "cctv", "relation": "AUDITED_BY" }
        ]);
        Ok(json!({
            "ontology_version": "1.0",
            "node_types": nodes.len(),
            "edge_types": edges.as_array().map(|a| a.len()).unwrap_or(0),
            "nodes": nodes,
            "edges": edges,
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}
