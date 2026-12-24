use ring::hmac;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaymentChannel {
    Online,
    TerminalEcr,
    SoftPos,
    QrWallet,
    Bnpl,
    KioskRef,
    Payout,
}

#[derive(Debug, Clone, Serialize)]
pub struct PspProviderSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub region: &'static str,
    pub countries: &'static [&'static str],
    pub channels: &'static [PaymentChannel],
    pub supports_refunds: bool,
    pub supports_hmac_webhook: bool,
}

/// Complete registry of local & global PSPs, wallets, BNPL, QR, and SoftPOS rails.
pub const PSP_REGISTRY: &[PspProviderSpec] = &[
    // Egypt Priority
    PspProviderSpec {
        id: "paymob",
        display_name: "Paymob (Accept / POS / Payouts)",
        region: "EG/MENA",
        countries: &["EG", "SA", "AE", "OM", "PK"],
        channels: &[
            PaymentChannel::Online,
            PaymentChannel::TerminalEcr,
            PaymentChannel::QrWallet,
            PaymentChannel::Payout,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "fawry",
        display_name: "Fawry / FawryPay",
        region: "EG",
        countries: &["EG"],
        channels: &[
            PaymentChannel::Online,
            PaymentChannel::KioskRef,
            PaymentChannel::TerminalEcr,
            PaymentChannel::Payout,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "kashier",
        display_name: "Kashier",
        region: "EG",
        countries: &["EG"],
        channels: &[
            PaymentChannel::Online,
            PaymentChannel::TerminalEcr,
            PaymentChannel::QrWallet,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "geidea",
        display_name: "Geidea",
        region: "EG/GCC",
        countries: &["EG", "SA", "AE"],
        channels: &[
            PaymentChannel::Online,
            PaymentChannel::TerminalEcr,
            PaymentChannel::SoftPos,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "paytabs",
        display_name: "PayTabs",
        region: "MENA",
        countries: &["EG", "SA", "AE", "KW", "OM", "JO", "TR"],
        channels: &[PaymentChannel::Online, PaymentChannel::QrWallet],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "instapay",
        display_name: "InstaPay / IPN",
        region: "EG",
        countries: &["EG"],
        channels: &[PaymentChannel::QrWallet, PaymentChannel::Payout],
        supports_refunds: false,
        supports_hmac_webhook: false,
    },
    PspProviderSpec {
        id: "meeza",
        display_name: "Meeza / Meeza Digital",
        region: "EG",
        countries: &["EG"],
        channels: &[
            PaymentChannel::TerminalEcr,
            PaymentChannel::QrWallet,
            PaymentChannel::Payout,
        ],
        supports_refunds: true,
        supports_hmac_webhook: false,
    },
    PspProviderSpec {
        id: "vodafone_cash",
        display_name: "Vodafone Cash / Orange / Etisalat / WE Pay",
        region: "EG",
        countries: &["EG"],
        channels: &[PaymentChannel::QrWallet, PaymentChannel::Payout],
        supports_refunds: false,
        supports_hmac_webhook: false,
    },
    PspProviderSpec {
        id: "valu",
        display_name: "valU / Sympl / Souhoola (BNPL)",
        region: "EG",
        countries: &["EG"],
        channels: &[
            PaymentChannel::Bnpl,
            PaymentChannel::Online,
            PaymentChannel::TerminalEcr,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    // KSA & GCC
    PspProviderSpec {
        id: "tap",
        display_name: "Tap Payments",
        region: "GCC/MENA",
        countries: &["SA", "AE", "KW", "BH", "QA", "OM", "EG", "JO"],
        channels: &[PaymentChannel::Online, PaymentChannel::QrWallet],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "telr",
        display_name: "Telr",
        region: "GCC/MENA",
        countries: &["AE", "SA", "BH", "KW", "JO", "EG"],
        channels: &[PaymentChannel::Online, PaymentChannel::QrWallet],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "hyperpay",
        display_name: "HyperPay / Moyasar / Mada",
        region: "GCC",
        countries: &["SA", "AE", "KW", "BH", "JO"],
        channels: &[PaymentChannel::Online, PaymentChannel::TerminalEcr],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "tabby_tamara",
        display_name: "Tabby / Tamara (BNPL)",
        region: "GCC",
        countries: &["SA", "AE", "KW", "BH"],
        channels: &[PaymentChannel::Bnpl, PaymentChannel::Online],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    // Global Omnichannel
    PspProviderSpec {
        id: "stripe",
        display_name: "Stripe (Online / Terminal / Connect)",
        region: "GLOBAL",
        countries: &["US", "GB", "CA", "AU", "SG", "JP", "MX", "BR"],
        channels: &[
            PaymentChannel::Online,
            PaymentChannel::TerminalEcr,
            PaymentChannel::SoftPos,
            PaymentChannel::Payout,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "adyen",
        display_name: "Adyen (Online / Terminal API)",
        region: "GLOBAL",
        countries: &["US", "GB", "AE", "SG", "JP", "BR", "MX", "AU"],
        channels: &[
            PaymentChannel::Online,
            PaymentChannel::TerminalEcr,
            PaymentChannel::SoftPos,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "square",
        display_name: "Square",
        region: "GLOBAL",
        countries: &["US", "GB", "CA", "AU", "JP"],
        channels: &[
            PaymentChannel::Online,
            PaymentChannel::TerminalEcr,
            PaymentChannel::SoftPos,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "checkout",
        display_name: "Checkout.com",
        region: "GLOBAL/MENA",
        countries: &["AE", "SA", "EG", "GB", "US", "SG"],
        channels: &[PaymentChannel::Online, PaymentChannel::Payout],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    // Africa, Asia, LATAM, Turkey, Russia
    PspProviderSpec {
        id: "paystack",
        display_name: "Paystack / Flutterwave",
        region: "AFRICA",
        countries: &["NG", "GH", "KE", "ZA", "EG"],
        channels: &[
            PaymentChannel::Online,
            PaymentChannel::QrWallet,
            PaymentChannel::Payout,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "mpesa",
        display_name: "M-Pesa (Daraja STK Push)",
        region: "AFRICA",
        countries: &["KE", "TZ", "EG"],
        channels: &[PaymentChannel::QrWallet, PaymentChannel::Payout],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "razorpay",
        display_name: "Razorpay / Paytm / UPI",
        region: "ASIA",
        countries: &["IN"],
        channels: &[
            PaymentChannel::Online,
            PaymentChannel::QrWallet,
            PaymentChannel::Payout,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "mercado_pago",
        display_name: "Mercado Pago / Pix / Conekta",
        region: "LATAM",
        countries: &["MX", "BR", "AR", "CL", "CO"],
        channels: &[
            PaymentChannel::Online,
            PaymentChannel::TerminalEcr,
            PaymentChannel::QrWallet,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "iyzico",
        display_name: "iyzico / PayTR / Param",
        region: "TR",
        countries: &["TR"],
        channels: &[PaymentChannel::Online, PaymentChannel::TerminalEcr],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
    PspProviderSpec {
        id: "yookassa",
        display_name: "YooKassa / CloudPayments / SBP",
        region: "RU",
        countries: &["RU"],
        channels: &[
            PaymentChannel::Online,
            PaymentChannel::QrWallet,
            PaymentChannel::Payout,
        ],
        supports_refunds: true,
        supports_hmac_webhook: true,
    },
];

pub fn find_psp(id: &str) -> Option<&'static PspProviderSpec> {
    let needle = id.trim().to_ascii_lowercase();
    PSP_REGISTRY.iter().find(|p| p.id == needle)
}

pub fn list_psps_for_country(country_code: &str) -> Vec<&'static PspProviderSpec> {
    let cc = country_code.trim().to_ascii_uppercase();
    PSP_REGISTRY
        .iter()
        .filter(|p| p.countries.contains(&cc.as_str()) || p.region == "GLOBAL")
        .collect()
}

pub fn hmac_sha256_hex(secret: &str, payload: &[u8]) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    hex::encode(hmac::sign(&key, payload).as_ref())
}

/// Constant-time HMAC-SHA256 webhook signature verifier used across PSP callbacks.
pub fn verify_psp_webhook_hmac_hex(secret: &str, payload: &[u8], provided_hex: &str) -> bool {
    let Ok(sig_bytes) = hex::decode(provided_hex.trim()) else {
        return false;
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    hmac::verify(&key, payload, &sig_bytes).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn egypt_includes_all_required_psps_and_wallets() {
        let eg = list_psps_for_country("EG");
        let ids: Vec<&str> = eg.iter().map(|p| p.id).collect();
        for required in [
            "paymob",
            "fawry",
            "kashier",
            "geidea",
            "paytabs",
            "instapay",
            "meeza",
            "vodafone_cash",
            "valu",
            "tap",
            "telr",
            "stripe",
            "adyen",
            "square",
            "checkout",
        ] {
            assert!(ids.contains(&required), "missing PSP for EG: {required}");
        }
    }

    #[test]
    fn webhook_hmac_verification_accepts_valid_and_rejects_tampered() {
        let secret = "whsec_test_12345";
        let payload = br#"{"intent_id":"pi_1","status":"paid","amount_minor":36389}"#;
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
        let valid_hex = hex::encode(hmac::sign(&key, payload).as_ref());
        assert!(verify_psp_webhook_hmac_hex(secret, payload, &valid_hex));
        assert!(!verify_psp_webhook_hmac_hex(
            secret,
            br#"{"tampered":true}"#,
            &valid_hex
        ));
        assert!(!verify_psp_webhook_hmac_hex(secret, payload, "not-hex"));
    }
}
