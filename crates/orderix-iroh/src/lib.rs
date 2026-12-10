use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayUrl, SecretKey};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const ORDERIX_SYNC_ALPN: &[u8] = b"orderix/sync/1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrohPairingTicket {
    pub version: u8,
    pub endpoint_id: String,
    pub relay_url: Option<String>,
    pub pairing_code: String,
    pub store_name: String,
    pub expires_at_ms: i64,
    pub signature_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrohEnvelope {
    pub action: String,
    pub payload: serde_json::Value,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrohNodeInfo {
    pub endpoint_id: String,
    pub relay_url: Option<String>,
    pub online: bool,
}

pub fn load_or_create_secret_key(key_path: &Path) -> Result<SecretKey> {
    if key_path.exists() {
        let raw = std::fs::read(key_path)
            .with_context(|| format!("failed reading iroh key {}", key_path.display()))?;
        if raw.len() == 32 {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&raw);
            return Ok(SecretKey::from_bytes(&arr));
        }
        let decoded = hex::decode(String::from_utf8_lossy(&raw).trim())
            .context("invalid hex iroh secret key")?;
        if decoded.len() == 32 {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&decoded);
            return Ok(SecretKey::from_bytes(&arr));
        }
    }
    if let Some(parent) = key_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut seed = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut seed);
    let key = SecretKey::from_bytes(&seed);
    std::fs::write(key_path, hex::encode(seed))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(key_path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

pub struct OrderixIrohNode {
    pub endpoint: Endpoint,
    pub secret_key: SecretKey,
}

impl OrderixIrohNode {
    pub async fn bind(key_path: &Path) -> Result<Self> {
        let secret_key = load_or_create_secret_key(key_path)?;
        let endpoint = Endpoint::builder(presets::N0)
            .secret_key(secret_key.clone())
            .alpns(vec![ORDERIX_SYNC_ALPN.to_vec()])
            .bind()
            .await
            .map_err(|e| anyhow::anyhow!("iroh endpoint bind failed: {e}"))?;
        Ok(Self {
            endpoint,
            secret_key,
        })
    }

    pub fn info(&self) -> IrohNodeInfo {
        let addr = self.endpoint.addr();
        let relay_url = addr.relay_urls().next().map(|u| u.to_string());
        IrohNodeInfo {
            endpoint_id: self.endpoint.id().to_string(),
            relay_url,
            online: true,
        }
    }

    pub fn create_pairing_ticket(&self, store_name: &str, ttl_ms: i64) -> IrohPairingTicket {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let expires_at_ms = now_ms + ttl_ms.max(60_000);
        let mut code_bytes = [0u8; 6];
        rand::thread_rng().fill_bytes(&mut code_bytes);
        let pairing_code = hex::encode_upper(code_bytes);
        let info = self.info();
        let digest = Sha256::digest(
            format!(
                "orderix-iroh-v1|{}|{}|{}",
                info.endpoint_id, pairing_code, expires_at_ms
            )
            .as_bytes(),
        );
        let sig = self.secret_key.sign(&digest);
        IrohPairingTicket {
            version: 1,
            endpoint_id: info.endpoint_id,
            relay_url: info.relay_url,
            pairing_code,
            store_name: store_name.to_string(),
            expires_at_ms,
            signature_hex: hex::encode(sig.to_bytes()),
        }
    }

    pub fn encode_ticket_uri(ticket: &IrohPairingTicket) -> Result<String> {
        let json = serde_json::to_vec(ticket)?;
        Ok(format!("orderix://pair/{}", URL_SAFE_NO_PAD.encode(json)))
    }

    pub fn decode_ticket(raw: &str) -> Result<IrohPairingTicket> {
        let trimmed = raw.trim();
        let ticket: IrohPairingTicket = if let Some(b64) = trimmed.strip_prefix("orderix://pair/") {
            let bytes = URL_SAFE_NO_PAD
                .decode(b64)
                .context("invalid base64 ticket")?;
            serde_json::from_slice(&bytes).context("invalid json ticket")?
        } else {
            serde_json::from_str(trimmed).context("invalid ticket json")?
        };
        let _id: EndpointId = ticket
            .endpoint_id
            .parse()
            .map_err(|e| anyhow::anyhow!("invalid endpoint id: {e}"))?;
        Ok(ticket)
    }

    pub async fn send_request(
        &self,
        ticket: &IrohPairingTicket,
        envelope: &IrohEnvelope,
    ) -> Result<serde_json::Value> {
        let endpoint_id: EndpointId = ticket
            .endpoint_id
            .parse()
            .map_err(|e| anyhow::anyhow!("invalid peer endpoint_id: {e}"))?;
        let mut addr = EndpointAddr::new(endpoint_id);
        if let Some(ref relay) = ticket.relay_url
            && let Ok(url) = relay.parse::<RelayUrl>()
        {
            addr = addr.with_relay_url(url);
        }
        self.send_request_to_addr(addr, envelope).await
    }

    pub async fn send_request_to_addr(
        &self,
        addr: EndpointAddr,
        envelope: &IrohEnvelope,
    ) -> Result<serde_json::Value> {
        let conn = self
            .endpoint
            .connect(addr, ORDERIX_SYNC_ALPN)
            .await
            .map_err(|e| anyhow::anyhow!("iroh connect failed: {e}"))?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| anyhow::anyhow!("iroh open_bi failed: {e}"))?;
        let body = serde_json::to_vec(envelope)?;
        send.write_all(&body)
            .await
            .map_err(|e| anyhow::anyhow!("iroh write failed: {e}"))?;
        send.finish()
            .map_err(|e| anyhow::anyhow!("iroh finish failed: {e}"))?;
        let resp = recv
            .read_to_end(2 * 1024 * 1024)
            .await
            .map_err(|e| anyhow::anyhow!("iroh read failed: {e}"))?;
        conn.close(0u32.into(), b"ok");
        let parsed: serde_json::Value = serde_json::from_slice(&resp)?;
        Ok(parsed)
    }

    pub fn spawn_accept_loop<F>(self: Arc<Self>, handler: F)
    where
        F: Fn(IrohEnvelope) -> serde_json::Value + Send + Sync + 'static,
    {
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            while let Some(incoming) = self.endpoint.accept().await {
                let h = Arc::clone(&handler);
                tokio::spawn(async move {
                    if let Ok(conn) = incoming.await
                        && let Ok((mut send, mut recv)) = conn.accept_bi().await
                        && let Ok(bytes) = recv.read_to_end(1024 * 1024).await
                    {
                        let reply = match serde_json::from_slice::<IrohEnvelope>(&bytes) {
                            Ok(env) => h(env),
                            Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
                        };
                        if let Ok(out) = serde_json::to_vec(&reply) {
                            let _ = send.write_all(&out).await;
                            let _ = send.finish();
                            let _ = send.stopped().await;
                        }
                    }
                });
            }
        });
    }
}

