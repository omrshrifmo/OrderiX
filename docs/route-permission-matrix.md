# Axum Route-Permission Matrix (11-Tier Cafe RBAC)

OrderiX enforces 11-tier role-based access control in `crates/orderix-core/src/security.rs` (`enforce_cafe_rbac`) and `crates/orderix-core/src/workforce_cctv.rs` (`is_role_authorized_for_route`), verified by `crates/orderix-core/tests/rbac_route_matrix_tests.rs`.

| Route Prefix | Allowed Roles |
| --- | --- |
| `/api/health`, `/api/auth`, `/lite` | Public / All authenticated roles |
| `/api/orders`, `/api/payments` | `CASHIER`, `SHIFT_MANAGER`, `GM`, `OWNER`, `JOKER` |
| `/api/orders/refund` | `SHIFT_MANAGER`, `GM`, `OWNER` (plus Ultimate Void Rule PIN + reason + handshake) |
| `/api/kds` | `BARISTA`, `KITCHEN`, `SHIASH`, `RUNNER`, `SHIFT_MANAGER`, `GM`, `OWNER` |
| `/api/bom`, `/api/supplies` | `BOM_MANAGER`, `GM`, `OWNER` |
| `/api/accounting`, `/api/cpa-vault` | `ACCOUNTANT`, `OWNER` |
| `/api/admin`, `/api/license`, `/api/backup`, `/api/finance/period-lock` | `OWNER` |
