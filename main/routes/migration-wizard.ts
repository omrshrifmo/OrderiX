import { Router, Request, Response } from 'express';
import { randomUUID } from 'crypto';
import { getDatabase } from '../db';
import { requirePermission } from '../services/authorization';

const router = Router();

const VALID_SOURCES = new Set([
  'odoo',
  'quickbooks',
  'quick_books',
  'zoho',
  'foodics',
  'loyverse',
  'daftra',
  'excel_utf8_bom',
  'excel',
  'csv',
]);

function normalizeLocalizedNumber(raw: string): string {
  return raw
    .trim()
    .replace(/[٠-٩]/g, (d) => String(d.charCodeAt(0) - 0x0660))
    .replace(/[۰-۹]/g, (d) => String(d.charCodeAt(0) - 0x06f0))
    .replace(/٫/g, '.')
    .replace(/[٬,]/g, '');
}

function splitCsvLine(line: string): string[] {
  const fields: string[] = [];
  let cur = '';
  let inQuotes = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (ch === '"') {
      if (inQuotes && line[i + 1] === '"') {
        cur += '"';
        i++;
      } else {
        inQuotes = !inQuotes;
      }
    } else if (ch === ',' && !inQuotes) {
      fields.push(cur.trim());
      cur = '';
    } else {
      cur += ch;
    }
  }
  fields.push(cur.trim());
  return fields;
}

function parseRows(rawPayload: string): Array<Record<string, unknown>> {
  const trimmed = rawPayload.replace(/^\uFEFF/, '').trim();
  if (!trimmed) return [];
  if (trimmed.startsWith('[')) {
    const arr = JSON.parse(trimmed);
    if (!Array.isArray(arr)) throw new Error('Expected JSON array payload');
    return arr.filter((r) => r && typeof r === 'object') as Array<Record<string, unknown>>;
  }
  const lines = trimmed
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  if (lines.length < 2) return [];
  const headers = splitCsvLine(lines[0]).map((h) => h.toLowerCase());
  return lines.slice(1).map((line) => {
    const cols = splitCsvLine(line);
    const obj: Record<string, unknown> = {};
    headers.forEach((h, idx) => {
      obj[h] = cols[idx] ?? '';
    });
    return obj;
  });
}

function pickStr(obj: Record<string, unknown>, keys: string[]): string {
  for (const k of keys) {
    const v = obj[k];
    if (v !== undefined && v !== null && String(v).trim() !== '') {
      return String(v).trim();
    }
  }
  return '';
}

function pickNum(obj: Record<string, unknown>, keys: string[], fallback = 0): number {
  const s = pickStr(obj, keys);
  if (!s) return fallback;
  const n = Number(normalizeLocalizedNumber(s));
  if (!Number.isFinite(n)) throw new Error(`Invalid numeric value: ${s}`);
  return n;
}

function ensureMigrationTables(db: ReturnType<typeof getDatabase>): void {
  db.exec(`
    CREATE TABLE IF NOT EXISTS migration_import_batches (
      batch_id TEXT PRIMARY KEY,
      source TEXT NOT NULL,
      kind TEXT NOT NULL,
      status TEXT NOT NULL DEFAULT 'committed',
      inserted_records_json TEXT NOT NULL,
      row_count INTEGER NOT NULL DEFAULT 0,
      created_at_ms INTEGER NOT NULL,
      rolled_back_at_ms INTEGER
    );
    CREATE TABLE IF NOT EXISTS accounts (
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
      je_id INTEGER NOT NULL REFERENCES journal_entries(je_id),
      account_id TEXT NOT NULL REFERENCES accounts(account_id),
      debit_minor INTEGER NOT NULL DEFAULT 0,
      credit_minor INTEGER NOT NULL DEFAULT 0,
      partner_id TEXT
    );
  `);
}

interface RollbackRef {
  table: string;
  pk_col: string;
  pk_val: string;
}

