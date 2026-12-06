use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverheadAccrualResult {
    pub date: String,
    pub accrued_count: usize,
    pub total_accrued_minor: i64,
}

/// Idempotently accrues 1/30th of each active recurring overhead for `business_date` (YYYY-MM-DD).
pub fn run_daily_overhead_accrual(
    conn: &Connection,
    business_date: &str,
) -> Result<OverheadAccrualResult> {
    let mut stmt = conn.prepare(
        "SELECT overhead_id, name, monthly_amount_minor, expense_account_code, accrual_account_code
         FROM recurring_overheads
         WHERE active = 1 AND (last_accrued_date IS NULL OR last_accrued_date != ?1)",
    )?;
    let rows: Vec<(String, String, i64, String, String)> = stmt
        .query_map([business_date], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let _now_ms = chrono::Utc::now().timestamp_millis();
    let mut total_accrued_minor: i64 = 0;
    let mut accrued_count = 0usize;

    for (overhead_id, name, monthly_minor, exp_acct, acc_acct) in rows {
        let daily_minor = monthly_minor / 30;
        if daily_minor <= 0 {
            continue;
        }
        crate::accounting_statutory::post_balanced_journal(
            conn,
            "OVERHEAD_ACCRUAL",
            &format!("{overhead_id}:{business_date}"),
            &format!("Daily 1/30th overhead accrual: {name}"),
            &[(&exp_acct, daily_minor, 0), (&acc_acct, 0, daily_minor)],
        )?;
        conn.execute(
            "UPDATE recurring_overheads SET last_accrued_date = ?1 WHERE overhead_id = ?2",
            rusqlite::params![business_date, overhead_id],
        )?;
        total_accrued_minor += daily_minor;
        accrued_count += 1;
    }

    Ok(OverheadAccrualResult {
        date: business_date.to_string(),
        accrued_count,
        total_accrued_minor,
    })
}

/// Spawns a background 00:01 midnight worker that runs `run_daily_overhead_accrual`.
pub fn spawn_overhead_accrual_worker(db: std::sync::Arc<crate::db::OrderixDb>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            interval.tick().await;
            let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
            let _ = db
                .write(move |conn| {
                    let res = run_daily_overhead_accrual(conn, &today)?;
                    Ok(serde_json::to_value(res)?)
                })
                .await;
        }
    });
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlindCashCloseResult {
    pub shift_id: String,
    pub declared_cash_minor: i64,
    pub expected_cash_minor: i64,
    pub variance_minor: i64,
    pub journal_entry_id: Option<String>,
}

/// Records a blind cash declaration and auto-posts Cash Over/Short GL journal if variance != 0.
pub fn close_shift_blind_cash_count(
    conn: &Connection,
    shift_id: &str,
    cashier_id: &str,
    declared_cash_minor: i64,
    expected_cash_minor: i64,
    denominations_json: &str,
) -> Result<BlindCashCloseResult> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let variance_minor = declared_cash_minor - expected_cash_minor;
    conn.execute(
        "INSERT INTO drawer_declarations (shift_id, cashier_id, declared_cash_minor, expected_cash_minor, variance_minor, denominations_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![
            shift_id,
            cashier_id,
            declared_cash_minor,
            expected_cash_minor,
            variance_minor,
            denominations_json,
            now_ms
        ],
    )?;

    let mut journal_entry_id = None;
    if variance_minor != 0 {
        let abs_var = variance_minor.abs();
        let lines = if variance_minor > 0 {
            vec![("1010", abs_var, 0), ("4910", 0, abs_var)]
        } else {
            vec![("5910", abs_var, 0), ("1010", 0, abs_var)]
        };
        let je_id = crate::accounting_statutory::post_balanced_journal(
            conn,
            "SHIFT_BLIND_CLOSE",
            shift_id,
            "Auto Cash Over/Short variance on blind shift close",
            &lines,
        )?;
        journal_entry_id = Some(je_id);
    }

    Ok(BlindCashCloseResult {
        shift_id: shift_id.to_string(),
        declared_cash_minor,
        expected_cash_minor,
        variance_minor,
        journal_entry_id,
    })
}

/// Ingests a supplier receipt from camera OCR or WhatsApp into `supplier_receipt_inbox`.
#[allow(clippy::too_many_arguments)]
pub fn ingest_supplier_receipt_payload(
    conn: &Connection,
    source_channel: &str,
    supplier_name: &str,
    supplier_tax_id: Option<&str>,
    gross_minor: i64,
    vat_minor: i64,
    wht_minor: i64,
    raw_ocr_json: &str,
) -> Result<String> {
    let receipt_id = format!("RCPT-{}", Uuid::new_v4());
    let net_payable_minor = gross_minor - wht_minor;
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO supplier_receipt_inbox
         (receipt_id, source_channel, supplier_name, supplier_tax_id, gross_minor, vat_minor, wht_minor, net_payable_minor, raw_ocr_json, status, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'PENDING', ?10)",
        rusqlite::params![
            receipt_id,
            source_channel,
            supplier_name,
            supplier_tax_id,
            gross_minor,
            vat_minor,
            wht_minor,
            net_payable_minor,
            raw_ocr_json,
            now_ms
        ],
    )?;
    Ok(receipt_id)
}

/// Confirms a pending supplier receipt and posts `Dr Inventory/Expense + Input VAT -> Cr Cash/AP + WHT`.
pub fn confirm_and_post_supplier_receipt(
    conn: &Connection,
    receipt_id: &str,
    credit_account_code: &str,
) -> Result<String> {
    let (gross_minor, vat_minor, wht_minor, net_payable_minor, status): (
        i64,
        i64,
        i64,
        i64,
        String,
    ) = conn.query_row(
        "SELECT gross_minor, vat_minor, wht_minor, net_payable_minor, status
             FROM supplier_receipt_inbox WHERE receipt_id = ?1",
        [receipt_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    if status == "POSTED" {
        anyhow::bail!("Receipt {receipt_id} is already POSTED");
    }
    let net_expense_minor = (gross_minor - vat_minor).max(0);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut lines = vec![
        ("1200", net_expense_minor, 0),
        (credit_account_code, 0, net_payable_minor),
    ];
    if vat_minor > 0 {
        lines.push(("1310", vat_minor, 0));
    }
    if wht_minor > 0 {
        lines.push(("2120", 0, wht_minor));
    }
    let je_id = crate::accounting_statutory::post_balanced_journal(
        conn,
        "SUPPLIER_RECEIPT",
        receipt_id,
        "Supplier receipt OCR auto-posting",
        &lines,
    )?;

    conn.execute(
        "UPDATE supplier_receipt_inbox SET status = 'POSTED', posted_journal_id = ?1, posted_at_ms = ?2 WHERE receipt_id = ?3",
        rusqlite::params![je_id, now_ms, receipt_id],
    )?;
    Ok(je_id)
}
