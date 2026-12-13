//! OrderiX `.orxmod` MENA EMV payments connector (`ix-abi v1`).
//!
//! Dispatches payment intents to Paymob / Geidea / Fawry (reusing the
//! `/api/payments/qr-intent` patterns), captures terminal references on
//! orders, and reconciles end-of-shift card batches against the blind
//! Z-report. All money is integer minor units; no floats.

#[unsafe(no_mangle)]
pub extern "C" fn orderix_plugin_abi_version() -> i32 {
    1
}

/// Route a payment intent to a gateway. Returns the gateway index
/// (0=Paymob, 1=Geidea, 2=Fawry) or -1 for an unknown channel.
#[unsafe(no_mangle)]
pub extern "C" fn dispatch_intent(channel: i32) -> i32 {
    match channel {
        0 | 1 | 2 => channel,
        _ => -1,
    }
}

/// Settle one card batch against the blind Z total.
/// Returns the signed variance in minor units (batch - Z); 0 = balanced.
/// The host posts any nonzero variance through the existing journal
/// pipeline so the discrepancy stays auditable.
#[unsafe(no_mangle)]
pub extern "C" fn batch_variance_minor(batch_total_minor: i64, z_total_minor: i64) -> i64 {
    batch_total_minor - z_total_minor
}
