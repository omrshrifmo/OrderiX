use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::{get, post, put};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::accounting_statutory::{
    KsaWpsMissingIbanError, compute_egypt_statutory_from_config, compute_ksa_gosi_from_config,
    ensure_statutory_config_tables, export_ksa_wps_sif, normalize_iban, run_mena_statutory_payroll,
    validate_ksa_iban,
};
use crate::routes_integrations::{
    ApiError, db_read, ensure_w2b_tables, hash_secret, map_write_err,
};
use crate::server::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/staff",
            get(list_staff_handler).post(create_staff_handler),
        )
        .route(
            "/api/staff/{id}",
            get(get_staff_handler).put(update_staff_handler),
        )
        .route("/api/staff/{id}/deactivate", post(deactivate_staff_handler))
        .route("/api/staff/{id}/reactivate", post(reactivate_staff_handler))
        .route(
            "/api/hr/employees",
            get(list_hr_employees_handler).post(create_hr_employee_handler),
        )
        .route(
            "/api/hr/employees/{id}",
            get(get_hr_employee_handler).put(update_hr_employee_handler),
        )
        .route(
            "/api/hr/employees/{id}/iban",
            put(upsert_employee_iban_handler),
        )
        .route(
            "/api/hr/advances",
            get(list_hr_advances_handler).post(create_hr_advance_handler),
        )
        .route(
            "/api/hr/advances-loans",
            get(list_hr_advances_handler).post(create_hr_advance_handler),
        )
        .route("/api/hr/attendance", get(list_hr_attendance_handler))
        .route("/api/hr/attendance/clock-in", post(clock_in_handler))
        .route("/api/hr/attendance/clock-out", post(clock_out_handler))
        .route(
            "/api/hr/payroll/calculate",
            post(calculate_hr_payroll_handler),
        )
        .route(
            "/api/hr/payroll/runs",
            get(list_hr_payroll_runs_handler).post(create_hr_payroll_run_handler),
        )
        .route(
            "/api/hrm/profiles",
            get(list_hr_employees_handler).post(create_hr_employee_handler),
        )
        .route("/api/hrm/attendance", get(list_hr_attendance_handler))
        .route(
            "/api/hrm/attendance/{id}",
            put(update_hrm_attendance_handler),
        )
        .route(
            "/api/hrm/loans",
            get(list_hr_advances_handler).post(create_hr_advance_handler),
        )
        .route("/api/hrm/payroll/runs", get(list_statutory_runs_handler))
        .route("/api/hrm/payroll/run", post(hrm_payroll_run_handler))
        .route(
            "/api/hrm/payroll/statutory-run",
            post(hrm_statutory_run_handler),
        )
        .route(
            "/api/hrm/payroll/ksa-wps-export",
            post(hrm_ksa_wps_export_handler),
        )
        .route(
            "/api/hrm/payroll/config",
            get(get_statutory_config_handler).put(update_statutory_config_handler),
        )
        .method_not_allowed_fallback(method_not_allowed_json)
}

async fn method_not_allowed_json() -> (StatusCode, Json<Value>) {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        Json(json!({ "error": "Method not allowed" })),
    )
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": msg.into() })))
}

fn ok_resp(val: Value) -> (StatusCode, Json<Value>) {
    (StatusCode::OK, Json(val))
}

fn created_resp(val: Value) -> (StatusCode, Json<Value>) {
    (StatusCode::CREATED, Json(val))
}

fn is_valid_role(role: &str) -> bool {
    matches!(
        role,
        "owner" | "manager" | "cashier" | "server" | "chef" | "staff" | "driver"
    )
}

fn minor_from_json_amount(v: &Value) -> i64 {
    if let Some(m) = v.as_i64() {
        return m * 100;
    }
    if let Some(f) = v.as_f64() {
        return (f * 100.0).round() as i64;
    }
    0
}

fn read_minor_or_decimal(body: &Value, minor_key: &str, decimal_key: &str) -> i64 {
    if let Some(m) = body.get(minor_key).and_then(|v| v.as_i64()) {
        return m;
    }
    if let Some(v) = body.get(decimal_key) {
        return minor_from_json_amount(v);
    }
    0
}

fn detect_country_code(conn: &Connection, explicit: Option<&str>) -> String {
    if let Some(c) = explicit {
        let up = c.trim().to_ascii_uppercase();
        if up == "SA" || up == "EG" {
            return up;
        }
    }
    let stored: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key IN ('country', 'country_code') LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    match stored
        .as_deref()
        .map(|s| s.trim().to_ascii_uppercase())
        .as_deref()
    {
        Some("SA") | Some("KSA") => "SA".to_string(),
        _ => "EG".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Staff CRUD
// ---------------------------------------------------------------------------

fn fetch_staff_row(conn: &Connection, id: &str) -> anyhow::Result<Option<Value>> {
    conn.query_row(
        "SELECT u.id, u.name, u.email, u.role, u.is_active, u.created_at, u.updated_at,
                CASE WHEN u.pin_hash IS NOT NULL AND u.pin_hash != '' THEN 1 ELSE 0 END,
                CASE WHEN u.password_hash IS NOT NULL AND u.password_hash != '' THEN 1 ELSE 0 END
         FROM users u WHERE u.id = ?1",
        [id],
        |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "email": r.get::<_, Option<String>>(2)?,
                "role": r.get::<_, String>(3)?,
                "is_active": r.get::<_, i64>(4)? != 0,
                "created_at": r.get::<_, Option<String>>(5)?,
                "updated_at": r.get::<_, Option<String>>(6)?,
                "has_pin": r.get::<_, i64>(7)? != 0,
                "has_password": r.get::<_, i64>(8)? != 0,
            }))
        },
    )
    .optional()
    .map_err(anyhow::Error::from)
}

