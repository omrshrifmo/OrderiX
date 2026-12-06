use anyhow::{Context, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImporterSource {
    Foodics,
    Odoo,
    QuickBooks,
    Zoho,
    Loyverse,
    Daftra,
    ExcelUtf8Bom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedItem {
    pub sku: String,
    pub barcode: Option<String>,
    pub name: String,
    pub name_ar: Option<String>,
    pub category: String,
    pub price_minor: i64,
    pub cost_minor: i64,
    pub stock_micro: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportReport {
    pub source: ImporterSource,
    pub dry_run: bool,
    pub total_rows: usize,
    pub valid_rows: usize,
    pub skipped_rows: usize,
    pub errors: Vec<String>,
    pub preview: Vec<ImportedItem>,
}

/// Normalizes Arabic-Indic (`٠..٩`) and Eastern Arabic (`۰..۹`) digits and decimal separators.
pub fn normalize_localized_number(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        match ch {
            '٠'..='٩' => {
                let d = (ch as u32) - ('٠' as u32);
                if let Some(c) = char::from_digit(d, 10) {
                    out.push(c);
                }
            }
            '۰'..='۹' => {
                let d = (ch as u32) - ('۰' as u32);
                if let Some(c) = char::from_digit(d, 10) {
                    out.push(c);
                }
            }
            '٫' => out.push('.'),
            '٬' | ',' => {}
            _ => out.push(ch),
        }
    }
    out
}

fn parse_minor(raw: &str) -> Result<i64> {
    let norm = normalize_localized_number(raw);
    if norm.is_empty() {
        return Ok(0);
    }
    let val: f64 = norm
        .parse()
        .with_context(|| format!("invalid numeric value: '{raw}'"))?;
    anyhow::ensure!(val.is_finite() && val >= 0.0, "negative/non-finite price");
    Ok((val * 100.0).round() as i64)
}

fn parse_micro(raw: &str) -> Result<i64> {
    let norm = normalize_localized_number(raw);
    if norm.is_empty() {
        return Ok(0);
    }
    let val: f64 = norm
        .parse()
        .with_context(|| format!("invalid stock quantity: '{raw}'"))?;
    anyhow::ensure!(val.is_finite(), "non-finite stock quantity");
    Ok((val * 1_000_000.0).round() as i64)
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    chars.next();
                    current.push('"');
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                fields.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(c),
        }
    }
    fields.push(current.trim().to_string());
    fields
}

fn find_col(headers: &[String], candidates: &[&str]) -> Option<usize> {
    for (idx, h) in headers.iter().enumerate() {
        let lower = h.trim().to_lowercase();
        if candidates.iter().any(|c| lower == *c || lower.contains(c)) {
            return Some(idx);
        }
    }
    None
}

pub fn parse_competitor_csv(source: ImporterSource, raw_csv: &str) -> ImportReport {
    let stripped = raw_csv.strip_prefix('\u{feff}').unwrap_or(raw_csv);
    let mut lines = stripped.lines().map(str::trim).filter(|l| !l.is_empty());

    let Some(header_line) = lines.next() else {
        return ImportReport {
            source,
            dry_run: true,
            total_rows: 0,
            valid_rows: 0,
            skipped_rows: 0,
            errors: vec!["empty CSV input".to_string()],
            preview: Vec::new(),
        };
    };

    let headers = split_csv_line(header_line);
    let name_col = find_col(&headers, &["name", "product", "item", "الاسم", "اسم المنتج"]);
    let name_ar_col = find_col(&headers, &["name_ar", "arabic", "الاسم بالعربي"]);
    let sku_col = find_col(&headers, &["sku", "default_code", "code", "كود"]);
    let barcode_col = find_col(&headers, &["barcode", "ean", "الباركود"]);
    let cat_col = find_col(&headers, &["category", "categ_id", "التصنيف"]);
    let price_col = find_col(&headers, &["price", "list_price", "السعر"]);
    let cost_col = find_col(&headers, &["cost", "standard_price", "التكلفة"]);
    let stock_col = find_col(&headers, &["stock", "qty", "quantity", "الكمية"]);

    let mut total_rows = 0usize;
    let mut skipped_rows = 0usize;
    let mut errors = Vec::new();
    let mut preview = Vec::new();

    for (idx, line) in lines.enumerate() {
        total_rows += 1;
        let cols = split_csv_line(line);
        let get = |c: Option<usize>| -> String {
            c.and_then(|i| cols.get(i)).cloned().unwrap_or_default()
        };

        let name = get(name_col);
        if name.is_empty() {
            skipped_rows += 1;
            errors.push(format!("row {}: missing item name", idx + 2));
            continue;
        }

        let price_minor = match parse_minor(&get(price_col)) {
            Ok(v) => v,
            Err(e) => {
                skipped_rows += 1;
                errors.push(format!("row {}: {e}", idx + 2));
                continue;
            }
        };
        let cost_minor = match parse_minor(&get(cost_col)) {
            Ok(v) => v,
            Err(e) => {
                skipped_rows += 1;
                errors.push(format!("row {}: {e}", idx + 2));
                continue;
            }
        };
        let stock_micro = match parse_micro(&get(stock_col)) {
            Ok(v) => v,
            Err(e) => {
                skipped_rows += 1;
                errors.push(format!("row {}: {e}", idx + 2));
                continue;
            }
        };

        let sku = {
            let s = get(sku_col);
            if s.is_empty() {
                format!("{:?}-{}", source, idx + 1).to_uppercase()
            } else {
                s
            }
        };
        let barcode = {
            let b = get(barcode_col);
            if b.is_empty() { None } else { Some(b) }
        };
        let name_ar = {
            let a = get(name_ar_col);
            if a.is_empty() { None } else { Some(a) }
        };
        let category = {
            let c = get(cat_col);
            if c.is_empty() {
                "General".to_string()
            } else {
                c
            }
        };

        preview.push(ImportedItem {
            sku,
            barcode,
            name,
            name_ar,
            category,
            price_minor,
            cost_minor,
            stock_micro,
        });
    }

    ImportReport {
        source,
        dry_run: true,
        total_rows,
        valid_rows: preview.len(),
        skipped_rows,
        errors,
        preview,
    }
}

