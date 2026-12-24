use std::path::PathBuf;

use anyhow::{Context, Result};
use ed25519_dalek::SigningKey;
use orderix_core::backup::{verify_and_restore_encrypted_backup, write_encrypted_usb_mirror};
use orderix_core::importers::{ImporterSource, execute_coa_import, execute_competitor_import_auto};
use orderix_core::license::{OrxLicV6Payload, sign_orxlic_v6, verify_orxlic_v6};
use orderix_db::{
    configure_connection_pragmas, detect_ram_tier, migrate_to_v6, rollback_from_snapshot,
};
use rusqlite::Connection;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("help");
    match cmd {
        "serve" => cmd_serve(&args[2..]),
        "migrate" => cmd_migrate(&args[2..]),
        "rollback" => cmd_rollback(&args[2..]),
        "keygen" => cmd_keygen(&args[2..]),
        "import" => cmd_import(&args[2..]),
        "backup" => cmd_backup(&args[2..]),
        "restore" => cmd_restore(&args[2..]),
        "bench" => cmd_bench(&args[2..]),
        _ => {
            println!("orderix-cli v{}", env!("CARGO_PKG_VERSION"));
            println!(
                "Commands: serve | migrate | rollback | keygen | import | backup | restore | bench"
            );
            Ok(())
        }
    }
}

fn flag_val<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == key).map(|w| w[1].as_str())
}

fn cmd_migrate(args: &[String]) -> Result<()> {
    let db_path = PathBuf::from(flag_val(args, "--db").context("--db <path> required")?);
    let backup_dir = flag_val(args, "--backup-dir").map(PathBuf::from);
    let mut conn = Connection::open(&db_path)?;
    configure_connection_pragmas(&conn, false, detect_ram_tier())?;
    let report = migrate_to_v6(&mut conn, backup_dir.as_deref())?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn cmd_rollback(args: &[String]) -> Result<()> {
    let snap = PathBuf::from(flag_val(args, "--snapshot").context("--snapshot <path> required")?);
    let target = PathBuf::from(flag_val(args, "--db").context("--db <path> required")?);
    let check = rollback_from_snapshot(&snap, &target)?;
    println!("rollback ok: integrity_check={check}");
    Ok(())
}

fn cmd_keygen(args: &[String]) -> Result<()> {
    let hwid = flag_val(args, "--hwid").unwrap_or("*");
    let edition = flag_val(args, "--edition").unwrap_or("enterprise");
    let verticals: Vec<String> = flag_val(args, "--verticals")
        .unwrap_or("orderiX")
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let max_branches: u32 = flag_val(args, "--branches")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let max_terminals: u32 = flag_val(args, "--terminals")
        .and_then(|s| s.parse().ok())
        .unwrap_or(4);
    let mut seed = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut seed);
    let sk = SigningKey::from_bytes(&seed);
    let vk = sk.verifying_key();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let payload = OrxLicV6Payload {
        // License wire-format schema version — intentionally NOT the app
        // version: license.rs rejects any value != "6.0.0".
        schema_version: "6.0.0".to_string(),
        hwid: hwid.to_string(),
        edition: edition.to_string(),
        verticals,
        modules: vec!["orx-bizarch".to_string()],
        max_branches,
        max_terminals,
        expires_at_ms: None,
        offline_grace_days: 30,
        issued_at_ms: now_ms,
    };
    let token = sign_orxlic_v6(&payload, &sk)?;
    let verified = verify_orxlic_v6(&token, hwid, &vk, now_ms)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "public_key_hex": hex::encode(vk.to_bytes()),
            "token": token,
            "verified_hwid": verified.hwid,
            "verticals": verified.verticals
        }))?
    );
    Ok(())
}