async fn list_staff_handler(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    let include_inactive = params
        .get("include_inactive")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    match db_read(&state.db, move |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, email, role, is_active, created_at, updated_at,
                    CASE WHEN pin_hash IS NOT NULL AND pin_hash != '' THEN 1 ELSE 0 END,
                    CASE WHEN password_hash IS NOT NULL AND password_hash != '' THEN 1 ELSE 0 END
             FROM users
             WHERE (?1 = 1 OR is_active = 1)
             ORDER BY name ASC",
        )?;
        let rows = stmt
            .query_map([if include_inactive { 1_i64 } else { 0_i64 }], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "email": r.get::<_, Option<String>>(2)?,
                    "role": r.get::<_, String>(3)?,
                    "is_active": r.get::<_, i64>(4)? != 0,
                    "created_at": r.get::<_, Option<String>>(5)?,
                    "updated_at": r.get::<_, Option<String>>(6)?,
                    "has_pin": r.get::<_, i64>(7)? != 0,
                    "has_password": r.get::<_, i64>(8)? != 0,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(staff) => ok_resp(json!({ "staff": staff, "users": staff })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn get_staff_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, move |conn| fetch_staff_row(conn, &id)).await {
        Ok(Some(row)) => ok_resp(json!({ "staff": row, "user": row })),
        Ok(None) => err_resp(StatusCode::NOT_FOUND, "Staff member not found"),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn create_staff_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Staff name is required");
    }
    let role = body
        .get("role")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "cashier".to_string());
    if !is_valid_role(&role) {
        return err_resp(StatusCode::BAD_REQUEST, "Invalid staff role");
    }
    let email = body
        .get("email")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let pin = body
        .get("pin")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let password = body
        .get("password")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    if let Some(ref p) = pin
        && (p.len() < 4 || p.len() > 12 || !p.chars().all(|c| c.is_ascii_digit()))
    {
        return err_resp(StatusCode::BAD_REQUEST, "PIN must be 4-12 digits");
    }
    if let Some(ref pw) = password
        && pw.len() < 6
    {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "Password must be at least 6 characters",
        );
    }

    let pin_hash = pin.as_deref().map(hash_secret);
    let password_hash = password.as_deref().map(hash_secret);
    let id = format!("USR-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
    let now = Utc::now().to_rfc3339();
    let id_ret = id.clone();

    match state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO users (id, name, email, password_hash, pin_hash, role, is_active, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7)",
                rusqlite::params![id, name, email, password_hash, pin_hash, role, now],
            )?;
            let emp_id = format!("EMP-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
            conn.execute(
                "INSERT INTO hr_employee_profiles (id, user_id, name, role, hourly_rate, monthly_salary, salary_base_minor, employee_advances, is_active)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, 0, 0, 1)",
                rusqlite::params![emp_id, id, name, role],
            )?;
            let row = fetch_staff_row(conn, &id)?.ok_or_else(|| {
                anyhow::anyhow!("Failed to fetch newly created staff member")
            })?;
            Ok(json!({ "id": id_ret, "staff": row, "user": row }))
        })
        .await
    {
        Ok(res) => created_resp(res),
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("UNIQUE") {
                err_resp(StatusCode::CONFLICT, "Email already exists")
            } else {
                err_resp(StatusCode::INTERNAL_SERVER_ERROR, msg)
            }
        }
    }
}

async fn update_staff_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let role_opt = body
        .get("role")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase());
    if let Some(ref r) = role_opt
        && !is_valid_role(r)
    {
        return err_resp(StatusCode::BAD_REQUEST, "Invalid staff role");
    }
    let pin_opt = body
        .get("pin")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if let Some(ref p) = pin_opt
        && (p.len() < 4 || p.len() > 12 || !p.chars().all(|c| c.is_ascii_digit()))
    {
        return err_resp(StatusCode::BAD_REQUEST, "PIN must be 4-12 digits");
    }
    let pw_opt = body
        .get("password")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if let Some(ref pw) = pw_opt
        && pw.len() < 6
    {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "Password must be at least 6 characters",
        );
    }

    let name_opt = body
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let email_opt = body
        .get("email")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .map(ToString::to_string);
    let active_opt = body.get("is_active").and_then(|v| v.as_bool());

    match state
        .db
        .write(move |conn| {
            let existing: Option<(String, i64)> = conn
                .query_row(
                    "SELECT role, is_active FROM users WHERE id = ?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((cur_role, cur_active)) = existing else {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    "Staff member not found".to_string(),
                )
                .into());
            };
            let new_role = role_opt.unwrap_or_else(|| cur_role.clone());
            let new_active = active_opt
                .map(|b| if b { 1 } else { 0 })
                .unwrap_or(cur_active);
            if cur_role == "owner" && (new_role != "owner" || new_active == 0) {
                let active_owners: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM users WHERE role = 'owner' AND is_active = 1 AND id != ?1",
                    [&id],
                    |r| r.get(0),
                )?;
                if active_owners == 0 {
                    return Err(ApiError(
                        StatusCode::CONFLICT,
                        "Cannot demote or deactivate the last active owner".to_string(),
                    )
                    .into());
                }
            }
            let now = Utc::now().to_rfc3339();
            if let Some(name) = name_opt {
                conn.execute(
                    "UPDATE users SET name = ?1, updated_at = ?2 WHERE id = ?3",
                    rusqlite::params![name, now, id],
                )?;
            }
            if let Some(email) = email_opt {
                let val = if email.is_empty() { None } else { Some(email) };
                conn.execute(
                    "UPDATE users SET email = ?1, updated_at = ?2 WHERE id = ?3",
                    rusqlite::params![val, now, id],
                )?;
            }
            conn.execute(
                "UPDATE users SET role = ?1, is_active = ?2, updated_at = ?3 WHERE id = ?4",
                rusqlite::params![new_role, new_active, now, id],
            )?;
            if let Some(p) = pin_opt {
                conn.execute(
                    "UPDATE users SET pin_hash = ?1, updated_at = ?2 WHERE id = ?3",
                    rusqlite::params![hash_secret(&p), now, id],
                )?;
            }
            if let Some(pw) = pw_opt {
                conn.execute(
                    "UPDATE users SET password_hash = ?1, updated_at = ?2 WHERE id = ?3",
                    rusqlite::params![hash_secret(&pw), now, id],
                )?;
            }
            let row = fetch_staff_row(conn, &id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, "Staff member not found".to_string())
            })?;
            Ok(json!({ "staff": row, "user": row }))
        })
        .await
    {
        Ok(res) => ok_resp(res),
        Err(e) => map_write_err(e),
    }
}

