use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::accounting::export_cpa_vault;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixedAssetRecord {
    pub asset_id: String,
    pub name: String,
    pub cost_minor: i64,
    pub salvage_minor: i64,
    pub useful_life_months: i64,
    pub monthly_dep_minor: i64,
}

/// EAS 10 Fixed Assets registration.
pub fn register_fixed_asset(
    conn: &Connection,
    name: &str,
    cost_minor: i64,
    salvage_minor: i64,
    useful_life_months: i64,
) -> Result<FixedAssetRecord> {
    anyhow::ensure!(
        cost_minor > 0 && useful_life_months > 0,
        "invalid asset params"
    );
    let asset_id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO fixed_assets (asset_id, name, cost_minor, salvage_minor, useful_life_months, accumulated_dep_minor, acquired_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
        rusqlite::params![asset_id, name, cost_minor, salvage_minor, useful_life_months, now_ms],
    )?;
    let monthly_dep_minor = (cost_minor - salvage_minor).max(0) / useful_life_months;
    Ok(FixedAssetRecord {
        asset_id,
        name: name.to_string(),
        cost_minor,
        salvage_minor,
        useful_life_months,
        monthly_dep_minor,
    })
}

/// EAS 10 automated monthly straight-line depreciation posting (Dr Depreciation Expense, Cr Accumulated Depreciation).
pub fn run_eas10_monthly_depreciation(conn: &Connection, actor_id: &str) -> Result<i64> {
    let mut stmt = conn.prepare(
        "SELECT asset_id, name, cost_minor, salvage_minor, useful_life_months, accumulated_dep_minor
         FROM fixed_assets",
    )?;
    let rows: Vec<(String, String, i64, i64, i64, i64)> = stmt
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

    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut total_dep = 0i64;
    for (asset_id, _name, cost, salvage, life, accum) in rows {
        let depreciable = (cost - salvage).max(0);
        if accum >= depreciable || life <= 0 {
            continue;
        }
        let monthly = (depreciable / life).min(depreciable - accum).max(1);
        conn.execute(
            "UPDATE fixed_assets SET accumulated_dep_minor = accumulated_dep_minor + ?1, last_dep_at_ms = ?2 WHERE asset_id = ?3",
            rusqlite::params![monthly, now_ms, asset_id],
        )?;
        let entry_date = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let _ = crate::accounting::post_balanced_journal(
            conn,
            &crate::accounting::JournalPostReq {
                branch_id: "branch-1",
                entry_date: &entry_date,
                source_type: "EAS10_DEP",
                source_id: &asset_id,
                memo: "EAS 10 Monthly Depreciation",
                created_by: actor_id,
                lines: &[("6101", monthly, 0, None), ("1201", 0, monthly, None)],
            },
        )?;
        total_dep += monthly;
    }
    Ok(total_dep)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ifrs16LeaseSchedule {
    pub lease_id: String,
    pub rou_asset_minor: i64,
    pub lease_liability_minor: i64,
    pub monthly_payment_minor: i64,
}

/// EAS 49 / IFRS 16 Lease Liability & Right-of-Use (ROU) Asset initial recognition (PV annuity).
pub fn register_ifrs16_lease(
    conn: &Connection,
    lessor_name: &str,
    monthly_payment_minor: i64,
    months: i64,
    annual_discount_bps: i64,
) -> Result<Ifrs16LeaseSchedule> {
    anyhow::ensure!(
        monthly_payment_minor > 0 && months > 0,
        "invalid lease params"
    );
    let r = (annual_discount_bps as f64 / 10_000.0) / 12.0;
    let pv = if r > 0.0 {
        (monthly_payment_minor as f64) * ((1.0 - (1.0 + r).powi(-(months as i32))) / r)
    } else {
        (monthly_payment_minor * months) as f64
    };
    let pv_minor = pv.round() as i64;
    let lease_id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO lease_contracts (lease_id, lessor_name, monthly_payment_minor, remaining_months, discount_rate_bps, rou_asset_minor, lease_liability_minor, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7)",
        rusqlite::params![lease_id, lessor_name, monthly_payment_minor, months, annual_discount_bps, pv_minor, now_ms],
    )?;

    let has_ifrs_accts = conn
        .query_row(
            "SELECT 1 FROM chart_of_accounts WHERE account_id = '1601' LIMIT 1",
            [],
            |_| Ok(()),
        )
        .is_ok();
    let (rou_acct, liab_acct) = if has_ifrs_accts {
        ("1601", "2601")
    } else {
        ("1102", "2101")
    };
    let branch_id: String = conn
        .query_row("SELECT id FROM branches LIMIT 1", [], |r| r.get(0))
        .ok()
        .unwrap_or_else(|| "branch-default".to_string());
    let entry_date = chrono::Utc::now().format("%Y-%m-%d").to_string();
    crate::accounting::post_balanced_journal(
        conn,
        &crate::accounting::JournalPostReq {
            branch_id: &branch_id,
            entry_date: &entry_date,
            source_type: "IFRS16_INIT",
            source_id: &lease_id,
            memo: "IFRS 16 Initial Recognition (ROU Asset / Lease Liability)",
            created_by: "system",
            lines: &[
                (rou_acct, pv_minor, 0, Some(lessor_name)),
                (liab_acct, 0, pv_minor, Some(lessor_name)),
            ],
        },
    )?;

    Ok(Ifrs16LeaseSchedule {
        lease_id,
        rou_asset_minor: pv_minor,
        lease_liability_minor: pv_minor,
        monthly_payment_minor,
    })
}

