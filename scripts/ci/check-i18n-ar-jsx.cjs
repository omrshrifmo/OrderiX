#!/usr/bin/env node
/**
 * CI Guard: Arabic Locale Parity, English-Fallback Allow-list, & Hardcoded JSX Check
 * Enforces W5 i18n/RTL invariants across ar.json and W5 localized components.
 */
const fs = require('fs');
const path = require('path');
const ts = require('typescript');

const ROOT = path.resolve(__dirname, '../..');

function flattenMessages(obj, prefix = '') {
  const out = {};
  for (const [k, v] of Object.entries(obj)) {
    const key = prefix ? `${prefix}.${k}` : k;
    if (v && typeof v === 'object' && !Array.isArray(v)) {
      Object.assign(out, flattenMessages(v, key));
    } else {
      out[key] = String(v);
    }
  }
  return out;
}

const AR_INTENTIONAL_IDENTICAL = new Set([
  'common.appTitle',
  'common.brandName',
  'common.logoAlt',
  'auth.emailPlaceholder',
  'dashboard.exportCsv',
  'dashboard.ticketMethodCount',
  'finance.referencePlaceholder',
  'kds.emptyColumn',
  'nav.kds',
  'pos.addonPrice',
  'pos.loadingEllipsis',
  'pos.tagCount',
  'pos.taxLine',
  'printTest.escpos',
  'print.hsn',
  'print.zReport.paymentCount',
  'products.addonSelectionRange',
  'products.saleUnitCl',
  'products.saleUnitG',
  'products.saleUnitL',
  'serverApp.emailPlaceholder',
  'settings.apiKeyInputPlaceholder',
  'settings.connectionUsb',
  'settings.paymentMethodUpi',
  'settings.instagramPlaceholder',
  'settings.ipAddressPlaceholder',
  'settings.kds',
  'settings.portPlaceholder',
  'settings.registrationEmailPlaceholder',
  'settings.registrationLastError',
  'settings.revflo',
  'settings.tabOrderflow',
  'setup.finedineLabel',
  'setup.ownerEmailPlaceholder',
  'setup.qsrLabel',
  'tax.auditCreateOverride',
  'tax.auditUpdateOverride',
  'update.downloadingBadge',
  'whatsapp.connect.pairingPhonePlaceholder',
]);

// Files fully migrated to next-intl useTranslations() in W5.
const W5_LOCALIZED_TSX_FILES = [
  'frontend/src/app/(dashboard)/kds/page.tsx',
  'frontend/src/app/kds-standalone/page.tsx',
  'frontend/src/app/server-standalone/page.tsx',
  'frontend/src/app/customer-display/page.tsx',
  'frontend/src/app/pay-at-table/page.tsx',
  'frontend/src/app/kiosk/page.tsx',
  'frontend/src/app/(dashboard)/finance-pulse/page.tsx',
  'frontend/src/app/(dashboard)/finance/page.tsx',
  'frontend/src/components/settings/ReceiptBrandingSettings.tsx',
  'frontend/src/components/dashboard/CashDrawerMovementModal.tsx',
  'frontend/src/components/layout/HardwareLicenseGate.tsx',
  'frontend/src/components/layout/LicenseBadge.tsx',
  'frontend/src/components/layout/LicenseRenewalBanner.tsx',
  'frontend/src/app/(dashboard)/error.tsx',
  'frontend/src/app/(dashboard)/owner-pulse/page.tsx',
  'frontend/src/app/(dashboard)/call-center/page.tsx',
  'frontend/src/app/(dashboard)/cash-closures/page.tsx',
  'frontend/src/app/(dashboard)/migration/page.tsx',
  'frontend/src/app/auth/login/page.tsx',
  'frontend/src/components/layout/LanguageQuickSwitch.tsx',
];

// Technical literals, brand names, sample receipt preview data, and format patterns allowed in JSX.
const ALLOWED_JSX_LITERALS = new Set([
  'OrderiX',
  'OrderiX OS',
  'OrderiX KDS',
  'OrderiX POS',
  'KDS',
  'POS',
  'USB',
  'CSV',
  'PDF',
  'SKU',
  'IP',
  'URL',
  'EN',
  'AR',
  'PIN',
  'P&L',
  'COGS',
  'COD',
  'BOM',
  'Z-Report',
  'X-Report',
  'YYYY-MM',
  '192.168.1.100',
  '192.168.1.50',
  '127.0.0.1',
  'INV-2026-001',
  '0.00',
  '100%',
  '#108',
  '#ORD-108',
  '12:35 PM',
  '12:35',
  '123',
  '055 123 4567',
  'owner@store.com',
  'you@business.com',
  'forever.flokey, 1y.flokey, 6m.flokey, 3m.flokey, 1m.flokey, 1w.flokey, 3d.flokey, 24h.flokey',
  'Caramel Macchiato Large',
  'شاي كرك بالحليب / Karak',
  'NON-FINANCIAL DOCUMENT · NO CASH DRAWER PULSE',
  'TOTAL ITEMS: 4',
  'SUBTOTAL: 64.00',
  '[ KITCHEN ORDER TICKET · NON-FINANCIAL ]',
  '1 × 24.50',
  '2 × 8.00',
  '32px × 32px',
  'QR: orderix://pay-at-table/',
  'YYYY-MM',
  'OrderiX POS ·',
  'Hash:',
  'ID:',
  'SHA-256:',
  'Store Logo',
  'Arabic',
  'العربية',
  'English',
  'LTR / EN',
  'RTL / AR',
]);

