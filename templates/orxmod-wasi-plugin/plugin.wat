(module
  (func (export "orderix_plugin_abi_version") (result i32)
    i32.const 1)
  (func (export "on_order_settled") (param $amount_minor i32) (result i32)
    (i32.div_s (local.get $amount_minor) (i32.const 100)))
)
