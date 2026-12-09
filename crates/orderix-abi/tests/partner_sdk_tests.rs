#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use ed25519_dalek::SigningKey;
use orderix_abi::{OrxModManifest, execute_wasm_plugin_i32};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn test_partner_sdk_starter_templates_sign_verify_and_execute() {
    let root = repo_root();
    let signing_key = SigningKey::from_bytes(&[7u8; 32]);
    let verifying_key = signing_key.verifying_key();

    // 1. Starter Loyalty WASI Plugin
    let loyalty_dir = root.join("templates/orxmod-wasi-plugin");
    let mut loyalty_manifest: OrxModManifest =
        serde_json::from_str(&std::fs::read_to_string(loyalty_dir.join("manifest.json")).unwrap())
            .unwrap();
    let loyalty_wat = std::fs::read(loyalty_dir.join("plugin.wat")).unwrap();
    loyalty_manifest
        .sign_with_key(&loyalty_wat, &signing_key)
        .unwrap();
    loyalty_manifest
        .verify_signature(&loyalty_wat, &verifying_key)
        .unwrap();

    let abi_ver = execute_wasm_plugin_i32(
        &loyalty_wat,
        "orderix_plugin_abi_version",
        0,
        loyalty_manifest.cpu_fuel_limit,
        10,
    );
    // orderix_plugin_abi_version takes 0 args; test on_order_settled(i32) -> i32
    assert!(abi_ver.is_err());
    let points = execute_wasm_plugin_i32(
        &loyalty_wat,
        "on_order_settled",
        12500,
        loyalty_manifest.cpu_fuel_limit,
        10,
    )
    .unwrap();
    assert_eq!(points, 125);

    // 2. Optional Industrial / MRP Add-On Starter
    let mrp_dir = root.join("templates/orxmod-industrial-mrp");
    let mut mrp_manifest: OrxModManifest =
        serde_json::from_str(&std::fs::read_to_string(mrp_dir.join("manifest.json")).unwrap())
            .unwrap();
    let mrp_wat = std::fs::read(mrp_dir.join("plugin.wat")).unwrap();
    mrp_manifest.sign_with_key(&mrp_wat, &signing_key).unwrap();
    mrp_manifest
        .verify_signature(&mrp_wat, &verifying_key)
        .unwrap();

    let dispatched = execute_wasm_plugin_i32(
        &mrp_wat,
        "on_work_order_dispatch",
        42,
        mrp_manifest.cpu_fuel_limit,
        10,
    )
    .unwrap();
    assert_eq!(dispatched, 42);
    let rejected = execute_wasm_plugin_i32(
        &mrp_wat,
        "on_work_order_dispatch",
        0,
        mrp_manifest.cpu_fuel_limit,
        10,
    )
    .unwrap();
    assert_eq!(rejected, -1);

    // Tampered wasm bytes must fail Ed25519 verification
    assert!(
        mrp_manifest
            .verify_signature(b"(module)", &verifying_key)
            .is_err()
    );
}