async fn deactivate_staff_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    set_staff_active_state(state, id, false).await
}

async fn reactivate_staff_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    set_staff_active_state(state, id, true).await
}

async fn set_staff_active_state(
    state: AppState,
    id: String,
    active: bool,
) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(move |conn| {
            let existing: Option<String> = conn
                .query_row("SELECT role FROM users WHERE id = ?1", [&id], |r| r.get(0))
                .optional()?;
            let Some(role) = existing else {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    "Staff member not found".to_string(),
                )
                .into());
            };
            if !active && role == "owner" {
                let other_owners: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM users WHERE role = 'owner' AND is_active = 1 AND id != ?1",
                    [&id],
                    |r| r.get(0),
                )?;
                if other_owners == 0 {
                    return Err(ApiError(
                        StatusCode::CONFLICT,
                        "Cannot deactivate the last active owner".to_string(),
                    )
                    .into());
                }
            }
            let now = Utc::now().to_rfc3339();
            conn.execute(
                "UPDATE users SET is_active = ?1, updated_at = ?2 WHERE id = ?3",
                rusqlite::params![if active { 1_i64 } else { 0_i64 }, now, id],
            )?;
            let row = fetch_staff_row(conn, &id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, "Staff member not found".to_string())
            })?;
            Ok(json!({ "staff": row, "user": row }))
        })
        .await
    {
        Ok(res) => ok_resp(res),
        Err(e) => map_write_err(e),
    }
}

// ---------------------------------------------------------------------------
// HR Employees + IBAN Management
// ---------------------------------------------------------------------------

fn fetch_employee_row(conn: &Connection, id: &str) -> anyhow::Result<Option<Value>> {
    ensure_w2b_tables(conn)?;
    conn.query_row(
        "SELECT p.id, p.user_id, p.name, p.role, p.hourly_rate, p.monthly_salary,
                COALESCE(p.salary_base_minor, 0), COALESCE(p.employee_advances, 0),
                p.is_active, p.created_at, i.iban, i.bank_code, COALESCE(i.verified, 0)
         FROM hr_employee_profiles p
         LEFT JOIN employee_ibans i ON i.employee_id = p.id
         WHERE p.id = ?1",
        [id],
        |r| {
            let hourly: f64 = r.get(4)?;
            let monthly: f64 = r.get(5)?;
            let base_minor: i64 = r.get(6)?;
            let effective_minor = if base_minor > 0 {
                base_minor
            } else {
                (monthly * 100.0).round() as i64
            };
            let adv_minor: i64 = r.get(7)?;
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "user_id": r.get::<_, Option<String>>(1)?,
                "name": r.get::<_, String>(2)?,
                "role": r.get::<_, String>(3)?,
                "hourly_rate": hourly,
                "monthly_salary": effective_minor as f64 / 100.0,
                "base_salary": effective_minor as f64 / 100.0,
                "salary_base_minor": effective_minor,
                "salary_basis": if effective_minor > 0 { "monthly" } else { "hourly" },
                "employee_advances": adv_minor,
                "is_active": r.get::<_, i64>(8)? != 0,
                "created_at": r.get::<_, Option<String>>(9)?,
                "iban": r.get::<_, Option<String>>(10)?,
                "bank_code": r.get::<_, Option<String>>(11)?,
                "iban_verified": r.get::<_, i64>(12)? != 0,
            }))
        },
    )
    .optional()
    .map_err(anyhow::Error::from)
}