function normalizeText(raw) {
  return raw.replace(/\s+/g, ' ').trim();
}

function isDisallowedLiteral(text) {
  const s = normalizeText(text).replace(/&[a-z]+;/gi, '').trim();
  if (!s || ALLOWED_JSX_LITERALS.has(s)) return false;
  if (!/[A-Za-z]{2,}/.test(s)) return false;
  // Exclude pure CSS/code/punctuation tokens or single technical unit abbreviations like "(4px)" / "px"
  if (/^\(?[0-9.]*(mm|px|em|rem|ms|s|%|x)\)?$/i.test(s)) return false;
  if (/^v?\d+(\.\d+)+/.test(s)) return false;
  return true;
}

const failures = [];

// 1. Check AR locale parity, English-identical allow-list, and Western digits.
const enPath = path.join(ROOT, 'frontend/src/lib/i18n/messages/en.json');
const arPath = path.join(ROOT, 'frontend/src/lib/i18n/messages/ar.json');
const enFlat = flattenMessages(JSON.parse(fs.readFileSync(enPath, 'utf8')));
const arFlat = flattenMessages(JSON.parse(fs.readFileSync(arPath, 'utf8')));

for (const k of Object.keys(enFlat)) {
  if (!(k in arFlat)) {
    failures.push(`ar.json missing key: ${k}`);
    continue;
  }
  if (arFlat[k] === enFlat[k] && !AR_INTENTIONAL_IDENTICAL.has(k)) {
    failures.push(`ar.json untranslated (AR == EN) key not in allow-list: ${k}`);
  }
  if (/[٠-٩]/.test(arFlat[k])) {
    failures.push(`ar.json contains Eastern Arabic digits [٠-٩]: ${k}`);
  }
}
for (const k of Object.keys(arFlat)) {
  if (!(k in enFlat)) {
    failures.push(`ar.json extra key absent from en.json: ${k}`);
  }
}

// 2. AST scan across W5 localized TSX files for legacy useAppLanguage/tr, Eastern digits, & hardcoded English JSX strings.
for (const relPath of W5_LOCALIZED_TSX_FILES) {
  const fullPath = path.join(ROOT, relPath);
  if (!fs.existsSync(fullPath)) {
    failures.push(`Expected W5 localized file missing: ${relPath}`);
    continue;
  }
  const sourceText = fs.readFileSync(fullPath, 'utf8');
  if (/[٠-٩]/.test(sourceText)) {
    failures.push(`${relPath}: contains Eastern Arabic digits [٠-٩]`);
  }
  const sf = ts.createSourceFile(relPath, sourceText, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);

  function visit(node) {
    if (ts.isCallExpression(node) && ts.isIdentifier(node.expression)) {
      const fnName = node.expression.text;
      if (fnName === 'useAppLanguage' || fnName === 'tr') {
        const { line } = sf.getLineAndCharacterOfPosition(node.getStart(sf));
        failures.push(`${relPath}:${line + 1}: legacy ${fnName}() call must use useTranslations()`);
      }
    }
    if (ts.isJsxText(node)) {
      const text = node.getText(sf);
      if (isDisallowedLiteral(text)) {
        const { line } = sf.getLineAndCharacterOfPosition(node.getStart(sf));
        failures.push(`${relPath}:${line + 1}: hardcoded JSX text "${normalizeText(text)}"`);
      }
    }
    if (ts.isJsxAttribute(node) && node.initializer && ts.isStringLiteral(node.initializer)) {
      const attrName = node.name.getText(sf);
      if (attrName === 'placeholder' || attrName === 'title' || attrName === 'aria-label') {
        const val = node.initializer.text;
        if (isDisallowedLiteral(val)) {
          const { line } = sf.getLineAndCharacterOfPosition(node.getStart(sf));
          failures.push(`${relPath}:${line + 1}: hardcoded JSX ${attrName}="${normalizeText(val)}"`);
        }
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(sf);
}

if (failures.length > 0) {
  console.error(`\n[check-i18n-ar-jsx] FAILED (${failures.length} issue(s)):`);
  for (const err of failures.slice(0, 100)) {
    console.error(`  - ${err}`);
  }
  process.exit(1);
}

console.log(
  `[check-i18n-ar-jsx] OK (${Object.keys(arFlat).length} AR keys parity verified, ${AR_INTENTIONAL_IDENTICAL.size} intentional AR==EN, ${W5_LOCALIZED_TSX_FILES.length} W5 TSX files clean).`,
);