/// Imports validated competitor catalog rows atomically into SQLite (rolls back on any error).
pub fn execute_competitor_import(
    conn: &mut Connection,
    source: ImporterSource,
    raw_csv: &str,
    dry_run: bool,
) -> Result<ImportReport> {
    let mut report = parse_competitor_csv(source, raw_csv);
    report.dry_run = dry_run;
    if dry_run || report.preview.is_empty() {
        return Ok(report);
    }

    let tx = conn.transaction()?;
    for item in &report.preview {
        let cat_id = format!("cat-{}", item.category.to_lowercase().replace(' ', "-"));
        tx.execute(
            "INSERT OR IGNORE INTO categories (id, name, sort_order) VALUES (?1, ?2, 0)",
            rusqlite::params![cat_id, item.category],
        )?;
        let prod_id = Uuid::new_v4().to_string();
        let price_real = item.price_minor as f64 / 100.0;
        let cost_real = item.cost_minor as f64 / 100.0;
        let stock_real = item.stock_micro as f64 / 1_000_000.0;
        tx.execute(
            "INSERT INTO products (id, category_id, name, name_ar, sku, barcode, price, cost, track_inventory, stock_quantity)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9)",
            rusqlite::params![
                prod_id,
                cat_id,
                item.name,
                item.name_ar,
                item.sku,
                item.barcode,
                price_real,
                cost_real,
                stock_real
            ],
        )?;
    }
    tx.commit()?;
    Ok(report)
}

fn json_str_field(obj: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> String {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            if let Some(s) = v.as_str() {
                return s.trim().to_string();
            }
            if let Some(n) = v.as_f64() {
                return n.to_string();
            }
        }
    }
    String::new()
}

