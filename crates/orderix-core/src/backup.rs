use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{Context, Result};
use rand::RngCore;
use rusqlite::Connection;
use rusqlite::backup::Backup;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub version: u8,
    pub file_name: String,
    pub plaintext_sha256: String,
    pub encrypted_sha256: String,
    pub salt_hex: String,
    pub nonce_hex: String,
    pub created_at_utc: String,
    pub size_bytes: usize,
}

fn derive_key(passphrase: &str, salt: &[u8; 16]) -> [u8; 32] {
    // Multi-round salted SHA-256 key derivation (65,536 rounds, zero external dependencies)
    let mut h = Sha256::new();
    h.update(b"orderix-backup-v5|");
    h.update(salt);
    h.update(passphrase.as_bytes());
    let mut state: [u8; 32] = h.finalize().into();
    for _ in 0..65_536 {
        let mut round = Sha256::new();
        round.update(state);
        round.update(salt);
        state = round.finalize().into();
    }
    state
}

pub fn create_sqlite_snapshot(src_db: &Path, dst_db: &Path) -> Result<String> {
    if let Some(parent) = dst_db.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let src = Connection::open(src_db)?;
    let mut dst = Connection::open(dst_db)?;
    let backup = Backup::new(&src, &mut dst)?;
    backup.run_to_completion(256, std::time::Duration::from_millis(5), None)?;
    drop(backup);
    drop(dst);
    let bytes = std::fs::read(dst_db)?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

pub fn write_encrypted_usb_mirror(
    src_db: &Path,
    mirror_dir: &Path,
    passphrase: &str,
) -> Result<(PathBuf, BackupManifest)> {
    std::fs::create_dir_all(mirror_dir)?;
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let tmp_snap = mirror_dir.join(format!(".tmp-{stamp}.db"));
    let plaintext_sha256 = create_sqlite_snapshot(src_db, &tmp_snap)?;
    let plaintext = std::fs::read(&tmp_snap)?;
    let _ = std::fs::remove_file(&tmp_snap);

    let mut salt = [0u8; 16];
    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut salt);
    rand::thread_rng().fill_bytes(&mut nonce_bytes);

    let key = derive_key(passphrase, &salt);
    let cipher =
        Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow::anyhow!("cipher init failed: {e}"))?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, plaintext.as_ref())
        .map_err(|e| anyhow::anyhow!("encryption failed: {e}"))?;

    let enc_name = format!("orderix-backup-{stamp}.orxbak");
    let enc_path = mirror_dir.join(&enc_name);
    std::fs::write(&enc_path, &ciphertext)?;
    let encrypted_sha256 = hex::encode(Sha256::digest(&ciphertext));

    let manifest = BackupManifest {
        version: 1,
        file_name: enc_name.clone(),
        plaintext_sha256,
        encrypted_sha256,
        salt_hex: hex::encode(salt),
        nonce_hex: hex::encode(nonce_bytes),
        created_at_utc: chrono::Utc::now().to_rfc3339(),
        size_bytes: ciphertext.len(),
    };
    let manifest_path = mirror_dir.join(format!("{enc_name}.manifest.json"));
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;
    let _ = enforce_backup_retention(mirror_dir);
    Ok((enc_path, manifest))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionReport {
    pub kept_daily: usize,
    pub kept_monthly: usize,
    pub total_kept: usize,
    pub deleted_count: usize,
}

fn extract_backup_ym_ymd(file_name: &str) -> Option<(String, String)> {
    // Matches orderix-backup-YYYYMMDD-HHMMSS.orxbak or *-YYYYMMDD*.db
    for part in file_name.split(['-', '_', '.']) {
        if part.len() == 8 && part.bytes().all(|b| b.is_ascii_digit()) {
            let y = &part[0..4];
            let m = &part[4..6];
            let d = &part[6..8];
            return Some((format!("{y}-{m}"), format!("{y}-{m}-{d}")));
        }
    }
    None
}

/// Enforces the 30-daily + 12-monthly local backup retention policy on `backup_dir`.
pub fn enforce_backup_retention(backup_dir: &Path) -> Result<RetentionReport> {
    prune_local_backups(backup_dir, 30, 12)
}

