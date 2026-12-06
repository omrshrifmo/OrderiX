//! OrderiX `.orxmod` WASI Plugin Starter Template (`ix-abi v1`)
#[unsafe(no_mangle)]
pub extern "C" fn orderix_plugin_abi_version() -> i32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn on_order_settled(_amount_minor: i64) -> i32 {
    0
}
