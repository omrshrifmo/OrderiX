#![allow(clippy::type_complexity)]

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Json, Response};
use axum::routing::{get, patch, post};
use base64::Engine as _;
use rusqlite::OptionalExtension;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;
use uuid::Uuid;

use crate::routes_catalog::{
    ApiError, json_bool, run_read_api, run_write_api, validate_id_str, validate_non_empty_str,
};
use crate::security::validate_image_magic;
use crate::server::AppState;

const MAX_LOGO_BYTES: usize = 2 * 1024 * 1024;
const MAX_LOGO_DIM: u32 = 4096;
const MAX_NAME_LEN: usize = 200;

pub fn build_printers_assets_router() -> Router<AppState> {
    Router::new()
        // Printers CRUD (non-print-I/O routes; print-bill & print-kot stay for W4)
        .route("/api/printers", get(list_printers).post(create_printer))
        .route("/api/printers/detect", get(detect_printers))
        .route(
            "/api/printers/diagnostic-branded",
            post(diagnostic_branded_printer),
        )
        .route(
            "/api/printers/{id}",
            get(get_printer).put(update_printer).delete(delete_printer),
        )
        .route("/api/printers/{id}/set-default", post(set_default_printer))
        .route(
            "/api/printers/{id}/transport",
            patch(patch_printer_transport).post(patch_printer_transport),
        )
        .route("/api/printers/{id}/test", post(test_printer_connection))
        // Receipt logo & preview
        .route(
            "/api/settings/receipt-logo",
            get(get_receipt_logo)
                .post(upload_receipt_logo)
                .delete(delete_receipt_logo),
        )
        .route(
            "/api/settings/receipt-logo/image",
            get(get_receipt_logo_image),
        )
        .route("/api/settings/receipt-preview", get(get_receipt_preview))
}