async fn list_hr_employees_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_w2b_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT p.id, p.user_id, p.name, p.role, p.hourly_rate, p.monthly_salary,
                    COALESCE(p.salary_base_minor, 0), COALESCE(p.employee_advances, 0),
                    p.is_active, p.created_at, i.iban, i.bank_code, COALESCE(i.verified, 0)
             FROM hr_employee_profiles p
             LEFT JOIN employee_ibans i ON i.employee_id = p.id
             ORDER BY p.name ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let hourly: f64 = r.get(4)?;
                let monthly: f64 = r.get(5)?;
                let base_minor: i64 = r.get(6)?;
                let effective_minor = if base_minor > 0 {
                    base_minor
                } else {
                    (monthly * 100.0).round() as i64
                };
                let adv_minor: i64 = r.get(7)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "user_id": r.get::<_, Option<String>>(1)?,
                    "name": r.get::<_, String>(2)?,
                    "role": r.get::<_, String>(3)?,
                    "hourly_rate": hourly,
                    "monthly_salary": effective_minor as f64 / 100.0,
                    "base_salary": effective_minor as f64 / 100.0,
                    "salary_base_minor": effective_minor,
                    "salary_basis": if effective_minor > 0 { "monthly" } else { "hourly" },
                    "employee_advances": adv_minor,
                    "is_active": r.get::<_, i64>(8)? != 0,
                    "created_at": r.get::<_, Option<String>>(9)?,
                    "iban": r.get::<_, Option<String>>(10)?,
                    "bank_code": r.get::<_, Option<String>>(11)?,
                    "iban_verified": r.get::<_, i64>(12)? != 0,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(employees) => ok_resp(json!({ "employees": employees, "profiles": employees })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn get_hr_employee_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, move |conn| fetch_employee_row(conn, &id)).await {
        Ok(Some(emp)) => ok_resp(json!({ "employee": emp, "profile": emp })),
        Ok(None) => err_resp(StatusCode::NOT_FOUND, "Employee profile not found"),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn create_hr_employee_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Employee name is required");
    }
    let role = body
        .get("role")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("staff")
        .to_string();
    let hourly_rate = body
        .get("hourly_rate")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let base_minor = {
        let m = read_minor_or_decimal(&body, "salary_base_minor", "base_salary");
        if m > 0 {
            m
        } else {
            read_minor_or_decimal(&body, "monthly_salary_minor", "monthly_salary")
        }
    };
    let iban_opt = body
        .get("iban")
        .and_then(|v| v.as_str())
        .map(normalize_iban)
        .filter(|s| !s.is_empty());
    if let Some(ref iban) = iban_opt
        && !validate_ksa_iban(iban)
    {
        return err_resp(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid KSA IBAN format (expected 24-character SA IBAN passing MOD 97)",
        );
    }
    let user_id = body
        .get("user_id")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let bank_code = body
        .get("bank_code")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let id = body
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("EMP-{}", Uuid::new_v4().to_string()[..8].to_uppercase()));
    let id_ret = id.clone();

    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            conn.execute(
                "INSERT INTO hr_employee_profiles (id, user_id, name, role, hourly_rate, monthly_salary, salary_base_minor, employee_advances, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 1)",
                rusqlite::params![
                    id,
                    user_id,
                    name,
                    role,
                    hourly_rate,
                    base_minor as f64 / 100.0,
                    base_minor
                ],
            )?;
            if let Some(iban) = iban_opt {
                conn.execute(
                    "INSERT INTO employee_ibans (employee_id, iban, bank_code, account_holder_name, verified, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 1, datetime('now'))
                     ON CONFLICT(employee_id) DO UPDATE SET
                        iban = excluded.iban,
                        bank_code = excluded.bank_code,
                        account_holder_name = excluded.account_holder_name,
                        verified = 1,
                        updated_at = datetime('now')",
                    rusqlite::params![id, iban, bank_code, name],
                )?;
            }
            let emp = fetch_employee_row(conn, &id)?
                .ok_or_else(|| anyhow::anyhow!("Failed to read created employee"))?;
            Ok(json!({ "id": id_ret, "employee": emp, "profile": emp }))
        })
        .await
    {
        Ok(res) => created_resp(res),
        Err(e) => map_write_err(e),
    }
}

async fn update_hr_employee_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let iban_opt = body
        .get("iban")
        .and_then(|v| v.as_str())
        .map(normalize_iban)
        .filter(|s| !s.is_empty());
    if let Some(ref iban) = iban_opt
        && !validate_ksa_iban(iban)
    {
        return err_resp(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid KSA IBAN format (expected 24-character SA IBAN passing MOD 97)",
        );
    }

    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let exists: Option<(String, String, f64, i64, i64)> = conn
                .query_row(
                    "SELECT name, role, hourly_rate, COALESCE(salary_base_minor, 0), is_active
                     FROM hr_employee_profiles WHERE id = ?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((cur_name, cur_role, cur_hourly, cur_base, cur_active)) = exists else {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    "Employee profile not found".to_string(),
                )
                .into());
            };
            let name = body
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&cur_name)
                .to_string();
            let role = body
                .get("role")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&cur_role)
                .to_string();
            let hourly = body
                .get("hourly_rate")
                .and_then(|v| v.as_f64())
                .unwrap_or(cur_hourly);
            let base_minor = if body.get("salary_base_minor").is_some()
                || body.get("base_salary").is_some()
                || body.get("monthly_salary").is_some()
            {
                let m = read_minor_or_decimal(&body, "salary_base_minor", "base_salary");
                if m > 0 {
                    m
                } else {
                    read_minor_or_decimal(&body, "monthly_salary_minor", "monthly_salary")
                }
            } else {
                cur_base
            };
            let is_active = body
                .get("is_active")
                .and_then(|v| v.as_bool())
                .map(|b| if b { 1 } else { 0 })
                .unwrap_or(cur_active);
            conn.execute(
                "UPDATE hr_employee_profiles
                 SET name = ?1, role = ?2, hourly_rate = ?3, monthly_salary = ?4, salary_base_minor = ?5, is_active = ?6
                 WHERE id = ?7",
                rusqlite::params![
                    name,
                    role,
                    hourly,
                    base_minor as f64 / 100.0,
                    base_minor,
                    is_active,
                    id
                ],
            )?;
            if let Some(iban) = iban_opt {
                let bank_code = body.get("bank_code").and_then(|v| v.as_str()).unwrap_or("");
                conn.execute(
                    "INSERT INTO employee_ibans (employee_id, iban, bank_code, account_holder_name, verified, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 1, datetime('now'))
                     ON CONFLICT(employee_id) DO UPDATE SET
                        iban = excluded.iban,
                        bank_code = excluded.bank_code,
                        account_holder_name = excluded.account_holder_name,
                        verified = 1,
                        updated_at = datetime('now')",
                    rusqlite::params![id, iban, bank_code, name],
                )?;
            }
            let emp = fetch_employee_row(conn, &id)?
                .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Employee not found".to_string()))?;
            Ok(json!({ "employee": emp, "profile": emp }))
        })
        .await
    {
        Ok(res) => ok_resp(res),
        Err(e) => map_write_err(e),
    }
}

