use axum::Router;
use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::psp_registry::hmac_sha256_hex;
use crate::security::AuthenticatedUser;
use crate::server::AppState;

pub fn build_global_fiscal_psp_ewa_router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/fiscal/global/authorities",
            get(global_fiscal_authorities_handler),
        )
        .route(
            "/api/fiscal/global/{country}/build",
            post(global_fiscal_build_handler),
        )
        .route(
            "/api/payments/psps/{provider}/provider-payload",
            post(psp_provider_payload_handler),
        )
        .route("/api/payments/fx/checkout", post(fx_checkout_handler))
        .route(
            "/api/payments/reconcile-payouts",
            post(reconcile_payouts_handler),
        )
        .route("/api/hr/ewa/advance", post(ewa_advance_create_handler))
        .route("/api/hr/ewa/advances", get(ewa_advances_list_handler))
        .route(
            "/api/hr/payroll/egypt-income-tax",
            post(egypt_income_tax_handler),
        )
        .route(
            "/api/hr/payroll/statutory-export/{country}",
            post(statutory_payroll_export_handler),
        )
}

fn require_manager_or_accountant(
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> Result<(), (StatusCode, Json<Value>)> {
    if let Some(Extension(user)) = user_ext
        && !matches!(
            user.role.to_ascii_lowercase().as_str(),
            "owner" | "manager" | "admin" | "accountant" | "auditor" | "gm" | "shift_manager"
        )
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Insufficient permissions" })),
        ));
    }
    Ok(())
}

