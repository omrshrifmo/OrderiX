use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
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

impl CashlessLayer {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SoftposNfc => "SOFTPOS_NFC",
            Self::InstapayQr => "INSTAPAY_QR",
            Self::MeezaQr => "MEEZA_QR",
            Self::SarieQr => "SARIE_QR",
            Self::WalletQr => "WALLET_QR",
            Self::PayLink => "PAY_LINK",
            Self::StoredValue => "STORED_VALUE",
            Self::CorpTab => "CORP_TAB",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashlessIntentRequest {
    pub layer: CashlessLayer,
    pub order_id: String,
    pub amount_minor: i64,
    pub currency: String,
    pub merchant_alias: Option<String>,
    pub customer_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashlessIntentResponse {
    pub intent_id: String,
    pub layer: CashlessLayer,
    pub offline_capable: bool,
    pub mdr_bps: i64,
    pub qr_payload: String,
    pub payment_url: Option<String>,
    pub status: String,
}

/// Computes standard EMVCo CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF).
pub fn crc16_ccitt_false(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn emv_tlv(tag: &str, value: &str) -> String {
    format!("{tag}{:02}{value}", value.len().min(99))
}

fn currency_iso_numeric(currency: &str) -> &'static str {
    match currency.to_uppercase().as_str() {
        "EGP" => "818",
        "SAR" => "682",
        "AED" => "784",
        "USD" => "840",
        "EUR" => "978",
        _ => "818",
    }
}

/// Encodes an EMVCo Merchant-Presented QR TLV payload with trailing tag `63` CRC-16/CCITT-FALSE.
#[allow(clippy::too_many_arguments)]
pub fn encode_emvco_qr_tlv(
    scheme_gui: &str,
    merchant_alias: &str,
    merchant_name: &str,
    city: &str,
    country_code: &str,
    currency: &str,
    amount_minor: i64,
    order_ref: &str,
) -> String {
    let amount_major = format!("{:.2}", amount_minor as f64 / 100.0);
    let mai_inner = format!(
        "{}{}",
        emv_tlv("00", scheme_gui),
        emv_tlv("01", merchant_alias)
    );
    let add_data = emv_tlv("01", order_ref);
    let body = format!(
        "{}{}{}{}{}{}{}{}{}{}6304",
        emv_tlv("00", "01"),
        emv_tlv("01", "12"),
        emv_tlv("26", &mai_inner),
        emv_tlv("52", "5812"),
        emv_tlv("53", currency_iso_numeric(currency)),
        emv_tlv("54", &amount_major),
        emv_tlv("58", country_code),
        emv_tlv("59", merchant_name),
        emv_tlv("60", city),
        emv_tlv("62", &add_data),
    );
    let crc = crc16_ccitt_false(body.as_bytes());
    format!("{body}{crc:04X}")
}

/// Pure deterministic intent builder (also persists via `create_and_persist_cashless_intent`).
pub fn create_cashless_intent(req: &CashlessIntentRequest) -> CashlessIntentResponse {
    create_cashless_intent_with_merchant(
        req,
        req.merchant_alias.as_deref().unwrap_or("orderix@instapay"),
        "OrderiX Merchant",
        "Cairo",
        "EG",
    )
}

fn create_cashless_intent_with_merchant(
    req: &CashlessIntentRequest,
    alias: &str,
    merchant_name: &str,
    merchant_city: &str,
    merchant_country: &str,
) -> CashlessIntentResponse {
    let intent_id = Uuid::new_v4().to_string();
    let amount_major = format!("{:.2}", req.amount_minor as f64 / 100.0);

    let (offline_capable, mdr_bps, qr_payload, payment_url) = match req.layer {
        CashlessLayer::SoftposNfc => (
            false,
            175,
            encode_emvco_qr_tlv(
                "org.orderix.softpos",
                alias,
                merchant_name,
                merchant_city,
                merchant_country,
                &req.currency,
                req.amount_minor,
                &req.order_id,
            ),
            None,
        ),
        CashlessLayer::InstapayQr => (
            false,
            0,
            encode_emvco_qr_tlv(
                "eg.com.instapay",
                alias,
                merchant_name,
                merchant_city,
                merchant_country,
                &req.currency,
                req.amount_minor,
                &req.order_id,
            ),
            None,
        ),
        CashlessLayer::MeezaQr => (
            false,
            50,
            encode_emvco_qr_tlv(
                "eg.com.meeza",
                alias,
                merchant_name,
                merchant_city,
                merchant_country,
                &req.currency,
                req.amount_minor,
                &req.order_id,
            ),
            None,
        ),
        CashlessLayer::SarieQr => (
            false,
            0,
            encode_emvco_qr_tlv(
                "sa.com.sarie.mada",
                alias,
                merchant_name,
                if merchant_city == "Cairo" {
                    "Riyadh"
                } else {
                    merchant_city
                },
                if merchant_country == "EG" {
                    "SA"
                } else {
                    merchant_country
                },
                "SAR",
                req.amount_minor,
                &req.order_id,
            ),
            None,
        ),
        CashlessLayer::WalletQr => (
            false,
            100,
            encode_emvco_qr_tlv(
                "eg.com.wallet.interop",
                alias,
                merchant_name,
                merchant_city,
                merchant_country,
                &req.currency,
                req.amount_minor,
                &req.order_id,
            ),
            None,
        ),
        CashlessLayer::PayLink => {
            let base = std::env::var("ORDERIX_PAYLINK_BASE_URL")
                .unwrap_or_else(|_| "https://pay.orderix.local/checkout".to_string());
            let url = format!(
                "{base}/{intent_id}?amount={amount_major}&cur={}",
                req.currency
            );
            (false, 190, url.clone(), Some(url))
        }
        CashlessLayer::StoredValue | CashlessLayer::CorpTab => (
            true,
            0,
            encode_emvco_qr_tlv(
                "org.orderix.closedloop",
                req.customer_id.as_deref().unwrap_or("walk-in"),
                "OrderiX ClosedLoop",
                "Cairo",
                "EG",
                &req.currency,
                req.amount_minor,
                &req.order_id,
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
        status: "PENDING".to_string(),
    }
}

/// Persists a 5-layer cashless intent in SQLite `cashless_intents`.
pub fn create_and_persist_cashless_intent(
    conn: &Connection,
    req: &CashlessIntentRequest,
) -> Result<CashlessIntentResponse> {
    let read_setting = |k: &str, default: &str| -> String {
        conn.query_row(
            "SELECT value FROM app_settings WHERE key = ?1 LIMIT 1",
            [k],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
    };
    let alias = req
        .merchant_alias
        .clone()
        .unwrap_or_else(|| read_setting("instapay_alias", "orderix@instapay"));
    let merchant_name = read_setting("merchant_name", "OrderiX Merchant");
    let merchant_city = read_setting("merchant_city", "Cairo");
    let merchant_country = read_setting("merchant_country", "EG");
    let resp = create_cashless_intent_with_merchant(
        req,
        &alias,
        &merchant_name,
        &merchant_city,
        &merchant_country,
    );
    let now_ms = chrono::Utc::now().timestamp_millis();
    let alias = req.merchant_alias.as_deref().unwrap_or("orderix@instapay");
    conn.execute(
        "INSERT INTO cashless_intents
         (intent_id, layer, order_id, amount_minor, currency, merchant_alias, qr_payload, payment_url, offline_capable, mdr_bps, status, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'PENDING', ?11)",
        rusqlite::params![
            resp.intent_id,
            resp.layer.as_str(),
            req.order_id,
            req.amount_minor,
            req.currency,
            alias,
            resp.qr_payload,
            resp.payment_url,
            i64::from(resp.offline_capable),
            resp.mdr_bps,
            now_ms
        ],
    )?;
    Ok(resp)
}

/// Reconciles an acquirer webhook (Paymob/Kashier/Fawry/Moyasar/Stripe/InstaPay) and marks the intent SETTLED.
pub fn reconcile_cashless_webhook(
    conn: &Connection,
    intent_id: &str,
    provider_ref: &str,
    paid_amount_minor: i64,
) -> Result<bool> {
    let existing: Option<(i64, String)> = conn
        .query_row(
            "SELECT amount_minor, order_id FROM cashless_intents WHERE intent_id = ?1",
            [intent_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((expected_minor, _order_id)) = existing else {
        return Ok(false);
    };
    anyhow::ensure!(
        paid_amount_minor >= expected_minor,
        "underpaid webhook {paid_amount_minor} < {expected_minor}"
    );
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "UPDATE cashless_intents SET status = 'SETTLED', provider_ref = ?1, settled_at_ms = ?2 WHERE intent_id = ?3",
        rusqlite::params![provider_ref, now_ms, intent_id],
    )?;
    Ok(true)
}

/// Executes 0%-MDR offline Stored-Value Wallet or Corporate B2B Tab settlement, updating `stored_value_accounts`,
/// `payments`, and balanced `journal_lines`.
pub fn settle_closed_loop_wallet_or_tab(
    conn: &Connection,
    customer_id: &str,
    account_kind: &str,
    order_id: &str,
    amount_minor: i64,
    actor_id: &str,
) -> Result<String> {
    anyhow::ensure!(amount_minor > 0, "amount_minor must be > 0");
    let now_ms = chrono::Utc::now().timestamp_millis();
    let acct_id = format!("{account_kind}:{customer_id}");
    let existing: Option<(i64, i64)> = conn
        .query_row(
            "SELECT balance_minor, credit_limit_minor FROM stored_value_accounts WHERE account_id = ?1",
            [&acct_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    let (balance, limit) = existing.unwrap_or((
        0,
        if account_kind == "CORP_TAB" {
            500_000
        } else {
            0
        },
    ));
    if account_kind == "STORED_VALUE" {
        anyhow::ensure!(
            balance >= amount_minor,
            "insufficient stored value balance {balance} < {amount_minor}"
        );
    } else {
        anyhow::ensure!(
            balance - amount_minor >= -limit,
            "corporate tab credit limit exceeded"
        );
    }

    let new_balance = balance - amount_minor;
    let active_shift_id: String = conn
        .query_row(
            "SELECT id FROM shifts WHERE status = 'open' ORDER BY opened_at DESC LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            conn.query_row("SELECT id FROM shifts LIMIT 1", [], |r| {
                r.get::<_, String>(0)
            })
            .ok()
        })
        .unwrap_or_else(|| "shift-default".to_string());
    let branch_id: String = conn
        .query_row(
            "SELECT value FROM app_settings WHERE key = 'branch_id' LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            conn.query_row("SELECT id FROM branches LIMIT 1", [], |r| {
                r.get::<_, String>(0)
            })
            .ok()
        })
        .unwrap_or_else(|| "branch-default".to_string());

    conn.execute_batch("SAVEPOINT sp_closed_loop_settle;")?;
    let res = (|| -> Result<String> {
        conn.execute(
            "INSERT INTO stored_value_accounts (account_id, account_kind, customer_id, balance_minor, credit_limit_minor, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(account_id) DO UPDATE SET balance_minor = excluded.balance_minor, updated_at_ms = excluded.updated_at_ms",
            rusqlite::params![acct_id, account_kind, customer_id, new_balance, limit, now_ms],
        )?;

        let payment_id = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO payments (payment_uuid, order_id, shift_id, tender_type, amount_minor, mdr_fee_minor, external_ref, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7)",
            rusqlite::params![payment_id, order_id, active_shift_id, account_kind, amount_minor, acct_id, now_ms],
        )?;

        // Post balanced double-entry journal (Dr Wallet/AR Liability, Cr POS Clearing)
        let entry_date = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let debit_acct = if account_kind == "CORP_TAB" {
            "1102"
        } else {
            "2101"
        };
        crate::accounting::post_balanced_journal(
            conn,
            &crate::accounting::JournalPostReq {
                branch_id: &branch_id,
                entry_date: &entry_date,
                source_type: account_kind,
                source_id: order_id,
                memo: "0%-MDR Closed-Loop Settlement",
                created_by: actor_id,
                lines: &[
                    (debit_acct, amount_minor, 0, Some(customer_id)),
                    ("4101", 0, amount_minor, None),
                ],
            },
        )?;
        Ok(payment_id)
    })();

    match res {
        Ok(payment_id) => {
            conn.execute_batch("RELEASE SAVEPOINT sp_closed_loop_settle;")?;
            Ok(payment_id)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO SAVEPOINT sp_closed_loop_settle; RELEASE SAVEPOINT sp_closed_loop_settle;");
            Err(e)
        }
    }
}

/// Optional HTTP acquirer payment-link adapter (Paymob / Kashier / Fawry / Moyasar / Stripe).
pub async fn create_acquirer_payment_link(
    provider: &str,
    amount_minor: i64,
    currency: &str,
    order_id: &str,
) -> Result<String> {
    let endpoint_env = format!("ORDERIX_{}_LINK_URL", provider.to_uppercase());
    if let Ok(url) = std::env::var(&endpoint_env)
        && !url.trim().is_empty()
    {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()?;
        let res = client
            .post(&url)
            .json(&serde_json::json!({
                "provider": provider,
                "amount_minor": amount_minor,
                "currency": currency,
                "order_id": order_id,
            }))
            .send()
            .await?;
        if res.status().is_success()
            && let Ok(body) = res.json::<serde_json::Value>().await
            && let Some(link) = body.get("payment_url").and_then(|v| v.as_str())
        {
            return Ok(link.to_string());
        }
    }
    Ok(format!(
        "https://pay.orderix.local/checkout/{provider}/{order_id}?amount_minor={amount_minor}&cur={currency}"
    ))
}
