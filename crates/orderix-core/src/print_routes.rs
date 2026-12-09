use std::collections::{HashMap, HashSet};

use axum::extract::State;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Json};
use base64::Engine as _;
use orderix_print::{PrinterTransportKind, dispatch_escpos_bytes};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};

use crate::escpos::{
    AlignedReceiptLine, ArabicCodepage, PaperWidth, TextAlign, contains_arabic,
    render_escpos_text_with_arabic, render_raster_escpos_aligned,
};
use crate::server::AppState;

#[derive(Debug, Clone)]
struct ResolvedPrinter {
    id: String,
    name: String,
    transport: PrinterTransportKind,
    endpoint: String,
    paper_width: PaperWidth,
    raster_mode: bool,
    failover_printer_id: Option<String>,
}

fn table_columns(conn: &Connection, table: &str) -> HashSet<String> {
    let mut cols = HashSet::new();
    let sql = format!("PRAGMA table_info({table})");
    if let Ok(mut stmt) = conn.prepare(&sql)
        && let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1))
    {
        for col in rows.flatten() {
            cols.insert(col);
        }
    }
    cols
}

fn parse_paper_width(raw: Option<&str>, width_mm: Option<i64>) -> PaperWidth {
    if let Some(mm) = width_mm {
        return PaperWidth::from_mm(mm.clamp(40, 120) as u16);
    }
    if let Some(s) = raw {
        let lower = s.to_ascii_lowercase();
        if lower.contains("58") || lower.contains("cols-32") {
            return PaperWidth::Mm58;
        }
        if lower.contains("76") || lower.contains("cols-42") {
            return PaperWidth::Mm76;
        }
    }
    PaperWidth::Mm80
}

fn build_endpoint(transport: PrinterTransportKind, address: &str, port: Option<i64>) -> String {
    let trimmed = address.trim();
    if transport == PrinterTransportKind::Tcp9100
        && !trimmed.is_empty()
        && !trimmed.contains(':')
    {
        let p = port.unwrap_or(9100).clamp(1, 65535);
        return format!("{trimmed}:{p}");
    }
    trimmed.to_string()
}