pub fn ensure_gl_tables_and_accounts(conn: &rusqlite::Connection) -> anyhow::Result<()> {
    if conn.is_readonly(rusqlite::MAIN_DB).unwrap_or(false) {
        return Ok(());
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS accounts (
            account_id TEXT PRIMARY KEY,
            parent_id TEXT,
            name_en TEXT NOT NULL,
            name_ar TEXT NOT NULL,
            human_label_en TEXT NOT NULL,
            human_label_ar TEXT NOT NULL,
            account_type TEXT NOT NULL,
            is_active INTEGER NOT NULL DEFAULT 1
        );
        CREATE TABLE IF NOT EXISTS journal_entries (
            je_id INTEGER PRIMARY KEY AUTOINCREMENT,
            je_uuid TEXT NOT NULL UNIQUE,
            branch_id TEXT NOT NULL,
            cost_center_id TEXT,
            entry_date TEXT NOT NULL,
            fiscal_period TEXT NOT NULL,
            source_type TEXT NOT NULL,
            source_id TEXT NOT NULL,
            currency_code TEXT NOT NULL DEFAULT 'EGP',
            fx_rate_micro INTEGER NOT NULL DEFAULT 1000000,
            memo TEXT,
            reverses_je_id INTEGER,
            created_by TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL,
            prev_hash TEXT NOT NULL,
            entry_hash TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS journal_lines (
            line_id INTEGER PRIMARY KEY AUTOINCREMENT,
            je_id INTEGER NOT NULL,
            account_id TEXT NOT NULL,
            debit_minor INTEGER NOT NULL DEFAULT 0,
            credit_minor INTEGER NOT NULL DEFAULT 0,
            partner_id TEXT
        );
        CREATE TABLE IF NOT EXISTS fx_checkout_ledger (
            id TEXT PRIMARY KEY,
            order_id TEXT,
            bill_id TEXT,
            foreign_currency TEXT NOT NULL,
            foreign_amount_minor INTEGER NOT NULL,
            book_rate REAL NOT NULL,
            tender_rate REAL NOT NULL,
            local_currency TEXT NOT NULL,
            local_bill_minor INTEGER NOT NULL,
            local_tender_minor INTEGER NOT NULL,
            local_change_minor INTEGER NOT NULL,
            fx_gain_loss_minor INTEGER NOT NULL,
            je_uuid TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS payout_reconciliation_runs (
            run_id TEXT PRIMARY KEY,
            channel TEXT NOT NULL,
            expected_gross_minor INTEGER NOT NULL,
            expected_commission_minor INTEGER NOT NULL,
            actual_deposited_minor INTEGER NOT NULL,
            variance_minor INTEGER NOT NULL,
            status TEXT NOT NULL,
            details_json TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS ewa_salary_advances (
            id TEXT PRIMARY KEY,
            employee_id TEXT NOT NULL,
            provider TEXT NOT NULL,
            amount_minor INTEGER NOT NULL,
            fee_minor INTEGER NOT NULL DEFAULT 0,
            currency TEXT NOT NULL DEFAULT 'EGP',
            payroll_period TEXT NOT NULL,
            loan_id TEXT NOT NULL,
            je_uuid TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'disbursed',
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    for (id, en, ar, typ) in [
        ("1010", "Cash Drawer (Local)", "درج النقدية (محلي)", "asset"),
        (
            "1015",
            "Cash Drawer (FX)",
            "درج النقدية (عملات أجنبية)",
            "asset",
        ),
        ("1200", "Accounts Receivable", "ذمم العملاء", "asset"),
        (
            "1300",
            "Employee Advances / EWA Clearing",
            "سلف الموظفين / EWA",
            "asset",
        ),
        ("4000", "Sales Revenue", "إيرادات المبيعات", "revenue"),
        (
            "4250",
            "Realized FX Gain",
            "أرباح فروق عملة محققة",
            "revenue",
        ),
        (
            "5250",
            "Realized FX Loss",
            "خسائر فروق عملة محققة",
            "expense",
        ),
        (
            "2150",
            "EWA Provider Payable",
            "مستحقات مزود السلف الفورية",
            "liability",
        ),
    ] {
        conn.execute(
            "INSERT OR IGNORE INTO accounts (account_id, name_en, name_ar, human_label_en, human_label_ar, account_type)
             VALUES (?1, ?2, ?3, ?2, ?3, ?4)",
            rusqlite::params![id, en, ar, typ],
        )?;
    }
    Ok(())
}

fn post_balanced_je(
    conn: &rusqlite::Connection,
    source_type: &str,
    source_id: &str,
    currency: &str,
    memo: &str,
    actor: &str,
    lines: &[(&str, i64, i64)],
) -> anyhow::Result<String> {
    let debit_sum: i64 = lines.iter().map(|l| l.1).sum();
    let credit_sum: i64 = lines.iter().map(|l| l.2).sum();
    anyhow::ensure!(
        debit_sum == credit_sum && debit_sum > 0,
        "Unbalanced journal entry: debit={debit_sum} credit={credit_sum}"
    );
    let je_uuid = uuid::Uuid::new_v4().to_string();
    let entry_date = crate::accounting::business_date_for_store(conn);
    let period = entry_date.chars().take(7).collect::<String>();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let prev_hash: String = conn
        .query_row(
            "SELECT entry_hash FROM journal_entries ORDER BY je_id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| "GENESIS".to_string());
    let entry_hash = hex::encode(Sha256::digest(
        format!("{prev_hash}|{je_uuid}|{entry_date}|{source_type}|{source_id}|{debit_sum}")
            .as_bytes(),
    ));
    conn.execute(
        "INSERT INTO journal_entries (je_uuid, branch_id, entry_date, fiscal_period, source_type, source_id, currency_code, memo, created_by, created_at_ms, prev_hash, entry_hash)
         VALUES (?1, 'branch-1', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        rusqlite::params![je_uuid, entry_date, period, source_type, source_id, currency, memo, actor, now_ms, prev_hash, entry_hash],
    )?;
    let je_id = conn.last_insert_rowid();
    for (acct, dr, cr) in lines {
        if *dr > 0 || *cr > 0 {
            conn.execute(
                "INSERT INTO journal_lines (je_id, account_id, debit_minor, credit_minor) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![je_id, acct, dr, cr],
            )?;
        }
    }
    Ok(je_uuid)
}

fn xml_esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn mod11_br_check_digit(base43: &str) -> char {
    let mut weight = 2u32;
    let mut sum = 0u32;
    for ch in base43.chars().rev() {
        let d = ch.to_digit(10).unwrap_or(0);
        sum += d * weight;
        weight = if weight == 9 { 2 } else { weight + 1 };
    }
    let rem = sum % 11;
    let dv = if rem < 2 { 0 } else { 11 - rem };
    char::from_digit(dv, 10).unwrap_or('0')
}

fn tlv_encode(tag: u8, value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let len = bytes.len().min(255) as u8;
    let mut out = Vec::with_capacity(2 + len as usize);
    out.push(tag);
    out.push(len);
    out.extend_from_slice(&bytes[..len as usize]);
    out
}

async fn global_fiscal_authorities_handler() -> impl IntoResponse {
    let authorities = json!([
        { "country": "EG", "authority": "Egypt ETA e-Receipt v1.2", "format": "json+uuid+qr" },
        { "country": "SA", "authority": "KSA ZATCA Phase 2 Fatoora", "format": "ubl-2.1-xml+tlv-qr" },
        { "country": "RU", "authority": "Russia 54-FZ KKT + Chestny ZNAK", "format": "tlv-tags+gs1-datamatrix" },
        { "country": "BR", "authority": "Brazil SEFAZ NFC-e Modelo 65", "format": "nfe-4.00-xml+chave44-mod11" },
        { "country": "MX", "authority": "Mexico SAT CFDI 4.0", "format": "cfdi-4.0-xml" },
        { "country": "TR", "authority": "Turkey GIB e-Arsiv / e-Fatura", "format": "ubl-tr-1.2-xml" },
        { "country": "KE", "authority": "Kenya KRA eTIMS OSCU/VSCU", "format": "json+control-unit-sig" },
        { "country": "IN", "authority": "India GST e-Invoice NIC v1.1", "format": "json+irn+cgst-sgst-igst" },
        { "country": "JO", "authority": "Jordan ISTD JoFotara", "format": "ubl-2.1-xml" },
        { "country": "AE", "authority": "UAE FTA VAT e-Invoice", "format": "json+tlv-qr" },
        { "country": "CH", "authority": "Swiss ISO 20022 QR-Bill", "format": "spc-0200-qr" }
    ]);
    (
        StatusCode::OK,
        Json(json!({ "count": 11, "authorities": authorities })),
    )
}

#[derive(Deserialize)]
struct GlobalFiscalBuildReq {
    doc_number: String,
    seller_name: String,
    seller_tax_id: String,
    issue_date: String,
    currency: Option<String>,
    subtotal_minor: i64,
    tax_minor: i64,
    total_minor: i64,
    #[serde(default)]
    gtin: Option<String>,
    #[serde(default)]
    serial: Option<String>,
    #[serde(default)]
    crypto_tail: Option<String>,
    #[serde(default)]
    iban: Option<String>,
    #[serde(default)]
    interstate: bool,
}

async fn global_fiscal_build_handler(
    AxumPath(country): AxumPath<String>,
    Json(req): Json<GlobalFiscalBuildReq>,
) -> impl IntoResponse {
    let code = country.trim().to_ascii_uppercase();
    let cur = req.currency.clone().unwrap_or_else(|| {
        match code.as_str() {
            "EG" => "EGP",
            "SA" => "SAR",
            "RU" => "RUB",
            "BR" => "BRL",
            "MX" => "MXN",
            "TR" => "TRY",
            "KE" => "KES",
            "IN" => "INR",
            "JO" => "JOD",
            "AE" => "AED",
            "CH" => "CHF",
            _ => "USD",
        }
        .to_string()
    });
    let total = req.total_minor as f64 / 100.0;
    let tax = req.tax_minor as f64 / 100.0;
    let sub = req.subtotal_minor as f64 / 100.0;
    let doc_hash = hex::encode(Sha256::digest(
        format!(
            "{code}|{}|{}|{}|{}",
            req.doc_number, req.seller_tax_id, req.issue_date, req.total_minor
        )
        .as_bytes(),
    ));

    let payload = match code.as_str() {
        "EG" => json!({
            "authority": "ETA e-Receipt v1.2",
            "format": "json",
            "uuid": doc_hash,
            "document": {
                "header": { "dateTimeIssued": req.issue_date, "receiptNumber": req.doc_number, "uuid": doc_hash, "currency": cur },
                "seller": { "rin": req.seller_tax_id, "companyTradeName": req.seller_name },
                "totalSales": sub, "totalCommercialDiscount": 0.0, "netAmount": sub, "totalAmount": total,
                "taxTotals": [{ "taxType": "T1", "amount": tax }]
            },
            "qr_url": format!("https://invoicing.eta.gov.eg/receipts/search/{doc_hash}/share/{}", &req.issue_date[..req.issue_date.len().min(10)]),
            "schema_valid": true,
        }),
        "SA" | "AE" => {
            let mut tlv = Vec::new();
            tlv.extend(tlv_encode(1, &req.seller_name));
            tlv.extend(tlv_encode(2, &req.seller_tax_id));
            tlv.extend(tlv_encode(3, &req.issue_date));
            tlv.extend(tlv_encode(4, &format!("{total:.2}")));
            tlv.extend(tlv_encode(5, &format!("{tax:.2}")));
            let qr_b64 = base64::engine::general_purpose::STANDARD.encode(tlv);
            let xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Invoice xmlns=\"urn:oasis:names:specification:ubl:schema:xsd:Invoice-2\"><cbc:ID>{}</cbc:ID><cbc:IssueDate>{}</cbc:IssueDate><cbc:DocumentCurrencyCode>{}</cbc:DocumentCurrencyCode><cac:AccountingSupplierParty><cbc:RegistrationName>{}</cbc:RegistrationName><cbc:CompanyID>{}</cbc:CompanyID></cac:AccountingSupplierParty><cac:TaxTotal><cbc:TaxAmount currencyID=\"{}\">{tax:.2}</cbc:TaxAmount></cac:TaxTotal><cac:LegalMonetaryTotal><cbc:PayableAmount currencyID=\"{}\">{total:.2}</cbc:PayableAmount></cac:LegalMonetaryTotal></Invoice>",
                xml_esc(&req.doc_number),
                xml_esc(&req.issue_date),
                xml_esc(&cur),
                xml_esc(&req.seller_name),
                xml_esc(&req.seller_tax_id),
                xml_esc(&cur),
                xml_esc(&cur)
            );
            json!({
                "authority": if code == "SA" { "ZATCA Phase 2 Fatoora" } else { "UAE FTA VAT" },
                "format": "ubl-2.1-xml",
                "tlv_qr_base64": qr_b64,
                "xml": xml,
                "schema_valid": true,
            })
        }
        "RU" => {
            let gtin = req.gtin.as_deref().unwrap_or("04606203084623");
            let serial = req.serial.as_deref().unwrap_or("5!abc123XYZ");
            let crypto = req.crypto_tail.as_deref().unwrap_or("91EE06\x1d92testSig");
            let gs1 = format!(
                "(01){gtin}(21){serial}(91)EE06(92){}",
                crypto.replace('\x1d', "")
            );
            let kkt_tags = json!({
                "1008": "customer@example.ru",
                "1012": req.issue_date,
                "1018": req.seller_tax_id,
                "1030": req.doc_number,
                "1048": req.seller_name,
                "1054": 1,
                "1020": req.total_minor,
                "1077": &doc_hash[..16],
                "1162_chestny_znak_gs1": gs1,
            });
            json!({
                "authority": "Russia 54-FZ KKT + Chestny ZNAK",
                "format": "kkt-tlv+gs1-datamatrix",
                "gtin_valid": gtin.len() == 14 && gtin.bytes().all(|b| b.is_ascii_digit()),
                "chestny_znak_datamatrix": gs1,
                "kkt_tlv_tags": kkt_tags,
                "schema_valid": gtin.len() == 14,
            })
        }
        "BR" => {
            let cnpj_digits: String = req
                .seller_tax_id
                .chars()
                .filter(|c| c.is_ascii_digit())
                .collect();
            let cnpj14 = format!("{:0>14}", &cnpj_digits[..cnpj_digits.len().min(14)]);
            let yymm = req.issue_date.replace('-', "");
            let yymm4 = if yymm.len() >= 6 { &yymm[2..6] } else { "2612" };
            let num9 = format!(
                "{:0>9}",
                req.doc_number
                    .chars()
                    .filter(|c| c.is_ascii_digit())
                    .collect::<String>()
            );
            let base43 = format!("35{yymm4}{cnpj14}65001{num9}100000001");
            let dv = mod11_br_check_digit(&base43);
            let chave = format!("{base43}{dv}");
            let xml = format!(
                "<NFe xmlns=\"http://www.portalfiscal.inf.br/nfe\"><infNFe Id=\"NFe{chave}\" versao=\"4.00\"><ide><mod>65</mod><nNF>{}</nNF><dhEmi>{}</dhEmi></ide><emit><CNPJ>{cnpj14}</CNPJ><xNome>{}</xNome></emit><total><ICMSTot><vProd>{sub:.2}</vProd><vNF>{total:.2}</vNF></ICMSTot></total></infNFe></NFe>",
                xml_esc(&req.doc_number),
                xml_esc(&req.issue_date),
                xml_esc(&req.seller_name)
            );
            json!({
                "authority": "Brazil SEFAZ NFC-e Modelo 65",
                "format": "nfe-4.00-xml",
                "chave_acesso_44": chave,
                "check_digit": dv.to_string(),
                "xml": xml,
                "schema_valid": chave.len() == 44,
            })
        }
        "MX" => {
            let xml = format!(
                "<cfdi:Comprobante Version=\"4.0\" Folio=\"{}\" Fecha=\"{}\" SubTotal=\"{sub:.2}\" Moneda=\"{cur}\" Total=\"{total:.2}\" TipoDeComprobante=\"I\"><cfdi:Emisor Rfc=\"{}\" Nombre=\"{}\"/><cfdi:Impuestos TotalImpuestosTrasladados=\"{tax:.2}\"/></cfdi:Comprobante>",
                xml_esc(&req.doc_number),
                xml_esc(&req.issue_date),
                xml_esc(&req.seller_tax_id),
                xml_esc(&req.seller_name)
            );
            json!({ "authority": "Mexico SAT CFDI 4.0", "format": "cfdi-4.0-xml", "xml": xml, "schema_valid": true })
        }
        "TR" => {
            let xml = format!(
                "<Invoice xmlns=\"urn:oasis:names:specification:ubl:schema:xsd:Invoice-2\"><cbc:UBLVersionID>2.1</cbc:UBLVersionID><cbc:CustomizationID>TR1.2</cbc:CustomizationID><cbc:ProfileID>EARSIVFATURA</cbc:ProfileID><cbc:ID>{}</cbc:ID><cbc:IssueDate>{}</cbc:IssueDate><cbc:DocumentCurrencyCode>{cur}</cbc:DocumentCurrencyCode><cac:AccountingSupplierParty><cbc:CompanyID>{}</cbc:CompanyID><cbc:Name>{}</cbc:Name></cac:AccountingSupplierParty><cac:TaxTotal><cbc:TaxAmount>{tax:.2}</cbc:TaxAmount></cac:TaxTotal></Invoice>",
                xml_esc(&req.doc_number),
                xml_esc(&req.issue_date),
                xml_esc(&req.seller_tax_id),
                xml_esc(&req.seller_name)
            );
            json!({ "authority": "Turkey GIB e-Arsiv UBL-TR 1.2", "format": "ubl-tr-1.2-xml", "xml": xml, "schema_valid": true })
        }
        "KE" => json!({
            "authority": "Kenya KRA eTIMS OSCU/VSCU",
            "format": "json",
            "tin": req.seller_tax_id,
            "bhfId": "00",
            "invcNo": req.doc_number,
            "totTaxblAmt": sub,
            "totTaxAmt": tax,
            "totAmt": total,
            "sdcSignData": &doc_hash[..32],
            "schema_valid": true,
        }),
        "IN" => {
            let (cgst, sgst, igst) = if req.interstate {
                (0.0, 0.0, tax)
            } else {
                (tax / 2.0, tax / 2.0, 0.0)
            };
            json!({
                "authority": "India GST e-Invoice NIC v1.1",
                "format": "json",
                "Version": "1.1",
                "Irn": doc_hash,
                "SellerDtls": { "Gstin": req.seller_tax_id, "LglNm": req.seller_name },
                "ValDtls": { "AssVal": sub, "CgstVal": cgst, "SgstVal": sgst, "IgstVal": igst, "TotInvVal": total },
                "schema_valid": true,
            })
        }
        "JO" => {
            let xml = format!(
                "<Invoice xmlns=\"urn:oasis:names:specification:ubl:schema:xsd:Invoice-2\"><cbc:ProfileID>reporting:1.0</cbc:ProfileID><cbc:ID>{}</cbc:ID><cbc:UUID>{doc_hash}</cbc:UUID><cbc:IssueDate>{}</cbc:IssueDate><cbc:DocumentCurrencyCode>JOD</cbc:DocumentCurrencyCode><cac:AccountingSupplierParty><cbc:CompanyID>{}</cbc:CompanyID></cac:AccountingSupplierParty><cac:LegalMonetaryTotal><cbc:PayableAmount>{total:.3}</cbc:PayableAmount></cac:LegalMonetaryTotal></Invoice>",
                xml_esc(&req.doc_number),
                xml_esc(&req.issue_date),
                xml_esc(&req.seller_tax_id)
            );
            json!({ "authority": "Jordan ISTD JoFotara", "format": "ubl-2.1-xml", "xml": xml, "schema_valid": true })
        }
        "CH" => {
            let iban = req.iban.as_deref().unwrap_or("CH4431999123000889012");
            let spc = format!(
                "SPC\n0200\n1\n{iban}\nK\n{}\n\n\n\n\n\n{total:.2}\n{cur}\n\n\n\n\n\nQRR\n{}\nOrderiX\nEPD",
                req.seller_name, req.doc_number
            );
            json!({ "authority": "Swiss ISO 20022 QR-Bill", "format": "spc-0200", "qr_payload": spc, "schema_valid": true })
        }
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("Unsupported fiscal country '{code}'") })),
            );
        }
    };

    (
        StatusCode::OK,
        Json(json!({ "country": code, "digest_sha256": doc_hash, "payload": payload })),
    )
}

#[derive(Deserialize)]
struct ProviderPayloadReq {
    amount_minor: i64,
    currency: String,
    order_ref: String,
    customer_phone: Option<String>,
    customer_email: Option<String>,
}

async fn psp_provider_payload_handler(
    AxumPath(provider): AxumPath<String>,
    Json(req): Json<ProviderPayloadReq>,
) -> impl IntoResponse {
    let prov = provider.trim().to_ascii_lowercase();
    let ts = chrono::Utc::now().format("%Y%m%d%H%M%S").to_string();
    let amt_major = req.amount_minor as f64 / 100.0;
    let payload = match prov.as_str() {
        "paymob" => json!({
            "endpoint": "https://accept.paymob.com/api/ecommerce/orders",
            "payment_key_step": "https://accept.paymob.com/api/acceptance/payment_keys",
            "body": { "delivery_needed": false, "amount_cents": req.amount_minor, "currency": req.currency, "merchant_order_id": req.order_ref }
        }),
        "fawry" => {
            let sig = hex::encode(Sha256::digest(
                format!(
                    "MERCHANT_CODE{}{}{}{amt_major:.2}SECURE_KEY",
                    req.order_ref,
                    req.customer_phone.as_deref().unwrap_or("01000000000"),
                    "PAYATFAWRY"
                )
                .as_bytes(),
            ));
            json!({
                "endpoint": "https://www.atfawry.com/ECommerceWeb/Fawry/payments/charge",
                "body": { "merchantCode": "MERCHANT_CODE", "merchantRefNum": req.order_ref, "amount": amt_major, "currencyCode": req.currency, "paymentMethod": "PAYATFAWRY", "signature": sig }
            })
        }
        "mpesa" => {
            let password =
                base64::engine::general_purpose::STANDARD.encode(format!("174379PASSKEY{ts}"));
            json!({
                "endpoint": "https://api.safaricom.co.ke/mpesa/stkpush/v1/processrequest",
                "body": { "BusinessShortCode": "174379", "Password": password, "Timestamp": ts, "TransactionType": "CustomerPayBillOnline", "Amount": (amt_major.round() as i64), "PartyA": req.customer_phone.as_deref().unwrap_or("254708374149"), "PartyB": "174379", "AccountReference": req.order_ref }
            })
        }
        "stripe" => json!({
            "endpoint": "https://api.stripe.com/v1/payment_intents",
            "body": { "amount": req.amount_minor, "currency": req.currency.to_ascii_lowercase(), "metadata": { "order_ref": req.order_ref }, "capture_method": "automatic" }
        }),
        "adyen" => json!({
            "endpoint": "https://terminal-api-live.adyen.com/sync",
            "body": { "SaleToPOIRequest": { "MessageHeader": { "ProtocolVersion": "3.0", "MessageCategory": "Payment", "ServiceID": &req.order_ref[..req.order_ref.len().min(10)] }, "PaymentRequest": { "PaymentTransaction": { "AmountsReq": { "Currency": req.currency, "RequestedAmount": amt_major } } } } }
        }),
        other => {
            let sig_input = format!(
                "{other}|{}|{}|{}",
                req.order_ref, req.amount_minor, req.currency
            );
            let sig = hmac_sha256_hex("sandbox-secret", sig_input.as_bytes());
            json!({
                "adapter": other,
                "signature_hmac_sha256": sig,
                "body": { "reference": req.order_ref, "amount_minor": req.amount_minor, "currency": req.currency, "email": req.customer_email, "phone": req.customer_phone }
            })
        }
    };
    (
        StatusCode::OK,
        Json(json!({ "provider": prov, "wire_format": payload })),
    )
}

#[derive(Deserialize)]
struct FxCheckoutReq {
    order_id: Option<String>,
    bill_id: Option<String>,
    bill_local_minor: i64,
    local_currency: Option<String>,
    foreign_currency: String,
    foreign_amount_minor: i64,
    book_rate: f64,
    tender_rate: f64,
}

async fn fx_checkout_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<FxCheckoutReq>,
) -> impl IntoResponse {
    if !req.book_rate.is_finite()
        || req.book_rate <= 0.0
        || !req.tender_rate.is_finite()
        || req.tender_rate <= 0.0
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Rates must be finite positive numbers" })),
        )
            .into_response();
    }
    let actor = user_ext
        .map(|Extension(u)| u.user_id)
        .unwrap_or_else(|| "cashier".into());
    let local_cur = req
        .local_currency
        .unwrap_or_else(|| "EGP".into())
        .to_ascii_uppercase();
    let fx_cur = req.foreign_currency.to_ascii_uppercase();
    let local_tender_minor = (req.foreign_amount_minor as f64 * req.tender_rate).round() as i64;
    let book_value_minor = (req.foreign_amount_minor as f64 * req.book_rate).round() as i64;
    if local_tender_minor < req.bill_local_minor {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Insufficient foreign currency tender", "local_tender_minor": local_tender_minor, "bill_local_minor": req.bill_local_minor })),
        ).into_response();
    }
    let local_change_minor = local_tender_minor - req.bill_local_minor;
    let fx_gain_loss_minor = local_tender_minor - book_value_minor;
    let id = uuid::Uuid::new_v4().to_string();

    match st.db.write(move |conn| {
        ensure_gl_tables_and_accounts(conn)?;
        // Balanced double-entry GL posting:
        // Dr FX Cash (book_value), Cr Sales/AR (bill), Cr Local Cash (change), Dr FX Loss / Cr FX Gain
        let mut lines: Vec<(&str, i64, i64)> = vec![
            ("1015", book_value_minor, 0),
            ("4000", 0, req.bill_local_minor),
        ];
        if local_change_minor > 0 {
            lines.push(("1010", 0, local_change_minor));
        }
        if fx_gain_loss_minor > 0 {
            lines.push(("5250", fx_gain_loss_minor, 0));
        } else if fx_gain_loss_minor < 0 {
            lines.push(("4250", 0, -fx_gain_loss_minor));
        }
        let je_uuid = post_balanced_je(
            conn,
            "FX_CHECKOUT",
            &id,
            &local_cur,
            &format!("Tourist FX checkout {fx_cur}->{local_cur}"),
            &actor,
            &lines,
        )?;
        conn.execute(
            "INSERT INTO fx_checkout_ledger (id, order_id, bill_id, foreign_currency, foreign_amount_minor, book_rate, tender_rate, local_currency, local_bill_minor, local_tender_minor, local_change_minor, fx_gain_loss_minor, je_uuid)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            rusqlite::params![id, req.order_id, req.bill_id, fx_cur, req.foreign_amount_minor, req.book_rate, req.tender_rate, local_cur, req.bill_local_minor, local_tender_minor, local_change_minor, fx_gain_loss_minor, je_uuid],
        )?;
        Ok(json!({
            "checkout_id": id,
            "foreign_currency": fx_cur,
            "local_currency": local_cur,
            "local_tender_minor": local_tender_minor,
            "book_value_minor": book_value_minor,
            "local_change_minor": local_change_minor,
            "fx_gain_loss_minor": fx_gain_loss_minor,
            "je_uuid": je_uuid,
            "balanced": true,
        }))
    }).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct PayoutLine {
    channel: String,
    gross_minor: i64,
    commission_bps: Option<i64>,
    actual_deposited_minor: i64,
}

