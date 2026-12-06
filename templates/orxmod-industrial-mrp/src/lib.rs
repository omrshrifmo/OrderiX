//! OrderiX Optional Industrial / MRP `.orxmod` Add-on Starter (`ix-abi v1`)
#[unsafe(no_mangle)]
pub extern "C" fn orderix_plugin_abi_version() -> i32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn on_work_order_dispatch(planned_units: i32) -> i32 {
    if planned_units <= 0 {
        return -1;
    }
    planned_units
}