pub fn prune_local_backups(
    backup_dir: &Path,
    keep_daily: usize,
    keep_monthly: usize,
) -> Result<RetentionReport> {
    if !backup_dir.exists() {
        return Ok(RetentionReport {
            kept_daily: 0,
            kept_monthly: 0,
            total_kept: 0,
            deleted_count: 0,
        });
    }

    let mut entries: Vec<(String, PathBuf, String, String)> = Vec::new();
    for entry in std::fs::read_dir(backup_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(".tmp-") {
            continue;
        }
        if !(name.ends_with(".orxbak") || name.ends_with(".db")) {
            continue;
        }
        let (ym, ymd) = extract_backup_ym_ymd(&name).unwrap_or_else(|| {
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            let dt: chrono::DateTime<chrono::Utc> = modified.into();
            (
                dt.format("%Y-%m").to_string(),
                dt.format("%Y-%m-%d").to_string(),
            )
        });
        entries.push((name, path, ym, ymd));
    }

    // Newest first by day then filename
    entries.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| b.0.cmp(&a.0)));

    let mut daily_days = std::collections::HashSet::new();
    let mut monthly_months = std::collections::HashSet::new();
    let mut kept_paths = std::collections::HashSet::new();

    for (_, path, _, ymd) in &entries {
        if daily_days.len() < keep_daily && !daily_days.contains(ymd) {
            daily_days.insert(ymd.clone());
            kept_paths.insert(path.clone());
        }
    }

    for (_, path, ym, _) in &entries {
        if monthly_months.len() < keep_monthly && !monthly_months.contains(ym) {
            monthly_months.insert(ym.clone());
            kept_paths.insert(path.clone());
        }
    }

    let mut deleted_count = 0usize;
    for (name, path, _, _) in &entries {
        if !kept_paths.contains(path) {
            if std::fs::remove_file(path).is_ok() {
                deleted_count += 1;
            }
            let manifest = backup_dir.join(format!("{name}.manifest.json"));
            if manifest.exists() {
                let _ = std::fs::remove_file(&manifest);
            }
        }
    }

    Ok(RetentionReport {
        kept_daily: daily_days.len(),
        kept_monthly: monthly_months.len(),
        total_kept: kept_paths.len(),
        deleted_count,
    })
}

pub fn verify_and_restore_encrypted_backup(
    enc_path: &Path,
    manifest_path: &Path,
    passphrase: &str,
    out_db_path: &Path,
) -> Result<String> {
    let manifest: BackupManifest = serde_json::from_slice(&std::fs::read(manifest_path)?)?;
    let ciphertext = std::fs::read(enc_path)?;
    let actual_enc_sha = hex::encode(Sha256::digest(&ciphertext));
    anyhow::ensure!(
        actual_enc_sha == manifest.encrypted_sha256,
        "encrypted backup SHA-256 mismatch"
    );

    let salt_vec = hex::decode(&manifest.salt_hex).context("invalid salt hex")?;
    let nonce_vec = hex::decode(&manifest.nonce_hex).context("invalid nonce hex")?;
    let salt: [u8; 16] = salt_vec
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad salt length"))?;
    let nonce_arr: [u8; 12] = nonce_vec
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad nonce length"))?;

    let key = derive_key(passphrase, &salt);
    let cipher =
        Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow::anyhow!("cipher init failed: {e}"))?;
    let plaintext = cipher
        .decrypt(Nonce::from_slice(&nonce_arr), ciphertext.as_ref())
        .map_err(|_| anyhow::anyhow!("invalid recovery passphrase or corrupted backup"))?;

    let actual_plain_sha = hex::encode(Sha256::digest(&plaintext));
    anyhow::ensure!(
        actual_plain_sha == manifest.plaintext_sha256,
        "decrypted SQLite SHA-256 mismatch"
    );

    if let Some(parent) = out_db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(out_db_path, &plaintext)?;
    let conn = Connection::open(out_db_path)?;
    let integrity: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
    anyhow::ensure!(
        integrity == "ok",
        "restored DB integrity check failed: {integrity}"
    );
    Ok(actual_plain_sha)
}

