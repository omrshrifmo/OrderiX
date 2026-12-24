#![allow(clippy::items_after_test_module)]

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WizardSetupReq {
    pub business_type: String, // cafe | restaurant | bakery | retail | services
    pub branch_id: String,
    pub actor_id: String,
    pub monthly_rent_minor: i64,
    pub monthly_utilities_minor: i64,
    pub monthly_salaries_minor: i64,
    pub equipment_depreciation_monthly_minor: i64,
    pub opening_cash_minor: i64,
    pub opening_bank_minor: i64,
    pub opening_equipment_minor: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanPulseSummary {
    pub real_cash_now_minor: i64,
    pub bank_and_wallets_minor: i64,
    pub today_revenue_minor: i64,
    pub today_cogs_minor: i64,
    pub today_overhead_minor: i64,
    pub true_net_profit_today_minor: i64,
    pub daily_break_even_target_minor: i64,
    pub break_even_progress_bps: i64,
    pub owed_to_suppliers_minor: i64,
    pub cash_runway_days: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpaVaultExport {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub trial_balance: Vec<TrialBalanceRow>,
    pub total_debits_minor: i64,
    pub total_credits_minor: i64,
    pub balanced: bool,
    pub eas1_net_profit_minor: i64,
    pub sha256_integrity_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrialBalanceRow {
    pub account_id: String,
    pub name_en: String,
    pub name_ar: String,
    pub account_type: String,
    pub debit_minor: i64,
    pub credit_minor: i64,
}

/// Computes Egypt 12% Service Charge + 14% VAT compound tax on top in i64 minor units.
pub fn compute_egypt_compound_tax_minor(
    net_subtotal_minor: i64,
    service_bps: i64,
    vat_bps: i64,
) -> (i64, i64, i64) {
    let service_minor = (net_subtotal_minor * service_bps + 5_000) / 10_000;
    let taxable_base = net_subtotal_minor + service_minor;
    let vat_minor = (taxable_base * vat_bps + 5_000) / 10_000;
    let grand_total_minor = taxable_base + vat_minor;
    (service_minor, vat_minor, grand_total_minor)
}

/// Computes backend-authoritative `(service_charge_minor, tax_minor, total_minor)` from store settings.
pub fn compute_order_charges_minor(
    conn: &Connection,
    order_type: &str,
    net_subtotal_minor: i64,
) -> (i64, i64, i64) {
    let get_setting = |k: &str| -> Option<String> {
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [k], |r| {
            r.get(0)
        })
        .ok()
    };
    let taxes_on = get_setting("taxes_enabled")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);
    let vat_bps: i64 = if taxes_on {
        get_setting("tax_rate")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|r| *r >= 0.0 && *r <= 100.0)
            .map(|r| (r * 100.0).round() as i64)
            .unwrap_or(0)
    } else {
        0
    };
    let is_dine_in = matches!(order_type, "dine_in" | "dine-in" | "table");
    let service_on = is_dine_in
        && get_setting("service_charge_enabled")
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);
    let service_bps: i64 = if service_on {
        get_setting("service_charge_rate")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|r| *r >= 0.0 && *r <= 100.0)
            .map(|r| (r * 100.0).round() as i64)
            .unwrap_or(0)
    } else {
        0
    };
    compute_egypt_compound_tax_minor(net_subtotal_minor, service_bps, vat_bps)
}

/// Returns whether a UTC timestamp falls in Egypt DST (last Friday of Apr 00:00 EET to last Thursday of Oct 24:00 EEST).
pub fn is_egypt_dst_utc(dt: chrono::DateTime<chrono::Utc>) -> bool {
    use chrono::{Datelike, NaiveDate, Timelike};
    let y = dt.year();
    let m = dt.month();
    if !(4..=10).contains(&m) {
        return false;
    }
    if m > 4 && m < 10 {
        return true;
    }
    let last_day = if m == 4 {
        NaiveDate::from_ymd_opt(y, 4, 30)
    } else {
        NaiveDate::from_ymd_opt(y, 10, 31)
    };
    let Some(last) = last_day else { return false };
    let dow = last.weekday().num_days_from_monday(); // Mon=0..Fri=4..Thu=3
    let mins = dt.hour() * 60 + dt.minute();
    if m == 4 {
        let back = (dow + 7 - 4) % 7; // last Friday
        let fri_day = last.day() - back;
        // Spring forward happens at 00:00 EET = 22:00 UTC on Thursday prior
        if dt.day() < fri_day - 1 {
            false
        } else if dt.day() == fri_day - 1 {
            mins >= 22 * 60
        } else {
            true
        }
    } else {
        let back = (dow + 7 - 3) % 7; // last Thursday
        let thu_day = last.day() - back;
        // Fall back happens at 24:00 EEST = 21:00 UTC on last Thursday
        if dt.day() < thu_day {
            true
        } else if dt.day() == thu_day {
            mins < 21 * 60
        } else {
            false
        }
    }
}