fn cmd_import(args: &[String]) -> Result<()> {
    let source_str = flag_val(args, "--source").context(
        "--source foodics|odoo|erpnext|square|toast|quickbooks|zoho|loyverse|daftra|excel required",
    )?;
    let csv_path = PathBuf::from(flag_val(args, "--file").context("--file <csv|json> required")?);
    let db_path = PathBuf::from(flag_val(args, "--db").context("--db <path> required")?);
    let kind = flag_val(args, "--kind").unwrap_or("catalog");
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let source = match source_str {
        "foodics" => ImporterSource::Foodics,
        "odoo" => ImporterSource::Odoo,
        "erpnext" => ImporterSource::ErpNext,
        "square" => ImporterSource::Square,
        "toast" => ImporterSource::Toast,
        "quickbooks" => ImporterSource::QuickBooks,
        "zoho" => ImporterSource::Zoho,
        "loyverse" => ImporterSource::Loyverse,
        "daftra" => ImporterSource::Daftra,
        _ => ImporterSource::ExcelUtf8Bom,
    };
    let raw = std::fs::read_to_string(&csv_path)?;
    let mut conn = Connection::open(&db_path)?;
    orderix_core::schema::init_schema(&conn)?;
    if kind.eq_ignore_ascii_case("coa") {
        let report = execute_coa_import(&mut conn, source, &raw, dry_run)?;
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else if kind.eq_ignore_ascii_case("historical_orders") || kind.eq_ignore_ascii_case("orders")
    {
        let report = orderix_core::importers::execute_historical_orders_import(
            &mut conn, source, &raw, dry_run,
        )?;
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        let report = execute_competitor_import_auto(&mut conn, source, &raw, dry_run)?;
        println!("{}", serde_json::to_string_pretty(&report)?);
    }
    Ok(())
}

fn cmd_backup(args: &[String]) -> Result<()> {
    let db_path = PathBuf::from(flag_val(args, "--db").context("--db <path> required")?);
    let out_dir = PathBuf::from(flag_val(args, "--out-dir").context("--out-dir <dir> required")?);
    let pass = flag_val(args, "--passphrase").context("--passphrase <secret> required")?;
    let (bak_path, manifest) = write_encrypted_usb_mirror(&db_path, &out_dir, pass)?;
    println!(
        "backup ok: {} (sha256={})",
        bak_path.display(),
        manifest.plaintext_sha256
    );
    Ok(())
}

fn cmd_restore(args: &[String]) -> Result<()> {
    let bak_path =
        PathBuf::from(flag_val(args, "--backup").context("--backup <file.orxbak> required")?);
    let manifest_path = PathBuf::from(format!("{}.manifest.json", bak_path.display()));
    let out_db = PathBuf::from(flag_val(args, "--out").context("--out <db> required")?);
    let pass = flag_val(args, "--passphrase").context("--passphrase <secret> required")?;
    let sha = verify_and_restore_encrypted_backup(&bak_path, &manifest_path, pass, &out_db)?;
    println!("restore ok: {} (sha256={sha})", out_db.display());
    Ok(())
}

fn cmd_bench(_args: &[String]) -> Result<()> {
    println!(
        "Use `cargo test -p orderix-core --test wave0_forensic_tests` for 100k/365k benchmarks."
    );
    Ok(())
}

fn cmd_serve(args: &[String]) -> Result<()> {
    let db_path = PathBuf::from(flag_val(args, "--db").context("--db <path> required")?);
    let data_dir = flag_val(args, "--data-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            db_path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .to_path_buf()
        });
    let e2e_seed = args.iter().any(|a| a == "--e2e-seed");
    if let Some(dir) = flag_val(args, "--frontend-dir") {
        // SAFETY: set before runtime/workers spawn; no concurrent env access.
        unsafe { std::env::set_var("ORDERIX_FRONTEND_DIR", dir) };
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let db = orderix_core::db::OrderixDb::open(&db_path, 8)?;
    let mut state = orderix_core::server::AppState::new(
        db.clone(),
        data_dir,
        orderix_core::replication::NodeTopologyRole::PrimaryHub,
    )?;

    if e2e_seed {
        use ed25519_dalek::Signer as _;
        use ed25519_dalek::pkcs8::EncodePublicKey as _;
        let mut seed = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut seed);
        let sk = SigningKey::from_bytes(&seed);
        let vk_pem = sk
            .verifying_key()
            .to_public_key_pem(ed25519_dalek::pkcs8::spki::der::pem::LineEnding::LF)?;
        let hwid = orderix_core::license::get_hardware_fingerprint();
        let payload = serde_json::json!({
            "edition": "enterprise",
            "features": orderix_core::license::ALL_V5_FEATURES,
            "hwid": hwid,
        })
        .to_string();
        let sig = sk.sign(payload.as_bytes());
        let env = orderix_core::license::LicenseFileEnvelope {
            format: Some("orderix_v5".to_string()),
            tier: "forever".to_string(),
            edition: Some("enterprise".to_string()),
            features: None,
            hwid: Some(hwid),
            payload,
            signature: hex::encode(sig.to_bytes()),
        };
        let pub_clone = vk_pem.clone();
        rt.block_on(async {
            db.write(move |conn| {
                orderix_core::license::activate_license_record(conn, &env, Some(&pub_clone))?;
                for (id, name, email, role) in [
                    ("e2e-owner", "E2E owner", "owner@orderix.local", "owner"),
                    ("e2e-manager", "E2E manager", "manager@orderix.local", "manager"),
                    ("e2e-server", "E2E server", "server@orderix.local", "server"),
                ] {
                    conn.execute(
                        "INSERT OR IGNORE INTO users (id, name, email, password_hash, role, is_active)
                         VALUES (?1, ?2, ?3, 'e2e-hash', ?4, 1)",
                        rusqlite::params![id, name, email, role],
                    )?;
                }
                for (key, value) in [
                    ("country", "TH"),
                    ("currency", "THB"),
                    ("timezone", "Asia/Bangkok"),
                    ("billing_type", "prepaid"),
                    ("business_type", "restaurant"),
                    ("tables_required", "false"),
                    ("whatsapp_enabled", "true"),
                    ("taxes_enabled", "true"),
                    ("language", "en"),
                    ("business_name", "E2E Cafe"),
                    ("store_name", "E2E Cafe"),
                ] {
                    conn.execute(
                        "INSERT OR REPLACE INTO settings (key, value, updated_at) VALUES (?1, ?2, datetime('now'))",
                        rusqlite::params![key, value],
                    )?;
                }
                conn.execute(
                    "INSERT OR IGNORE INTO categories (id, name, sort_order, is_active) VALUES ('e2e-category', 'E2E Menu', 1, 1)",
                    [],
                )?;
                conn.execute(
                    "INSERT OR IGNORE INTO products (id, category_id, name, price_minor, track_inventory, quantity_micro, is_active, sort_order)
                     VALUES ('e2e-product', 'e2e-category', 'E2E Coffee', 6000, 0, 999000000, 1, 1)",
                    [],
                )?;
                Ok(serde_json::json!({}))
            })
            .await
        })?;
        state.custom_license_pubkey_pem = Some(vk_pem);
    }

    rt.block_on(async move {
        orderix_core::server::start_unified_servers(state, [127, 0, 0, 1]).await?;
        println!(
            "OrderiX v{} pure-Rust servers listening on 127.0.0.1:3001/3002/3003/3009",
            env!("CARGO_PKG_VERSION")
        );
        tokio::signal::ctrl_c().await?;
        Ok::<(), anyhow::Error>(())
    })?;
    Ok(())
}