fn resolve_printer_by_id_or_default(
    conn: &Connection,
    printer_id: Option<&str>,
) -> anyhow::Result<Option<ResolvedPrinter>> {
    let cols = table_columns(conn, "printers");
    let has_conn_type = cols.contains("connection_type");
    let has_ip = cols.contains("ip_address");
    let has_port = cols.contains("port");
    let has_is_default = cols.contains("is_default");
    let has_paper_width_str = cols.contains("paper_width");
    let has_paper_width_mm = cols.contains("paper_width_mm");
    let has_raster_mode = cols.contains("raster_mode");
    let has_transport = cols.contains("transport");
    let has_address = cols.contains("address");
    let has_is_active = cols.contains("is_active");

    let transport_expr = match (has_transport, has_conn_type) {
        (true, true) => "COALESCE(NULLIF(transport, ''), connection_type, 'tcp')",
        (true, false) => "COALESCE(NULLIF(transport, ''), 'tcp')",
        (false, true) => "COALESCE(NULLIF(connection_type, ''), 'tcp')",
        (false, false) => "'tcp'",
    };
    let addr_expr = match (has_address, has_ip) {
        (true, true) => "COALESCE(NULLIF(address, ''), ip_address, '')",
        (true, false) => "COALESCE(address, '')",
        (false, true) => "COALESCE(ip_address, '')",
        (false, false) => "''",
    };
    let port_expr = if has_port { "port" } else { "NULL" };
    let width_mm_expr = if has_paper_width_mm {
        "paper_width_mm"
    } else {
        "NULL"
    };
    let width_str_expr = if has_paper_width_str {
        "paper_width"
    } else {
        "NULL"
    };
    let raster_expr = if has_raster_mode {
        "COALESCE(raster_mode, 0)"
    } else {
        "0"
    };
    let active_filter = if has_is_active {
        "COALESCE(is_active, 1) = 1"
    } else {
        "1 = 1"
    };
    let not_webusb_filter = if has_conn_type {
        "COALESCE(connection_type, '') != 'webusb'"
    } else {
        "1 = 1"
    };
    let order_clause = if has_is_default {
        "ORDER BY COALESCE(is_default, 0) DESC, name ASC"
    } else {
        "ORDER BY created_at ASC, name ASC"
    };

    let sql = if let Some(pid) = printer_id {
        let _ = pid;
        format!(
            "SELECT id, name, {transport_expr}, {addr_expr}, {port_expr}, {width_mm_expr}, {width_str_expr}, {raster_expr}
             FROM printers
             WHERE id = ?1 AND {active_filter} AND {not_webusb_filter}
             LIMIT 1"
        )
    } else {
        format!(
            "SELECT id, name, {transport_expr}, {addr_expr}, {port_expr}, {width_mm_expr}, {width_str_expr}, {raster_expr}
             FROM printers
             WHERE {active_filter} AND {not_webusb_filter}
             {order_clause}
             LIMIT 1"
        )
    };

    let row = if let Some(pid) = printer_id {
        conn.query_row(&sql, [pid], map_printer_row).optional()?
    } else {
        conn.query_row(&sql, [], map_printer_row).optional()?
    };

    let Some(mut resolved) = row else {
        // Fallback to printer_routes if printers table has no matching row and printer_id was provided.
        if let Some(pid) = printer_id {
            let route_row: Option<(String, String, Option<String>)> = conn
                .query_row(
                    "SELECT transport, endpoint, failover_printer_id FROM printer_routes WHERE printer_id = ?1",
                    [pid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((t_str, ep, fb)) = route_row {
                let transport = PrinterTransportKind::from_str_loose(&t_str)
                    .unwrap_or(PrinterTransportKind::Tcp9100);
                return Ok(Some(ResolvedPrinter {
                    id: pid.to_string(),
                    name: pid.to_string(),
                    transport,
                    endpoint: ep,
                    paper_width: PaperWidth::Mm80,
                    raster_mode: false,
                    failover_printer_id: fb,
                }));
            }
        }
        return Ok(None);
    };

    // Enrich from printer_routes if an explicit route override exists.
    if let Ok(Some((t_str, ep, fb))) = conn
        .query_row(
            "SELECT transport, endpoint, failover_printer_id FROM printer_routes WHERE printer_id = ?1",
            [&resolved.id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)),
        )
        .optional()
    {
        if let Some(t) = PrinterTransportKind::from_str_loose(&t_str) {
            resolved.transport = t;
        }
        if !ep.trim().is_empty() {
            resolved.endpoint = ep;
        }
        resolved.failover_printer_id = fb;
    }

    Ok(Some(resolved))
}

fn map_printer_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ResolvedPrinter> {
    let id: String = r.get(0)?;
    let name: String = r.get(1)?;
    let transport_raw: String = r.get(2)?;
    let address: String = r.get(3)?;
    let port: Option<i64> = r.get(4)?;
    let width_mm: Option<i64> = r.get(5)?;
    let width_str: Option<String> = r.get(6)?;
    let raster_mode: i64 = r.get(7)?;
    let transport =
        PrinterTransportKind::from_str_loose(&transport_raw).unwrap_or(PrinterTransportKind::Tcp9100);
    let endpoint = build_endpoint(transport, &address, port);
    Ok(ResolvedPrinter {
        id,
        name,
        transport,
        endpoint,
        paper_width: parse_paper_width(width_str.as_deref(), width_mm),
        raster_mode: raster_mode != 0,
        failover_printer_id: None,
    })
}

fn load_settings_map(conn: &Connection) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(mut stmt) = conn.prepare("SELECT key, COALESCE(value, '') FROM settings")
        && let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    {
        for (k, v) in rows.flatten() {
            map.insert(k, v);
        }
    }
    map
}