/// Computes local business date (`YYYY-MM-DD`) using store timezone setting (supports `Africa/Cairo` DST).
pub fn business_date_for_tz(tz: &str, dt: chrono::DateTime<chrono::Utc>) -> String {
    let offset_hours: i64 = match tz.trim() {
        "Africa/Cairo" => {
            if is_egypt_dst_utc(dt) {
                3
            } else {
                2
            }
        }
        "Asia/Riyadh" | "Asia/Kuwait" | "Asia/Qatar" | "Asia/Bahrain" | "Europe/Istanbul"
        | "Europe/Moscow" => 3,
        "Asia/Dubai" | "Asia/Muscat" => 4,
        "Asia/Bangkok" | "Asia/Jakarta" | "Asia/Ho_Chi_Minh" => 7,
        "Asia/Karachi" | "Asia/Tashkent" => 5,
        "Asia/Singapore" | "Asia/Manila" | "Asia/Kuala_Lumpur" => 8,
        "Asia/Tokyo" => 9,
        _ => 0,
    };
    (dt + chrono::Duration::hours(offset_hours))
        .format("%Y-%m-%d")
        .to_string()
}

pub fn business_date_for_store(conn: &Connection) -> String {
    let tz: String = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'timezone'",
            [],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| "UTC".to_string());
    business_date_for_tz(&tz, chrono::Utc::now())
}

#[cfg(test)]
mod egypt_tax_dst_tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn egypt_compound_tax_matches_285_egp_dine_in() {
        let (svc, vat, total) = compute_egypt_compound_tax_minor(28_500, 1_200, 1_400);
        assert_eq!(svc, 3_420);
        assert_eq!(vat, 4_469);
        assert_eq!(total, 36_389);
    }

    #[test]
    fn egypt_dst_transitions_2024_2026() {
        // 2024: last Fri Apr 26 (22:00 UTC Apr 25); last Thu Oct 31 (21:00 UTC)
        assert!(!is_egypt_dst_utc(
            chrono::Utc
                .with_ymd_and_hms(2024, 4, 25, 21, 59, 0)
                .unwrap()
        ));
        assert!(is_egypt_dst_utc(
            chrono::Utc.with_ymd_and_hms(2024, 4, 25, 22, 0, 0).unwrap()
        ));
        assert!(is_egypt_dst_utc(
            chrono::Utc
                .with_ymd_and_hms(2024, 10, 31, 20, 59, 0)
                .unwrap()
        ));
        assert!(!is_egypt_dst_utc(
            chrono::Utc
                .with_ymd_and_hms(2024, 10, 31, 21, 0, 0)
                .unwrap()
        ));
        // 2025: last Fri Apr 25 (22:00 UTC Apr 24); last Thu Oct 30 (21:00 UTC)
        assert!(!is_egypt_dst_utc(
            chrono::Utc
                .with_ymd_and_hms(2025, 4, 24, 21, 59, 0)
                .unwrap()
        ));
        assert!(is_egypt_dst_utc(
            chrono::Utc.with_ymd_and_hms(2025, 4, 24, 22, 0, 0).unwrap()
        ));
        assert!(is_egypt_dst_utc(
            chrono::Utc
                .with_ymd_and_hms(2025, 10, 30, 20, 59, 0)
                .unwrap()
        ));
        assert!(!is_egypt_dst_utc(
            chrono::Utc
                .with_ymd_and_hms(2025, 10, 30, 21, 0, 0)
                .unwrap()
        ));
        // 2026: last Fri Apr 24 (22:00 UTC Apr 23); last Thu Oct 29 (21:00 UTC)
        assert!(!is_egypt_dst_utc(
            chrono::Utc
                .with_ymd_and_hms(2026, 4, 23, 21, 59, 0)
                .unwrap()
        ));
        assert!(is_egypt_dst_utc(
            chrono::Utc.with_ymd_and_hms(2026, 4, 23, 22, 0, 0).unwrap()
        ));
        assert!(is_egypt_dst_utc(
            chrono::Utc
                .with_ymd_and_hms(2026, 10, 29, 20, 59, 0)
                .unwrap()
        ));
        assert!(!is_egypt_dst_utc(
            chrono::Utc
                .with_ymd_and_hms(2026, 10, 29, 21, 0, 0)
                .unwrap()
        ));
    }

    #[test]
    fn cairo_midnight_suhoor_business_date() {
        // 22:30 UTC in Ramadan (March 2025, EET UTC+2) = 00:30 next day in Cairo
        let dt_winter = chrono::Utc
            .with_ymd_and_hms(2025, 3, 15, 22, 30, 0)
            .unwrap();
        assert_eq!(
            business_date_for_tz("Africa/Cairo", dt_winter),
            "2025-03-16"
        );
        // 21:30 UTC in July (EEST UTC+3) = 00:30 next day in Cairo
        let dt_summer = chrono::Utc
            .with_ymd_and_hms(2025, 7, 15, 21, 30, 0)
            .unwrap();
        assert_eq!(
            business_date_for_tz("Africa/Cairo", dt_summer),
            "2025-07-16"
        );
    }
}

