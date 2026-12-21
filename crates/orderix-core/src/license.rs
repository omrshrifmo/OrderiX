use anyhow::{Context, Result};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::pkcs8::DecodePublicKey;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// All 8 legacy FloCafe2 tier Ed25519 public keys (treated as 100% unlocked for v5.0.0 on Day 1)
const LEGACY_TIER_KEYS: &[(&str, &str)] = &[
    (
        "forever",
        "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAJG5xdVej+EFUgi6BTgS9wBjkLE9IIbAxhakFrhVj3yk=\n-----END PUBLIC KEY-----",
    ),
    (
        "24h",
        "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAW0WfCrXteoWZSgW4ie6oSTYGnbYfH1mNmnXPvk29M2Y=\n-----END PUBLIC KEY-----",
    ),
    (
        "3d",
        "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEA1MwKQCo53ZUKuBArvbdUkekiMnWt1UTxI/2vP0eTaCo=\n-----END PUBLIC KEY-----",
    ),
    (
        "1w",
        "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAZtS9oWi/Qv+OxB4vb777Y7z0ZpNA6+wPqXUg2PnWfwM=\n-----END PUBLIC KEY-----",
    ),
    (
        "1m",
        "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAlf/uWm9TT43VOm43UR/5YJUPYrtP9S5PFTLQofy3t8w=\n-----END PUBLIC KEY-----",
    ),
    (
        "3m",
        "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEA9ZDQLzSWgzh2akv47gojbmr2JFf7mWTTo6zFX20LGs4=\n-----END PUBLIC KEY-----",
    ),
    (
        "6m",
        "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEARd8Y6rKg0hTFPLoud8gYXZxPFk2OppGhVHgp4UeR90U=\n-----END PUBLIC KEY-----",
    ),
    (
        "1y",
        "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEArpQEl5py3tYgtxbOLvm6g8jfW1OpAW0SSq8Blugutgc=\n-----END PUBLIC KEY-----",
    ),
];

/// OrderiX v5.0.0 Ed25519 SPKI Public Key (pair generated offline in owner-system/)
pub const ORDERIX_DEFAULT_PUBLIC_KEY_PEM: &str = "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAhcMctamk5b5QuwYlov5bvbbls0vTdyBsUBWM87VcF8w=\n-----END PUBLIC KEY-----";