/// Parses rival JSON catalog arrays (Odoo, QuickBooks, Zoho, Foodics, Loyverse, Daftra).
pub fn parse_competitor_json(source: ImporterSource, raw_json: &str) -> ImportReport {
    let trimmed = raw_json.trim_start_matches('\u{feff}').trim();
    let parsed: Result<Vec<serde_json::Value>, _> = serde_json::from_str(trimmed);
    let Ok(rows) = parsed else {
        return ImportReport {
            source,
            dry_run: true,
            total_rows: 0,
            valid_rows: 0,
            skipped_rows: 0,
            errors: vec!["invalid JSON array input".to_string()],
            preview: Vec::new(),
        };
    };

    let mut preview = Vec::new();
    let mut errors = Vec::new();
    let mut skipped_rows = 0usize;
    let total_rows = rows.len();

    for (idx, row) in rows.iter().enumerate() {
        let Some(obj) = row.as_object() else {
            skipped_rows += 1;
            errors.push(format!("row {}: expected JSON object", idx + 1));
            continue;
        };
        let name = json_str_field(obj, &["name", "Name", "item_name", "product_name", "الاسم"]);
        if name.is_empty() {
            skipped_rows += 1;
            errors.push(format!("row {}: missing item name", idx + 1));
            continue;
        }
        let price_minor = match parse_minor(&json_str_field(
            obj,
            &["price", "UnitPrice", "rate", "list_price", "السعر"],
        )) {
            Ok(v) => v,
            Err(e) => {
                skipped_rows += 1;
                errors.push(format!("row {}: {e}", idx + 1));
                continue;
            }
        };
        let cost_minor = parse_minor(&json_str_field(
            obj,
            &["cost", "PurchaseCost", "standard_price", "التكلفة"],
        ))
        .unwrap_or(0);
        let stock_micro = parse_micro(&json_str_field(
            obj,
            &["stock", "qty", "QtyOnHand", "quantity", "الكمية"],
        ))
        .unwrap_or(0);
        let sku_raw = json_str_field(obj, &["sku", "Sku", "default_code", "code"]);
        let sku = if sku_raw.is_empty() {
            format!("{:?}-{}", source, idx + 1).to_uppercase()
        } else {
            sku_raw
        };
        let barcode_raw = json_str_field(obj, &["barcode", "ean"]);
        let name_ar_raw = json_str_field(obj, &["name_ar", "arabic_name"]);
        let cat_raw = json_str_field(obj, &["category", "Type", "categ_id"]);
        preview.push(ImportedItem {
            sku,
            barcode: if barcode_raw.is_empty() {
                None
            } else {
                Some(barcode_raw)
            },
            name,
            name_ar: if name_ar_raw.is_empty() {
                None
            } else {
                Some(name_ar_raw)
            },
            category: if cat_raw.is_empty() {
                "General".to_string()
            } else {
                cat_raw
            },
            price_minor,
            cost_minor,
            stock_micro,
        });
    }

    ImportReport {
        source,
        dry_run: true,
        total_rows,
        valid_rows: preview.len(),
        skipped_rows,
        errors,
        preview,
    }
}

/// Auto-detects JSON vs CSV rival catalog payload and executes atomic import.
pub fn execute_competitor_import_auto(
    conn: &mut Connection,
    source: ImporterSource,
    raw_payload: &str,
    dry_run: bool,
) -> Result<ImportReport> {
    let trimmed = raw_payload.trim_start_matches('\u{feff}').trim();
    if trimmed.starts_with('[') {
        let mut report = parse_competitor_json(source, trimmed);
        report.dry_run = dry_run;
        if dry_run || report.preview.is_empty() {
            return Ok(report);
        }
        let tx = conn.transaction()?;
        for item in &report.preview {
            let cat_id = format!("cat-{}", item.category.to_lowercase().replace(' ', "-"));
            tx.execute(
                "INSERT OR IGNORE INTO categories (id, name, sort_order) VALUES (?1, ?2, 0)",
                rusqlite::params![cat_id, item.category],
            )?;
            let prod_id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO products (id, category_id, name, name_ar, sku, barcode, price, cost, track_inventory, stock_quantity)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9)",
                rusqlite::params![
                    prod_id,
                    cat_id,
                    item.name,
                    item.name_ar,
                    item.sku,
                    item.barcode,
                    item.price_minor as f64 / 100.0,
                    item.cost_minor as f64 / 100.0,
                    item.stock_micro as f64 / 1_000_000.0,
                ],
            )?;
        }
        tx.commit()?;
        return Ok(report);
    }
    execute_competitor_import(conn, source, raw_payload, dry_run)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoaAccountRow {
    pub account_id: String,
    pub parent_id: Option<String>,
    pub name_en: String,
    pub name_ar: String,
    pub account_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoaImportReport {
    pub source: ImporterSource,
    pub dry_run: bool,
    pub imported_count: usize,
    pub preview: Vec<CoaAccountRow>,
}

/// Parses rival Chart of Accounts (CoA) from CSV or JSON (QuickBooks, Zoho, Odoo, Daftra).
pub fn parse_coa_csv_or_json(
    source: ImporterSource,
    raw_payload: &str,
) -> Result<Vec<CoaAccountRow>> {
    let trimmed = raw_payload.trim_start_matches('\u{feff}').trim();
    if trimmed.starts_with('[') {
        let rows: Vec<serde_json::Value> = serde_json::from_str(trimmed)?;
        let mut out = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let Some(obj) = r.as_object() else { continue };
            let account_id = {
                let id = json_str_field(obj, &["account_id", "code", "AccountNumber", "AcctNum"]);
                if id.is_empty() {
                    format!("ACC-{}", 1000 + i)
                } else {
                    id
                }
            };
            let name_en = json_str_field(obj, &["name_en", "name", "Name", "AccountName"]);
            if name_en.is_empty() {
                continue;
            }
            let name_ar = {
                let ar = json_str_field(obj, &["name_ar"]);
                if ar.is_empty() { name_en.clone() } else { ar }
            };
            let account_type = {
                let t = json_str_field(obj, &["account_type", "AccountType", "type"]);
                if t.is_empty() {
                    "ASSET".to_string()
                } else {
                    t.to_uppercase()
                }
            };
            let parent = json_str_field(obj, &["parent_id"]);
            out.push(CoaAccountRow {
                account_id,
                parent_id: if parent.is_empty() {
                    None
                } else {
                    Some(parent)
                },
                name_en,
                name_ar,
                account_type,
            });
        }
        return Ok(out);
    }

    let mut lines = trimmed.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(header_line) = lines.next() else {
        return Ok(Vec::new());
    };
    let headers = split_csv_line(header_line);
    let id_col = find_col(&headers, &["account_id", "code", "acctnum", "number"]);
    let name_col = find_col(&headers, &["name_en", "name", "account"]);
    let name_ar_col = find_col(&headers, &["name_ar", "arabic"]);
    let type_col = find_col(&headers, &["account_type", "type"]);

    let mut out = Vec::new();
    for (i, line) in lines.enumerate() {
        let cols = split_csv_line(line);
        let get = |c: Option<usize>| c.and_then(|idx| cols.get(idx)).cloned().unwrap_or_default();
        let name_en = get(name_col);
        if name_en.is_empty() {
            continue;
        }
        let account_id = {
            let id = get(id_col);
            if id.is_empty() {
                format!("ACC-{}", 1000 + i)
            } else {
                id
            }
        };
        let name_ar = {
            let ar = get(name_ar_col);
            if ar.is_empty() { name_en.clone() } else { ar }
        };
        let account_type = {
            let t = get(type_col);
            if t.is_empty() {
                "ASSET".to_string()
            } else {
                t.to_uppercase()
            }
        };
        out.push(CoaAccountRow {
            account_id,
            parent_id: None,
            name_en,
            name_ar,
            account_type,
        });
    }
    let _ = source;
    Ok(out)
}