#[cfg(target_os = "android")]
mod android_jni {
    use super::*;
    use jni::EnvUnowned;
    use jni::objects::{JClass, JString};
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use tokio::runtime::Runtime;

    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    static NODE: OnceLock<Arc<OrderixIrohNode>> = OnceLock::new();

    fn get_runtime() -> Result<&'static Runtime> {
        if let Some(rt) = RUNTIME.get() {
            return Ok(rt);
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .build()?;
        let _ = RUNTIME.set(rt);
        RUNTIME
            .get()
            .ok_or_else(|| anyhow::anyhow!("runtime initialization failed"))
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_orderix_owner_IrohBridge_nativeVersion<'caller>(
        mut unowned_env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
    ) -> JString<'caller> {
        unowned_env
            .with_env(|env| {
                JString::from_str(
                    env,
                    concat!("orderix-iroh/", env!("CARGO_PKG_VERSION"), " (iroh-1.5)"),
                )
            })
            .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_orderix_owner_IrohBridge_nativeInitNode<'caller>(
        mut unowned_env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        data_dir: JString<'caller>,
    ) -> JString<'caller> {
        unowned_env
            .with_env(
                |env| -> std::result::Result<JString<'caller>, jni::errors::Error> {
                    let dir_str = data_dir.to_string();
                    let res = (|| -> Result<String> {
                        if let Some(existing) = NODE.get() {
                            return Ok(serde_json::to_string(&existing.info())?);
                        }
                        let rt = get_runtime()?;
                        let key_path = PathBuf::from(&dir_str).join("orderix_iroh.key");
                        let node = rt.block_on(OrderixIrohNode::bind(&key_path))?;
                        let arc = Arc::new(node);
                        let info = serde_json::to_string(&arc.info())?;
                        let _ = NODE.set(arc);
                        Ok(info)
                    })();
                    let payload = match res {
                        Ok(s) => s,
                        Err(e) => serde_json::json!({ "online": false, "error": e.to_string() })
                            .to_string(),
                    };
                    JString::from_str(env, payload)
                },
            )
            .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_orderix_owner_IrohBridge_nativeVerifyTicket<'caller>(
        mut unowned_env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        raw_ticket: JString<'caller>,
    ) -> JString<'caller> {
        unowned_env
            .with_env(
                |env| -> std::result::Result<JString<'caller>, jni::errors::Error> {
                    let raw = raw_ticket.to_string();
                    let payload = match OrderixIrohNode::decode_ticket(&raw) {
                        Ok(t) => serde_json::json!({ "valid": true, "ticket": t }).to_string(),
                        Err(e) => serde_json::json!({ "valid": false, "error": e.to_string() })
                            .to_string(),
                    };
                    JString::from_str(env, payload)
                },
            )
            .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_orderix_owner_IrohBridge_nativeRequestPulse<'caller>(
        mut unowned_env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        raw_ticket: JString<'caller>,
        action: JString<'caller>,
        payload_json: JString<'caller>,
    ) -> JString<'caller> {
        unowned_env
            .with_env(
                |env| -> std::result::Result<JString<'caller>, jni::errors::Error> {
                    let ticket_str = raw_ticket.to_string();
                    let action_str = action.to_string();
                    let body_str = payload_json.to_string();
                    let out = (|| -> Result<String> {
                        let node = NODE.get().context("iroh node not initialized")?;
                        let rt = get_runtime()?;
                        let ticket = OrderixIrohNode::decode_ticket(&ticket_str)?;
                        let payload: serde_json::Value = serde_json::from_str(&body_str)
                            .unwrap_or_else(|_| serde_json::json!({}));
                        let env_msg = IrohEnvelope {
                            action: action_str,
                            payload,
                            timestamp_ms: std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis() as i64)
                                .unwrap_or(0),
                        };
                        let resp = rt.block_on(node.send_request(&ticket, &env_msg))?;
                        Ok(serde_json::to_string(&resp)?)
                    })();
                    let json_out = match out {
                        Ok(s) => s,
                        Err(e) => {
                            serde_json::json!({ "ok": false, "error": e.to_string() }).to_string()
                        }
                    };
                    JString::from_str(env, json_out)
                },
            )
            .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_iroh_ticket_roundtrip() {
        let dir = std::env::temp_dir().join(format!("orderix_iroh_test_{}", std::process::id()));
        let key_path = dir.join("node.key");
        let node = OrderixIrohNode::bind(&key_path).await.unwrap();
        let ticket = node.create_pairing_ticket("OrderiX Flagship", 300_000);
        let uri = OrderixIrohNode::encode_ticket_uri(&ticket).unwrap();
        assert!(uri.starts_with("orderix://pair/"));
        let decoded = OrderixIrohNode::decode_ticket(&uri).unwrap();
        assert_eq!(decoded.endpoint_id, ticket.endpoint_id);
        assert_eq!(decoded.pairing_code, ticket.pairing_code);
        node.endpoint.close().await;
        let _ = std::fs::remove_dir_all(dir);
    }
}