fn resolve_inline_printer_override(body: &Value) -> Option<ResolvedPrinter> {
    let printer_obj = body.get("printer").and_then(|v| v.as_object());
    let endpoint_str = body
        .get("endpoint")
        .and_then(|v| v.as_str())
        .or_else(|| {
            printer_obj.and_then(|p| {
                p.get("endpoint")
                    .or_else(|| p.get("address"))
                    .or_else(|| p.get("ip_address"))
                    .and_then(|v| v.as_str())
            })
        })?;
    let transport_raw = body
        .get("transport")
        .and_then(|v| v.as_str())
        .or_else(|| {
            printer_obj.and_then(|p| {
                p.get("transport")
                    .or_else(|| p.get("connection_type"))
                    .and_then(|v| v.as_str())
            })
        })
        .unwrap_or("tcp");
    let transport = PrinterTransportKind::from_str_loose(transport_raw)?;
    let port = printer_obj
        .and_then(|p| p.get("port"))
        .and_then(|v| v.as_i64());
    let endpoint = build_endpoint(transport, endpoint_str, port);
    let paper_mm = printer_obj
        .and_then(|p| p.get("paper_width_mm"))
        .and_then(|v| v.as_i64());
    let paper_str = printer_obj
        .and_then(|p| p.get("paper_width"))
        .and_then(|v| v.as_str());
    let raster = printer_obj
        .and_then(|p| p.get("raster_mode"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Some(ResolvedPrinter {
        id: printer_obj
            .and_then(|p| p.get("id"))
            .and_then(|v| v.as_str())
            .unwrap_or("inline")
            .to_string(),
        name: printer_obj
            .and_then(|p| p.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("Inline Printer")
            .to_string(),
        transport,
        endpoint,
        paper_width: parse_paper_width(paper_str, paper_mm),
        raster_mode: raster,
        failover_printer_id: None,
    })
}

fn parse_explicit_lines(body: &Value) -> Option<Vec<AlignedReceiptLine>> {
    if let Some(arr) = body.get("lines").and_then(|v| v.as_array()) {
        let mut out = Vec::new();
        for item in arr {
            if let Some(s) = item.as_str() {
                out.push(AlignedReceiptLine {
                    text: s.to_string(),
                    bold: false,
                    double_size: false,
                    align: if contains_arabic(s) {
                        TextAlign::Right
                    } else {
                        TextAlign::Left
                    },
                });
            } else if let Some(obj) = item.as_object() {
                let text = obj
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let bold = obj.get("bold").and_then(|v| v.as_bool()).unwrap_or(false);
                let double_size = obj
                    .get("double_size")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let align = match obj.get("align").and_then(|v| v.as_str()) {
                    Some("center") => TextAlign::Center,
                    Some("right") => TextAlign::Right,
                    Some("left") => TextAlign::Left,
                    _ if double_size => TextAlign::Center,
                    _ if contains_arabic(&text) => TextAlign::Right,
                    _ => TextAlign::Left,
                };
                out.push(AlignedReceiptLine {
                    text,
                    bold,
                    double_size,
                    align,
                });
            }
        }
        if !out.is_empty() {
            return Some(out);
        }
    }
    if let Some(text) = body.get("text").and_then(|v| v.as_str())
        && !text.is_empty()
    {
        let out: Vec<AlignedReceiptLine> = text
            .lines()
            .map(|l| AlignedReceiptLine {
                text: l.to_string(),
                bold: false,
                double_size: false,
                align: if contains_arabic(l) {
                    TextAlign::Right
                } else {
                    TextAlign::Left
                },
            })
            .collect();
        if !out.is_empty() {
            return Some(out);
        }
    }
    None
}

fn value_id_string(v: Option<&Value>) -> Option<String> {
    let val = v?;
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    } else if let Some(n) = val.as_i64() {
        return Some(n.to_string());
    }
    None
}

fn build_bill_lines_from_db(
    conn: &Connection,
    settings: &HashMap<String, String>,
    bill_id: Option<&str>,
    order_id: Option<&str>,
    cols: usize,
    is_reprint: bool,
    is_preliminary: bool,
) -> anyhow::Result<Result<Vec<AlignedReceiptLine>, (StatusCode, &'static str)>> {
    let resolved_order_id: String;
    let bill_number: String;
    let subtotal: f64;
    let discount_amount: f64;
    let tax_amount: f64;
    let total: f64;
    let payment_method: String;

    if let Some(bid) = bill_id {
        let row: Option<(String, String, f64, f64, f64, f64, String)> = conn
            .query_row(
                "SELECT order_id, COALESCE(bill_number, id), subtotal, discount_amount, tax_amount, total, COALESCE(payment_method, 'cash')
                 FROM bills WHERE id = ?1",
                [bid],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?;
        let Some(r) = row else {
            return Ok(Err((StatusCode::NOT_FOUND, "Bill not found")));
        };
        resolved_order_id = r.0;
        bill_number = r.1;
        subtotal = r.2;
        discount_amount = r.3;
        tax_amount = r.4;
        total = r.5;
        payment_method = r.6;
    } else if let Some(oid) = order_id {
        let bill_row: Option<(String, f64, f64, f64, f64, String)> = conn
            .query_row(
                "SELECT COALESCE(bill_number, id), subtotal, discount_amount, tax_amount, total, COALESCE(payment_method, 'cash')
                 FROM bills WHERE order_id = ?1 LIMIT 1",
                [oid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()?;
        if let Some(br) = bill_row {
            resolved_order_id = oid.to_string();
            bill_number = br.0;
            subtotal = br.1;
            discount_amount = br.2;
            tax_amount = br.3;
            total = br.4;
            payment_method = br.5;
        } else {
            let order_row: Option<(String, f64, f64, f64, f64, String)> = conn
                .query_row(
                    "SELECT order_number, subtotal, discount_amount, tax_amount, total, COALESCE(payment_method, 'unpaid')
                     FROM orders WHERE id = ?1",
                    [oid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .optional()?;
            let Some(or) = order_row else {
                return Ok(Err((StatusCode::NOT_FOUND, "Order not found")));
            };
            resolved_order_id = oid.to_string();
            bill_number = or.0;
            subtotal = or.1;
            discount_amount = or.2;
            tax_amount = or.3;
            total = or.4;
            payment_method = or.5;
        }
    } else {
        return Ok(Err((
            StatusCode::BAD_REQUEST,
            "billId or orderId is required",
        )));
    }

    let order_meta: Option<(String, Option<String>, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT order_number, table_id, customer_id, created_at FROM orders WHERE id = ?1",
            [&resolved_order_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let (order_number, table_id, customer_id, created_at) = match order_meta {
        Some(m) => m,
        None => return Ok(Err((StatusCode::NOT_FOUND, "Order not found"))),
    };

    let mut items_stmt = conn.prepare(
        "SELECT product_name, quantity, unit_price, total
         FROM order_items
         WHERE order_id = ?1 AND status != 'cancelled'
         ORDER BY id ASC",
    )?;
    let items: Vec<(String, f64, f64, f64)> = items_stmt
        .query_map([&resolved_order_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let lang = settings.get("language").map(String::as_str).unwrap_or("en");
    let is_ar = lang.starts_with("ar");
    let body_align = if is_ar {
        TextAlign::Right
    } else {
        TextAlign::Left
    };
    let biz_name = settings
        .get("business_name")
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| "OrderiX".to_string());
    let divider = "-".repeat(cols.saturating_sub(2).max(20));

    let mut lines = vec![AlignedReceiptLine {
        text: biz_name,
        bold: true,
        double_size: true,
        align: TextAlign::Center,
    }];
    if let Some(addr) = settings.get("business_address").filter(|s| !s.trim().is_empty()) {
        lines.push(AlignedReceiptLine {
            text: addr.clone(),
            bold: false,
            double_size: false,
            align: TextAlign::Center,
        });
    }
    if let Some(phone) = settings.get("business_phone").filter(|s| !s.trim().is_empty()) {
        lines.push(AlignedReceiptLine {
            text: phone.clone(),
            bold: false,
            double_size: false,
            align: TextAlign::Center,
        });
    }
    if is_preliminary {
        lines.push(AlignedReceiptLine {
            text: if is_ar {
                "فاتورة مبدئية — غير مدفوعة"
            } else {
                "PRELIMINARY RECEIPT — NOT PAID"
            }
            .to_string(),
            bold: true,
            double_size: false,
            align: TextAlign::Center,
        });
    } else if is_reprint {
        lines.push(AlignedReceiptLine {
            text: if is_ar {
                "*** نسخة معاد طباعتها ***"
            } else {
                "*** REPRINT ***"
            }
            .to_string(),
            bold: true,
            double_size: false,
            align: TextAlign::Center,
        });
    }
    lines.push(AlignedReceiptLine {
        text: divider.clone(),
        bold: false,
        double_size: false,
        align: TextAlign::Center,
    });
    lines.push(AlignedReceiptLine {
        text: format!(
            "{}: {} | #{order_number}",
            if is_ar { "فاتورة" } else { "Bill" },
            bill_number
        ),
        bold: true,
        double_size: false,
        align: body_align,
    });
    if let Some(ts) = created_at {
        lines.push(AlignedReceiptLine {
            text: format!("{}: {ts}", if is_ar { "التاريخ" } else { "Date" }),
            bold: false,
            double_size: false,
            align: body_align,
        });
    }
    if let Some(tid) = table_id
        && let Ok(Some(tnum)) = conn
            .query_row("SELECT number FROM tables WHERE id = ?1", [&tid], |r| {
                r.get::<_, String>(0)
            })
            .optional()
    {
        lines.push(AlignedReceiptLine {
            text: format!("{}: {tnum}", if is_ar { "طاولة" } else { "Table" }),
            bold: false,
            double_size: false,
            align: body_align,
        });
    }
    if let Some(cid) = customer_id
        && let Ok(Some(cname)) = conn
            .query_row("SELECT name FROM customers WHERE id = ?1", [&cid], |r| {
                r.get::<_, String>(0)
            })
            .optional()
    {
        lines.push(AlignedReceiptLine {
            text: format!("{}: {cname}", if is_ar { "العميل" } else { "Customer" }),
            bold: false,
            double_size: false,
            align: body_align,
        });
    }
    lines.push(AlignedReceiptLine {
        text: divider.clone(),
        bold: false,
        double_size: false,
        align: TextAlign::Center,
    });
    for (name, qty, _unit, line_total) in items {
        lines.push(AlignedReceiptLine {
            text: format!("{qty}x {name}  {line_total:.2}"),
            bold: false,
            double_size: false,
            align: body_align,
        });
    }
    lines.push(AlignedReceiptLine {
        text: divider,
        bold: false,
        double_size: false,
        align: TextAlign::Center,
    });
    lines.push(AlignedReceiptLine {
        text: format!(
            "{}: {subtotal:.2}",
            if is_ar {
                "المجموع الفرعي"
            } else {
                "Subtotal"
            }
        ),
        bold: false,
        double_size: false,
        align: body_align,
    });
    if discount_amount > 0.005 {
        lines.push(AlignedReceiptLine {
            text: format!(
                "{}: -{discount_amount:.2}",
                if is_ar { "الخصم" } else { "Discount" }
            ),
            bold: false,
            double_size: false,
            align: body_align,
        });
    }
    if tax_amount > 0.005 {
        lines.push(AlignedReceiptLine {
            text: format!(
                "{}: {tax_amount:.2}",
                if is_ar { "الضريبة" } else { "Tax" }
            ),
            bold: false,
            double_size: false,
            align: body_align,
        });
    }
    lines.push(AlignedReceiptLine {
        text: format!(
            "{}: {total:.2}",
            if is_ar { "الإجمالي" } else { "TOTAL" }
        ),
        bold: true,
        double_size: true,
        align: body_align,
    });
    lines.push(AlignedReceiptLine {
        text: format!(
            "{}: {payment_method}",
            if is_ar { "الدفع" } else { "Payment" }
        ),
        bold: false,
        double_size: false,
        align: body_align,
    });
    if let Some(footer) = settings
        .get("bill_footer_message")
        .filter(|s| !s.trim().is_empty())
    {
        lines.push(AlignedReceiptLine {
            text: footer.clone(),
            bold: false,
            double_size: false,
            align: TextAlign::Center,
        });
    }

    Ok(Ok(lines))
}

fn build_kot_lines_from_db(
    conn: &Connection,
    settings: &HashMap<String, String>,
    order_id: &str,
    station_name: &str,
    body_items: Option<&[Value]>,
    cols: usize,
) -> anyhow::Result<Result<Vec<AlignedReceiptLine>, (StatusCode, &'static str)>> {
    let order_row: Option<(String, String, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT order_number, type, table_id, created_at FROM orders WHERE id = ?1",
            [order_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((order_number, order_type, table_id, created_at)) = order_row else {
        return Ok(Err((StatusCode::NOT_FOUND, "Order not found")));
    };

    let lang = settings.get("language").map(String::as_str).unwrap_or("en");
    let is_ar = lang.starts_with("ar");
    let body_align = if is_ar {
        TextAlign::Right
    } else {
        TextAlign::Left
    };
    let divider = "-".repeat(cols.saturating_sub(2).max(20));

    let mut lines = vec![
        AlignedReceiptLine {
            text: if is_ar {
                "طلب مطبخ (KOT)"
            } else {
                "KITCHEN ORDER TICKET"
            }
            .to_string(),
            bold: true,
            double_size: true,
            align: TextAlign::Center,
        },
        AlignedReceiptLine {
            text: format!(
                "{}: {station_name}",
                if is_ar { "المحطة" } else { "Station" }
            ),
            bold: true,
            double_size: false,
            align: TextAlign::Center,
        },
        AlignedReceiptLine {
            text: format!(
                "{}: #{order_number} ({order_type})",
                if is_ar { "طلب" } else { "Order" }
            ),
            bold: true,
            double_size: false,
            align: body_align,
        },
    ];
    if let Some(tid) = table_id
        && let Ok(Some(tnum)) = conn
            .query_row("SELECT number FROM tables WHERE id = ?1", [&tid], |r| {
                r.get::<_, String>(0)
            })
            .optional()
    {
        lines.push(AlignedReceiptLine {
            text: format!("{}: {tnum}", if is_ar { "طاولة" } else { "Table" }),
            bold: true,
            double_size: false,
            align: body_align,
        });
    }
    if let Some(ts) = created_at {
        lines.push(AlignedReceiptLine {
            text: format!("{}: {ts}", if is_ar { "الوقت" } else { "Time" }),
            bold: false,
            double_size: false,
            align: body_align,
        });
    }
    lines.push(AlignedReceiptLine {
        text: divider,
        bold: false,
        double_size: false,
        align: TextAlign::Center,
    });

    if let Some(override_items) = body_items {
        for item in override_items {
            let name = item
                .get("product_name")
                .or_else(|| item.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("Item");
            let qty = item.get("quantity").and_then(|v| v.as_f64()).unwrap_or(1.0);
            lines.push(AlignedReceiptLine {
                text: format!("{qty}x {name}"),
                bold: true,
                double_size: false,
                align: body_align,
            });
            if let Some(instr) = item
                .get("special_instructions")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                lines.push(AlignedReceiptLine {
                    text: format!("  * {instr}"),
                    bold: false,
                    double_size: false,
                    align: body_align,
                });
            }
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT product_name, quantity, COALESCE(special_instructions, '')
             FROM order_items
             WHERE order_id = ?1 AND status NOT IN ('cancelled', 'served', 'completed')
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([order_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, f64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (name, qty, instr) = row?;
            lines.push(AlignedReceiptLine {
                text: format!("{qty}x {name}"),
                bold: true,
                double_size: false,
                align: body_align,
            });
            if !instr.trim().is_empty() {
                lines.push(AlignedReceiptLine {
                    text: format!("  * {instr}"),
                    bold: false,
                    double_size: false,
                    align: body_align,
                });
            }
        }
    }

    Ok(Ok(lines))
}

fn encode_lines_for_printer(
    lines: &[AlignedReceiptLine],
    printer: &ResolvedPrinter,
    body: &Value,
    settings: &HashMap<String, String>,
    open_drawer: bool,
) -> Vec<u8> {
    let force_raster = body.get("raster").and_then(|v| v.as_bool());
    let has_ar = lines.iter().any(|l| contains_arabic(&l.text));
    let use_unicode = body
        .get("useUnicode")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let arabic_shaping = body
        .get("arabicShaping")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let cp_raw = body
        .get("codepage")
        .and_then(|v| v.as_str())
        .or_else(|| settings.get("legacy_code_page").map(String::as_str))
        .unwrap_or("cp864");
    let codepage = if cp_raw.to_ascii_lowercase().contains("1256") {
        ArabicCodepage::Wpc1256
    } else {
        ArabicCodepage::Cp864
    };

    let use_raster = match force_raster {
        Some(b) => b,
        None => {
            printer.raster_mode
                || settings
                    .get("receipt_render_mode")
                    .is_some_and(|m| m == "branded_raster")
                || (has_ar && (use_unicode || !arabic_shaping))
        }
    };

    if use_raster {
        render_raster_escpos_aligned(lines, printer.paper_width, open_drawer)
    } else {
        render_escpos_text_with_arabic(lines, open_drawer, codepage)
    }
}

fn classify_print_failure(err: &str) -> &'static str {
    let lower = err.to_ascii_lowercase();
    if lower.contains("connection refused") {
        "connection_refused"
    } else if lower.contains("timed out") || lower.contains("timeout") {
        "timeout"
    } else if lower.contains("not found") || lower.contains("no such file") {
        "device_not_found"
    } else if lower.contains("spooler") {
        "spooler_error"
    } else if lower.contains("invalid") {
        "invalid_endpoint"
    } else {
        "transport_error"
    }
}

async fn transmit_with_failover(
    state: &AppState,
    printer: &ResolvedPrinter,
    bytes: Vec<u8>,
) -> Result<(String, String, bool), String> {
    let transport = printer.transport;
    let endpoint = printer.endpoint.clone();
    let payload = bytes.clone();
    let primary_res =
        tokio::task::spawn_blocking(move || dispatch_escpos_bytes(transport, &endpoint, &payload, 3000))
            .await
            .map_err(|e| format!("print task panicked: {e}"))?;

    if primary_res.is_ok() {
        return Ok((printer.id.clone(), printer.endpoint.clone(), false));
    }

    let primary_err = primary_res.err().map(|e| e.to_string()).unwrap_or_default();
    if let Some(ref fb_id) = printer.failover_printer_id {
        let fb_id_owned = fb_id.clone();
        if let Ok(Some(fb)) = state
            .db
            .read(move |conn| resolve_printer_by_id_or_default(conn, Some(&fb_id_owned)))
        {
            let fb_transport = fb.transport;
            let fb_ep = fb.endpoint.clone();
            let fb_res = tokio::task::spawn_blocking(move || {
                dispatch_escpos_bytes(fb_transport, &fb_ep, &bytes, 3000)
            })
            .await;
            if matches!(fb_res, Ok(Ok(()))) {
                return Ok((fb.id, fb.endpoint, true));
            }
        }
    }
    Err(primary_err)
}

pub async fn print_bill_handler(
    State(st): State<AppState>,
    method: Method,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    if method == Method::GET {
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "endpoint": "/api/printers/print-bill",
                "printed": false,
                "ready": true
            })),
        );
    }

    let payload = body.map(|Json(v)| v).unwrap_or_else(|| json!({}));
    let preview = payload
        .get("preview")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let is_reprint = payload
        .get("isReprint")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let is_preliminary = payload
        .get("documentVariant")
        .and_then(|v| v.as_str())
        .is_some_and(|v| v == "preliminary");
    let open_drawer = payload
        .get("openDrawer")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let bill_id = value_id_string(payload.get("billId"));
    let order_id = value_id_string(payload.get("orderId"));
    let requested_printer_id = value_id_string(payload.get("printerId"));
    let inline_printer = resolve_inline_printer_override(&payload);
    let explicit_lines = parse_explicit_lines(&payload);

    let db_res = st.db.read(move |conn| {
        let settings = load_settings_map(conn);
        let mut printer = if let Some(p) = inline_printer {
            Some(p)
        } else {
            resolve_printer_by_id_or_default(conn, requested_printer_id.as_deref())?
        };
        if printer.is_none() && preview {
            printer = Some(ResolvedPrinter {
                id: "preview".to_string(),
                name: "Default 80mm Preview".to_string(),
                transport: PrinterTransportKind::LoopbackDryRun,
                endpoint: "preview".to_string(),
                paper_width: PaperWidth::Mm80,
                raster_mode: false,
                failover_printer_id: None,
            });
        }
        let Some(printer) = printer else {
            return Ok(Err((
                StatusCode::BAD_REQUEST,
                "No default printer configured. Add a printer in Settings.",
                "no_printer_configured",
            )));
        };

        let lines = if let Some(l) = explicit_lines {
            l
        } else {
            match build_bill_lines_from_db(
                conn,
                &settings,
                bill_id.as_deref(),
                order_id.as_deref(),
                printer.paper_width.columns(),
                is_reprint,
                is_preliminary,
            )? {
                Ok(l) => l,
                Err((status, msg)) => {
                    return Ok(Err((status, msg, "invalid_or_missing_document")));
                }
            }
        };

        Ok(Ok((printer, settings, lines)))
    });

    let (printer, settings, lines) = match db_res {
        Ok(Ok(tuple)) => tuple,
        Ok(Err((status, msg, reason))) => {
            return (
                status,
                Json(json!({
                    "ok": false,
                    "success": false,
                    "printed": false,
                    "error": msg,
                    "reason": reason
                })),
            );
        }
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "ok": false,
                    "success": false,
                    "printed": false,
                    "error": e.to_string(),
                    "reason": "database_error"
                })),
            );
        }
    };

    let bytes = encode_lines_for_printer(&lines, &printer, &payload, &settings, open_drawer);
    let bytes_len = bytes.len();

    if preview {
        let preview_text: String = lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "success": true,
                "preview": true,
                "printed": false,
                "columns": printer.paper_width.columns(),
                "printer": { "id": printer.id, "name": printer.name },
                "text": preview_text,
                "escpos_base64": base64::engine::general_purpose::STANDARD.encode(&bytes),
                "bytes_len": bytes_len,
                "warnings": []
            })),
        );
    }

    match transmit_with_failover(&st, &printer, bytes).await {
        Ok((used_id, used_endpoint, failover_used)) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "success": true,
                "printed": true,
                "printer_id": used_id,
                "transport": format!("{:?}", printer.transport),
                "endpoint": used_endpoint,
                "failover_used": failover_used,
                "bytes_len": bytes_len,
                "warnings": []
            })),
        ),
        Err(err_msg) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "ok": false,
                "success": false,
                "printed": false,
                "printer_id": printer.id,
                "transport": format!("{:?}", printer.transport),
                "endpoint": printer.endpoint,
                "bytes_len": bytes_len,
                "error": err_msg,
                "detail": err_msg,
                "reason": classify_print_failure(&err_msg)
            })),
        ),
    }
}