pub const ALL_V5_FEATURES: &[&str] = &[
    "pos",
    "kds",
    "floorplan",
    "bom",
    "erp",
    "safe_vault",
    "anti_theft",
    "loyalty",
    "local_order_hub",
    "core_admin",
    "warm_standby",
    "iroh_sync",
    "haccp",
    "eta_ereceipt",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareLicenseStatus {
    pub valid: bool,
    pub key_format: String,
    pub edition: String,
    pub tier: Option<String>,
    pub features: Vec<String>,
    pub hwid: String,
    pub registered_hwid: Option<String>,
    pub activated_at: Option<i64>,
    pub expires_at: Option<i64>,
    pub remaining_ms: Option<i64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LicenseFileEnvelope {
    pub format: Option<String>,
    pub tier: String,
    pub edition: Option<String>,
    pub features: Option<Vec<String>>,
    pub hwid: Option<String>,
    pub payload: String,
    pub signature: String,
}

fn read_platform_machine_id() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        if let Ok(out) = std::process::Command::new("reg")
            .args([
                "query",
                r"HKLM\SOFTWARE\Microsoft\Cryptography",
                "/v",
                "MachineGuid",
            ])
            .output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if let Some(idx) = line.find("MachineGuid") {
                    let rest = &line[idx + "MachineGuid".len()..];
                    if let Some(val) = rest.split_whitespace().last()
                        && !val.is_empty()
                    {
                        return Some(val.to_string());
                    }
                }
            }
        }
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = std::process::Command::new("ioreg")
            .args(["-rd1", "-c", "IOPlatformExpertDevice"])
            .output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if line.contains("IOPlatformUUID")
                    && let Some(val) = line.split('"').nth(3)
                    && !val.is_empty()
                {
                    return Some(val.to_string());
                }
            }
        }
        return None;
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::fs::read_to_string("/etc/machine-id")
            .or_else(|_| std::fs::read_to_string("/var/lib/dbus/machine-id"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

pub fn get_hardware_fingerprint() -> String {
    #[cfg(test)]
    if let Some(mock) = TEST_MOCK_HWID.with(|m| m.borrow().clone()) {
        return mock;
    }

    let hostname = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "orderix-pos".to_string());
    let machine_id = read_platform_machine_id().unwrap_or_else(|| hostname.clone());
    let digest = Sha256::digest(
        format!("orderix-hwid-v1|{}|{}", hostname.trim(), machine_id.trim()).as_bytes(),
    );
    hex::encode(&digest[..16])
}

#[cfg(test)]
thread_local! {
    static TEST_MOCK_HWID: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn set_test_mock_hwid(hwid: Option<String>) {
    TEST_MOCK_HWID.with(|m| *m.borrow_mut() = hwid);
}

fn verify_ed25519_with_pem(pem: &str, message: &[u8], sig_str: &str) -> bool {
    let Ok(vk) = VerifyingKey::from_public_key_pem(pem) else {
        return false;
    };
    let trimmed = sig_str.trim();
    let sig_bytes = if trimmed.len() == 128 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        let Ok(b) = hex::decode(trimmed) else {
            return false;
        };
        b
    } else if let Ok(b) = STANDARD.decode(trimmed)
        && b.len() == 64
    {
        b
    } else if let Ok(b) = hex::decode(trimmed)
        && b.len() == 64
    {
        b
    } else {
        return false;
    };
    let Ok(sig) = Signature::from_slice(&sig_bytes) else {
        return false;
    };
    vk.verify(message, &sig).is_ok()
}

pub fn verify_dual_license_signature(
    tier: &str,
    payload: &str,
    signature: &str,
    custom_orderix_pubkey_pem: Option<&str>,
) -> Option<&'static str> {
    // 1. Check OrderiX v5 keypair first (standard/pro/enterprise)
    let orx_pem = custom_orderix_pubkey_pem.unwrap_or(ORDERIX_DEFAULT_PUBLIC_KEY_PEM);
    if verify_ed25519_with_pem(orx_pem, payload.as_bytes(), signature) {
        return Some("orderix_v5");
    }

    // 2. Check legacy FloCafe2 Ed25519 tier public keys (100% unlocked for v5.0.0)
    for &(t, pem) in LEGACY_TIER_KEYS {
        if t == tier && verify_ed25519_with_pem(pem, payload.as_bytes(), signature) {
            return Some("legacy_flolic");
        }
    }
    None
}