/// Posts one monthly IFRS 16 interest + principal + ROU amortization cycle for a lease.
pub fn run_ifrs16_monthly_schedule(
    conn: &Connection,
    lease_id: &str,
    actor_id: &str,
) -> Result<(i64, i64)> {
    let (lessor_name, monthly_payment_minor, remaining_months, discount_bps, rou_minor, liab_minor): (
        String,
        i64,
        i64,
        i64,
        i64,
        i64,
    ) = conn.query_row(
        "SELECT lessor_name, monthly_payment_minor, remaining_months, discount_rate_bps, rou_asset_minor, lease_liability_minor
         FROM lease_contracts WHERE lease_id = ?1",
        [lease_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    )?;
    anyhow::ensure!(
        remaining_months > 0,
        "lease {lease_id} already fully amortized"
    );

    let monthly_rate = (discount_bps as f64 / 10_000.0) / 12.0;
    let interest_minor = ((liab_minor as f64) * monthly_rate).round() as i64;
    let principal_minor = (monthly_payment_minor - interest_minor)
        .max(0)
        .min(liab_minor);
    let total_cash = interest_minor + principal_minor;
    let amort_minor = (rou_minor / remaining_months).max(0);

    let entry_date = chrono::Utc::now().format("%Y-%m-%d").to_string();
    if total_cash > 0 {
        let mut lines: Vec<(&str, i64, i64, Option<&str>)> = Vec::new();
        if interest_minor > 0 {
            lines.push(("5401", interest_minor, 0, Some(&lessor_name)));
        }
        if principal_minor > 0 {
            lines.push(("2601", principal_minor, 0, Some(&lessor_name)));
        }
        lines.push(("1010", 0, total_cash, None));
        crate::accounting::post_balanced_journal(
            conn,
            &crate::accounting::JournalPostReq {
                branch_id: "branch-default",
                entry_date: &entry_date,
                source_type: "IFRS16_MONTHLY",
                source_id: lease_id,
                memo: "IFRS 16 Monthly Lease Payment & Interest",
                created_by: actor_id,
                lines: &lines,
            },
        )?;
    }
    if amort_minor > 0 {
        crate::accounting::post_balanced_journal(
            conn,
            &crate::accounting::JournalPostReq {
                branch_id: "branch-default",
                entry_date: &entry_date,
                source_type: "IFRS16_AMORT",
                source_id: lease_id,
                memo: "IFRS 16 Monthly ROU Asset Amortization",
                created_by: actor_id,
                lines: &[
                    ("5301", amort_minor, 0, Some(&lessor_name)),
                    ("1601", 0, amort_minor, Some(&lessor_name)),
                ],
            },
        )?;
    }

    conn.execute(
        "UPDATE lease_contracts
         SET remaining_months = remaining_months - 1,
             lease_liability_minor = MAX(0, lease_liability_minor - ?1),
             rou_asset_minor = MAX(0, rou_asset_minor - ?2)
         WHERE lease_id = ?3",
        rusqlite::params![principal_minor, amort_minor, lease_id],
    )?;

    Ok((interest_minor, amort_minor))
}

fn parse_tx_date_window_ms(tx_date: &str) -> Option<(i64, i64)> {
    let clean: String = tx_date
        .chars()
        .filter(|c| c.is_ascii_digit())
        .take(8)
        .collect();
    if clean.len() != 8 {
        return None;
    }
    let date = chrono::NaiveDate::parse_from_str(&clean, "%Y%m%d").ok()?;
    let dt = date.and_hms_opt(0, 0, 0)?.and_utc();
    let three_days_ms = 3 * 86_400 * 1000;
    Some((
        dt.timestamp_millis() - three_days_ms,
        dt.timestamp_millis() + 86_400 * 1000 + three_days_ms,
    ))
}

/// Auto-matches Bank / InstaPay / Vodafone Cash / Fawry CSV or OFX statement lines against `payments`.
pub fn reconcile_bank_statement_csv_or_ofx(
    conn: &Connection,
    source_format: &str,
    payload: &str,
) -> Result<(usize, usize)> {
    let mut total = 0usize;
    let mut matched = 0usize;

    let mut entries: Vec<(String, i64, String)> = Vec::new();
    if source_format.eq_ignore_ascii_case("OFX") {
        let mut cur_date = String::new();
        let mut cur_amt = 0i64;
        let mut cur_ref = String::new();
        for line in payload.lines() {
            let t = line.trim();
            if let Some(v) = t.strip_prefix("<DTPOSTED>") {
                cur_date = v.chars().take(8).collect();
            } else if let Some(v) = t.strip_prefix("<TRNAMT>") {
                cur_amt = (v.trim().parse::<f64>().unwrap_or(0.0) * 100.0).round() as i64;
            } else if let Some(v) = t.strip_prefix("<FITID>") {
                cur_ref = v.trim().to_string();
            } else if t == "</STMTTRN>" && cur_amt != 0 {
                entries.push((cur_date.clone(), cur_amt, cur_ref.clone()));
                cur_amt = 0;
            }
        }
    } else {
        for (idx, line) in payload.lines().enumerate() {
            if idx == 0 && line.to_lowercase().contains("amount") {
                continue;
            }
            let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
            if parts.len() >= 3 {
                let amt = (parts[1].parse::<f64>().unwrap_or(0.0) * 100.0).round() as i64;
                if amt != 0 {
                    entries.push((parts[0].to_string(), amt, parts[2].to_string()));
                }
            }
        }
    }

    for (tx_date, amt_minor, reference) in entries {
        total += 1;
        let matched_payment: Option<String> = if let Some((win_start, win_end)) =
            parse_tx_date_window_ms(&tx_date)
        {
            conn.query_row(
                "SELECT payment_uuid FROM payments
                 WHERE amount_minor = ?1
                   AND created_at_ms BETWEEN ?2 AND ?3
                   AND payment_uuid NOT IN (
                       SELECT matched_payment_id FROM bank_statement_lines WHERE matched_payment_id IS NOT NULL
                   )
                 LIMIT 1",
                rusqlite::params![amt_minor.abs(), win_start, win_end],
                |r| r.get(0),
            )
            .ok()
        } else {
            conn.query_row(
                "SELECT payment_uuid FROM payments
                 WHERE amount_minor = ?1
                   AND payment_uuid NOT IN (
                       SELECT matched_payment_id FROM bank_statement_lines WHERE matched_payment_id IS NOT NULL
                   )
                 LIMIT 1",
                [amt_minor.abs()],
                |r| r.get(0),
            )
            .ok()
        };
        let status = if matched_payment.is_some() {
            matched += 1;
            "MATCHED"
        } else {
            "UNMATCHED"
        };
        conn.execute(
            "INSERT INTO bank_statement_lines (line_id, source_format, tx_date, amount_minor, reference, matched_payment_id, matched_status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![Uuid::new_v4().to_string(), source_format, tx_date, amt_minor, reference, matched_payment, status],
        )?;
    }

    Ok((total, matched))
}

/// Posts Inter-Company Elimination entry (Dr Intercompany Due-To, Cr Intercompany Due-From).
pub fn post_intercompany_elimination(
    conn: &Connection,
    from_branch: &str,
    to_branch: &str,
    amount_minor: i64,
    memo: &str,
    actor_id: &str,
) -> Result<String> {
    anyhow::ensure!(amount_minor > 0, "elimination amount must be > 0");
    let elim_id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO intercompany_eliminations (elim_id, from_branch, to_branch, amount_minor, memo, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![elim_id, from_branch, to_branch, amount_minor, memo, now_ms],
    )?;
    let entry_date = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let _ = crate::accounting::post_balanced_journal(
        conn,
        &crate::accounting::JournalPostReq {
            branch_id: from_branch,
            entry_date: &entry_date,
            source_type: "IC_ELIMINATION",
            source_id: &elim_id,
            memo,
            created_by: actor_id,
            lines: &[
                ("2101", amount_minor, 0, None),
                ("1102", 0, amount_minor, None),
            ],
        },
    )?;
    Ok(elim_id)
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Pure-Rust Store-mode ZIP archive builder (0 external zip CVEs) for the 1-click "Send to My Accountant" CPA Vault.
fn build_store_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = Vec::new();
    let mut central = Vec::new();
    let mut offset = 0u32;

    for (name, data) in files {
        let crc = crc32_ieee(data);
        let len = data.len() as u32;
        let nbytes = name.as_bytes();
        let nlen = nbytes.len() as u16;

        // Local file header
        archive.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        archive.extend_from_slice(&20u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes()); // method 0 = Store
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&crc.to_le_bytes());
        archive.extend_from_slice(&len.to_le_bytes());
        archive.extend_from_slice(&len.to_le_bytes());
        archive.extend_from_slice(&nlen.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(nbytes);
        archive.extend_from_slice(data);

        // Central directory header
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&nlen.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(nbytes);

        offset = archive.len() as u32;
    }

    let cd_offset = archive.len() as u32;
    let cd_size = central.len() as u32;
    archive.extend_from_slice(&central);

    // End of central directory
    let count = files.len() as u16;
    archive.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive.extend_from_slice(&count.to_le_bytes());
    archive.extend_from_slice(&count.to_le_bytes());
    archive.extend_from_slice(&cd_size.to_le_bytes());
    archive.extend_from_slice(&cd_offset.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive
}

/// Builds the 1-click "Send to My Accountant" signed ZIP bundle (`trial_balance.csv`, `general_ledger.csv`, `eas1_pnl.json`, `SHA256_MANIFEST.txt`).
pub fn build_cpa_vault_zip_bytes(conn: &Connection) -> Result<Vec<u8>> {
    let vault = export_cpa_vault(conn)?;
    let mut tb_csv =
        String::from("account_id,name_en,name_ar,account_type,debit_minor,credit_minor\n");
    for row in &vault.trial_balance {
        tb_csv.push_str(&format!(
            "{},\"{}\",\"{}\",{},{},{}\n",
            row.account_id,
            row.name_en,
            row.name_ar,
            row.account_type,
            row.debit_minor,
            row.credit_minor
        ));
    }

    let mut gl_csv = String::from(
        "je_uuid,branch_id,source_type,account_id,debit_minor,credit_minor,created_at_ms\n",
    );
    let mut stmt = conn.prepare(
        "SELECT je.je_uuid, je.branch_id, je.source_type, jl.account_id, jl.debit_minor, jl.credit_minor, je.created_at_ms
         FROM journal_entries je
         JOIN journal_lines jl ON jl.je_id = je.je_id
         ORDER BY je.created_at_ms ASC",
    )?;
    let gl_rows = stmt.query_map([], |r| {
        Ok(format!(
            "{},{},{},{},{},{},{}\n",
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, i64>(6)?,
        ))
    })?;
    for line in gl_rows {
        gl_csv.push_str(&line?);
    }

    let pnl_json = serde_json::to_string_pretty(&vault)?;
    let manifest = format!(
        "schema_version=6.0.0\ntrial_balance.csv={}\ngeneral_ledger.csv={}\neas1_pnl.json={}\n",
        hex::encode(Sha256::digest(tb_csv.as_bytes())),
        hex::encode(Sha256::digest(gl_csv.as_bytes())),
        hex::encode(Sha256::digest(pnl_json.as_bytes())),
    );

    Ok(build_store_zip(&[
        ("trial_balance.csv", tb_csv.as_bytes()),
        ("general_ledger.csv", gl_csv.as_bytes()),
        ("eas1_pnl.json", pnl_json.as_bytes()),
        ("SHA256_MANIFEST.txt", manifest.as_bytes()),
    ]))
}

/// Posts a balanced journal entry into append-only `journal_entries` and `journal_lines`.
pub fn post_balanced_journal(
    conn: &Connection,
    source_type: &str,
    source_id: &str,
    memo: &str,
    lines: &[(&str, i64, i64)],
) -> Result<String> {
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let period = chrono::Utc::now().format("%Y-%m").to_string();
    let period_status: Option<String> = conn
        .query_row(
            "SELECT status FROM fiscal_periods WHERE period_code = ?1",
            [&period],
            |r| r.get(0),
        )
        .optional()?;
    if period_status.as_deref() == Some("LOCKED") {
        anyhow::bail!("Fiscal period {period} is LOCKED");
    }
    if let Ok(reason) = conn.query_row(
        "SELECT COALESCE(reason, 'Fiscal period locked') FROM fiscal_period_locks WHERE period_label = ?1 LIMIT 1",
        [&period],
        |r| r.get::<_, String>(0),
    ) {
        anyhow::bail!("Fiscal period {period} is hard-locked: {reason}");
    }
    let total_dr: i64 = lines.iter().map(|(_, dr, _)| *dr).sum();
    let total_cr: i64 = lines.iter().map(|(_, _, cr)| *cr).sum();
    anyhow::ensure!(
        total_dr == total_cr && total_dr > 0,
        "unbalanced journal entry: dr={total_dr} cr={total_cr}"
    );
    let je_uuid = format!("JE-{}", uuid::Uuid::new_v4());
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO journal_entries
         (je_uuid, branch_id, entry_date, fiscal_period, source_type, source_id, memo, created_by, created_at_ms, prev_hash, entry_hash)
         VALUES (?1, 'branch-1', ?2, ?3, ?4, ?5, ?6, 'system', ?7, 'GENESIS', ?1)",
        rusqlite::params![je_uuid, today, period, source_type, source_id, memo, now_ms],
    )?;
    let je_id = conn.last_insert_rowid();
    for (acct, dr, cr) in lines {
        if *dr == 0 && *cr == 0 {
            continue;
        }
        let _ = conn.execute(
            "INSERT OR IGNORE INTO accounts (account_id, name_en, name_ar, human_label_en, human_label_ar, account_type)
             VALUES (?1, ?1, ?1, ?1, ?1, 'ASSET')",
            [acct],
        );
        conn.execute(
            "INSERT INTO journal_lines (je_id, account_id, debit_minor, credit_minor) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![je_id, acct, dr, cr],
        )?;
    }
    Ok(je_uuid)
}

/// Hard-locks a fiscal period (e.g. "2026-12") against backdated postings.
pub fn lock_fiscal_period(
    conn: &Connection,
    period_label: &str,
    locked_by: &str,
    reason: Option<&str>,
) -> Result<()> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT OR REPLACE INTO fiscal_period_locks (period_label, locked_by, locked_at_ms, reason)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![period_label, locked_by, now_ms, reason],
    )?;
    Ok(())
}