/// Runs one nightly snapshot + 30-daily/12-monthly retention cycle.
pub fn run_nightly_backup_cycle(
    src_db: &Path,
    backup_dir: &Path,
) -> Result<(PathBuf, String, RetentionReport)> {
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let dst_db = backup_dir.join(format!("orderix-backup-{stamp}.db"));
    let sha256 = create_sqlite_snapshot(src_db, &dst_db)?;
    let report = enforce_backup_retention(backup_dir)?;
    Ok((dst_db, sha256, report))
}

/// Spawns a background nightly `tokio` scheduler that runs `create_sqlite_snapshot` +
/// `enforce_backup_retention` (30 daily + 12 monthly) every 24 hours.
pub fn start_nightly_backup_scheduler(src_db: PathBuf, backup_dir: PathBuf) {
    use std::sync::OnceLock;
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }

    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(24 * 60 * 60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Skip immediate startup tick; first nightly backup runs after 24h interval.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let src = src_db.clone();
            let dir = backup_dir.clone();
            let res =
                tokio::task::spawn_blocking(move || run_nightly_backup_cycle(&src, &dir)).await;
            match res {
                Ok(Ok((path, _sha, report))) => {
                    tracing::info!(
                        backup_path = %path.display(),
                        kept_daily = report.kept_daily,
                        kept_monthly = report.kept_monthly,
                        deleted = report.deleted_count,
                        "nightly SQLite backup cycle completed"
                    );
                }
                Ok(Err(e)) => {
                    tracing::warn!(error = %e, "nightly SQLite backup cycle failed");
                }
                Err(e) => {
                    tracing::warn!(error = %e, "nightly SQLite backup task panicked");
                }
            }
        }
    });
}