fn opt_str(val: Option<&Value>, max_len: usize, field: &str) -> Result<Option<String>, ApiError> {
    match val.and_then(|v| v.as_str()) {
        None => Ok(None),
        Some(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.len() > max_len {
                Err(ApiError::unprocessable(format!(
                    "{field} exceeds maximum length of {max_len} characters"
                )))
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
    }
}

fn paper_width_to_mm(paper_width: &str, paper_width_mm: Option<i64>) -> i64 {
    if let Some(mm) = paper_width_mm
        && (mm == 58 || mm == 80)
    {
        return mm;
    }
    if paper_width.contains("32") || paper_width.contains("58") {
        58
    } else {
        80
    }
}

fn paper_mm_to_cols(mm: i64, explicit_cols: Option<&str>) -> String {
    if let Some(c) = explicit_cols
        && !c.trim().is_empty()
    {
        return c.trim().to_string();
    }
    if mm <= 58 {
        "cols-32".to_string()
    } else {
        "cols-42".to_string()
    }
}

fn format_printer_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let id: String = r.get(0)?;
    let name: String = r.get(1)?;
    let role: String = r.get(2)?;
    let transport: String = r.get(3)?;
    let address: String = r.get(4)?;
    let paper_width_mm: i64 = r.get(5)?;
    let raster_mode: i64 = r.get(6)?;
    let kot_text_size: Option<i64> = r.get(7)?;
    let bill_text_size: Option<i64> = r.get(8)?;
    let is_active: i64 = r.get(9)?;
    let connection_type: Option<String> = r.get(10)?;
    let ip_address: Option<String> = r.get(11)?;
    let port: Option<i64> = r.get(12)?;
    let is_default: Option<i64> = r.get(13)?;
    let cash_drawer: Option<i64> = r.get(14)?;
    let paper_width: Option<String> = r.get(15)?;
    let branded_transport: Option<String> = r.get(16)?;
    let created_at: Option<String> = r.get(17)?;
    let updated_at: Option<String> = r.get(18)?;

    let eff_conn = connection_type.unwrap_or_else(|| {
        if transport == "tcp" {
            "network".to_string()
        } else {
            transport.clone()
        }
    });
    let eff_paper = paper_width.unwrap_or_else(|| paper_mm_to_cols(paper_width_mm, None));

    Ok(json!({
        "id": id,
        "name": name,
        "role": role,
        "transport": transport,
        "connection_type": eff_conn,
        "address": address,
        "ip_address": ip_address,
        "port": port.unwrap_or(9100),
        "paper_width_mm": paper_width_mm,
        "paper_width": eff_paper,
        "raster_mode": raster_mode != 0,
        "kot_text_size": kot_text_size.unwrap_or(1),
        "bill_text_size": bill_text_size.unwrap_or(1),
        "is_active": is_active != 0,
        "is_default": is_default.unwrap_or(0) != 0,
        "cash_drawer_pulse_enabled": cash_drawer.unwrap_or(0) != 0,
        "branded_raster_transport": branded_transport.unwrap_or_else(|| "gs_v_0".to_string()),
        "created_at": created_at,
        "updated_at": updated_at
    }))
}

const PRINTER_SELECT_COLS: &str = "id, name, role, transport, address, paper_width_mm, raster_mode,
    kot_text_size, bill_text_size, is_active, connection_type, ip_address, port, is_default,
    cash_drawer_pulse_enabled, paper_width, branded_raster_transport, created_at, updated_at";

async fn list_printers(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let printers = run_read_api(&st.db, |conn| {
        let sql = format!(
            "SELECT {PRINTER_SELECT_COLS} FROM printers WHERE is_active = 1 ORDER BY COALESCE(is_default, 0) DESC, name ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let out = stmt
            .query_map([], format_printer_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    Ok(Json(json!({ "printers": printers })))
}

async fn get_printer(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "printer id")?;
    let printer = run_read_api(&st.db, move |conn| {
        let sql =
            format!("SELECT {PRINTER_SELECT_COLS} FROM printers WHERE id = ?1 AND is_active = 1");
        conn.query_row(&sql, [&pid], format_printer_row)
            .optional()?
            .ok_or_else(|| ApiError::not_found("Printer not found"))
    })
    .await?;
    Ok(Json(printer))
}

async fn create_printer(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let name = validate_non_empty_str(
        body.get("name").and_then(|v| v.as_str()),
        "name",
        MAX_NAME_LEN,
    )?;
    let role = body
        .get("role")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "receipt".to_string());
    if !matches!(
        role.as_str(),
        "receipt" | "kitchen" | "bar" | "label" | "cashier"
    ) {
        return Err(ApiError::unprocessable("Invalid printer role"));
    }

    let conn_type = body
        .get("connection_type")
        .or_else(|| body.get("transport"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "network".to_string());
    if !matches!(
        conn_type.as_str(),
        "network" | "tcp" | "usb" | "serial" | "bluetooth" | "system"
    ) {
        return Err(ApiError::unprocessable(
            "Invalid connection_type / transport",
        ));
    }
    let transport = if conn_type == "network" {
        "tcp".to_string()
    } else {
        conn_type.clone()
    };

    let ip_address = opt_str(body.get("ip_address"), 128, "ip_address")?;
    let port = body.get("port").and_then(|v| v.as_i64()).unwrap_or(9100);
    if !(1..=65535).contains(&port) {
        return Err(ApiError::unprocessable("port must be between 1 and 65535"));
    }

    let raw_address = opt_str(body.get("address"), 256, "address")?;
    let address = match (&raw_address, &ip_address, transport.as_str()) {
        (Some(addr), _, _) => addr.clone(),
        (None, Some(ip), "tcp") => format!("{ip}:{port}"),
        (None, Some(ip), _) => ip.clone(),
        (None, None, "tcp") => {
            return Err(ApiError::bad_request(
                "ip_address or address is required for network/tcp printer",
            ));
        }
        (None, None, _) => format!("{transport}://default"),
    };

    let explicit_mm = body.get("paper_width_mm").and_then(|v| v.as_i64());
    if let Some(mm) = explicit_mm
        && mm != 58
        && mm != 80
    {
        return Err(ApiError::unprocessable("paper_width_mm must be 58 or 80"));
    }
    let explicit_pw = opt_str(body.get("paper_width"), 32, "paper_width")?;
    let paper_mm = paper_width_to_mm(explicit_pw.as_deref().unwrap_or("cols-42"), explicit_mm);
    let paper_cols = paper_mm_to_cols(paper_mm, explicit_pw.as_deref());

    let raster_mode = if json_bool(body.get("raster_mode"), true) {
        1i64
    } else {
        0i64
    };
    let kot_size = body
        .get("kot_text_size")
        .and_then(|v| v.as_i64())
        .unwrap_or(1)
        .clamp(1, 4);
    let bill_size = body
        .get("bill_text_size")
        .and_then(|v| v.as_i64())
        .unwrap_or(1)
        .clamp(1, 4);
    let is_default = if json_bool(body.get("is_default"), false) {
        1i64
    } else {
        0i64
    };
    let cash_drawer = if json_bool(body.get("cash_drawer_pulse_enabled"), false) {
        1i64
    } else {
        0i64
    };
    let branded_transport = body
        .get("branded_raster_transport")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "gs_v_0".to_string());
    if !matches!(branded_transport.as_str(), "gs_v_0" | "esc_star" | "text") {
        return Err(ApiError::unprocessable(
            "branded_raster_transport must be gs_v_0, esc_star, or text",
        ));
    }

    let created = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        if is_default == 1 {
            tx.execute("UPDATE printers SET is_default = 0", [])?;
        }
        let pid = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO printers (
                id, name, role, transport, address, paper_width_mm, raster_mode,
                kot_text_size, bill_text_size, is_active,
                connection_type, ip_address, port, is_default,
                cash_drawer_pulse_enabled, paper_width, branded_raster_transport,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?11, ?12, ?13, ?14, ?15, ?16, datetime('now'), datetime('now'))",
            rusqlite::params![
                pid,
                name,
                role,
                transport,
                address,
                paper_mm,
                raster_mode,
                kot_size,
                bill_size,
                conn_type,
                ip_address,
                port,
                is_default,
                cash_drawer,
                paper_cols,
                branded_transport,
            ],
        )?;
        let sql = format!("SELECT {PRINTER_SELECT_COLS} FROM printers WHERE id = ?1");
        let row = tx.query_row(&sql, [&pid], format_printer_row)?;
        tx.commit()?;
        Ok(row)
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_printer(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "printer id")?;
    let name_opt = if body.get("name").is_some() {
        Some(validate_non_empty_str(
            body.get("name").and_then(|v| v.as_str()),
            "name",
            MAX_NAME_LEN,
        )?)
    } else {
        None
    };
    let role_opt = opt_str(body.get("role"), 32, "role")?.map(|s| s.to_lowercase());
    if let Some(ref r) = role_opt
        && !matches!(
            r.as_str(),
            "receipt" | "kitchen" | "bar" | "label" | "cashier"
        )
    {
        return Err(ApiError::unprocessable("Invalid printer role"));
    }
    let conn_opt = opt_str(
        body.get("connection_type")
            .or_else(|| body.get("transport")),
        32,
        "connection_type",
    )?
    .map(|s| s.to_lowercase());
    if let Some(ref ct) = conn_opt
        && !matches!(
            ct.as_str(),
            "network" | "tcp" | "usb" | "serial" | "bluetooth" | "system"
        )
    {
        return Err(ApiError::unprocessable("Invalid connection_type"));
    }
    let ip_opt = if body.get("ip_address").is_some() {
        Some(opt_str(body.get("ip_address"), 128, "ip_address")?)
    } else {
        None
    };
    let port_opt = body.get("port").and_then(|v| v.as_i64());
    if let Some(p) = port_opt
        && !(1..=65535).contains(&p)
    {
        return Err(ApiError::unprocessable("port must be between 1 and 65535"));
    }
    let addr_opt = opt_str(body.get("address"), 256, "address")?;
    let mm_opt = body.get("paper_width_mm").and_then(|v| v.as_i64());
    if let Some(mm) = mm_opt
        && mm != 58
        && mm != 80
    {
        return Err(ApiError::unprocessable("paper_width_mm must be 58 or 80"));
    }
    let pw_opt = opt_str(body.get("paper_width"), 32, "paper_width")?;
    let raster_opt = body
        .get("raster_mode")
        .map(|v| if json_bool(Some(v), true) { 1i64 } else { 0i64 });
    let default_opt = body.get("is_default").map(|v| {
        if json_bool(Some(v), false) {
            1i64
        } else {
            0i64
        }
    });
    let drawer_opt = body.get("cash_drawer_pulse_enabled").map(|v| {
        if json_bool(Some(v), false) {
            1i64
        } else {
            0i64
        }
    });
    let branded_opt = opt_str(
        body.get("branded_raster_transport"),
        32,
        "branded_raster_transport",
    )?
    .map(|s| s.to_lowercase());
    if let Some(ref bt) = branded_opt
        && !matches!(bt.as_str(), "gs_v_0" | "esc_star" | "text")
    {
        return Err(ApiError::unprocessable(
            "branded_raster_transport must be gs_v_0, esc_star, or text",
        ));
    }

    let updated = run_write_api(&st.db, move |conn| {
        let cur: Option<(
            String,
            String,
            String,
            String,
            i64,
            i64,
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<String>,
            Option<String>,
        )> = conn
            .query_row(
                "SELECT name, role, transport, address, paper_width_mm, raster_mode,
                        connection_type, ip_address, port, is_default, cash_drawer_pulse_enabled,
                        paper_width, branded_raster_transport
                 FROM printers WHERE id = ?1 AND is_active = 1",
                [&pid],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                        r.get(11)?,
                        r.get(12)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            c_name,
            c_role,
            c_trans,
            c_addr,
            c_mm,
            c_raster,
            c_conn,
            c_ip,
            c_port,
            c_def,
            c_drawer,
            c_pw,
            c_bt,
        )) = cur
        else {
            return Err(ApiError::not_found("Printer not found"));
        };

        let n_name = name_opt.unwrap_or(c_name);
        let n_role = role_opt.unwrap_or(c_role);
        let n_conn = conn_opt.unwrap_or_else(|| c_conn.unwrap_or_else(|| c_trans.clone()));
        let n_trans = if n_conn == "network" {
            "tcp".to_string()
        } else {
            n_conn.clone()
        };
        let n_ip = ip_opt.unwrap_or(c_ip);
        let n_port = port_opt.unwrap_or(c_port.unwrap_or(9100));
        let n_addr = addr_opt.unwrap_or_else(|| {
            if let Some(ref ip) = n_ip
                && n_trans == "tcp"
            {
                format!("{ip}:{n_port}")
            } else {
                c_addr
            }
        });
        let n_mm = paper_width_to_mm(
            pw_opt
                .as_deref()
                .unwrap_or(c_pw.as_deref().unwrap_or("cols-42")),
            mm_opt.or(Some(c_mm)),
        );
        let n_pw = paper_mm_to_cols(n_mm, pw_opt.as_deref().or(c_pw.as_deref()));
        let n_raster = raster_opt.unwrap_or(c_raster);
        let n_def = default_opt.unwrap_or(c_def.unwrap_or(0));
        let n_drawer = drawer_opt.unwrap_or(c_drawer.unwrap_or(0));
        let n_bt = branded_opt.unwrap_or_else(|| c_bt.unwrap_or_else(|| "gs_v_0".to_string()));

        let tx = conn.transaction()?;
        if n_def == 1 {
            tx.execute("UPDATE printers SET is_default = 0 WHERE id != ?1", [&pid])?;
        }
        tx.execute(
            "UPDATE printers
             SET name = ?1, role = ?2, transport = ?3, address = ?4, paper_width_mm = ?5,
                 raster_mode = ?6, connection_type = ?7, ip_address = ?8, port = ?9,
                 is_default = ?10, cash_drawer_pulse_enabled = ?11, paper_width = ?12,
                 branded_raster_transport = ?13, updated_at = datetime('now')
             WHERE id = ?14",
            rusqlite::params![
                n_name, n_role, n_trans, n_addr, n_mm, n_raster, n_conn, n_ip, n_port, n_def,
                n_drawer, n_pw, n_bt, pid
            ],
        )?;
        let sql = format!("SELECT {PRINTER_SELECT_COLS} FROM printers WHERE id = ?1");
        let row = tx.query_row(&sql, [&pid], format_printer_row)?;
        tx.commit()?;
        Ok(row)
    })
    .await?;

    Ok(Json(updated))
}

async fn delete_printer(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "printer id")?;
    run_write_api(&st.db, move |conn| {
        let changed = conn.execute("DELETE FROM printers WHERE id = ?1", [&pid])?;
        if changed == 0 {
            return Err(ApiError::not_found("Printer not found"));
        }
        Ok(json!({ "deleted": true, "id": pid }))
    })
    .await
    .map(Json)
}