async fn upsert_employee_iban_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let raw_iban = body.get("iban").and_then(|v| v.as_str()).unwrap_or("");
    let iban = normalize_iban(raw_iban);
    if !validate_ksa_iban(&iban) {
        return err_resp(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid IBAN: expected 24-character KSA IBAN (SA + 22 chars) passing ISO 7064 MOD 97",
        );
    }
    let bank_code = body
        .get("bank_code")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let holder = body
        .get("account_holder_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .map(ToString::to_string);

    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let emp_name: Option<String> = conn
                .query_row(
                    "SELECT name FROM hr_employee_profiles WHERE id = ?1",
                    [&id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(emp_name) = emp_name else {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    "Employee profile not found".to_string(),
                )
                .into());
            };
            let holder_name = holder.unwrap_or(emp_name);
            conn.execute(
                "INSERT INTO employee_ibans (employee_id, iban, bank_code, account_holder_name, verified, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 1, datetime('now'))
                 ON CONFLICT(employee_id) DO UPDATE SET
                    iban = excluded.iban,
                    bank_code = excluded.bank_code,
                    account_holder_name = excluded.account_holder_name,
                    verified = 1,
                    updated_at = datetime('now')",
                rusqlite::params![id, iban, bank_code, holder_name],
            )?;
            let emp = fetch_employee_row(conn, &id)?
                .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Employee not found".to_string()))?;
            Ok(json!({ "employee": emp }))
        })
        .await
    {
        Ok(res) => ok_resp(res),
        Err(e) => map_write_err(e),
    }
}

// ---------------------------------------------------------------------------
// Advances / Loans
// ---------------------------------------------------------------------------

