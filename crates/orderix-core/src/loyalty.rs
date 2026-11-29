use anyhow::{Context, Result};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::RngCore;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineVoucherPayload {
    pub voucher_id: String,
    pub customer_id: Option<String>,
    pub discount_type: String,
    pub discount_value: f64,
    pub min_order_total: f64,
    pub expires_at: String,
    pub signature_hex: String,
}

pub fn generate_voucher_signing_key() -> SigningKey {
    let mut seed = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut seed);
    SigningKey::from_bytes(&seed)
}

pub fn sign_offline_voucher(
    signing_key: &SigningKey,
    voucher_id: &str,
    customer_id: Option<&str>,
    discount_type: &str,
    discount_value: f64,
    min_order_total: f64,
    expires_at: &str,
) -> OfflineVoucherPayload {
    let msg = format!(
        "orderix-voucher-v1|{}|{}|{}|{:.2}|{:.2}|{}",
        voucher_id,
        customer_id.unwrap_or("*"),
        discount_type,
        discount_value,
        min_order_total,
        expires_at
    );
    let sig = signing_key.sign(msg.as_bytes());
    OfflineVoucherPayload {
        voucher_id: voucher_id.to_string(),
        customer_id: customer_id.map(str::to_string),
        discount_type: discount_type.to_string(),
        discount_value,
        min_order_total,
        expires_at: expires_at.to_string(),
        signature_hex: hex::encode(sig.to_bytes()),
    }
}

pub fn verify_offline_voucher(
    verifying_key: &VerifyingKey,
    voucher: &OfflineVoucherPayload,
    order_total: f64,
) -> Result<bool> {
    if order_total < voucher.min_order_total {
        return Ok(false);
    }
    let msg = format!(
        "orderix-voucher-v1|{}|{}|{}|{:.2}|{:.2}|{}",
        voucher.voucher_id,
        voucher.customer_id.as_deref().unwrap_or("*"),
        voucher.discount_type,
        voucher.discount_value,
        voucher.min_order_total,
        voucher.expires_at
    );
    let sig_bytes = hex::decode(&voucher.signature_hex).context("invalid voucher signature hex")?;
    let sig = Signature::from_slice(&sig_bytes).context("invalid Ed25519 voucher signature")?;
    Ok(verifying_key.verify(msg.as_bytes(), &sig).is_ok())
}
