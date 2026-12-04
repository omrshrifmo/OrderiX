use anyhow::{Context, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImporterSource {
    Foodics,
    Odoo,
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