async fn list_hr_advances_handler(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    let emp_filter = params.get("employee_id").cloned();
    match db_read(&state.db, move |conn| {
        let mut stmt = conn.prepare(
            "SELECT l.id, l.employee_id, COALESCE(p.name, l.employee_id), l.amount,
                    l.remaining_balance, l.monthly_installment, l.status, l.created_at
             FROM hr_employee_loans l
             LEFT JOIN hr_employee_profiles p ON p.id = l.employee_id
             WHERE (?1 IS NULL OR l.employee_id = ?1)
             ORDER BY l.created_at DESC",
        )?;
        let rows = stmt
            .query_map([emp_filter], |r| {
                let amount: f64 = r.get(3)?;
                let remaining: f64 = r.get(4)?;
                let inst: f64 = r.get(5)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "employee_id": r.get::<_, String>(1)?,
                    "employee_name": r.get::<_, String>(2)?,
                    "amount": amount,
                    "amount_minor": (amount * 100.0).round() as i64,
                    "remaining_balance": remaining,
                    "remaining_balance_minor": (remaining * 100.0).round() as i64,
                    "monthly_installment": inst,
                    "status": r.get::<_, String>(6)?,
                    "created_at": r.get::<_, Option<String>>(7)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(loans) => ok_resp(json!({ "advances": loans, "loans": loans })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn create_hr_advance_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let employee_id = body
        .get("employee_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if employee_id.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "employee_id is required");
    }
    let amount_minor = read_minor_or_decimal(&body, "amount_minor", "amount");
    if amount_minor <= 0 {
        return err_resp(StatusCode::BAD_REQUEST, "Advance amount must be > 0");
    }
    let inst_minor = {
        let m = read_minor_or_decimal(&body, "monthly_installment_minor", "monthly_installment");
        if m > 0 { m } else { amount_minor }
    };
    let id = format!("ADV-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
    let id_ret = id.clone();

    match state
        .db
        .write(move |conn| {
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM hr_employee_profiles WHERE id = ?1",
                    [&employee_id],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(ApiError(StatusCode::NOT_FOUND, "Employee not found".to_string()).into());
            }
            let amount = amount_minor as f64 / 100.0;
            let inst = inst_minor as f64 / 100.0;
            conn.execute(
                "INSERT INTO hr_employee_loans (id, employee_id, amount, remaining_balance, monthly_installment, status)
                 VALUES (?1, ?2, ?3, ?3, ?4, 'active')",
                rusqlite::params![id, employee_id, amount, inst],
            )?;
            conn.execute(
                "UPDATE hr_employee_profiles
                 SET employee_advances = COALESCE(employee_advances, 0) + ?1
                 WHERE id = ?2",
                rusqlite::params![amount_minor, employee_id],
            )?;
            let loan = json!({
                "id": id_ret,
                "employee_id": employee_id,
                "amount": amount,
                "amount_minor": amount_minor,
                "remaining_balance": amount,
                "monthly_installment": inst,
                "status": "active",
            });
            Ok(json!({ "advance": loan, "loan": loan }))
        })
        .await
    {
        Ok(res) => created_resp(res),
        Err(e) => map_write_err(e),
    }
}

// ---------------------------------------------------------------------------
// Attendance
// ---------------------------------------------------------------------------

async fn list_hr_attendance_handler(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    let emp_filter = params.get("employee_id").cloned();
    match db_read(&state.db, move |conn| {
        ensure_w2b_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, employee_id, employee_name, shift_id, clock_in, clock_out, minutes_worked, notes
             FROM hr_attendance_punches
             WHERE (?1 IS NULL OR employee_id = ?1)
             ORDER BY clock_in DESC LIMIT 200",
        )?;
        let rows = stmt
            .query_map([emp_filter], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "employee_id": r.get::<_, String>(1)?,
                    "employee_name": r.get::<_, String>(2)?,
                    "shift_id": r.get::<_, Option<String>>(3)?,
                    "clock_in": r.get::<_, String>(4)?,
                    "clock_out": r.get::<_, Option<String>>(5)?,
                    "minutes_worked": r.get::<_, i64>(6)?,
                    "hours_worked": r.get::<_, i64>(6)? as f64 / 60.0,
                    "notes": r.get::<_, Option<String>>(7)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(records) => ok_resp(json!({ "attendance": records, "records": records })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn clock_in_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let employee_id = body
        .get("employee_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if employee_id.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "employee_id is required");
    }
    let notes = body
        .get("notes")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let shift_id = body
        .get("shift_id")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let now = Utc::now().to_rfc3339();
    let punch_id = format!("ATT-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
    let punch_id_ret = punch_id.clone();

    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let emp_name: Option<String> = conn
                .query_row(
                    "SELECT name FROM hr_employee_profiles WHERE id = ?1",
                    [&employee_id],
                    |r| r.get(0),
                )
                .optional()?;
            let emp_name = match emp_name {
                Some(n) => n,
                None => conn
                    .query_row("SELECT name FROM users WHERE id = ?1", [&employee_id], |r| {
                        r.get(0)
                    })
                    .optional()?
                    .unwrap_or_else(|| employee_id.clone()),
            };
            let open_exists: Option<String> = conn
                .query_row(
                    "SELECT id FROM hr_attendance_punches WHERE employee_id = ?1 AND clock_out IS NULL LIMIT 1",
                    [&employee_id],
                    |r| r.get(0),
                )
                .optional()?;
            if open_exists.is_some() {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "Employee is already clocked in".to_string(),
                )
                .into());
            }
            conn.execute(
                "INSERT INTO hr_attendance_punches (id, employee_id, employee_name, shift_id, clock_in, minutes_worked, notes)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
                rusqlite::params![punch_id, employee_id, emp_name, shift_id, now, notes],
            )?;
            Ok(json!({
                "record": {
                    "id": punch_id_ret,
                    "employee_id": employee_id,
                    "employee_name": emp_name,
                    "clock_in": now,
                }
            }))
        })
        .await
    {
        Ok(res) => created_resp(res),
        Err(e) => map_write_err(e),
    }
}

async fn clock_out_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let employee_id = body
        .get("employee_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if employee_id.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "employee_id is required");
    }
    let now_dt = Utc::now();
    let now = now_dt.to_rfc3339();

    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let open: Option<(String, String)> = conn
                .query_row(
                    "SELECT id, clock_in FROM hr_attendance_punches
                     WHERE employee_id = ?1 AND clock_out IS NULL
                     ORDER BY clock_in DESC LIMIT 1",
                    [&employee_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((punch_id, clock_in_str)) = open else {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    "No active clock-in found for employee".to_string(),
                )
                .into());
            };
            let mins = chrono::DateTime::parse_from_rfc3339(&clock_in_str)
                .map(|start| (now_dt - start.with_timezone(&Utc)).num_minutes().max(0))
                .unwrap_or(0);
            conn.execute(
                "UPDATE hr_attendance_punches SET clock_out = ?1, minutes_worked = ?2 WHERE id = ?3",
                rusqlite::params![now, mins, punch_id],
            )?;
            let business_date = now_dt.format("%Y-%m-%d").to_string();
            let sum_id = format!("SUM-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
            conn.execute(
                "INSERT INTO hr_attendance_summaries (id, employee_id, business_date, clock_in, clock_out, hours_worked)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    sum_id,
                    employee_id,
                    business_date,
                    clock_in_str,
                    now,
                    mins as f64 / 60.0
                ],
            )?;
            Ok(json!({
                "record": {
                    "id": punch_id,
                    "employee_id": employee_id,
                    "clock_in": clock_in_str,
                    "clock_out": now,
                    "minutes_worked": mins,
                    "hours_worked": mins as f64 / 60.0,
                }
            }))
        })
        .await
    {
        Ok(res) => ok_resp(res),
        Err(e) => map_write_err(e),
    }
}

async fn update_hrm_attendance_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let minutes_worked = body.get("minutes_worked").and_then(|v| v.as_i64());
    let notes = body
        .get("notes")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let updated = conn.execute(
                "UPDATE hr_attendance_punches
                 SET minutes_worked = COALESCE(?1, minutes_worked),
                     notes = COALESCE(?2, notes)
                 WHERE id = ?3",
                rusqlite::params![minutes_worked, notes, id],
            )?;
            if updated == 0 {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    "Attendance record not found".to_string(),
                )
                .into());
            }
            Ok(json!({ "updated": true }))
        })
        .await
    {
        Ok(res) => ok_resp(res),
        Err(e) => map_write_err(e),
    }
}

// ---------------------------------------------------------------------------
// Payroll & Statutory O5
// ---------------------------------------------------------------------------

