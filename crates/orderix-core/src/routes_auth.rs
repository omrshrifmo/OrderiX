use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Extension, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use axum::{Router, body::Bytes};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::security::{
    AuthenticatedUser, SessionClaims, hash_secret, sha256_hex, sign_session_jwt,
    validate_bounded_str, validate_resource_id, verify_secret, verify_session_jwt,
};
use crate::server::AppState;

pub const ALL_PERMISSIONS: &[&str] = &[
    "authorization.manage",
    "bills.discount.apply",
    "bills.generate",
    "bills.print",
    "bills.read",
    "bom.costing.manage",
    "cash.day-close",
    "cash.movements.manage",
    "cash.movements.void",
    "cash.shifts.close",
    "cash.shifts.open",
    "cash.shifts.view",
    "catalog.import-export",
    "catalog.manage",
    "catalog.view",
    "cloud.account.manage",
    "cloud.manage",
    "customers.cleanup",
    "customers.create",
    "customers.edit",
    "customers.maintenance",
    "customers.view",
    "dashboard.view",
    "database.manage",
    "finance.expenses.manage",
    "finance.expenses.view",
    "google-drive.manage",
    "haccp.logs.manage",
    "haccp.logs.view",
    "held-orders.manage",
    "hrm.payroll.manage",
    "hrm.payroll.view",
    "inventory.manage",
    "inventory.stocktake.manage",
    "inventory.view",
    "kitchen.pair",
    "kitchen.stations.manage",
    "kitchen.status.update",
    "kitchen.use",
    "mobile-access.manage",
    "orders.create",
    "orders.customer.update",
    "orders.discount.apply",
    "orders.item.cancel",
    "orders.item.restore",
    "orders.item.void",
    "orders.read",
    "orders.status.update",
    "owner.assist.view",
    "payment-methods.manage",
    "payment-methods.view",
    "payments.take",
    "pos.use",
    "printers.manage",
    "printing.execute",
    "print-templates.manage",
    "print-templates.view",
    "purchasing.orders.manage",
    "purchasing.orders.view",
    "refunds.initiate",
    "refunds.view",
    "reports.daily-sales.export",
    "reports.financial.view",
    "reports.view",
    "server-app.use",
    "settings.manage",
    "settings.view",
    "staff.operational.manage",
    "staff.privileged.manage",
    "staff.view",
    "supplies.manage",
    "support.use",
    "tables.manage",
    "tables.orders.move",
    "tables.view",
    "tax-configuration.manage",
    "tax-packs.manage",
    "tax-packs.view-test",
    "whatsapp.manage",
    "whatsapp.use",
];

pub fn permissions_for_role(role: &str) -> Vec<&'static str> {
    match role.trim().to_ascii_lowercase().as_str() {
        "owner" | "manager" | "admin" | "gm" => ALL_PERMISSIONS.to_vec(),
        "server" | "waiter" => vec![
            "pos.use",
            "orders.create",
            "orders.read",
            "orders.status.update",
            "orders.customer.update",
            "tables.view",
            "tables.orders.move",
            "customers.view",
            "customers.create",
            "bills.read",
            "server-app.use",
            "kitchen.use",
        ],
        "chef" | "kitchen" | "barista" => {
            vec!["kitchen.use", "kitchen.status.update", "orders.read"]
        }
        _ => vec![
            "pos.use",
            "orders.create",
            "orders.read",
            "bills.read",
            "bills.generate",
            "payments.take",
            "tables.view",
        ],
    }
}

pub fn auth_router() -> Router<AppState> {
    Router::new()
        .route("/api/auth/login", post(auth_login_handler))
        .route("/api/auth/logout", post(auth_logout_handler))
        .route("/api/auth/me", get(auth_me_handler))
        .route("/api/auth/setup/status", get(auth_setup_status_handler))
        .route("/api/setup/status", get(auth_setup_status_handler))
        .route(
            "/api/auth/setup/initialize",
            post(auth_setup_initialize_handler),
        )
        .route("/api/setup/initialize", post(auth_setup_initialize_handler))
        .route(
            "/api/auth/recover-password",
            post(auth_recover_password_handler),
        )
        .route("/api/auth/recover", post(auth_recover_password_handler))
        .route(
            "/api/auth/verify-admin-pin",
            post(auth_verify_admin_pin_handler),
        )
        .route(
            "/api/auth/tenants/select",
            post(auth_tenants_select_handler),
        )
        .route(
            "/api/auth/quick-pin-switch",
            post(auth_quick_pin_switch_handler),
        )
        .route("/api/authorization/users", get(authz_list_users_handler))
        .route(
            "/api/authorization/users/{p0}",
            get(authz_get_user_handler).put(authz_update_user_role_handler),
        )
        .route(
            "/api/authorization/users/{p0}/overrides",
            get(authz_get_user_overrides_handler)
                .put(authz_put_user_overrides_handler)
                .delete(authz_delete_user_overrides_handler),
        )
        .route("/api/authorization/roles", get(authz_list_roles_handler))
        .route(
            "/api/authorization/roles/{p0}",
            get(authz_get_role_handler).put(authz_put_role_handler),
        )
        .route("/api/authorization/catalog", get(authz_catalog_handler))
        .route("/api/authorization/audit", get(authz_audit_handler))
}