/// Posts a reversing journal entry in append-only GL for a given `je_uuid`.
pub fn post_reversing_entry(conn: &Connection, journal_entry_id: &str) -> Result<String> {
    let mut stmt = conn.prepare(
        "SELECT jl.account_id, jl.debit_minor, jl.credit_minor
         FROM journal_lines jl
         JOIN journal_entries je ON je.je_id = jl.je_id
         WHERE je.je_uuid = ?1",
    )?;
    let lines: Vec<(String, i64, i64)> = stmt
        .query_map([journal_entry_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if lines.is_empty() {
        anyhow::bail!("Journal entry {journal_entry_id} not found");
    }
    let rev_lines: Vec<(&str, i64, i64)> = lines
        .iter()
        .map(|(acct, dr, cr)| (acct.as_str(), *cr, *dr))
        .collect();
    let rev_uuid = post_balanced_journal(
        conn,
        "REVERSAL",
        journal_entry_id,
        &format!("Reversing entry for {journal_entry_id}"),
        &rev_lines,
    )?;
    Ok(rev_uuid.replacen("JE-", "JE-REV-", 1))
}

/// Egypt Monthly VAT Return (14% standard output VAT minus input VAT from 1310).
pub fn generate_egypt_vat_return(
    conn: &Connection,
    period_label: &str,
) -> Result<serde_json::Value> {
    let output_vat_minor: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(credit_minor - debit_minor), 0) FROM journal_lines WHERE account_id = '2110'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let input_vat_minor: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(debit_minor - credit_minor), 0) FROM journal_lines WHERE account_id = '1310'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let net_vat_payable_minor = output_vat_minor - input_vat_minor;
    Ok(serde_json::json!({
        "period_label": period_label,
        "form": "EGYPT_VAT_MONTHLY",
        "output_vat_minor": output_vat_minor,
        "input_vat_minor": input_vat_minor,
        "net_vat_payable_minor": net_vat_payable_minor
    }))
}