async fn set_default_printer(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "printer id")?;
    let row = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let exists: Option<String> = tx
            .query_row(
                "SELECT id FROM printers WHERE id = ?1 AND is_active = 1",
                [&pid],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(ApiError::not_found("Printer not found"));
        }
        tx.execute("UPDATE printers SET is_default = 0", [])?;
        tx.execute(
            "UPDATE printers SET is_default = 1, updated_at = datetime('now') WHERE id = ?1",
            [&pid],
        )?;
        let sql = format!("SELECT {PRINTER_SELECT_COLS} FROM printers WHERE id = ?1");
        let out = tx.query_row(&sql, [&pid], format_printer_row)?;
        tx.commit()?;
        Ok(out)
    })
    .await?;
    Ok(Json(row))
}

async fn patch_printer_transport(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "printer id")?;
    let bt = body
        .get("branded_raster_transport")
        .or_else(|| body.get("transport"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .ok_or_else(|| ApiError::bad_request("branded_raster_transport is required"))?;
    if !matches!(bt.as_str(), "gs_v_0" | "esc_star" | "text") {
        return Err(ApiError::unprocessable(
            "branded_raster_transport must be gs_v_0, esc_star, or text",
        ));
    }
    let raster_opt = body
        .get("raster_mode")
        .map(|v| if json_bool(Some(v), true) { 1i64 } else { 0i64 });

    let row = run_write_api(&st.db, move |conn| {
        let exists: Option<i64> = conn
            .query_row(
                "SELECT raster_mode FROM printers WHERE id = ?1 AND is_active = 1",
                [&pid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(cur_raster) = exists else {
            return Err(ApiError::not_found("Printer not found"));
        };
        let next_raster = raster_opt.unwrap_or(cur_raster);
        conn.execute(
            "UPDATE printers SET branded_raster_transport = ?1, raster_mode = ?2, updated_at = datetime('now') WHERE id = ?3",
            rusqlite::params![bt, next_raster, pid],
        )?;
        let sql = format!("SELECT {PRINTER_SELECT_COLS} FROM printers WHERE id = ?1");
        let out = conn.query_row(&sql, [&pid], format_printer_row)?;
        Ok(out)
    })
    .await?;
    Ok(Json(row))
}

async fn detect_printers(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let stored = run_read_api(&st.db, |conn| {
        let sql = format!(
            "SELECT {PRINTER_SELECT_COLS} FROM printers WHERE is_active = 1 ORDER BY COALESCE(is_default, 0) DESC, name ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let out = stmt
            .query_map([], format_printer_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    let usb_devices = tokio::task::spawn_blocking(|| {
        let mut found = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/dev/usb") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("lp") {
                    found.push(json!({
                        "transport": "usb",
                        "address": entry.path().display().to_string(),
                        "name": format!("USB Printer ({name})")
                    }));
                }
            }
        }
        found
    })
    .await
    .unwrap_or_default();

    Ok(Json(json!({
        "printers": stored,
        "detected": usb_devices
    })))
}

async fn test_printer_connection(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "printer id")?;
    let printer = run_read_api(&st.db, move |conn| {
        let row: Option<(String, String, String, Option<String>, Option<i64>)> = conn
            .query_row(
                "SELECT name, transport, address, ip_address, port FROM printers WHERE id = ?1 AND is_active = 1",
                [&pid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        row.ok_or_else(|| ApiError::not_found("Printer not found"))
    })
    .await?;

    let (name, transport, address, ip_opt, port_opt) = printer;
    let probe = tokio::task::spawn_blocking(move || {
        if transport == "tcp" || transport == "network" {
            let target = if let Some(ip) = ip_opt {
                format!("{ip}:{}", port_opt.unwrap_or(9100))
            } else if address.contains(':') {
                address.clone()
            } else {
                format!("{address}:{}", port_opt.unwrap_or(9100))
            };
            match target.parse::<SocketAddr>() {
                Ok(sock) => match TcpStream::connect_timeout(&sock, Duration::from_millis(250)) {
                    Ok(_) => json!({
                        "ok": true,
                        "reachable": true,
                        "printerName": name,
                        "target": target
                    }),
                    Err(e) => json!({
                        "ok": false,
                        "reachable": false,
                        "printerName": name,
                        "target": target,
                        "error": format!("Printer TCP connection failed: {e}")
                    }),
                },
                Err(e) => json!({
                    "ok": false,
                    "reachable": false,
                    "printerName": name,
                    "target": target,
                    "error": format!("Invalid socket address: {e}")
                }),
            }
        } else if transport == "usb" {
            let exists = std::path::Path::new(&address).exists();
            json!({
                "ok": exists,
                "reachable": exists,
                "printerName": name,
                "target": address,
                "error": if exists { Value::Null } else { json!("USB printer device node not present") }
            })
        } else {
            json!({
                "ok": true,
                "reachable": true,
                "printerName": name,
                "transport": transport,
                "target": address
            })
        }
    })
    .await
    .map_err(|e| ApiError::internal(format!("Printer probe failed: {e}")))?;

    Ok(Json(probe))
}

async fn diagnostic_branded_printer(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let pid_opt = opt_str(
        body.get("printerId").or_else(|| body.get("printer_id")),
        128,
        "printerId",
    )?;
    let info = run_read_api(&st.db, move |conn| {
        if let Some(ref pid) = pid_opt {
            let sql = format!("SELECT {PRINTER_SELECT_COLS} FROM printers WHERE id = ?1");
            let p = conn
                .query_row(&sql, [pid], format_printer_row)
                .optional()?
                .ok_or_else(|| ApiError::not_found("Printer not found"))?;
            Ok(Some(p))
        } else {
            let sql = format!(
                "SELECT {PRINTER_SELECT_COLS} FROM printers WHERE is_active = 1 ORDER BY COALESCE(is_default, 0) DESC LIMIT 1"
            );
            conn.query_row(&sql, [], format_printer_row)
                .optional()
                .map_err(ApiError::from)
        }
    })
    .await?;

    let logo = run_read_api(&st.db, |conn| {
        conn.query_row(
            "SELECT id, filename, mime_type, width, height FROM receipt_assets WHERE kind = 'receipt_logo' ORDER BY updated_at DESC LIMIT 1",
            [],
            |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "filename": r.get::<_, String>(1)?,
                    "mimeType": r.get::<_, String>(2)?,
                    "width": r.get::<_, i64>(3)?,
                    "height": r.get::<_, i64>(4)?
                }))
            },
        )
        .optional()
        .map_err(ApiError::from)
    })
    .await?;

    Ok(Json(json!({
        "diagnostic": true,
        "printer": info,
        "logo": logo,
        "supportedTransports": ["gs_v_0", "esc_star", "text"]
    })))
}

// ============================================================================
// Receipt Logo & Preview
// ============================================================================

fn parse_image_dimensions(bytes: &[u8], mime: &str) -> Result<(u32, u32), ApiError> {
    match mime {
        "image/png" => {
            if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
                return Err(ApiError::unprocessable("Invalid PNG header (missing IHDR)"));
            }
            let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
            let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
            if w == 0 || h == 0 || w > MAX_LOGO_DIM || h > MAX_LOGO_DIM {
                return Err(ApiError::unprocessable("PNG dimensions out of range"));
            }
            Ok((w, h))
        }
        "image/jpeg" => {
            let mut i = 2usize;
            while i + 9 < bytes.len() {
                if bytes[i] != 0xFF {
                    i += 1;
                    continue;
                }
                let marker = bytes[i + 1];
                if marker == 0xFF {
                    i += 1;
                    continue;
                }
                if marker == 0xD8
                    || marker == 0xD9
                    || marker == 0x00
                    || (0xD0..=0xD7).contains(&marker)
                {
                    i += 2;
                    continue;
                }
                if i + 4 > bytes.len() {
                    break;
                }
                let seg_len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
                if seg_len < 2 || i + 2 + seg_len > bytes.len() {
                    break;
                }
                if matches!(
                    marker,
                    0xC0 | 0xC1
                        | 0xC2
                        | 0xC3
                        | 0xC5
                        | 0xC6
                        | 0xC7
                        | 0xC9
                        | 0xCA
                        | 0xCB
                        | 0xCD
                        | 0xCE
                        | 0xCF
                ) && i + 9 <= bytes.len()
                {
                    let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                    let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                    if w == 0 || h == 0 || w > MAX_LOGO_DIM || h > MAX_LOGO_DIM {
                        return Err(ApiError::unprocessable("JPEG dimensions out of range"));
                    }
                    return Ok((w, h));
                }
                i += 2 + seg_len;
            }
            Err(ApiError::unprocessable(
                "Could not read JPEG SOF dimensions",
            ))
        }
        "image/webp" => {
            if bytes.len() < 30 {
                return Err(ApiError::unprocessable("Invalid WebP header"));
            }
            let chunk = &bytes[12..16];
            if chunk == b"VP8X" && bytes.len() >= 30 {
                let w = (u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]) & 0xFFFFFF) + 1;
                let h = (u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]) & 0xFFFFFF) + 1;
                if w > MAX_LOGO_DIM || h > MAX_LOGO_DIM {
                    return Err(ApiError::unprocessable("WebP dimensions out of range"));
                }
                return Ok((w, h));
            }
            if chunk == b"VP8 " && bytes.len() >= 30 {
                let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
                let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
                if w == 0 || h == 0 || w > MAX_LOGO_DIM || h > MAX_LOGO_DIM {
                    return Err(ApiError::unprocessable("WebP dimensions out of range"));
                }
                return Ok((w, h));
            }
            if chunk == b"VP8L" && bytes.len() >= 25 {
                let b0 = bytes[21] as u32;
                let b1 = bytes[22] as u32;
                let b2 = bytes[23] as u32;
                let b3 = bytes[24] as u32;
                let packed = b0 | (b1 << 8) | (b2 << 16) | (b3 << 24);
                let w = (packed & 0x3FFF) + 1;
                let h = ((packed >> 14) & 0x3FFF) + 1;
                if w > MAX_LOGO_DIM || h > MAX_LOGO_DIM {
                    return Err(ApiError::unprocessable("WebP dimensions out of range"));
                }
                return Ok((w, h));
            }
            Err(ApiError::unprocessable("Unsupported WebP chunk layout"))
        }
        _ => Err(ApiError::unprocessable("Unsupported image mime type")),
    }
}