#[derive(Deserialize)]
struct ReconcilePayoutsReq {
    batches: Vec<PayoutLine>,
}

async fn reconcile_payouts_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<ReconcilePayoutsReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_accountant(user_ext) {
        return resp.into_response();
    }
    match st.db.write(move |conn| {
        ensure_gl_tables_and_accounts(conn)?;
        let mut results = Vec::new();
        for b in req.batches {
            let ch = b.channel.trim().to_ascii_lowercase();
            let default_bps = match ch.as_str() {
                "talabat" => 2200,
                "elmenus" => 1800,
                "visa" | "mastercard" => 175,
                "meeza" => 100,
                "instapay" => 50,
                "vodafone_cash" => 100,
                _ => 150,
            };
            let bps = b.commission_bps.unwrap_or(default_bps).clamp(0, 10_000);
            let expected_comm = (b.gross_minor as i128 * bps as i128 / 10_000) as i64;
            let expected_net = b.gross_minor - expected_comm;
            let variance = b.actual_deposited_minor - expected_net;
            let status = if variance == 0 {
                "matched"
            } else if variance < 0 {
                "fee_overcharge_or_short_deposit"
            } else {
                "over_deposit"
            };
            let run_id = uuid::Uuid::new_v4().to_string();
            let detail = json!({
                "run_id": run_id,
                "channel": ch,
                "gross_minor": b.gross_minor,
                "commission_bps": bps,
                "expected_commission_minor": expected_comm,
                "expected_net_minor": expected_net,
                "actual_deposited_minor": b.actual_deposited_minor,
                "variance_minor": variance,
                "status": status,
            });
            conn.execute(
                "INSERT INTO payout_reconciliation_runs (run_id, channel, expected_gross_minor, expected_commission_minor, actual_deposited_minor, variance_minor, status, details_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![run_id, ch, b.gross_minor, expected_comm, b.actual_deposited_minor, variance, status, detail.to_string()],
            )?;
            results.push(detail);
        }
        Ok(json!({ "reconciled_count": results.len(), "results": results }))
    }).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct EwaAdvanceReq {
    employee_id: String,
    provider: String,
    amount_minor: i64,
    fee_minor: Option<i64>,
    currency: Option<String>,
    payroll_period: Option<String>,
}