pub async fn print_kot_handler(
    State(st): State<AppState>,
    method: Method,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    if method == Method::GET {
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "endpoint": "/api/printers/print-kot",
                "printed": false,
                "ready": true
            })),
        );
    }

    let payload = body.map(|Json(v)| v).unwrap_or_else(|| json!({}));
    let order_id = value_id_string(payload.get("orderId"));
    let station_name = payload
        .get("stationName")
        .and_then(|v| v.as_str())
        .unwrap_or("Kitchen")
        .to_string();
    let body_items = payload.get("items").and_then(|v| v.as_array()).cloned();
    let requested_printer_id = value_id_string(payload.get("printerId"));
    let inline_printer = resolve_inline_printer_override(&payload);
    let explicit_lines = parse_explicit_lines(&payload);

    let db_res = st.db.read(move |conn| {
        let settings = load_settings_map(conn);
        if settings
            .get("kot_printing_enabled")
            .is_some_and(|v| v == "false" || v == "0")
        {
            return Ok(Err((
                StatusCode::FORBIDDEN,
                "KOT printing is disabled for this business",
                "kot_disabled",
            )));
        }

        let printer = if let Some(p) = inline_printer {
            Some(p)
        } else {
            resolve_printer_by_id_or_default(conn, requested_printer_id.as_deref())?
        };
        let Some(printer) = printer else {
            return Ok(Err((
                StatusCode::BAD_REQUEST,
                "No default printer configured. Add a printer in Settings.",
                "no_printer_configured",
            )));
        };

        let lines = if let Some(l) = explicit_lines {
            l
        } else if let Some(ref oid) = order_id {
            match build_kot_lines_from_db(
                conn,
                &settings,
                oid,
                &station_name,
                body_items.as_deref(),
                printer.paper_width.columns(),
            )? {
                Ok(l) => l,
                Err((status, msg)) => return Ok(Err((status, msg, "order_not_found"))),
            }
        } else {
            return Ok(Err((
                StatusCode::BAD_REQUEST,
                "orderId is required",
                "missing_order_id",
            )));
        };

        Ok(Ok((printer, settings, lines)))
    });

    let (printer, settings, lines) = match db_res {
        Ok(Ok(tuple)) => tuple,
        Ok(Err((status, msg, reason))) => {
            return (
                status,
                Json(json!({
                    "ok": false,
                    "success": false,
                    "printed": false,
                    "error": msg,
                    "reason": reason
                })),
            );
        }
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "ok": false,
                    "success": false,
                    "printed": false,
                    "error": e.to_string(),
                    "reason": "database_error"
                })),
            );
        }
    };

    let bytes = encode_lines_for_printer(&lines, &printer, &payload, &settings, false);
    let bytes_len = bytes.len();

    match transmit_with_failover(&st, &printer, bytes).await {
        Ok((used_id, used_endpoint, failover_used)) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "success": true,
                "printed": true,
                "printer_id": used_id,
                "transport": format!("{:?}", printer.transport),
                "endpoint": used_endpoint,
                "failover_used": failover_used,
                "bytes_len": bytes_len,
                "warnings": []
            })),
        ),
        Err(err_msg) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "ok": false,
                "success": false,
                "printed": false,
                "printer_id": printer.id,
                "transport": format!("{:?}", printer.transport),
                "endpoint": printer.endpoint,
                "bytes_len": bytes_len,
                "error": err_msg,
                "detail": err_msg,
                "reason": classify_print_failure(&err_msg)
            })),
        ),
    }
}
