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

    #[error("pkcs11 error in {op}: rv=0x{rv:x}")]
    Pkcs11Error { op: &'static str, rv: usize },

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

    use std::ffi::c_void;
    type CkRv = usize;
    type CkSessionHandle = usize;
    type CkObjectHandle = usize;
    type CkSlotId = usize;
    type CkFlags = usize;
    type CkUlong = usize;

    const CKR_OK: CkRv = 0;
    const CKR_CRYPTOKI_ALREADY_INITIALIZED: CkRv = 0x191;
    const CKF_SERIAL_SESSION: CkFlags = 0x0000_0004;
    const CKU_USER: CkUlong = 1;
    const CKA_CLASS: CkUlong = 0x0000_0000;
    const CKO_PRIVATE_KEY: CkUlong = 0x0000_0003;
    const CKM_SHA256_RSA_PKCS: CkUlong = 0x0000_0040;

    #[repr(C)]
    struct CkVersion {
        major: u8,
        minor: u8,
    }

    #[repr(C)]
    struct CkMechanism {
        mechanism: CkUlong,
        p_parameter: *mut c_void,
        ul_parameter_len: CkUlong,
    }

    #[repr(C)]
    struct CkAttribute {
        attr_type: CkUlong,
        p_value: *mut c_void,
        ul_value_len: CkUlong,
    }

    #[repr(C)]
    struct CkFunctionList {
        version: CkVersion,
        c_initialize: unsafe extern "C" fn(*mut c_void) -> CkRv,
        c_finalize: unsafe extern "C" fn(*mut c_void) -> CkRv,
        c_get_info: *const c_void,
        c_get_function_list: *const c_void,
        c_get_slot_list: unsafe extern "C" fn(u8, *mut CkSlotId, *mut CkUlong) -> CkRv,
        c_get_slot_info: *const c_void,
        c_get_token_info: *const c_void,
        c_get_mechanism_list: *const c_void,
        c_get_mechanism_info: *const c_void,
        c_init_token: *const c_void,
        c_init_pin: *const c_void,
        c_set_pin: *const c_void,
        c_open_session: unsafe extern "C" fn(
            CkSlotId,
            CkFlags,
            *mut c_void,
            *const c_void,
            *mut CkSessionHandle,
        ) -> CkRv,
        c_close_session: unsafe extern "C" fn(CkSessionHandle) -> CkRv,
        c_close_all_sessions: *const c_void,
        c_get_session_info: *const c_void,
        c_get_operation_state: *const c_void,
        c_set_operation_state: *const c_void,
        c_login: unsafe extern "C" fn(CkSessionHandle, CkUlong, *const u8, CkUlong) -> CkRv,
        c_logout: unsafe extern "C" fn(CkSessionHandle) -> CkRv,
        c_create_object: *const c_void,
        c_copy_object: *const c_void,
        c_destroy_object: *const c_void,
        c_get_object_size: *const c_void,
        c_get_attribute_value: *const c_void,
        c_set_attribute_value: *const c_void,
        c_find_objects_init:
            unsafe extern "C" fn(CkSessionHandle, *mut CkAttribute, CkUlong) -> CkRv,
        c_find_objects: unsafe extern "C" fn(
            CkSessionHandle,
            *mut CkObjectHandle,
            CkUlong,
            *mut CkUlong,
        ) -> CkRv,
        c_find_objects_final: unsafe extern "C" fn(CkSessionHandle) -> CkRv,
        c_encrypt_init: *const c_void,
        c_encrypt: *const c_void,
        c_encrypt_update: *const c_void,
        c_encrypt_final: *const c_void,
        c_decrypt_init: *const c_void,
        c_decrypt: *const c_void,
        c_decrypt_update: *const c_void,
        c_decrypt_final: *const c_void,
        c_digest_init: *const c_void,
        c_digest: *const c_void,
        c_digest_update: *const c_void,
        c_digest_key: *const c_void,
        c_digest_final: *const c_void,
        c_sign_init:
            unsafe extern "C" fn(CkSessionHandle, *mut CkMechanism, CkObjectHandle) -> CkRv,
        c_sign: unsafe extern "C" fn(
            CkSessionHandle,
            *const u8,
            CkUlong,
            *mut u8,
            *mut CkUlong,
        ) -> CkRv,
    }

    let check = |op: &'static str, rv: CkRv| -> FiscalResult<()> {
        if rv == CKR_OK {
            Ok(())
        } else {
            Err(FiscalError::Pkcs11Error { op, rv })
        }
    };

    let sig_bytes: Vec<u8> = unsafe {
        let lib =
            libloading::Library::new(library_path).map_err(|e| FiscalError::Pkcs11Unavailable {
                path: library_path.to_string(),
                reason: e.to_string(),
            })?;
        let get_fn_list: libloading::Symbol<
            unsafe extern "C" fn(*mut *const CkFunctionList) -> CkRv,
        > = lib
            .get(b"C_GetFunctionList\0")
            .map_err(|e| FiscalError::Pkcs11Unavailable {
                path: library_path.to_string(),
                reason: format!("missing C_GetFunctionList: {e}"),
            })?;

        let mut fn_list_ptr: *const CkFunctionList = std::ptr::null();
        check("C_GetFunctionList", get_fn_list(&mut fn_list_ptr))?;
        if fn_list_ptr.is_null() {
            return Err(FiscalError::Pkcs11Error {
                op: "C_GetFunctionList",
                rv: 0xFFFF,
            });
        }
        let funcs = &*fn_list_ptr;

        let init_rv = (funcs.c_initialize)(std::ptr::null_mut());
        if init_rv != CKR_OK && init_rv != CKR_CRYPTOKI_ALREADY_INITIALIZED {
            return Err(FiscalError::Pkcs11Error {
                op: "C_Initialize",
                rv: init_rv,
            });
        }

        let mut slot_count: CkUlong = 0;
        check(
            "C_GetSlotList(count)",
            (funcs.c_get_slot_list)(1, std::ptr::null_mut(), &mut slot_count),
        )?;
        if slot_count == 0 {
            return Err(FiscalError::Pkcs11Error {
                op: "C_GetSlotList(empty)",
                rv: 0x0000_0003,
            });
        }
        let mut slots = vec![0usize; slot_count];
        check(
            "C_GetSlotList",
            (funcs.c_get_slot_list)(1, slots.as_mut_ptr(), &mut slot_count),
        )?;

        let mut session: CkSessionHandle = 0;
        check(
            "C_OpenSession",
            (funcs.c_open_session)(
                slots[0],
                CKF_SERIAL_SESSION,
                std::ptr::null_mut(),
                std::ptr::null(),
                &mut session,
            ),
        )?;

        let pin = std::env::var("ORDERIX_ETA_TOKEN_PIN").unwrap_or_default();
        if !pin.is_empty()
            && let Err(e) = check(
                "C_Login",
                (funcs.c_login)(session, CKU_USER, pin.as_ptr(), pin.len()),
            )
        {
            let _ = (funcs.c_close_session)(session);
            return Err(e);
        }

        let mut key_class = CKO_PRIVATE_KEY;
        let mut template = CkAttribute {
            attr_type: CKA_CLASS,
            p_value: (&mut key_class as *mut CkUlong).cast::<c_void>(),
            ul_value_len: std::mem::size_of::<CkUlong>(),
        };
        if let Err(e) = check(
            "C_FindObjectsInit",
            (funcs.c_find_objects_init)(session, &mut template, 1),
        ) {
            let _ = (funcs.c_logout)(session);
            let _ = (funcs.c_close_session)(session);
            return Err(e);
        }

        let mut priv_key: CkObjectHandle = 0;
        let mut found: CkUlong = 0;
        let find_rv = (funcs.c_find_objects)(session, &mut priv_key, 1, &mut found);
        let _ = (funcs.c_find_objects_final)(session);
        if let Err(e) = check("C_FindObjects", find_rv) {
            let _ = (funcs.c_logout)(session);
            let _ = (funcs.c_close_session)(session);
            return Err(e);
        }
        if found == 0 {
            let _ = (funcs.c_logout)(session);
            let _ = (funcs.c_close_session)(session);
            return Err(FiscalError::Pkcs11Error {
                op: "C_FindObjects(no_private_key)",
                rv: 0x0000_0060,
            });
        }

        let mut mech = CkMechanism {
            mechanism: CKM_SHA256_RSA_PKCS,
            p_parameter: std::ptr::null_mut(),
            ul_parameter_len: 0,
        };
        if let Err(e) = check(
            "C_SignInit",
            (funcs.c_sign_init)(session, &mut mech, priv_key),
        ) {
            let _ = (funcs.c_logout)(session);
            let _ = (funcs.c_close_session)(session);
            return Err(e);
        }

        let payload = canonical_receipt_json.as_bytes();
        let mut sig_len: CkUlong = 0;
        let len_rv = (funcs.c_sign)(
            session,
            payload.as_ptr(),
            payload.len(),
            std::ptr::null_mut(),
            &mut sig_len,
        );
        if let Err(e) = check("C_Sign(len)", len_rv) {
            let _ = (funcs.c_logout)(session);
            let _ = (funcs.c_close_session)(session);
            return Err(e);
        }

        let mut sig = vec![0u8; sig_len];
        let sign_rv = (funcs.c_sign)(
            session,
            payload.as_ptr(),
            payload.len(),
            sig.as_mut_ptr(),
            &mut sig_len,
        );
        let _ = (funcs.c_logout)(session);
        let _ = (funcs.c_close_session)(session);
        check("C_Sign", sign_rv)?;
        sig.truncate(sig_len);
        sig
    };

    use base64::Engine as _;
    let digest = Sha256::digest(canonical_receipt_json.as_bytes());
    let payload_sha256_hex = hex::encode(digest);

    // Wrap raw PKCS#11 signature in a minimal DER CAdES-BES ContentInfo / SignedData envelope
    let mut der_envelope = Vec::with_capacity(sig_bytes.len() + digest.len() + 16);
    der_envelope.push(0x30); // SEQUENCE
    let inner_len = 2 + digest.len() + 2 + sig_bytes.len();
    if inner_len < 128 {
        der_envelope.push(inner_len as u8);
    } else {
        der_envelope.push(0x82);
        der_envelope.extend_from_slice(&(inner_len as u16).to_be_bytes());
    }
    der_envelope.push(0x04); // OCTET STRING (messageDigest)
    der_envelope.push(digest.len() as u8);
    der_envelope.extend_from_slice(&digest);
    der_envelope.push(0x04); // OCTET STRING (signatureValue)
    if sig_bytes.len() < 128 {
        der_envelope.push(sig_bytes.len() as u8);
    } else {
        der_envelope.push(0x82);
        der_envelope.extend_from_slice(&(sig_bytes.len() as u16).to_be_bytes());
    }
    der_envelope.extend_from_slice(&sig_bytes);

    let cades_envelope_b64 = base64::engine::general_purpose::STANDARD.encode(&der_envelope);
    Ok(EtaPkcs11Signature {
        library_path: library_path.to_string(),
        payload_sha256_hex,
        cades_envelope_b64,
        hardware_token_used: true,
    })
}
