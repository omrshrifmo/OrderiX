/**
 * Minimal zero-dependency PDF 1.4 generator for thermal/office batch invoices and X/Z reports.
 * Emits valid single- or multi-page %PDF-1.4 documents using standard Type1 Helvetica.
 *
 * Helvetica is WinAnsi-only, so Arabic text cannot be embedded without a
 * font subset. Instead of '?'-mangling every Arabic glyph, Arabic runs are
 * transliterated to a readable Latin form (e.g. قهوة -> qahwa) so exported
 * PDFs stay legible; thermal receipt printing is unaffected (ESC/POS path).
 */
const ARABIC_TRANSLITERATION: Record<string, string> = {
  'ا': 'a', 'آ': 'a', 'أ': 'a', 'إ': 'i', 'ب': 'b', 'ت': 't', 'ث': 'th',
  'ج': 'j', 'ح': 'h', 'خ': 'kh', 'د': 'd', 'ذ': 'dh', 'ر': 'r', 'ز': 'z',
  'س': 's', 'ش': 'sh', 'ص': 's', 'ض': 'd', 'ط': 't', 'ظ': 'z', 'ع': 'a',
  'غ': 'gh', 'ف': 'f', 'ق': 'q', 'ك': 'k', 'ل': 'l', 'م': 'm', 'ن': 'n',
  'ه': 'h', 'و': 'w', 'ي': 'y', 'ى': 'a', 'ة': 'a', 'ؤ': 'w', 'ئ': 'y',
  'ء': "'", 'ـ': '', 'ّ': '', 'َ': 'a', 'ِ': 'i', 'ُ': 'u', 'ْ': '', 'ً': '', 'ٍ': '', 'ٌ': '',
};
function transliterateArabic(input: string): string {
  return [...input].map((c) => ARABIC_TRANSLITERATION[c] ?? c).join('');
}

function escapePdfText(input: string): string {
  return transliterateArabic(String(input ?? ''))
    .replace(/[^\x20-\x7E]/g, '?')
    .replace(/\\/g, '\\\\')
    .replace(/\(/g, '\\(')
    .replace(/\)/g, '\\)');
}

export interface PdfPageInput {
  title: string;
  lines: string[];
}

export function buildSimplePdf(pages: PdfPageInput[]): Buffer {
  const normalizedPages = pages.length > 0 ? pages : [{ title: 'Empty Report', lines: [] }];
  const objects: string[] = [];

  // 1: Catalog, 2: Pages, 3: Font (Helvetica), 4: FontBold (Helvetica-Bold)
  objects.push('1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n');
  const pageObjectIds: number[] = [];
  const nextObjStart = 5;
  for (let i = 0; i < normalizedPages.length; i++) {
    pageObjectIds.push(nextObjStart + i * 2);
  }
  objects.push(
    `2 0 obj\n<< /Type /Pages /Kids [${pageObjectIds.map((id) => `${id} 0 R`).join(' ')}] /Count ${pageObjectIds.length} >>\nendobj\n`,
  );
  objects.push(
    '3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n',
  );
  objects.push(
    '4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>\nendobj\n',
  );

  for (let i = 0; i < normalizedPages.length; i++) {
    const pageId = nextObjStart + i * 2;
    const contentId = pageId + 1;
    const page = normalizedPages[i];

    const streamLines: string[] = ['BT', '/F2 14 Tf', '50 760 Td', `(${escapePdfText(page.title)}) Tj`, '/F1 10 Tf', '0 -24 Td'];
    for (const line of page.lines.slice(0, 48)) {
      streamLines.push(`(${escapePdfText(line)}) Tj`);
      streamLines.push('0 -14 Td');
    }
    streamLines.push('ET');
    const stream = streamLines.join('\n');

    objects.push(
      `${pageId} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents ${contentId} 0 R >>\nendobj\n`,
    );
    objects.push(
      `${contentId} 0 obj\n<< /Length ${Buffer.byteLength(stream, 'utf8')} >>\nstream\n${stream}\nendstream\nendobj\n`,
    );
  }

  let body = '%PDF-1.4\n';
  const offsets: number[] = [0];
  for (const obj of objects) {
    offsets.push(Buffer.byteLength(body, 'utf8'));
    body += obj;
  }

  const xrefStart = Buffer.byteLength(body, 'utf8');
  let xref = `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (let i = 1; i <= objects.length; i++) {
    xref += `${String(offsets[i]).padStart(10, '0')} 00000 n \n`;
  }
  const trailer = `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xrefStart}\n%%EOF\n`;
  return Buffer.from(body + xref + trailer, 'utf8');
}
