use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgyptPayrollBreakdown {
    pub gross_monthly_minor: i64,
    pub nosi_employee_minor: i64,
    pub nosi_employer_minor: i64,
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

/// Spawns the scheduled background Tokio PDPL `purge_after_ms` auto-purge worker for CCTV event links.
pub fn spawn_cctv_pdpl_purge_worker(db_path: PathBuf) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        loop {
            ticker.tick().await;
            let path = db_path.clone();
            let _ = tokio::task::spawn_blocking(move || -> Result<usize> {
                let conn = Connection::open(path)?;
                let _ = conn.busy_timeout(Duration::from_millis(2000));
                let now_ms = chrono::Utc::now().timestamp_millis();
                purge_expired_cctv_links(&conn, now_ms)
            })
            .await;
        }
    })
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

/// Zero-Experience Guided SOP / Shift Checklist creation & completion.
pub fn complete_sop_checklist(
    conn: &Connection,
    role: &str,
    shift_phase: &str,
    steps: &[String],
    employee_id: &str,
) -> Result<String> {
    let checklist_id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO sop_checklists (checklist_id, role, shift_phase, steps_json, completed_by, completed_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            checklist_id,
            role,
            shift_phase,
            serde_json::to_string(steps)?,
            employee_id,
            now_ms
        ],
    )?;
    Ok(checklist_id)
}

/// Mistake-Triggered Micro-Learning LMS assignment & completion.
pub fn trigger_lms_micro_lesson(
    conn: &Connection,
    employee_id: &str,
    trigger_mistake: &str,
    score: i64,
) -> Result<String> {
    let module_id = format!("LMS-{}", trigger_mistake.to_uppercase());
    let (title_en, title_ar) = match trigger_mistake.to_uppercase().as_str() {
        "VOID_ABUSE" => ("Void & Cancellation Controls", "ضوابط الإلغاء والمرتجعات"),
        "CASH_VARIANCE" => ("Cash Drawer Balancing SOP", "إجراءات مطابقة الدرج النقدي"),
        _ => (
            "POS Accuracy & Customer Handoff",
            "دقة نقطة البيع وتسليم الطلب",
        ),
    };
    conn.execute(
        "INSERT OR IGNORE INTO lms_modules (module_id, trigger_mistake, title_en, title_ar, lesson_md, pass_score)
         VALUES (?1, ?2, ?3, ?4, 'Verify tender and customer confirmation before closing order.', 80)",
        rusqlite::params![module_id, trigger_mistake, title_en, title_ar],
    )?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO lms_completions (employee_id, module_id, score, completed_at_ms)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![employee_id, module_id, score, now_ms],
    )?;
    Ok(module_id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmployeeKpiOkr {
    pub employee_id: String,
    pub period_label: String,
    pub orders_handled: i64,
    pub avg_ticket_minor: i64,
    pub void_rate_bps: i64,
    pub sop_score: i64,
}

/// Aggregates live Dual Business & Individual Human KPIs/OKRs into `employee_kpis_okrs`.
pub fn refresh_employee_kpis_okrs(
    conn: &Connection,
    employee_id: &str,
    period_label: &str,
) -> Result<EmployeeKpiOkr> {
    let (orders_handled, avg_ticket_minor, cancelled): (i64, i64, i64) = conn.query_row(
        "SELECT COUNT(*),
                COALESCE(CAST(ROUND(AVG(total * 100.0)) AS INTEGER), 0),
                COALESCE(SUM(CASE WHEN status = 'cancelled' THEN 1 ELSE 0 END), 0)
         FROM orders WHERE user_id = ?1",
        [employee_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let void_rate_bps = if orders_handled > 0 {
        (cancelled * 10_000) / orders_handled
    } else {
        0
    };
    let sop_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sop_checklists WHERE completed_by = ?1",
        [employee_id],
        |r| r.get(0),
    )?;
    let sop_done_bps = (8000 + sop_count * 500).clamp(0, 10_000);

    conn.execute(
        "INSERT INTO employee_kpis_okrs (employee_id, period_key, orders_count, void_bps, sop_done_bps)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(employee_id, period_key) DO UPDATE SET
           orders_count = excluded.orders_count,
           void_bps = excluded.void_bps,
           sop_done_bps = excluded.sop_done_bps",
        rusqlite::params![employee_id, period_label, orders_handled, void_rate_bps, sop_done_bps],
    )?;

    Ok(EmployeeKpiOkr {
        employee_id: employee_id.to_string(),
        period_label: period_label.to_string(),
        orders_handled,
        avg_ticket_minor,
        void_rate_bps,
        sop_score: sop_done_bps / 100,
    })
}

/// Smart Attendance & Active-Effort Tracker.
pub fn record_attendance_effort(
    conn: &Connection,
    employee_id: &str,
    branch_id: &str,
    event_type: &str,
    active_effort_score: i64,
) -> Result<i64> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO attendance_logs (employee_id, branch_id, event_type, active_effort_score, recorded_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![employee_id, branch_id, event_type, active_effort_score.clamp(0, 100), now_ms],
    )?;
    Ok(conn.last_insert_rowid())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfitAutopilotFinding {
    pub finding_code: String,
    pub severity: String,
    pub estimated_savings_minor: i64,
    pub message_en: String,
    pub message_ar: String,
}

/// Always-On Cost-Reduction & Profit Autopilot engine scanning waste, voids, and inventory leaks.
pub fn run_profit_autopilot_scan(conn: &Connection) -> Result<Vec<ProfitAutopilotFinding>> {
    let void_minor: i64 = conn.query_row(
        "SELECT COALESCE(CAST(ROUND(SUM(total * 100.0)) AS INTEGER), 0) FROM orders WHERE status = 'cancelled'",
        [],
        |r| r.get(0),
    )?;
    let waste_qty: i64 = conn.query_row(
        "SELECT COALESCE(CAST(ROUND(SUM(quantity)) AS INTEGER), 0) FROM waste_logs",
        [],
        |r| r.get(0),
    )?;
    let mut findings = Vec::new();
    if void_minor > 0 {
        findings.push(ProfitAutopilotFinding {
            finding_code: "VOID_LEAK".to_string(),
            severity: "HIGH".to_string(),
            estimated_savings_minor: void_minor,
            message_en: format!(
                "Cancelled/voided orders total {:.2} — enforce Manager PIN + LMS check",
                void_minor as f64 / 100.0
            ),
            message_ar: "رصد إلغاءات في الطلبات — يُنصح بتفعيل مراجعة المدير والتدريب المصغر"
                .to_string(),
        });
    }
    if waste_qty > 0 {
        findings.push(ProfitAutopilotFinding {
            finding_code: "WASTE_REDUCTION".to_string(),
            severity: "MEDIUM".to_string(),
            estimated_savings_minor: waste_qty * 2500,
            message_en: format!(
                "Waste logs show {waste_qty} units wasted — tighten FEFO prep batch"
            ),
            message_ar: "رصد هالك في المخزون — يُنصح بتقليل كميات التحضير المسبق".to_string(),
        });
    }
    if findings.is_empty() {
        findings.push(ProfitAutopilotFinding {
            finding_code: "OPTIMAL_BASELINE".to_string(),
            severity: "INFO".to_string(),
            estimated_savings_minor: 0,
            message_en: "Zero void/waste anomalies detected in current shift".to_string(),
            message_ar: "لا توجد تسريبات أو هالك غير طبيعي في الوردية الحالية".to_string(),
        });
    }
    Ok(findings)
}