pub struct ClientIp(pub String);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ci| ci.0.ip().to_string())
            .or_else(|| {
                parts
                    .headers
                    .get("x-forwarded-for")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.split(',').next())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "127.0.0.1".to_string());
        Ok(Self(ip))
    }
}

pub fn extract_bearer_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn build_local_tenant_json(conn: &rusqlite::Connection, user_id: &str, role: &str) -> Value {
    let mut settings = serde_json::Map::new();
    for (k, v) in [
        ("country", "TH"),
        ("currency", "THB"),
        ("timezone", "Asia/Bangkok"),
        ("billing_type", "prepaid"),
        ("business_type", "restaurant"),
        ("tables_required", "false"),
        ("language", "en"),
        ("business_name", "OrderiX"),
        ("store_name", "OrderiX"),
    ] {
        settings.insert(k.to_string(), json!(v));
    }
    if let Ok(mut stmt) = conn.prepare("SELECT key, value FROM settings LIMIT 500")
        && let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
    {
        for row in rows.flatten() {
            if let Some(v) = row.1 {
                settings.insert(row.0, json!(v));
            }
        }
    }
    let get_str = |k: &str, default: &str| -> String {
        settings
            .get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(default)
            .to_string()
    };

    let perms = resolve_user_permissions(conn, user_id, role);
    json!({
        "id": 1,
        "business_name": get_str("business_name", "OrderiX"),
        "role": role,
        "plan": "enterprise",
        "status": "active",
        "business_type": get_str("business_type", "restaurant"),
        "language": get_str("language", "en"),
        "country": get_str("country", "TH"),
        "currency": get_str("currency", "THB"),
        "timezone": get_str("timezone", "Asia/Bangkok"),
        "billing_type": get_str("billing_type", "prepaid"),
        "permission_ids": perms
    })
}

pub fn resolve_user_permissions(
    conn: &rusqlite::Connection,
    user_id: &str,
    role: &str,
) -> Vec<String> {
    let mut perms: Vec<String> = if let Ok(Some(raw)) = conn
        .query_row(
            "SELECT permissions_json FROM authorization_roles WHERE role = ?1",
            [role],
            |r| r.get::<_, String>(0),
        )
        .optional()
    {
        serde_json::from_str::<Vec<String>>(&raw).unwrap_or_else(|_| {
            permissions_for_role(role)
                .into_iter()
                .map(str::to_string)
                .collect()
        })
    } else {
        permissions_for_role(role)
            .into_iter()
            .map(str::to_string)
            .collect()
    };

    if let Ok(mut stmt) = conn.prepare(
        "SELECT permission_id, effect FROM authorization_user_overrides WHERE user_id = ?1",
    ) && let Ok(rows) = stmt.query_map([user_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    }) {
        for (pid, effect) in rows.flatten() {
            if effect == "grant" {
                if !perms.iter().any(|p| p == &pid) {
                    perms.push(pid);
                }
            } else if effect == "deny" {
                perms.retain(|p| p != &pid);
            }
        }
    }
    perms
}

fn issue_session_for_user(
    conn: &rusqlite::Connection,
    jwt_secret: &[u8; 32],
    user_id: &str,
    email: &str,
    role: &str,
    tenant_id: i64,
    ttl_secs: i64,
) -> anyhow::Result<(String, String)> {
    let now_sec = chrono::Utc::now().timestamp();
    let jti = Uuid::new_v4().to_string();
    let claims = SessionClaims {
        user_id: user_id.to_string(),
        email: email.to_string(),
        role: role.to_string(),
        tenant_id,
        jti: jti.clone(),
        iat: now_sec,
        exp: now_sec + ttl_secs,
    };
    let token = sign_session_jwt(jwt_secret, &claims)?;
    let token_hash = sha256_hex(&token);
    let session_id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let exp_ms = claims.exp * 1000;
    conn.execute(
        "INSERT INTO user_sessions (session_id, token_hash, user_id, role, tenant_id, expires_at_ms, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![session_id, token_hash, user_id, role, tenant_id, exp_ms, now_ms],
    )?;
    Ok((token, jti))
}

#[derive(Deserialize)]
struct LoginReq {
    email: Option<String>,
    username: Option<String>,
    password: Option<String>,
    #[serde(alias = "rememberMe")]
    remember_me: Option<bool>,
}