/// Executes 1-click Chart of Accounts (CoA) import into `accounts`.
pub fn execute_coa_import(
    conn: &mut Connection,
    source: ImporterSource,
    raw_payload: &str,
    dry_run: bool,
) -> Result<CoaImportReport> {
    let rows = parse_coa_csv_or_json(source, raw_payload)?;
    if !dry_run && !rows.is_empty() {
        let tx = conn.transaction()?;
        for row in &rows {
            tx.execute(
                "INSERT OR IGNORE INTO accounts (account_id, parent_id, name_en, name_ar, human_label_en, human_label_ar, account_type, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?3, ?4, ?5, 1)",
                rusqlite::params![
                    row.account_id,
                    row.parent_id,
                    row.name_en,
                    row.name_ar,
                    row.account_type
                ],
            )?;
        }
        tx.commit()?;
    }
    Ok(CoaImportReport {
        source,
        dry_run,
        imported_count: rows.len(),
        preview: rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rival_json_and_csv_catalog_and_coa_importers() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::schema::init_schema(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS accounts (
                account_id TEXT PRIMARY KEY,
                parent_id TEXT,
                name_en TEXT NOT NULL,
                name_ar TEXT NOT NULL,
                human_label_en TEXT NOT NULL,
                human_label_ar TEXT NOT NULL,
                account_type TEXT NOT NULL,
                is_active INTEGER NOT NULL DEFAULT 1
            );",
        )
        .unwrap();

        // QuickBooks JSON catalog import
        let qb_json = r#"[{"Name":"Cold Brew","Sku":"QB-CB","UnitPrice":85.5,"QtyOnHand":20,"Type":"Coffee"}]"#;
        let qb_rep =
            execute_competitor_import_auto(&mut conn, ImporterSource::QuickBooks, qb_json, false)
                .unwrap();
        assert_eq!(qb_rep.valid_rows, 1);
        assert_eq!(qb_rep.preview[0].price_minor, 8550);

        // Zoho CSV catalog import
        let zoho_csv = "name,sku,price,cost,stock,category\nMatcha Latte,ZH-MT,110,40,15,Tea\n";
        let zoho_rep =
            execute_competitor_import_auto(&mut conn, ImporterSource::Zoho, zoho_csv, false)
                .unwrap();
        assert_eq!(zoho_rep.valid_rows, 1);

        // QuickBooks/Zoho/Odoo/Daftra CoA import (CSV + JSON)
        let coa_csv = "code,name,name_ar,type\n1010,Cash on Hand,النقدية بالصندوق,ASSET\n4010,Food Sales,مبيعات الطعام,REVENUE\n";
        let coa_rep =
            execute_coa_import(&mut conn, ImporterSource::QuickBooks, coa_csv, false).unwrap();
        assert_eq!(coa_rep.imported_count, 2);

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }
}