/// Generates a portable recovery passphrase QR SVG for offline/USB disaster recovery.
pub fn generate_recovery_passphrase_qr_svg(passphrase: &str) -> Result<String> {
    let trimmed = passphrase.trim();
    anyhow::ensure!(!trimmed.is_empty(), "recovery passphrase must not be empty");
    let payload = format!("orderix://recovery?passphrase={trimmed}");
    let code = qrcode::QrCode::new(payload.as_bytes()).context("failed encoding recovery QR")?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(240, 240)
        .build())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudBackupProvider {
    GoogleDrive,
    Dropbox,
    UsbMirror,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DropboxBackupReceipt {
    pub provider: CloudBackupProvider,
    pub dropbox_path: String,
    pub local_archive_path: String,
    pub encrypted_sha256: String,
    pub uploaded_remote: bool,
}

/// Unified Dropbox cloud backup adapter alongside Google Drive and USB mirror.
/// Stages an AES-256-GCM encrypted `.orxbak` snapshot locally and uploads to Dropbox Content API
/// when `ORDERIX_DROPBOX_ACCESS_TOKEN` is configured (fails gracefully offline).
pub struct DropboxBackupAdapter {
    pub remote_folder: String,
    pub access_token: Option<String>,
}

impl DropboxBackupAdapter {
    pub fn from_env() -> Self {
        Self {
            remote_folder: std::env::var("ORDERIX_DROPBOX_FOLDER")
                .unwrap_or_else(|_| "/OrderiX-Backups".to_string()),
            access_token: std::env::var("ORDERIX_DROPBOX_ACCESS_TOKEN")
                .ok()
                .filter(|v| !v.trim().is_empty()),
        }
    }

    pub fn stage_encrypted_backup(
        &self,
        src_db: &Path,
        staging_dir: &Path,
        passphrase: &str,
    ) -> Result<DropboxBackupReceipt> {
        let (enc_path, manifest) = write_encrypted_usb_mirror(src_db, staging_dir, passphrase)?;
        let folder = self.remote_folder.trim_end_matches('/');
        let dropbox_path = format!("{folder}/{}", manifest.file_name);
        Ok(DropboxBackupReceipt {
            provider: CloudBackupProvider::Dropbox,
            dropbox_path,
            local_archive_path: enc_path.to_string_lossy().to_string(),
            encrypted_sha256: manifest.encrypted_sha256,
            uploaded_remote: false,
        })
    }

    pub async fn upload_staged_backup(
        &self,
        src_db: &Path,
        staging_dir: &Path,
        passphrase: &str,
        offline_mode: bool,
    ) -> Result<DropboxBackupReceipt> {
        let mut receipt = self.stage_encrypted_backup(src_db, staging_dir, passphrase)?;
        if offline_mode {
            return Ok(receipt);
        }
        let Some(ref token) = self.access_token else {
            return Ok(receipt);
        };
        let bytes = std::fs::read(&receipt.local_archive_path)?;
        let arg_header = serde_json::json!({
            "path": receipt.dropbox_path,
            "mode": "overwrite",
            "autorename": false,
            "mute": true
        })
        .to_string();
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()?;
        let resp = client
            .post("https://content.dropboxapi.com/2/files/upload")
            .bearer_auth(token)
            .header("Dropbox-API-Arg", arg_header)
            .header("Content-Type", "application/octet-stream")
            .body(bytes)
            .send()
            .await?;
        if resp.status().is_success() {
            receipt.uploaded_remote = true;
        }
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_30_daily_12_monthly_retention() {
        let dir = std::env::temp_dir().join(format!("orderix-ret-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // 30 daily backups in 2026-11 (counts as 1 month: 2026-11) + 11 prior monthly backups in 2025 (total 12 months)
        for d in 1..=30 {
            let f = dir.join(format!("orderix-backup-202611{d:02}-120000.orxbak"));
            std::fs::write(&f, b"x").unwrap();
            std::fs::write(
                dir.join(format!(
                    "orderix-backup-202611{d:02}-120000.orxbak.manifest.json"
                )),
                b"{}",
            )
            .unwrap();
        }
        for m in 2..=12 {
            let f = dir.join(format!("orderix-backup-2025{m:02}01-120000.orxbak"));
            std::fs::write(&f, b"x").unwrap();
        }
        // Two extra old backups from 2024 that exceed 30 daily + 12 monthly
        std::fs::write(dir.join("orderix-backup-20240101-120000.orxbak"), b"old").unwrap();
        std::fs::write(dir.join("orderix-backup-20240201-120000.orxbak"), b"old").unwrap();

        let report = enforce_backup_retention(&dir).unwrap();
        assert_eq!(report.kept_daily, 30);
        assert_eq!(report.kept_monthly, 12);
        assert_eq!(report.deleted_count, 2);
        assert!(!dir.join("orderix-backup-20240101-120000.orxbak").exists());
        assert!(!dir.join("orderix-backup-20240201-120000.orxbak").exists());
        assert!(dir.join("orderix-backup-20261130-120000.orxbak").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_recovery_passphrase_qr_svg() {
        let svg = generate_recovery_passphrase_qr_svg("correct-horse-battery-staple").unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.contains("</svg>"));
        assert!(generate_recovery_passphrase_qr_svg("   ").is_err());
    }

    #[test]
    fn test_dropbox_backup_adapter_staged_and_restorable() {
        let dir = std::env::temp_dir().join(format!("orderix-dbx-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let src_db = dir.join("pos.db");
        let conn = Connection::open(&src_db).unwrap();
        conn.execute_batch("CREATE TABLE t (id INT); INSERT INTO t VALUES (42);")
            .unwrap();
        drop(conn);

        let adapter = DropboxBackupAdapter {
            remote_folder: "/OrderiX-POS".to_string(),
            access_token: None,
        };
        let staging = dir.join("staging");
        let receipt = adapter
            .stage_encrypted_backup(&src_db, &staging, "secret-passphrase")
            .unwrap();
        assert_eq!(receipt.provider, CloudBackupProvider::Dropbox);
        assert!(
            receipt
                .dropbox_path
                .starts_with("/OrderiX-POS/orderix-backup-")
        );
        assert!(!receipt.uploaded_remote);
        assert!(Path::new(&receipt.local_archive_path).exists());

        let manifest_path = format!("{}.manifest.json", receipt.local_archive_path);
        let restored_db = dir.join("restored.db");
        verify_and_restore_encrypted_backup(
            Path::new(&receipt.local_archive_path),
            Path::new(&manifest_path),
            "secret-passphrase",
            &restored_db,
        )
        .unwrap();
        let rconn = Connection::open(&restored_db).unwrap();
        let val: i64 = rconn
            .query_row("SELECT id FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(val, 42);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
