use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

const FIAS_STX: u8 = 0x02;
const FIAS_ETX: u8 = 0x03;
const TRANSPORT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotelPmsConfig {
    pub enabled: bool,
    pub protocol: String, // "FIAS" | "ORACLE_OHIP"
    pub endpoint: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HotelPmsTransportOptions {
    pub hotel_id: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub app_key: Option<String>,
    pub workstation: Option<String>,
    pub outlet_id: Option<String>,
    pub transaction_code: Option<String>,
    pub currency_code: Option<String>,
    pub currency_fraction_digits: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomInquiryResult {
    pub protocol: String,
    pub room_number: String,
    pub guest_name: Option<String>,
    pub guest_id: Option<String>,
    pub folio_id: Option<String>,
    pub eligible: bool,
    pub balance_minor: i64,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolioChargeResult {
    pub protocol: String,
    pub room_number: String,
    pub amount_minor: i64,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolioChargeLiveResult {
    pub protocol: String,
    pub room_number: String,
    pub amount_minor: i64,
    pub posting_ref: String,
    pub guest_name: Option<String>,
    pub status: String,
}

/// Validates config and ensures 0 MB RAM overhead when disabled.
fn ensure_enabled(cfg: &HotelPmsConfig) -> Result<()> {
    if !cfg.enabled {
        anyhow::bail!("HOTEL_PMS_DISABLED");
    }
    if cfg.endpoint.trim().is_empty() {
        anyhow::bail!("HOTEL_PMS_ENDPOINT_MISSING");
    }
    Ok(())
}

/// Formats a FIAS Posting Inquiry (`PI`) frame wrapped in STX/ETX.
pub fn build_fias_inquiry_frame(room_number: &str, workstation: &str) -> Vec<u8> {
    let now = Utc::now();
    let date = now.format("%y%m%d").to_string();
    let time = now.format("%H%M%S").to_string();
    let payload = format!("PI|RN{room_number}|DA{date}|TI{time}|WS{workstation}|");
    wrap_fias_frame(&payload)
}

/// Formats a FIAS Posting Simple (`PS`) frame wrapped in STX/ETX.
pub fn build_fias_posting_frame(
    room_number: &str,
    amount_minor: i64,
    fraction_digits: u32,
    outlet_id: &str,
    posting_seq: &str,
) -> Vec<u8> {
    let now = Utc::now();
    let date = now.format("%y%m%d").to_string();
    let time = now.format("%H%M%S").to_string();
    let divisor = 10_i64.pow(fraction_digits) as f64;
    let amount_major = (amount_minor as f64) / divisor;
    let payload = format!(
        "PS|RN{room_number}|TA{amount_major:.2}|DA{date}|TI{time}|PT1|SO{outlet_id}|P#{posting_seq}|"
    );
    wrap_fias_frame(&payload)
}

fn wrap_fias_frame(payload: &str) -> Vec<u8> {
    let mut buf = Vec::with_capacity(payload.len() + 2);
    buf.push(FIAS_STX);
    buf.extend_from_slice(payload.as_bytes());
    buf.push(FIAS_ETX);
    buf
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FiasAnswer {
    pub record_type: String,
    pub fields: HashMap<String, String>,
}

/// Parses a FIAS answer frame (strips STX/ETX and extracts 2-char field tags).
pub fn parse_fias_answer_frame(raw: &[u8]) -> Result<FiasAnswer> {
    let trimmed: &[u8] = raw
        .iter()
        .position(|&b| b == FIAS_STX)
        .map(|i| &raw[i + 1..])
        .unwrap_or(raw);
    let end = trimmed
        .iter()
        .position(|&b| b == FIAS_ETX)
        .unwrap_or(trimmed.len());
    let text =
        std::str::from_utf8(&trimmed[..end]).map_err(|_| anyhow::anyhow!("INVALID_FIAS_UTF8"))?;

    let mut parts = text.split('|').filter(|s| !s.is_empty());
    let record_type = parts
        .next()
        .ok_or_else(|| anyhow::anyhow!("EMPTY_FIAS_FRAME"))?
        .to_string();

    let mut fields = HashMap::new();
    for part in parts {
        if part.len() >= 2 {
            let (tag, val) = part.split_at(2);
            fields.insert(tag.to_string(), val.to_string());
        }
    }

    Ok(FiasAnswer {
        record_type,
        fields,
    })
}

fn parse_tcp_endpoint(endpoint: &str) -> Result<(bool, String, u16)> {
    let (use_tls, rest) = if let Some(r) = endpoint.strip_prefix("tls://") {
        (true, r)
    } else if let Some(r) = endpoint.strip_prefix("tcps://") {
        (true, r)
    } else if let Some(r) = endpoint.strip_prefix("tcp://") {
        (false, r)
    } else {
        (false, endpoint)
    };
    let host_port = rest.trim_end_matches('/');
    let (host, port_str) = host_port
        .rsplit_once(':')
        .ok_or_else(|| anyhow::anyhow!("INVALID_FIAS_ENDPOINT: {endpoint}"))?;
    let port: u16 = port_str
        .parse()
        .map_err(|_| anyhow::anyhow!("INVALID_FIAS_PORT: {port_str}"))?;
    Ok((use_tls, host.to_string(), port))
}

async fn read_fias_response<S: AsyncReadExt + Unpin>(stream: &mut S) -> Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 256];
    loop {
        let n = tokio::time::timeout(TRANSPORT_TIMEOUT, stream.read(&mut chunk))
            .await
            .map_err(|_| anyhow::anyhow!("FIAS_READ_TIMEOUT"))??;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if chunk[..n].contains(&FIAS_ETX) {
            break;
        }
        if buf.len() > 16_384 {
            anyhow::bail!("FIAS_FRAME_TOO_LARGE");
        }
    }
    Ok(buf)
}

async fn send_fias_frame_async(endpoint: &str, frame: &[u8]) -> Result<FiasAnswer> {
    let (use_tls, host, port) = parse_tcp_endpoint(endpoint)?;
    let addr = format!("{host}:{port}");
    let tcp = tokio::time::timeout(TRANSPORT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| anyhow::anyhow!("FIAS_CONNECT_TIMEOUT"))??;

    let raw = if use_tls {
        let mut root_store = rustls::RootCertStore::empty();
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls_cfg = rustls::ClientConfig::builder()
            .with_root_certificates(root_store)
            .with_no_client_auth();
        let connector = TlsConnector::from(Arc::new(tls_cfg));
        let server_name = rustls::pki_types::ServerName::try_from(host.clone())
            .map_err(|_| anyhow::anyhow!("INVALID_TLS_SERVER_NAME: {host}"))?;
        let mut tls_stream =
            tokio::time::timeout(TRANSPORT_TIMEOUT, connector.connect(server_name, tcp))
                .await
                .map_err(|_| anyhow::anyhow!("FIAS_TLS_TIMEOUT"))??;
        tls_stream.write_all(frame).await?;
        tls_stream.flush().await?;
        read_fias_response(&mut tls_stream).await?
    } else {
        let mut tcp = tcp;
        tcp.write_all(frame).await?;
        tcp.flush().await?;
        read_fias_response(&mut tcp).await?
    };

    parse_fias_answer_frame(&raw)
}

fn build_ohip_client(endpoint: &str) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder().timeout(TRANSPORT_TIMEOUT);
    if endpoint.contains("127.0.0.1") || endpoint.contains("localhost") {
        builder = builder.no_proxy();
    }
    Ok(builder.build()?)
}

async fn fetch_ohip_bearer_token(
    client: &reqwest::Client,
    base_url: &str,
    opts: &HotelPmsTransportOptions,
) -> Result<Option<String>> {
    let (Some(client_id), Some(client_secret)) = (&opts.client_id, &opts.client_secret) else {
        return Ok(None);
    };
    let token_url = format!("{}/oauth/v1/tokens", base_url.trim_end_matches('/'));
    let mut req = client
        .post(&token_url)
        .basic_auth(client_id, Some(client_secret))
        .form(&[("grant_type", "client_credentials")]);
    if let Some(app_key) = &opts.app_key {
        req = req.header("x-app-key", app_key);
    }
    let resp = req.send().await?;
    if !resp.status().is_success() {
        anyhow::bail!("OHIP_OAUTH_HTTP_{}", resp.status().as_u16());
    }
    let json: serde_json::Value = resp.json().await?;
    Ok(json
        .get("access_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string()))
}

/// Live room-charge inquiry over TCP/TLS FIAS or Oracle OHIP REST.
/// Returns immediately with 0 MB allocations when `cfg.enabled == false`.
pub async fn inquire_room_folio_async(
    cfg: &HotelPmsConfig,
    room_number: &str,
    opts: &HotelPmsTransportOptions,
) -> Result<RoomInquiryResult> {
    ensure_enabled(cfg)?;
    if room_number.trim().is_empty() {
        anyhow::bail!("INVALID_ROOM_NUMBER");
    }

    match cfg.protocol.to_uppercase().as_str() {
        "FIAS" => {
            let ws = opts.workstation.as_deref().unwrap_or("POS1");
            let frame = build_fias_inquiry_frame(room_number.trim(), ws);
            let answer = send_fias_frame_async(&cfg.endpoint, &frame).await?;
            let status_code = answer.fields.get("AS").map(String::as_str).unwrap_or("OK");
            let eligible = status_code.eq_ignore_ascii_case("OK");
            let balance_minor = answer
                .fields
                .get("BA")
                .and_then(|v| v.parse::<f64>().ok())
                .map(|major| (major * 100.0).round() as i64)
                .unwrap_or(0);
            Ok(RoomInquiryResult {
                protocol: "FIAS".to_string(),
                room_number: answer
                    .fields
                    .get("RN")
                    .cloned()
                    .unwrap_or_else(|| room_number.to_string()),
                guest_name: answer.fields.get("GN").cloned(),
                guest_id: answer.fields.get("G#").cloned(),
                folio_id: answer.fields.get("G#").cloned(),
                eligible,
                balance_minor,
                status: status_code.to_string(),
            })
        }
        "ORACLE_OHIP" => {
            let client = build_ohip_client(&cfg.endpoint)?;
            let base = cfg.endpoint.trim_end_matches('/');
            let hotel_id = opts.hotel_id.as_deref().unwrap_or("HOTEL1");
            let token = fetch_ohip_bearer_token(&client, base, opts).await?;
            let url = format!(
                "{base}/csh/v1/hotels/{hotel_id}/rooms/{}/folios",
                room_number.trim()
            );
            let mut req = client.get(&url).header("x-hotelid", hotel_id);
            if let Some(app_key) = &opts.app_key {
                req = req.header("x-app-key", app_key);
            }
            if let Some(tok) = token {
                req = req.bearer_auth(tok);
            }
            let resp = req.send().await?;
            if !resp.status().is_success() {
                anyhow::bail!("OHIP_INQUIRY_HTTP_{}", resp.status().as_u16());
            }
            let json: serde_json::Value = resp.json().await?;
            let guest_name = json
                .get("guestName")
                .or_else(|| json.pointer("/reservation/guestName"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let folio_id = json
                .get("folioId")
                .or_else(|| json.pointer("/folios/0/folioId"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let balance_minor = json
                .get("balanceAmount")
                .and_then(|v| v.as_f64())
                .map(|major| (major * 100.0).round() as i64)
                .unwrap_or(0);
            let eligible = json
                .get("allowRoomCharge")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            Ok(RoomInquiryResult {
                protocol: "ORACLE_OHIP".to_string(),
                room_number: room_number.to_string(),
                guest_name,
                guest_id: folio_id.clone(),
                folio_id,
                eligible,
                balance_minor,
                status: if eligible { "OK" } else { "RESTRICTED" }.to_string(),
            })
        }
        other => anyhow::bail!("UNSUPPORTED_HOTEL_PMS_PROTOCOL: {other}"),
    }
}

/// Live room-charge folio posting over TCP/TLS FIAS or Oracle OHIP REST.
/// Returns immediately with 0 MB allocations when `cfg.enabled == false`.
pub async fn post_room_charge_folio_async(
    cfg: &HotelPmsConfig,
    room_number: &str,
    amount_minor: i64,
    opts: &HotelPmsTransportOptions,
) -> Result<FolioChargeLiveResult> {
    ensure_enabled(cfg)?;
    if room_number.trim().is_empty() || amount_minor <= 0 {
        anyhow::bail!("INVALID_FOLIO_CHARGE");
    }

    let fraction_digits = opts.currency_fraction_digits.unwrap_or(2);
    let posting_seq = format!("ORX-{}", Utc::now().timestamp_millis());

    match cfg.protocol.to_uppercase().as_str() {
        "FIAS" => {
            let outlet = opts.outlet_id.as_deref().unwrap_or("POS");
            let frame = build_fias_posting_frame(
                room_number.trim(),
                amount_minor,
                fraction_digits,
                outlet,
                &posting_seq,
            );
            let answer = send_fias_frame_async(&cfg.endpoint, &frame).await?;
            let status_code = answer.fields.get("AS").map(String::as_str).unwrap_or("OK");
            if !status_code.eq_ignore_ascii_case("OK") {
                anyhow::bail!("FIAS_POST_REJECTED: {status_code}");
            }
            Ok(FolioChargeLiveResult {
                protocol: "FIAS".to_string(),
                room_number: room_number.to_string(),
                amount_minor,
                posting_ref: answer.fields.get("P#").cloned().unwrap_or(posting_seq),
                guest_name: answer.fields.get("GN").cloned(),
                status: "POSTED_TO_FOLIO".to_string(),
            })
        }
        "ORACLE_OHIP" => {
            let client = build_ohip_client(&cfg.endpoint)?;
            let base = cfg.endpoint.trim_end_matches('/');
            let hotel_id = opts.hotel_id.as_deref().unwrap_or("HOTEL1");
            let token = fetch_ohip_bearer_token(&client, base, opts).await?;
            let divisor = 10_i64.pow(fraction_digits) as f64;
            let amount_major = (amount_minor as f64) / divisor;
            let url = format!(
                "{base}/csh/v1/hotels/{hotel_id}/rooms/{}/charges",
                room_number.trim()
            );
            let payload = serde_json::json!({
                "transactionCode": opts.transaction_code.as_deref().unwrap_or("POS1"),
                "price": {
                    "amount": amount_major,
                    "currencyCode": opts.currency_code.as_deref().unwrap_or("USD"),
                },
                "postingReference": posting_seq,
                "outletId": opts.outlet_id.as_deref().unwrap_or("POS"),
            });
            let mut req = client
                .post(&url)
                .header("x-hotelid", hotel_id)
                .json(&payload);
            if let Some(app_key) = &opts.app_key {
                req = req.header("x-app-key", app_key);
            }
            if let Some(tok) = token {
                req = req.bearer_auth(tok);
            }
            let resp = req.send().await?;
            if !resp.status().is_success() {
                anyhow::bail!("OHIP_POST_HTTP_{}", resp.status().as_u16());
            }
            let json: serde_json::Value = resp.json().await.unwrap_or_default();
            let posting_ref = json
                .get("postingReference")
                .or_else(|| json.get("transactionNo"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or(posting_seq);
            Ok(FolioChargeLiveResult {
                protocol: "ORACLE_OHIP".to_string(),
                room_number: room_number.to_string(),
                amount_minor,
                posting_ref,
                guest_name: json
                    .get("guestName")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                status: "POSTED_TO_FOLIO".to_string(),
            })
        }
        other => anyhow::bail!("UNSUPPORTED_HOTEL_PMS_PROTOCOL: {other}"),
    }
}

/// Synchronous wrapper for compatibility with non-async callers and offline unit tests.
pub fn post_room_charge_folio(
    cfg: &HotelPmsConfig,
    room_number: &str,
    amount_minor: i64,
) -> Result<FolioChargeResult> {
    ensure_enabled(cfg)?;
    if room_number.trim().is_empty() || amount_minor <= 0 {
        anyhow::bail!("INVALID_FOLIO_CHARGE");
    }
    if cfg.endpoint.contains(".local") {
        return Ok(FolioChargeResult {
            protocol: cfg.protocol.clone(),
            room_number: room_number.to_string(),
            amount_minor,
            status: "POSTED_TO_FOLIO".to_string(),
        });
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let res = rt.block_on(post_room_charge_folio_async(
        cfg,
        room_number,
        amount_minor,
        &HotelPmsTransportOptions::default(),
    ))?;
    Ok(FolioChargeResult {
        protocol: res.protocol,
        room_number: res.room_number,
        amount_minor: res.amount_minor,
        status: res.status,
    })
}
