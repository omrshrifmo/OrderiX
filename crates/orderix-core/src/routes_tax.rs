#![allow(clippy::collapsible_if)]

use axum::Router;
use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::{get, post, put};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::finance_math::round2;
use crate::routes_catalog::{
    ApiError, json_bool, json_f64, minor_to_major, run_read_api, run_write_api, to_minor_non_neg,
    validate_id_str, validate_non_empty_str,
};
use crate::server::AppState;

#[allow(dead_code)]
const MAX_NAME_LEN: usize = 200;

struct BundledPackDef {
    id: &'static str,
    country: &'static str,
    json_str: &'static str,
}

const BUNDLED_PACKS: &[BundledPackDef] = &[
    BundledPackDef {
        id: "generic",
        country: "*",
        json_str: include_str!("../../../main/tax-packs/generic.json"),
    },
    BundledPackDef {
        id: "community-argentina",
        country: "AR",
        json_str: include_str!("../../../main/tax-packs/community-argentina.json"),
    },
    BundledPackDef {
        id: "community-egypt",
        country: "EG",
        json_str: include_str!("../../../main/tax-packs/community-egypt.json"),
    },
    BundledPackDef {
        id: "community-france",
        country: "FR",
        json_str: include_str!("../../../main/tax-packs/community-france.json"),
    },
    BundledPackDef {
        id: "community-ghana",
        country: "GH",
        json_str: include_str!("../../../main/tax-packs/community-ghana.json"),
    },
    BundledPackDef {
        id: "community-indonesia",
        country: "ID",
        json_str: include_str!("../../../main/tax-packs/community-indonesia.json"),
    },
    BundledPackDef {
        id: "community-japan",
        country: "JP",
        json_str: include_str!("../../../main/tax-packs/community-japan.json"),
    },
    BundledPackDef {
        id: "community-mexico",
        country: "MX",
        json_str: include_str!("../../../main/tax-packs/community-mexico.json"),
    },
    BundledPackDef {
        id: "community-nepal",
        country: "NP",
        json_str: include_str!("../../../main/tax-packs/community-nepal.json"),
    },
    BundledPackDef {
        id: "community-pakistan",
        country: "PK",
        json_str: include_str!("../../../main/tax-packs/community-pakistan.json"),
    },
    BundledPackDef {
        id: "community-philippines",
        country: "PH",
        json_str: include_str!("../../../main/tax-packs/community-philippines.json"),
    },
    BundledPackDef {
        id: "community-saudi-arabia",
        country: "SA",
        json_str: include_str!("../../../main/tax-packs/community-saudi-arabia.json"),
    },
    BundledPackDef {
        id: "community-singapore",
        country: "SG",
        json_str: include_str!("../../../main/tax-packs/community-singapore.json"),
    },
    BundledPackDef {
        id: "community-south-africa",
        country: "ZA",
        json_str: include_str!("../../../main/tax-packs/community-south-africa.json"),
    },
    BundledPackDef {
        id: "community-united-states",
        country: "US",
        json_str: include_str!("../../../main/tax-packs/community-united-states.json"),
    },
    BundledPackDef {
        id: "community-uzbekistan",
        country: "UZ",
        json_str: include_str!("../../../main/tax-packs/community-uzbekistan.json"),
    },
];

pub fn build_tax_router() -> Router<AppState> {
    Router::new()
        .route("/api/tax/categories", get(list_tax_categories))
        .route("/api/tax/preview", post(preview_tax))
        .route("/api/tax-packs", get(list_tax_packs))
        .route("/api/tax-packs/catalog", get(get_tax_packs_catalog))
        .route(
            "/api/tax-packs/catalog/install",
            post(install_catalog_tax_pack),
        )
        .route("/api/tax-packs/updates", get(check_tax_pack_updates))
        .route(
            "/api/tax-packs/ensure-country",
            post(ensure_country_tax_pack),
        )
        .route(
            "/api/tax-packs/manual-config",
            get(get_manual_tax_config).post(save_manual_tax_config),
        )
        .route(
            "/api/tax-packs/overrides",
            get(list_tax_overrides).post(create_tax_override),
        )
        .route(
            "/api/tax-packs/overrides/{id}",
            put(update_tax_override).delete(delete_tax_override),
        )
        .route("/api/tax-packs/audit", get(list_tax_audit))
        .route(
            "/api/tax-packs/test-calculation",
            post(test_tax_calculation),
        )
        .route(
            "/api/tax-packs/{packId}",
            get(get_tax_pack).delete(delete_tax_pack),
        )
        .route("/api/tax-packs/{packId}/rollback", post(rollback_tax_pack))
        .route(
            "/api/tax-packs/{packId}/versions/{versionId}/activate",
            post(activate_tax_pack_version),
        )
        .route(
            "/api/tax-packs/{packId}/versions/{versionId}/reinstall",
            post(reinstall_tax_pack_version),
        )
}

fn find_bundled_pack(pack_id_or_country: &str) -> Option<Value> {
    let needle = pack_id_or_country.trim();
    let lower = needle.to_lowercase();
    for b in BUNDLED_PACKS {
        if b.id.eq_ignore_ascii_case(needle)
            || b.country.eq_ignore_ascii_case(needle)
            || (lower == "egypt" && b.country == "EG")
            || (lower == "ksa" && b.country == "SA")
            || (lower == "usa" && b.country == "US")
        {
            if let Ok(v) = serde_json::from_str::<Value>(b.json_str) {
                return Some(v);
            }
        }
    }
    None
}

fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn round_half_up_i64(val: f64) -> i64 {
    if val >= 0.0 {
        (val + 0.5).floor() as i64
    } else {
        (val - 0.5).ceil() as i64
    }
}

fn insert_tax_audit(
    conn: &Connection,
    action: &str,
    pack_id: Option<&str>,
    pack_version_id: Option<&str>,
    override_id: Option<&str>,
    actor_user_id: Option<&str>,
    details: &Value,
) -> Result<(), ApiError> {
    conn.execute(
        "INSERT INTO tax_config_audit (action, pack_id, pack_version_id, override_id, actor_user_id, details_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            action,
            pack_id,
            pack_version_id,
            override_id,
            actor_user_id.unwrap_or("system"),
            details.to_string(),
        ],
    )?;
    Ok(())
}

fn sync_pack_categories_and_rules(
    conn: &Connection,
    pack_version_id: &str,
    pack: &Value,
) -> Result<(), ApiError> {
    conn.execute(
        "DELETE FROM tax_categories WHERE pack_version_id = ?1",
        [pack_version_id],
    )?;
    conn.execute(
        "DELETE FROM tax_rules WHERE pack_version_id = ?1",
        [pack_version_id],
    )?;

    if let Some(cats) = pack.get("categories").and_then(|v| v.as_array()) {
        for cat in cats {
            let cid = cat
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ApiError::unprocessable("Tax category missing id"))?;
            let label = cat
                .get("label")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(cid);
            let default_behavior = cat
                .get("defaultBehavior")
                .or_else(|| cat.get("default_behavior"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            conn.execute(
                "INSERT INTO tax_categories (id, pack_version_id, category_id, label, default_behavior, definition_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    pack_version_id,
                    cid,
                    label,
                    default_behavior,
                    cat.to_string(),
                ],
            )?;
        }
    }

    if let Some(rules) = pack.get("rules").and_then(|v| v.as_array()) {
        for rule in rules {
            let rid = rule
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ApiError::unprocessable("Tax rule missing id"))?;
            let label = rule
                .get("label")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(rid);
            let calc_type = rule
                .get("type")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("percent");
            if !matches!(calc_type, "percent" | "fixed") {
                return Err(ApiError::unprocessable(format!(
                    "Unsupported tax rule type: {calc_type}"
                )));
            }
            let rate_str = rule.get("rate").and_then(|v| {
                if let Some(s) = v.as_str() {
                    Some(s.to_string())
                } else {
                    v.as_f64().map(|n| n.to_string())
                }
            });
            let rate_bps = if let Some(ref rs) = rate_str {
                let parsed: f64 = rs
                    .trim()
                    .parse()
                    .map_err(|_| ApiError::unprocessable("Invalid tax rule rate"))?;
                if !parsed.is_finite() || parsed < 0.0 || parsed > 100.0 {
                    return Err(ApiError::unprocessable(
                        "Tax rule rate must be between 0 and 100",
                    ));
                }
                Some((parsed * 100.0).round() as i64)
            } else {
                None
            };
            let amount_str = rule.get("amount").and_then(|v| {
                if let Some(s) = v.as_str() {
                    Some(s.to_string())
                } else {
                    v.as_f64().map(|n| n.to_string())
                }
            });
            let amount_minor = if let Some(ref am) = amount_str {
                let parsed: f64 = am
                    .trim()
                    .parse()
                    .map_err(|_| ApiError::unprocessable("Invalid tax rule fixed amount"))?;
                Some(to_minor_non_neg(parsed, "tax rule amount")?)
            } else {
                None
            };
            let applies_per = rule
                .get("appliesPer")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let base_rule_ids = rule.get("baseRuleIds").map(Value::to_string);

            conn.execute(
                "INSERT INTO tax_rules (id, pack_version_id, rule_id, label, calculation_type, rate, rate_bps, amount, amount_minor, applies_per, base_rule_ids, definition_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    pack_version_id,
                    rid,
                    label,
                    calc_type,
                    rate_str,
                    rate_bps,
                    amount_str,
                    amount_minor,
                    applies_per,
                    base_rule_ids,
                    rule.to_string(),
                ],
            )?;
        }
    }

    Ok(())
}

