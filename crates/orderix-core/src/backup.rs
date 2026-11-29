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
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| anyhow::anyhow!("cipher init failed: {e}"))?;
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
    Ok((enc_path, manifest))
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
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| anyhow::anyhow!("cipher init failed: {e}"))?;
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
    anyhow::ensure!(integrity == "ok", "restored DB integrity check failed: {integrity}");
    Ok(actual_plain_sha)
}