pub fn activate_license_record(
    conn: &mut Connection,
    env: &LicenseFileEnvelope,
    custom_orderix_pubkey_pem: Option<&str>,
) -> Result<HardwareLicenseStatus> {
    let fmt = verify_dual_license_signature(
        &env.tier,
        &env.payload,
        &env.signature,
        custom_orderix_pubkey_pem,
    )
    .context("invalid Ed25519 license signature")?;

    let hwid = get_hardware_fingerprint();
    // A key signed for another machine must never be stored as this machine's
    // activation; HWID binding is enforced here and in verify_stored_license.
    if let Some(env_hwid) = env.hwid.as_deref()
        && !env_hwid.is_empty()
        && env_hwid != hwid
    {
        anyhow::bail!("hardware_mismatch: key is bound to a different machine");
    }
    let payload_val: serde_json::Value =
        serde_json::from_str(&env.payload).unwrap_or_else(|_| serde_json::json!({}));
    let now_ms = chrono::Utc::now().timestamp_millis();
    let expires_at = payload_val
        .get("expires_at")
        .and_then(|v| v.as_i64())
        .or_else(|| tier_duration_ms(&env.tier).map(|d| now_ms + d));

    let edition = if fmt == "legacy_flolic" {
        "enterprise".to_string()
    } else {
        env.edition
            .clone()
            .or_else(|| {
                payload_val
                    .get("edition")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "pro".to_string())
    };

    let features: Vec<String> = if fmt == "legacy_flolic" {
        ALL_V5_FEATURES.iter().map(|s| (*s).to_string()).collect()
    } else {
        env.features.clone().unwrap_or_else(|| {
            payload_val
                .get("features")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_else(|| ALL_V5_FEATURES.iter().map(|s| (*s).to_string()).collect())
        })
    };

    let policy_json = serde_json::json!({
        "format": fmt,
        "edition": edition,
        "features": features,
    })
    .to_string();

    conn.execute(
        "INSERT INTO _flo_hardware_license
            (id, payload, signature, tier, hwid, activated_at, expires_at, max_seen_timestamp, auto_renew_policy, updated_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, datetime('now'))
         ON CONFLICT(id) DO UPDATE SET
            payload=excluded.payload,
            signature=excluded.signature,
            tier=excluded.tier,
            hwid=excluded.hwid,
            activated_at=excluded.activated_at,
            expires_at=excluded.expires_at,
            max_seen_timestamp=excluded.max_seen_timestamp,
            auto_renew_policy=excluded.auto_renew_policy,
            updated_at=datetime('now')",
        rusqlite::params![
            env.payload,
            env.signature,
            env.tier,
            env.hwid.clone().unwrap_or_else(|| hwid.clone()),
            now_ms,
            expires_at,
            now_ms,
            policy_json,
        ],
    )?;

    verify_stored_license(conn, custom_orderix_pubkey_pem)
}

pub fn verify_stored_license(
    conn: &Connection,
    custom_orderix_pubkey_pem: Option<&str>,
) -> Result<HardwareLicenseStatus> {
    let hwid = get_hardware_fingerprint();
    let row = conn
        .query_row(
            "SELECT payload, signature, tier, hwid, activated_at, expires_at, max_seen_timestamp, auto_renew_policy
             FROM _flo_hardware_license WHERE id = 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            },
        )
        .optional()?;

    let Some((payload, signature, tier, reg_hwid, activated_at, expires_at, max_seen, policy_raw)) =
        row
    else {
        return Ok(HardwareLicenseStatus {
            valid: false,
            key_format: "none".to_string(),
            edition: "unlicensed".to_string(),
            tier: None,
            features: Vec::new(),
            hwid,
            registered_hwid: None,
            activated_at: None,
            expires_at: None,
            remaining_ms: None,
            reason: Some("not_activated".to_string()),
        });
    };

    let Some(fmt) =
        verify_dual_license_signature(&tier, &payload, &signature, custom_orderix_pubkey_pem)
    else {
        return Ok(HardwareLicenseStatus {
            valid: false,
            key_format: "invalid".to_string(),
            edition: "unlicensed".to_string(),
            tier: Some(tier),
            features: Vec::new(),
            hwid,
            registered_hwid: Some(reg_hwid),
            activated_at: Some(activated_at),
            expires_at,
            remaining_ms: None,
            reason: Some("invalid_signature".to_string()),
        });
    };

    let now_ms = chrono::Utc::now().timestamp_millis();
    if now_ms + 300_000 < max_seen {
        return Ok(HardwareLicenseStatus {
            valid: false,
            key_format: fmt.to_string(),
            edition: "locked".to_string(),
            tier: Some(tier),
            features: Vec::new(),
            hwid,
            registered_hwid: Some(reg_hwid),
            activated_at: Some(activated_at),
            expires_at,
            remaining_ms: Some(0),
            reason: Some("clock_tamper_detected".to_string()),
        });
    }

    let remaining_ms = expires_at.map(|exp| exp - now_ms);
    if let Some(rem) = remaining_ms
        && rem <= 0
    {
        return Ok(HardwareLicenseStatus {
            valid: false,
            key_format: fmt.to_string(),
            edition: "expired".to_string(),
            tier: Some(tier),
            features: Vec::new(),
            hwid,
            registered_hwid: Some(reg_hwid),
            activated_at: Some(activated_at),
            expires_at,
            remaining_ms: Some(0),
            reason: Some("license_expired".to_string()),
        });
    }

    if reg_hwid != hwid {
        return Ok(HardwareLicenseStatus {
            valid: false,
            key_format: fmt.to_string(),
            edition: "locked".to_string(),
            tier: Some(tier),
            features: Vec::new(),
            hwid,
            registered_hwid: Some(reg_hwid),
            activated_at: Some(activated_at),
            expires_at,
            remaining_ms,
            reason: Some("hardware_mismatch".to_string()),
        });
    }

    let policy: serde_json::Value = policy_raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_else(|| serde_json::json!({}));

    let edition = if fmt == "legacy_flolic" {
        "enterprise".to_string()
    } else {
        policy
            .get("edition")
            .and_then(|v| v.as_str())
            .unwrap_or("pro")
            .to_string()
    };

    let features: Vec<String> = if fmt == "legacy_flolic" {
        ALL_V5_FEATURES.iter().map(|s| (*s).to_string()).collect()
    } else {
        policy
            .get("features")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_else(|| ALL_V5_FEATURES.iter().map(|s| (*s).to_string()).collect())
    };

    Ok(HardwareLicenseStatus {
        valid: true,
        key_format: fmt.to_string(),
        edition,
        tier: Some(tier),
        features,
        hwid,
        registered_hwid: Some(reg_hwid),
        activated_at: Some(activated_at),
        expires_at,
        remaining_ms,
        reason: None,
    })
}

