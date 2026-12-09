#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use orderix_core::security::{enforce_cafe_rbac, verify_ultimate_void_handshake};
use orderix_core::workforce_cctv::is_role_authorized_for_route;

#[test]
fn test_11_tier_cafe_rbac_matrix() {
    assert!(is_role_authorized_for_route("BOM_MANAGER", "/api/bom"));
    assert!(!is_role_authorized_for_route("CASHIER", "/api/bom"));
    assert!(is_role_authorized_for_route("SHIASH", "/api/kds"));
    assert!(enforce_cafe_rbac("JOKER", "/api/orders"));
    assert!(enforce_cafe_rbac("OWNER", "/api/finance/period-lock"));
    assert!(!enforce_cafe_rbac("BARISTA", "/api/finance/period-lock"));

    assert!(verify_ultimate_void_handshake("1234", "1234", "Customer cancelled", true).is_ok());
    assert!(verify_ultimate_void_handshake("0000", "1234", "Customer cancelled", true).is_err());
    assert!(verify_ultimate_void_handshake("1234", "1234", "", true).is_err());
    assert!(verify_ultimate_void_handshake("1234", "1234", "Reason", false).is_err());
}
