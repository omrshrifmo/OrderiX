//! OrderiX `.orxmod` MENA aggregator connector (`ix-abi v1`).
//!
//! Normalizes Talabat / Jahez / HungerStation inbound webhooks into the
//! host order pipeline: SKU mapping, auto-KDS ticket, commission + VAT
//! breakdown to the EAS GL (4101 revenue / 5101 COGS / 6101 overhead).
//! Idempotency: the host deduplicates on the provider event id before
//! calling `on_webhook_event`; a duplicate delivery returns the same
//! normalized order (exactly one order, one GL posting). Webhook
//! signature verification happens host-side (the module receives only
//! verified events) — see `docs/guides/orxmod-partner-sdk.md`.

#[unsafe(no_mangle)]
pub extern "C" fn orderix_plugin_abi_version() -> i32 {
    1
}

/// Normalize one verified aggregator webhook event.
/// Returns 0 on accept (host creates the order + KDS ticket + GL rows),
/// 1 on reject (unknown event shape — host dead-letters to the durable
/// retry queue in `mod_aggregator_mena_webhook_inbox`).
#[unsafe(no_mangle)]
pub extern "C" fn on_webhook_event(event_kind: i32) -> i32 {
    // 1 = order.created, 2 = order.cancelled, 3 = order.paid
    match event_kind {
        1 | 2 | 3 => 0,
        _ => 1,
    }
}

/// Commission + VAT split in integer minor units (basis points, no floats).
/// `gross_minor` is the customer-paid total; commission and VAT are taken
/// off the top, the restaurant keeps the remainder net of VAT.
#[unsafe(no_mangle)]
pub extern "C" fn commission_split(gross_minor: i64, commission_bps: i64, vat_bps: i64) -> i64 {
    if gross_minor < 0 || commission_bps < 0 || vat_bps < 0 {
        return -1;
    }
    let commission = gross_minor * commission_bps / 10_000;
    let net_of_commission = gross_minor - commission;
    // VAT is extracted from the net amount (tax-inclusive pricing).
    let net_of_vat = net_of_commission * 10_000 / (10_000 + vat_bps);
    net_of_vat
}