router.post('/import', requirePermission('settings.manage'), (req: Request, res: Response) => {
  try {
    const source = String(req.body?.source || 'excel_utf8_bom').toLowerCase();
    const kind = String(req.body?.kind || 'catalog').toLowerCase();
    const payload = String(req.body?.payload || '');
    const dryRun = Boolean(req.body?.dry_run ?? true);

    if (!VALID_SOURCES.has(source)) {
      return res.status(400).json({ error: `Unsupported migration source: ${source}` });
    }

    const db = getDatabase();
    ensureMigrationTables(db);
    const rows = parseRows(payload);
    const errors: string[] = [];
    const preview: Array<Record<string, unknown>> = [];
    let skippedRows = 0;

    if (kind === 'catalog') {
      rows.forEach((row, idx) => {
        const name = pickStr(row, ['name', 'Name', 'item_name', 'product_name', 'الاسم']);
        if (!name) {
          skippedRows++;
          errors.push(`row ${idx + 1}: missing item name`);
          return;
        }
        const price = pickNum(row, ['price', 'UnitPrice', 'rate', 'list_price', 'السعر'], 0);
        const cost = pickNum(row, ['cost', 'PurchaseCost', 'standard_price', 'التكلفة'], 0);
        const stock = pickNum(row, ['stock', 'qty', 'QtyOnHand', 'quantity', 'الكمية'], 0);
        const sku = pickStr(row, ['sku', 'Sku', 'default_code', 'code']) || `${source.toUpperCase()}-${idx + 1}`;
        const category = pickStr(row, ['category', 'Type', 'categ_id', 'التصنيف']) || 'General';
        preview.push({ sku, name, category, price, cost, stock });
      });
    } else if (kind === 'recipes' || kind === 'bom') {
      rows.forEach((row, idx) => {
        const productSku = pickStr(row, ['product_sku', 'product_code', 'sku', 'product', 'product_name']);
        const ingredientName = pickStr(row, ['ingredient_name', 'ingredient', 'component_name', 'material', 'item']);
        const qty = pickNum(row, ['quantity', 'net_quantity', 'qty'], 0);
        if (!productSku || !ingredientName || qty <= 0) {
          skippedRows++;
          errors.push(`row ${idx + 1}: product_sku, ingredient_name, and quantity > 0 are required`);
          return;
        }
        const prod = db.prepare('SELECT id FROM products WHERE sku = ? OR name = ? LIMIT 1').get(productSku, productSku) as { id: string } | undefined;
        if (!prod) {
          skippedRows++;
          errors.push(`row ${idx + 1}: product '${productSku}' not found in catalog`);
          return;
        }
        preview.push({
          product_id: prod.id,
          product_sku: productSku,
          ingredient_name: ingredientName,
          ingredient_sku: pickStr(row, ['ingredient_sku', 'component_sku']) || `ING-${ingredientName.toUpperCase().replace(/\s+/g, '-')}`,
          unit: pickStr(row, ['unit', 'uom']) || 'g',
          net_quantity: qty,
          waste_pct: Math.max(0, Math.min(99, pickNum(row, ['waste_pct', 'waste'], 0))),
          yield_portions: Math.max(0.01, pickNum(row, ['yield_portions', 'yield'], 1)),
        });
      });
    } else if (kind === 'customers') {
      rows.forEach((row, idx) => {
        const name = pickStr(row, ['name', 'customer_name', 'full_name', 'الاسم']);
        if (!name) {
          skippedRows++;
          errors.push(`row ${idx + 1}: missing customer name`);
          return;
        }
        const phone = pickStr(row, ['phone', 'mobile', 'phone_number', 'الهاتف']) || null;
        preview.push({
          name,
          phone,
          email: pickStr(row, ['email', 'mail']) || null,
          loyalty_points: Math.max(0, Math.floor(pickNum(row, ['loyalty_points', 'points'], 0))),
          wallet_balance: Math.max(0, pickNum(row, ['wallet_balance', 'balance'], 0)),
          tier: (pickStr(row, ['tier', 'loyalty_tier']) || 'bronze').toLowerCase(),
        });
      });
    } else if (kind === 'suppliers') {
      rows.forEach((row, idx) => {
        const name = pickStr(row, ['name', 'supplier_name', 'vendor', 'company_name']);
        if (!name) {
          skippedRows++;
          errors.push(`row ${idx + 1}: missing supplier name`);
          return;
        }
        preview.push({
          name,
          contact_person: pickStr(row, ['contact_person', 'contact']) || null,
          phone: pickStr(row, ['phone', 'mobile']) || null,
          email: pickStr(row, ['email']) || null,
          category: pickStr(row, ['category']) || null,
          payment_terms: pickStr(row, ['payment_terms', 'terms']) || 'COD',
          lead_time_days: Math.max(0, Math.floor(pickNum(row, ['lead_time_days', 'lead_time'], 1))),
          balance_due: pickNum(row, ['balance_due', 'opening_balance', 'balance'], 0),
        });
      });
    } else if (kind === 'coa') {
      rows.forEach((row, idx) => {
        const nameEn = pickStr(row, ['name_en', 'name', 'Name', 'AccountName']);
        if (!nameEn) {
          skippedRows++;
          errors.push(`row ${idx + 1}: missing account name`);
          return;
        }
        preview.push({
          account_id: pickStr(row, ['account_id', 'code', 'AccountNumber', 'AcctNum']) || `ACC-${1000 + idx}`,
          name_en: nameEn,
          name_ar: pickStr(row, ['name_ar']) || nameEn,
          account_type: (pickStr(row, ['account_type', 'AccountType', 'type']) || 'ASSET').toUpperCase(),
        });
      });
    } else if (kind === 'opening_balances') {
      let totalDebit = 0;
      let totalCredit = 0;
      rows.forEach((row, idx) => {
        const accountId = pickStr(row, ['account_id', 'code', 'acctnum', 'account_code']);
        const debitMinor = Math.round(pickNum(row, ['debit', 'debit_amount'], 0) * 100);
        const creditMinor = Math.round(pickNum(row, ['credit', 'credit_amount'], 0) * 100);
        if (!accountId || ((debitMinor === 0 && creditMinor === 0) || (debitMinor > 0 && creditMinor > 0))) {
          skippedRows++;
          errors.push(`row ${idx + 1}: valid account_id and exactly one of debit or credit > 0 required`);
          return;
        }
        totalDebit += debitMinor;
        totalCredit += creditMinor;
        preview.push({
          account_id: accountId,
          account_name: pickStr(row, ['account_name', 'name', 'name_en']) || accountId,
          debit_minor: debitMinor,
          credit_minor: creditMinor,
        });
      });
      if (preview.length > 0 && (totalDebit !== totalCredit || totalDebit <= 0)) {
        errors.push(`unbalanced opening balances: debits (${totalDebit}) != credits (${totalCredit})`);
      }
    } else {
      return res.status(400).json({ error: `Unsupported dataset kind: ${kind}` });
    }

    let batchId: string | null = null;
    if (!dryRun && preview.length > 0 && errors.length === 0) {
      if (kind === 'opening_balances') {
        // Parity with Rust execute_opening_balances_import: opening balances post
        // into the current period and must respect fiscal locks.
        const curPeriod = new Date().toISOString().slice(0, 7);
        const fp = db.prepare('SELECT status FROM fiscal_periods WHERE period_code = ?').get(curPeriod) as { status: string } | undefined;
        if (fp?.status === 'LOCKED') throw new Error(`Fiscal period ${curPeriod} is LOCKED: opening balances cannot post into a locked period`);
        let lockReason: string | null = null;
        try {
          const lk = db.prepare("SELECT COALESCE(reason, 'Fiscal period locked') AS reason FROM fiscal_period_locks WHERE period_label = ? LIMIT 1").get(curPeriod) as { reason: string } | undefined;
          if (lk) lockReason = lk.reason;
        } catch { /* fiscal_period_locks may not exist on legacy DBs */ }
        if (lockReason) throw new Error(`Fiscal period ${curPeriod} is hard-locked: ${lockReason}`);
      }
      const refs: RollbackRef[] = [];
      const commitTx = db.transaction(() => {
        if (kind === 'catalog') {
          for (const item of preview) {
            const catId = `cat-${String(item.category).toLowerCase().replace(/\s+/g, '-')}`;
            const catRes = db.prepare('INSERT OR IGNORE INTO categories (id, name, sort_order) VALUES (?, ?, 0)').run(catId, item.category);
            if (catRes.changes > 0) refs.push({ table: 'categories', pk_col: 'id', pk_val: catId });
            const prodId = randomUUID();
            db.prepare('INSERT INTO products (id, category_id, name, sku, price, cost, track_inventory, stock_quantity) VALUES (?, ?, ?, ?, ?, ?, 1, ?)').run(
              prodId,
              catId,
              item.name,
              item.sku,
              item.price,
              item.cost,
              item.stock,
            );
            refs.push({ table: 'products', pk_col: 'id', pk_val: prodId });
          }
        } else if (kind === 'recipes' || kind === 'bom') {
          for (const item of preview) {
            let bom = db.prepare('SELECT id FROM bom_headers WHERE product_id = ?').get(item.product_id) as { id: string } | undefined;
            if (!bom) {
              const bomId = `bom-${randomUUID()}`;
              db.prepare("INSERT INTO bom_headers (id, product_id, yield_portions, updated_at) VALUES (?, ?, ?, datetime('now'))").run(bomId, item.product_id, item.yield_portions);
              refs.push({ table: 'bom_headers', pk_col: 'id', pk_val: bomId });
              bom = { id: bomId };
            }
            let inv = db.prepare('SELECT id FROM inventory_items WHERE sku = ? OR name = ? LIMIT 1').get(item.ingredient_sku, item.ingredient_name) as { id: string } | undefined;
            if (!inv) {
              const invId = `inv-${randomUUID()}`;
              db.prepare('INSERT INTO inventory_items (id, name, sku, unit) VALUES (?, ?, ?, ?)').run(invId, item.ingredient_name, item.ingredient_sku, item.unit);
              refs.push({ table: 'inventory_items', pk_col: 'id', pk_val: invId });
              inv = { id: invId };
            }
            const compId = `bomc-${randomUUID()}`;
            const netQty = Number(item.net_quantity);
            const wastePct = Number(item.waste_pct);
            db.prepare("INSERT INTO bom_components (id, bom_id, target_type, target_id, component_name, unit, net_quantity, waste_pct, gross_quantity, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, datetime('now'), datetime('now'))").run(
              compId,
              bom.id,
              'inventory',
              inv.id,
              item.ingredient_name,
              item.unit,
              netQty,
              wastePct,
              netQty * (1 + wastePct / 100),
            );
            refs.push({ table: 'bom_components', pk_col: 'id', pk_val: compId });
          }
        } else if (kind === 'customers') {
          for (const item of preview) {
            const custId = `cust-${randomUUID()}`;
            db.prepare('INSERT INTO customers (id, name, phone, email, is_active) VALUES (?, ?, ?, ?, 1)').run(
              custId,
              item.name,
              item.phone,
              item.email,
            );
            refs.push({ table: 'customers', pk_col: 'id', pk_val: custId });
          }
        } else if (kind === 'suppliers') {
          for (const item of preview) {
            const supId = `sup-${randomUUID()}`;
            db.prepare("INSERT INTO suppliers (id, name, contact_person, phone, email, category, payment_terms, lead_time_days, balance_due, is_active, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, datetime('now'), datetime('now'))").run(
              supId,
              item.name,
              item.contact_person,
              item.phone,
              item.email,
              item.category,
              item.payment_terms,
              item.lead_time_days,
              item.balance_due,
            );
            refs.push({ table: 'suppliers', pk_col: 'id', pk_val: supId });
          }
        } else if (kind === 'coa') {
          for (const item of preview) {
            const accRes = db.prepare('INSERT OR IGNORE INTO accounts (account_id, parent_id, name_en, name_ar, human_label_en, human_label_ar, account_type, is_active) VALUES (?, NULL, ?, ?, ?, ?, ?, 1)').run(
              item.account_id,
              item.name_en,
              item.name_ar,
              item.name_en,
              item.name_ar,
              item.account_type,
            );
            if (accRes.changes > 0) refs.push({ table: 'accounts', pk_col: 'account_id', pk_val: String(item.account_id) });
          }
        } else if (kind === 'opening_balances') {
          for (const item of preview) {
            const accRes = db.prepare('INSERT OR IGNORE INTO accounts (account_id, parent_id, name_en, name_ar, human_label_en, human_label_ar, account_type, is_active) VALUES (?, NULL, ?, ?, ?, ?, ?, 1)').run(
              item.account_id,
              item.account_name,
              item.account_name,
              item.account_name,
              item.account_name,
              'ASSET',
            );
            if (accRes.changes > 0) refs.push({ table: 'accounts', pk_col: 'account_id', pk_val: String(item.account_id) });
          }
          const jeUuid = randomUUID();
          const nowMs = Date.now();
          const today = new Date(nowMs).toISOString().slice(0, 10);
          const jeRes = db.prepare('INSERT INTO journal_entries (je_uuid, branch_id, entry_date, fiscal_period, source_type, source_id, memo, created_by, created_at_ms, prev_hash, entry_hash) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)').run(
            jeUuid,
            'branch-1',
            today,
            today.slice(0, 7),
            'OPENING_BALANCE',
            jeUuid,
            '1-Click Migration Opening Balances',
            'migration-wizard',
            nowMs,
            'GENESIS',
            jeUuid,
          );
          const jeId = Number(jeRes.lastInsertRowid);
          refs.push({ table: 'journal_entries', pk_col: 'je_id', pk_val: String(jeId) });
          for (const item of preview) {
            const lineRes = db.prepare('INSERT INTO journal_lines (je_id, account_id, debit_minor, credit_minor) VALUES (?, ?, ?, ?)').run(
              jeId,
              item.account_id,
              item.debit_minor,
              item.credit_minor,
            );
            refs.push({ table: 'journal_lines', pk_col: 'line_id', pk_val: String(lineRes.lastInsertRowid) });
          }
        }

        batchId = `mig-${randomUUID()}`;
        db.prepare('INSERT INTO migration_import_batches (batch_id, source, kind, status, inserted_records_json, row_count, created_at_ms) VALUES (?, ?, ?, ?, ?, ?, ?)').run(
          batchId,
          source,
          kind,
          'committed',
          JSON.stringify(refs),
          preview.length,
          Date.now(),
        );
      });
      commitTx();
    }

    return res.json({
      source,
      kind,
      dry_run: dryRun,
      total_rows: rows.length,
      valid_rows: preview.length,
      skipped_rows: skippedRows,
      errors,
      preview,
      batch_id: batchId,
    });
  } catch (error: unknown) {
    const message = error instanceof Error ? error.message : 'Migration import failed';
    const status = /LOCKED|hard-locked/i.test(message) ? 409 : 400;
    return res.status(status).json({ error: message });
  }
});

