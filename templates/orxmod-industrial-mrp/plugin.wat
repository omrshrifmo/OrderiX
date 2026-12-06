(module
  (func (export "orderix_plugin_abi_version") (result i32)
    i32.const 1)
  (func (export "on_work_order_dispatch") (param $planned_units i32) (result i32)
    (if (result i32) (i32.le_s (local.get $planned_units) (i32.const 0))
      (then (i32.const -1))
      (else (local.get $planned_units))))
)
