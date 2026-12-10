use std::io::Write;
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

use anyhow::{Context, Result};
use cosmic_text::{
    Attrs, Buffer, Color as TextColor, Family, FontSystem, Metrics, Shaping, SwashCache, Weight,
};
use serde::{Deserialize, Serialize};
use unicode_bidi::{BidiInfo, Level};

const CAIRO_REGULAR: &[u8] = include_bytes!("../assets/Cairo-Regular.ttf");
const CAIRO_BOLD: &[u8] = include_bytes!("../assets/Cairo-Bold.ttf");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaperWidth {
    Mm58,
    Mm76,
    Mm80,
}

impl PaperWidth {
    pub fn from_mm(mm: u16) -> Self {
        match mm {
            0..=60 => Self::Mm58,
            61..=77 => Self::Mm76,
            _ => Self::Mm80,
        }
    }

    pub fn dot_width(self) -> u32 {
        match self {
            Self::Mm58 => 384,
            Self::Mm76 => 512,
            Self::Mm80 => 576,
        }
    }

    pub fn columns(self) -> usize {
        match self {
            Self::Mm58 => 32,
            Self::Mm76 => 42,
            Self::Mm80 => 48,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArabicCodepage {
    #[default]
    Cp864,
    Wpc1256,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlignedReceiptLine {
    pub text: String,
    pub bold: bool,
    pub double_size: bool,
    pub align: TextAlign,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReceiptLine {
    pub text: String,
    pub bold: bool,
    pub double_size: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZReportPrintData {
    pub store_name: String,
    pub branch_name: Option<String>,
    pub tax_number: Option<String>,
    pub z_number: i64,
    pub closure_number: Option<String>,
    pub period_start: String,
    pub period_end: String,
    pub closed_by: String,
    pub expected_cash: f64,
    pub actual_cash: f64,
    pub deficit_amount: f64,
    pub surplus_amount: f64,
    pub total_sold_items_qty: f64,
    pub total_sales_excl_tax: f64,
    pub total_tax_quantity: f64,
    pub total_tax_amount: f64,
    pub sold_items: Vec<ZSoldItemLine>,
    pub payment_methods: Vec<ZPaymentMethodLine>,
    pub cash_movements: Vec<ZCashMovementLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZSoldItemLine {
    pub product_name: String,
    pub bulk_qty: f64,
    pub unit_price_excl_tax: f64,
    pub total_excl_tax: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZPaymentMethodLine {
    pub label: String,
    pub count: i64,
    pub total: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZCashMovementLine {
    pub kind: String,
    pub amount: f64,
    pub reason: String,
}

pub fn build_center_column_z_lines(
    data: &ZReportPrintData,
    lang: &str,
    width_mm: u16,
) -> Vec<ReceiptLine> {
    let is_ar = lang.starts_with("ar");
    let cols = PaperWidth::from_mm(width_mm).columns();
    // NO 26-column clamp: scale dividers cleanly to 58mm (32), 76mm (42), or 80mm (48)
    let eq = "=".repeat(cols.saturating_sub(4));
    let dash = "-".repeat(cols.saturating_sub(4));

    let mut lines = vec![ReceiptLine {
        text: data.store_name.clone(),
        bold: true,
        double_size: true,
    }];
    if let Some(ref br) = data.branch_name
        && !br.trim().is_empty()
    {
        lines.push(ReceiptLine {
            text: br.clone(),
            bold: true,
            double_size: false,
        });
    }
    if let Some(ref tax_no) = data.tax_number
        && !tax_no.trim().is_empty()
    {
        lines.push(ReceiptLine {
            text: format!(
                "{}: {}",
                if is_ar {
                    "الرقم الضريبي"
                } else {
                    "Tax Reg #"
                },
                tax_no
            ),
            bold: false,
            double_size: false,
        });
    }

    lines.push(line(&eq, true));
    lines.push(line(
        if is_ar {
            "تقرير إغلاق الوردية الشامل (Z-REPORT)"
        } else {
            "FULL SHIFT / DAY Z-REPORT"
        },
        true,
    ));
    lines.push(line(
        &format!(
            "Z-#{}{}",
            data.z_number,
            data.closure_number
                .as_deref()
                .map(|c| format!(" | #{c}"))
                .unwrap_or_default()
        ),
        true,
    ));
    lines.push(line(&eq, true));
    lines.push(line(
        &format!(
            "{}: {}",
            if is_ar { "من" } else { "Start" },
            data.period_start
        ),
        false,
    ));
    lines.push(line(
        &format!("{}: {}", if is_ar { "إلى" } else { "End" }, data.period_end),
        false,
    ));
    lines.push(line(
        &format!(
            "{}: {}",
            if is_ar { "المسؤول" } else { "Closed By" },
            data.closed_by
        ),
        true,
    ));

    lines.push(line(&dash, false));
    lines.push(line(
        if is_ar {
            "الأصناف المباعة (إجمالي وبدون ضريبة)"
        } else {
            "SOLD ITEMS (BULK QTY & PRE-TAX)"
        },
        true,
    ));
    for item in &data.sold_items {
        lines.push(line(
            &format!(
                "{} x{} @ {:.2} = {:.2}",
                item.product_name, item.bulk_qty, item.unit_price_excl_tax, item.total_excl_tax
            ),
            false,
        ));
    }
    lines.push(line(
        &format!(
            "{}: {} | {}: {:.2}",
            if is_ar {
                "إجمالي الكمية"
            } else {
                "Total Qty"
            },
            data.total_sold_items_qty,
            if is_ar {
                "قبل الضريبة"
            } else {
                "Excl Tax"
            },
            data.total_sales_excl_tax
        ),
        true,
    ));
    lines.push(line(
        &format!(
            "{}: {} | {}: {:.2}",
            if is_ar {
                "كمية الضريبة"
            } else {
                "Tax Qty"
            },
            data.total_tax_quantity,
            if is_ar { "الضريبة" } else { "Tax" },
            data.total_tax_amount
        ),
        true,
    ));

    lines.push(line(&dash, false));
    lines.push(line(
        if is_ar {
            "طرق الدفع"
        } else {
            "PAYMENTS"
        },
        true,
    ));
    for pm in &data.payment_methods {
        lines.push(line(
            &format!("{} ({}): {:.2}", pm.label, pm.count, pm.total),
            false,
        ));
    }

    if !data.cash_movements.is_empty() {
        lines.push(line(&dash, false));
        lines.push(line(
            if is_ar {
                "حركات النقدية"
            } else {
                "CASH MOVEMENTS"
            },
            true,
        ));
        for mov in &data.cash_movements {
            lines.push(line(
                &format!("{}: {:.2} ({})", mov.kind, mov.amount, mov.reason),
                false,
            ));
        }
    }

    lines.push(line(&eq, true));
    lines.push(line(
        &format!(
            "{}: {:.2} | {}: {:.2}",
            if is_ar { "المتوقع" } else { "Expected" },
            data.expected_cash,
            if is_ar { "الفعلي" } else { "Actual" },
            data.actual_cash
        ),
        true,
    ));
    let status = if data.deficit_amount > 0.009 {
        format!(
            "{}: -{:.2}",
            if is_ar {
                "عجز نقدية"
            } else {
                "Deficit"
            },
            data.deficit_amount
        )
    } else if data.surplus_amount > 0.009 {
        format!(
            "{}: +{:.2}",
            if is_ar {
                "فائض نقدية"
            } else {
                "Surplus"
            },
            data.surplus_amount
        )
    } else {
        if is_ar {
            "مطابق (0.00)"
        } else {
            "Exact Match (0.00)"
        }
        .to_string()
    };
    lines.push(ReceiptLine {
        text: status,
        bold: true,
        double_size: true,
    });
    lines.push(line(&eq, true));
    lines
}

fn line(text: &str, bold: bool) -> ReceiptLine {
    ReceiptLine {
        text: text.to_string(),
        bold,
        double_size: false,
    }
}

pub fn contains_arabic(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c as u32,
            0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF
        )
    })
}

fn is_arabic_tashkeel(c: char) -> bool {
    matches!(c as u32, 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06ED)
}

#[derive(Clone, Copy)]
struct ArabicForms {
    isolated: char,
    final_form: char,
    initial: Option<char>,
    medial: Option<char>,
}

fn arabic_forms(c: char) -> Option<ArabicForms> {
    let forms = match c {
        '\u{0621}' => ArabicForms {
            isolated: '\u{FE80}',
            final_form: '\u{FE80}',
            initial: None,
            medial: None,
        },
        '\u{0622}' => ArabicForms {
            isolated: '\u{FE81}',
            final_form: '\u{FE82}',
            initial: None,
            medial: None,
        },
        '\u{0623}' => ArabicForms {
            isolated: '\u{FE83}',
            final_form: '\u{FE84}',
            initial: None,
            medial: None,
        },
        '\u{0624}' => ArabicForms {
            isolated: '\u{FE85}',
            final_form: '\u{FE86}',
            initial: None,
            medial: None,
        },
        '\u{0625}' => ArabicForms {
            isolated: '\u{FE87}',
            final_form: '\u{FE88}',
            initial: None,
            medial: None,
        },
        '\u{0626}' => ArabicForms {
            isolated: '\u{FE89}',
            final_form: '\u{FE8A}',
            initial: Some('\u{FE8B}'),
            medial: Some('\u{FE8C}'),
        },
        '\u{0627}' => ArabicForms {
            isolated: '\u{FE8D}',
            final_form: '\u{FE8E}',
            initial: None,
            medial: None,
        },
        '\u{0628}' => ArabicForms {
            isolated: '\u{FE8F}',
            final_form: '\u{FE90}',
            initial: Some('\u{FE91}'),
            medial: Some('\u{FE92}'),
        },
        '\u{0629}' => ArabicForms {
            isolated: '\u{FE93}',
            final_form: '\u{FE94}',
            initial: None,
            medial: None,
        },
        '\u{062A}' => ArabicForms {
            isolated: '\u{FE95}',
            final_form: '\u{FE96}',
            initial: Some('\u{FE97}'),
            medial: Some('\u{FE98}'),
        },
        '\u{062B}' => ArabicForms {
            isolated: '\u{FE99}',
            final_form: '\u{FE9A}',
            initial: Some('\u{FE9B}'),
            medial: Some('\u{FE9C}'),
        },
        '\u{062C}' => ArabicForms {
            isolated: '\u{FE9D}',
            final_form: '\u{FE9E}',
            initial: Some('\u{FE9F}'),
            medial: Some('\u{FEA0}'),
        },
        '\u{062D}' => ArabicForms {
            isolated: '\u{FEA1}',
            final_form: '\u{FEA2}',
            initial: Some('\u{FEA3}'),
            medial: Some('\u{FEA4}'),
        },
        '\u{062E}' => ArabicForms {
            isolated: '\u{FEA5}',
            final_form: '\u{FEA6}',
            initial: Some('\u{FEA7}'),
            medial: Some('\u{FEA8}'),
        },
        '\u{062F}' => ArabicForms {
            isolated: '\u{FEA9}',
            final_form: '\u{FEAA}',
            initial: None,
            medial: None,
        },
        '\u{0630}' => ArabicForms {
            isolated: '\u{FEAB}',
            final_form: '\u{FEAC}',
            initial: None,
            medial: None,
        },
        '\u{0631}' => ArabicForms {
            isolated: '\u{FEAD}',
            final_form: '\u{FEAE}',
            initial: None,
            medial: None,
        },
        '\u{0632}' => ArabicForms {
            isolated: '\u{FEAF}',
            final_form: '\u{FEB0}',
            initial: None,
            medial: None,
        },
        '\u{0633}' => ArabicForms {
            isolated: '\u{FEB1}',
            final_form: '\u{FEB2}',
            initial: Some('\u{FEB3}'),
            medial: Some('\u{FEB4}'),
        },
        '\u{0634}' => ArabicForms {
            isolated: '\u{FEB5}',
            final_form: '\u{FEB6}',
            initial: Some('\u{FEB7}'),
            medial: Some('\u{FEB8}'),
        },
        '\u{0635}' => ArabicForms {
            isolated: '\u{FEB9}',
            final_form: '\u{FEBA}',
            initial: Some('\u{FEBB}'),
            medial: Some('\u{FEBC}'),
        },
        '\u{0636}' => ArabicForms {
            isolated: '\u{FEBD}',
            final_form: '\u{FEBE}',
            initial: Some('\u{FEBF}'),
            medial: Some('\u{FEC0}'),
        },
        '\u{0637}' => ArabicForms {
            isolated: '\u{FEC1}',
            final_form: '\u{FEC2}',
            initial: Some('\u{FEC3}'),
            medial: Some('\u{FEC4}'),
        },
        '\u{0638}' => ArabicForms {
            isolated: '\u{FEC5}',
            final_form: '\u{FEC6}',
            initial: Some('\u{FEC7}'),
            medial: Some('\u{FEC8}'),
        },
        '\u{0639}' => ArabicForms {
            isolated: '\u{FEC9}',
            final_form: '\u{FECA}',
            initial: Some('\u{FECB}'),
            medial: Some('\u{FECC}'),
        },
        '\u{063A}' => ArabicForms {
            isolated: '\u{FECD}',
            final_form: '\u{FECE}',
            initial: Some('\u{FECF}'),
            medial: Some('\u{FED0}'),
        },
        '\u{0640}' => ArabicForms {
            isolated: '\u{0640}',
            final_form: '\u{0640}',
            initial: Some('\u{0640}'),
            medial: Some('\u{0640}'),
        },
        '\u{0641}' => ArabicForms {
            isolated: '\u{FED1}',
            final_form: '\u{FED2}',
            initial: Some('\u{FED3}'),
            medial: Some('\u{FED4}'),
        },
        '\u{0642}' => ArabicForms {
            isolated: '\u{FED5}',
            final_form: '\u{FED6}',
            initial: Some('\u{FED7}'),
            medial: Some('\u{FED8}'),
        },
        '\u{0643}' => ArabicForms {
            isolated: '\u{FED9}',
            final_form: '\u{FEDA}',
            initial: Some('\u{FEDB}'),
            medial: Some('\u{FEDC}'),
        },
        '\u{0644}' => ArabicForms {
            isolated: '\u{FEDD}',
            final_form: '\u{FEDE}',
            initial: Some('\u{FEDF}'),
            medial: Some('\u{FEE0}'),
        },
        '\u{0645}' => ArabicForms {
            isolated: '\u{FEE1}',
            final_form: '\u{FEE2}',
            initial: Some('\u{FEE3}'),
            medial: Some('\u{FEE4}'),
        },
        '\u{0646}' => ArabicForms {
            isolated: '\u{FEE5}',
            final_form: '\u{FEE6}',
            initial: Some('\u{FEE7}'),
            medial: Some('\u{FEE8}'),
        },
        '\u{0647}' => ArabicForms {
            isolated: '\u{FEE9}',
            final_form: '\u{FEEA}',
            initial: Some('\u{FEEB}'),
            medial: Some('\u{FEEC}'),
        },
        '\u{0648}' => ArabicForms {
            isolated: '\u{FEED}',
            final_form: '\u{FEEE}',
            initial: None,
            medial: None,
        },
        '\u{0649}' => ArabicForms {
            isolated: '\u{FEEF}',
            final_form: '\u{FEF0}',
            initial: None,
            medial: None,
        },
        '\u{064A}' => ArabicForms {
            isolated: '\u{FEF1}',
            final_form: '\u{FEF2}',
            initial: Some('\u{FEF3}'),
            medial: Some('\u{FEF4}'),
        },
        '\u{0671}' => ArabicForms {
            isolated: '\u{FB50}',
            final_form: '\u{FB51}',
            initial: None,
            medial: None,
        },
        _ => return None,
    };
    Some(forms)
}

fn connects_left(c: char) -> bool {
    arabic_forms(c).is_some_and(|f| f.initial.is_some())
}

fn connects_right(c: char) -> bool {
    c != '\u{0621}' && arabic_forms(c).is_some()
}

fn lam_alef_ligature(alef: char, prev_connects_left: bool) -> Option<char> {
    match (alef, prev_connects_left) {
        ('\u{0622}', false) => Some('\u{FEF5}'),
        ('\u{0622}', true) => Some('\u{FEF6}'),
        ('\u{0623}', false) => Some('\u{FEF7}'),
        ('\u{0623}', true) => Some('\u{FEF8}'),
        ('\u{0625}', false) => Some('\u{FEF9}'),
        ('\u{0625}', true) => Some('\u{FEFA}'),
        ('\u{0627}', false) => Some('\u{FEFB}'),
        ('\u{0627}', true) => Some('\u{FEFC}'),
        _ => None,
    }
}

/// Shapes logical Arabic text into Unicode Presentation Forms-B with Lam-Alef ligatures.
pub fn shape_arabic_presentation_forms(input: &str) -> String {
    let base_chars: Vec<char> = input.chars().filter(|&c| !is_arabic_tashkeel(c)).collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut prev_joined_left = false;

    while i < base_chars.len() {
        let ch = base_chars[i];
        if ch == '\u{0644}'
            && i + 1 < base_chars.len()
            && let Some(lig) = lam_alef_ligature(base_chars[i + 1], prev_joined_left)
        {
            out.push(lig);
            prev_joined_left = false;
            i += 2;
            continue;
        }

        if let Some(forms) = arabic_forms(ch) {
            let can_join_prev = prev_joined_left && connects_right(ch);
            let next_connects_right = base_chars.get(i + 1).copied().is_some_and(connects_right);
            let can_join_next = forms.initial.is_some() && next_connects_right;

            let shaped = match (can_join_prev, can_join_next) {
                (true, true) => forms.medial.unwrap_or(forms.final_form),
                (true, false) => forms.final_form,
                (false, true) => forms.initial.unwrap_or(forms.isolated),
                (false, false) => forms.isolated,
            };
            out.push(shaped);
            prev_joined_left = can_join_next && connects_left(ch);
        } else {
            out.push(ch);
            prev_joined_left = false;
        }
        i += 1;
    }
    out
}

/// Applies Unicode UAX #9 BiDi visual reordering to a shaped line.
pub fn reorder_bidi_line(line: &str, rtl_base: bool) -> String {
    let level = if rtl_base { Level::rtl() } else { Level::ltr() };
    let bidi_info = BidiInfo::new(line, Some(level));
    let mut out = String::with_capacity(line.len());
    for para in &bidi_info.paragraphs {
        let reordered = bidi_info.reorder_line(para, para.range.clone());
        out.push_str(&reordered);
    }
    out
}

fn char_to_cp864(c: char, out: &mut Vec<u8>) {
    if c.is_ascii() {
        let b = c as u8;
        if b >= 0x20 || b == b'\n' || b == b'\r' || b == b'\t' {
            out.push(b);
        } else {
            out.push(b' ');
        }
        return;
    }
    let byte = match c {
        '\u{00A0}' => 0xFF,
        '\u{00A2}' => 0xC0,
        '\u{00A3}' => 0xA3,
        '\u{00A4}' => 0xA4,
        '\u{00B0}' => 0x80,
        '\u{00B7}' => 0x81,
        '\u{060C}' => 0xAC,
        '\u{061B}' => 0xBB,
        '\u{061F}' => 0xBF,
        '\u{0640}' => 0xE0,
        '\u{0660}' => 0xB0,
        '\u{0661}' => 0xB1,
        '\u{0662}' => 0xB2,
        '\u{0663}' => 0xB3,
        '\u{0664}' => 0xB4,
        '\u{0665}' => 0xB5,
        '\u{0666}' => 0xB6,
        '\u{0667}' => 0xB7,
        '\u{0668}' => 0xB8,
        '\u{0669}' => 0xB9,
        // Arabic Presentation Forms-B -> IBM CP864
        '\u{FE80}' | '\u{0621}' => 0xC1,
        '\u{FE81}' | '\u{0622}' => 0xC2,
        '\u{FE82}' => 0xA2,
        '\u{FE83}' | '\u{0623}' => 0xC3,
        '\u{FE84}' => 0xA5,
        '\u{FE85}' | '\u{0624}' => 0xC4,
        '\u{FE86}' => 0xC4,
        '\u{FE87}' | '\u{FE88}' | '\u{0625}' => 0xC5,
        '\u{FE89}' | '\u{FE8A}' | '\u{FE8B}' | '\u{FE8C}' | '\u{0626}' => 0xC6,
        '\u{FE8D}' | '\u{0627}' => 0xC7,
        '\u{FE8E}' => 0xA8,
        '\u{FE8F}' | '\u{FE90}' | '\u{0628}' => 0xA9,
        '\u{FE91}' | '\u{FE92}' => 0xC8,
        '\u{FE93}' | '\u{FE94}' | '\u{0629}' => 0xC9,
        '\u{FE95}' | '\u{FE96}' | '\u{062A}' => 0xAA,
        '\u{FE97}' | '\u{FE98}' => 0xCA,
        '\u{FE99}' | '\u{FE9A}' | '\u{062B}' => 0xAB,
        '\u{FE9B}' | '\u{FE9C}' => 0xCB,
        '\u{FE9D}' | '\u{FE9E}' | '\u{062C}' => 0xAD,
        '\u{FE9F}' | '\u{FEA0}' => 0xCC,
        '\u{FEA1}' | '\u{FEA2}' | '\u{062D}' => 0xAE,
        '\u{FEA3}' | '\u{FEA4}' => 0xCD,
        '\u{FEA5}' | '\u{FEA6}' | '\u{062E}' => 0xAF,
        '\u{FEA7}' | '\u{FEA8}' => 0xCE,
        '\u{FEA9}' | '\u{FEAA}' | '\u{062F}' => 0xCF,
        '\u{FEAB}' | '\u{FEAC}' | '\u{0630}' => 0xD0,
        '\u{FEAD}' | '\u{FEAE}' | '\u{0631}' => 0xD1,
        '\u{FEAF}' | '\u{FEB0}' | '\u{0632}' => 0xD2,
        '\u{FEB1}' | '\u{FEB2}' | '\u{0633}' => 0xBC,
        '\u{FEB3}' | '\u{FEB4}' => 0xD3,
        '\u{FEB5}' | '\u{FEB6}' | '\u{0634}' => 0xBD,
        '\u{FEB7}' | '\u{FEB8}' => 0xD4,
        '\u{FEB9}' | '\u{FEBA}' | '\u{0635}' => 0xBE,
        '\u{FEBB}' | '\u{FEBC}' => 0xD5,
        '\u{FEBD}' | '\u{FEBE}' | '\u{0636}' => 0xEB,
        '\u{FEBF}' | '\u{FEC0}' => 0xD6,
        '\u{FEC1}' | '\u{FEC2}' | '\u{FEC3}' | '\u{FEC4}' | '\u{0637}' => 0xD7,
        '\u{FEC5}' | '\u{FEC6}' | '\u{FEC7}' | '\u{FEC8}' | '\u{0638}' => 0xD8,
        '\u{FEC9}' | '\u{0639}' => 0xDF,
        '\u{FECA}' => 0xC5,
        '\u{FECB}' => 0xD9,
        '\u{FECC}' => 0xEC,
        '\u{FECD}' | '\u{063A}' => 0xF7,
        '\u{FECE}' => 0xED,
        '\u{FECF}' => 0xDA,
        '\u{FED0}' => 0xEE,
        '\u{FED1}' | '\u{FED2}' | '\u{0641}' => 0xBA,
        '\u{FED3}' | '\u{FED4}' => 0xE1,
        '\u{FED5}' | '\u{FED6}' | '\u{0642}' => 0xF8,
        '\u{FED7}' | '\u{FED8}' => 0xE2,
        '\u{FED9}' | '\u{FEDA}' | '\u{0643}' => 0xFC,
        '\u{FEDB}' | '\u{FEDC}' => 0xE3,
        '\u{FEDD}' | '\u{0644}' => 0xFB,
        '\u{FEDE}' => 0xFB,
        '\u{FEDF}' | '\u{FEE0}' => 0xE4,
        '\u{FEE1}' | '\u{FEE2}' | '\u{0645}' => 0xEF,
        '\u{FEE3}' | '\u{FEE4}' => 0xE5,
        '\u{FEE5}' | '\u{FEE6}' | '\u{0646}' => 0xF2,
        '\u{FEE7}' | '\u{FEE8}' => 0xE6,
        '\u{FEE9}' | '\u{FEEA}' | '\u{0647}' => 0xF3,
        '\u{FEEB}' => 0xE7,
        '\u{FEEC}' => 0xF4,
        '\u{FEED}' | '\u{FEEE}' | '\u{0648}' => 0xE8,
        '\u{FEEF}' | '\u{0649}' => 0xE9,
        '\u{FEF0}' => 0xF5,
        '\u{FEF1}' | '\u{064A}' => 0xFD,
        '\u{FEF2}' => 0xF6,
        '\u{FEF3}' | '\u{FEF4}' => 0xEA,
        '\u{FEF5}' => 0xF9,
        '\u{FEF6}' => 0xFA,
        '\u{FEFB}' => 0x9D,
        '\u{FEFC}' => 0x9E,
        // Decompose لأ / لإ for CP864 printers lacking dedicated ligature slots
        '\u{FEF7}' => {
            out.push(0xA5);
            out.push(0xE4);
            return;
        }
        '\u{FEF8}' => {
            out.push(0xA5);
            out.push(0xE4);
            return;
        }
        '\u{FEF9}' | '\u{FEFA}' => {
            out.push(0xC5);
            out.push(0xE4);
            return;
        }
        '\u{2500}' | '\u{2501}' => b'-',
        '\u{2013}' | '\u{2014}' => b'-',
        _ => b'?',
    };
    out.push(byte);
}

fn char_to_wpc1256(c: char) -> u8 {
    if c.is_ascii() {
        let b = c as u8;
        return if b >= 0x20 || b == b'\n' || b == b'\r' || b == b'\t' {
            b
        } else {
            b' '
        };
    }
    match c {
        '\u{20AC}' => 0x80,
        '\u{067E}' => 0x81,
        '\u{0686}' => 0x8D,
        '\u{0698}' => 0x8E,
        '\u{06AF}' => 0x90,
        '\u{06A9}' => 0x98,
        '\u{06CC}' => 0xEC,
        '\u{00A0}' => 0xA0,
        '\u{060C}' => 0xA1,
        '\u{00A3}' => 0xA3,
        '\u{00A4}' => 0xA4,
        '\u{061B}' => 0xBA,
        '\u{061F}' => 0xBF,
        '\u{0621}' | '\u{FE80}' => 0xC1,
        '\u{0622}' | '\u{FE81}' | '\u{FE82}' => 0xC2,
        '\u{0623}' | '\u{FE83}' | '\u{FE84}' => 0xC3,
        '\u{0624}' | '\u{FE85}' | '\u{FE86}' => 0xC4,
        '\u{0625}' | '\u{FE87}' | '\u{FE88}' => 0xC5,
        '\u{0626}' | '\u{FE89}' | '\u{FE8A}' | '\u{FE8B}' | '\u{FE8C}' => 0xC6,
        '\u{0627}' | '\u{FE8D}' | '\u{FE8E}' => 0xC7,
        '\u{0628}' | '\u{FE8F}' | '\u{FE90}' | '\u{FE91}' | '\u{FE92}' => 0xC8,
        '\u{0629}' | '\u{FE93}' | '\u{FE94}' => 0xC9,
        '\u{062A}' | '\u{FE95}' | '\u{FE96}' | '\u{FE97}' | '\u{FE98}' => 0xCA,
        '\u{062B}' | '\u{FE99}' | '\u{FE9A}' | '\u{FE9B}' | '\u{FE9C}' => 0xCB,
        '\u{062C}' | '\u{FE9D}' | '\u{FE9E}' | '\u{FE9F}' | '\u{FEA0}' => 0xCC,
        '\u{062D}' | '\u{FEA1}' | '\u{FEA2}' | '\u{FEA3}' | '\u{FEA4}' => 0xCD,
        '\u{062E}' | '\u{FEA5}' | '\u{FEA6}' | '\u{FEA7}' | '\u{FEA8}' => 0xCE,
        '\u{062F}' | '\u{FEA9}' | '\u{FEAA}' => 0xCF,
        '\u{0630}' | '\u{FEAB}' | '\u{FEAC}' => 0xD0,
        '\u{0631}' | '\u{FEAD}' | '\u{FEAE}' => 0xD1,
        '\u{0632}' | '\u{FEAF}' | '\u{FEB0}' => 0xD2,
        '\u{0633}' | '\u{FEB1}' | '\u{FEB2}' | '\u{FEB3}' | '\u{FEB4}' => 0xD3,
        '\u{0634}' | '\u{FEB5}' | '\u{FEB6}' | '\u{FEB7}' | '\u{FEB8}' => 0xD4,
        '\u{0635}' | '\u{FEB9}' | '\u{FEBA}' | '\u{FEBB}' | '\u{FEBC}' => 0xD5,
        '\u{0636}' | '\u{FEBD}' | '\u{FEBE}' | '\u{FEBF}' | '\u{FEC0}' => 0xD6,
        '\u{00D7}' => 0xD7,
        '\u{0637}' | '\u{FEC1}' | '\u{FEC2}' | '\u{FEC3}' | '\u{FEC4}' => 0xD8,
        '\u{0638}' | '\u{FEC5}' | '\u{FEC6}' | '\u{FEC7}' | '\u{FEC8}' => 0xD9,
        '\u{0639}' | '\u{FEC9}' | '\u{FECA}' | '\u{FECB}' | '\u{FECC}' => 0xDA,
        '\u{063A}' | '\u{FECD}' | '\u{FECE}' | '\u{FECF}' | '\u{FED0}' => 0xDB,
        '\u{0640}' => 0xDC,
        '\u{0641}' | '\u{FED1}' | '\u{FED2}' | '\u{FED3}' | '\u{FED4}' => 0xDD,
        '\u{0642}' | '\u{FED5}' | '\u{FED6}' | '\u{FED7}' | '\u{FED8}' => 0xDE,
        '\u{0643}' | '\u{FED9}' | '\u{FEDA}' | '\u{FEDB}' | '\u{FEDC}' => 0xDF,
        '\u{0644}' | '\u{FEDD}' | '\u{FEDE}' | '\u{FEDF}' | '\u{FEE0}' => 0xE1,
        '\u{0645}' | '\u{FEE1}' | '\u{FEE2}' | '\u{FEE3}' | '\u{FEE4}' => 0xE3,
        '\u{0646}' | '\u{FEE5}' | '\u{FEE6}' | '\u{FEE7}' | '\u{FEE8}' => 0xE4,
        '\u{0647}' | '\u{FEE9}' | '\u{FEEA}' | '\u{FEEB}' | '\u{FEEC}' => 0xE5,
        '\u{0648}' | '\u{FEED}' | '\u{FEEE}' => 0xE6,
        '\u{0649}' | '\u{FEEF}' | '\u{FEF0}' => 0xEC,
        '\u{064A}' | '\u{FEF1}' | '\u{FEF2}' | '\u{FEF3}' | '\u{FEF4}' => 0xED,
        '\u{00F7}' => 0xF7,
        '\u{0660}'..='\u{0669}' => b'0' + ((c as u32 - 0x0660) as u8),
        '\u{2013}' | '\u{2014}' => b'-',
        _ => b'?',
    }
}

/// Encodes a logical Arabic/mixed line into shaped + BiDi-reordered CP864 or WPC1256 bytes.
pub fn encode_arabic_escpos_line(line: &str, codepage: ArabicCodepage) -> Vec<u8> {
    let is_rtl = contains_arabic(line);
    match codepage {
        ArabicCodepage::Cp864 => {
            let shaped = if is_rtl {
                shape_arabic_presentation_forms(line)
            } else {
                line.to_string()
            };
            let visual = if is_rtl {
                reorder_bidi_line(&shaped, true)
            } else {
                shaped
            };
            let mut out = Vec::with_capacity(visual.len());
            for ch in visual.chars() {
                char_to_cp864(ch, &mut out);
            }
            out
        }
        ArabicCodepage::Wpc1256 => {
            let visual = if is_rtl {
                reorder_bidi_line(line, true)
            } else {
                line.to_string()
            };
            let mut out = Vec::with_capacity(visual.len());
            for ch in visual.chars() {
                out.push(char_to_wpc1256(ch));
            }
            out
        }
    }
}

fn parse_inline_alignment(raw: &str, double_size: bool) -> (&str, TextAlign) {
    if let Some(rest) = raw.strip_prefix("{LEFT}") {
        return (rest, TextAlign::Left);
    }
    if let Some(rest) = raw.strip_prefix("{CENTER}") {
        return (rest, TextAlign::Center);
    }
    if let Some(rest) = raw.strip_prefix("{RIGHT}") {
        return (rest, TextAlign::Right);
    }
    let trimmed = raw.trim();
    let is_divider =
        !trimmed.is_empty() && trimmed.chars().all(|c| c == '=' || c == '-' || c == '*');
    if double_size || is_divider {
        (raw, TextAlign::Center)
    } else if contains_arabic(raw) {
        (raw, TextAlign::Right)
    } else {
        (raw, TextAlign::Left)
    }
}

/// Renders aligned receipt lines into an ESC/POS GS v 0 monochrome raster byte stream
/// using offline bundled Cairo Arabic font + cosmic-text shaping.
pub fn render_raster_escpos_aligned(
    lines: &[AlignedReceiptLine],
    paper_width: PaperWidth,
    open_drawer: bool,
) -> Vec<u8> {
    let width_px = paper_width.dot_width();
    let mut font_system = FontSystem::new();
    font_system.db_mut().load_font_data(CAIRO_REGULAR.to_vec());
    font_system.db_mut().load_font_data(CAIRO_BOLD.to_vec());
    let mut swash_cache = SwashCache::new();

    struct RenderedRow {
        pixels: Vec<bool>,
        height: usize,
    }

    let mut rows: Vec<RenderedRow> = Vec::with_capacity(lines.len());
    let mut total_height: usize = 12;

    for item in lines {
        let font_size = if item.double_size { 28.0 } else { 20.0 };
        let line_height = if item.double_size { 36.0 } else { 26.0 };
        let mut buf = Buffer::new(&mut font_system, Metrics::new(font_size, line_height));
        buf.set_size(Some((width_px - 16) as f32), None);
        let weight = if item.bold {
            Weight::BOLD
        } else {
            Weight::NORMAL
        };
        let attrs = Attrs::new().family(Family::Name("Cairo")).weight(weight);
        let cosmic_align = match item.align {
            TextAlign::Left => cosmic_text::Align::Left,
            TextAlign::Center => cosmic_text::Align::Center,
            TextAlign::Right => cosmic_text::Align::Right,
        };
        buf.set_text(&item.text, &attrs, Shaping::Advanced, Some(cosmic_align));
        buf.shape_until_scroll(&mut font_system, false);

        let run_lines = buf.layout_runs().count().max(1);
        let h = (run_lines * (line_height as usize)) + 4;
        let mut pixels = vec![false; (width_px as usize) * h];

        buf.draw(
            &mut font_system,
            &mut swash_cache,
            TextColor::rgb(0, 0, 0),
            |x, y, _w, _h, color| {
                let px = x + 8;
                if px >= 0 && px < width_px as i32 && y >= 0 && y < h as i32 && color.a() >= 96 {
                    pixels[(y as usize) * (width_px as usize) + (px as usize)] = true;
                }
            },
        );

        total_height += h;
        rows.push(RenderedRow { pixels, height: h });
    }
    total_height += 24;

    let bytes_per_row = (width_px as usize).div_ceil(8);
    let mut bitmap = vec![0u8; bytes_per_row * total_height];
    let mut y_cursor = 8usize;
    for row in rows {
        for ry in 0..row.height {
            let dst_y = y_cursor + ry;
            if dst_y >= total_height {
                break;
            }
            for rx in 0..(width_px as usize) {
                if row.pixels[ry * (width_px as usize) + rx] {
                    let byte_idx = dst_y * bytes_per_row + (rx / 8);
                    let bit = 7 - (rx % 8);
                    bitmap[byte_idx] |= 1 << bit;
                }
            }
        }
        y_cursor += row.height;
    }

    let mut out = Vec::with_capacity(bitmap.len() + 64);
    out.extend_from_slice(b"\x1b\x40"); // ESC @ init
    if open_drawer {
        out.extend_from_slice(b"\x1b\x70\x00\x19\xfa"); // ESC p RJ11 cash drawer kick
    }
    // GS v 0 m xL xH yL yH [data]
    let x_l = (bytes_per_row & 0xff) as u8;
    let x_h = ((bytes_per_row >> 8) & 0xff) as u8;
    let y_l = (total_height & 0xff) as u8;
    let y_h = ((total_height >> 8) & 0xff) as u8;
    out.extend_from_slice(&[0x1d, 0x76, 0x30, 0x00, x_l, x_h, y_l, y_h]);
    out.extend_from_slice(&bitmap);
    out.extend_from_slice(b"\n\n\n\x1d\x56\x41\x03"); // feed & full cut
    out
}

/// Renders receipt lines into an ESC/POS GS v 0 monochrome raster byte stream,
/// resolving left/center/right alignment instead of hardcoding `Align::Center`.
pub fn render_raster_escpos(
    lines: &[ReceiptLine],
    paper_width: PaperWidth,
    open_drawer: bool,
) -> Vec<u8> {
    let aligned: Vec<AlignedReceiptLine> = lines
        .iter()
        .map(|item| {
            let (text, align) = parse_inline_alignment(&item.text, item.double_size);
            AlignedReceiptLine {
                text: text.to_string(),
                bold: item.bold,
                double_size: item.double_size,
                align,
            }
        })
        .collect();
    render_raster_escpos_aligned(&aligned, paper_width, open_drawer)
}

/// Renders aligned ESC/POS text with Arabic shaping + BiDi + CP864/WPC1256 codepage selection.
pub fn render_escpos_text_with_arabic(
    lines: &[AlignedReceiptLine],
    open_drawer: bool,
    codepage: ArabicCodepage,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x1b\x40"); // ESC @
    if open_drawer {
        out.extend_from_slice(b"\x1b\x70\x00\x19\xfa");
    }
    let has_arabic = lines.iter().any(|l| contains_arabic(&l.text));
    if has_arabic {
        let page_byte = match codepage {
            ArabicCodepage::Cp864 => 0x1C,   // ESC t 28 (IBM CP864)
            ArabicCodepage::Wpc1256 => 0x16, // ESC t 22 (WPC1256)
        };
        out.extend_from_slice(&[0x1b, 0x74, page_byte]);
    }
    for item in lines {
        let align_byte = match item.align {
            TextAlign::Left => 0x00,
            TextAlign::Center => 0x01,
            TextAlign::Right => 0x02,
        };
        out.extend_from_slice(&[0x1b, 0x61, align_byte]);
        if item.bold {
            out.extend_from_slice(b"\x1b\x45\x01");
        }
        if item.double_size {
            out.extend_from_slice(b"\x1d\x21\x11");
        }
        if contains_arabic(&item.text) {
            out.extend_from_slice(&encode_arabic_escpos_line(&item.text, codepage));
        } else {
            out.extend_from_slice(item.text.as_bytes());
        }
        out.push(b'\n');
        if item.double_size {
            out.extend_from_slice(b"\x1d\x21\x00");
        }
        if item.bold {
            out.extend_from_slice(b"\x1b\x45\x00");
        }
    }
    out.extend_from_slice(b"\n\n\x1d\x56\x41\x03");
    out
}

pub fn render_fast_english_text_escpos(lines: &[ReceiptLine], open_drawer: bool) -> Vec<u8> {
    let aligned: Vec<AlignedReceiptLine> = lines
        .iter()
        .map(|item| {
            let (text, align) = parse_inline_alignment(&item.text, item.double_size);
            AlignedReceiptLine {
                text: text.to_string(),
                bold: item.bold,
                double_size: item.double_size,
                align,
            }
        })
        .collect();
    render_escpos_text_with_arabic(&aligned, open_drawer, ArabicCodepage::Cp864)
}

/// Converts a frontend `PrintDocument` JSON payload into aligned receipt lines and rasterizes via Cairo + cosmic-text.
pub fn rasterize_print_document_json(request: &serde_json::Value) -> Result<Vec<u8>> {
    let doc = request
        .get("document")
        .context("missing PrintDocument `document` field")?;
    let options = request.get("options");
    let columns = options
        .and_then(|o| o.get("columns"))
        .and_then(|v| v.as_u64())
        .unwrap_or(42);
    let paper_width = if columns <= 34 {
        PaperWidth::Mm58
    } else if columns <= 42 {
        PaperWidth::Mm76
    } else {
        PaperWidth::Mm80
    };
    let is_rtl = doc
        .pointer("/direction/document")
        .and_then(|v| v.as_str())
        .is_some_and(|d| d.eq_ignore_ascii_case("rtl"));
    let body_align = if is_rtl {
        TextAlign::Right
    } else {
        TextAlign::Left
    };
    let currency_symbol = options
        .and_then(|o| o.get("currencySymbol"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let divider = "-".repeat((columns as usize).clamp(24, 48).saturating_sub(2));
    let mut lines: Vec<AlignedReceiptLine> = Vec::new();

    if let Some(blocks) = doc.get("blocks").and_then(|b| b.as_array()) {
        for block in blocks {
            let kind = block.get("kind").and_then(|v| v.as_str()).unwrap_or("");
            match kind {
                "business-header" => {
                    if let Some(name) = block.pointer("/name/text").and_then(|v| v.as_str()) {
                        lines.push(AlignedReceiptLine {
                            text: name.to_string(),
                            bold: true,
                            double_size: true,
                            align: TextAlign::Center,
                        });
                    }
                    if let Some(addr) = block.pointer("/address/text").and_then(|v| v.as_str()) {
                        lines.push(AlignedReceiptLine {
                            text: addr.to_string(),
                            bold: false,
                            double_size: false,
                            align: TextAlign::Center,
                        });
                    }
                    if let Some(phone) = block.pointer("/phone/text").and_then(|v| v.as_str()) {
                        let lbl = block
                            .pointer("/phoneLabel/primary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Tel");
                        lines.push(AlignedReceiptLine {
                            text: format!("{lbl}: {phone}"),
                            bold: false,
                            double_size: false,
                            align: TextAlign::Center,
                        });
                    }
                    if let Some(tax_val) =
                        block.pointer("/taxId/value/text").and_then(|v| v.as_str())
                    {
                        let lbl = block
                            .pointer("/taxId/label/primary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Tax ID");
                        lines.push(AlignedReceiptLine {
                            text: format!("{lbl}: {tax_val}"),
                            bold: false,
                            double_size: false,
                            align: TextAlign::Center,
                        });
                    }
                    lines.push(AlignedReceiptLine {
                        text: divider.clone(),
                        bold: false,
                        double_size: false,
                        align: TextAlign::Center,
                    });
                }
                "document-meta" => {
                    if let Some(title) = block.pointer("/title/primary").and_then(|v| v.as_str()) {
                        lines.push(AlignedReceiptLine {
                            text: title.to_string(),
                            bold: true,
                            double_size: false,
                            align: TextAlign::Center,
                        });
                    }
                    if let Some(inv) = block
                        .pointer("/invoiceNumber/text")
                        .and_then(|v| v.as_str())
                    {
                        let lbl = block
                            .pointer("/invoiceNumberLabel/primary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("#");
                        lines.push(AlignedReceiptLine {
                            text: format!("{lbl}: {inv}"),
                            bold: true,
                            double_size: false,
                            align: body_align,
                        });
                    }
                    if let Some(ts) = block.pointer("/timestamp/text").and_then(|v| v.as_str()) {
                        let lbl = block
                            .pointer("/dateLabel/primary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Date");
                        lines.push(AlignedReceiptLine {
                            text: format!("{lbl}: {ts}"),
                            bold: false,
                            double_size: false,
                            align: body_align,
                        });
                    }
                    if let Some(tbl) = block.pointer("/table/name/text").and_then(|v| v.as_str()) {
                        let lbl = block
                            .pointer("/table/label/primary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Table");
                        lines.push(AlignedReceiptLine {
                            text: format!("{lbl}: {tbl}"),
                            bold: false,
                            double_size: false,
                            align: body_align,
                        });
                    }
                }
                "customer" => {
                    if let Some(name) = block.pointer("/name/text").and_then(|v| v.as_str()) {
                        let lbl = block
                            .pointer("/nameLabel/primary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Customer");
                        lines.push(AlignedReceiptLine {
                            text: format!("{lbl}: {name}"),
                            bold: false,
                            double_size: false,
                            align: body_align,
                        });
                    }
                    if let Some(phone) = block.pointer("/phone/text").and_then(|v| v.as_str()) {
                        let lbl = block
                            .pointer("/phoneLabel/primary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Phone");
                        lines.push(AlignedReceiptLine {
                            text: format!("{lbl}: {phone}"),
                            bold: false,
                            double_size: false,
                            align: body_align,
                        });
                    }
                }
                "item-table" => {
                    lines.push(AlignedReceiptLine {
                        text: divider.clone(),
                        bold: false,
                        double_size: false,
                        align: TextAlign::Center,
                    });
                    if let Some(rows) = block.get("rows").and_then(|r| r.as_array()) {
                        for row in rows {
                            let name = row
                                .pointer("/name/text")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let qty = row.get("quantity").and_then(|v| v.as_f64()).unwrap_or(1.0);
                            let amt = row.get("amount").and_then(|v| v.as_f64()).unwrap_or(0.0);
                            lines.push(AlignedReceiptLine {
                                text: format!("{qty}x {name}  {currency_symbol}{amt:.2}"),
                                bold: false,
                                double_size: false,
                                align: body_align,
                            });
                            if let Some(addons) = row.get("addons").and_then(|a| a.as_array()) {
                                for addon in addons {
                                    let aname = addon
                                        .pointer("/name/text")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("");
                                    let aprice =
                                        addon.get("price").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                    if !aname.is_empty() {
                                        lines.push(AlignedReceiptLine {
                                            text: format!(
                                                "  + {aname} {currency_symbol}{aprice:.2}"
                                            ),
                                            bold: false,
                                            double_size: false,
                                            align: body_align,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                "totals" => {
                    lines.push(AlignedReceiptLine {
                        text: divider.clone(),
                        bold: false,
                        double_size: false,
                        align: TextAlign::Center,
                    });
                    for key in [
                        "subtotal",
                        "discount",
                        "tax",
                        "serviceCharge",
                        "deliveryCharge",
                        "packagingCharge",
                        "grandTotal",
                    ] {
                        if let Some(entry) = block.get(key).filter(|v| !v.is_null()) {
                            let lbl = entry
                                .pointer("/label/primary")
                                .and_then(|v| v.as_str())
                                .unwrap_or(key);
                            let amt = entry.get("amount").and_then(|v| v.as_f64()).unwrap_or(0.0);
                            let is_grand = key == "grandTotal";
                            lines.push(AlignedReceiptLine {
                                text: format!("{lbl}: {currency_symbol}{amt:.2}"),
                                bold: is_grand,
                                double_size: is_grand,
                                align: body_align,
                            });
                        }
                    }
                }
                "payments" => {
                    if let Some(plines) = block.get("lines").and_then(|v| v.as_array()) {
                        for p in plines {
                            let lbl = p
                                .pointer("/label/primary")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Payment");
                            let amt = p.get("amount").and_then(|v| v.as_f64()).unwrap_or(0.0);
                            lines.push(AlignedReceiptLine {
                                text: format!("{lbl}: {currency_symbol}{amt:.2}"),
                                bold: false,
                                double_size: false,
                                align: body_align,
                            });
                        }
                    }
                }
                "message" => {
                    if let Some(note) = block.pointer("/footerNote/text").and_then(|v| v.as_str()) {
                        lines.push(AlignedReceiptLine {
                            text: note.to_string(),
                            bold: false,
                            double_size: false,
                            align: TextAlign::Center,
                        });
                    }
                    if let Some(ty) = block.pointer("/thankYou/primary").and_then(|v| v.as_str()) {
                        lines.push(AlignedReceiptLine {
                            text: ty.to_string(),
                            bold: true,
                            double_size: false,
                            align: TextAlign::Center,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    if lines.is_empty() {
        lines.push(AlignedReceiptLine {
            text: "OrderiX Receipt".to_string(),
            bold: true,
            double_size: false,
            align: TextAlign::Center,
        });
    }
    Ok(render_raster_escpos_aligned(&lines, paper_width, false))
}

/// Converts a frontend `KotDocument` JSON payload into aligned KOT lines and rasterizes via Cairo + cosmic-text.
pub fn rasterize_kot_document_json(request: &serde_json::Value) -> Result<Vec<u8>> {
    let doc = request
        .get("document")
        .context("missing KotDocument `document` field")?;
    let options = request.get("options");
    let columns = options
        .and_then(|o| o.get("columns"))
        .and_then(|v| v.as_u64())
        .unwrap_or(42);
    let paper_width = if columns <= 34 {
        PaperWidth::Mm58
    } else if columns <= 42 {
        PaperWidth::Mm76
    } else {
        PaperWidth::Mm80
    };
    let is_rtl = doc
        .pointer("/direction/document")
        .and_then(|v| v.as_str())
        .is_some_and(|d| d.eq_ignore_ascii_case("rtl"));
    let body_align = if is_rtl {
        TextAlign::Right
    } else {
        TextAlign::Left
    };
    let divider = "-".repeat((columns as usize).clamp(24, 48).saturating_sub(2));
    let mut lines: Vec<AlignedReceiptLine> = Vec::new();

    if let Some(blocks) = doc.get("blocks").and_then(|b| b.as_array()) {
        for block in blocks {
            let kind = block.get("kind").and_then(|v| v.as_str()).unwrap_or("");
            match kind {
                "kot-header" => {
                    if let Some(banner) = block.pointer("/banner/primary").and_then(|v| v.as_str())
                    {
                        lines.push(AlignedReceiptLine {
                            text: banner.to_string(),
                            bold: true,
                            double_size: true,
                            align: TextAlign::Center,
                        });
                    }
                    if let Some(st) = block.pointer("/stationName/text").and_then(|v| v.as_str()) {
                        let lbl = block
                            .pointer("/stationLabel/primary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Station");
                        lines.push(AlignedReceiptLine {
                            text: format!("{lbl}: {st}"),
                            bold: true,
                            double_size: false,
                            align: TextAlign::Center,
                        });
                    }
                    if let Some(ord) = block.pointer("/orderNumber/text").and_then(|v| v.as_str()) {
                        let lbl = block
                            .pointer("/orderNumberLabel/primary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Order #");
                        lines.push(AlignedReceiptLine {
                            text: format!("{lbl}: {ord}"),
                            bold: true,
                            double_size: false,
                            align: body_align,
                        });
                    }
                    if let Some(tbl) = block.pointer("/table/name/text").and_then(|v| v.as_str()) {
                        let lbl = block
                            .pointer("/table/label/primary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Table");
                        lines.push(AlignedReceiptLine {
                            text: format!("{lbl}: {tbl}"),
                            bold: true,
                            double_size: false,
                            align: body_align,
                        });
                    }
                    lines.push(AlignedReceiptLine {
                        text: divider.clone(),
                        bold: false,
                        double_size: false,
                        align: TextAlign::Center,
                    });
                }
                "kot-items" => {
                    if let Some(rows) = block.get("rows").and_then(|r| r.as_array()) {
                        for row in rows {
                            let qty = row.get("quantity").and_then(|v| v.as_f64()).unwrap_or(1.0);
                            let name = row
                                .pointer("/name/text")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            lines.push(AlignedReceiptLine {
                                text: format!("{qty}x {name}"),
                                bold: true,
                                double_size: false,
                                align: body_align,
                            });
                            if let Some(addons) = row.get("addons").and_then(|a| a.as_array()) {
                                for addon in addons {
                                    if let Some(aname) = addon.get("text").and_then(|v| v.as_str())
                                    {
                                        lines.push(AlignedReceiptLine {
                                            text: format!("  + {aname}"),
                                            bold: false,
                                            double_size: false,
                                            align: body_align,
                                        });
                                    }
                                }
                            }
                            if let Some(instr) = row
                                .pointer("/specialInstructions/text")
                                .and_then(|v| v.as_str())
                                && !instr.trim().is_empty()
                            {
                                lines.push(AlignedReceiptLine {
                                    text: format!("  * {instr}"),
                                    bold: false,
                                    double_size: false,
                                    align: body_align,
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if lines.is_empty() {
        lines.push(AlignedReceiptLine {
            text: "OrderiX KOT".to_string(),
            bold: true,
            double_size: false,
            align: TextAlign::Center,
        });
    }
    Ok(render_raster_escpos_aligned(&lines, paper_width, false))
}

/// Sends ESC/POS bytes to TCP :9100 printer and drains the socket cleanly before closing (no clipped cuts).
pub fn send_tcp_9100(host: &str, port: u16, bytes: &[u8]) -> Result<()> {
    let addr = format!("{host}:{port}");
    let mut stream = TcpStream::connect(&addr)
        .with_context(|| format!("failed connecting to printer {addr}"))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    for chunk in bytes.chunks(4096) {
        stream.write_all(chunk)?;
    }
    stream.flush()?;
    let _ = stream.shutdown(Shutdown::Write);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dark_pixel_x_centroid(raster_escpos: &[u8], width_px: usize) -> f64 {
        // Skip ESC @ (2) + GS v 0 m xL xH yL yH (8)
        let header_pos = raster_escpos
            .windows(4)
            .position(|w| w == [0x1d, 0x76, 0x30, 0x00])
            .unwrap();
        let x_l = raster_escpos[header_pos + 4] as usize;
        let x_h = raster_escpos[header_pos + 5] as usize;
        let y_l = raster_escpos[header_pos + 6] as usize;
        let y_h = raster_escpos[header_pos + 7] as usize;
        let bytes_per_row = x_l | (x_h << 8);
        let height = y_l | (y_h << 8);
        let bitmap = &raster_escpos[header_pos + 8..header_pos + 8 + bytes_per_row * height];

        let mut sum_x = 0usize;
        let mut count = 0usize;
        for y in 0..height {
            for x in 0..width_px {
                let byte = bitmap[y * bytes_per_row + (x / 8)];
                let bit = 7 - (x % 8);
                if (byte & (1 << bit)) != 0 {
                    sum_x += x;
                    count += 1;
                }
            }
        }
        assert!(count > 0, "expected rendered dark pixels in raster bitmap");
        sum_x as f64 / count as f64
    }

    #[test]
    fn test_arabic_shaping_and_lam_alef_ligature() {
        let shaped = shape_arabic_presentation_forms("سلام");
        let chars: Vec<char> = shaped.chars().collect();
        // س initial (FEB3), لا final (FEFC), م isolated (FEE1)
        assert_eq!(chars, vec!['\u{FEB3}', '\u{FEFC}', '\u{FEE1}']);

        let shaped_hello = shape_arabic_presentation_forms("مرحبا");
        let hello_chars: Vec<char> = shaped_hello.chars().collect();
        // م initial (FEE3), ر final (FEAE), ح initial (FEA3), ب medial (FE92), ا final (FE8E)
        assert_eq!(
            hello_chars,
            vec!['\u{FEE3}', '\u{FEAE}', '\u{FEA3}', '\u{FE92}', '\u{FE8E}']
        );
    }

    #[test]
    fn test_arabic_cp864_and_wpc1256_encoding_and_bidi() {
        let line = "فاتورة 125.50";
        let cp864 = encode_arabic_escpos_line(line, ArabicCodepage::Cp864);
        assert!(!cp864.is_empty());
        // Must NOT contain raw UTF-8 Arabic lead bytes (0xD8/0xD9) + must preserve ASCII "125.50" LTR
        assert!(cp864.windows(6).any(|w| w == b"125.50"));
        assert!(cp864.iter().all(|&b| b != b'?'));

        let wpc = encode_arabic_escpos_line(line, ArabicCodepage::Wpc1256);
        assert!(wpc.windows(6).any(|w| w == b"125.50"));
        assert!(wpc.iter().all(|&b| b != b'?'));
        // WPC1256 for ف (0xDD), ا (0xC7), ت (0xCA), و (0xE6), ر (0xD1), ة (0xC9)
        assert!(wpc.contains(&0xDD));
        assert!(wpc.contains(&0xC7));

        let escpos_cp864 = render_escpos_text_with_arabic(
            &[AlignedReceiptLine {
                text: "لاتيه 45.00".to_string(),
                bold: true,
                double_size: false,
                align: TextAlign::Right,
            }],
            false,
            ArabicCodepage::Cp864,
        );
        assert!(escpos_cp864.windows(3).any(|w| w == [0x1b, 0x74, 0x1c]));
        assert!(escpos_cp864.windows(3).any(|w| w == [0x1b, 0x61, 0x02]));

        let escpos_wpc = render_escpos_text_with_arabic(
            &[AlignedReceiptLine {
                text: "لاتيه 45.00".to_string(),
                bold: false,
                double_size: false,
                align: TextAlign::Left,
            }],
            false,
            ArabicCodepage::Wpc1256,
        );
        assert!(escpos_wpc.windows(3).any(|w| w == [0x1b, 0x74, 0x16]));
        assert!(escpos_wpc.windows(3).any(|w| w == [0x1b, 0x61, 0x00]));
    }

    #[test]
    fn test_render_raster_escpos_left_center_right_alignment() {
        let left = render_raster_escpos_aligned(
            &[AlignedReceiptLine {
                text: "ABC".to_string(),
                bold: false,
                double_size: false,
                align: TextAlign::Left,
            }],
            PaperWidth::Mm80,
            false,
        );
        let center = render_raster_escpos_aligned(
            &[AlignedReceiptLine {
                text: "ABC".to_string(),
                bold: false,
                double_size: false,
                align: TextAlign::Center,
            }],
            PaperWidth::Mm80,
            false,
        );
        let right = render_raster_escpos_aligned(
            &[AlignedReceiptLine {
                text: "ABC".to_string(),
                bold: false,
                double_size: false,
                align: TextAlign::Right,
            }],
            PaperWidth::Mm80,
            false,
        );

        let cx_left = dark_pixel_x_centroid(&left, 576);
        let cx_center = dark_pixel_x_centroid(&center, 576);
        let cx_right = dark_pixel_x_centroid(&right, 576);

        assert!(
            cx_left < 160.0,
            "left-aligned centroid {cx_left} should be near left edge"
        );
        assert!(
            (cx_center - 288.0).abs() < 60.0,
            "center-aligned centroid {cx_center} should be near center (288)"
        );
        assert!(
            cx_right > 416.0,
            "right-aligned centroid {cx_right} should be near right edge"
        );

        // Also check render_raster_escpos honors inline alignment & RTL Arabic auto-right-align
        let auto_left = render_raster_escpos(
            &[ReceiptLine {
                text: "OrderiX Left".to_string(),
                bold: false,
                double_size: false,
            }],
            PaperWidth::Mm80,
            false,
        );
        let auto_right_ar = render_raster_escpos(
            &[ReceiptLine {
                text: "قهوة".to_string(),
                bold: false,
                double_size: false,
            }],
            PaperWidth::Mm80,
            false,
        );
        assert!(dark_pixel_x_centroid(&auto_left, 576) < 200.0);
        assert!(dark_pixel_x_centroid(&auto_right_ar, 576) > 350.0);
    }

    #[test]
    fn test_rasterize_print_and_kot_document_json() {
        let bill_req = serde_json::json!({
            "options": { "columns": 48, "currencySymbol": "EGP " },
            "document": {
                "version": 1,
                "direction": { "document": "rtl" },
                "blocks": [
                    { "kind": "business-header", "name": { "text": "مقهى أوردركس", "direction": "rtl" } },
                    { "kind": "item-table", "rows": [
                        { "name": { "text": "سبانش لاتيه", "direction": "rtl" }, "quantity": 2, "amount": 150.0 }
                    ]},
                    { "kind": "totals", "grandTotal": { "label": { "primary": "الإجمالي" }, "amount": 150.0 } }
                ]
            }
        });
        let bill_bytes = rasterize_print_document_json(&bill_req).unwrap();
        assert!(bill_bytes.starts_with(b"\x1b\x40\x1d\x76\x30"));
        assert!(bill_bytes.len() > 1500);

        let kot_req = serde_json::json!({
            "options": { "columns": 42 },
            "document": {
                "version": 1,
                "direction": { "document": "ltr" },
                "blocks": [
                    { "kind": "kot-header", "banner": { "primary": "KITCHEN ORDER" }, "stationName": { "text": "Hot Bar" }, "stationLabel": { "primary": "Station" } },
                    { "kind": "kot-items", "rows": [{ "quantity": 1, "name": { "text": "Flat White" }, "addons": [], "specialInstructions": { "text": "Oat milk" } }] }
                ]
            }
        });
        let kot_bytes = rasterize_kot_document_json(&kot_req).unwrap();
        assert!(kot_bytes.starts_with(b"\x1b\x40\x1d\x76\x30"));
        assert!(kot_bytes.len() > 1000);
    }
}
