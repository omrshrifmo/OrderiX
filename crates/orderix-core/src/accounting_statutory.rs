use anyhow::Result;
use rusqlite::Connection;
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
