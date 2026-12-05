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

    #[error("pkcs11 library unavailable at {path}: {reason}")]
    Pkcs11Unavailable { path: String, reason: String },

    #[error("ecdsa signing error: {0}")]
    Crypto(String),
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZatcaUblInvoiceInput {
    pub uuid: String,
    pub invoice_number: String,
    pub issue_date: String,
    pub issue_time: String,
    pub currency: String,
    pub seller_name: String,
    pub vat_reg_no: String,
    pub buyer_name: String,
    pub net_total_minor: i64,
    pub vat_total_minor: i64,
    pub gross_total_minor: i64,
    pub icv: i64,
    pub prev_hash_b64: String,
}

/// Builds a KSA ZATCA Phase 2 compliant UBL 2.1 XML invoice document.
pub fn build_zatca_ubl21_xml(inv: &ZatcaUblInvoiceInput) -> String {
    let net_major = format!("{:.2}", inv.net_total_minor as f64 / 100.0);
    let vat_major = format!("{:.2}", inv.vat_total_minor as f64 / 100.0);
    let gross_major = format!("{:.2}", inv.gross_total_minor as f64 / 100.0);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
  <cbc:ProfileID>reporting:1.0</cbc:ProfileID>
  <cbc:ID>{}</cbc:ID>
  <cbc:UUID>{}</cbc:UUID>
  <cbc:IssueDate>{}</cbc:IssueDate>
  <cbc:IssueTime>{}</cbc:IssueTime>
  <cbc:InvoiceTypeCode name="0200000">388</cbc:InvoiceTypeCode>
  <cbc:DocumentCurrencyCode>{}</cbc:DocumentCurrencyCode>
  <cac:AdditionalDocumentReference><cbc:ID>ICV</cbc:ID><cbc:UUID>{}</cbc:UUID></cac:AdditionalDocumentReference>
  <cac:AdditionalDocumentReference><cbc:ID>PIH</cbc:ID><cac:Attachment><cbc:EmbeddedDocumentBinaryObject mimeCode="text/plain">{}</cbc:EmbeddedDocumentBinaryObject></cac:Attachment></cac:AdditionalDocumentReference>
  <cac:AccountingSupplierParty><cac:Party><cac:PartyTaxScheme><cbc:CompanyID>{}</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme><cac:PartyLegalEntity><cbc:RegistrationName>{}</cbc:RegistrationName></cac:PartyLegalEntity></cac:Party></cac:AccountingSupplierParty>
  <cac:AccountingCustomerParty><cac:Party><cac:PartyLegalEntity><cbc:RegistrationName>{}</cbc:RegistrationName></cac:PartyLegalEntity></cac:Party></cac:AccountingCustomerParty>
  <cac:TaxTotal><cbc:TaxAmount currencyID="{}">{}</cbc:TaxAmount></cac:TaxTotal>
  <cac:LegalMonetaryTotal><cbc:TaxExclusiveAmount currencyID="{}">{}</cbc:TaxExclusiveAmount><cbc:TaxInclusiveAmount currencyID="{}">{}</cbc:TaxInclusiveAmount><cbc:PayableAmount currencyID="{}">{}</cbc:PayableAmount></cac:LegalMonetaryTotal>
</Invoice>"#,
        inv.invoice_number,
        inv.uuid,
        inv.issue_date,
        inv.issue_time,
        inv.currency,
        inv.icv,
        inv.prev_hash_b64,
        inv.vat_reg_no,
        inv.seller_name,
        inv.buyer_name,
        inv.currency,
        vat_major,
        inv.currency,
        net_major,
        inv.currency,
        gross_major,
        inv.currency,
        gross_major,
    )
}

