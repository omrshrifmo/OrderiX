use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtaTaxLine {
    pub tax_type: String,
    pub sub_type: String,
    pub rate: f64,
    pub amount: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtaReceiptInput {
    pub receipt_number: String,
    pub previous_uuid: Option<String>,
    pub issuer_rin: String,
    pub issuer_branch_code: String,
    pub issued_at_utc: String,
    pub currency: String,
    pub total_sales: f64,
    pub net_amount: f64,
    pub tax_total: f64,
    pub taxes: Vec<EtaTaxLine>,
    pub payment_method: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtaCanonicalReceipt {
    pub receipt_uuid: String,
    pub previous_uuid: String,
    pub issuer_rin: String,
    pub issuer_branch_code: String,
    pub issued_at_utc: String,
    pub currency: String,
    pub total_sales: f64,
    pub net_amount: f64,
    pub tax_total: f64,
    pub tax_breakdown_json: String,
    pub eta_status: String,
    pub canonical_payload: serde_json::Value,
}

pub trait EtaReceiptSerializer: Send + Sync {
    fn serialize_receipt(&self, input: &EtaReceiptInput) -> Result<EtaCanonicalReceipt>;
}

pub struct EgyptianEtaV1Serializer;

impl EtaReceiptSerializer for EgyptianEtaV1Serializer {
    fn serialize_receipt(&self, input: &EtaReceiptInput) -> Result<EtaCanonicalReceipt> {
        let prev = input.previous_uuid.clone().unwrap_or_default();
        let tax_breakdown_json = serde_json::to_string(&input.taxes)?;
        let canonical = serde_json::json!({
            "header": {
                "dateTimeIssued": input.issued_at_utc,
                "receiptNumber": input.receipt_number,
                "previousUUID": prev,
                "currency": input.currency,
            },
            "seller": {
                "rin": input.issuer_rin,
                "branchCode": input.issuer_branch_code,
            },
            "paymentMethod": input.payment_method,
            "totalSales": input.total_sales,
            "netAmount": input.net_amount,
            "taxTotals": input.taxes,
        });
        let serialized = serde_json::to_string(&canonical)?;
        let digest = Sha256::digest(serialized.as_bytes());
        let receipt_uuid = hex::encode(digest);
        Ok(EtaCanonicalReceipt {
            receipt_uuid,
            previous_uuid: prev,
            issuer_rin: input.issuer_rin.clone(),
            issuer_branch_code: input.issuer_branch_code.clone(),
            issued_at_utc: input.issued_at_utc.clone(),
            currency: input.currency.clone(),
            total_sales: input.total_sales,
            net_amount: input.net_amount,
            tax_total: input.tax_total,
            tax_breakdown_json,
            eta_status: "staged".to_string(),
            canonical_payload: canonical,
        })
    }
}