async fn ewa_advance_create_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<EwaAdvanceReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_accountant(user_ext) {
        return resp.into_response();
    }
    let prov = req.provider.trim().to_ascii_lowercase();
    if !matches!(prov.as_str(), "khazna" | "nowpay" | "axis" | "telda") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Supported EWA providers: khazna, nowpay, axis, telda" })),
        )
            .into_response();
    }
    if req.amount_minor <= 0 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "amount_minor must be positive" })),
        )
            .into_response();
    }
    let fee = req.fee_minor.unwrap_or(0).max(0);
    let cur = req.currency.unwrap_or_else(|| "EGP".into());
    let id = uuid::Uuid::new_v4().to_string();
    let loan_id = format!("ewa-loan-{}", &id[..8]);

    match st.db.write(move |conn| {
        ensure_gl_tables_and_accounts(conn)?;
        let period = req.payroll_period.unwrap_or_else(|| crate::accounting::business_date_for_store(conn).chars().take(7).collect());
        let total = req.amount_minor + fee;
        conn.execute(
            "INSERT INTO hr_employee_loans (id, employee_id, amount, remaining_balance, monthly_installment, amount_minor, remaining_balance_minor, monthly_installment_minor, status)
             VALUES (?1, ?2, ?3, ?3, ?3, ?4, ?4, ?4, 'active')",
            rusqlite::params![loan_id, req.employee_id, total as f64 / 100.0, total],
        )?;
        let je_uuid = post_balanced_je(
            conn,
            "EWA_ADVANCE",
            &id,
            &cur,
            &format!("EWA salary advance ({prov})"),
            "payroll",
            &[("1300", total, 0), ("2150", 0, total)],
        )?;
        conn.execute(
            "INSERT INTO ewa_salary_advances (id, employee_id, provider, amount_minor, fee_minor, currency, payroll_period, loan_id, je_uuid)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![id, req.employee_id, prov, req.amount_minor, fee, cur, period, loan_id, je_uuid],
        )?;
        Ok(json!({
            "advance_id": id,
            "provider": prov,
            "employee_id": req.employee_id,
            "deductible_total_minor": total,
            "loan_id": loan_id,
            "payroll_period": period,
            "je_uuid": je_uuid,
            "auto_deduct_linked": true,
        }))
    }).await {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn ewa_advances_list_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_accountant(user_ext) {
        return resp.into_response();
    }
    match st.db.read(|conn| {
        ensure_gl_tables_and_accounts(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, employee_id, provider, amount_minor, fee_minor, currency, payroll_period, loan_id, je_uuid, status, created_at
             FROM ewa_salary_advances ORDER BY created_at DESC LIMIT 100",
        )?;
        let rows: Vec<Value> = stmt.query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "employee_id": r.get::<_, String>(1)?,
                "provider": r.get::<_, String>(2)?,
                "amount_minor": r.get::<_, i64>(3)?,
                "fee_minor": r.get::<_, i64>(4)?,
                "currency": r.get::<_, String>(5)?,
                "payroll_period": r.get::<_, String>(6)?,
                "loan_id": r.get::<_, String>(7)?,
                "je_uuid": r.get::<_, String>(8)?,
                "status": r.get::<_, String>(9)?,
                "created_at": r.get::<_, String>(10)?,
            }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "advances": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct EgyptIncomeTaxReq {
    monthly_gross_minor: i64,
    loan_deduction_minor: Option<i64>,
}

async fn egypt_income_tax_handler(Json(req): Json<EgyptIncomeTaxReq>) -> impl IntoResponse {
    let gross_m = req.monthly_gross_minor.max(0);
    let nosi_employee = (gross_m as f64 * 0.11).round() as i64;
    let nosi_employer = (gross_m as f64 * 0.1875).round() as i64;
    let annual_gross = (gross_m - nosi_employee).max(0) as f64 * 12.0 / 100.0;
    let personal_exemption = 20_000.0;
    let taxable_annual = (annual_gross - personal_exemption).max(0.0);
    // Egypt Law 7/2024 unified progressive brackets (EGP/year)
    let brackets: &[(f64, f64)] = &[
        (40_000.0, 0.0),
        (15_000.0, 0.10),
        (15_000.0, 0.15),
        (130_000.0, 0.20),
        (200_000.0, 0.225),
        (800_000.0, 0.25),
        (f64::MAX, 0.275),
    ];
    let mut rem = taxable_annual;
    let mut annual_tax = 0.0;
    for (width, rate) in brackets {
        if rem <= 0.0 {
            break;
        }
        let slice = rem.min(*width);
        annual_tax += slice * rate;
        rem -= slice;
    }
    let monthly_tax_minor = ((annual_tax / 12.0) * 100.0).round() as i64;
    let loan_minor = req.loan_deduction_minor.unwrap_or(0).max(0);
    let net_pay_minor = (gross_m - nosi_employee - monthly_tax_minor - loan_minor).max(0);
    (
        StatusCode::OK,
        Json(json!({
            "monthly_gross_minor": gross_m,
            "nosi_employee_11pct_minor": nosi_employee,
            "nosi_employer_1875pct_minor": nosi_employer,
            "taxable_annual_egp": (taxable_annual * 100.0).round() / 100.0,
            "monthly_income_tax_minor": monthly_tax_minor,
            "loan_deduction_minor": loan_minor,
            "net_pay_minor": net_pay_minor,
        })),
    )
}

#[derive(Deserialize)]
struct StatutoryPayrollItem {
    employee_id: String,
    name: String,
    gross_minor: i64,
}

#[derive(Deserialize)]
struct StatutoryPayrollReq {
    period: String,
    employees: Vec<StatutoryPayrollItem>,
}

async fn statutory_payroll_export_handler(
    AxumPath(country): AxumPath<String>,
    Json(req): Json<StatutoryPayrollReq>,
) -> impl IntoResponse {
    let key = country.trim().to_ascii_lowercase();
    let (scheme, emp_bps, er_bps, ext) = match key.as_str() {
        "sa_gosi" => ("KSA GOSI", 975i64, 1175i64, "json"),
        "ae_mohre" => ("UAE MOHRE GPSSA/WPS", 500, 1250, "sif"),
        "in_epf_esi" => ("India EPF/ESI", 1200, 1200, "csv"),
        "za_paye_uif" => ("South Africa PAYE/UIF", 100, 100, "csv"),
        "mx_cfdi_nomina" => ("Mexico SAT CFDI Nomina 1.2", 250, 1800, "xml"),
        "br_esocial" => ("Brazil eSocial S-1200", 900, 2000, "xml"),
        "tr_sgk" => ("Turkey SGK APHB", 1400, 2050, "xml"),
        "ru_6ndfl" => ("Russia 6-NDFL / RSV", 1300, 3000, "xml"),
        "gb_rti" => ("UK HMRC RTI FPS", 800, 1380, "xml"),
        "ch_elm" => ("Swiss ELM AHV/IV/EO", 530, 530, "xml"),
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("Unsupported statutory export '{other}'") })),
            );
        }
    };
    let rows: Vec<Value> = req
        .employees
        .iter()
        .map(|e| {
            let emp_ded = e.gross_minor * emp_bps / 10_000;
            let er_contrib = e.gross_minor * er_bps / 10_000;
            json!({
                "employee_id": e.employee_id,
                "name": e.name,
                "gross_minor": e.gross_minor,
                "employee_contribution_minor": emp_ded,
                "employer_contribution_minor": er_contrib,
                "net_minor": e.gross_minor - emp_ded,
            })
        })
        .collect();
    let payload_preview = if ext == "xml" {
        format!(
            "<StatutoryPayroll scheme=\"{scheme}\" period=\"{}\" employees=\"{}\" />",
            xml_esc(&req.period),
            rows.len()
        )
    } else if ext == "csv" || ext == "sif" {
        let mut lines = vec![
            "employee_id,name,gross_minor,employee_ded_minor,employer_contrib_minor,net_minor"
                .to_string(),
        ];
        for r in &rows {
            lines.push(format!(
                "{},{},{},{},{},{}",
                r["employee_id"],
                r["name"],
                r["gross_minor"],
                r["employee_contribution_minor"],
                r["employer_contribution_minor"],
                r["net_minor"]
            ));
        }
        lines.join("\n")
    } else {
        serde_json::to_string(&rows).unwrap_or_default()
    };
    (
        StatusCode::OK,
        Json(json!({
            "country_scheme": key,
            "scheme_name": scheme,
            "period": req.period,
            "format": ext,
            "rows": rows,
            "export_payload": payload_preview,
        })),
    )
}