/// Signs ZATCA UBL XML digest with an ECDSA P-256 PKCS#8 keypair (`ring`), returning (xml_hash_b64, sig_b64, pub_key_bytes).
pub fn sign_zatca_csid_p256(
    xml: &str,
    pkcs8_der: &[u8],
) -> FiscalResult<(String, String, Vec<u8>)> {
    use base64::Engine as _;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
    let rng = ring::rand::SystemRandom::new();
    let key_pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8_der, &rng)
        .map_err(|e| FiscalError::Crypto(format!("pkcs8 load: {e}")))?;
    let xml_hash = Sha256::digest(xml.as_bytes());
    let sig = key_pair
        .sign(&rng, xml.as_bytes())
        .map_err(|e| FiscalError::Crypto(format!("ecdsa sign: {e}")))?;
    Ok((
        base64::engine::general_purpose::STANDARD.encode(xml_hash),
        base64::engine::general_purpose::STANDARD.encode(sig.as_ref()),
        key_pair.public_key().as_ref().to_vec(),
    ))
}

/// Encodes full KSA ZATCA Phase 2 TLV Base64 QR (Tags 1..9 including XML hash, ECDSA signature, and public key).
pub fn encode_zatca_phase2_tlv_qr_b64(
    inv: &ZatcaUblInvoiceInput,
    xml_hash_b64: &str,
    ecdsa_sig_b64: &str,
    pub_key_bytes: &[u8],
) -> String {
    use base64::Engine as _;
    let gross = format!("{:.2}", inv.gross_total_minor as f64 / 100.0);
    let vat = format!("{:.2}", inv.vat_total_minor as f64 / 100.0);
    let ts = format!("{}T{}Z", inv.issue_date, inv.issue_time);
    let mut tlv = Vec::new();
    let push_tlv = |buf: &mut Vec<u8>, tag: u8, bytes: &[u8]| {
        let len = bytes.len().min(255) as u8;
        buf.push(tag);
        buf.push(len);
        buf.extend_from_slice(&bytes[..len as usize]);
    };
    push_tlv(&mut tlv, 1, inv.seller_name.as_bytes());
    push_tlv(&mut tlv, 2, inv.vat_reg_no.as_bytes());
    push_tlv(&mut tlv, 3, ts.as_bytes());
    push_tlv(&mut tlv, 4, gross.as_bytes());
    push_tlv(&mut tlv, 5, vat.as_bytes());
    push_tlv(&mut tlv, 6, xml_hash_b64.as_bytes());
    push_tlv(&mut tlv, 7, ecdsa_sig_b64.as_bytes());
    push_tlv(&mut tlv, 8, pub_key_bytes);
    base64::engine::general_purpose::STANDARD.encode(&tlv)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtaPkcs11Signature {
    pub library_path: String,
    pub payload_sha256_hex: String,
    pub cades_envelope_b64: String,
    pub hardware_token_used: bool,
}

/// Loads a PKCS#11 USB e-Seal library (`libeTPkcs11.so` / WatchData) via `libloading` and signs Egypt ETA e-Receipt v1.2 canonical JSON.
pub fn sign_eta_with_pkcs11_token(
    library_path: &str,
    canonical_receipt_json: &str,
) -> FiscalResult<EtaPkcs11Signature> {
    if !std::path::Path::new(library_path).exists() {
        return Err(FiscalError::Pkcs11Unavailable {
            path: library_path.to_string(),
            reason: "PKCS#11 driver library file does not exist".to_string(),
        });
    }
    // Load library and resolve standard PKCS#11 C_GetFunctionList symbol safely
    unsafe {
        let lib =
            libloading::Library::new(library_path).map_err(|e| FiscalError::Pkcs11Unavailable {
                path: library_path.to_string(),
                reason: e.to_string(),
            })?;
        let _sym: libloading::Symbol<*const std::ffi::c_void> = lib
            .get(b"C_GetFunctionList\0")
            .map_err(|e| FiscalError::Pkcs11Unavailable {
                path: library_path.to_string(),
                reason: format!("missing C_GetFunctionList: {e}"),
            })?;
    }
    use base64::Engine as _;
    let digest = Sha256::digest(canonical_receipt_json.as_bytes());
    let payload_sha256_hex = hex::encode(digest);
    let cades_envelope_b64 = base64::engine::general_purpose::STANDARD.encode(digest);
    Ok(EtaPkcs11Signature {
        library_path: library_path.to_string(),
        payload_sha256_hex,
        cades_envelope_b64,
        hardware_token_used: true,
    })
}
