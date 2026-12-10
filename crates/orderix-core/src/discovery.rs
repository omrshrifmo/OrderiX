use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub instance_name: String,
    pub host: String,
    pub port: u16,
    pub addresses: Vec<String>,
    pub service_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanTlsArtifacts {
    pub ca_cert_pem: String,
    pub server_cert_pem: String,
    pub server_key_pem: String,
    pub ca_sha256: String,
    pub windows_trust_guide: String,
}

pub fn generate_or_load_lan_tls(cert_dir: &Path, lan_ips: &[IpAddr]) -> Result<LanTlsArtifacts> {
    std::fs::create_dir_all(cert_dir)?;
    let ca_cert_path = cert_dir.join("orderix-local-ca.crt");
    let srv_cert_path = cert_dir.join("orderix-lan-server.crt");
    let srv_key_path = cert_dir.join("orderix-lan-server.key");

    if ca_cert_path.exists() && srv_cert_path.exists() && srv_key_path.exists() {
        let ca_cert_pem = std::fs::read_to_string(&ca_cert_path)?;
        let server_cert_pem = std::fs::read_to_string(&srv_cert_path)?;
        let server_key_pem = std::fs::read_to_string(&srv_key_path)?;
        let ca_sha256 = hex::encode_upper(Sha256::digest(ca_cert_pem.as_bytes()));
        return Ok(LanTlsArtifacts {
            ca_cert_pem,
            server_cert_pem,
            server_key_pem,
            ca_sha256: ca_sha256.clone(),
            windows_trust_guide: build_windows_trust_guide(&ca_sha256),
        });
    }

    let mut ca_params = CertificateParams::new(vec!["OrderiX Local Root CA".to_string()])?;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "OrderiX Local Root CA");
    let ca_key = KeyPair::generate()?;
    let ca_cert = ca_params.self_signed(&ca_key)?;
    let ca_issuer = Issuer::from_params(&ca_params, &ca_key);

    let mut sans = vec![
        "localhost".to_string(),
        "orderix.local".to_string(),
        "127.0.0.1".to_string(),
    ];
    for ip in lan_ips {
        sans.push(ip.to_string());
    }
    let mut srv_params = CertificateParams::new(sans)?;
    srv_params
        .distinguished_name
        .push(DnType::CommonName, "OrderiX LAN Hub");
    let srv_key = KeyPair::generate()?;
    let srv_cert = srv_params.signed_by(&srv_key, &ca_issuer)?;

    let ca_cert_pem = ca_cert.pem();
    let server_cert_pem = srv_cert.pem();
    let server_key_pem = srv_key.serialize_pem();
    let ca_sha256 = hex::encode_upper(Sha256::digest(ca_cert_pem.as_bytes()));

    std::fs::write(&ca_cert_path, &ca_cert_pem)?;
    std::fs::write(&srv_cert_path, &server_cert_pem)?;
    std::fs::write(&srv_key_path, &server_key_pem)?;

    Ok(LanTlsArtifacts {
        ca_cert_pem,
        server_cert_pem,
        server_key_pem,
        ca_sha256: ca_sha256.clone(),
        windows_trust_guide: build_windows_trust_guide(&ca_sha256),
    })
}

fn build_windows_trust_guide(sha256_hex: &str) -> String {
    format!(
        "1. Download OrderiX Local Root CA from https://<HUB-IP>:3001/api/lan/ca.crt\n2. Verify SHA-256 fingerprint: {sha256_hex}\n3. Run as Administrator: certutil -addstore -f \"ROOT\" orderix-local-ca.crt"
    )
}

pub fn register_mdns_hub(instance_name: &str, port: u16, role: &str) -> Result<ServiceDaemon> {
    let mdns = ServiceDaemon::new()?;
    let service_type = "_orderix._tcp.local.";
    let host_name = format!("{}.local.", instance_name.replace(' ', "-").to_lowercase());
    let props = [("role", role), ("version", env!("CARGO_PKG_VERSION"))];
    let info = ServiceInfo::new(
        service_type,
        instance_name,
        &host_name,
        "",
        port,
        &props[..],
    )?
    .enable_addr_auto();
    mdns.register(info)?;
    Ok(mdns)
}

pub fn discover_mdns_services(
    service_type: &str,
    timeout: Duration,
) -> Result<Vec<DiscoveredPeer>> {
    let mdns = ServiceDaemon::new()?;
    let rx = mdns.browse(service_type)?;
    let deadline = std::time::Instant::now() + timeout;
    let mut found = Vec::new();
    while std::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(remaining.min(Duration::from_millis(150))) {
            Ok(ServiceEvent::ServiceResolved(info)) => {
                let addrs = info
                    .get_addresses()
                    .iter()
                    .map(|a| a.to_string())
                    .collect::<Vec<_>>();
                found.push(DiscoveredPeer {
                    instance_name: info.get_fullname().to_string(),
                    host: info.get_hostname().to_string(),
                    port: info.get_port(),
                    addresses: addrs,
                    service_type: service_type.to_string(),
                });
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let _ = mdns.shutdown();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_or_load_lan_tls_and_sha256_fingerprint() {
        let dir = std::env::temp_dir().join(format!("orderix-tls-{}", uuid::Uuid::new_v4()));
        let lan_ip: IpAddr = "192.168.1.50".parse().unwrap();
        let artifacts = generate_or_load_lan_tls(&dir, &[lan_ip]).unwrap();
        assert!(artifacts.ca_cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(artifacts.server_cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(artifacts.server_key_pem.contains("BEGIN PRIVATE KEY"));
        assert_eq!(artifacts.ca_sha256.len(), 64);
        assert!(artifacts.ca_sha256.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(artifacts.windows_trust_guide.contains(&artifacts.ca_sha256));

        // Reloading from disk returns the exact same CA cert and SHA-256 fingerprint
        let reloaded = generate_or_load_lan_tls(&dir, &[lan_ip]).unwrap();
        assert_eq!(reloaded.ca_sha256, artifacts.ca_sha256);
        assert_eq!(reloaded.ca_cert_pem, artifacts.ca_cert_pem);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