fn install_pack_json_tx(
    conn: &mut Connection,
    pack: &Value,
    activate: bool,
    actor: &str,
) -> Result<(Value, Value), ApiError> {
    let pack_id = validate_id_str(
        pack.get("id").and_then(|v| v.as_str()).unwrap_or(""),
        "pack.id",
    )?;
    let publisher = pack
        .get("publisher")
        .and_then(|v| v.as_str())
        .unwrap_or("OrderiX Community")
        .to_string();
    let country = pack
        .get("country")
        .and_then(|v| v.as_str())
        .unwrap_or("*")
        .to_string();
    let jurisdiction = pack
        .get("jurisdiction")
        .and_then(|v| v.as_str())
        .unwrap_or("*")
        .to_string();
    let version = pack
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("1.0.0")
        .to_string();
    let schema_version = pack
        .get("schemaVersion")
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let effective_from = pack
        .get("effectiveFrom")
        .and_then(|v| v.as_str())
        .unwrap_or("2026-01-01")
        .to_string();
    let effective_to = pack
        .get("effectiveTo")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let min_flo_version = pack
        .get("minFloVersion")
        .and_then(|v| v.as_str())
        .unwrap_or("2.4.0")
        .to_string();
    let published_at = pack
        .get("publishedAt")
        .and_then(|v| v.as_str())
        .unwrap_or("2026-01-01")
        .to_string();

    let pack_json_str = pack.to_string();
    let digest = sha256_hex(&pack_json_str);
    let manifest_json = json!({
        "id": pack_id,
        "publisher": publisher,
        "country": country,
        "jurisdiction": jurisdiction,
        "version": version,
        "schemaVersion": schema_version
    })
    .to_string();

    let tx = conn.transaction()?;

    let existing_pack: Option<Option<String>> = tx
        .query_row(
            "SELECT active_version_id FROM country_packs WHERE id = ?1",
            [&pack_id],
            |r| r.get(0),
        )
        .optional()?;

    let existing_ver_id: Option<String> = tx
        .query_row(
            "SELECT id FROM country_pack_versions WHERE pack_id = ?1 AND version = ?2",
            rusqlite::params![pack_id, version],
            |r| r.get(0),
        )
        .optional()?;

    let version_id = if let Some(vid) = existing_ver_id {
        tx.execute(
            "UPDATE country_pack_versions
             SET schema_version = ?1, manifest_json = ?2, pack_json = ?3, digest = ?4,
                 effective_from = ?5, effective_to = ?6, min_flo_version = ?7, published_at = ?8
             WHERE id = ?9",
            rusqlite::params![
                schema_version,
                manifest_json,
                pack_json_str,
                digest,
                effective_from,
                effective_to,
                min_flo_version,
                published_at,
                vid,
            ],
        )?;
        vid
    } else {
        let vid = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO country_pack_versions (
                id, pack_id, version, schema_version, manifest_json, pack_json, digest,
                effective_from, effective_to, min_flo_version, published_at, status
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            rusqlite::params![
                vid,
                pack_id,
                version,
                schema_version,
                manifest_json,
                pack_json_str,
                digest,
                effective_from,
                effective_to,
                min_flo_version,
                published_at,
                if activate { "active" } else { "installed" }
            ],
        )?;
        vid
    };

    if existing_pack.is_none() {
        tx.execute(
            "INSERT INTO country_packs (id, publisher, country, jurisdiction, active_version_id, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, datetime('now'), datetime('now'))",
            rusqlite::params![
                pack_id,
                publisher,
                country,
                jurisdiction,
                if activate { Some(version_id.clone()) } else { None },
                if activate { "active" } else { "installed" }
            ],
        )?;
    }

    sync_pack_categories_and_rules(&tx, &version_id, pack)?;

    if activate {
        tx.execute(
            "UPDATE country_packs SET status = 'installed', updated_at = datetime('now') WHERE id != ?1 AND status = 'active'",
            [&pack_id],
        )?;
        tx.execute(
            "UPDATE country_pack_versions SET status = 'installed' WHERE pack_id = ?1 AND id != ?2",
            rusqlite::params![pack_id, version_id],
        )?;
        tx.execute(
            "UPDATE country_pack_versions SET status = 'active' WHERE id = ?1",
            [&version_id],
        )?;
        tx.execute(
            "UPDATE country_packs SET active_version_id = ?1, status = 'active', updated_at = datetime('now') WHERE id = ?2",
            rusqlite::params![version_id, pack_id],
        )?;
    }

    insert_tax_audit(
        &tx,
        if activate {
            "install_and_activate_pack"
        } else {
            "install_pack"
        },
        Some(&pack_id),
        Some(&version_id),
        None,
        Some(actor),
        &json!({ "version": version, "country": country }),
    )?;
    tx.commit()?;

    Ok((
        json!({
            "id": pack_id,
            "publisher": publisher,
            "country": country,
            "jurisdiction": jurisdiction,
            "active_version_id": if activate { Some(version_id.clone()) } else { existing_pack.flatten() },
            "status": if activate { "active" } else { "installed" }
        }),
        json!({
            "id": version_id,
            "pack_id": pack_id,
            "version": version,
            "digest": digest,
            "effective_from": effective_from,
            "status": if activate { "active" } else { "installed" }
        }),
    ))
}

