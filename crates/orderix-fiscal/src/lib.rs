use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum FiscalError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error(
        "monotonic clock drift detected for {terminal_id}/{authority}: now={now_ms} < last_signed={last_signed_ms}"
    )]
    ClockDriftBlocked {
        terminal_id: String,
        authority: String,
        now_ms: i64,
        last_signed_ms: i64,
    },

    #[error("credit note 381 requires orig_doc_uuid")]
    MissingOrigDocUuid,
}

pub type FiscalResult<T> = std::result::Result<T, FiscalError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FiscalAuthority {
    EgyptEta,
    KsaZatca,
    GlobalPlugin,
}

impl FiscalAuthority {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EgyptEta => "EGYPT_ETA",
            Self::KsaZatca => "KSA_ZATCA",
            Self::GlobalPlugin => "GLOBAL_PLUGIN",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedFiscalDocument {
    pub doc_uuid: String,
    pub terminal_id: String,
    pub authority: String,
    pub doc_type: String,
    pub icv: i64,
    pub prev_hash: String,
    pub doc_hash: String,
    pub tlv_qr_b64: String,
    pub deadline_ms: i64,
}

pub trait FiscalAdapter: Send + Sync {
    fn authority(&self) -> FiscalAuthority;
    fn build_payload(&self, order_id: &str, total_minor: i64, tax_minor: i64) -> String;
}

pub struct IssueFiscalRequest<'a> {
    pub terminal_id: &'a str,
    pub authority: FiscalAuthority,
    pub doc_type: &'a str,
    pub order_id: &'a str,
    pub orig_doc_uuid: Option<&'a str>,
    pub payload_blob: &'a str,
    pub tlv_qr_b64: &'a str,
    pub now_ms: i64,
}

/// Atomically advances a terminal's monotonic fiscal chain with clock-drift protection.
pub fn issue_terminal_fiscal_document(
    conn: &Connection,
    req: &IssueFiscalRequest<'_>,
) -> FiscalResult<SignedFiscalDocument> {
    let terminal_id = req.terminal_id;
    let authority = req.authority;
    let doc_type = req.doc_type;
    let order_id = req.order_id;
    let orig_doc_uuid = req.orig_doc_uuid;
    let payload_blob = req.payload_blob;
    let tlv_qr_b64 = req.tlv_qr_b64;
    let now_ms = req.now_ms;
    if doc_type == "381_CREDIT_NOTE" && orig_doc_uuid.is_none_or(|s| s.trim().is_empty()) {
        return Err(FiscalError::MissingOrigDocUuid);
    }

    let auth_str = authority.as_str();
    let existing: Option<(i64, String, i64)> = conn
        .query_row(
            "SELECT last_icv, last_doc_hash, last_signed_ms FROM fiscal_sequences WHERE terminal_id = ?1 AND authority = ?2",
            rusqlite::params![terminal_id, auth_str],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    let (prev_icv, prev_hash, last_signed_ms) = existing.unwrap_or_else(|| {
        let genesis = hex::encode(Sha256::digest(b"ORDERIX_FISCAL_GENESIS_V6"));
        (0, genesis, 0)
    });

    if now_ms < last_signed_ms {
        return Err(FiscalError::ClockDriftBlocked {
            terminal_id: terminal_id.to_string(),
            authority: auth_str.to_string(),
            now_ms,
            last_signed_ms,
        });
    }

    let icv = prev_icv + 1;
    let doc_uuid = Uuid::new_v4().to_string();
    let doc_hash = hex::encode(Sha256::digest(
        format!("{terminal_id}|{auth_str}|{icv}|{prev_hash}|{payload_blob}").as_bytes(),
    ));
    let deadline_ms = now_ms + 24 * 60 * 60 * 1000;

    conn.execute(
        "INSERT INTO fiscal_sequences (terminal_id, authority, last_icv, last_doc_hash, last_signed_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(terminal_id, authority) DO UPDATE SET
           last_icv = excluded.last_icv,
           last_doc_hash = excluded.last_doc_hash,
           last_signed_ms = excluded.last_signed_ms",
        rusqlite::params![terminal_id, auth_str, icv, doc_hash, now_ms],
    )?;

    conn.execute(
        "INSERT INTO fiscal_documents
         (doc_uuid, terminal_id, authority, doc_type, icv, prev_hash, doc_hash, order_id, orig_doc_uuid, payload_blob, tlv_qr_b64, submit_status, deadline_ms, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'QUEUED', ?12, ?13)",
        rusqlite::params![
            doc_uuid,
            terminal_id,
            auth_str,
            doc_type,
            icv,
            prev_hash,
            doc_hash,
            order_id,
            orig_doc_uuid,
            payload_blob,
            tlv_qr_b64,
            deadline_ms,
            now_ms
        ],
    )?;

    Ok(SignedFiscalDocument {
        doc_uuid,
        terminal_id: terminal_id.to_string(),
        authority: auth_str.to_string(),
        doc_type: doc_type.to_string(),
        icv,
        prev_hash,
        doc_hash,
        tlv_qr_b64: tlv_qr_b64.to_string(),
        deadline_ms,
    })
}

/// Encodes KSA ZATCA Phase 2 TLV Base64 QR (Tags 1..5: Seller, VAT Reg, Timestamp, Total, VAT).
pub fn encode_zatca_tlv_qr_b64(
    seller_name: &str,
    vat_reg_no: &str,
    timestamp_iso: &str,
    invoice_total: &str,
    vat_total: &str,
) -> String {
    use base64::Engine as _;
    let mut tlv = Vec::new();
    for (tag, val) in [
        (1u8, seller_name),
        (2u8, vat_reg_no),
        (3u8, timestamp_iso),
        (4u8, invoice_total),
        (5u8, vat_total),
    ] {
        let bytes = val.as_bytes();
        let len = bytes.len().min(255) as u8;
        tlv.push(tag);
        tlv.push(len);
        tlv.extend_from_slice(&bytes[..len as usize]);
    }
    base64::engine::general_purpose::STANDARD.encode(&tlv)
}

/// Returns queued fiscal documents approaching or past their 24h statutory submission deadline.
pub fn list_expiring_fiscal_documents(
    conn: &Connection,
    now_ms: i64,
    warn_within_ms: i64,
) -> FiscalResult<Vec<(String, String, i64)>> {
    let cutoff = now_ms + warn_within_ms;
    let mut stmt = conn.prepare(
        "SELECT doc_uuid, authority, deadline_ms FROM fiscal_documents
         WHERE submit_status = 'QUEUED' AND deadline_ms <= ?1
         ORDER BY deadline_ms ASC",
    )?;
    let rows = stmt.query_map([cutoff], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
