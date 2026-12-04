use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CashlessLayer {
    SoftposNfc,
    InstapayQr,
    MeezaQr,
    SarieQr,
    WalletQr,
    PayLink,
    StoredValue,
    CorpTab,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashlessIntentRequest {
    pub layer: CashlessLayer,
    pub order_id: String,
    pub amount_minor: i64,
    pub currency: String,
    pub merchant_alias: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashlessIntentResponse {
    pub intent_id: String,
    pub layer: CashlessLayer,
    pub offline_capable: bool,
    pub mdr_bps: i64,
    pub qr_payload: String,
    pub payment_url: Option<String>,
}

/// Generates a 5-Layer Card-Machine Replacement intent (zero legacy EDC hardware required).
pub fn create_cashless_intent(req: &CashlessIntentRequest) -> CashlessIntentResponse {
    let intent_id = Uuid::new_v4().to_string();
    let alias = req.merchant_alias.as_deref().unwrap_or("orderix@instapay");
    let amount_major = format!("{:.2}", req.amount_minor as f64 / 100.0);

    let (offline_capable, mdr_bps, qr_payload, payment_url) = match req.layer {
        CashlessLayer::SoftposNfc => (
            false,
            175,
            format!(
                "orderix://softpos?intent={intent_id}&amt={amount_major}&cur={}",
                req.currency
            ),
            None,
        ),
        CashlessLayer::InstapayQr => (
            false,
            0,
            format!(
                "instapay://pay?pa={alias}&am={amount_major}&cu={}&tr={}",
                req.currency, req.order_id
            ),
            None,
        ),
        CashlessLayer::MeezaQr => (
            false,
            50,
            format!(
                "meeza://qr?pa={alias}&am={amount_major}&tr={}",
                req.order_id
            ),
            None,
        ),
        CashlessLayer::SarieQr => (
            false,
            0,
            format!(
                "sarie://qr?pa={alias}&am={amount_major}&cu=SAR&tr={}",
                req.order_id
            ),
            None,
        ),
        CashlessLayer::WalletQr => (
            false,
            100,
            format!("wallet://pay?alias={alias}&am={amount_major}&ref={intent_id}"),
            None,
        ),
        CashlessLayer::PayLink => {
            let url = format!("https://pay.local/checkout/{intent_id}?amount={amount_major}");
            (false, 190, url.clone(), Some(url))
        }
        CashlessLayer::StoredValue | CashlessLayer::CorpTab => (
            true,
            0,
            format!(
                "orderix://closed-loop?intent={intent_id}&order={}&amt={}",
                req.order_id, req.amount_minor
            ),
            None,
        ),
    };

    CashlessIntentResponse {
        intent_id,
        layer: req.layer,
        offline_capable,
        mdr_bps,
        qr_payload,
        payment_url,
    }
}