async fn auth_login_handler(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    body: Option<Json<LoginReq>>,
) -> impl IntoResponse {
    if !st.auth_limiter.allow(&ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "Too many login attempts. Please try again later." })),
        )
            .into_response();
    }

    let Some(Json(req)) = body else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Email and password are required" })),
        )
            .into_response();
    };
    let email = req
        .email
        .or(req.username)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let password = req.password.unwrap_or_default();
    if email.is_empty() || password.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Email and password are required" })),
        )
            .into_response();
    }
    if email.len() > 254 || password.len() > 512 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Input exceeds maximum length" })),
        )
            .into_response();
    }

    let ttl = if req.remember_me.unwrap_or(false) {
        86400 * 10
    } else {
        86400
    };
    let jwt_secret = st.jwt_secret;

    let res = st
        .db
        .write(move |conn| {
            let found: Option<(String, String, String, String, String, Option<String>)> = conn
                .query_row(
                    "SELECT id, name, COALESCE(email, ''), COALESCE(role, 'cashier'), COALESCE(password_hash, ''), category_ids
                     FROM users
                     WHERE is_active = 1 AND (LOWER(email) = ?1 OR LOWER(name) = ?1)
                     LIMIT 1",
                    [&email],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )
                .optional()?;

            let Some((id, name, uemail, role, pw_hash, cat_ids_raw)) = found else {
                return Ok(json!({ "_status": 401, "error": "Invalid email or password" }));
            };
            if !verify_secret(&password, &pw_hash) {
                return Ok(json!({ "_status": 401, "error": "Invalid email or password" }));
            }

            let (token, _jti) =
                issue_session_for_user(conn, &jwt_secret, &id, &uemail, &role, 1, ttl)?;
            let tenant = build_local_tenant_json(conn, &id, &role);
            let perms = resolve_user_permissions(conn, &id, &role);
            let category_ids: Vec<String> = cat_ids_raw
                .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
                .unwrap_or_default();

            Ok(json!({
                "_status": 200,
                "ok": true,
                "access_token": token,
                "token": token,
                "token_type": "bearer",
                "expires_in": ttl,
                "user": {
                    "id": id,
                    "name": name,
                    "email": uemail,
                    "role": role,
                    "category_ids": category_ids,
                    "permission_ids": perms
                },
                "tenants": [tenant]
            }))
        })
        .await;

    match res {
        Ok(mut v) => {
            let code = v
                .as_object_mut()
                .and_then(|m| m.remove("_status"))
                .and_then(|s| s.as_u64())
                .and_then(|s| u16::try_from(s).ok())
                .and_then(|s| StatusCode::from_u16(s).ok())
                .unwrap_or(StatusCode::OK);
            (code, Json(v)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn auth_logout_handler(State(st): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    let Some(token) = extract_bearer_token(&headers) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Authentication required" })),
        )
            .into_response();
    };
    let jwt_secret = st.jwt_secret;
    let claims = match verify_session_jwt(&jwt_secret, &token) {
        Ok(c) => c,
        Err(_) => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Invalid or expired token" })),
            )
                .into_response();
        }
    };
    let token_hash = sha256_hex(&token);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let res = st
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT OR IGNORE INTO revoked_tokens (jti, user_id, expires_at_ms, revoked_at)
                 VALUES (?1, ?2, ?3, datetime('now'))",
                rusqlite::params![claims.jti, claims.user_id, claims.exp * 1000],
            )?;
            conn.execute(
                "UPDATE user_sessions SET revoked_at_ms = ?1 WHERE token_hash = ?2",
                rusqlite::params![now_ms, token_hash],
            )?;
            Ok(json!({ "ok": true, "loggedOut": true }))
        })
        .await;

    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn auth_me_handler(
    State(st): State<AppState>,
    Extension(auth_user): Extension<AuthenticatedUser>,
) -> impl IntoResponse {
    let uid = auth_user.user_id.clone();
    let res = st.db.read(move |conn| {
        let row: Option<(String, String, String, String, Option<String>)> = conn
            .query_row(
                "SELECT id, name, COALESCE(email, ''), COALESCE(role, 'cashier'), category_ids
                 FROM users WHERE id = ?1 AND is_active = 1 LIMIT 1",
                [&uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((id, name, email, role, cat_ids_raw)) = row else {
            return Ok(None);
        };
        let perms = resolve_user_permissions(conn, &id, &role);
        let category_ids: Vec<String> = cat_ids_raw
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default();
        let tenant = build_local_tenant_json(conn, &id, &role);
        Ok(Some(json!({
            "ok": true,
            "user": {
                "id": id,
                "name": name,
                "email": email,
                "role": role,
                "category_ids": category_ids,
                "permission_ids": perms
            },
            "tenants": [tenant]
        })))
    });

    match res {
        Ok(Some(v)) => (StatusCode::OK, Json(v)).into_response(),
        Ok(None) => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "User not found or inactive" })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn auth_setup_status_handler(State(st): State<AppState>) -> impl IntoResponse {
    let res = st.db.read(|conn| {
        let user_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
            .unwrap_or(0);
        let owner_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM users WHERE role = 'owner' AND is_active = 1",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let needs_setup = user_count == 0;
        Ok(json!({
            "ok": true,
            "needsSetup": needs_setup,
            "setupRequired": needs_setup,
            "initialized": !needs_setup,
            "hasAdmin": owner_count > 0,
            "userCount": user_count,
            "initialRole": "owner"
        }))
    });

    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct SetupInitializeReq {
    name: Option<String>,
    email: Option<String>,
    password: Option<String>,
    business_name: Option<String>,
    store_name: Option<String>,
    business_type: Option<String>,
    country: Option<String>,
    currency: Option<String>,
    timezone: Option<String>,
    language: Option<String>,
    service_model: Option<String>,
    billing_type: Option<String>,
    master_pin: Option<String>,
    owner_approval_pin: Option<String>,
    pin: Option<String>,
}

async fn auth_setup_initialize_handler(
    State(st): State<AppState>,
    body: Option<Json<SetupInitializeReq>>,
) -> impl IntoResponse {
    let Some(Json(req)) = body else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Setup payload is required" })),
        )
            .into_response();
    };

    let name = req.name.unwrap_or_default().trim().to_string();
    let email = req.email.unwrap_or_default().trim().to_ascii_lowercase();
    let password = req.password.unwrap_or_default();
    let pin = req
        .owner_approval_pin
        .or(req.pin)
        .unwrap_or_default()
        .trim()
        .to_string();
    let master_pin = req.master_pin.unwrap_or_default().trim().to_string();

    let jwt_secret = st.jwt_secret;
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.transaction()?;
            // Atomic check inside transaction: once any owner (or user) exists, fail closed with 403.
            let existing_users: i64 =
                tx.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
            if existing_users > 0 {
                return Ok(json!({
                    "_status": 403,
                    "error": "Setup already complete. This endpoint is disabled."
                }));
            }

            if validate_bounded_str(&name, "name", 120).is_err() {
                return Ok(json!({ "_status": 400, "error": "Valid owner name is required" }));
            }
            if email.is_empty() || email.len() > 254 || !email.contains('@') || !email.contains('.')
            {
                return Ok(json!({ "_status": 400, "error": "A valid email is required" }));
            }
            if password.len() < 8 || password.len() > 256 {
                return Ok(json!({
                    "_status": 400,
                    "error": "Password must be 8..=256 characters"
                }));
            }
            if !pin.is_empty() && !(4..=6).contains(&pin.len()) {
                return Ok(json!({ "_status": 400, "error": "Approval PIN must be 4-6 digits" }));
            }
            if !master_pin.is_empty() && master_pin.len() != 4 {
                return Ok(json!({ "_status": 400, "error": "Master PIN must be 4 digits" }));
            }

            let pw_hash = hash_secret(&password)?;
            let pin_hash = if pin.is_empty() {
                None
            } else {
                Some(hash_secret(&pin)?)
            };
            let user_id = Uuid::new_v4().to_string();

            tx.execute(
                "INSERT INTO users (id, name, email, password_hash, pin_hash, role, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'owner', 1)",
                rusqlite::params![user_id, name, email, pw_hash, pin_hash],
            )?;

            if !master_pin.is_empty() {
                let mp_hash = hash_secret(&master_pin)?;
                tx.execute(
                    "INSERT INTO master_pin_config (id, pin_hash, updated_at)
                     VALUES (1, ?1, datetime('now'))
                     ON CONFLICT(id) DO UPDATE SET pin_hash = excluded.pin_hash, updated_at = datetime('now')",
                    [mp_hash],
                )?;
            }

            let store = req
                .store_name
                .or(req.business_name)
                .unwrap_or_else(|| "OrderiX Store".to_string());
            let mut settings_pairs = vec![
                ("business_name", store.clone()),
                ("store_name", store),
                (
                    "business_type",
                    req.business_type.unwrap_or_else(|| "restaurant".to_string()),
                ),
                ("onboarding_completed", "true".to_string()),
            ];
            if let Some(c) = req.country {
                settings_pairs.push(("country", c));
            }
            if let Some(cur) = req.currency {
                settings_pairs.push(("currency", cur));
            }
            if let Some(tz) = req.timezone {
                settings_pairs.push(("timezone", tz));
            }
            if let Some(lang) = req.language {
                settings_pairs.push(("language", lang));
            }
            if let Some(sm) = req.service_model {
                settings_pairs.push(("service_model", sm));
            }
            if let Some(bt) = req.billing_type {
                settings_pairs.push(("billing_type", bt));
            }
            for (k, v) in settings_pairs {
                tx.execute(
                    "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, datetime('now'))
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                    rusqlite::params![k, v],
                )?;
            }

            let (token, _jti) =
                issue_session_for_user(&tx, &jwt_secret, &user_id, &email, "owner", 1, 86400)?;
            let tenant = build_local_tenant_json(&tx, &user_id, "owner");
            tx.commit()?;

            Ok(json!({
                "_status": 200,
                "ok": true,
                "access_token": token,
                "token_type": "bearer",
                "expires_in": 86400,
                "user": {
                    "id": user_id,
                    "name": name,
                    "email": email,
                    "role": "owner",
                    "category_ids": [],
                    "permission_ids": ALL_PERMISSIONS
                },
                "tenant": tenant,
                "tenants": [tenant]
            }))
        })
        .await;

    match res {
        Ok(mut v) => {
            let code = v
                .as_object_mut()
                .and_then(|m| m.remove("_status"))
                .and_then(|s| s.as_u64())
                .and_then(|s| u16::try_from(s).ok())
                .and_then(|s| StatusCode::from_u16(s).ok())
                .unwrap_or(StatusCode::OK);
            (code, Json(v)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct RecoverPasswordReq {
    email: Option<String>,
    master_pin: Option<String>,
    new_password: Option<String>,
}

async fn auth_recover_password_handler(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    body: Option<Json<RecoverPasswordReq>>,
) -> impl IntoResponse {
    if !st.auth_limiter.allow(&ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "Too many recovery attempts" })),
        )
            .into_response();
    }
    let Some(Json(req)) = body else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "email, master_pin, and new_password are required" })),
        )
            .into_response();
    };
    let email = req.email.unwrap_or_default().trim().to_ascii_lowercase();
    let master_pin = req.master_pin.unwrap_or_default().trim().to_string();
    let new_password = req.new_password.unwrap_or_default();

    if email.is_empty() || email.len() > 254 || !email.contains('@') {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "A valid email is required" })),
        )
            .into_response();
    }
    if master_pin.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Master PIN is required" })),
        )
            .into_response();
    }
    if new_password.len() < 8 || new_password.len() > 256 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Password must be 8..=256 characters" })),
        )
            .into_response();
    }

    let res = st
        .db
        .write(move |conn| {
            let user_count: i64 =
                conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
            if user_count == 0 {
                return Ok(json!({ "_status": 409, "error": "Setup has not been completed yet" }));
            }

            let owner: Option<(String, Option<String>)> = conn
                .query_row(
                    "SELECT id, pin_hash FROM users WHERE LOWER(email) = ?1 AND role = 'owner' AND is_active = 1 LIMIT 1",
                    [&email],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((owner_id, owner_pin_hash)) = owner else {
                return Ok(json!({ "_status": 404, "error": "No active owner account found with that email" }));
            };

            let configured_mp_hash: Option<String> = conn
                .query_row("SELECT pin_hash FROM master_pin_config WHERE id = 1", [], |r| r.get(0))
                .optional()?;

            let pin_ok = configured_mp_hash
                .as_deref()
                .is_some_and(|h| verify_secret(&master_pin, h))
                || owner_pin_hash
                    .as_deref()
                    .is_some_and(|h| verify_secret(&master_pin, h));
            if !pin_ok {
                return Ok(json!({ "_status": 403, "error": "Invalid Master PIN" }));
            }

            let new_hash = hash_secret(&new_password)?;
            conn.execute(
                "UPDATE users SET password_hash = ?1, tokens_valid_after = datetime('now'), updated_at = datetime('now') WHERE id = ?2",
                rusqlite::params![new_hash, owner_id],
            )?;
            conn.execute(
                "UPDATE user_sessions SET revoked_at_ms = ?1 WHERE user_id = ?2 AND revoked_at_ms IS NULL",
                rusqlite::params![chrono::Utc::now().timestamp_millis(), owner_id],
            )?;
            Ok(json!({ "_status": 200, "ok": true, "message": "Password reset successfully" }))
        })
        .await;

    match res {
        Ok(mut v) => {
            let code = v
                .as_object_mut()
                .and_then(|m| m.remove("_status"))
                .and_then(|s| s.as_u64())
                .and_then(|s| u16::try_from(s).ok())
                .and_then(|s| StatusCode::from_u16(s).ok())
                .unwrap_or(StatusCode::OK);
            (code, Json(v)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct PinReq {
    pin: Option<String>,
}

async fn auth_verify_admin_pin_handler(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    body: Option<Json<PinReq>>,
) -> impl IntoResponse {
    if !st.auth_limiter.allow(&ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "ok": false, "error": "Too many PIN attempts" })),
        )
            .into_response();
    }
    let pin = body
        .and_then(|Json(r)| r.pin)
        .unwrap_or_default()
        .trim()
        .to_string();
    if pin.is_empty() || pin.len() > 32 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "PIN is required" })),
        )
            .into_response();
    }

    let res = st.db.read(move |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, role, COALESCE(pin_hash, '') FROM users
             WHERE is_active = 1 AND role IN ('owner', 'manager') AND pin_hash IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows.flatten() {
            if verify_secret(&pin, &row.3) {
                return Ok(Some(json!({
                    "ok": true,
                    "admin": { "id": row.0, "name": row.1, "role": row.2 }
                })));
            }
        }
        if let Some(mp_hash) = conn
            .query_row(
                "SELECT pin_hash FROM master_pin_config WHERE id = 1",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            && verify_secret(&pin, &mp_hash)
        {
            return Ok(Some(json!({
                "ok": true,
                "admin": { "id": "master", "name": "Master Admin", "role": "owner" }
            })));
        }
        Ok(None)
    });

    match res {
        Ok(Some(v)) => (StatusCode::OK, Json(v)).into_response(),
        Ok(None) => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "Invalid or unauthorized Admin PIN" })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn auth_quick_pin_switch_handler(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    body: Option<Json<PinReq>>,
) -> impl IntoResponse {
    if !st.auth_limiter.allow(&ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "ok": false, "error": "Too many PIN attempts" })),
        )
            .into_response();
    }
    let pin = body
        .and_then(|Json(r)| r.pin)
        .unwrap_or_default()
        .trim()
        .to_string();
    if pin.is_empty() || pin.len() > 32 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "PIN is required" })),
        )
            .into_response();
    }

    let jwt_secret = st.jwt_secret;
    let res = st
        .db
        .write(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, name, COALESCE(email, ''), role, COALESCE(pin_hash, ''), category_ids
                 FROM users WHERE is_active = 1 AND pin_hash IS NOT NULL",
            )?;
            let candidates: Vec<(String, String, String, String, String, Option<String>)> = stmt
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            drop(stmt);

            let matched = candidates.into_iter().find(|c| verify_secret(&pin, &c.4));
            let Some((id, name, email, role, _, cat_raw)) = matched else {
                return Ok(json!({ "_status": 401, "ok": false, "error": "Invalid PIN" }));
            };

            let (token, _jti) =
                issue_session_for_user(conn, &jwt_secret, &id, &email, &role, 1, 86400)?;
            let tenant = build_local_tenant_json(conn, &id, &role);
            let perms = resolve_user_permissions(conn, &id, &role);
            let category_ids: Vec<String> = cat_raw
                .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
                .unwrap_or_default();

            Ok(json!({
                "_status": 200,
                "ok": true,
                "access_token": token,
                "token_type": "bearer",
                "expires_in": 86400,
                "user": {
                    "id": id,
                    "name": name,
                    "email": email,
                    "role": role,
                    "category_ids": category_ids,
                    "permission_ids": perms
                },
                "tenant": tenant,
                "tenants": [tenant]
            }))
        })
        .await;

    match res {
        Ok(mut v) => {
            let code = v
                .as_object_mut()
                .and_then(|m| m.remove("_status"))
                .and_then(|s| s.as_u64())
                .and_then(|s| u16::try_from(s).ok())
                .and_then(|s| StatusCode::from_u16(s).ok())
                .unwrap_or(StatusCode::OK);
            (code, Json(v)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn auth_tenants_select_handler(
    State(st): State<AppState>,
    Extension(auth_user): Extension<AuthenticatedUser>,
    body: Bytes,
) -> impl IntoResponse {
    let body_json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let tenant_id = body_json
        .get("tenant_id")
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let uid = auth_user.user_id.clone();
    let jwt_secret = st.jwt_secret;

    let res = st
        .db
        .write(move |conn| {
            let row: Option<(String, String, String, String, Option<String>)> = conn
                .query_row(
                    "SELECT id, name, COALESCE(email, ''), role, category_ids
                     FROM users WHERE id = ?1 AND is_active = 1 LIMIT 1",
                    [&uid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((id, name, email, role, cat_raw)) = row else {
                return Ok(json!({ "_status": 404, "error": "User not found" }));
            };

            let (token, _jti) =
                issue_session_for_user(conn, &jwt_secret, &id, &email, &role, tenant_id, 86400)?;
            let tenant = build_local_tenant_json(conn, &id, &role);
            let perms = resolve_user_permissions(conn, &id, &role);
            let category_ids: Vec<String> = cat_raw
                .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
                .unwrap_or_default();

            Ok(json!({
                "_status": 200,
                "access_token": token,
                "token_type": "bearer",
                "tenant": tenant,
                "user": {
                    "id": id,
                    "name": name,
                    "email": email,
                    "role": role,
                    "category_ids": category_ids,
                    "permission_ids": perms
                }
            }))
        })
        .await;

    match res {
        Ok(mut v) => {
            let code = v
                .as_object_mut()
                .and_then(|m| m.remove("_status"))
                .and_then(|s| s.as_u64())
                .and_then(|s| u16::try_from(s).ok())
                .and_then(|s| StatusCode::from_u16(s).ok())
                .unwrap_or(StatusCode::OK);
            (code, Json(v)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn authz_catalog_handler() -> impl IntoResponse {
    let perms: Vec<Value> = ALL_PERMISSIONS
        .iter()
        .map(|p| json!({ "id": p, "key": p }))
        .collect();
    Json(json!({ "ok": true, "permissions": perms }))
}

async fn authz_list_roles_handler(State(st): State<AppState>) -> impl IntoResponse {
    let res = st.db.read(|conn| {
        let defaults = ["owner", "manager", "cashier", "server", "chef"];
        let mut out = Vec::new();
        for r in defaults {
            let perms = resolve_user_permissions(conn, "", r);
            out.push(json!({ "role": r, "permissions": perms }));
        }
        Ok(json!({
            "ok": true,
            "roles": defaults,
            "roleDefinitions": out
        }))
    });
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn authz_get_role_handler(
    State(st): State<AppState>,
    AxumPath(role): AxumPath<String>,
) -> impl IntoResponse {
    if validate_resource_id(&role, "role").is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid role identifier" })),
        )
            .into_response();
    }
    let res = st.db.read(move |conn| {
        let perms = resolve_user_permissions(conn, "", &role);
        Ok(json!({ "ok": true, "role": role, "permissions": perms }))
    });
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn authz_put_role_handler(
    State(st): State<AppState>,
    Extension(actor): Extension<AuthenticatedUser>,
    AxumPath(role): AxumPath<String>,
    body: Bytes,
) -> impl IntoResponse {
    if validate_resource_id(&role, "role").is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid role identifier" })),
        )
            .into_response();
    }
    let body_json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let perms: Vec<String> = body_json
        .get("permissions")
        .or_else(|| body_json.get("permission_ids"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let res = st
        .db
        .write(move |conn| {
            let perms_json = serde_json::to_string(&perms)?;
            conn.execute(
                "INSERT INTO authorization_roles (role, permissions_json, updated_at)
                 VALUES (?1, ?2, datetime('now'))
                 ON CONFLICT(role) DO UPDATE SET permissions_json = excluded.permissions_json, updated_at = datetime('now')",
                rusqlite::params![role, perms_json],
            )?;
            conn.execute(
                "INSERT INTO authorization_audit_logs (id, actor_user_id, action, target_type, target_id, details_json)
                 VALUES (?1, ?2, 'role.update', 'role', ?3, ?4)",
                rusqlite::params![Uuid::new_v4().to_string(), actor.user_id, role, perms_json],
            )?;
            Ok(json!({ "ok": true, "role": role, "permissions": perms }))
        })
        .await;

    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn authz_list_users_handler(State(st): State<AppState>) -> impl IntoResponse {
    let res = st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, COALESCE(email, ''), role, is_active FROM users ORDER BY created_at ASC LIMIT 500",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let id: String = r.get(0)?;
                let name: String = r.get(1)?;
                let email: String = r.get(2)?;
                let role: String = r.get(3)?;
                let is_active: i64 = r.get(4)?;
                Ok(json!({
                    "id": id,
                    "name": name,
                    "email": email,
                    "role": role,
                    "is_active": is_active == 1,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "ok": true, "users": rows }))
    });
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn authz_get_user_handler(
    State(st): State<AppState>,
    AxumPath(uid): AxumPath<String>,
) -> impl IntoResponse {
    if validate_resource_id(&uid, "user_id").is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid user ID" })),
        )
            .into_response();
    }
    let res = st.db.read(move |conn| {
        let row: Option<(String, String, String, String, i64)> = conn
            .query_row(
                "SELECT id, name, COALESCE(email, ''), role, is_active FROM users WHERE id = ?1 LIMIT 1",
                [&uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((id, name, email, role, active)) = row else {
            return Ok(None);
        };
        let perms = resolve_user_permissions(conn, &id, &role);
        Ok(Some(json!({
            "ok": true,
            "user": {
                "id": id,
                "name": name,
                "email": email,
                "role": role,
                "is_active": active == 1,
                "permission_ids": perms
            }
        })))
    });
    match res {
        Ok(Some(v)) => (StatusCode::OK, Json(v)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "User not found" })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn authz_update_user_role_handler(
    State(st): State<AppState>,
    Extension(actor): Extension<AuthenticatedUser>,
    AxumPath(uid): AxumPath<String>,
    body: Bytes,
) -> impl IntoResponse {
    if validate_resource_id(&uid, "user_id").is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid user ID" })),
        )
            .into_response();
    }
    let body_json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let Some(role) = body_json
        .get("role")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "role is required" })),
        )
            .into_response();
    };
    let res = st
        .db
        .write(move |conn| {
            let changed = conn.execute(
                "UPDATE users SET role = ?1, updated_at = datetime('now') WHERE id = ?2",
                rusqlite::params![role, uid],
            )?;
            if changed == 0 {
                return Ok(json!({ "_status": 404, "error": "User not found" }));
            }
            conn.execute(
                "INSERT INTO authorization_audit_logs (id, actor_user_id, action, target_type, target_id, details_json)
                 VALUES (?1, ?2, 'user.role_update', 'user', ?3, ?4)",
                rusqlite::params![Uuid::new_v4().to_string(), actor.user_id, uid, json!({"role": role}).to_string()],
            )?;
            Ok(json!({ "_status": 200, "ok": true, "id": uid, "role": role }))
        })
        .await;

    match res {
        Ok(mut v) => {
            let code = v
                .as_object_mut()
                .and_then(|m| m.remove("_status"))
                .and_then(|s| s.as_u64())
                .and_then(|s| u16::try_from(s).ok())
                .and_then(|s| StatusCode::from_u16(s).ok())
                .unwrap_or(StatusCode::OK);
            (code, Json(v)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn authz_get_user_overrides_handler(
    State(st): State<AppState>,
    AxumPath(uid): AxumPath<String>,
) -> impl IntoResponse {
    if validate_resource_id(&uid, "user_id").is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid user ID" })),
        )
            .into_response();
    }
    let res = st.db.read(move |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, user_id, permission_id, effect, reason, updated_by, updated_at
             FROM authorization_user_overrides WHERE user_id = ?1",
        )?;
        let rows = stmt
            .query_map([&uid], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "user_id": r.get::<_, String>(1)?,
                    "permission_id": r.get::<_, String>(2)?,
                    "effect": r.get::<_, String>(3)?,
                    "reason": r.get::<_, Option<String>>(4)?,
                    "updated_by": r.get::<_, Option<String>>(5)?,
                    "updated_at": r.get::<_, Option<String>>(6)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "ok": true, "overrides": rows }))
    });
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn authz_delete_user_overrides_handler(
    State(st): State<AppState>,
    Extension(actor): Extension<AuthenticatedUser>,
    AxumPath(uid): AxumPath<String>,
) -> impl IntoResponse {
    if validate_resource_id(&uid, "user_id").is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid user ID" })),
        )
            .into_response();
    }
    let res = st.db.write(move |conn| {
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM user_permission_overrides WHERE user_id = ?1",
            [&uid],
        )?;
        let _ = actor;
        tx.commit()?;
        Ok(json!({ "deleted": true }))
    });
    match res.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn authz_put_user_overrides_handler(
    State(st): State<AppState>,
    Extension(actor): Extension<AuthenticatedUser>,
    AxumPath(uid): AxumPath<String>,
    body: Bytes,
) -> impl IntoResponse {
    if validate_resource_id(&uid, "user_id").is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid user ID" })),
        )
            .into_response();
    }
    let body_json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let overrides = body_json
        .get("overrides")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let res = st
        .db
        .write(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM authorization_user_overrides WHERE user_id = ?1",
                [&uid],
            )?;
            for ov in &overrides {
                let Some(pid) = ov.get("permission_id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let effect = ov
                    .get("effect")
                    .and_then(|v| v.as_str())
                    .unwrap_or("grant");
                if effect != "grant" && effect != "deny" {
                    continue;
                }
                let reason = ov.get("reason").and_then(|v| v.as_str());
                tx.execute(
                    "INSERT INTO authorization_user_overrides (id, user_id, permission_id, effect, reason, updated_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![
                        Uuid::new_v4().to_string(),
                        uid,
                        pid,
                        effect,
                        reason,
                        actor.user_id
                    ],
                )?;
            }
            tx.execute(
                "INSERT INTO authorization_audit_logs (id, actor_user_id, action, target_type, target_id, details_json)
                 VALUES (?1, ?2, 'user.overrides_update', 'user', ?3, ?4)",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    actor.user_id,
                    uid,
                    json!({ "count": overrides.len() }).to_string()
                ],
            )?;
            tx.commit()?;
            Ok(json!({ "ok": true, "user_id": uid, "count": overrides.len() }))
        })
        .await;

    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn authz_audit_handler(State(st): State<AppState>) -> impl IntoResponse {
    let res = st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, actor_user_id, action, target_type, target_id, details_json, created_at
             FROM authorization_audit_logs ORDER BY created_at DESC LIMIT 200",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "actor_user_id": r.get::<_, Option<String>>(1)?,
                    "action": r.get::<_, String>(2)?,
                    "target_type": r.get::<_, Option<String>>(3)?,
                    "target_id": r.get::<_, Option<String>>(4)?,
                    "details_json": r.get::<_, Option<String>>(5)?,
                    "created_at": r.get::<_, Option<String>>(6)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "ok": true, "logs": rows }))
    });
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}