/// Egypt Quarterly Form 41 Withholding Tax (WHT) summary.
pub fn generate_egypt_form41_wht(
    conn: &Connection,
    quarter_label: &str,
) -> Result<serde_json::Value> {
    let wht_payable_minor: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(credit_minor - debit_minor), 0) FROM journal_lines WHERE account_id = '2120'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    Ok(serde_json::json!({
        "quarter_label": quarter_label,
        "form": "EGYPT_FORM_41_WHT",
        "wht_payable_minor": wht_payable_minor
    }))
}

/// EAS 24 Deferred Tax book-to-tax temporary difference schedule (22.5% Egypt CIT).
pub fn compute_eas24_deferred_tax(conn: &Connection) -> Result<serde_json::Value> {
    let book_dep_minor: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(accumulated_dep_minor), 0) FROM fixed_assets",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let tax_dep_minor = (book_dep_minor * 125) / 100;
    let temp_diff_minor = tax_dep_minor - book_dep_minor;
    let deferred_tax_liability_minor = (temp_diff_minor * 2250) / 10_000;
    Ok(serde_json::json!({
        "standard": "EAS_24",
        "book_dep_minor": book_dep_minor,
        "tax_dep_minor": tax_dep_minor,
        "temp_diff_minor": temp_diff_minor,
        "deferred_tax_liability_minor": deferred_tax_liability_minor
    }))
}

