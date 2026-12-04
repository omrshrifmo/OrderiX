use std::io::Write;
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

use anyhow::{Context, Result};
use cosmic_text::{
    Attrs, Buffer, Color as TextColor, Family, FontSystem, Metrics, Shaping, SwashCache, Weight,
};
use serde::{Deserialize, Serialize};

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

/// Renders centered receipt lines into an ESC/POS GS v 0 monochrome raster byte stream
/// using offline bundled Cairo Arabic font + cosmic-text shaping.
pub fn render_raster_escpos(
    lines: &[ReceiptLine],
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
        buf.set_text(
            &item.text,
            &attrs,
            Shaping::Advanced,
            Some(cosmic_text::Align::Center),
        );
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

pub fn render_fast_english_text_escpos(lines: &[ReceiptLine], open_drawer: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x1b\x40");
    if open_drawer {
        out.extend_from_slice(b"\x1b\x70\x00\x19\xfa");
    }
    for item in lines {
        out.extend_from_slice(b"\x1b\x61\x01"); // center
        if item.bold {
            out.extend_from_slice(b"\x1b\x45\x01");
        }
        if item.double_size {
            out.extend_from_slice(b"\x1d\x21\x11");
        }
        out.extend_from_slice(item.text.as_bytes());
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
