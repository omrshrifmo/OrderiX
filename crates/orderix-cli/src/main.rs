use std::path::PathBuf;

use anyhow::{Context, Result};
use ed25519_dalek::SigningKey;
use orderix_core::backup::{verify_and_restore_encrypted_backup, write_encrypted_usb_mirror};
use orderix_core::importers::{ImporterSource, execute_competitor_import};
use orderix_core::license::{OrxLicV6Payload, sign_orxlic_v6, verify_orxlic_v6};
use orderix_db::{
    configure_connection_pragmas, detect_ram_tier, migrate_to_v6, rollback_from_snapshot,
};
use rusqlite::Connection;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("help");
    match cmd {
        "migrate" => cmd_migrate(&args[2..]),
        "rollback" => cmd_rollback(&args[2..]),
        "keygen" => cmd_keygen(&args[2..]),
        "import" => cmd_import(&args[2..]),
        "backup" => cmd_backup(&args[2..]),
        "restore" => cmd_restore(&args[2..]),
        "bench" => cmd_bench(&args[2..]),
        _ => {
            println!("orderix-cli v{}", env!("CARGO_PKG_VERSION"));
            println!("Commands: migrate | rollback | keygen | import | backup | restore | bench");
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
            "version": "6.0.0",
            "public_key_hex": hex::encode(vk.to_bytes()),
            "token": token,
            "verified_hwid": verified.hwid,
            "verticals": verified.verticals
        }))?
    );
    Ok(())
}

fn cmd_import(args: &[String]) -> Result<()> {
    let source_str = flag_val(args, "--source")
        .context("--source foodics|odoo|loyverse|daftra|excel required")?;
    let csv_path = PathBuf::from(flag_val(args, "--file").context("--file <csv> required")?);
    let db_path = PathBuf::from(flag_val(args, "--db").context("--db <path> required")?);
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let source = match source_str {
        "foodics" => ImporterSource::Foodics,
        "odoo" => ImporterSource::Odoo,
        "loyverse" => ImporterSource::Loyverse,
        "daftra" => ImporterSource::Daftra,
        _ => ImporterSource::ExcelUtf8Bom,
    };
    let raw = std::fs::read_to_string(&csv_path)?;
    let mut conn = Connection::open(&db_path)?;
    orderix_core::schema::init_schema(&conn)?;
    let report = execute_competitor_import(&mut conn, source, &raw, dry_run)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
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