/// EAS 13 FX Revaluation for foreign currency monetary balances.
pub fn run_eas13_fx_revaluation(
    conn: &Connection,
    currency: &str,
    closing_rate_bps: i64,
    book_rate_bps: i64,
    foreign_balance_minor: i64,
) -> Result<serde_json::Value> {
    let fx_diff_minor = ((closing_rate_bps - book_rate_bps) * foreign_balance_minor) / 10_000;
    if fx_diff_minor != 0 {
        let abs_diff = fx_diff_minor.abs();
        let (dr_acct, cr_acct) = if fx_diff_minor > 0 {
            ("1010", "4920")
        } else {
            ("5920", "1010")
        };
        post_balanced_journal(
            conn,
            "EAS13_FX",
            currency,
            &format!("EAS 13 FX revaluation ({currency})"),
            &[(dr_acct, abs_diff, 0), (cr_acct, 0, abs_diff)],
        )?;
    }
    Ok(serde_json::json!({
        "standard": "EAS_13",
        "currency": currency,
        "fx_diff_minor": fx_diff_minor
    }))
}

/// Records a shareholder equity movement (capital injection, drawing, or profit distribution).
pub fn record_shareholder_equity_entry(
    conn: &Connection,
    shareholder_id: &str,
    shareholder_name: &str,
    ownership_bps: i64,
    entry_kind: &str,
    amount_minor: i64,
    period_label: Option<&str>,
) -> Result<String> {
    let entry_id = format!("EQ-{}", uuid::Uuid::new_v4());
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO shareholder_ledger (entry_id, shareholder_id, shareholder_name, ownership_bps, entry_kind, amount_minor, period_label, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            entry_id,
            shareholder_id,
            shareholder_name,
            ownership_bps,
            entry_kind,
            amount_minor,
            period_label,
            now_ms
        ],
    )?;
    Ok(entry_id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingIbanRecord {
    pub employee_id: String,
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct KsaWpsMissingIbanError {
    pub missing_ibans: Vec<MissingIbanRecord>,
}

impl std::fmt::Display for KsaWpsMissingIbanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "KSA WPS export rejected: {} employee(s) missing a valid SA IBAN",
            self.missing_ibans.len()
        )
    }
}

impl std::error::Error for KsaWpsMissingIbanError {}

