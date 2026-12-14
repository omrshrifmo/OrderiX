use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
#[cfg(feature = "host")]
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub const IX_ABI_VERSION: &str = "1.0.0";

#[derive(Debug, Error)]
pub enum AbiError {
    #[error("unsupported ix_abi version {found}; expected 1.x")]
    UnsupportedAbi { found: String },

    #[error("invalid table prefix {prefix} for module {module_id}")]
    InvalidTablePrefix { module_id: String, prefix: String },

    #[error("write prefix {write_prefix} does not match module table_prefix {table_prefix}")]
    WritePrefixMismatch {
        table_prefix: String,
        write_prefix: String,
    },

    #[error("invalid ed25519 signature: {0}")]
    InvalidSignature(String),

    #[cfg(feature = "host")]
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("wasm sandbox error: {0}")]
    WasmRuntime(String),
}

pub type AbiResult<T> = std::result::Result<T, AbiError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrxModCapabilities {
    pub db_read_views: Vec<String>,
    pub db_write_prefix: String,
    pub network_outbound: bool,
    pub fs_access: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrxModManifest {
    pub schema_version: String,
    pub ix_abi: String,
    pub module_id: String,
    pub vertical: String,
    pub version: String,
    pub runtime: String,
    pub ram_ceiling_mb: u32,
    pub cpu_fuel_limit: u64,
    pub epoch_timeout_ms: u64,
    pub table_prefix: String,
    pub subscriptions: Vec<String>,
    pub capabilities: OrxModCapabilities,
    pub ed25519_signature: String,
}

impl OrxModManifest {
    /// Validates structural ABI invariants (SemVer 1.x, namespaced table prefix, capability bounds).
    pub fn validate_contract(&self) -> AbiResult<()> {
        if !self.ix_abi.starts_with("1.") {
            return Err(AbiError::UnsupportedAbi {
                found: self.ix_abi.clone(),
            });
        }
        let short_id = self
            .module_id
            .strip_prefix("orx-")
            .unwrap_or(&self.module_id);
        let expected_prefix_a = format!("mod_{}_", self.module_id.replace('-', "_"));
        let expected_prefix_b = format!("mod_{}_", short_id.replace('-', "_"));
        if self.table_prefix != expected_prefix_a && self.table_prefix != expected_prefix_b {
            return Err(AbiError::InvalidTablePrefix {
                module_id: self.module_id.clone(),
                prefix: self.table_prefix.clone(),
            });
        }
        if self.capabilities.db_write_prefix != self.table_prefix {
            return Err(AbiError::WritePrefixMismatch {
                table_prefix: self.table_prefix.clone(),
                write_prefix: self.capabilities.db_write_prefix.clone(),
            });
        }
        Ok(())
    }

    /// Computes the canonical signing string over manifest fields + wasm SHA-256 digest.
    pub fn canonical_signing_payload(&self, wasm_bytes: &[u8]) -> String {
        let wasm_sha = hex::encode(Sha256::digest(wasm_bytes));
        format!(
            "{}|{}|{}|{}|{}",
            self.ix_abi, self.module_id, self.version, self.table_prefix, wasm_sha
        )
    }

    /// Signs the manifest + wasm digest using an Ed25519 signing key.
    pub fn sign_with_key(&mut self, wasm_bytes: &[u8], signing_key: &SigningKey) -> AbiResult<()> {
        self.validate_contract()?;
        let canonical = self.canonical_signing_payload(wasm_bytes);
        let sig = signing_key.sign(canonical.as_bytes());
        self.ed25519_signature = hex::encode(sig.to_bytes());
        Ok(())
    }

    /// Verifies the Ed25519 signature over canonical manifest fields + wasm SHA-256 digest.
    pub fn verify_signature(
        &self,
        wasm_bytes: &[u8],
        verifying_key: &VerifyingKey,
    ) -> AbiResult<()> {
        self.validate_contract()?;
        let canonical = self.canonical_signing_payload(wasm_bytes);
        let sig_bytes = hex::decode(&self.ed25519_signature)
            .map_err(|e| AbiError::InvalidSignature(e.to_string()))?;
        let sig = Signature::from_slice(&sig_bytes)
            .map_err(|e| AbiError::InvalidSignature(e.to_string()))?;
        verifying_key
            .verify(canonical.as_bytes(), &sig)
            .map_err(|e| AbiError::InvalidSignature(e.to_string()))?;
        Ok(())
    }
}

#[cfg(feature = "host")]
pub fn record_module_migration(
    conn: &Connection,
    module_id: &str,
    version: i64,
    sql_bytes: &[u8],
) -> AbiResult<()> {
    let checksum = hex::encode(Sha256::digest(sql_bytes));
    let now_s = chrono::Utc::now().timestamp();
    conn.execute(
        "INSERT OR IGNORE INTO module_migrations (module_id, version, checksum_md5, applied_at)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![module_id, version, checksum, now_s],
    )?;
    Ok(())
}

/// Executes a `.wasm` / `.orxmod` plugin entrypoint inside a fuel-bounded, epoch-guarded wasmtime sandbox.
#[cfg(feature = "host")]
pub fn execute_wasm_plugin_i32(
    wasm_or_wat: &[u8],
    export_fn: &str,
    arg: i32,
    cpu_fuel_limit: u64,
    epoch_deadline: u64,
) -> AbiResult<i32> {
    let mut config = wasmtime::Config::new();
    config.consume_fuel(true);
    config.epoch_interruption(true);

    let engine =
        wasmtime::Engine::new(&config).map_err(|e| AbiError::WasmRuntime(e.to_string()))?;
    let module = wasmtime::Module::new(&engine, wasm_or_wat)
        .map_err(|e| AbiError::WasmRuntime(e.to_string()))?;

    let mut store = wasmtime::Store::new(&engine, ());
    store
        .set_fuel(cpu_fuel_limit)
        .map_err(|e| AbiError::WasmRuntime(e.to_string()))?;
    store.set_epoch_deadline(epoch_deadline);

    let instance = wasmtime::Instance::new(&mut store, &module, &[])
        .map_err(|e| AbiError::WasmRuntime(e.to_string()))?;
    let func = instance
        .get_typed_func::<i32, i32>(&mut store, export_fn)
        .map_err(|e| AbiError::WasmRuntime(e.to_string()))?;
    func.call(&mut store, arg)
        .map_err(|e| AbiError::WasmRuntime(e.to_string()))
}
