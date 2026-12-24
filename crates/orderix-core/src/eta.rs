use anyhow::{Result, ensure};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtaLineItemV12 {
    pub internal_code: String,
    pub description: String,
    /// GS1 or EGS code type (e.g. `"EGS"` or `"GS1"`).
    pub item_type: String,
    pub item_code: String,
    /// ETA unit type code (e.g. `"EA"`, `"KGM"`, `"LTR"`).
    pub unit_type: String,
    pub quantity: f64,
    pub unit_price: f64,
    pub discount_amount: f64,
    pub taxes: Vec<EtaTaxLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtaReceiptV12Input {
    /// `"s"` (sale) or `"r"` (return receipt requiring `reference_uuid`).
    pub receipt_type: String,
    pub receipt_number: String,
    pub previous_uuid: Option<String>,
    pub reference_uuid: Option<String>,
    pub issued_at_utc: String,
    pub currency: String,
    pub issuer_rin: String,
    pub issuer_company_name: String,
    pub issuer_branch_code: String,
    pub pos_serial: String,
    pub activity_code: String,
    pub buyer_type: String,
    pub buyer_name: Option<String>,
    pub buyer_id: Option<String>,
    pub payment_method: String,
    pub items: Vec<EtaLineItemV12>,
    pub extra_discount_amount: f64,
    pub service_charge_amount: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtaReceiptV12Output {
    pub receipt_uuid: String,
    pub previous_uuid: String,
    pub reference_uuid: Option<String>,
    pub qr_verification_url: String,
    pub total_sales: f64,
    pub total_amount: f64,
    pub payload: serde_json::Value,
    pub eta_status: String,
}

pub const ETA_INVOICING_PORTAL_PROD: &str = "https://invoicing.eta.gov.eg";
pub const ETA_API_BASE_PROD: &str = "https://api.invoicing.eta.gov.eg";
pub const ETA_ID_SERVER_PROD: &str = "https://id.eta.gov.eg/connect/token";
pub const ETA_API_BASE_PREPROD: &str = "https://api.preprod.invoicing.eta.gov.eg";
pub const ETA_ID_SERVER_PREPROD: &str = "https://id.preprod.eta.gov.eg/connect/token";

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

pub fn serialize_eta_v12_receipt(input: &EtaReceiptV12Input) -> Result<EtaReceiptV12Output> {
    let rtype = input.receipt_type.to_ascii_lowercase();
    ensure!(
        rtype == "s" || rtype == "r",
        "invalid ETA receipt_type: must be 's' or 'r'"
    );
    if rtype == "r" {
        ensure!(
            input
                .reference_uuid
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            "ETA return receipt ('r') requires reference_uuid"
        );
    }
    let rin_digits: String = input
        .issuer_rin
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    ensure!(
        rin_digits.len() == 9,
        "ETA issuer_rin must contain exactly 9 digits"
    );
    ensure!(
        !input.items.is_empty(),
        "ETA receipt requires at least one line item"
    );

    let mut total_sales = 0.0_f64;
    let mut total_commercial_discount = 0.0_f64;
    let mut total_tax = 0.0_f64;
    let mut item_json = Vec::with_capacity(input.items.len());
    let mut tax_totals_map: std::collections::BTreeMap<String, f64> =
        std::collections::BTreeMap::new();

    for it in &input.items {
        let gross = round2(it.quantity * it.unit_price);
        let net = round2((gross - it.discount_amount).max(0.0));
        let line_tax: f64 = it.taxes.iter().map(|t| t.amount).sum();
        total_sales += gross;
        total_commercial_discount += it.discount_amount;
        total_tax += line_tax;
        for t in &it.taxes {
            *tax_totals_map.entry(t.tax_type.clone()).or_insert(0.0) += t.amount;
        }
        let taxable_items: Vec<serde_json::Value> = it
            .taxes
            .iter()
            .map(|t| {
                serde_json::json!({
                    "taxType": t.tax_type,
                    "amount": round2(t.amount),
                    "subType": t.sub_type,
                    "rate": t.rate,
                })
            })
            .collect();
        item_json.push(serde_json::json!({
            "internalCode": it.internal_code,
            "description": it.description,
            "itemType": it.item_type,
            "itemCode": it.item_code,
            "unitType": it.unit_type,
            "quantity": it.quantity,
            "unitPrice": round2(it.unit_price),
            "netSale": net,
            "totalSale": gross,
            "total": round2(net + line_tax),
            "commercialDiscountData": if it.discount_amount > 0.0 {
                serde_json::json!([{ "amount": round2(it.discount_amount), "description": "Discount" }])
            } else {
                serde_json::json!([])
            },
            "taxableItems": taxable_items,
        }));
    }

    total_sales = round2(total_sales);
    total_commercial_discount = round2(total_commercial_discount);
    let net_amount = round2((total_sales - total_commercial_discount).max(0.0));
    let total_amount = round2(
        (net_amount + input.service_charge_amount + total_tax - input.extra_discount_amount)
            .max(0.0),
    );
    let tax_totals: Vec<serde_json::Value> = tax_totals_map
        .into_iter()
        .map(|(tax_type, amt)| serde_json::json!({ "taxType": tax_type, "amount": round2(amt) }))
        .collect();

    let prev = input.previous_uuid.clone().unwrap_or_default();
    let mut header = serde_json::json!({
        "dateTimeIssued": input.issued_at_utc,
        "receiptNumber": input.receipt_number,
        "previousUUID": prev,
        "currency": input.currency,
        "uuid": "",
    });
    if let Some(ref ref_uuid) = input.reference_uuid {
        header["referenceUUID"] = serde_json::json!(ref_uuid);
    }

    let payload = serde_json::json!({
        "header": header,
        "documentType": {
            "receiptType": rtype,
            "typeVersion": "1.2",
        },
        "seller": {
            "rin": rin_digits,
            "companyTradeName": input.issuer_company_name,
            "branchCode": input.issuer_branch_code,
            "deviceSerialNumber": input.pos_serial,
            "activityCode": input.activity_code,
        },
        "buyer": {
            "type": input.buyer_type,
            "id": input.buyer_id.clone().unwrap_or_default(),
            "name": input.buyer_name.clone().unwrap_or_default(),
        },
        "itemData": item_json,
        "totalSales": total_sales,
        "totalCommercialDiscount": total_commercial_discount,
        "netAmount": net_amount,
        "feesAmount": round2(input.service_charge_amount),
        "taxTotals": tax_totals,
        "totalAmount": total_amount,
        "paymentMethod": input.payment_method,
    });

    let serialized = serde_json::to_string(&payload)?;
    let receipt_uuid = hex::encode(Sha256::digest(serialized.as_bytes()));
    let mut final_payload = payload;
    final_payload["header"]["uuid"] = serde_json::json!(receipt_uuid);
    let qr_verification_url = format!(
        "{ETA_INVOICING_PORTAL_PROD}/receipts/search/{receipt_uuid}/share/{}",
        input.issued_at_utc
    );

    Ok(EtaReceiptV12Output {
        receipt_uuid,
        previous_uuid: prev,
        reference_uuid: input.reference_uuid.clone(),
        qr_verification_url,
        total_sales,
        total_amount,
        payload: final_payload,
        eta_status: "staged".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_sale() -> EtaReceiptV12Input {
        EtaReceiptV12Input {
            receipt_type: "s".to_string(),
            receipt_number: "EG-20261222-0001".to_string(),
            previous_uuid: None,
            reference_uuid: None,
            issued_at_utc: "2026-12-22T19:00:00Z".to_string(),
            currency: "EGP".to_string(),
            issuer_rin: "482-910-357".to_string(),
            issuer_company_name: "Nile Cafe & Bistro".to_string(),
            issuer_branch_code: "0".to_string(),
            pos_serial: "POS-ZAMALEK-01".to_string(),
            activity_code: "5610".to_string(),
            buyer_type: "P".to_string(),
            buyer_name: None,
            buyer_id: None,
            payment_method: "C".to_string(),
            items: vec![EtaLineItemV12 {
                internal_code: "EG-013".to_string(),
                description: "Spanish Latte".to_string(),
                item_type: "EGS".to_string(),
                item_code: "EG-482910357-013".to_string(),
                unit_type: "EA".to_string(),
                quantity: 2.0,
                unit_price: 95.0,
                discount_amount: 0.0,
                taxes: vec![EtaTaxLine {
                    tax_type: "T1".to_string(),
                    sub_type: "V009".to_string(),
                    rate: 14.0,
                    amount: 26.60,
                }],
            }],
            extra_discount_amount: 0.0,
            service_charge_amount: 22.80,
        }
    }

    #[test]
    fn eta_v12_sale_receipt_builds_valid_schema_and_qr() {
        let out = serialize_eta_v12_receipt(&sample_sale()).unwrap();
        assert_eq!(out.payload["documentType"]["typeVersion"], "1.2");
        assert_eq!(out.payload["documentType"]["receiptType"], "s");
        assert_eq!(out.payload["seller"]["rin"], "482910357");
        assert_eq!(out.total_sales, 190.0);
        assert_eq!(out.total_amount, 239.40);
        assert!(out.qr_verification_url.contains(&out.receipt_uuid));
    }

    #[test]
    fn eta_v12_return_receipt_requires_reference_uuid() {
        let mut r = sample_sale();
        r.receipt_type = "r".to_string();
        assert!(serialize_eta_v12_receipt(&r).is_err());
        r.reference_uuid = Some("orig-uuid-123".to_string());
        let out = serialize_eta_v12_receipt(&r).unwrap();
        assert_eq!(out.payload["header"]["referenceUUID"], "orig-uuid-123");
    }
}