/// Seeds the 4-level EAS 1-51 / IFRS Chart of Accounts with plain-language Human View labels.
pub fn seed_eas_coa(conn: &Connection) -> Result<()> {
    type CoaSeedRow<'a> = (
        &'a str,
        Option<&'a str>,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
    );
    let coa: &[CoaSeedRow<'_>] = &[
        (
            "1101",
            None,
            "Cash in Drawer & Safe",
            "النقدية بالصندوق",
            "Real Cash on Hand",
            "الكاش الفعلي بالدرج",
            "ASSET",
        ),
        (
            "1102",
            None,
            "Bank & Digital Wallets",
            "البنك والمحافظ الرقمية",
            "Bank & InstaPay / Wallets",
            "البنك والمحافظ",
            "ASSET",
        ),
        (
            "1103",
            None,
            "Inventory & Raw Materials",
            "المخزون والخامات",
            "Stock Value",
            "قيمة المخزون",
            "ASSET",
        ),
        (
            "1201",
            None,
            "Fixed Assets & Equipment",
            "الأصول الثابتة والمعدات",
            "Equipment Value",
            "قيمة المعدات",
            "ASSET",
        ),
        (
            "2101",
            None,
            "Accounts Payable (Suppliers)",
            "الموردين",
            "Money Owed to Suppliers",
            "مستحقات الموردين",
            "LIABILITY",
        ),
        (
            "2102",
            None,
            "VAT & Tax Payable",
            "ضريبة القيمة المضافة المستحقة",
            "Taxes Collected",
            "الضرائب المحصلة",
            "LIABILITY",
        ),
        (
            "2103",
            None,
            "Service Charge & Tip Pool",
            "رسوم الخدمة",
            "Service & Tips Pool",
            "رسوم الخدمة",
            "LIABILITY",
        ),
        (
            "2104",
            None,
            "Deferred Revenue (Gift Cards/Wallets)",
            "إيرادات مؤجلة",
            "Customer Prepayments",
            "أرصدة العملاء",
            "LIABILITY",
        ),
        (
            "2201",
            None,
            "Accrued Overhead Liabilities",
            "مصروفات مستحقة",
            "Upcoming Bills & Rent",
            "الإيجار والفواتير المستحقة",
            "LIABILITY",
        ),
        (
            "3101",
            None,
            "Owner Capital & Opening Equity",
            "رأس المال",
            "Owner Capital",
            "رأس المال",
            "EQUITY",
        ),
        (
            "4101",
            None,
            "POS Sales Revenue",
            "إيرادات المبيعات",
            "Daily Sales",
            "المبيعات اليومية",
            "REVENUE",
        ),
        (
            "5101",
            None,
            "Cost of Goods Sold (BOM + Indirect)",
            "تكلفة البضاعة المباعة",
            "Ingredient & Cup Cost",
            "تكلفة الخامات والتغليف",
            "COGS",
        ),
        (
            "6101",
            None,
            "Rent, Utilities & Depreciation",
            "الإيجار والمرافق والإهلاك",
            "Daily Fixed Overhead",
            "المصاريف الثابتة اليومية",
            "EXPENSE",
        ),
        (
            "6102",
            None,
            "Payment Processing MDR Fees",
            "عمولات الدفع الإلكتروني",
            "Card & Wallet Fees",
            "عمولات التحصيل",
            "EXPENSE",
        ),
        (
            "6103",
            None,
            "Spoilage & Refund Waste",
            "الهالك والمرتجعات",
            "Kitchen & Stock Waste",
            "الهالك",
            "EXPENSE",
        ),
    ];
    for (id, parent, en, ar, h_en, h_ar, kind) in coa {
        conn.execute(
            "INSERT OR IGNORE INTO accounts (account_id, parent_id, name_en, name_ar, human_label_en, human_label_ar, account_type)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![id, parent, en, ar, h_en, h_ar, kind],
        )?;
    }
    Ok(())
}

