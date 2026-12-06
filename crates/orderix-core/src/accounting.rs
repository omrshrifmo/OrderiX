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
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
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