fn sha256_bytes_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    let d = h.finalize();
    let mut s = String::with_capacity(d.len() * 2);
    for b in d {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

async fn get_receipt_logo(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let logo = run_read_api(&st.db, |conn| {
        let asset_id: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'receipt_logo_asset_id'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let row: Option<(String, String, String, i64, i64, String, String)> = if let Some(aid) = asset_id {
            conn.query_row(
                "SELECT id, filename, mime_type, width, height, sha256, updated_at FROM receipt_assets WHERE id = ?1",
                [&aid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()?
        } else {
            conn.query_row(
                "SELECT id, filename, mime_type, width, height, sha256, updated_at FROM receipt_assets WHERE kind = 'receipt_logo' ORDER BY updated_at DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()?
        };
        Ok(row)
    })
    .await?;

    if let Some((id, filename, mime_type, width, height, sha256, updated_at)) = logo {
        Ok(Json(json!({
            "hasLogo": true,
            "id": id,
            "filename": filename,
            "mimeType": mime_type,
            "width": width,
            "height": height,
            "sha256": sha256,
            "updatedAt": updated_at,
            "url": "/api/settings/receipt-logo/image"
        })))
    } else {
        Ok(Json(json!({
            "hasLogo": false,
            "url": Value::Null
        })))
    }
}

async fn upload_receipt_logo(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if body.is_empty() {
        return Err(ApiError::bad_request(
            "Receipt logo payload cannot be empty",
        ));
    }

    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();

    let (raw_bytes, filename): (Vec<u8>, String) =
        if content_type.contains("application/json") || body.first() == Some(&b'{') {
            let json_val: Value = serde_json::from_slice(&body)
                .map_err(|_| ApiError::bad_request("Malformed JSON body"))?;
            let encoded = json_val
                .get("image")
                .or_else(|| json_val.get("data"))
                .or_else(|| json_val.get("base64"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ApiError::bad_request("image base64 or data URL is required"))?;
            let b64_part = if let Some((_, rest)) = encoded.split_once(";base64,") {
                rest
            } else {
                encoded
            };
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(b64_part)
                .map_err(|_| ApiError::unprocessable("Invalid base64 image payload"))?;
            let fname = json_val
                .get("filename")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("receipt-logo.png")
                .to_string();
            (decoded, fname)
        } else {
            let fname = headers
                .get("x-filename")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("receipt-logo.png")
                .to_string();
            (body.to_vec(), fname)
        };

    if raw_bytes.len() > MAX_LOGO_BYTES {
        return Err(ApiError::unprocessable(
            "Receipt logo exceeds 2MB size limit",
        ));
    }
    let mime =
        validate_image_magic(&raw_bytes).map_err(|e| ApiError::unprocessable(e.to_string()))?;
    let (width, height) = parse_image_dimensions(&raw_bytes, mime)?;
    let sha256 = sha256_bytes_hex(&raw_bytes);
    let ext = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => "bin",
    };

    let branding_dir = st.data_dir.join("media").join("branding");
    let asset_id = Uuid::new_v4().to_string();
    let file_path = branding_dir.join(format!("receipt-logo-{asset_id}.{ext}"));
    let bytes_for_disk = raw_bytes.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        std::fs::create_dir_all(&branding_dir)?;
        std::fs::write(&file_path, &bytes_for_disk)?;
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(format!("Failed saving logo file: {e}")))?
    .map_err(|e| ApiError::internal(format!("Failed writing logo file: {e}")))?;

    let safe_filename = std::path::Path::new(&filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("receipt-logo")
        .to_string();

    let saved = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM receipt_assets WHERE kind = 'receipt_logo'", [])?;
        tx.execute(
            "INSERT INTO receipt_assets (id, kind, filename, mime_type, width, height, sha256, data, created_at, updated_at)
             VALUES (?1, 'receipt_logo', ?2, ?3, ?4, ?5, ?6, ?7, datetime('now'), datetime('now'))",
            rusqlite::params![
                asset_id,
                safe_filename,
                mime,
                width as i64,
                height as i64,
                sha256,
                raw_bytes,
            ],
        )?;
        tx.execute(
            "INSERT INTO settings (key, value) VALUES ('receipt_logo_asset_id', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [&asset_id],
        )?;
        tx.commit()?;
        Ok(json!({
            "hasLogo": true,
            "id": asset_id,
            "filename": safe_filename,
            "mimeType": mime,
            "width": width,
            "height": height,
            "sha256": sha256,
            "url": "/api/settings/receipt-logo/image"
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(saved)))
}

async fn delete_receipt_logo(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let branding_dir = st.data_dir.join("media").join("branding");
    let res = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM receipt_assets WHERE kind = 'receipt_logo'", [])?;
        tx.execute(
            "DELETE FROM settings WHERE key = 'receipt_logo_asset_id'",
            [],
        )?;
        tx.commit()?;
        Ok(json!({ "deleted": true, "hasLogo": false }))
    })
    .await?;

    let _ = tokio::task::spawn_blocking(move || {
        if let Ok(entries) = std::fs::read_dir(&branding_dir) {
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with("receipt-logo-") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    })
    .await;

    Ok(Json(res))
}

async fn get_receipt_logo_image(State(st): State<AppState>) -> Result<Response, ApiError> {
    let asset: Option<(String, String, Vec<u8>)> = run_read_api(&st.db, |conn| {
        let aid: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'receipt_logo_asset_id'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = aid {
            conn.query_row(
                "SELECT mime_type, sha256, data FROM receipt_assets WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(ApiError::from)
        } else {
            conn.query_row(
                "SELECT mime_type, sha256, data FROM receipt_assets WHERE kind = 'receipt_logo' ORDER BY updated_at DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(ApiError::from)
        }
    })
    .await?;

    let Some((mime, sha256, bytes)) = asset else {
        return Err(ApiError::not_found("No receipt logo configured"));
    };

    let mut resp = Response::new(axum::body::Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    if let Ok(ct) = header::HeaderValue::from_str(&mime) {
        resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    if let Ok(etag) = header::HeaderValue::from_str(&format!("\"{sha256}\"")) {
        resp.headers_mut().insert(header::ETAG, etag);
    }
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("public, max-age=300"),
    );
    Ok(resp)
}

async fn get_receipt_preview(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let preview = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT key, value FROM settings WHERE key IN (
                'store_name', 'store_address', 'store_phone', 'tax_number',
                'currency', 'receipt_footer', 'receipt_logo_asset_id'
             )",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut settings_map = HashMap::new();
        for (k, v) in rows {
            settings_map.insert(k, v);
        }

        let has_logo: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM receipt_assets WHERE kind = 'receipt_logo')",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            != 0;

        let default_printer: Option<Value> = conn
            .query_row(
                &format!(
                    "SELECT {PRINTER_SELECT_COLS} FROM printers WHERE is_active = 1 ORDER BY COALESCE(is_default, 0) DESC LIMIT 1"
                ),
                [],
                format_printer_row,
            )
            .optional()?;

        Ok(json!({
            "store": {
                "name": settings_map.get("store_name").cloned().unwrap_or_else(|| "OrderiX Store".to_string()),
                "address": settings_map.get("store_address").cloned().unwrap_or_default(),
                "phone": settings_map.get("store_phone").cloned().unwrap_or_default(),
                "taxNumber": settings_map.get("tax_number").cloned().unwrap_or_default(),
                "currency": settings_map.get("currency").cloned().unwrap_or_else(|| "USD".to_string()),
                "footer": settings_map.get("receipt_footer").cloned().unwrap_or_else(|| "Thank you for visiting!".to_string())
            },
            "logo": {
                "hasLogo": has_logo,
                "url": if has_logo { json!("/api/settings/receipt-logo/image") } else { Value::Null }
            },
            "printer": default_printer,
            "paperWidth": default_printer
                .as_ref()
                .and_then(|p| p.get("paper_width").cloned())
                .unwrap_or_else(|| json!("cols-42"))
        }))
    })
    .await?;

    Ok(Json(preview))
}