pub struct JournalPostReq<'a> {
    pub branch_id: &'a str,
    pub entry_date: &'a str,
    pub source_type: &'a str,
    pub source_id: &'a str,
    pub memo: &'a str,
    pub created_by: &'a str,
    pub lines: &'a [(&'a str, i64, i64, Option<&'a str>)],
}

/// Posts a balanced double-entry journal entry with SHA-256 hash chaining.
pub fn post_balanced_journal(conn: &Connection, req: &JournalPostReq<'_>) -> Result<i64> {
    let branch_id = req.branch_id;
    let entry_date = req.entry_date;
    let source_type = req.source_type;
    let source_id = req.source_id;
    let memo = req.memo;
    let created_by = req.created_by;
    let lines = req.lines;
    let sum_debit: i64 = lines.iter().map(|l| l.1).sum();
    let sum_credit: i64 = lines.iter().map(|l| l.2).sum();
    anyhow::ensure!(
        sum_debit > 0 && sum_debit == sum_credit,
        "unbalanced journal entry: debit={sum_debit}, credit={sum_credit}"
    );

    let fiscal_period = entry_date.get(0..7).unwrap_or("2026-12");
    let period_status: Option<String> = conn
        .query_row(
            "SELECT status FROM fiscal_periods WHERE period_code = ?1",
            [fiscal_period],
            |r| r.get(0),
        )
        .optional()?;
    if period_status.as_deref() == Some("LOCKED") {
        anyhow::bail!("fiscal period {fiscal_period} is LOCKED");
    }
    if let Ok(reason) = conn.query_row(
        "SELECT COALESCE(reason, 'Fiscal period locked') FROM fiscal_period_locks WHERE period_label = ?1 LIMIT 1",
        [fiscal_period],
        |r| r.get::<_, String>(0),
    ) {
        anyhow::bail!("fiscal period {fiscal_period} is hard-locked: {reason}");
    }

    let prev_hash: String = conn
        .query_row(
            "SELECT entry_hash FROM journal_entries ORDER BY je_id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_else(|| "00000000000000000000000000000000".to_string());

    let je_uuid = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let entry_hash = hex::encode(Sha256::digest(
        format!("{prev_hash}|{je_uuid}|{entry_date}|{source_type}|{source_id}|{sum_debit}")
            .as_bytes(),
    ));

    conn.execute(
        "INSERT INTO journal_entries
         (je_uuid, branch_id, entry_date, fiscal_period, source_type, source_id, memo, created_by, created_at_ms, prev_hash, entry_hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        rusqlite::params![
            je_uuid,
            branch_id,
            entry_date,
            fiscal_period,
            source_type,
            source_id,
            memo,
            created_by,
            now_ms,
            prev_hash,
            entry_hash
        ],
    )?;
    let je_id = conn.last_insert_rowid();

    for (acct, dr, cr, partner) in lines {
        conn.execute(
            "INSERT INTO journal_lines (je_id, account_id, debit_minor, credit_minor, partner_id)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![je_id, acct, dr, cr, partner],
        )?;
    }
    Ok(je_id)
}

/// Runs the 3-Minute Zero-Entry Onboarding Wizard: installs COA, stores overhead schedule, posts Opening Entry.
pub fn run_onboarding_wizard(conn: &Connection, req: &WizardSetupReq) -> Result<serde_json::Value> {
    seed_eas_coa(conn)?;
    let daily_overhead_minor = (req.monthly_rent_minor
        + req.monthly_utilities_minor
        + req.monthly_salaries_minor
        + req.equipment_depreciation_monthly_minor)
        / 30;
    let cfg_json = serde_json::json!({
        "business_type": req.business_type,
        "monthly_rent_minor": req.monthly_rent_minor,
        "monthly_utilities_minor": req.monthly_utilities_minor,
        "monthly_salaries_minor": req.monthly_salaries_minor,
        "equipment_depreciation_monthly_minor": req.equipment_depreciation_monthly_minor,
        "daily_overhead_minor": daily_overhead_minor,
    })
    .to_string();
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('finance_overhead_schedule', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [&cfg_json],
    )?;

    let total_open = req.opening_cash_minor + req.opening_bank_minor + req.opening_equipment_minor;
    if total_open > 0 {
        let mut lines: Vec<(&str, i64, i64, Option<&str>)> = Vec::new();
        if req.opening_cash_minor > 0 {
            lines.push(("1101", req.opening_cash_minor, 0, None));
        }
        if req.opening_bank_minor > 0 {
            lines.push(("1102", req.opening_bank_minor, 0, None));
        }
        if req.opening_equipment_minor > 0 {
            lines.push(("1201", req.opening_equipment_minor, 0, None));
        }
        lines.push(("3101", 0, total_open, None));
        let today = business_date_for_store(conn);
        post_balanced_journal(
            conn,
            &JournalPostReq {
                branch_id: &req.branch_id,
                entry_date: &today,
                source_type: "OPENING_BALANCE",
                source_id: "wizard-v6",
                memo: "Opening Balances from 3-Minute Onboarding Wizard",
                created_by: &req.actor_id,
                lines: &lines,
            },
        )?;
    }

    Ok(serde_json::json!({
        "ok": true,
        "daily_overhead_minor": daily_overhead_minor,
        "opening_equity_minor": total_open
    }))
}

/// Posts the midnight 1/30th fixed overhead accrual so daily profit is always true net profit.
pub fn accrue_daily_overhead(conn: &Connection, branch_id: &str, entry_date: &str) -> Result<i64> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'finance_overhead_schedule'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let daily_minor = raw
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["daily_overhead_minor"].as_i64())
        .unwrap_or(0);
    if daily_minor <= 0 {
        return Ok(0);
    }
    post_balanced_journal(
        conn,
        &JournalPostReq {
            branch_id,
            entry_date,
            source_type: "OVERHEAD_ACCRUAL",
            source_id: entry_date,
            memo: "Daily 1/30th Fixed Overhead Accrual",
            created_by: "system-scheduler",
            lines: &[
                ("6101", daily_minor, 0, None),
                ("2201", 0, daily_minor, None),
            ],
        },
    )?;
    Ok(daily_minor)
}

