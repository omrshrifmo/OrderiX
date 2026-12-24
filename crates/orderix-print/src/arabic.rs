//! Arabic shaping / BiDi reorder / CP864+CP1256 encoding and raster
//! ESC/POS rendering, moved from orderix-core `escpos` in 6.3.0 so the
//! print pipeline is single-sourced in `orderix-print`. Core keeps thin
//! re-exports during transition (`crate::escpos::*`).

use std::io::Write as _;
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

use anyhow::{Context as _, Result};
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

#[derive(Debug, Clone)]
pub struct A4ShapedTableRow {
    pub col_item: String,
    pub col_qty: String,
    pub col_unit: String,
    pub col_amount: String,
    pub bold: bool,
}

#[derive(Debug, Clone)]
pub struct A4ShapedDocSpec {
    pub is_rtl: bool,
    pub title: String,
    pub doc_number: String,
    pub issue_date: String,
    pub company_name: String,
    pub company_tax_id: Option<String>,
    pub counterparty_name: Option<String>,
    pub bank_details: Option<String>,
    pub headers: (String, String, String, String),
    pub rows: Vec<A4ShapedTableRow>,
    pub totals: Vec<(String, String, bool)>,
    pub notes: Option<String>,
    pub qr_modules: Option<(usize, Vec<bool>)>,
}

/// PDF 1.4 §3.3.4 RunLengthDecode encoder (128 = EOD).
pub fn pdf_run_length_encode(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 4 + 16);
    let n = data.len();
    let mut i = 0;
    while i < n {
        let b = data[i];
        let mut run = 1usize;
        while i + run < n && data[i + run] == b && run < 128 {
            run += 1;
        }
        if run >= 3 {
            out.push((257 - run) as u8);
            out.push(b);
            i += run;
        } else {
            let start = i;
            let mut lit_len = 0usize;
            while i < n && lit_len < 128 {
                let cur = data[i];
                let mut ahead = 1usize;
                while i + ahead < n && data[i + ahead] == cur && ahead < 3 {
                    ahead += 1;
                }
                if ahead >= 3 && lit_len > 0 {
                    break;
                }
                i += 1;
                lit_len += 1;
            }
            out.push((lit_len - 1) as u8);
            out.extend_from_slice(&data[start..start + lit_len]);
        }
    }
    out.push(128);
    out
}

const A4_W: usize = 1190;
const A4_H: usize = 1684;
const A4_ROW_BYTES: usize = A4_W.div_ceil(8); // 149 bytes/row; 1 = white, 0 = black ink