async fn calculate_hr_payroll_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let country_opt = body
        .get("country_code")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let month_opt = body
        .get("month")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    match db_read(&state.db, move |conn| {
        ensure_w2b_tables(conn)?;
        let country = detect_country_code(conn, country_opt.as_deref());
        let mut stmt = conn.prepare(
            "SELECT id, name, role, hourly_rate, monthly_salary,
                    COALESCE(salary_base_minor, 0), COALESCE(employee_advances, 0)
             FROM hr_employee_profiles WHERE is_active = 1 ORDER BY name ASC",
        )?;
        let emps = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, f64>(3)?,
                    r.get::<_, f64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut rows = Vec::with_capacity(emps.len());
        let mut total_gross_minor = 0_i64;
        let mut total_net_minor = 0_i64;

        for (id, name, role, hourly_rate, monthly_salary, base_minor, adv_minor) in emps {
            let gross_minor = if base_minor > 0 {
                base_minor
            } else if monthly_salary > 0.0 {
                (monthly_salary * 100.0).round() as i64
            } else {
                let mins: i64 = conn.query_row(
                    "SELECT COALESCE(SUM(minutes_worked), 0) FROM hr_attendance_punches WHERE employee_id = ?1",
                    [&id],
                    |r| r.get(0),
                )?;
                ((mins as f64 / 60.0) * hourly_rate * 100.0).round() as i64
            };
            let (emp_ins, er_ins, tax) = if country == "SA" {
                let (e, r) = compute_ksa_gosi_from_config(conn, gross_minor)?;
                (e, r, 0)
            } else {
                let eg = compute_egypt_statutory_from_config(conn, gross_minor)?;
                (
                    eg.nosi_employee_minor,
                    eg.nosi_employer_minor,
                    eg.income_tax_monthly_minor,
                )
            };
            let deductible = (gross_minor - emp_ins - tax).max(0);
            let adv_ded = adv_minor.max(0).min(deductible);
            let net_minor = (gross_minor - emp_ins - tax - adv_ded).max(0);
            total_gross_minor += gross_minor;
            total_net_minor += net_minor;
            rows.push(json!({
                "employee_id": id,
                "name": name,
                "role": role,
                "gross_minor": gross_minor,
                "gross_pay": gross_minor as f64 / 100.0,
                "employee_social_ins_minor": emp_ins,
                "employer_social_ins_minor": er_ins,
                "income_tax_minor": tax,
                "loan_deduction_minor": adv_ded,
                "loan_deduction": adv_ded as f64 / 100.0,
                "net_payable_minor": net_minor,
                "net_payable": net_minor as f64 / 100.0,
            }));
        }
        Ok(json!({
            "country_code": country,
            "month": month_opt.unwrap_or_else(|| Utc::now().format("%Y-%m").to_string()),
            "employees": rows,
            "total_gross_minor": total_gross_minor,
            "total_net_minor": total_net_minor,
        }))
    })
    .await
    {
        Ok(res) => ok_resp(res),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn list_hr_payroll_runs_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT r.id, r.employee_id, COALESCE(p.name, r.employee_id), r.period_label,
                    r.gross_pay, r.loan_deduction, r.net_payable, r.paid_at
             FROM hr_payroll_runs r
             LEFT JOIN hr_employee_profiles p ON p.id = r.employee_id
             ORDER BY r.paid_at DESC LIMIT 200",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "employee_id": r.get::<_, String>(1)?,
                    "employee_name": r.get::<_, String>(2)?,
                    "period_label": r.get::<_, String>(3)?,
                    "gross_pay": r.get::<_, f64>(4)?,
                    "loan_deduction": r.get::<_, f64>(5)?,
                    "net_payable": r.get::<_, f64>(6)?,
                    "paid_at": r.get::<_, Option<String>>(7)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(runs) => ok_resp(json!({ "runs": runs })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn create_hr_payroll_run_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    hrm_statutory_run_handler(State(state), Json(body)).await
}

async fn list_statutory_runs_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_statutory_config_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT run_id, period_label, country_code, employee_count, total_gross_minor,
                    total_social_ins_minor, total_employer_social_ins_minor, total_income_tax_minor,
                    total_advances_minor, net_pay_minor, journal_entry_id, created_at
             FROM statutory_payroll_runs
             ORDER BY created_at DESC LIMIT 100",
        )?;
        let runs = stmt
            .query_map([], |r| {
                Ok(json!({
                    "run_id": r.get::<_, String>(0)?,
                    "period_label": r.get::<_, String>(1)?,
                    "country_code": r.get::<_, String>(2)?,
                    "employee_count": r.get::<_, i64>(3)?,
                    "total_gross_minor": r.get::<_, i64>(4)?,
                    "total_social_ins_minor": r.get::<_, i64>(5)?,
                    "total_employer_social_ins_minor": r.get::<_, i64>(6)?,
                    "total_income_tax_minor": r.get::<_, i64>(7)?,
                    "total_advances_minor": r.get::<_, i64>(8)?,
                    "net_pay_minor": r.get::<_, i64>(9)?,
                    "journal_entry_id": r.get::<_, Option<String>>(10)?,
                    "created_at": r.get::<_, String>(11)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(runs)
    })
    .await
    {
        Ok(runs) => ok_resp(json!({ "runs": runs })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn hrm_payroll_run_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    hrm_statutory_run_handler(State(state), Json(body)).await
}

async fn hrm_statutory_run_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let period_label = body
        .get("period_label")
        .or_else(|| body.get("month"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| Utc::now().format("%Y-%m").to_string());
    let country_opt = body
        .get("country_code")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let country = detect_country_code(conn, country_opt.as_deref());
            run_mena_statutory_payroll(conn, &period_label, &country)
        })
        .await
    {
        Ok(res) => created_resp(res),
        Err(e) => map_write_err(e),
    }
}

async fn hrm_ksa_wps_export_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let period_label = body
        .get("period_label")
        .or_else(|| body.get("month"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| Utc::now().format("%Y-%m").to_string());
    let employer_mol_id = body
        .get("employer_mol_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("1234567890")
        .to_string();

    let post_gl = body
        .get("post_gl")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    match db_read(&state.db, move |conn| {
        export_ksa_wps_sif(conn, &period_label, &employer_mol_id, post_gl)
    })
    .await
    {
        Ok(res) => ok_resp(res),
        Err(e) => {
            if let Some(missing) = e.downcast_ref::<KsaWpsMissingIbanError>() {
                return (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({
                        "error": missing.to_string(),
                        "code": "MISSING_EMPLOYEE_IBANS",
                        "missing_ibans": missing.missing_ibans,
                    })),
                );
            }
            err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        }
    }
}

async fn get_statutory_config_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_statutory_config_tables(conn)?;
        let mut cfg_stmt = conn.prepare(
            "SELECT country_code, social_ins_employee_bps, social_ins_employer_bps,
                    insurable_wage_floor_minor, insurable_wage_cap_minor,
                    annual_personal_exemption_minor, currency_code
             FROM statutory_payroll_configs ORDER BY country_code ASC",
        )?;
        let configs = cfg_stmt
            .query_map([], |r| {
                Ok(json!({
                    "country_code": r.get::<_, String>(0)?,
                    "social_ins_employee_bps": r.get::<_, i64>(1)?,
                    "social_ins_employer_bps": r.get::<_, i64>(2)?,
                    "insurable_wage_floor_minor": r.get::<_, i64>(3)?,
                    "insurable_wage_cap_minor": r.get::<_, i64>(4)?,
                    "annual_personal_exemption_minor": r.get::<_, i64>(5)?,
                    "currency_code": r.get::<_, String>(6)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut br_stmt = conn.prepare(
            "SELECT country_code, bracket_order, min_annual_minor, max_annual_minor, rate_bps
             FROM statutory_tax_brackets ORDER BY country_code ASC, bracket_order ASC",
        )?;
        let brackets = br_stmt
            .query_map([], |r| {
                Ok(json!({
                    "country_code": r.get::<_, String>(0)?,
                    "bracket_order": r.get::<_, i64>(1)?,
                    "min_annual_minor": r.get::<_, i64>(2)?,
                    "max_annual_minor": r.get::<_, Option<i64>>(3)?,
                    "rate_bps": r.get::<_, i64>(4)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({ "configs": configs, "tax_brackets": brackets }))
    })
    .await
    {
        Ok(res) => ok_resp(res),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn update_statutory_config_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let country_code = body
        .get("country_code")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| s == "EG" || s == "SA");
    let Some(country_code) = country_code else {
        return err_resp(StatusCode::BAD_REQUEST, "country_code must be EG or SA");
    };

    match state
        .db
        .write(move |conn| {
            ensure_statutory_config_tables(conn)?;
            let emp_bps = body.get("social_ins_employee_bps").and_then(|v| v.as_i64());
            let er_bps = body.get("social_ins_employer_bps").and_then(|v| v.as_i64());
            let floor = body.get("insurable_wage_floor_minor").and_then(|v| v.as_i64());
            let cap = body.get("insurable_wage_cap_minor").and_then(|v| v.as_i64());
            let exemption = body
                .get("annual_personal_exemption_minor")
                .and_then(|v| v.as_i64());
            conn.execute(
                "UPDATE statutory_payroll_configs
                 SET social_ins_employee_bps = COALESCE(?1, social_ins_employee_bps),
                     social_ins_employer_bps = COALESCE(?2, social_ins_employer_bps),
                     insurable_wage_floor_minor = COALESCE(?3, insurable_wage_floor_minor),
                     insurable_wage_cap_minor = COALESCE(?4, insurable_wage_cap_minor),
                     annual_personal_exemption_minor = COALESCE(?5, annual_personal_exemption_minor),
                     updated_at = datetime('now')
                 WHERE country_code = ?6",
                rusqlite::params![emp_bps, er_bps, floor, cap, exemption, country_code],
            )?;
            if let Some(brackets) = body.get("tax_brackets").and_then(|v| v.as_array()) {
                conn.execute(
                    "DELETE FROM statutory_tax_brackets WHERE country_code = ?1",
                    [&country_code],
                )?;
                for (idx, b) in brackets.iter().enumerate() {
                    let order = b
                        .get("bracket_order")
                        .and_then(|v| v.as_i64())
                        .unwrap_or((idx + 1) as i64);
                    let min_a = b
                        .get("min_annual_minor")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let max_a = b.get("max_annual_minor").and_then(|v| v.as_i64());
                    let rate = b.get("rate_bps").and_then(|v| v.as_i64()).unwrap_or(0);
                    conn.execute(
                        "INSERT INTO statutory_tax_brackets (country_code, bracket_order, min_annual_minor, max_annual_minor, rate_bps)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        rusqlite::params![country_code, order, min_a, max_a, rate],
                    )?;
                }
            }
            Ok(json!({ "updated": true, "country_code": country_code }))
        })
        .await
    {
        Ok(res) => ok_resp(res),
        Err(e) => map_write_err(e),
    }
}