fn account_net(conn: &Connection, account_id: &str) -> Result<i64> {
    let (dr, cr): (i64, i64) = conn.query_row(
        "SELECT COALESCE(SUM(debit_minor), 0), COALESCE(SUM(credit_minor), 0) FROM journal_lines WHERE account_id = ?1",
        [account_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(dr - cr)
}

/// Computes the 5-Question Human View Pulse (zero accounting jargon).
pub fn compute_human_pulse(conn: &Connection, entry_date: &str) -> Result<HumanPulseSummary> {
    let real_cash_now_minor = account_net(conn, "1101")?;
    let bank_and_wallets_minor = account_net(conn, "1102")?;
    let owed_to_suppliers_minor = -account_net(conn, "2101")?;

    let today_revenue_minor: i64 = conn.query_row(
        "SELECT COALESCE(SUM(jl.credit_minor - jl.debit_minor), 0)
         FROM journal_lines jl JOIN journal_entries je ON je.je_id = jl.je_id
         WHERE jl.account_id = '4101' AND je.entry_date = ?1",
        [entry_date],
        |r| r.get(0),
    )?;
    let today_cogs_minor: i64 = conn.query_row(
        "SELECT COALESCE(SUM(jl.debit_minor - jl.credit_minor), 0)
         FROM journal_lines jl JOIN journal_entries je ON je.je_id = jl.je_id
         WHERE jl.account_id = '5101' AND je.entry_date = ?1",
        [entry_date],
        |r| r.get(0),
    )?;
    let today_overhead_minor: i64 = conn.query_row(
        "SELECT COALESCE(SUM(jl.debit_minor - jl.credit_minor), 0)
         FROM journal_lines jl JOIN journal_entries je ON je.je_id = jl.je_id
         WHERE jl.account_id IN ('6101', '6102', '6103') AND je.entry_date = ?1",
        [entry_date],
        |r| r.get(0),
    )?;

    let true_net_profit_today_minor = today_revenue_minor - today_cogs_minor - today_overhead_minor;
    let daily_break_even_target_minor = today_cogs_minor + today_overhead_minor;
    let break_even_progress_bps = if daily_break_even_target_minor > 0 {
        (today_revenue_minor * 10_000) / daily_break_even_target_minor
    } else {
        10_000
    };
    let liquid_cash = (real_cash_now_minor + bank_and_wallets_minor).max(0);
    let daily_burn = today_overhead_minor.max(1);
    let cash_runway_days = (liquid_cash / daily_burn).min(3650);

    Ok(HumanPulseSummary {
        real_cash_now_minor,
        bank_and_wallets_minor,
        today_revenue_minor,
        today_cogs_minor,
        today_overhead_minor,
        true_net_profit_today_minor,
        daily_break_even_target_minor,
        break_even_progress_bps,
        owed_to_suppliers_minor,
        cash_runway_days,
    })
}

/// Generates the 1-click "Send to My Accountant" CPA Vault bundle with SHA-256 integrity hash.
pub fn export_cpa_vault(conn: &Connection) -> Result<CpaVaultExport> {
    let mut stmt = conn.prepare(
        "SELECT a.account_id, a.name_en, a.name_ar, a.account_type,
                COALESCE(SUM(jl.debit_minor), 0), COALESCE(SUM(jl.credit_minor), 0)
         FROM accounts a
         LEFT JOIN journal_lines jl ON jl.account_id = a.account_id
         GROUP BY a.account_id
         ORDER BY a.account_id ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(TrialBalanceRow {
            account_id: r.get(0)?,
            name_en: r.get(1)?,
            name_ar: r.get(2)?,
            account_type: r.get(3)?,
            debit_minor: r.get(4)?,
            credit_minor: r.get(5)?,
        })
    })?;
    let mut trial_balance = Vec::new();
    let mut total_debits_minor = 0i64;
    let mut total_credits_minor = 0i64;
    let mut revenue_minor = 0i64;
    let mut expense_minor = 0i64;

    for row in rows {
        let r = row?;
        total_debits_minor += r.debit_minor;
        total_credits_minor += r.credit_minor;
        match r.account_type.as_str() {
            "REVENUE" => revenue_minor += r.credit_minor - r.debit_minor,
            "COGS" | "EXPENSE" => expense_minor += r.debit_minor - r.credit_minor,
            _ => {}
        }
        trial_balance.push(r);
    }

    let eas1_net_profit_minor = revenue_minor - expense_minor;
    let canonical = serde_json::to_string(&trial_balance)?;
    let sha256_integrity_hash = hex::encode(Sha256::digest(canonical.as_bytes()));

    Ok(CpaVaultExport {
        schema_version: "6.0.0".to_string(),
        generated_at_ms: chrono::Utc::now().timestamp_millis(),
        trial_balance,
        total_debits_minor,
        total_credits_minor,
        balanced: total_debits_minor == total_credits_minor,
        eas1_net_profit_minor,
        sha256_integrity_hash,
    })
}

/// Deterministic Mixed-Tender Partial Refund Allocation Precedence (reverses non-cash tenders first).
pub fn allocate_partial_refund_tenders(
    paid_tenders: &[(String, i64)],
    refund_amount_minor: i64,
    allow_cash_for_non_cash: bool,
) -> Result<Vec<(String, i64)>> {
    let total_paid: i64 = paid_tenders.iter().map(|t| t.1).sum();
    anyhow::ensure!(
        refund_amount_minor > 0 && refund_amount_minor <= total_paid,
        "refund {refund_amount_minor} exceeds paid {total_paid}"
    );
    let mut remaining = refund_amount_minor;
    let mut allocations = Vec::new();

    // Pass 1: reverse non-cash tenders first
    for (tender, amt) in paid_tenders {
        if remaining == 0 {
            break;
        }
        if tender != "CASH" {
            let take = remaining.min(*amt);
            if take > 0 {
                allocations.push((tender.clone(), take));
                remaining -= take;
            }
        }
    }
    // Pass 2: reverse CASH portion
    for (tender, amt) in paid_tenders {
        if remaining == 0 {
            break;
        }
        if tender == "CASH" {
            let take = remaining.min(*amt);
            if take > 0 {
                allocations.push((tender.clone(), take));
                remaining -= take;
            }
        }
    }
    if remaining > 0 && !allow_cash_for_non_cash {
        anyhow::bail!("Manager PIN required to refund non-cash tender as physical CASH");
    }
    Ok(allocations)
}
