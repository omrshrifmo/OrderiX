use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgyptPayrollBreakdown {
    pub gross_monthly_minor: i64,
    pub nosi_employee_minor: i64, // 11% employee share
    pub nosi_employer_minor: i64, // 18.75% employer share
    pub income_tax_monthly_minor: i64,
    pub net_pay_minor: i64,
}

/// Computes Egypt NOSI social insurance (11% employee / 18.75% employer) + progressive monthly salary tax.
pub fn compute_egypt_statutory_payroll(gross_monthly_minor: i64) -> EgyptPayrollBreakdown {
    let insurable = gross_monthly_minor.clamp(230_000, 1_450_000);
    let nosi_employee_minor = (insurable * 1100 + 5_000) / 10_000;
    let nosi_employer_minor = (insurable * 1875 + 5_000) / 10_000;

    let annual_taxable = ((gross_monthly_minor - nosi_employee_minor) * 12 - 2_000_000).max(0);
    let annual_tax = if annual_taxable <= 4_000_000 {
        0
    } else if annual_taxable <= 5_500_000 {
        ((annual_taxable - 4_000_000) * 10) / 100
    } else if annual_taxable <= 7_000_000 {
        150_000 + ((annual_taxable - 5_500_000) * 15) / 100
    } else {
        375_000 + ((annual_taxable - 7_000_000) * 20) / 100
    };
    let income_tax_monthly_minor = annual_tax / 12;
    let net_pay_minor = gross_monthly_minor - nosi_employee_minor - income_tax_monthly_minor;

    EgyptPayrollBreakdown {
        gross_monthly_minor,
        nosi_employee_minor,
        nosi_employer_minor,
        income_tax_monthly_minor,
        net_pay_minor,
    }
}

/// Computes GCC End-of-Service Benefits (EOSB) total accrued liability in i64 minor units.
pub fn compute_gcc_eosb_minor(basic_monthly_minor: i64, years_of_service_bps: i64) -> i64 {
    // First 5 years: 0.5 month/year; >5 years: 1.0 month/year (years in basis points: 10000 = 1.0 year)
    let first_five = years_of_service_bps.min(50_000);
    let after_five = (years_of_service_bps - 50_000).max(0);
    let months_entitled_bps = (first_five / 2) + after_five;
    (basic_monthly_minor * months_entitled_bps) / 10_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CctvEventIngestReq {
    pub camera_id: String,
    pub event_kind: String, // DRAWER_NO_SALE | VOID | HIGH_DISCOUNT | TEMP_BREACH
    pub pos_entity_type: Option<String>,
    pub pos_entity_id: Option<String>,
    pub rtsp_bookmark: String,
    pub retention_days: Option<i64>,
}

/// Tier 0/1 event-only CCTV/sensor ingestion (< 5 MB RAM) with PDPL retention expiry.
pub fn record_cctv_event_link(conn: &Connection, req: &CctvEventIngestReq) -> Result<i64> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let days = req.retention_days.unwrap_or(14).clamp(1, 30);
    let purge_after_ms = now_ms + days * 24 * 3600 * 1000;
    conn.execute(
        "INSERT INTO cctv_event_links (camera_id, event_kind, pos_entity_type, pos_entity_id, clip_start_ms, clip_end_ms, rtsp_bookmark, purge_after_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            req.camera_id,
            req.event_kind,
            req.pos_entity_type,
            req.pos_entity_id,
            now_ms - 5_000,
            now_ms + 10_000,
            req.rtsp_bookmark,
            purge_after_ms
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn purge_expired_cctv_links(conn: &Connection, now_ms: i64) -> Result<usize> {
    let deleted = conn.execute(
        "DELETE FROM cctv_event_links WHERE purge_after_ms <= ?1",
        [now_ms],
    )?;
    Ok(deleted)
}

/// Checks if a given role is authorized for a route prefix per docs/route-permission-matrix.md.
pub fn is_role_authorized_for_route(role: &str, route_prefix: &str) -> bool {
    match route_prefix {
        "/api/health" | "/api/auth" | "/lite" => true,
        "/api/orders" | "/api/payments" => {
            matches!(role, "CASHIER" | "SHIFT_MANAGER" | "GM" | "OWNER" | "JOKER")
        }
        "/api/orders/refund" => matches!(role, "SHIFT_MANAGER" | "GM" | "OWNER"),
        "/api/kds" => matches!(
            role,
            "BARISTA" | "KITCHEN" | "SHIASH" | "RUNNER" | "SHIFT_MANAGER" | "GM" | "OWNER"
        ),
        "/api/bom" | "/api/supplies" => matches!(role, "BOM_MANAGER" | "GM" | "OWNER"),
        "/api/accounting" | "/api/cpa-vault" => matches!(role, "ACCOUNTANT" | "OWNER"),
        "/api/admin" | "/api/license" | "/api/backup" => role == "OWNER",
        _ => role == "OWNER",
    }
}