fn load_active_pack_context(
    conn: &Connection,
) -> Result<Option<(String, String, Value)>, ApiError> {
    let active: Option<(String, String, String)> = conn
        .query_row(
            "SELECT cp.id, cpv.id, cpv.pack_json
             FROM country_packs cp
             JOIN country_pack_versions cpv ON cpv.id = cp.active_version_id
             WHERE cp.status = 'active'
             ORDER BY cp.updated_at DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    let row = match active {
        Some(r) => Some(r),
        None => conn
            .query_row(
                "SELECT cp.id, cpv.id, cpv.pack_json
                 FROM country_packs cp
                 JOIN country_pack_versions cpv ON cpv.id = COALESCE(cp.active_version_id, (SELECT id FROM country_pack_versions WHERE pack_id = cp.id ORDER BY created_at DESC LIMIT 1))
                 ORDER BY cp.updated_at DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?,
    };

    if let Some((pid, vid, pjson)) = row {
        let parsed: Value = serde_json::from_str(&pjson)
            .map_err(|e| ApiError::internal(format!("Corrupt stored tax pack JSON: {e}")))?;
        Ok(Some((pid, vid, parsed)))
    } else {
        Ok(None)
    }
}

fn load_settings_tax_flags(conn: &Connection) -> Result<(bool, String, String, f64), ApiError> {
    let mut stmt = conn.prepare(
        "SELECT key, value FROM settings WHERE key IN ('taxes_enabled', 'country', 'tax_mode', 'tax_rate', 'inclusive_pricing')",
    )?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut map = HashMap::new();
    for (k, v) in rows {
        map.insert(k, v);
    }
    let taxes_enabled = map
        .get("taxes_enabled")
        .map(|v| {
            !matches!(
                v.trim().to_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
        })
        .unwrap_or(true);
    let country = map
        .get("country")
        .cloned()
        .unwrap_or_else(|| "*".to_string());
    let tax_mode = map
        .get("tax_mode")
        .cloned()
        .unwrap_or_else(|| "exclusive".to_string());
    let tax_rate = map
        .get("tax_rate")
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n >= 0.0)
        .unwrap_or(0.0);
    Ok((taxes_enabled, country, tax_mode, tax_rate))
}

async fn list_tax_packs(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let payload = run_read_api(&st.db, |conn| {
        let (taxes_enabled, country, tax_mode, tax_rate) = load_settings_tax_flags(conn)?;
        let mut stmt = conn.prepare(
            "SELECT cp.id, cp.publisher, cp.country, cp.jurisdiction, cp.active_version_id, cp.status,
                    cp.disclaimer_acknowledged_at, cp.created_at, cp.updated_at,
                    cpv.version, cpv.effective_from, cpv.published_at, cpv.pack_json
             FROM country_packs cp
             LEFT JOIN country_pack_versions cpv ON cpv.id = cp.active_version_id
             ORDER BY (cp.status = 'active') DESC, cp.updated_at DESC",
        )?;
        let packs: Vec<Value> = stmt
            .query_map([], |r| {
                let pjson_str: Option<String> = r.get(12)?;
                let pjson: Value = pjson_str
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or(Value::Null);
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "publisher": r.get::<_, String>(1)?,
                    "country": r.get::<_, String>(2)?,
                    "jurisdiction": r.get::<_, String>(3)?,
                    "active_version_id": r.get::<_, Option<String>>(4)?,
                    "status": r.get::<_, String>(5)?,
                    "disclaimer_acknowledged_at": r.get::<_, Option<String>>(6)?,
                    "created_at": r.get::<_, String>(7)?,
                    "updated_at": r.get::<_, String>(8)?,
                    "active_version": r.get::<_, Option<String>>(9)?,
                    "effective_from": r.get::<_, Option<String>>(10)?,
                    "published_at": r.get::<_, Option<String>>(11)?,
                    "inclusive_pricing_default": pjson.get("inclusivePricingDefault").and_then(|v| v.as_bool()),
                    "currency": pjson.get("currency").and_then(|v| v.as_str()),
                    "categories": pjson.get("categories").cloned().unwrap_or_else(|| json!([])),
                    "rules": pjson.get("rules").cloned().unwrap_or_else(|| json!([]))
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let active_pack = packs
            .iter()
            .find(|p| p.get("status").and_then(|s| s.as_str()) == Some("active"))
            .cloned()
            .or_else(|| packs.first().cloned());

        Ok(json!({
            "packs": packs,
            "activePack": active_pack,
            "settings": {
                "taxesEnabled": taxes_enabled,
                "country": country,
                "taxMode": tax_mode,
                "taxRate": tax_rate
            }
        }))
    })
    .await?;

    Ok(Json(payload))
}

async fn get_tax_pack(
    State(st): State<AppState>,
    AxumPath(pack_id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&pack_id, "packId")?;
    let detail = run_read_api(&st.db, move |conn| {
        let pack: Option<Value> = conn
            .query_row(
                "SELECT id, publisher, country, jurisdiction, active_version_id, status, disclaimer_acknowledged_at, created_at, updated_at
                 FROM country_packs WHERE id = ?1",
                [&pid],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "publisher": r.get::<_, String>(1)?,
                        "country": r.get::<_, String>(2)?,
                        "jurisdiction": r.get::<_, String>(3)?,
                        "active_version_id": r.get::<_, Option<String>>(4)?,
                        "status": r.get::<_, String>(5)?,
                        "disclaimer_acknowledged_at": r.get::<_, Option<String>>(6)?,
                        "created_at": r.get::<_, String>(7)?,
                        "updated_at": r.get::<_, String>(8)?
                    }))
                },
            )
            .optional()?;
        let Some(mut pack_obj) = pack else {
            return Err(ApiError::not_found("Tax pack not found"));
        };
        let mut v_stmt = conn.prepare(
            "SELECT id, version, schema_version, digest, effective_from, effective_to, min_flo_version, published_at, status, pack_json, created_at
             FROM country_pack_versions WHERE pack_id = ?1 ORDER BY created_at DESC",
        )?;
        let versions: Vec<Value> = v_stmt
            .query_map([&pid], |r| {
                let pjson: Value = r
                    .get::<_, String>(9)
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(Value::Null);
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "version": r.get::<_, String>(1)?,
                    "schema_version": r.get::<_, i64>(2)?,
                    "digest": r.get::<_, Option<String>>(3)?,
                    "effective_from": r.get::<_, String>(4)?,
                    "effective_to": r.get::<_, Option<String>>(5)?,
                    "min_flo_version": r.get::<_, String>(6)?,
                    "published_at": r.get::<_, String>(7)?,
                    "status": r.get::<_, String>(8)?,
                    "pack": pjson,
                    "created_at": r.get::<_, String>(10)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let active_vid = pack_obj
            .get("active_version_id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or_else(|| {
                versions
                    .first()
                    .and_then(|v| v.get("id").and_then(|s| s.as_str()).map(str::to_string))
            });

        let mut categories = Vec::new();
        let mut rules = Vec::new();
        let mut overrides = Vec::new();
        if let Some(ref vid) = active_vid {
            let mut c_stmt = conn.prepare(
                "SELECT id, category_id, label, default_behavior, definition_json FROM tax_categories WHERE pack_version_id = ?1",
            )?;
            categories = c_stmt
                .query_map([vid], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "category_id": r.get::<_, String>(1)?,
                        "label": r.get::<_, String>(2)?,
                        "default_behavior": r.get::<_, Option<String>>(3)?,
                        "definition": r.get::<_, String>(4).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null)
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;

            let mut r_stmt = conn.prepare(
                "SELECT id, rule_id, label, calculation_type, rate, rate_bps, amount, amount_minor, applies_per, base_rule_ids
                 FROM tax_rules WHERE pack_version_id = ?1",
            )?;
            rules = r_stmt
                .query_map([vid], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "rule_id": r.get::<_, String>(1)?,
                        "label": r.get::<_, String>(2)?,
                        "calculation_type": r.get::<_, String>(3)?,
                        "rate": r.get::<_, Option<String>>(4)?,
                        "rate_bps": r.get::<_, Option<i64>>(5)?,
                        "amount": r.get::<_, Option<String>>(6)?,
                        "amount_minor": r.get::<_, Option<i64>>(7)?,
                        "applies_per": r.get::<_, Option<String>>(8)?,
                        "base_rule_ids": r.get::<_, Option<String>>(9)?
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;

            let mut o_stmt = conn.prepare(
                "SELECT id, entity_type, entity_id, field_name, value_json, created_at FROM tax_overrides WHERE pack_version_id = ?1 ORDER BY created_at DESC",
            )?;
            overrides = o_stmt
                .query_map([vid], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "entity_type": r.get::<_, String>(1)?,
                        "entity_id": r.get::<_, Option<String>>(2)?,
                        "field_name": r.get::<_, String>(3)?,
                        "value": r.get::<_, String>(4).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null),
                        "created_at": r.get::<_, String>(5)?
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
        }

        if let Some(obj) = pack_obj.as_object_mut() {
            obj.insert("versions".to_string(), Value::Array(versions));
            obj.insert("categories".to_string(), Value::Array(categories));
            obj.insert("rules".to_string(), Value::Array(rules));
            obj.insert("overrides".to_string(), Value::Array(overrides));
        }
        Ok(pack_obj)
    })
    .await?;

    Ok(Json(detail))
}

async fn delete_tax_pack(
    State(st): State<AppState>,
    AxumPath(pack_id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&pack_id, "packId")?;
    run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let exists: Option<String> = tx
            .query_row("SELECT id FROM country_packs WHERE id = ?1", [&pid], |r| {
                r.get(0)
            })
            .optional()?;
        if exists.is_none() {
            return Err(ApiError::not_found("Tax pack not found"));
        }
        let mut stmt = tx.prepare("SELECT id FROM country_pack_versions WHERE pack_id = ?1")?;
        let vids: Vec<String> = stmt
            .query_map([&pid], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        for vid in vids {
            tx.execute(
                "DELETE FROM tax_categories WHERE pack_version_id = ?1",
                [&vid],
            )?;
            tx.execute("DELETE FROM tax_rules WHERE pack_version_id = ?1", [&vid])?;
            tx.execute(
                "DELETE FROM tax_overrides WHERE pack_version_id = ?1",
                [&vid],
            )?;
            tx.execute(
                "DELETE FROM installed_print_templates WHERE pack_version_id = ?1",
                [&vid],
            )?;
        }
        tx.execute(
            "DELETE FROM country_pack_versions WHERE pack_id = ?1",
            [&pid],
        )?;
        tx.execute("DELETE FROM country_packs WHERE id = ?1", [&pid])?;
        insert_tax_audit(
            &tx,
            "delete_pack",
            Some(&pid),
            None,
            None,
            Some("system"),
            &json!({}),
        )?;
        tx.commit()?;
        Ok(json!({ "deleted": true, "id": pid }))
    })
    .await
    .map(Json)
}

async fn get_tax_packs_catalog(State(_st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let mut packs = Vec::with_capacity(BUNDLED_PACKS.len());
    for b in BUNDLED_PACKS {
        if let Ok(v) = serde_json::from_str::<Value>(b.json_str) {
            packs.push(json!({
                "id": v.get("id").and_then(|x| x.as_str()).unwrap_or(b.id),
                "publisher": v.get("publisher").and_then(|x| x.as_str()).unwrap_or("OrderiX Community"),
                "country": v.get("country").and_then(|x| x.as_str()).unwrap_or(b.country),
                "jurisdiction": v.get("jurisdiction").and_then(|x| x.as_str()).unwrap_or("*"),
                "currency": v.get("currency").and_then(|x| x.as_str()),
                "version": v.get("version").and_then(|x| x.as_str()).unwrap_or("0.0.1"),
                "publishedAt": v.get("publishedAt").and_then(|x| x.as_str()).unwrap_or("2026-01-01"),
                "minFloVersion": v.get("minFloVersion").and_then(|x| x.as_str()).unwrap_or("2.4.0"),
                "sourceType": v.get("sourceType").and_then(|x| x.as_str()).unwrap_or("community"),
                "bundled": true,
                "digest": sha256_hex(b.json_str)
            }));
        }
    }
    Ok(Json(json!({
        "schemaVersion": 1,
        "source": "bundled",
        "packs": packs
    })))
}

async fn install_catalog_tax_pack(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let activate = json_bool(body.get("activate"), true);
    let actor = body
        .get("actor_user_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("system")
        .to_string();

    let pack_val = if let Some(p) = body.get("pack").filter(|v| v.is_object()) {
        p.clone()
    } else {
        let target_id = body
            .get("packId")
            .or_else(|| body.get("id"))
            .or_else(|| body.get("country"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ApiError::bad_request("packId, country, or pack object is required"))?;
        find_bundled_pack(target_id).ok_or_else(|| {
            ApiError::not_found(format!("Tax pack '{target_id}' not found in catalog"))
        })?
    };

    let (pack_out, ver_out) = run_write_api(&st.db, move |conn| {
        let (p, v) = install_pack_json_tx(conn, &pack_val, activate, &actor)?;
        Ok(json!({ "pack": p, "version": v }))
    })
    .await
    .map(|v| {
        (
            v.get("pack").cloned().unwrap_or(Value::Null),
            v.get("version").cloned().unwrap_or(Value::Null),
        )
    })?;

    Ok((
        StatusCode::CREATED,
        Json(json!({ "installed": true, "pack": pack_out, "version": ver_out })),
    ))
}

async fn check_tax_pack_updates(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let updates = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT cp.id, cp.country, cp.publisher, COALESCE(cpv.version, '0.0.0')
             FROM country_packs cp
             LEFT JOIN country_pack_versions cpv ON cpv.id = cp.active_version_id",
        )?;
        let installed = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut list = Vec::new();
        for (pid, country, publisher, cur_ver) in installed {
            if let Some(bundled) = find_bundled_pack(&pid) {
                let latest_ver = bundled
                    .get("version")
                    .and_then(|v| v.as_str())
                    .unwrap_or("0.0.0");
                if latest_ver != cur_ver {
                    list.push(json!({
                        "packId": pid,
                        "country": country,
                        "publisher": publisher,
                        "currentVersion": cur_ver,
                        "latestVersion": latest_ver
                    }));
                }
            }
        }
        Ok(list)
    })
    .await?;

    Ok(Json(json!({ "updates": updates, "count": updates.len() })))
}

async fn ensure_country_tax_pack(
    State(st): State<AppState>,
    body: Option<Json<Value>>,
) -> Result<Json<Value>, ApiError> {
    let req_country = body
        .as_ref()
        .and_then(|b| b.get("country"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_uppercase())
        .filter(|s| !s.is_empty());

    let res = run_write_api(&st.db, move |conn| {
        let (_, settings_country, _, _) = load_settings_tax_flags(conn)?;
        let target_country = req_country.unwrap_or_else(|| settings_country.to_uppercase());

        // Check if an active pack already matches country
        if let Some((pid, vid, pack)) = load_active_pack_context(conn)? {
            let p_country = pack
                .get("country")
                .and_then(|v| v.as_str())
                .unwrap_or("*")
                .to_uppercase();
            if target_country == "*" || p_country == target_country {
                return Ok(json!({
                    "ensured": true,
                    "packId": pid,
                    "versionId": vid,
                    "country": p_country,
                    "alreadyActive": true
                }));
            }
        }

        let chosen = find_bundled_pack(&target_country)
            .or_else(|| find_bundled_pack("generic"))
            .ok_or_else(|| ApiError::internal("Generic fallback tax pack missing"))?;
        let (pack_out, ver_out) = install_pack_json_tx(conn, &chosen, true, "system")?;
        Ok(json!({
            "ensured": true,
            "pack": pack_out,
            "version": ver_out,
            "alreadyActive": false
        }))
    })
    .await?;

    Ok(Json(res))
}

async fn get_manual_tax_config(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let res = run_read_api(&st.db, |conn| {
        let (taxes_enabled, country, tax_mode, tax_rate) = load_settings_tax_flags(conn)?;
        let active = load_active_pack_context(conn)?;
        if let Some((pid, vid, pack)) = active {
            let inclusive = pack
                .get("inclusivePricingDefault")
                .and_then(|v| v.as_bool())
                .unwrap_or(tax_mode == "inclusive");
            let rules = pack.get("rules").cloned().unwrap_or_else(|| json!([]));
            let categories = pack.get("categories").cloned().unwrap_or_else(|| json!([]));
            let first_rate = rules
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|r| r.get("rate"))
                .and_then(|v| {
                    v.as_str()
                        .and_then(|s| s.parse::<f64>().ok())
                        .or_else(|| v.as_f64())
                })
                .unwrap_or(tax_rate);
            Ok(json!({
                "packId": pid,
                "versionId": vid,
                "country": pack.get("country").and_then(|v| v.as_str()).unwrap_or(&country),
                "taxesEnabled": taxes_enabled,
                "inclusivePricing": inclusive,
                "taxRate": first_rate,
                "rules": rules,
                "categories": categories
            }))
        } else {
            Ok(json!({
                "packId": Value::Null,
                "versionId": Value::Null,
                "country": country,
                "taxesEnabled": taxes_enabled,
                "inclusivePricing": tax_mode == "inclusive",
                "taxRate": tax_rate,
                "rules": [],
                "categories": []
            }))
        }
    })
    .await?;

    Ok(Json(res))
}

async fn save_manual_tax_config(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let taxes_enabled = json_bool(
        body.get("taxesEnabled")
            .or_else(|| body.get("taxes_enabled")),
        true,
    );
    let inclusive = json_bool(
        body.get("inclusivePricing")
            .or_else(|| body.get("inclusive_pricing")),
        false,
    );
    let country = body
        .get("country")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("CUSTOM")
        .to_string();
    let label = body
        .get("taxLabel")
        .or_else(|| body.get("label"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Sales Tax")
        .to_string();

    let rate_opt = body
        .get("taxRate")
        .or_else(|| body.get("rate"))
        .map(|v| json_f64(v, "taxRate"))
        .transpose()?
        .flatten();
    if let Some(r) = rate_opt
        && (!r.is_finite() || r < 0.0 || r > 100.0)
    {
        return Err(ApiError::unprocessable("taxRate must be between 0 and 100"));
    }

    let rules_json = if let Some(arr) = body.get("rules").and_then(|v| v.as_array()) {
        for r in arr {
            if let Some(rate_val) = r.get("rate") {
                if let Some(n) = json_f64(rate_val, "rule.rate")?
                    && (n < 0.0 || n > 100.0)
                {
                    return Err(ApiError::unprocessable(
                        "rule.rate must be between 0 and 100",
                    ));
                }
            }
            if let Some(amt_val) = r.get("amount") {
                if let Some(n) = json_f64(amt_val, "rule.amount")?
                    && n < 0.0
                {
                    return Err(ApiError::unprocessable("rule.amount cannot be negative"));
                }
            }
        }
        Value::Array(arr.clone())
    } else {
        let rate_num = rate_opt.unwrap_or(0.0);
        if rate_num > 0.0 {
            json!([{
                "id": "manual_tax",
                "label": label,
                "type": "percent",
                "categoryIds": ["standard", "packaging", "delivery", "service_charge", "addon", "unclassified"],
                "rate": format!("{rate_num}")
            }])
        } else {
            json!([])
        }
    };

    let rule_ids: Vec<String> = rules_json
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|r| r.get("id").and_then(|v| v.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let categories_json = if let Some(cats) = body.get("categories").and_then(|v| v.as_array()) {
        Value::Array(cats.clone())
    } else {
        json!([
            { "id": "standard", "label": "Standard", "ruleIds": rule_ids },
            { "id": "exempt", "label": "Tax Exempt", "ruleIds": [] },
            { "id": "packaging", "label": "Packaging", "ruleIds": rule_ids },
            { "id": "delivery", "label": "Delivery", "ruleIds": rule_ids },
            { "id": "service_charge", "label": "Service charge", "ruleIds": rule_ids },
            { "id": "addon", "label": "Add-on", "ruleIds": rule_ids },
            { "id": "unclassified", "label": "Unclassified", "ruleIds": rule_ids }
        ])
    };

    let primary_rate = rate_opt.unwrap_or_else(|| {
        rules_json
            .as_array()
            .and_then(|a| a.first())
            .and_then(|r| r.get("rate"))
            .and_then(|v| {
                v.as_str()
                    .and_then(|s| s.parse::<f64>().ok())
                    .or_else(|| v.as_f64())
            })
            .unwrap_or(0.0)
    });

    let res = run_write_api(&st.db, move |conn| {
        let version_tag = format!("manual-{}", chrono::Utc::now().timestamp_millis());
        let pack_json = json!({
            "schemaVersion": 1,
            "id": "manual-custom",
            "publisher": "Store Manual Config",
            "sourceType": "manual",
            "version": version_tag,
            "country": country,
            "jurisdiction": "*",
            "effectiveFrom": "2026-01-01",
            "publishedAt": crate::accounting::business_date_for_store(conn),
            "minFloVersion": "2.4.0",
            "inclusivePricingDefault": inclusive,
            "categories": categories_json,
            "defaultCategories": {
                "product": "standard",
                "packaging": "packaging",
                "delivery": "delivery",
                "service_charge": "service_charge",
                "addon": "addon"
            },
            "unclassifiedCategoryId": "unclassified",
            "rules": rules_json,
            "taxRounding": { "scope": "document", "method": "half_up", "decimalPlaces": 2, "remainderAllocation": "largest_remainder" },
            "payableRounding": { "increment": "0.01", "method": "half_up" }
        });

        let (pack_out, ver_out) = install_pack_json_tx(conn, &pack_json, true, "system")?;
        let tx = conn.transaction()?;
        for (k, v) in [
            ("taxes_enabled", if taxes_enabled { "1".to_string() } else { "0".to_string() }),
            ("tax_mode", if inclusive { "inclusive".to_string() } else { "exclusive".to_string() }),
            ("tax_rate", format!("{primary_rate}")),
        ] {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                rusqlite::params![k, v],
            )?;
        }
        tx.commit()?;
        Ok(json!({
            "saved": true,
            "pack": pack_out,
            "version": ver_out,
            "taxesEnabled": taxes_enabled,
            "inclusivePricing": inclusive,
            "taxRate": primary_rate
        }))
    })
    .await?;

    Ok(Json(res))
}

async fn list_tax_overrides(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let overrides = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, pack_version_id, entity_type, entity_id, field_name, value_json, created_by_user_id, created_at
             FROM tax_overrides ORDER BY created_at DESC",
        )?;
        let out = stmt
            .query_map([], |r| {
                let val_str: String = r.get(5)?;
                let val: Value = serde_json::from_str(&val_str).unwrap_or(Value::Null);
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "pack_version_id": r.get::<_, String>(1)?,
                    "entity_type": r.get::<_, String>(2)?,
                    "entity_id": r.get::<_, Option<String>>(3)?,
                    "field_name": r.get::<_, String>(4)?,
                    "value": val,
                    "created_by_user_id": r.get::<_, Option<String>>(6)?,
                    "created_at": r.get::<_, String>(7)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    Ok(Json(json!({ "overrides": overrides })))
}

async fn create_tax_override(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let entity_type = body
        .get("entity_type")
        .or_else(|| body.get("entityType"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default();
    if !matches!(
        entity_type.as_str(),
        "product" | "category" | "charge" | "rule" | "global"
    ) {
        return Err(ApiError::unprocessable(
            "entity_type must be product, category, charge, rule, or global",
        ));
    }
    let entity_id = body
        .get("entity_id")
        .or_else(|| body.get("entityId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let field_name = validate_non_empty_str(
        body.get("field_name")
            .or_else(|| body.get("fieldName"))
            .and_then(|v| v.as_str()),
        "field_name",
        80,
    )?;
    let value_val = body
        .get("value")
        .or_else(|| body.get("value_json"))
        .cloned()
        .ok_or_else(|| ApiError::bad_request("value is required"))?;
    let req_vid = body
        .get("pack_version_id")
        .or_else(|| body.get("packVersionId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let actor = body
        .get("created_by_user_id")
        .and_then(|v| v.as_str())
        .unwrap_or("system")
        .to_string();

    if field_name == "rate"
        && let Some(n) = json_f64(&value_val, "rate")?
        && (n < 0.0 || n > 100.0)
    {
        return Err(ApiError::unprocessable(
            "Override rate must be between 0 and 100",
        ));
    }

    let created = run_write_api(&st.db, move |conn| {
        let pack_version_id = match req_vid {
            Some(vid) => {
                let exists: Option<String> = conn
                    .query_row(
                        "SELECT id FROM country_pack_versions WHERE id = ?1",
                        [&vid],
                        |r| r.get(0),
                    )
                    .optional()?;
                exists.ok_or_else(|| ApiError::not_found("pack_version_id not found"))?
            }
            None => load_active_pack_context(conn)?
                .map(|(_, vid, _)| vid)
                .ok_or_else(|| ApiError::unprocessable("No active tax pack version installed"))?,
        };

        let oid = Uuid::new_v4().to_string();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO tax_overrides (id, pack_version_id, entity_type, entity_id, field_name, value_json, created_by_user_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                oid,
                pack_version_id,
                entity_type,
                entity_id,
                field_name,
                value_val.to_string(),
                actor
            ],
        )?;
        insert_tax_audit(
            &tx,
            "create_override",
            None,
            Some(&pack_version_id),
            Some(&oid),
            Some(&actor),
            &json!({ "entity_type": entity_type, "entity_id": entity_id, "field_name": field_name }),
        )?;
        tx.commit()?;
        Ok(json!({
            "id": oid,
            "pack_version_id": pack_version_id,
            "entity_type": entity_type,
            "entity_id": entity_id,
            "field_name": field_name,
            "value": value_val
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_tax_override(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let oid = validate_id_str(&id, "override id")?;
    let rate_bps = body.get("rate_bps").and_then(|v| v.as_i64());
    let is_active = body
        .get("is_active")
        .and_then(|v| v.as_bool())
        .map(|b| if b { 1i64 } else { 0i64 });
    run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let pvid: Option<String> = tx
            .query_row(
                "SELECT pack_version_id FROM tax_overrides WHERE id = ?1",
                [&oid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(pack_version_id) = pvid else {
            return Err(ApiError::not_found("Tax override not found"));
        };
        if let Some(bps) = rate_bps {
            tx.execute(
                "UPDATE tax_overrides SET rate_bps = ?1 WHERE id = ?2",
                rusqlite::params![bps, &oid],
            )?;
        }
        if let Some(active) = is_active {
            tx.execute(
                "UPDATE tax_overrides SET is_active = ?1 WHERE id = ?2",
                rusqlite::params![active, &oid],
            )?;
        }
        insert_tax_audit(
            &tx,
            "update_override",
            None,
            Some(&pack_version_id),
            None,
            None,
            &json!({}),
        )?;
        tx.commit()?;
        Ok(json!({ "id": oid, "updated": true }))
    })
    .await
    .map(Json)
}

async fn delete_tax_override(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let oid = validate_id_str(&id, "override id")?;
    run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let pvid: Option<String> = tx
            .query_row(
                "SELECT pack_version_id FROM tax_overrides WHERE id = ?1",
                [&oid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(pack_version_id) = pvid else {
            return Err(ApiError::not_found("Tax override not found"));
        };
        tx.execute("DELETE FROM tax_overrides WHERE id = ?1", [&oid])?;
        insert_tax_audit(
            &tx,
            "delete_override",
            None,
            Some(&pack_version_id),
            Some(&oid),
            Some("system"),
            &json!({}),
        )?;
        tx.commit()?;
        Ok(json!({ "deleted": true, "id": oid }))
    })
    .await
    .map(Json)
}

async fn list_tax_audit(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let logs = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, action, pack_id, pack_version_id, override_id, actor_user_id, details_json, created_at
             FROM tax_config_audit ORDER BY id DESC LIMIT 200",
        )?;
        let out = stmt
            .query_map([], |r| {
                let details: Value = r
                    .get::<_, Option<String>>(6)?
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(Value::Null);
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "action": r.get::<_, String>(1)?,
                    "pack_id": r.get::<_, Option<String>>(2)?,
                    "pack_version_id": r.get::<_, Option<String>>(3)?,
                    "override_id": r.get::<_, Option<String>>(4)?,
                    "actor_user_id": r.get::<_, Option<String>>(5)?,
                    "details": details,
                    "created_at": r.get::<_, String>(7)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    Ok(Json(json!({ "audit": logs, "logs": logs })))
}

async fn activate_tax_pack_version(
    State(st): State<AppState>,
    AxumPath((pack_id, version_id)): AxumPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&pack_id, "packId")?;
    let vid = validate_id_str(&version_id, "versionId")?;

    let res = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let pack_exists: Option<String> = tx
            .query_row("SELECT id FROM country_packs WHERE id = ?1", [&pid], |r| r.get(0))
            .optional()?;
        if pack_exists.is_none() {
            return Err(ApiError::not_found("Tax pack not found"));
        }

        let ver_row: Option<(String, String)> = tx
            .query_row(
                "SELECT version, pack_json FROM country_pack_versions WHERE id = ?1 AND pack_id = ?2",
                rusqlite::params![vid, pid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((ver_str, pack_json_str)) = ver_row else {
            return Err(ApiError::not_found("Tax pack version not found"));
        };
        let pack_val: Value = serde_json::from_str(&pack_json_str)
            .map_err(|e| ApiError::internal(format!("Corrupt stored tax pack JSON: {e}")))?;

        sync_pack_categories_and_rules(&tx, &vid, &pack_val)?;

        tx.execute(
            "UPDATE country_packs SET status = 'installed', updated_at = datetime('now') WHERE id != ?1 AND status = 'active'",
            [&pid],
        )?;
        tx.execute(
            "UPDATE country_pack_versions SET status = 'installed' WHERE pack_id = ?1 AND id != ?2",
            rusqlite::params![pid, vid],
        )?;
        tx.execute(
            "UPDATE country_pack_versions SET status = 'active' WHERE id = ?1",
            [&vid],
        )?;
        tx.execute(
            "UPDATE country_packs SET active_version_id = ?1, status = 'active', updated_at = datetime('now') WHERE id = ?2",
            rusqlite::params![vid, pid],
        )?;

        insert_tax_audit(
            &tx,
            "activate_pack_version",
            Some(&pid),
            Some(&vid),
            None,
            Some("system"),
            &json!({ "version": ver_str }),
        )?;
        tx.commit()?;

        Ok(json!({
            "activated": true,
            "packId": pid,
            "versionId": vid,
            "version": ver_str,
            "status": "active"
        }))
    })
    .await?;

    Ok(Json(res))
}

async fn reinstall_tax_pack_version(
    State(st): State<AppState>,
    AxumPath((pack_id, version_id)): AxumPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&pack_id, "packId")?;
    let vid = validate_id_str(&version_id, "versionId")?;

    let res = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let ver_row: Option<(String, String)> = tx
            .query_row(
                "SELECT version, pack_json FROM country_pack_versions WHERE id = ?1 AND pack_id = ?2",
                rusqlite::params![vid, pid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((ver_str, stored_json)) = ver_row else {
            return Err(ApiError::not_found("Tax pack version not found"));
        };
        let fresh_pack = find_bundled_pack(&pid).unwrap_or_else(|| {
            serde_json::from_str(&stored_json).unwrap_or(Value::Null)
        });
        if !fresh_pack.is_object() {
            return Err(ApiError::internal("Stored pack definition is invalid"));
        }
        let fresh_str = fresh_pack.to_string();
        let digest = sha256_hex(&fresh_str);
        tx.execute(
            "UPDATE country_pack_versions SET pack_json = ?1, digest = ?2 WHERE id = ?3",
            rusqlite::params![fresh_str, digest, vid],
        )?;
        sync_pack_categories_and_rules(&tx, &vid, &fresh_pack)?;
        insert_tax_audit(
            &tx,
            "reinstall_pack_version",
            Some(&pid),
            Some(&vid),
            None,
            Some("system"),
            &json!({ "version": ver_str, "digest": digest }),
        )?;
        tx.commit()?;

        Ok(json!({
            "reinstalled": true,
            "packId": pid,
            "versionId": vid,
            "version": ver_str,
            "digest": digest
        }))
    })
    .await?;

    Ok(Json(res))
}

async fn rollback_tax_pack(
    State(st): State<AppState>,
    AxumPath(pack_id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&pack_id, "packId")?;
    let res = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let cur_vid: Option<Option<String>> = tx
            .query_row(
                "SELECT active_version_id FROM country_packs WHERE id = ?1",
                [&pid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(active_opt) = cur_vid else {
            return Err(ApiError::not_found("Tax pack not found"));
        };

        let mut stmt = tx.prepare(
            "SELECT id, version, pack_json FROM country_pack_versions WHERE pack_id = ?1 ORDER BY rowid DESC",
        )?;
        let versions = stmt
            .query_map([&pid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let target = versions
            .into_iter()
            .find(|(vid, _, _)| Some(vid) != active_opt.as_ref())
            .ok_or_else(|| {
                ApiError::conflict("No previous version available to roll back to")
            })?;

        let (prev_vid, prev_ver, prev_json) = target;
        let pack_val: Value = serde_json::from_str(&prev_json)
            .map_err(|e| ApiError::internal(format!("Corrupt tax pack JSON: {e}")))?;
        sync_pack_categories_and_rules(&tx, &prev_vid, &pack_val)?;

        tx.execute(
            "UPDATE country_pack_versions SET status = 'installed' WHERE pack_id = ?1",
            [&pid],
        )?;
        tx.execute(
            "UPDATE country_pack_versions SET status = 'active' WHERE id = ?1",
            [&prev_vid],
        )?;
        tx.execute(
            "UPDATE country_packs SET active_version_id = ?1, status = 'active', updated_at = datetime('now') WHERE id = ?2",
            rusqlite::params![prev_vid, pid],
        )?;
        insert_tax_audit(
            &tx,
            "rollback_pack",
            Some(&pid),
            Some(&prev_vid),
            None,
            Some("system"),
            &json!({ "rolled_back_to": prev_ver }),
        )?;
        tx.commit()?;

        Ok(json!({
            "rolledBack": true,
            "packId": pid,
            "versionId": prev_vid,
            "version": prev_ver
        }))
    })
    .await?;

    Ok(Json(res))
}

async fn list_tax_categories(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let cats = run_read_api(&st.db, |conn| {
        if let Some((_, vid, pack)) = load_active_pack_context(conn)? {
            let mut stmt = conn.prepare(
                "SELECT id, category_id, label, default_behavior, definition_json FROM tax_categories WHERE pack_version_id = ?1",
            )?;
            let rows = stmt
                .query_map([&vid], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(1)?,
                        "rowId": r.get::<_, String>(0)?,
                        "label": r.get::<_, String>(2)?,
                        "defaultBehavior": r.get::<_, Option<String>>(3)?,
                        "definition": r.get::<_, String>(4).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null)
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            if !rows.is_empty() {
                return Ok(rows);
            }
            if let Some(arr) = pack.get("categories").and_then(|v| v.as_array()) {
                return Ok(arr.clone());
            }
        }
        let generic = find_bundled_pack("generic").unwrap_or(Value::Null);
        Ok(generic
            .get("categories")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default())
    })
    .await?;

    Ok(Json(json!({ "categories": cats })))
}

#[derive(Clone, Debug)]
struct RuleDef {
    id: String,
    label: String,
    rule_type: String,
    rate_pct: f64,
    amount_minor: i64,
    applies_per: String,
    category_ids: HashSet<String>,
    base_rule_ids: Vec<String>,
}

fn parse_rules_from_pack(
    pack: &Value,
    overrides: &[(String, Option<String>, String, Value)],
) -> HashMap<String, RuleDef> {
    let mut map = HashMap::new();
    if let Some(arr) = pack.get("rules").and_then(|v| v.as_array()) {
        for r in arr {
            let id = match r.get("id").and_then(|v| v.as_str()) {
                Some(s) if !s.trim().is_empty() => s.trim().to_string(),
                _ => continue,
            };
            let label = r
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or(&id)
                .to_string();
            let rule_type = r
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("percent")
                .to_string();
            let mut rate_pct = r
                .get("rate")
                .and_then(|v| {
                    v.as_str()
                        .and_then(|s| s.trim().parse::<f64>().ok())
                        .or_else(|| v.as_f64())
                })
                .unwrap_or(0.0);
            let mut amount_minor = r
                .get("amount")
                .and_then(|v| {
                    v.as_str()
                        .and_then(|s| s.trim().parse::<f64>().ok())
                        .or_else(|| v.as_f64())
                })
                .map(|a| (a * 100.0).round() as i64)
                .unwrap_or(0);
            let applies_per = r
                .get("appliesPer")
                .and_then(|v| v.as_str())
                .unwrap_or("unit")
                .to_string();
            let category_ids: HashSet<String> = r
                .get("categoryIds")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let base_rule_ids: Vec<String> = r
                .get("baseRuleIds")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();

            for (etype, eid, field, val) in overrides {
                if etype == "rule" && eid.as_deref() == Some(id.as_str()) {
                    if field == "rate"
                        && let Some(n) = val
                            .as_f64()
                            .or_else(|| val.as_str().and_then(|s| s.parse::<f64>().ok()))
                    {
                        rate_pct = n;
                    } else if field == "amount"
                        && let Some(n) = val
                            .as_f64()
                            .or_else(|| val.as_str().and_then(|s| s.parse::<f64>().ok()))
                    {
                        amount_minor = (n * 100.0).round() as i64;
                    }
                }
            }

            map.insert(
                id.clone(),
                RuleDef {
                    id,
                    label,
                    rule_type,
                    rate_pct,
                    amount_minor,
                    applies_per,
                    category_ids,
                    base_rule_ids,
                },
            );
        }
    }
    map
}

fn rules_for_category(
    pack: &Value,
    cat_id: &str,
    all_rules: &HashMap<String, RuleDef>,
) -> Vec<RuleDef> {
    let mut selected_ids: Vec<String> = Vec::new();
    if let Some(cats) = pack.get("categories").and_then(|v| v.as_array()) {
        for c in cats {
            if c.get("id").and_then(|v| v.as_str()) == Some(cat_id) {
                if let Some(rids) = c.get("ruleIds").and_then(|v| v.as_array()) {
                    for rid in rids {
                        if let Some(s) = rid.as_str() {
                            selected_ids.push(s.to_string());
                        }
                    }
                }
                break;
            }
        }
    }
    if selected_ids.is_empty() {
        for (rid, rule) in all_rules {
            if rule.category_ids.contains(cat_id) {
                selected_ids.push(rid.clone());
            }
        }
    }
    selected_ids
        .into_iter()
        .filter_map(|id| all_rules.get(&id).cloned())
        .collect()
}

fn apply_payable_rounding(total_minor: i64, pack: &Value) -> i64 {
    let inc_val = pack
        .get("payableRounding")
        .and_then(|p| p.get("increment"))
        .and_then(|v| {
            v.as_str()
                .and_then(|s| s.parse::<f64>().ok())
                .or_else(|| v.as_f64())
        })
        .unwrap_or(0.01);
    let inc_minor = ((inc_val * 100.0).round() as i64).max(1);
    if inc_minor <= 1 {
        return total_minor;
    }
    let method = pack
        .get("payableRounding")
        .and_then(|p| p.get("method"))
        .and_then(|v| v.as_str())
        .unwrap_or("half_up");
    let ratio = (total_minor as f64) / (inc_minor as f64);
    let mult = match method {
        "down" => ratio.floor() as i64,
        "up" => ratio.ceil() as i64,
        _ => round_half_up_i64(ratio),
    };
    mult * inc_minor
}

fn evaluate_tax_calculation(conn: &Connection, body: &Value) -> Result<Value, ApiError> {
    let (settings_enabled, settings_country, settings_mode, settings_rate) =
        load_settings_tax_flags(conn)?;

    let pack_override = body.get("pack").filter(|v| v.is_object()).cloned();
    let active_ctx = if let Some(p) = pack_override {
        let pid = p
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("inline")
            .to_string();
        Some((pid, "inline".to_string(), p))
    } else if let Some(req_pid) = body.get("packId").and_then(|v| v.as_str()) {
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT cpv.id, cpv.pack_json
                 FROM country_packs cp
                 JOIN country_pack_versions cpv ON cpv.id = COALESCE(cp.active_version_id, (SELECT id FROM country_pack_versions WHERE pack_id = cp.id ORDER BY rowid DESC LIMIT 1))
                 WHERE cp.id = ?1",
                [req_pid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            Some((vid, pjson)) => Some((
                req_pid.to_string(),
                vid,
                serde_json::from_str(&pjson).unwrap_or(Value::Null),
            )),
            None => {
                find_bundled_pack(req_pid).map(|p| (req_pid.to_string(), "bundled".to_string(), p))
            }
        }
    } else {
        load_active_pack_context(conn)?
    };

    let (pack_id, pack_version_id, pack) = match active_ctx {
        Some((pid, vid, p)) => (Some(pid), Some(vid), p),
        None => {
            if settings_rate > 0.0 {
                (
                    None,
                    None,
                    json!({
                        "id": "settings-fallback",
                        "country": settings_country,
                        "inclusivePricingDefault": settings_mode == "inclusive",
                        "categories": [
                            { "id": "standard", "label": "Standard", "ruleIds": ["settings_rate"] },
                            { "id": "packaging", "label": "Packaging", "ruleIds": ["settings_rate"] },
                            { "id": "delivery", "label": "Delivery", "ruleIds": ["settings_rate"] },
                            { "id": "service_charge", "label": "Service charge", "ruleIds": ["settings_rate"] },
                            { "id": "addon", "label": "Add-on", "ruleIds": ["settings_rate"] },
                            { "id": "unclassified", "label": "Unclassified", "ruleIds": ["settings_rate"] }
                        ],
                        "defaultCategories": {
                            "product": "standard",
                            "packaging": "packaging",
                            "delivery": "delivery",
                            "service_charge": "service_charge",
                            "addon": "addon"
                        },
                        "unclassifiedCategoryId": "unclassified",
                        "rules": [{
                            "id": "settings_rate",
                            "label": "Tax",
                            "type": "percent",
                            "categoryIds": ["standard", "packaging", "delivery", "service_charge", "addon", "unclassified"],
                            "rate": format!("{settings_rate}")
                        }]
                    }),
                )
            } else {
                let g = find_bundled_pack("generic")
                    .unwrap_or_else(|| json!({ "categories": [], "rules": [] }));
                (Some("generic".to_string()), None, g)
            }
        }
    };

    let mut overrides: Vec<(String, Option<String>, String, Value)> = Vec::new();
    if let Some(ref vid) = pack_version_id
        && vid != "inline"
        && vid != "bundled"
    {
        let mut stmt = conn.prepare(
            "SELECT entity_type, entity_id, field_name, value_json FROM tax_overrides WHERE pack_version_id = ?1",
        )?;
        overrides = stmt
            .query_map([vid], |r| {
                let v: Value = serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or(Value::Null);
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, v))
            })?
            .collect::<Result<Vec<_>, _>>()?;
    }

    let taxes_enabled = body
        .get("taxesEnabled")
        .or_else(|| body.get("taxes_enabled"))
        .map(|v| json_bool(Some(v), settings_enabled))
        .unwrap_or(settings_enabled);

    let inclusive_default = body
        .get("inclusivePricing")
        .and_then(|v| v.as_bool())
        .or_else(|| {
            pack.get("inclusivePricingDefault")
                .and_then(|v| v.as_bool())
        })
        .unwrap_or(settings_mode == "inclusive");

    let raw_items = body
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    struct EvalLine {
        name: String,
        product_id: Option<String>,
        qty: f64,
        gross_minor: i64,
        tax_category_id: String,
        behavior: String,
        exempt: bool,
    }

    let default_prod_cat = pack
        .get("defaultCategories")
        .and_then(|d| d.get("product"))
        .and_then(|v| v.as_str())
        .unwrap_or("standard")
        .to_string();

    let mut lines = Vec::new();
    let mut subtotal_minor: i64 = 0;

    for entry in &raw_items {
        let pid = entry
            .get("productId")
            .or_else(|| entry.get("product_id"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let qty = entry
            .get("quantity")
            .map(|v| json_f64(v, "item.quantity"))
            .transpose()?
            .flatten()
            .unwrap_or(1.0);
        if !qty.is_finite() || qty <= 0.0 {
            return Err(ApiError::unprocessable("item.quantity must be positive"));
        }

        let mut db_price_minor: Option<i64> = None;
        let mut db_name: Option<String> = None;
        let mut db_cat_id: Option<String> = None;
        let mut db_tax_cat: Option<String> = None;
        let mut db_tax_behavior: Option<String> = None;
        if let Some(ref p) = pid
            && let Some(row) = conn
                .query_row(
                    "SELECT name, price_minor, category_id, tax_category_id, tax_behavior FROM products WHERE id = ?1 AND deleted_at IS NULL",
                    [p],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, Option<String>>(2)?,
                            r.get::<_, Option<String>>(3)?,
                            r.get::<_, Option<String>>(4)?,
                        ))
                    },
                )
                .optional()?
        {
            db_name = Some(row.0);
            db_price_minor = Some(row.1);
            db_cat_id = row.2;
            db_tax_cat = row.3;
            db_tax_behavior = row.4;
        }

        let unit_price_minor = match entry
            .get("price")
            .or_else(|| entry.get("unit_price"))
            .map(|v| json_f64(v, "item.price"))
            .transpose()?
            .flatten()
        {
            Some(p) => to_minor_non_neg(p, "item.price")?,
            None => db_price_minor.unwrap_or(0),
        };

        let mut addons_unit_minor: i64 = 0;
        if let Some(addons) = entry.get("addons").and_then(|v| v.as_array()) {
            for a in addons {
                let ap = a
                    .get("price")
                    .map(|v| json_f64(v, "addon.price"))
                    .transpose()?
                    .flatten()
                    .unwrap_or(0.0);
                let aq = a
                    .get("quantity")
                    .map(|v| json_f64(v, "addon.quantity"))
                    .transpose()?
                    .flatten()
                    .unwrap_or(1.0);
                if aq <= 0.0 {
                    return Err(ApiError::unprocessable("addon.quantity must be positive"));
                }
                let ap_minor = to_minor_non_neg(ap, "addon.price")?;
                addons_unit_minor += round_half_up_i64((ap_minor as f64) * aq);
            }
        }

        let line_gross_minor =
            round_half_up_i64(((unit_price_minor + addons_unit_minor) as f64) * qty);
        subtotal_minor += line_gross_minor;

        let mut tax_cat = entry
            .get("taxCategoryId")
            .or_else(|| entry.get("tax_category_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(db_tax_cat)
            .unwrap_or_else(|| default_prod_cat.clone());

        let mut behavior = entry
            .get("taxBehavior")
            .or_else(|| entry.get("tax_behavior"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .or_else(|| db_tax_behavior.map(|s| s.to_lowercase()))
            .unwrap_or_else(|| {
                if inclusive_default {
                    "inclusive".to_string()
                } else {
                    "exclusive".to_string()
                }
            });

        let mut exempt = behavior == "exempt" || tax_cat == "exempt";
        for (etype, eid, field, val) in &overrides {
            let matches = (etype == "product" && pid.as_deref() == eid.as_deref())
                || (etype == "category" && db_cat_id.as_deref() == eid.as_deref())
                || etype == "global";
            if matches {
                if field == "tax_category_id"
                    && let Some(s) = val.as_str()
                {
                    tax_cat = s.to_string();
                } else if field == "tax_behavior"
                    && let Some(s) = val.as_str()
                {
                    behavior = s.to_lowercase();
                } else if field == "exempt" && val.as_bool() == Some(true) {
                    exempt = true;
                }
            }
        }

        let name = entry
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or(db_name)
            .unwrap_or_else(|| "Item".to_string());

        lines.push(EvalLine {
            name,
            product_id: pid,
            qty,
            gross_minor: line_gross_minor,
            tax_category_id: tax_cat,
            behavior,
            exempt,
        });
    }

    // Discount validation & minor allocation
    let mut discount_minor: i64 = 0;
    if let Some(disc) = body.get("discount").filter(|v| !v.is_null()) {
        let dtype = disc
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("amount")
            .to_lowercase();
        let dval = disc
            .get("value")
            .map(|v| json_f64(v, "discount.value"))
            .transpose()?
            .flatten()
            .unwrap_or(0.0);
        if !dval.is_finite() || dval < 0.0 {
            return Err(ApiError::unprocessable("discount.value cannot be negative"));
        }
        if dtype == "percentage" || dtype == "percent" {
            if dval > 100.0 {
                return Err(ApiError::unprocessable(
                    "percentage discount cannot exceed 100",
                ));
            }
            discount_minor = round_half_up_i64((subtotal_minor as f64) * dval / 100.0);
        } else {
            discount_minor = to_minor_non_neg(dval, "discount.value")?.min(subtotal_minor);
        }
    }

    // Charges validation
    let mut charges_lines: Vec<(&str, &str, i64)> = Vec::new();
    for (field, def_key) in [
        ("packaging_charge", "packaging"),
        ("delivery_charge", "delivery"),
        ("service_charge", "service_charge"),
    ] {
        let camel = match field {
            "packaging_charge" => "packagingCharge",
            "delivery_charge" => "deliveryCharge",
            _ => "serviceCharge",
        };
        if let Some(v) = body.get(field).or_else(|| body.get(camel)) {
            if let Some(n) = json_f64(v, field)? {
                let minor = to_minor_non_neg(n, field)?;
                if minor > 0 {
                    let cat = pack
                        .get("defaultCategories")
                        .and_then(|d| d.get(def_key))
                        .and_then(|x| x.as_str())
                        .unwrap_or(def_key);
                    charges_lines.push((field, cat, minor));
                }
            }
        }
    }

    // Allocate discount proportionally across item lines
    let mut item_after_discount = vec![0i64; lines.len()];
    if subtotal_minor > 0 && !lines.is_empty() {
        let mut allocated = 0i64;
        for (idx, line) in lines.iter().enumerate() {
            let share = if idx + 1 == lines.len() {
                discount_minor - allocated
            } else {
                let s = ((line.gross_minor as i128 * discount_minor as i128)
                    / subtotal_minor as i128) as i64;
                allocated += s;
                s
            };
            item_after_discount[idx] = (line.gross_minor - share).max(0);
        }
    }

    let rules_map = parse_rules_from_pack(&pack, &overrides);
    let mut breakdown_map: HashMap<String, (String, f64, i64, i64)> = HashMap::new();
    let mut total_tax_minor: i64 = 0;
    let mut total_net_minor: i64 = 0;
    let mut line_taxes = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let base_minor = item_after_discount[idx];
        if !taxes_enabled || line.exempt || base_minor == 0 {
            total_net_minor += base_minor;
            line_taxes.push(json!({
                "name": line.name,
                "productId": line.product_id,
                "netAmount": round2(minor_to_major(base_minor)),
                "taxAmount": 0.0,
                "grossAmount": round2(minor_to_major(base_minor)),
                "taxBehavior": if line.exempt { "exempt" } else { &line.behavior }
            }));
            continue;
        }

        let applicable = rules_for_category(&pack, &line.tax_category_id, &rules_map);
        if applicable.is_empty() {
            total_net_minor += base_minor;
            line_taxes.push(json!({
                "name": line.name,
                "productId": line.product_id,
                "netAmount": round2(minor_to_major(base_minor)),
                "taxAmount": 0.0,
                "grossAmount": round2(minor_to_major(base_minor)),
                "taxBehavior": line.behavior
            }));
            continue;
        }

        let mut line_tax_minor: i64 = 0;
        let mut line_net_minor: i64 = base_minor;

        if line.behavior == "inclusive" {
            let total_rate_pct: f64 = applicable
                .iter()
                .filter(|r| r.rule_type == "percent")
                .map(|r| r.rate_pct)
                .sum();
            let fixed_minor: i64 = applicable
                .iter()
                .filter(|r| r.rule_type == "fixed")
                .map(|r| {
                    if r.applies_per == "unit" {
                        round_half_up_i64((r.amount_minor as f64) * line.qty)
                    } else {
                        r.amount_minor
                    }
                })
                .sum();
            let rem_gross = (base_minor - fixed_minor).max(0);
            let r_dec = total_rate_pct / 100.0;
            let pct_tax_minor = if r_dec > 0.0 {
                round_half_up_i64((rem_gross as f64) * r_dec / (1.0 + r_dec))
            } else {
                0
            };
            line_tax_minor = (pct_tax_minor + fixed_minor).min(base_minor);
            line_net_minor = base_minor - line_tax_minor;

            let mut rem_pct = pct_tax_minor;
            let pct_rules: Vec<&RuleDef> = applicable
                .iter()
                .filter(|r| r.rule_type == "percent")
                .collect();
            for (r_idx, rule) in pct_rules.iter().enumerate() {
                let share = if r_idx + 1 == pct_rules.len() {
                    rem_pct
                } else if total_rate_pct > 0.0 {
                    let s = round_half_up_i64(
                        (pct_tax_minor as f64) * (rule.rate_pct / total_rate_pct),
                    );
                    rem_pct -= s;
                    s
                } else {
                    0
                };
                let entry = breakdown_map
                    .entry(rule.id.clone())
                    .or_insert_with(|| (rule.label.clone(), rule.rate_pct, 0, 0));
                entry.2 += line_net_minor;
                entry.3 += share;
            }
            for rule in applicable.iter().filter(|r| r.rule_type == "fixed") {
                let f_tax = if rule.applies_per == "unit" {
                    round_half_up_i64((rule.amount_minor as f64) * line.qty)
                } else {
                    rule.amount_minor
                };
                let entry = breakdown_map
                    .entry(rule.id.clone())
                    .or_insert_with(|| (rule.label.clone(), 0.0, 0, 0));
                entry.2 += line_net_minor;
                entry.3 += f_tax;
            }
        } else {
            let mut per_rule_tax: HashMap<String, i64> = HashMap::new();
            for rule in &applicable {
                let t = if rule.rule_type == "fixed" {
                    if rule.applies_per == "unit" {
                        round_half_up_i64((rule.amount_minor as f64) * line.qty)
                    } else {
                        rule.amount_minor
                    }
                } else {
                    let extra_base: i64 = rule
                        .base_rule_ids
                        .iter()
                        .filter_map(|bid| per_rule_tax.get(bid))
                        .sum();
                    round_half_up_i64(((base_minor + extra_base) as f64) * rule.rate_pct / 100.0)
                };
                per_rule_tax.insert(rule.id.clone(), t);
                line_tax_minor += t;
                let entry = breakdown_map
                    .entry(rule.id.clone())
                    .or_insert_with(|| (rule.label.clone(), rule.rate_pct, 0, 0));
                entry.2 += base_minor;
                entry.3 += t;
            }
        }

        total_net_minor += line_net_minor;
        total_tax_minor += line_tax_minor;
        line_taxes.push(json!({
            "name": line.name,
            "productId": line.product_id,
            "netAmount": round2(minor_to_major(line_net_minor)),
            "taxAmount": round2(minor_to_major(line_tax_minor)),
            "grossAmount": round2(minor_to_major(line_net_minor + line_tax_minor)),
            "taxBehavior": line.behavior
        }));
    }

    let mut charges_total_minor: i64 = 0;
    for (_cname, cat_id, c_minor) in charges_lines {
        charges_total_minor += c_minor;
        if taxes_enabled {
            let applicable = rules_for_category(&pack, cat_id, &rules_map);
            for rule in applicable {
                if rule.rule_type == "percent" && rule.rate_pct > 0.0 {
                    let t = if inclusive_default {
                        let r_dec = rule.rate_pct / 100.0;
                        round_half_up_i64((c_minor as f64) * r_dec / (1.0 + r_dec))
                    } else {
                        round_half_up_i64((c_minor as f64) * rule.rate_pct / 100.0)
                    };
                    total_tax_minor += t;
                    let entry = breakdown_map
                        .entry(rule.id.clone())
                        .or_insert_with(|| (rule.label.clone(), rule.rate_pct, 0, 0));
                    entry.2 += c_minor;
                    entry.3 += t;
                }
            }
        }
    }

    let discounted_subtotal_minor = (subtotal_minor - discount_minor).max(0);
    let raw_grand_minor = if inclusive_default {
        discounted_subtotal_minor + charges_total_minor
    } else {
        discounted_subtotal_minor + charges_total_minor + total_tax_minor
    };
    let payable_minor = apply_payable_rounding(raw_grand_minor, &pack);
    let rounding_adj_minor = payable_minor - raw_grand_minor;

    let mut breakdown: Vec<Value> = breakdown_map
        .into_iter()
        .map(|(rid, (label, rate, taxable_m, tax_m))| {
            json!({
                "ruleId": rid,
                "label": label,
                "rate": rate,
                "taxableAmount": round2(minor_to_major(taxable_m)),
                "taxAmount": round2(minor_to_major(tax_m))
            })
        })
        .collect();
    breakdown.sort_by(|a, b| {
        a.get("label")
            .and_then(|v| v.as_str())
            .cmp(&b.get("label").and_then(|v| v.as_str()))
    });

    Ok(json!({
        "subtotal": round2(minor_to_major(subtotal_minor)),
        "discountAmount": round2(minor_to_major(discount_minor)),
        "discountedSubtotal": round2(minor_to_major(discounted_subtotal_minor)),
        "chargesTotal": round2(minor_to_major(charges_total_minor)),
        "netSubtotal": round2(minor_to_major(total_net_minor)),
        "taxAmount": round2(minor_to_major(total_tax_minor)),
        "taxTotal": round2(minor_to_major(total_tax_minor)),
        "grandTotal": round2(minor_to_major(raw_grand_minor)),
        "payableTotal": round2(minor_to_major(payable_minor)),
        "roundingAdjustment": round2(minor_to_major(rounding_adj_minor)),
        "taxesEnabled": taxes_enabled,
        "inclusivePricing": inclusive_default,
        "packId": pack_id,
        "packVersionId": pack_version_id,
        "country": pack.get("country").and_then(|v| v.as_str()).unwrap_or(&settings_country),
        "taxBreakdown": breakdown,
        "lineTaxes": line_taxes
    }))
}

async fn preview_tax(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let res = run_read_api(&st.db, move |conn| evaluate_tax_calculation(conn, &body)).await?;
    Ok(Json(res))
}

async fn test_tax_calculation(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let res = run_read_api(&st.db, move |conn| evaluate_tax_calculation(conn, &body)).await?;
    Ok(Json(res))
}
