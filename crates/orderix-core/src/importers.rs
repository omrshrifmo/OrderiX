use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImporterSource {
    Foodics,
    Odoo,
    #[serde(alias = "erpnext")]
    ErpNext,
    Square,
    Toast,
    #[serde(alias = "quickbooks")]
    QuickBooks,
    Zoho,
    Loyverse,
    Daftra,
    #[serde(alias = "excel", alias = "csv")]
    ExcelUtf8Bom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportKind {
    Catalog,
    #[serde(alias = "bom")]
    Recipes,
    Customers,
    Suppliers,
    Coa,
    OpeningBalances,
    #[serde(alias = "orders")]
    HistoricalOrders,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackRecord {
    pub table: String,
    pub pk_col: String,
    pub pk_val: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportBatchSummary {
    pub batch_id: String,
    pub source: String,
    pub kind: String,
    pub status: String,
    pub row_count: usize,
    pub created_at_ms: i64,
    pub rolled_back_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackReport {
    pub batch_id: String,
    pub deleted_records: usize,
    pub status: String,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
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
            batch_id: None,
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
        batch_id: None,
    }
}

/// Ensures the migration import batch tracking table exists.
pub fn ensure_migration_batch_table(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS migration_import_batches (
            batch_id TEXT PRIMARY KEY,
            source TEXT NOT NULL,
            kind TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'committed',
            inserted_records_json TEXT NOT NULL,
            row_count INTEGER NOT NULL DEFAULT 0,
            created_at_ms INTEGER NOT NULL,
            rolled_back_at_ms INTEGER
        );",
    )?;
    Ok(())
}

fn record_import_batch(
    tx: &rusqlite::Transaction<'_>,
    source: ImporterSource,
    kind: ImportKind,
    records: &[RollbackRecord],
    row_count: usize,
) -> Result<String> {
    let batch_id = format!("mig-{}", Uuid::new_v4());
    let now_ms = chrono::Utc::now().timestamp_millis();
    let json = serde_json::to_string(records)?;
    let source_str = serde_json::to_value(source)?
        .as_str()
        .unwrap_or("unknown")
        .to_string();
    let kind_str = serde_json::to_value(kind)?
        .as_str()
        .unwrap_or("unknown")
        .to_string();
    tx.execute(
        "INSERT INTO migration_import_batches
         (batch_id, source, kind, status, inserted_records_json, row_count, created_at_ms)
         VALUES (?1, ?2, ?3, 'committed', ?4, ?5, ?6)",
        rusqlite::params![
            batch_id,
            source_str,
            kind_str,
            json,
            row_count as i64,
            now_ms
        ],
    )?;
    Ok(batch_id)
}

fn commit_catalog_items(
    conn: &mut Connection,
    source: ImporterSource,
    report: &mut ImportReport,
) -> Result<()> {
    ensure_migration_batch_table(conn)?;
    let tx = conn.transaction()?;
    let mut rollback_records = Vec::new();
    for item in &report.preview {
        let cat_id = format!("cat-{}", item.category.to_lowercase().replace(' ', "-"));
        let cat_inserted = tx.execute(
            "INSERT OR IGNORE INTO categories (id, name, sort_order) VALUES (?1, ?2, 0)",
            rusqlite::params![cat_id, item.category],
        )?;
        if cat_inserted > 0 {
            rollback_records.push(RollbackRecord {
                table: "categories".to_string(),
                pk_col: "id".to_string(),
                pk_val: cat_id.clone(),
            });
        }
        let prod_id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO products (id, category_id, name, name_ar, sku, barcode, price_minor, cost_minor, track_inventory, quantity_micro)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9)",
            rusqlite::params![
                prod_id,
                cat_id,
                item.name,
                item.name_ar,
                item.sku,
                item.barcode,
                item.price_minor,
                item.cost_minor,
                item.stock_micro
            ],
        )?;
        rollback_records.push(RollbackRecord {
            table: "products".to_string(),
            pk_col: "id".to_string(),
            pk_val: prod_id,
        });
    }
    let batch_id = record_import_batch(
        &tx,
        source,
        ImportKind::Catalog,
        &rollback_records,
        report.preview.len(),
    )?;
    tx.commit()?;
    report.batch_id = Some(batch_id);
    Ok(())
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
    commit_catalog_items(conn, source, &mut report)?;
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
            batch_id: None,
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
        batch_id: None,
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
        commit_catalog_items(conn, source, &mut report)?;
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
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
    let mut batch_id = None;
    if !dry_run && !rows.is_empty() {
        ensure_migration_batch_table(conn)?;
        let tx = conn.transaction()?;
        let mut rollback_records = Vec::new();
        for row in &rows {
            let inserted = tx.execute(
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
            if inserted > 0 {
                rollback_records.push(RollbackRecord {
                    table: "accounts".to_string(),
                    pk_col: "account_id".to_string(),
                    pk_val: row.account_id.clone(),
                });
            }
        }
        batch_id = Some(record_import_batch(
            &tx,
            source,
            ImportKind::Coa,
            &rollback_records,
            rows.len(),
        )?);
        tx.commit()?;
    }
    Ok(CoaImportReport {
        source,
        dry_run,
        imported_count: rows.len(),
        preview: rows,
        batch_id,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedRecipeRow {
    pub product_sku: String,
    pub ingredient_sku: String,
    pub ingredient_name: String,
    pub unit: String,
    pub net_quantity: f64,
    pub waste_pct: f64,
    pub yield_portions: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecipesImportReport {
    pub source: ImporterSource,
    pub dry_run: bool,
    pub total_rows: usize,
    pub valid_rows: usize,
    pub skipped_rows: usize,
    pub errors: Vec<String>,
    pub preview: Vec<ImportedRecipeRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedCustomerRow {
    pub name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub loyalty_points: i64,
    pub wallet_balance: f64,
    pub tier: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomersImportReport {
    pub source: ImporterSource,
    pub dry_run: bool,
    pub total_rows: usize,
    pub valid_rows: usize,
    pub skipped_rows: usize,
    pub errors: Vec<String>,
    pub preview: Vec<ImportedCustomerRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedSupplierRow {
    pub name: String,
    pub contact_person: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub category: Option<String>,
    pub payment_terms: String,
    pub lead_time_days: i64,
    pub balance_due: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuppliersImportReport {
    pub source: ImporterSource,
    pub dry_run: bool,
    pub total_rows: usize,
    pub valid_rows: usize,
    pub skipped_rows: usize,
    pub errors: Vec<String>,
    pub preview: Vec<ImportedSupplierRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedOpeningBalanceRow {
    pub account_id: String,
    pub account_name: String,
    pub debit_minor: i64,
    pub credit_minor: i64,
    pub memo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpeningBalancesImportReport {
    pub source: ImporterSource,
    pub dry_run: bool,
    pub total_rows: usize,
    pub valid_rows: usize,
    pub skipped_rows: usize,
    pub total_debit_minor: i64,
    pub total_credit_minor: i64,
    pub balanced: bool,
    pub errors: Vec<String>,
    pub preview: Vec<ImportedOpeningBalanceRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
}

fn parse_rows_to_maps(
    raw_payload: &str,
) -> Result<Vec<serde_json::Map<String, serde_json::Value>>> {
    let trimmed = raw_payload.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if trimmed.starts_with('[') {
        let vals: Vec<serde_json::Value> = serde_json::from_str(trimmed)?;
        let mut out = Vec::with_capacity(vals.len());
        for v in vals {
            if let Some(obj) = v.as_object() {
                out.push(obj.clone());
            }
        }
        return Ok(out);
    }
    let mut lines = trimmed.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(header_line) = lines.next() else {
        return Ok(Vec::new());
    };
    let headers: Vec<String> = split_csv_line(header_line)
        .into_iter()
        .map(|h| h.trim().to_lowercase())
        .collect();
    let mut out = Vec::new();
    for line in lines {
        let cols = split_csv_line(line);
        let mut map = serde_json::Map::new();
        for (i, h) in headers.iter().enumerate() {
            let val = cols.get(i).cloned().unwrap_or_default();
            map.insert(h.clone(), serde_json::Value::String(val));
        }
        out.push(map);
    }
    Ok(out)
}

fn parse_f64_field(raw: &str, default: f64) -> Result<f64> {
    let norm = normalize_localized_number(raw);
    if norm.is_empty() {
        return Ok(default);
    }
    let val: f64 = norm
        .parse()
        .with_context(|| format!("invalid float value: '{raw}'"))?;
    anyhow::ensure!(val.is_finite(), "non-finite float value");
    Ok(val)
}

fn digits_only(raw: &str) -> String {
    normalize_localized_number(raw)
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect()
}

/// Imports recipes/BOM lines linking catalog products to inventory ingredients.
pub fn execute_recipes_import(
    conn: &mut Connection,
    source: ImporterSource,
    raw_payload: &str,
    dry_run: bool,
) -> Result<RecipesImportReport> {
    let rows = parse_rows_to_maps(raw_payload)?;
    let total_rows = rows.len();
    let mut preview = Vec::new();
    let mut errors = Vec::new();
    let mut skipped_rows = 0usize;

    for (idx, obj) in rows.iter().enumerate() {
        let product_sku = json_str_field(
            obj,
            &[
                "product_sku",
                "product_code",
                "sku",
                "product",
                "product_name",
            ],
        );
        let ingredient_name = json_str_field(
            obj,
            &[
                "ingredient_name",
                "ingredient",
                "component_name",
                "material",
                "item",
            ],
        );
        let ingredient_sku = {
            let s = json_str_field(obj, &["ingredient_sku", "component_sku", "ingredient_code"]);
            if s.is_empty() {
                format!("ING-{}", ingredient_name.to_uppercase().replace(' ', "-"))
            } else {
                s
            }
        };
        if product_sku.is_empty() || ingredient_name.is_empty() {
            skipped_rows += 1;
            errors.push(format!(
                "row {}: product_sku and ingredient_name are required",
                idx + 1
            ));
            continue;
        }
        let net_quantity = match parse_f64_field(
            &json_str_field(obj, &["quantity", "net_quantity", "qty"]),
            0.0,
        ) {
            Ok(v) if v > 0.0 => v,
            _ => {
                skipped_rows += 1;
                errors.push(format!("row {}: quantity must be > 0", idx + 1));
                continue;
            }
        };
        let waste_pct = parse_f64_field(&json_str_field(obj, &["waste_pct", "waste"]), 0.0)
            .unwrap_or(0.0)
            .clamp(0.0, 99.0);
        let yield_portions =
            parse_f64_field(&json_str_field(obj, &["yield_portions", "yield"]), 1.0)
                .unwrap_or(1.0)
                .max(0.01);
        let unit = {
            let u = json_str_field(obj, &["unit", "uom"]);
            if u.is_empty() { "g".to_string() } else { u }
        };

        // Verify referenced product exists in catalog
        let prod_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM products WHERE sku = ?1 OR name = ?1)",
                rusqlite::params![product_sku],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if !prod_exists {
            skipped_rows += 1;
            errors.push(format!(
                "row {}: product '{}' not found in catalog",
                idx + 1,
                product_sku
            ));
            continue;
        }

        preview.push(ImportedRecipeRow {
            product_sku,
            ingredient_sku,
            ingredient_name,
            unit,
            net_quantity,
            waste_pct,
            yield_portions,
        });
    }

    let mut batch_id = None;
    if !dry_run && !preview.is_empty() {
        ensure_migration_batch_table(conn)?;
        let tx = conn.transaction()?;
        let mut rollback_records = Vec::new();
        for row in &preview {
            let product_id: String = tx.query_row(
                "SELECT id FROM products WHERE sku = ?1 OR name = ?1 LIMIT 1",
                rusqlite::params![row.product_sku],
                |r| r.get(0),
            )?;
            let bom_id: String = match tx.query_row(
                "SELECT id FROM bom_headers WHERE product_id = ?1",
                rusqlite::params![product_id],
                |r| r.get(0),
            ) {
                Ok(id) => id,
                Err(_) => {
                    let id = format!("bom-{}", Uuid::new_v4());
                    tx.execute(
                        "INSERT INTO bom_headers (id, product_id, yield_portions) VALUES (?1, ?2, ?3)",
                        rusqlite::params![id, product_id, row.yield_portions],
                    )?;
                    rollback_records.push(RollbackRecord {
                        table: "bom_headers".to_string(),
                        pk_col: "id".to_string(),
                        pk_val: id.clone(),
                    });
                    id
                }
            };

            let inv_id: String = match tx.query_row(
                "SELECT id FROM inventory_items WHERE sku = ?1 OR name = ?2 LIMIT 1",
                rusqlite::params![row.ingredient_sku, row.ingredient_name],
                |r| r.get(0),
            ) {
                Ok(id) => id,
                Err(_) => {
                    let id = format!("inv-{}", Uuid::new_v4());
                    tx.execute(
                        "INSERT INTO inventory_items (id, name, sku, unit) VALUES (?1, ?2, ?3, ?4)",
                        rusqlite::params![id, row.ingredient_name, row.ingredient_sku, row.unit],
                    )?;
                    rollback_records.push(RollbackRecord {
                        table: "inventory_items".to_string(),
                        pk_col: "id".to_string(),
                        pk_val: id.clone(),
                    });
                    id
                }
            };

            let comp_id = format!("bomc-{}", Uuid::new_v4());
            let gross_qty = row.net_quantity * (1.0 + row.waste_pct / 100.0);
            tx.execute(
                "INSERT INTO bom_components (id, bom_id, target_type, target_id, component_name, unit, net_quantity, waste_pct, gross_quantity)
                 VALUES (?1, ?2, 'inventory', ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    comp_id,
                    bom_id,
                    inv_id,
                    row.ingredient_name,
                    row.unit,
                    row.net_quantity,
                    row.waste_pct,
                    gross_qty
                ],
            )?;
            rollback_records.push(RollbackRecord {
                table: "bom_components".to_string(),
                pk_col: "id".to_string(),
                pk_val: comp_id,
            });
        }
        batch_id = Some(record_import_batch(
            &tx,
            source,
            ImportKind::Recipes,
            &rollback_records,
            preview.len(),
        )?);
        tx.commit()?;
    }

    Ok(RecipesImportReport {
        source,
        dry_run,
        total_rows,
        valid_rows: preview.len(),
        skipped_rows,
        errors,
        preview,
        batch_id,
    })
}

/// Imports customers (CRM, loyalty points, wallet balance) with dry-run & rollback.
pub fn execute_customers_import(
    conn: &mut Connection,
    source: ImporterSource,
    raw_payload: &str,
    dry_run: bool,
) -> Result<CustomersImportReport> {
    let rows = parse_rows_to_maps(raw_payload)?;
    let total_rows = rows.len();
    let mut preview = Vec::new();
    let mut errors = Vec::new();
    let mut skipped_rows = 0usize;

    for (idx, obj) in rows.iter().enumerate() {
        let name = json_str_field(obj, &["name", "customer_name", "full_name", "الاسم"]);
        if name.is_empty() {
            skipped_rows += 1;
            errors.push(format!("row {}: missing customer name", idx + 1));
            continue;
        }
        let phone = {
            let p = json_str_field(obj, &["phone", "mobile", "phone_number", "الهاتف"]);
            if p.is_empty() { None } else { Some(p) }
        };
        let email = {
            let e = json_str_field(obj, &["email", "mail"]);
            if e.is_empty() { None } else { Some(e) }
        };
        let loyalty_points =
            parse_f64_field(&json_str_field(obj, &["loyalty_points", "points"]), 0.0)
                .unwrap_or(0.0)
                .max(0.0) as i64;
        let wallet_balance = parse_f64_field(
            &json_str_field(obj, &["wallet_balance", "balance", "credit"]),
            0.0,
        )
        .unwrap_or(0.0)
        .max(0.0);
        let tier = {
            let t = json_str_field(obj, &["tier", "loyalty_tier"]);
            if t.is_empty() {
                "bronze".to_string()
            } else {
                t.to_lowercase()
            }
        };
        preview.push(ImportedCustomerRow {
            name,
            phone,
            email,
            loyalty_points,
            wallet_balance,
            tier,
        });
    }

    let mut batch_id = None;
    if !dry_run && !preview.is_empty() {
        ensure_migration_batch_table(conn)?;
        let tx = conn.transaction()?;
        let mut rollback_records = Vec::new();
        for row in &preview {
            let id = format!("cust-{}", Uuid::new_v4());
            let phone_digits = row.phone.as_deref().map(digits_only);
            tx.execute(
                "INSERT INTO customers (id, name, phone, phone_digits, email, loyalty_points, wallet_balance, tier, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1)",
                rusqlite::params![
                    id,
                    row.name,
                    row.phone,
                    phone_digits,
                    row.email,
                    row.loyalty_points,
                    row.wallet_balance,
                    row.tier
                ],
            )?;
            rollback_records.push(RollbackRecord {
                table: "customers".to_string(),
                pk_col: "id".to_string(),
                pk_val: id,
            });
        }
        batch_id = Some(record_import_batch(
            &tx,
            source,
            ImportKind::Customers,
            &rollback_records,
            preview.len(),
        )?);
        tx.commit()?;
    }

    Ok(CustomersImportReport {
        source,
        dry_run,
        total_rows,
        valid_rows: preview.len(),
        skipped_rows,
        errors,
        preview,
        batch_id,
    })
}

/// Imports suppliers & opening AP balances with dry-run & rollback.
pub fn execute_suppliers_import(
    conn: &mut Connection,
    source: ImporterSource,
    raw_payload: &str,
    dry_run: bool,
) -> Result<SuppliersImportReport> {
    let rows = parse_rows_to_maps(raw_payload)?;
    let total_rows = rows.len();
    let mut preview = Vec::new();
    let mut errors = Vec::new();
    let mut skipped_rows = 0usize;

    for (idx, obj) in rows.iter().enumerate() {
        let name = json_str_field(obj, &["name", "supplier_name", "vendor", "company_name"]);
        if name.is_empty() {
            skipped_rows += 1;
            errors.push(format!("row {}: missing supplier name", idx + 1));
            continue;
        }
        let contact_person = {
            let c = json_str_field(obj, &["contact_person", "contact"]);
            if c.is_empty() { None } else { Some(c) }
        };
        let phone = {
            let p = json_str_field(obj, &["phone", "mobile"]);
            if p.is_empty() { None } else { Some(p) }
        };
        let email = {
            let e = json_str_field(obj, &["email"]);
            if e.is_empty() { None } else { Some(e) }
        };
        let category = {
            let c = json_str_field(obj, &["category"]);
            if c.is_empty() { None } else { Some(c) }
        };
        let payment_terms = {
            let t = json_str_field(obj, &["payment_terms", "terms"]);
            if t.is_empty() { "COD".to_string() } else { t }
        };
        let lead_time_days =
            parse_f64_field(&json_str_field(obj, &["lead_time_days", "lead_time"]), 1.0)
                .unwrap_or(1.0)
                .max(0.0) as i64;
        let balance_due = parse_f64_field(
            &json_str_field(obj, &["balance_due", "opening_balance", "balance"]),
            0.0,
        )
        .unwrap_or(0.0);

        preview.push(ImportedSupplierRow {
            name,
            contact_person,
            phone,
            email,
            category,
            payment_terms,
            lead_time_days,
            balance_due,
        });
    }

    let mut batch_id = None;
    if !dry_run && !preview.is_empty() {
        ensure_migration_batch_table(conn)?;
        let tx = conn.transaction()?;
        let mut rollback_records = Vec::new();
        for row in &preview {
            let id = format!("sup-{}", Uuid::new_v4());
            tx.execute(
                "INSERT INTO suppliers (id, name, contact_person, phone, email, category, payment_terms, lead_time_days, balance_due, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1)",
                rusqlite::params![
                    id,
                    row.name,
                    row.contact_person,
                    row.phone,
                    row.email,
                    row.category,
                    row.payment_terms,
                    row.lead_time_days,
                    row.balance_due
                ],
            )?;
            rollback_records.push(RollbackRecord {
                table: "suppliers".to_string(),
                pk_col: "id".to_string(),
                pk_val: id,
            });
        }
        batch_id = Some(record_import_batch(
            &tx,
            source,
            ImportKind::Suppliers,
            &rollback_records,
            preview.len(),
        )?);
        tx.commit()?;
    }

    Ok(SuppliersImportReport {
        source,
        dry_run,
        total_rows,
        valid_rows: preview.len(),
        skipped_rows,
        errors,
        preview,
        batch_id,
    })
}

/// Imports balanced opening trial-balance journal entries with strict debit == credit validation.
pub fn execute_opening_balances_import(
    conn: &mut Connection,
    source: ImporterSource,
    raw_payload: &str,
    dry_run: bool,
) -> Result<OpeningBalancesImportReport> {
    let rows = parse_rows_to_maps(raw_payload)?;
    let total_rows = rows.len();
    let mut preview = Vec::new();
    let mut errors = Vec::new();
    let mut skipped_rows = 0usize;
    let mut total_debit_minor = 0i64;
    let mut total_credit_minor = 0i64;

    for (idx, obj) in rows.iter().enumerate() {
        let account_id = json_str_field(obj, &["account_id", "code", "acctnum", "account_code"]);
        if account_id.is_empty() {
            skipped_rows += 1;
            errors.push(format!("row {}: missing account_id", idx + 1));
            continue;
        }
        let account_name = {
            let n = json_str_field(obj, &["account_name", "name", "name_en"]);
            if n.is_empty() { account_id.clone() } else { n }
        };
        let debit_minor = match parse_minor(&json_str_field(obj, &["debit", "debit_amount"])) {
            Ok(v) => v,
            Err(e) => {
                skipped_rows += 1;
                errors.push(format!("row {}: {e}", idx + 1));
                continue;
            }
        };
        let credit_minor = match parse_minor(&json_str_field(obj, &["credit", "credit_amount"])) {
            Ok(v) => v,
            Err(e) => {
                skipped_rows += 1;
                errors.push(format!("row {}: {e}", idx + 1));
                continue;
            }
        };
        if (debit_minor == 0 && credit_minor == 0) || (debit_minor > 0 && credit_minor > 0) {
            skipped_rows += 1;
            errors.push(format!(
                "row {}: exactly one of debit or credit must be > 0",
                idx + 1
            ));
            continue;
        }
        let memo = {
            let m = json_str_field(obj, &["memo", "notes"]);
            if m.is_empty() { None } else { Some(m) }
        };
        total_debit_minor += debit_minor;
        total_credit_minor += credit_minor;
        preview.push(ImportedOpeningBalanceRow {
            account_id,
            account_name,
            debit_minor,
            credit_minor,
            memo,
        });
    }

    let balanced = total_debit_minor == total_credit_minor && total_debit_minor > 0;
    if !balanced && !preview.is_empty() {
        errors.push(format!(
            "unbalanced opening balances: debits ({total_debit_minor}) != credits ({total_credit_minor})"
        ));
    }

    let mut batch_id = None;
    if !dry_run && balanced && errors.is_empty() && !preview.is_empty() {
        let cur_period = chrono::Utc::now().format("%Y-%m").to_string();
        // Legacy/minimal DBs without the period tables cannot have a locked
        // period; treat a missing table as "not locked" instead of erroring.
        let table_exists = |name: &str| -> bool {
            conn.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [name],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
                > 0
        };
        let cur_status: Option<String> = if table_exists("fiscal_periods") {
            conn.query_row(
                "SELECT status FROM fiscal_periods WHERE period_code = ?1",
                rusqlite::params![cur_period],
                |r| r.get(0),
            )
            .optional()?
        } else {
            None
        };
        anyhow::ensure!(
            cur_status.as_deref() != Some("LOCKED"),
            "Fiscal period {cur_period} is LOCKED: opening balances cannot post into a locked period"
        );
        let hard_lock: Option<String> = if table_exists("fiscal_period_locks") {
            conn.query_row(
                "SELECT COALESCE(reason, 'Fiscal period locked') FROM fiscal_period_locks WHERE period_label = ?1 LIMIT 1",
                rusqlite::params![cur_period],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        } else {
            None
        };
        anyhow::ensure!(
            hard_lock.is_none(),
            "Fiscal period {cur_period} is hard-locked: {}",
            hard_lock.unwrap_or_default()
        );
        ensure_migration_batch_table(conn)?;
        let tx = conn.transaction()?;
        let mut rollback_records = Vec::new();
        for row in &preview {
            let inserted = tx.execute(
                "INSERT OR IGNORE INTO accounts (account_id, parent_id, name_en, name_ar, human_label_en, human_label_ar, account_type, is_active)
                 VALUES (?1, NULL, ?2, ?2, ?2, ?2, 'ASSET', 1)",
                rusqlite::params![row.account_id, row.account_name],
            )?;
            if inserted > 0 {
                rollback_records.push(RollbackRecord {
                    table: "accounts".to_string(),
                    pk_col: "account_id".to_string(),
                    pk_val: row.account_id.clone(),
                });
            }
        }
        let je_uuid = Uuid::new_v4().to_string();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let period = chrono::Utc::now().format("%Y-%m").to_string();
        tx.execute(
            "INSERT INTO journal_entries (je_uuid, branch_id, entry_date, fiscal_period, source_type, source_id, memo, created_by, created_at_ms, prev_hash, entry_hash)
             VALUES (?1, 'branch-1', ?2, ?3, 'OPENING_BALANCE', ?1, '1-Click Migration Opening Balances', 'migration-wizard', ?4, 'GENESIS', ?1)",
            rusqlite::params![je_uuid, today, period, now_ms],
        )?;
        let je_id: i64 = tx.last_insert_rowid();
        rollback_records.push(RollbackRecord {
            table: "journal_entries".to_string(),
            pk_col: "je_id".to_string(),
            pk_val: je_id.to_string(),
        });
        for row in &preview {
            tx.execute(
                "INSERT INTO journal_lines (je_id, account_id, debit_minor, credit_minor)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![je_id, row.account_id, row.debit_minor, row.credit_minor],
            )?;
            let line_id = tx.last_insert_rowid();
            rollback_records.push(RollbackRecord {
                table: "journal_lines".to_string(),
                pk_col: "line_id".to_string(),
                pk_val: line_id.to_string(),
            });
        }
        batch_id = Some(record_import_batch(
            &tx,
            source,
            ImportKind::OpeningBalances,
            &rollback_records,
            preview.len(),
        )?);
        tx.commit()?;
    }

    Ok(OpeningBalancesImportReport {
        source,
        dry_run,
        total_rows,
        valid_rows: preview.len(),
        skipped_rows,
        total_debit_minor,
        total_credit_minor,
        balanced,
        errors,
        preview,
        batch_id,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedHistoricalOrder {
    pub order_number: String,
    pub business_date: String,
    pub order_type: String,
    pub status: String,
    pub total_minor: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoricalOrdersImportReport {
    pub source: ImporterSource,
    pub dry_run: bool,
    pub total_rows: usize,
    pub valid_rows: usize,
    pub skipped_rows: usize,
    pub errors: Vec<String>,
    pub preview: Vec<ImportedHistoricalOrder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
}

/// Imports historical orders from CSV or JSON with dry-run preview and rollback support.
pub fn execute_historical_orders_import(
    conn: &mut Connection,
    source: ImporterSource,
    raw_input: &str,
    dry_run: bool,
) -> Result<HistoricalOrdersImportReport> {
    let trimmed = raw_input
        .trim()
        .strip_prefix('\u{feff}')
        .unwrap_or(raw_input.trim());
    let mut preview = Vec::new();
    let mut errors = Vec::new();
    let mut total_rows = 0usize;
    let mut skipped_rows = 0usize;

    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        let val: serde_json::Value = serde_json::from_str(trimmed)?;
        let arr = if let Some(a) = val.as_array() {
            a.clone()
        } else if let Some(a) = val.get("orders").and_then(|v| v.as_array()) {
            a.clone()
        } else {
            vec![val]
        };
        for (idx, item) in arr.iter().enumerate() {
            total_rows += 1;
            let num = item
                .get("order_number")
                .or_else(|| item.get("number"))
                .or_else(|| item.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if num.is_empty() {
                skipped_rows += 1;
                errors.push(format!("row {}: missing order_number", idx + 1));
                continue;
            }
            let bdate = item
                .get("business_date")
                .or_else(|| item.get("date"))
                .and_then(|v| v.as_str())
                .unwrap_or("2026-01-01")
                .chars()
                .take(10)
                .collect::<String>();
            let otype = item
                .get("order_type")
                .or_else(|| item.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or("dine_in")
                .to_string();
            let status = item
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("completed")
                .to_string();
            let total_minor = item
                .get("total_minor")
                .and_then(|v| v.as_i64())
                .unwrap_or_else(|| {
                    (item.get("total").and_then(|v| v.as_f64()).unwrap_or(0.0) * 100.0).round()
                        as i64
                });
            preview.push(ImportedHistoricalOrder {
                order_number: num,
                business_date: bdate,
                order_type: otype,
                status,
                total_minor,
            });
        }
    } else {
        let mut lines = trimmed.lines().map(str::trim).filter(|l| !l.is_empty());
        if let Some(header_line) = lines.next() {
            let headers = split_csv_line(header_line);
            let num_col = find_col(&headers, &["order_number", "number", "ref", "رقم"]);
            let date_col = find_col(&headers, &["business_date", "date", "تاريخ"]);
            let type_col = find_col(&headers, &["type", "channel", "نوع"]);
            let status_col = find_col(&headers, &["status", "حالة"]);
            let tot_col = find_col(&headers, &["total", "amount", "إجمالي"]);
            for (idx, line) in lines.enumerate() {
                total_rows += 1;
                let cols = split_csv_line(line);
                let get =
                    |c: Option<usize>| c.and_then(|i| cols.get(i)).cloned().unwrap_or_default();
                let num = get(num_col);
                if num.is_empty() {
                    skipped_rows += 1;
                    errors.push(format!("row {}: missing order_number", idx + 2));
                    continue;
                }
                let total_minor = parse_minor(&get(tot_col)).unwrap_or(0);
                let bdate = {
                    let d = get(date_col);
                    if d.is_empty() {
                        "2026-01-01".to_string()
                    } else {
                        d.chars().take(10).collect()
                    }
                };
                let otype = {
                    let t = get(type_col);
                    if t.is_empty() {
                        "dine_in".to_string()
                    } else {
                        t
                    }
                };
                let status = {
                    let s = get(status_col);
                    if s.is_empty() {
                        "completed".to_string()
                    } else {
                        s
                    }
                };
                preview.push(ImportedHistoricalOrder {
                    order_number: num,
                    business_date: bdate,
                    order_type: otype,
                    status,
                    total_minor,
                });
            }
        }
    }

    let mut batch_id = None;
    if !dry_run && !preview.is_empty() {
        ensure_migration_batch_table(conn)?;
        let tx = conn.transaction()?;
        let mut rollback_records = Vec::new();
        for row in &preview {
            let oid = format!("imp-ord-{}", Uuid::new_v4());
            tx.execute(
                "INSERT INTO orders (id, order_number, type, status, business_date, subtotal, total, subtotal_minor, total_minor)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?7)",
                rusqlite::params![
                    oid,
                    row.order_number,
                    row.order_type,
                    row.status,
                    row.business_date,
                    row.total_minor as f64 / 100.0,
                    row.total_minor,
                ],
            )?;
            rollback_records.push(RollbackRecord {
                table: "orders".to_string(),
                pk_col: "id".to_string(),
                pk_val: oid,
            });
        }
        batch_id = Some(record_import_batch(
            &tx,
            source,
            ImportKind::HistoricalOrders,
            &rollback_records,
            preview.len(),
        )?);
        tx.commit()?;
    }

    Ok(HistoricalOrdersImportReport {
        source,
        dry_run,
        total_rows,
        valid_rows: preview.len(),
        skipped_rows,
        errors,
        preview,
        batch_id,
    })
}

/// Rolls back a previously committed migration batch atomically.
pub fn rollback_import_batch(conn: &mut Connection, batch_id: &str) -> Result<RollbackReport> {
    ensure_migration_batch_table(conn)?;
    let (status, json): (String, String) = conn
        .query_row(
            "SELECT status, inserted_records_json FROM migration_import_batches WHERE batch_id = ?1",
            rusqlite::params![batch_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .with_context(|| format!("migration batch '{batch_id}' not found"))?;
    anyhow::ensure!(
        status == "committed",
        "migration batch '{batch_id}' is already {status}"
    );
    let records: Vec<RollbackRecord> = serde_json::from_str(&json)?;
    let tx = conn.transaction()?;
    let mut deleted_records = 0usize;
    for rec in records.iter().rev() {
        let sql = match (rec.table.as_str(), rec.pk_col.as_str()) {
            ("categories", "id") => "DELETE FROM categories WHERE id = ?1",
            ("products", "id") => "DELETE FROM products WHERE id = ?1",
            ("bom_components", "id") => "DELETE FROM bom_components WHERE id = ?1",
            ("bom_headers", "id") => "DELETE FROM bom_headers WHERE id = ?1",
            ("inventory_items", "id") => "DELETE FROM inventory_items WHERE id = ?1",
            ("customers", "id") => "DELETE FROM customers WHERE id = ?1",
            ("suppliers", "id") => "DELETE FROM suppliers WHERE id = ?1",
            ("accounts", "account_id") => "DELETE FROM accounts WHERE account_id = ?1",
            ("journal_lines", "line_id") => "DELETE FROM journal_lines WHERE line_id = ?1",
            ("journal_entries", "je_id") => "DELETE FROM journal_entries WHERE je_id = ?1",
            ("orders", "id") => "DELETE FROM orders WHERE id = ?1",
            (t, c) => anyhow::bail!("disallowed rollback target {t}.{c}"),
        };
        deleted_records += tx.execute(sql, rusqlite::params![rec.pk_val])?;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    tx.execute(
        "UPDATE migration_import_batches SET status = 'rolled_back', rolled_back_at_ms = ?1 WHERE batch_id = ?2",
        rusqlite::params![now_ms, batch_id],
    )?;
    tx.commit()?;
    Ok(RollbackReport {
        batch_id: batch_id.to_string(),
        deleted_records,
        status: "rolled_back".to_string(),
    })
}

/// Lists recent 1-click migration import batches.
pub fn list_import_batches(conn: &Connection) -> Result<Vec<ImportBatchSummary>> {
    ensure_migration_batch_table(conn)?;
    let mut stmt = conn.prepare(
        "SELECT batch_id, source, kind, status, row_count, created_at_ms, rolled_back_at_ms
         FROM migration_import_batches ORDER BY created_at_ms DESC LIMIT 50",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(ImportBatchSummary {
                batch_id: r.get(0)?,
                source: r.get(1)?,
                kind: r.get(2)?,
                status: r.get(3)?,
                row_count: r.get::<_, i64>(4)? as usize,
                created_at_ms: r.get(5)?,
                rolled_back_at_ms: r.get(6)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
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

    #[test]
    fn test_sprint_d_all_wizards_dry_run_and_rollback() {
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
            );
            CREATE TABLE IF NOT EXISTS journal_entries (
                je_id INTEGER PRIMARY KEY AUTOINCREMENT,
                je_uuid TEXT NOT NULL UNIQUE,
                branch_id TEXT NOT NULL,
                cost_center_id TEXT,
                entry_date TEXT NOT NULL,
                fiscal_period TEXT NOT NULL,
                source_type TEXT NOT NULL,
                source_id TEXT NOT NULL,
                currency_code TEXT NOT NULL DEFAULT 'EGP',
                fx_rate_micro INTEGER NOT NULL DEFAULT 1000000,
                memo TEXT,
                reverses_je_id INTEGER,
                created_by TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                prev_hash TEXT NOT NULL,
                entry_hash TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS journal_lines (
                line_id INTEGER PRIMARY KEY AUTOINCREMENT,
                je_id INTEGER NOT NULL REFERENCES journal_entries(je_id),
                account_id TEXT NOT NULL REFERENCES accounts(account_id),
                debit_minor INTEGER NOT NULL DEFAULT 0,
                credit_minor INTEGER NOT NULL DEFAULT 0,
                partner_id TEXT
            );",
        )
        .unwrap();

        // 1. Catalog across Odoo, Foodics, Loyverse, Daftra, ExcelUtf8Bom (with BOM + Arabic-Indic digits)
        let odoo_csv =
            "\u{feff}name,sku,price,cost,stock,category\nEspresso,ESP-01,٤٥٫٥٠,١٢٫٠٠,100,Coffee\n";
        let dry_cat =
            execute_competitor_import_auto(&mut conn, ImporterSource::Odoo, odoo_csv, true)
                .unwrap();
        assert!(dry_cat.batch_id.is_none());
        assert_eq!(dry_cat.preview[0].price_minor, 4550);

        let cat_rep =
            execute_competitor_import_auto(&mut conn, ImporterSource::Foodics, odoo_csv, false)
                .unwrap();
        assert!(cat_rep.batch_id.is_some());

        // 2. Recipes/BOM import (dry-run missing product fails, valid product commits & rolls back)
        let bad_bom = "product_sku,ingredient_name,quantity,unit,waste_pct\nMISSING-SKU,Coffee Beans,18,g,5\n";
        let bad_bom_rep =
            execute_recipes_import(&mut conn, ImporterSource::Loyverse, bad_bom, true).unwrap();
        assert_eq!(bad_bom_rep.valid_rows, 0);
        assert_eq!(bad_bom_rep.skipped_rows, 1);

        let good_bom =
            "product_sku,ingredient_name,quantity,unit,waste_pct\nESP-01,Coffee Beans,18,g,5\n";
        let bom_rep =
            execute_recipes_import(&mut conn, ImporterSource::Daftra, good_bom, false).unwrap();
        assert_eq!(bom_rep.valid_rows, 1);
        let bom_batch = bom_rep.batch_id.unwrap();
        let rb_bom = rollback_import_batch(&mut conn, &bom_batch).unwrap();
        assert_eq!(rb_bom.status, "rolled_back");
        let bom_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM bom_components", [], |r| r.get(0))
            .unwrap();
        assert_eq!(bom_count, 0);

        // 3. Customers & Suppliers import + rollback
        let cust_json = r#"[{"name":"Amina Hassan","phone":"+201001234567","loyalty_points":250,"tier":"gold"}]"#;
        let cust_rep =
            execute_customers_import(&mut conn, ImporterSource::ExcelUtf8Bom, cust_json, false)
                .unwrap();
        assert_eq!(cust_rep.valid_rows, 1);
        rollback_import_batch(&mut conn, cust_rep.batch_id.as_deref().unwrap()).unwrap();
        let cust_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM customers", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cust_count, 0);

        let sup_csv = "name,contact_person,phone,payment_terms,lead_time_days,balance_due\nRoast Co,Omar,+201112223334,NET30,3,1500.50\n";
        let sup_rep =
            execute_suppliers_import(&mut conn, ImporterSource::Zoho, sup_csv, false).unwrap();
        assert_eq!(sup_rep.valid_rows, 1);
        rollback_import_batch(&mut conn, sup_rep.batch_id.as_deref().unwrap()).unwrap();
        let sup_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM suppliers", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sup_count, 0);

        // 4. Opening balances (unbalanced rejected, balanced commits & rolls back)
        let unbalanced =
            "account_id,account_name,debit,credit\n1010,Cash,5000,0\n3010,Equity,0,4000\n";
        let unbal_rep = execute_opening_balances_import(
            &mut conn,
            ImporterSource::QuickBooks,
            unbalanced,
            false,
        )
        .unwrap();
        assert!(!unbal_rep.balanced);
        assert!(unbal_rep.batch_id.is_none());

        let balanced =
            "account_id,account_name,debit,credit\n1010,Cash,5000,0\n3010,Equity,0,5000\n";
        let bal_rep =
            execute_opening_balances_import(&mut conn, ImporterSource::QuickBooks, balanced, false)
                .unwrap();
        assert!(bal_rep.balanced);
        let bal_batch = bal_rep.batch_id.unwrap();
        let je_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM journal_entries", [], |r| r.get(0))
            .unwrap();
        assert_eq!(je_count, 1);
        rollback_import_batch(&mut conn, &bal_batch).unwrap();
        let je_after: i64 = conn
            .query_row("SELECT COUNT(*) FROM journal_entries", [], |r| r.get(0))
            .unwrap();
        assert_eq!(je_after, 0);

        let batches = list_import_batches(&conn).unwrap();
        assert!(batches.len() >= 5);
    }
}
