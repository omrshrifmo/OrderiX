# Route Permission Matrix (`v6.0.0`)

OrderiX enforces 11-tier hospitality and enterprise RBAC across all Axum HTTP routes and Tauri IPC commands. Orders are never ownership-gated (`order.user_id !== user.userId` checks are forbidden); authorization is strictly role- and action-scoped.

## Role Tiers

- `OWNER`: Full system, fiscal, GL, CPA Vault, licensing, and break-glass override.
- `GM`: Multi-branch operations, P&L, workforce, procurement approvals.
- `ACCOUNTANT`: Full 4-level COA, GL, trial balances, EAS/IFRS statements, tax packs (no POS void override).
- `BOM_MANAGER`: Recipes, `i64` micro-unit BOM, supplier costs, and stocktake (protects trade-secret supplier margins from floor staff).
- `SHIFT_MANAGER`: Shift open/close, refund/void Manager PIN approval, receiving inbox, labor-to-sales %.
- `CASHIER`: POS checkout, payment queue, petty cash paid-out icon flow, blind cash declaration.
- `BARISTA` / `KITCHEN` / `SHIASH` / `RUNNER`: Station KDS transitions (`PENDING -> ACCEPTED -> READY -> DELIVERED`) and station SOP checklists.
- `JOKER`: Cross-station runner/cashier flex role with explicit station assignment.

## Endpoint Matrix

| Route Prefix | Allowed Roles | Guard |
| --- | --- | --- |
| `/api/health`, `/api/auth/*`, `/lite` | Public / Token | Rate-limited per IP |
| `/api/orders`, `/api/payments` | `CASHIER`, `SHIFT_MANAGER`, `GM`, `OWNER`, `JOKER` | Device Trust + JWT |
| `/api/orders/*/refund` | `SHIFT_MANAGER`, `GM`, `OWNER` | Manager PIN + Credit Note `381` |
| `/api/kds/*` | `BARISTA`, `KITCHEN`, `SHIASH`, `RUNNER`, `SHIFT_MANAGER`, `GM`, `OWNER` | Station-scoped JWT |
| `/api/bom/*`, `/api/supplies/*` | `BOM_MANAGER`, `GM`, `OWNER` | Margin-protected |
| `/api/accounting/*`, `/api/cpa-vault/*` | `ACCOUNTANT`, `OWNER` | Period-lock enforced |
| `/api/admin/*`, `/api/license/*`, `/api/backup/*` | `OWNER` | Owner PIN / Break-glass |
