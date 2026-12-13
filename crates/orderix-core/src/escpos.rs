//! Z-report column builders (core domain) + transition re-exports of the
//! Arabic/raster print engine now single-sourced in `orderix-print`.

use serde::{Deserialize, Serialize};

pub use orderix_print::arabic::{
    AlignedReceiptLine, ArabicCodepage, PaperWidth, ReceiptLine, TextAlign, contains_arabic,
    encode_arabic_escpos_line, rasterize_kot_document_json, rasterize_print_document_json,
    render_escpos_text_with_arabic, render_fast_english_text_escpos, render_raster_escpos,
    render_raster_escpos_aligned, reorder_bidi_line, send_tcp_9100,
    shape_arabic_presentation_forms,
};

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

fn line(text: &str, bold: bool) -> ReceiptLine {
    ReceiptLine {
        text: text.to_string(),
        bold,
        double_size: false,
    }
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