router.post('/rollback', requirePermission('settings.manage'), (req: Request, res: Response) => {
  try {
    const batchId = String(req.body?.batch_id || '').trim();
    if (!batchId) return res.status(400).json({ error: 'batch_id is required' });
    const db = getDatabase();
    ensureMigrationTables(db);
    const batch = db.prepare('SELECT status, inserted_records_json FROM migration_import_batches WHERE batch_id = ?').get(batchId) as
      | { status: string; inserted_records_json: string }
      | undefined;
    if (!batch) return res.status(404).json({ error: `Migration batch '${batchId}' not found` });
    if (batch.status !== 'committed') return res.status(409).json({ error: `Migration batch '${batchId}' is already ${batch.status}` });

    const refs = JSON.parse(batch.inserted_records_json) as RollbackRef[];
    const allowedTargets: Record<string, string> = {
      'categories.id': 'DELETE FROM categories WHERE id = ?',
      'products.id': 'DELETE FROM products WHERE id = ?',
      'bom_components.id': 'DELETE FROM bom_components WHERE id = ?',
      'bom_headers.id': 'DELETE FROM bom_headers WHERE id = ?',
      'inventory_items.id': 'DELETE FROM inventory_items WHERE id = ?',
      'customers.id': 'DELETE FROM customers WHERE id = ?',
      'suppliers.id': 'DELETE FROM suppliers WHERE id = ?',
      'accounts.account_id': 'DELETE FROM accounts WHERE account_id = ?',
      'journal_lines.line_id': 'DELETE FROM journal_lines WHERE line_id = ?',
      'journal_entries.je_id': 'DELETE FROM journal_entries WHERE je_id = ?',
    };
    let deletedRecords = 0;
    const rbTx = db.transaction(() => {
      for (let i = refs.length - 1; i >= 0; i--) {
        const ref = refs[i];
        const sql = allowedTargets[`${ref.table}.${ref.pk_col}`];
        if (!sql) throw new Error(`Disallowed rollback target ${ref.table}.${ref.pk_col}`);
        deletedRecords += db.prepare(sql).run(ref.pk_val).changes;
      }
      db.prepare('UPDATE migration_import_batches SET status = ?, rolled_back_at_ms = ? WHERE batch_id = ?').run(
        'rolled_back',
        Date.now(),
        batchId,
      );
    });
    rbTx();

    return res.json({ batch_id: batchId, deleted_records: deletedRecords, status: 'rolled_back' });
  } catch (error: unknown) {
    const message = error instanceof Error ? error.message : 'Rollback failed';
    return res.status(400).json({ error: message });
  }
});

router.get('/batches', requirePermission('settings.manage'), (_req: Request, res: Response) => {
  try {
    const db = getDatabase();
    ensureMigrationTables(db);
    const batches = db.prepare(
      'SELECT batch_id, source, kind, status, row_count, created_at_ms, rolled_back_at_ms FROM migration_import_batches ORDER BY created_at_ms DESC LIMIT 50',
    ).all();
    return res.json({ batches });
  } catch (error: unknown) {
    const message = error instanceof Error ? error.message : 'Failed to list batches';
    return res.status(500).json({ error: message });
  }
});

export const migrationWizardRoutes = router;
