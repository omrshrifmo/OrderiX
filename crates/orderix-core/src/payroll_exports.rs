use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SalaryDisbursementRow {
    pub employee_id: String,
    pub employee_name: String,
    pub iban_or_account: String,
    pub bank_bic: String,
    pub net_amount_minor: i64,
    pub national_id: Option<String>,
}

/// Generates an ISO 20022 `pain.001.001.03` bulk salary bank-transfer XML payload.
pub fn generate_iso20022_pain001_xml(
    msg_id: &str,
    company_name: &str,
    company_iban: &str,
    company_bic: &str,
    currency: &str,
    exec_date_ymd: &str,
    rows: &[SalaryDisbursementRow],
) -> Result<String> {
    ensure!(!rows.is_empty(), "salary batch cannot be empty");
    let mut ctrl_sum_minor: i64 = 0;
    for r in rows {
        ensure!(r.net_amount_minor > 0, "net_amount_minor must be positive");
        ctrl_sum_minor += r.net_amount_minor;
    }
    let fmt_amt = |m: i64| format!("{}.{:02}", m / 100, (m % 100).abs());
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };

    let mut txs = String::new();
    for (idx, r) in rows.iter().enumerate() {
        txs.push_str(&format!(
            "<CdtTrfTxInf>\
<PmtId><EndToEndId>{}-{}</EndToEndId></PmtId>\
<Amt><InstdAmt Ccy=\"{}\">{}</InstdAmt></Amt>\
<CdtrAgt><FinInstnId><BIC>{}</BIC></FinInstnId></CdtrAgt>\
<Cdtr><Nm>{}</Nm></Cdtr>\
<CdtrAcct><Id><IBAN>{}</IBAN></Id></CdtrAcct>\
</CdtTrfTxInf>",
            esc(msg_id),
            idx + 1,
            esc(currency),
            fmt_amt(r.net_amount_minor),
            esc(&r.bank_bic),
            esc(&r.employee_name),
            esc(&r.iban_or_account),
        ));
    }

    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<Document xmlns=\"urn:iso:std:iso:20022:tech:xsd:pain.001.001.03\">\
<CstmrCdtTrfInitn>\
<GrpHdr><MsgId>{}</MsgId><NbOfTxs>{}</NbOfTxs><CtrlSum>{}</CtrlSum><InitgPty><Nm>{}</Nm></InitgPty></GrpHdr>\
<PmtInf><PmtInfId>{}-PAY</PmtInfId><PmtMtd>TRF</PmtMtd><ReqdExctnDt>{}</ReqdExctnDt>\
<Dbtr><Nm>{}</Nm></Dbtr>\
<DbtrAcct><Id><IBAN>{}</IBAN></Id></DbtrAcct>\
<DbtrAgt><FinInstnId><BIC>{}</BIC></FinInstnId></DbtrAgt>\
{txs}</PmtInf>\
</CstmrCdtTrfInitn></Document>",
        esc(msg_id),
        rows.len(),
        fmt_amt(ctrl_sum_minor),
        esc(company_name),
        esc(msg_id),
        esc(exec_date_ymd),
        esc(company_name),
        esc(company_iban),
        esc(company_bic),
    ))
}

/// Generates a GCC / KSA Mudad / UAE MOHRE Wage Protection System (WPS) `.SIF` CSV payload.
pub fn generate_wps_sif(
    employer_mol_id: &str,
    routing_code: &str,
    pay_month_mmyyyy: &str,
    rows: &[SalaryDisbursementRow],
) -> Result<String> {
    ensure!(!rows.is_empty(), "WPS batch cannot be empty");
    let mut out = String::new();
    let mut total_minor: i64 = 0;
    for r in rows {
        ensure!(r.net_amount_minor >= 0, "negative salary not allowed");
        total_minor += r.net_amount_minor;
        let amt = format!(
            "{}.{:02}",
            r.net_amount_minor / 100,
            r.net_amount_minor % 100
        );
        out.push_str(&format!(
            "EDR,{},{},{},{},0,{amt},0.00,0\n",
            r.employee_id, r.bank_bic, r.iban_or_account, pay_month_mmyyyy
        ));
    }
    let total = format!("{}.{:02}", total_minor / 100, total_minor % 100);
    out.push_str(&format!(
        "SCR,{employer_mol_id},{routing_code},{pay_month_mmyyyy},{},{total},SAR\n",
        rows.len()
    ));
    Ok(out)
}

/// Computes Egypt monthly NOSI social insurance shares (default 11% employee, 18.75% employer).
pub fn compute_egypt_nosi_minor(insurable_salary_minor: i64) -> (i64, i64) {
    let clamped = insurable_salary_minor.max(0);
    let emp_share = (clamped * 1_100 + 5_000) / 10_000;
    let org_share = (clamped * 1_875 + 5_000) / 10_000;
    (emp_share, org_share)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rows() -> Vec<SalaryDisbursementRow> {
        vec![
            SalaryDisbursementRow {
                employee_id: "st-csh-1".into(),
                employee_name: "Ahmed Hassan".into(),
                iban_or_account: "EG380019000500000000263180002".into(),
                bank_bic: "CIBEEGCX".into(),
                net_amount_minor: 850_000,
                national_id: Some("29501010101234".into()),
            },
            SalaryDisbursementRow {
                employee_id: "st-srv-1".into(),
                employee_name: "Mahmoud Said".into(),
                iban_or_account: "EG800002000156789012345678901".into(),
                bank_bic: "NBEGEGCX".into(),
                net_amount_minor: 620_000,
                national_id: Some("29805050105678".into()),
            },
        ]
    }

    #[test]
    fn pain001_xml_contains_control_sum_and_tx_count() {
        let xml = generate_iso20022_pain001_xml(
            "PAY-2026-12",
            "Nile Cafe & Bistro",
            "EG120019000500000000111111111",
            "CIBEEGCX",
            "EGP",
            "2026-12-25",
            &sample_rows(),
        )
        .unwrap();
        assert!(xml.contains("<NbOfTxs>2</NbOfTxs>"));
        assert!(xml.contains("<CtrlSum>14700.00</CtrlSum>"));
        assert!(xml.contains("Nile Cafe &amp; Bistro"));
    }

    #[test]
    fn wps_sif_formats_edr_and_scr_records() {
        let sif = generate_wps_sif("MOL123456", "RIBLSARI", "122026", &sample_rows()).unwrap();
        assert!(sif.contains("EDR,st-csh-1,CIBEEGCX"));
        assert!(sif.contains("SCR,MOL123456,RIBLSARI,122026,2,14700.00,SAR"));
    }

    #[test]
    fn egypt_nosi_calculates_11_and_18_75_percent() {
        let (emp, org) = compute_egypt_nosi_minor(1_000_000);
        assert_eq!(emp, 110_000);
        assert_eq!(org, 187_500);
    }
}