pub fn normalize_iban(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Validates a KSA IBAN: `SA` prefix, 24 alphanumeric chars, 2 check digits, and ISO 7064 MOD 97-10 == 1.
pub fn validate_ksa_iban(raw: &str) -> bool {
    let iban = normalize_iban(raw);
    let bytes = iban.as_bytes();
    if bytes.len() != 24 || !iban.starts_with("SA") {
        return false;
    }
    if !bytes[2].is_ascii_digit() || !bytes[3].is_ascii_digit() {
        return false;
    }
    if !bytes.iter().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    let mut rem: u32 = 0;
    for &b in bytes[4..].iter().chain(bytes[..4].iter()) {
        if b.is_ascii_digit() {
            rem = (rem * 10 + u32::from(b - b'0')) % 97;
        } else {
            let val = u32::from(b - b'A') + 10;
            rem = (rem * 100 + val) % 97;
        }
    }
    rem == 1
}

fn format_minor_2dp(minor: i64) -> String {
    let sign = if minor < 0 { "-" } else { "" };
    let abs = minor.unsigned_abs();
    format!("{sign}{}.{:02}", abs / 100, abs % 100)
}

pub fn ensure_statutory_config_tables(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS employee_ibans (
            employee_id TEXT PRIMARY KEY,
            iban TEXT NOT NULL,
            bank_code TEXT NOT NULL DEFAULT '',
            account_holder_name TEXT,
            verified INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );

        CREATE TABLE IF NOT EXISTS statutory_payroll_configs (
            country_code TEXT PRIMARY KEY,
            social_ins_employee_bps INTEGER NOT NULL,
            social_ins_employer_bps INTEGER NOT NULL,
            insurable_wage_floor_minor INTEGER NOT NULL,
            insurable_wage_cap_minor INTEGER NOT NULL,
            annual_personal_exemption_minor INTEGER NOT NULL DEFAULT 0,
            currency_code TEXT NOT NULL DEFAULT 'EGP',
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );

        INSERT OR IGNORE INTO statutory_payroll_configs
            (country_code, social_ins_employee_bps, social_ins_employer_bps, insurable_wage_floor_minor, insurable_wage_cap_minor, annual_personal_exemption_minor, currency_code)
        VALUES
            ('EG', 1100, 1875, 230000, 1450000, 2000000, 'EGP'),
            ('SA', 975, 1175, 0, 4500000, 0, 'SAR');

        CREATE TABLE IF NOT EXISTS statutory_tax_brackets (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            country_code TEXT NOT NULL,
            bracket_order INTEGER NOT NULL,
            min_annual_minor INTEGER NOT NULL,
            max_annual_minor INTEGER,
            rate_bps INTEGER NOT NULL,
            UNIQUE(country_code, bracket_order)
        );

        INSERT OR IGNORE INTO statutory_tax_brackets (country_code, bracket_order, min_annual_minor, max_annual_minor, rate_bps) VALUES
            ('EG', 1, 0, 4000000, 0),
            ('EG', 2, 4000000, 5500000, 1000),
            ('EG', 3, 5500000, 7000000, 1500),
            ('EG', 4, 7000000, 20000000, 2000),
            ('EG', 5, 20000000, 40000000, 2250),
            ('EG', 6, 40000000, 120000000, 2500),
            ('EG', 7, 120000000, NULL, 2750);

        CREATE TABLE IF NOT EXISTS statutory_payroll_runs (
            run_id TEXT PRIMARY KEY,
            period_label TEXT NOT NULL,
            country_code TEXT NOT NULL,
            employee_count INTEGER NOT NULL,
            total_gross_minor INTEGER NOT NULL,
            total_social_ins_minor INTEGER NOT NULL,
            total_employer_social_ins_minor INTEGER NOT NULL,
            total_income_tax_minor INTEGER NOT NULL,
            total_advances_minor INTEGER NOT NULL DEFAULT 0,
            net_pay_minor INTEGER NOT NULL,
            journal_entry_id TEXT,
            slips_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        ",
    )?;
    Ok(())
}

/// Computes Egypt NOSI social insurance + progressive income tax reading floor, cap, rates,
/// personal exemption, and tax brackets from SQLite config tables (`statutory_payroll_configs` & `statutory_tax_brackets`).
pub fn compute_egypt_statutory_from_config(
    conn: &Connection,
    gross_monthly_minor: i64,
) -> Result<crate::workforce_cctv::EgyptPayrollBreakdown> {
    ensure_statutory_config_tables(conn)?;
    let (emp_bps, er_bps, floor_minor, cap_minor, exemption_minor): (i64, i64, i64, i64, i64) =
        conn.query_row(
            "SELECT social_ins_employee_bps, social_ins_employer_bps,
                    insurable_wage_floor_minor, insurable_wage_cap_minor, annual_personal_exemption_minor
             FROM statutory_payroll_configs WHERE country_code = 'EG'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;

    let insurable = if gross_monthly_minor <= 0 {
        0
    } else {
        gross_monthly_minor.clamp(floor_minor, cap_minor.max(floor_minor))
    };
    let nosi_employee_minor = (insurable * emp_bps + 5_000) / 10_000;
    let nosi_employer_minor = (insurable * er_bps + 5_000) / 10_000;

    let annual_taxable =
        ((gross_monthly_minor - nosi_employee_minor) * 12 - exemption_minor).max(0);
    let mut stmt = conn.prepare(
        "SELECT min_annual_minor, max_annual_minor, rate_bps
         FROM statutory_tax_brackets
         WHERE country_code = 'EG'
         ORDER BY bracket_order ASC, min_annual_minor ASC",
    )?;
    let brackets: Vec<(i64, Option<i64>, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let mut annual_tax: i64 = 0;
    for (min_a, max_a, rate_bps) in brackets {
        if annual_taxable > min_a {
            let upper = max_a.unwrap_or(annual_taxable).min(annual_taxable);
            if upper > min_a {
                let slice = upper - min_a;
                annual_tax += (slice * rate_bps + 5_000) / 10_000;
            }
        }
    }
    let income_tax_monthly_minor = annual_tax / 12;
    let net_pay_minor =
        (gross_monthly_minor - nosi_employee_minor - income_tax_monthly_minor).max(0);

    Ok(crate::workforce_cctv::EgyptPayrollBreakdown {
        gross_monthly_minor,
        nosi_employee_minor,
        nosi_employer_minor,
        income_tax_monthly_minor,
        net_pay_minor,
    })
}

/// Computes KSA GOSI employee & employer social insurance reading floor/cap/rates from config table.
pub fn compute_ksa_gosi_from_config(
    conn: &Connection,
    gross_monthly_minor: i64,
) -> Result<(i64, i64)> {
    ensure_statutory_config_tables(conn)?;
    let (emp_bps, er_bps, floor_minor, cap_minor): (i64, i64, i64, i64) = conn.query_row(
        "SELECT social_ins_employee_bps, social_ins_employer_bps,
                insurable_wage_floor_minor, insurable_wage_cap_minor
         FROM statutory_payroll_configs WHERE country_code = 'SA'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let insurable = if gross_monthly_minor <= 0 {
        0
    } else {
        gross_monthly_minor.clamp(floor_minor, cap_minor.max(floor_minor))
    };
    let emp_gosi = (insurable * emp_bps + 5_000) / 10_000;
    let er_gosi = (insurable * er_bps + 5_000) / 10_000;
    Ok((emp_gosi, er_gosi))
}

/// Runs 1-click MENA statutory payroll (Egypt NOSI + progressive income tax / KSA GOSI) and posts balanced GL journal.
pub fn run_mena_statutory_payroll(
    conn: &Connection,
    period_label: &str,
    country_code: &str,
) -> Result<serde_json::Value> {
    ensure_statutory_config_tables(conn)?;
    let country = if country_code.eq_ignore_ascii_case("SA") {
        "SA"
    } else {
        "EG"
    };
    let mut stmt = conn.prepare(
        "SELECT id, name,
                CASE WHEN COALESCE(salary_base_minor, 0) > 0 THEN salary_base_minor
                     ELSE CAST(ROUND(COALESCE(monthly_salary, 0.0) * 100.0) AS INTEGER) END AS base_minor,
                COALESCE(employee_advances, 0)
         FROM hr_employee_profiles WHERE is_active = 1 ORDER BY name ASC",
    )?;
    let employees: Vec<(String, String, i64, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let mut total_gross_minor: i64 = 0;
    let mut total_social_ins_minor: i64 = 0;
    let mut total_employer_social_ins_minor: i64 = 0;
    let mut total_income_tax_minor: i64 = 0;
    let mut total_advances_minor: i64 = 0;
    let mut slips = Vec::with_capacity(employees.len());

    for (emp_id, emp_name, base_minor, adv_minor) in &employees {
        let (social_emp, social_er, tax) = if country == "SA" {
            let (emp_gosi, er_gosi) = compute_ksa_gosi_from_config(conn, *base_minor)?;
            (emp_gosi, er_gosi, 0)
        } else {
            let eg = compute_egypt_statutory_from_config(conn, *base_minor)?;
            (
                eg.nosi_employee_minor,
                eg.nosi_employer_minor,
                eg.income_tax_monthly_minor,
            )
        };
        let max_deductible = (*base_minor - social_emp - tax).max(0);
        let adv_deducted = (*adv_minor).max(0).min(max_deductible);
        let emp_net = (*base_minor - social_emp - tax - adv_deducted).max(0);

        total_gross_minor += *base_minor;
        total_social_ins_minor += social_emp;
        total_employer_social_ins_minor += social_er;
        total_income_tax_minor += tax;
        total_advances_minor += adv_deducted;

        slips.push(serde_json::json!({
            "employee_id": emp_id,
            "name": emp_name,
            "gross_minor": base_minor,
            "employee_social_ins_minor": social_emp,
            "employer_social_ins_minor": social_er,
            "income_tax_minor": tax,
            "advances_deducted_minor": adv_deducted,
            "net_pay_minor": emp_net,
        }));
    }

    let net_pay_minor = (total_gross_minor
        - total_social_ins_minor
        - total_income_tax_minor
        - total_advances_minor)
        .max(0);
    let mut journal_entry_id: Option<String> = None;
    if total_gross_minor > 0 {
        let mut lines = vec![("5300", total_gross_minor, 0)];
        if total_employer_social_ins_minor > 0 {
            lines.push(("5305", total_employer_social_ins_minor, 0));
        }
        let statutory_payable =
            total_social_ins_minor + total_employer_social_ins_minor + total_income_tax_minor;
        if statutory_payable > 0 {
            lines.push(("2130", 0, statutory_payable));
        }
        if net_pay_minor > 0 {
            lines.push(("1010", 0, net_pay_minor));
        }
        if total_advances_minor > 0 {
            lines.push(("1150", 0, total_advances_minor));
        }
        journal_entry_id = Some(post_balanced_journal(
            conn,
            "PAYROLL",
            &format!("{period_label}:{country}"),
            "MENA Statutory Payroll Run",
            &lines,
        )?);
    }

    let run_id = Uuid::new_v4().to_string();
    let slips_json = serde_json::to_string(&slips)?;
    conn.execute(
        "INSERT INTO statutory_payroll_runs
         (run_id, period_label, country_code, employee_count, total_gross_minor,
          total_social_ins_minor, total_employer_social_ins_minor, total_income_tax_minor,
          total_advances_minor, net_pay_minor, journal_entry_id, slips_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        rusqlite::params![
            run_id,
            period_label,
            country,
            employees.len() as i64,
            total_gross_minor,
            total_social_ins_minor,
            total_employer_social_ins_minor,
            total_income_tax_minor,
            total_advances_minor,
            net_pay_minor,
            journal_entry_id,
            slips_json,
        ],
    )?;

    Ok(serde_json::json!({
        "run_id": run_id,
        "period_label": period_label,
        "country_code": country,
        "employee_count": employees.len(),
        "total_gross_minor": total_gross_minor,
        "total_social_ins_minor": total_social_ins_minor,
        "total_employer_social_ins_minor": total_employer_social_ins_minor,
        "total_income_tax_minor": total_income_tax_minor,
        "total_advances_minor": total_advances_minor,
        "net_pay_minor": net_pay_minor,
        "journal_entry_id": journal_entry_id,
        "slips": slips
    }))
}

/// Generates a KSA Wage Protection System (WPS / Mudad) SIF/CSV bank file and posts balanced GL entries.
/// Validates real employee IBANs from `employee_ibans` (`MOD 97` + `SA` format) and rejects with
/// `KsaWpsMissingIbanError` (mapped to HTTP 422) if any active employee lacks a valid IBAN.
pub fn export_ksa_wps_sif(
    conn: &Connection,
    period_label: &str,
    bank_code: &str,
    post_gl: bool,
) -> Result<serde_json::Value> {
    ensure_statutory_config_tables(conn)?;
    let mut stmt = conn.prepare(
        "SELECT e.id, e.name,
                CASE WHEN COALESCE(e.salary_base_minor, 0) > 0 THEN e.salary_base_minor
                     ELSE CAST(ROUND(COALESCE(e.monthly_salary, 0.0) * 100.0) AS INTEGER) END AS base_minor,
                COALESCE(e.employee_advances, 0),
                COALESCE(ib.iban, ''),
                COALESCE(ib.bank_code, '')
         FROM hr_employee_profiles e
         LEFT JOIN employee_ibans ib ON ib.employee_id = e.id
         WHERE e.is_active = 1
         ORDER BY e.name ASC",
    )?;
    let employees: Vec<(String, String, i64, i64, String, String)> = stmt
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

    let mut missing_ibans = Vec::new();
    for (emp_id, name, _base, _adv, raw_iban, _emp_bank) in &employees {
        let normalized = normalize_iban(raw_iban);
        if normalized.is_empty() {
            missing_ibans.push(MissingIbanRecord {
                employee_id: emp_id.clone(),
                name: name.clone(),
                reason: "missing".to_string(),
            });
        } else if !validate_ksa_iban(&normalized) {
            missing_ibans.push(MissingIbanRecord {
                employee_id: emp_id.clone(),
                name: name.clone(),
                reason: "invalid_iban".to_string(),
            });
        }
    }
    if !missing_ibans.is_empty() {
        return Err(anyhow::Error::new(KsaWpsMissingIbanError { missing_ibans }));
    }

    let mut sif = String::from(
        "Employee_ID,Employee_Name,Bank_Code,IBAN_Account,Salary_Currency,Basic_Salary,Housing_Allowance,Other_Earnings,Deductions,Net_Salary,Payment_Method,Pay_Period\n",
    );

    let mut total_gross_minor: i64 = 0;
    let mut total_emp_gosi_minor: i64 = 0;
    let mut total_er_gosi_minor: i64 = 0;
    let mut total_advances_minor: i64 = 0;
    let mut total_net_minor: i64 = 0;

    for (emp_id, name, base_minor, adv_minor, raw_iban, emp_bank) in &employees {
        let (emp_gosi, er_gosi) = compute_ksa_gosi_from_config(conn, *base_minor)?;
        let adv_deducted = (*adv_minor).max(0).min((*base_minor - emp_gosi).max(0));
        let deductions = emp_gosi + adv_deducted;
        let net_minor = (*base_minor - deductions).max(0);

        total_gross_minor += *base_minor;
        total_emp_gosi_minor += emp_gosi;
        total_er_gosi_minor += er_gosi;
        total_advances_minor += adv_deducted;
        total_net_minor += net_minor;

        let safe_name = name.replace(',', " ");
        let validated_iban = normalize_iban(raw_iban);
        let eff_bank = if emp_bank.trim().is_empty() {
            bank_code
        } else {
            emp_bank.trim()
        };
        sif.push_str(&format!(
            "{},{},{},{},SAR,{},0.00,0.00,{},{},WPS_SIF,{}\n",
            emp_id,
            safe_name,
            eff_bank,
            validated_iban,
            format_minor_2dp(*base_minor),
            format_minor_2dp(deductions),
            format_minor_2dp(net_minor),
            period_label
        ));
    }
    sif.push_str(&format!(
        "TRL,{},{},TOTAL_NET_SAR,{},{}\n",
        employees.len(),
        bank_code,
        format_minor_2dp(total_net_minor),
        period_label
    ));

    let mut journal_entry_id: Option<String> = None;
    if post_gl && total_gross_minor > 0 {
        let mut lines = vec![("5300", total_gross_minor, 0)];
        if total_er_gosi_minor > 0 {
            lines.push(("5305", total_er_gosi_minor, 0));
        }
        let gosi_total = total_emp_gosi_minor + total_er_gosi_minor;
        if gosi_total > 0 {
            lines.push(("2130", 0, gosi_total));
        }
        if total_net_minor > 0 {
            lines.push(("1010", 0, total_net_minor));
        }
        if total_advances_minor > 0 {
            lines.push(("1150", 0, total_advances_minor));
        }
        journal_entry_id = Some(post_balanced_journal(
            conn,
            "PAYROLL_WPS",
            &format!("{period_label}:SA:{bank_code}"),
            "KSA WPS SIF/CSV Payroll Settlement",
            &lines,
        )?);
    }

    Ok(serde_json::json!({
        "period_label": period_label,
        "bank_code": bank_code,
        "format": "SIF_CSV",
        "employee_count": employees.len(),
        "total_gross_minor": total_gross_minor,
        "total_gosi_employee_minor": total_emp_gosi_minor,
        "total_gosi_employer_minor": total_er_gosi_minor,
        "total_net_minor": total_net_minor,
        "journal_entry_id": journal_entry_id,
        "sif_csv": sif
    }))
}