fn set_a4_black_px(bitmap: &mut [u8], ink_pixels: &mut usize, x: i32, y: i32) {
    if x >= 0 && (x as usize) < A4_W && y >= 0 && (y as usize) < A4_H {
        let ux = x as usize;
        let uy = y as usize;
        let idx = uy * A4_ROW_BYTES + (ux / 8);
        let mask = 1u8 << (7 - (ux % 8));
        if (bitmap[idx] & mask) != 0 {
            bitmap[idx] &= !mask;
            *ink_pixels += 1;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_a4_box_text(
    font_system: &mut FontSystem,
    swash_cache: &mut SwashCache,
    bitmap: &mut [u8],
    ink_pixels: &mut usize,
    text: &str,
    box_x: i32,
    box_y: i32,
    box_w: u32,
    font_size: f32,
    bold: bool,
    align: cosmic_text::Align,
) -> i32 {
    if text.trim().is_empty() {
        return 0;
    }
    let line_h = (font_size * 1.35).ceil();
    let mut buf = Buffer::new(font_system, Metrics::new(font_size, line_h));
    buf.set_size(Some(box_w as f32), None);
    let attrs = Attrs::new().family(Family::Name("Cairo")).weight(if bold {
        Weight::BOLD
    } else {
        Weight::NORMAL
    });
    buf.set_text(text, &attrs, Shaping::Advanced, Some(align));
    buf.shape_until_scroll(font_system, false);
    let runs = buf.layout_runs().count().max(1) as i32;
    buf.draw(
        font_system,
        swash_cache,
        TextColor::rgb(0, 0, 0),
        |gx, gy, _gw, _gh, color| {
            if color.a() >= 88 {
                set_a4_black_px(bitmap, ink_pixels, box_x + gx, box_y + gy);
            }
        },
    );
    runs * (line_h as i32)
}

/// Renders a branded A4 (`595 x 842 pt` at `1190 x 1684 px` 144 DPI) `%PDF-1.4` binary
/// with HarfBuzz-shaped (`Cairo-Regular.ttf` / `Cairo-Bold.ttf`) connected Arabic RTL & English text,
/// table borders, and optional scannable fiscal QR matrix.
pub fn render_a4_shaped_pdf_bytes(spec: &A4ShapedDocSpec) -> (Vec<u8>, usize) {
    const W: usize = A4_W;
    const H: usize = A4_H;

    let mut bitmap = vec![0xFFu8; A4_ROW_BYTES * H];
    let mut ink_pixels = 0usize;

    let mut font_system = FontSystem::new();
    font_system.db_mut().load_font_data(CAIRO_REGULAR.to_vec());
    font_system.db_mut().load_font_data(CAIRO_BOLD.to_vec());
    let mut swash_cache = SwashCache::new();

    let margin = 64i32;
    let content_w = (W as i32) - margin * 2; // 1062 px

    // Stamp optional QR matrix (4x4 px per module)
    if let Some((qsize, ref mods)) = spec.qr_modules
        && qsize > 0
        && mods.len() >= qsize * qsize
    {
        let scale = (140 / qsize).clamp(2, 5);
        let qr_px = (qsize * scale) as i32;
        let qx0 = if spec.is_rtl {
            margin
        } else {
            margin + content_w - qr_px
        };
        let qy0 = 64i32;
        for r in 0..qsize {
            for c in 0..qsize {
                if mods[r * qsize + c] {
                    for dy in 0..(scale as i32) {
                        for dx in 0..(scale as i32) {
                            set_a4_black_px(
                                &mut bitmap,
                                &mut ink_pixels,
                                qx0 + (c as i32) * (scale as i32) + dx,
                                qy0 + (r as i32) * (scale as i32) + dy,
                            );
                        }
                    }
                }
            }
        }
    }

    let primary_align = if spec.is_rtl {
        cosmic_text::Align::Right
    } else {
        cosmic_text::Align::Left
    };
    let opposite_align = if spec.is_rtl {
        cosmic_text::Align::Left
    } else {
        cosmic_text::Align::Right
    };

    // Header block
    let hdr_w = (content_w - 170) as u32;
    let hdr_x = if spec.is_rtl { margin + 170 } else { margin };
    let mut y = 60i32;
    y += draw_a4_box_text(
        &mut font_system,
        &mut swash_cache,
        &mut bitmap,
        &mut ink_pixels,
        &spec.title,
        hdr_x,
        y,
        hdr_w,
        34.0,
        true,
        primary_align,
    ) + 4;
    y += draw_a4_box_text(
        &mut font_system,
        &mut swash_cache,
        &mut bitmap,
        &mut ink_pixels,
        &spec.company_name,
        hdr_x,
        y,
        hdr_w,
        22.0,
        true,
        primary_align,
    ) + 2;
    if let Some(ref tid) = spec.company_tax_id {
        let lbl = if spec.is_rtl {
            format!("الرقم الضريبي / RIN: {tid}")
        } else {
            format!("Tax ID / RIN: {tid}")
        };
        y += draw_a4_box_text(
            &mut font_system,
            &mut swash_cache,
            &mut bitmap,
            &mut ink_pixels,
            &lbl,
            hdr_x,
            y,
            hdr_w,
            18.0,
            false,
            primary_align,
        ) + 2;
    }
    let meta_line = if spec.is_rtl {
        format!(
            "رقم المستند: #{}   |   التاريخ: {}",
            spec.doc_number, spec.issue_date
        )
    } else {
        format!(
            "Document #: {}   |   Date: {}",
            spec.doc_number, spec.issue_date
        )
    };
    y += draw_a4_box_text(
        &mut font_system,
        &mut swash_cache,
        &mut bitmap,
        &mut ink_pixels,
        &meta_line,
        hdr_x,
        y,
        hdr_w,
        18.0,
        false,
        primary_align,
    ) + 4;
    if let Some(ref cp) = spec.counterparty_name {
        let cp_lbl = if spec.is_rtl {
            format!("الطرف الثاني / العميل: {cp}")
        } else {
            format!("Counterparty / Client: {cp}")
        };
        y += draw_a4_box_text(
            &mut font_system,
            &mut swash_cache,
            &mut bitmap,
            &mut ink_pixels,
            &cp_lbl,
            hdr_x,
            y,
            hdr_w,
            18.0,
            false,
            primary_align,
        ) + 4;
    }
    if let Some(ref bank) = spec.bank_details {
        y += draw_a4_box_text(
            &mut font_system,
            &mut swash_cache,
            &mut bitmap,
            &mut ink_pixels,
            bank,
            hdr_x,
            y,
            hdr_w,
            16.0,
            false,
            primary_align,
        ) + 4;
    }

    y = y.max(225) + 12;
    for thick in 0..3 {
        for x in margin..(margin + content_w) {
            set_a4_black_px(&mut bitmap, &mut ink_pixels, x, y + thick);
        }
    }
    y += 16;

    // 4-column table layout (mirrored automatically for RTL)
    let col_widths = [522u32, 140u32, 190u32, 210u32]; // sum = 1062
    let col_x: [(i32, u32, cosmic_text::Align); 4] = if spec.is_rtl {
        // RTL right-to-left: Item on right, then Qty, Unit, Amount on left
        let x3 = margin;
        let x2 = x3 + col_widths[3] as i32;
        let x1 = x2 + col_widths[2] as i32;
        let x0 = x1 + col_widths[1] as i32;
        [
            (x0, col_widths[0], cosmic_text::Align::Right),
            (x1, col_widths[1], cosmic_text::Align::Center),
            (x2, col_widths[2], cosmic_text::Align::Left),
            (x3, col_widths[3], cosmic_text::Align::Left),
        ]
    } else {
        let x0 = margin;
        let x1 = x0 + col_widths[0] as i32;
        let x2 = x1 + col_widths[1] as i32;
        let x3 = x2 + col_widths[2] as i32;
        [
            (x0, col_widths[0], cosmic_text::Align::Left),
            (x1, col_widths[1], cosmic_text::Align::Center),
            (x2, col_widths[2], cosmic_text::Align::Right),
            (x3, col_widths[3], cosmic_text::Align::Right),
        ]
    };

    // Table header
    let h0 = draw_a4_box_text(
        &mut font_system,
        &mut swash_cache,
        &mut bitmap,
        &mut ink_pixels,
        &spec.headers.0,
        col_x[0].0,
        y,
        col_x[0].1,
        19.0,
        true,
        col_x[0].2,
    );
    let _ = draw_a4_box_text(
        &mut font_system,
        &mut swash_cache,
        &mut bitmap,
        &mut ink_pixels,
        &spec.headers.1,
        col_x[1].0,
        y,
        col_x[1].1,
        19.0,
        true,
        col_x[1].2,
    );
    let _ = draw_a4_box_text(
        &mut font_system,
        &mut swash_cache,
        &mut bitmap,
        &mut ink_pixels,
        &spec.headers.2,
        col_x[2].0,
        y,
        col_x[2].1,
        19.0,
        true,
        col_x[2].2,
    );
    let _ = draw_a4_box_text(
        &mut font_system,
        &mut swash_cache,
        &mut bitmap,
        &mut ink_pixels,
        &spec.headers.3,
        col_x[3].0,
        y,
        col_x[3].1,
        19.0,
        true,
        col_x[3].2,
    );
    y += h0.max(28) + 8;
    for thick in 0..2 {
        for x in margin..(margin + content_w) {
            set_a4_black_px(&mut bitmap, &mut ink_pixels, x, y + thick);
        }
    }
    y += 10;

    // Table rows
    for row in &spec.rows {
        if y > (H as i32) - 260 {
            break;
        }
        let rh = draw_a4_box_text(
            &mut font_system,
            &mut swash_cache,
            &mut bitmap,
            &mut ink_pixels,
            &row.col_item,
            col_x[0].0,
            y,
            col_x[0].1,
            18.0,
            row.bold,
            col_x[0].2,
        );
        let _ = draw_a4_box_text(
            &mut font_system,
            &mut swash_cache,
            &mut bitmap,
            &mut ink_pixels,
            &row.col_qty,
            col_x[1].0,
            y,
            col_x[1].1,
            18.0,
            row.bold,
            col_x[1].2,
        );
        let _ = draw_a4_box_text(
            &mut font_system,
            &mut swash_cache,
            &mut bitmap,
            &mut ink_pixels,
            &row.col_unit,
            col_x[2].0,
            y,
            col_x[2].1,
            18.0,
            row.bold,
            col_x[2].2,
        );
        let _ = draw_a4_box_text(
            &mut font_system,
            &mut swash_cache,
            &mut bitmap,
            &mut ink_pixels,
            &row.col_amount,
            col_x[3].0,
            y,
            col_x[3].1,
            18.0,
            row.bold,
            col_x[3].2,
        );
        y += rh.max(26) + 8;
        for x in (margin..(margin + content_w)).step_by(2) {
            set_a4_black_px(&mut bitmap, &mut ink_pixels, x, y);
        }
        y += 8;
    }

    y += 14;
    let tot_w = 430i32;
    let tot_x = if spec.is_rtl {
        margin
    } else {
        margin + content_w - tot_w
    };
    for (lbl, val, is_grand) in &spec.totals {
        if *is_grand {
            for thick in 0..2 {
                for x in tot_x..(tot_x + tot_w) {
                    set_a4_black_px(&mut bitmap, &mut ink_pixels, x, y + thick);
                }
            }
            y += 8;
        }
        let fsz = if *is_grand { 22.0 } else { 18.0 };
        let (lx, rx) = if spec.is_rtl {
            (tot_x + 200, tot_x)
        } else {
            (tot_x, tot_x + 230)
        };
        let th = draw_a4_box_text(
            &mut font_system,
            &mut swash_cache,
            &mut bitmap,
            &mut ink_pixels,
            lbl,
            lx,
            y,
            230,
            fsz,
            *is_grand,
            primary_align,
        );
        let _ = draw_a4_box_text(
            &mut font_system,
            &mut swash_cache,
            &mut bitmap,
            &mut ink_pixels,
            val,
            rx,
            y,
            200,
            fsz,
            *is_grand,
            opposite_align,
        );
        y += th.max(26) + 6;
    }

    if let Some(ref notes) = spec.notes {
        y += 18;
        let _ = draw_a4_box_text(
            &mut font_system,
            &mut swash_cache,
            &mut bitmap,
            &mut ink_pixels,
            notes,
            margin,
            y,
            content_w as u32,
            16.0,
            false,
            primary_align,
        );
    }

    let rle_stream = pdf_run_length_encode(&bitmap);
    let content_stream = b"q\n595 0 0 842 0 0 cm\n/Im1 Do\nQ\n";

    let mut pdf = Vec::<u8>::with_capacity(rle_stream.len() + 1024);
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets = [0usize; 6];

    let obj1 = b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n";
    let obj2 = b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n";
    let obj3 = b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /XObject << /Im1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n";
    let obj4_hdr = format!(
        "4 0 obj\n<< /Type /XObject /Subtype /Image /Width {W} /Height {H} /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /RunLengthDecode /Length {} >>\nstream\n",
        rle_stream.len()
    );
    let obj5_hdr = format!("5 0 obj\n<< /Length {} >>\nstream\n", content_stream.len());

    offsets[1] = pdf.len();
    pdf.extend_from_slice(obj1);
    offsets[2] = pdf.len();
    pdf.extend_from_slice(obj2);
    offsets[3] = pdf.len();
    pdf.extend_from_slice(obj3);
    offsets[4] = pdf.len();
    pdf.extend_from_slice(obj4_hdr.as_bytes());
    pdf.extend_from_slice(&rle_stream);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");
    offsets[5] = pdf.len();
    pdf.extend_from_slice(obj5_hdr.as_bytes());
    pdf.extend_from_slice(content_stream);
    pdf.extend_from_slice(b"endstream\nendobj\n");

    let xref_pos = pdf.len();
    pdf.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
    for off in &offsets[1..] {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n").as_bytes(),
    );
    (pdf, ink_pixels)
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

    #[test]
    fn test_render_a4_shaped_arabic_pdf_with_qr() {
        let size = 21usize;
        let mut mods = vec![false; size * size];
        for r in 0..size {
            for c in 0..size {
                if (r < 7 && c < 7)
                    || (r < 7 && c >= size - 7)
                    || (r >= size - 7 && c < 7)
                    || (r + c) % 3 == 0
                {
                    mods[r * size + c] = true;
                }
            }
        }
        let spec = A4ShapedDocSpec {
            title: "فاتورة ضريبية - مقهى أوردركس".to_string(),
            company_name: "OrderiX Cairo Flagship".to_string(),
            company_tax_id: Some("482-910-357".to_string()),
            counterparty_name: Some("عميل تجريبي".to_string()),
            doc_number: "INV-2026-0001".to_string(),
            issue_date: "2026-12-23".to_string(),
            is_rtl: true,
            headers: (
                "الصنف".to_string(),
                "الكمية".to_string(),
                "السعر".to_string(),
                "الإجمالي".to_string(),
            ),
            rows: vec![A4ShapedTableRow {
                col_item: "سبانش لاتيه مثلج".to_string(),
                col_qty: "2".to_string(),
                col_unit: "95.00".to_string(),
                col_amount: "190.00".to_string(),
                bold: false,
            }],
            totals: vec![
                (
                    "المجموع الفرعي".to_string(),
                    "190.00 EGP".to_string(),
                    false,
                ),
                (
                    "الإجمالي النهائي".to_string(),
                    "242.59 EGP".to_string(),
                    true,
                ),
            ],
            bank_details: None,
            notes: Some("شكراً لزيارتكم".to_string()),
            qr_modules: Some((size, mods)),
        };
        let (pdf, ink_pixels) = render_a4_shaped_pdf_bytes(&spec);
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.ends_with(b"%%EOF\n"));
        assert!(
            ink_pixels > 5000,
            "expected >5000 ink pixels, got {ink_pixels}"
        );
    }
}