fn tier_duration_ms(tier: &str) -> Option<i64> {
    match tier {
        "forever" => None,
        "24h" => Some(86_400_000),
        "3d" => Some(259_200_000),
        "1w" => Some(604_800_000),
        "1m" => Some(2_592_000_000),
        "3m" => Some(7_776_000_000),
        "6m" => Some(15_552_000_000),
        "1y" => Some(31_536_000_000),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrxLicV6Payload {
    pub schema_version: String,
    pub hwid: String,
    pub edition: String,
    pub verticals: Vec<String>,
    pub modules: Vec<String>,
    pub max_branches: u32,
    pub max_terminals: u32,
    pub expires_at_ms: Option<i64>,
    pub offline_grace_days: u32,
    pub issued_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedOrxLicV6 {
    pub payload: OrxLicV6Payload,
    pub ed25519_sig_b64: String,
}

pub fn sign_orxlic_v6(
    payload: &OrxLicV6Payload,
    signing_key: &ed25519_dalek::SigningKey,
) -> Result<String> {
    use ed25519_dalek::Signer as _;
    let canonical = serde_json::to_vec(payload)?;
    let sig = signing_key.sign(&canonical);
    let doc = SignedOrxLicV6 {
        payload: payload.clone(),
        ed25519_sig_b64: STANDARD.encode(sig.to_bytes()),
    };
    Ok(format!(
        "ORXLIC6:{}",
        STANDARD.encode(serde_json::to_vec(&doc)?)
    ))
}

pub fn verify_orxlic_v6(
    token: &str,
    expected_hwid: &str,
    verifying_key: &VerifyingKey,
    now_ms: i64,
) -> Result<OrxLicV6Payload> {
    let encoded = token
        .trim()
        .strip_prefix("ORXLIC6:")
        .context("missing ORXLIC6: prefix")?;
    let raw = STANDARD.decode(encoded)?;
    let doc: SignedOrxLicV6 = serde_json::from_slice(&raw)?;
    anyhow::ensure!(
        doc.payload.schema_version == "6.0.0",
        "invalid license schema_version"
    );
    anyhow::ensure!(
        doc.payload.hwid == "*" || doc.payload.hwid == expected_hwid,
        "hwid mismatch"
    );
    if let Some(exp) = doc.payload.expires_at_ms {
        anyhow::ensure!(now_ms <= exp, "orxlic v6 expired");
    }
    let canonical = serde_json::to_vec(&doc.payload)?;
    let sig_bytes = STANDARD.decode(&doc.ed25519_sig_b64)?;
    let sig =
        Signature::from_slice(&sig_bytes).map_err(|e| anyhow::anyhow!("bad signature: {e}"))?;
    verifying_key
        .verify(&canonical, &sig)
        .map_err(|e| anyhow::anyhow!("signature verification failed: {e}"))?;
    Ok(doc.payload)
}
