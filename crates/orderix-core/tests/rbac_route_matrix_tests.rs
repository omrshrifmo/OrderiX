use orderix_core::workforce_cctv::is_role_authorized_for_route;

#[test]
fn test_11_tier_cafe_rbac_matrix() {
    assert!(is_role_authorized_for_route("BOM_MANAGER", "/api/bom"));
    assert!(!is_role_authorized_for_route("CASHIER", "/api/bom"));
    assert!(is_role_authorized_for_route("SHIASH", "/api/kds"));
    assert!(is_role_authorized_for_route("JOKER", "/api/orders"));
    assert!(is_role_authorized_for_route(
        "OWNER",
        "/api/finance/period-lock"
    ));
    assert!(!is_role_authorized_for_route(
        "BARISTA",
        "/api/finance/period-lock"
    ));
}
