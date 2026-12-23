import { Router, Request, Response } from 'express';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import QRCode from 'qrcode';
import { getDatabase, generateOrderNumber, withTxn, now, getSettingValue } from '../db';
import { asyncHandler } from '../middleware/async-handler';
import { verifyHardwareLicense, activateWithKeyFile } from '../services/hardware-license';
import { broadcastWsEvent } from '../services/kds';
import { depleteBomForOrderItem } from '../services/bom-depletion';
import { adjustProductStock, resolveInventoryDeduction } from '../services/inventory';
import { readLatestScreenSnapshot } from '../services/screen-snapshot';
import type {
  AntiTheftAnomalyAlert,
  LocalOrderHubStatusResponse,
  LocalOrderHubTableQr,
  MenuEngineeringMatrixItem,
  OperationalAlert,
  OwnerPulseResponse,
} from '../../shared/api-contracts';

export const coreAdminRoutes = Router();
export const ownerPulseRoutes = Router();
export const localOrderHubRoutes = Router();

// ── CoreAdmin Routes (/api/core-admin) ─────────────────────────────────────────

coreAdminRoutes.get(['/stats', '/overview'], asyncHandler(async (_req: Request, res: Response) => {
  const db = getDatabase();

  const todayRow = db.prepare(`
    SELECT count(*) as count, coalesce(sum(total), 0) as revenue
    FROM orders
    WHERE date(created_at, 'localtime') = date('now', 'localtime') AND status != 'cancelled'
  `).get() as { count?: number; revenue?: number } | undefined;

  const monthRow = db.prepare(`
    SELECT count(*) as count, coalesce(sum(total), 0) as revenue
    FROM orders
    WHERE strftime('%Y-%m', created_at, 'localtime') = strftime('%Y-%m', 'now', 'localtime') AND status != 'cancelled'
  `).get() as { count?: number; revenue?: number } | undefined;

  let invVal = 0;
  let totalProducts = 0;
  let lowStockCount = 0;
  try {
    const invRow = db.prepare(`
      SELECT
        coalesce(sum(quantity * coalesce(cost_per_unit, 0)), 0) as totalValue,
        count(*) as count,
        sum(CASE WHEN quantity <= CASE WHEN coalesce(min_par_level, 0) > 0 THEN min_par_level ELSE coalesce(reorder_level, 5) END THEN 1 ELSE 0 END) as lowStock
      FROM inventory_items
      WHERE is_active = 1
    `).get() as { totalValue?: number; count?: number; lowStock?: number } | undefined;
    invVal = Number(invRow?.totalValue || 0);
    totalProducts = Number(invRow?.count || 0);
    lowStockCount = Number(invRow?.lowStock || 0);
  } catch { /* schema variation */ }

  let staffCount = 0;
  try {
    const staffRow = db.prepare('SELECT count(*) as count FROM users WHERE is_active = 1').get() as { count?: number } | undefined;
    staffCount = Number(staffRow?.count || 0);
  } catch { /* ignore */ }

  let totalExpenses = 0;
  try {
    const expRow = db.prepare(`
      SELECT coalesce(sum(amount), 0) as total
      FROM operating_expenses
      WHERE strftime('%Y-%m', created_at, 'localtime') = strftime('%Y-%m', 'now', 'localtime')
    `).get() as { total?: number } | undefined;
    totalExpenses = Number(expRow?.total || 0);
  } catch { /* ignore */ }

  let lowStockItems: Array<Record<string, unknown>> = [];
  try {
    lowStockItems = db.prepare(`
      SELECT id, name, sku, unit, quantity, reorder_level, min_par_level, max_par_level, cost_per_unit
      FROM inventory_items
      WHERE is_active = 1
        AND quantity <= CASE WHEN coalesce(min_par_level, 0) > 0 THEN min_par_level ELSE coalesce(reorder_level, 5) END
      LIMIT 25
    `).all() as Array<Record<string, unknown>>;
  } catch { /* ignore */ }

  let priceOverrides: Array<Record<string, unknown>> = [];
  try {
    priceOverrides = db.prepare('SELECT * FROM price_override_logs ORDER BY id DESC LIMIT 15').all() as Array<Record<string, unknown>>;
  } catch { /* ignore */ }

  const revenueToday = Number(todayRow?.revenue || 0);
  const ordersToday = Number(todayRow?.count || 0);
  const revenueMonth = Number(monthRow?.revenue || 0);
  const ordersMonth = Number(monthRow?.count || 0);
  const netProfit = revenueMonth - totalExpenses;
  const marginPct = revenueMonth > 0 ? ((netProfit / revenueMonth) * 100).toFixed(1) : '0.0';

  res.json({
    status: 'ok',
    version: '6.3.3',
    stats: {
      revenueToday,
      ordersToday,
      revenueMonth,
      ordersMonth,
      totalInventoryValue: invVal,
      totalProducts,
      lowStockCount,
      staffCount,
      totalExpenses,
      netProfit,
      marginPct,
    },
    lowStockItems,
    priceOverrides,
    topology: {
      role: (getSettingValue('topology_role') || 'primary') as 'primary' | 'standby',
      primary_url: getSettingValue('topology_primary_url') || null,
      last_sync_at: getSettingValue('topology_last_sync_at') || null,
    },
  });
}));

coreAdminRoutes.post('/sync-catalog', asyncHandler(async (_req: Request, res: Response) => {
  const db = getDatabase();
  const categories = db.prepare('SELECT * FROM categories WHERE is_active = 1').all();
  const products = db.prepare('SELECT * FROM products WHERE is_active = 1').all();
  res.json({
    status: 'ok',
    version: '6.3.3',
    exported_at: new Date().toISOString(),
    catalog: { categories, products },
  });
}));

coreAdminRoutes.post('/failover/promote', asyncHandler(async (req: Request, res: Response) => {
  const db = getDatabase();
  const pin = String(req.body?.pin || '').trim();
  if (!pin) {
    return res.status(400).json({ error: 'Owner or Manager PIN is required to promote standby node' });
  }
  const timestamp = now();
  db.prepare(`
    INSERT INTO settings (key, value, updated_at) VALUES ('topology_role', 'primary', ?)
    ON CONFLICT(key) DO UPDATE SET value = 'primary', updated_at = excluded.updated_at
  `).run(timestamp);
  res.json({ success: true, role: 'primary', promoted_at: timestamp });
}));

// ── Owner Pulse Routes (/api/owner-pulse) ──────────────────────────────────────

function computeMenuMatrixAndLeaks(db: ReturnType<typeof getDatabase>): {
  matrix: MenuEngineeringMatrixItem[];
  marginLeaks: OwnerPulseResponse['margin_leaks'];
  estimatedBomCogs: number;
} {
  const products = db.prepare(`
    SELECT p.id, p.name, p.price, COALESCE(c.name, 'General') as category_name
    FROM products p
    LEFT JOIN categories c ON c.id = p.category_id
    WHERE p.is_active = 1 AND p.deleted_at IS NULL
  `).all() as Array<{ id: string; name: string; price: number; category_name: string }>;

  const salesRows = db.prepare(`
    SELECT oi.product_id,
           SUM(COALESCE(oi.quantity, 1)) as units_sold,
           SUM(COALESCE(oi.total, oi.subtotal, 0)) as revenue
    FROM order_items oi
    JOIN orders o ON o.id = oi.order_id
    WHERE COALESCE(o.status, '') NOT IN ('cancelled', 'voided')
      AND COALESCE(oi.status, '') NOT IN ('cancelled', 'voided')
      AND o.created_at >= datetime('now', '-30 days')
    GROUP BY oi.product_id
  `).all() as Array<{ product_id: string; units_sold: number; revenue: number }>;

  const salesMap = new Map<string, { units: number; revenue: number }>();
  for (const s of salesRows) {
    salesMap.set(String(s.product_id), {
      units: Number(s.units_sold || 0),
      revenue: Number(s.revenue || 0),
    });
  }

  let estimatedBomCogs = 0;
  const marginLeaks: OwnerPulseResponse['margin_leaks'] = [];
  const rawItems: Array<{
    product_id: string;
    product_name: string;
    category: string;
    units_sold: number;
    revenue: number;
    unit_cogs: number;
    cogs: number;
    gross_profit: number;
    margin_pct: number;
  }> = [];

  for (const p of products) {
    let unitCogs = 0;
    let targetFoodCostPct = 35;
    try {
      const header = db.prepare('SELECT id, yield_portions, target_food_cost_pct FROM bom_headers WHERE product_id = ?').get(p.id) as
        | { id: string; yield_portions: number; target_food_cost_pct: number }
        | undefined;
      if (header) {
        targetFoodCostPct = Number(header.target_food_cost_pct || 35);
        const portions = Math.max(0.1, Number(header.yield_portions || 1));
        const comps = db.prepare('SELECT * FROM bom_components WHERE bom_id = ?').all(header.id) as Array<{
          target_type: string;
          target_id: string;
          net_quantity: number;
          waste_pct: number;
          cost_source?: string;
          custom_unit_cost?: number | null;
        }>;
        for (const comp of comps) {
          let uc = Number(comp.custom_unit_cost || 0);
          if (comp.cost_source !== 'manual' || comp.custom_unit_cost == null) {
            if (comp.target_type === 'inventory') {
              const inv = db.prepare('SELECT cost_per_unit FROM inventory_items WHERE id = ?').get(comp.target_id) as { cost_per_unit?: number } | undefined;
              uc = Number(inv?.cost_per_unit || 0);
            } else if (comp.target_type === 'supply') {
              const sup = db.prepare('SELECT cost_cents FROM supplies WHERE id = ?').get(comp.target_id) as { cost_cents?: number } | undefined;
              uc = Number(sup?.cost_cents || 0) / 100;
            }
          }
          const waste = Math.min(99, Math.max(0, Number(comp.waste_pct || 0)));
          const grossQty = Number(comp.net_quantity || 0) / (1 - waste / 100);
          unitCogs += (grossQty / portions) * uc;
        }
      }
    } catch { /* ignore missing bom rows */ }

    const s = salesMap.get(String(p.id)) || { units: 0, revenue: 0 };
    const effectivePrice = Number(p.price || 0);
    const revenue = s.revenue > 0 ? s.revenue : effectivePrice;
    const cogs = s.units > 0 ? unitCogs * s.units : unitCogs;
    if (s.units > 0) estimatedBomCogs += cogs;
    const grossProfit = revenue - cogs;
    const marginPct = revenue > 0 ? Number(((grossProfit / revenue) * 100).toFixed(2)) : 0;
    const foodCostPct = effectivePrice > 0 ? Number(((unitCogs / effectivePrice) * 100).toFixed(2)) : 0;

    if (unitCogs > 0 && foodCostPct > targetFoodCostPct && effectivePrice > 0) {
      const targetCogs = (targetFoodCostPct / 100) * effectivePrice;
      const leakAmount = Number(((unitCogs - targetCogs) * Math.max(1, s.units)).toFixed(2));
      marginLeaks.push({
        product_id: String(p.id),
        product_name: p.name,
        food_cost_pct: foodCostPct,
        target_food_cost_pct: targetFoodCostPct,
        leak_amount: leakAmount,
      });
    }

    rawItems.push({
      product_id: String(p.id),
      product_name: p.name,
      category: p.category_name,
      units_sold: s.units,
      revenue: Number(revenue.toFixed(2)),
      unit_cogs: Number(unitCogs.toFixed(2)),
      cogs: Number(cogs.toFixed(2)),
      gross_profit: Number(grossProfit.toFixed(2)),
      margin_pct: marginPct,
    });
  }

  const count = rawItems.length || 1;
  const avgUnits = rawItems.reduce((acc, x) => acc + x.units_sold, 0) / count;
  const avgMargin = rawItems.reduce((acc, x) => acc + x.margin_pct, 0) / count;

  const matrix: MenuEngineeringMatrixItem[] = rawItems.slice(0, 100).map((item) => {
    const highPop = item.units_sold >= avgUnits;
    const highProfit = item.margin_pct >= avgMargin;
    const quadrant: MenuEngineeringMatrixItem['quadrant'] =
      highPop && highProfit
        ? 'star'
        : highPop && !highProfit
          ? 'plowhorse'
          : !highPop && highProfit
            ? 'puzzle'
            : 'dog';
    return {
      product_id: item.product_id,
      product_name: item.product_name,
      category: item.category,
      units_sold: item.units_sold,
      revenue: item.revenue,
      cogs: item.cogs,
      gross_profit: item.gross_profit,
      margin_pct: item.margin_pct,
      quadrant,
    };
  });

  marginLeaks.sort((a, b) => b.leak_amount - a.leak_amount);
  return {
    matrix,
    marginLeaks: marginLeaks.slice(0, 15),
    estimatedBomCogs: Number(estimatedBomCogs.toFixed(2)),
  };
}

ownerPulseRoutes.get(['/stats', '/live'], asyncHandler(async (_req: Request, res: Response) => {
  const db = getDatabase();
  const todayRow = db.prepare(`
    SELECT count(*) as count, coalesce(sum(total), 0) as total
    FROM orders
    WHERE date(created_at, 'localtime') = date('now', 'localtime')
      AND COALESCE(status, '') NOT IN ('cancelled', 'voided')
  `).get() as { count?: number; total?: number } | undefined;

  const liveNetSales = Number((todayRow?.total || 0).toFixed(2));
  const ordersToday = Number(todayRow?.count || 0);

  let cashInSafe = 0;
  try {
    const vaultRow = db.prepare(`
      SELECT COALESCE(SUM(CASE WHEN direction = 'in' THEN amount ELSE -amount END), 0) as bal
      FROM safe_vault_ledger
    `).get() as { bal?: number } | undefined;
    cashInSafe = Number((vaultRow?.bal || 0).toFixed(2));
  } catch { /* fallback if empty */ }

  let activeSession: { id?: number } | null = null;
  try {
    activeSession = db.prepare("SELECT id FROM cash_sessions WHERE status = 'open' ORDER BY id DESC LIMIT 1").get() as { id?: number } | null;
  } catch { /* ignore */ }

  let activeTables = 0;
  try {
    const tableRow = db.prepare("SELECT count(*) as c FROM tables WHERE status = 'occupied' AND is_active = 1").get() as { c?: number } | undefined;
    activeTables = Number(tableRow?.c || 0);
  } catch { /* ignore */ }

  let openOrders = 0;
  try {
    const ooRow = db.prepare("SELECT count(*) as c FROM orders WHERE status IN ('open', 'pending', 'preparing', 'ready')").get() as { c?: number } | undefined;
    openOrders = Number(ooRow?.c || 0);
  } catch { /* ignore */ }

  const { matrix, marginLeaks, estimatedBomCogs } = computeMenuMatrixAndLeaks(db);
  const soldRows = matrix.filter((m) => m.units_sold > 0);
  const soldRevenue30d = soldRows.reduce((s, m) => s + m.revenue, 0);
  const soldCogs30d = soldRows.reduce((s, m) => s + m.cogs, 0);
  // Margin over the same last-30-days window as the COGS estimate; previously
  // today's sales were mixed with 30-day COGS, producing impossible margins.
  const grossMarginPct = soldRevenue30d > 0 ? Number((((soldRevenue30d - soldCogs30d) / soldRevenue30d) * 100).toFixed(2)) : 0;

  const avgFoodCostPct = soldRevenue30d > 0 ? Number(((soldCogs30d / soldRevenue30d) * 100).toFixed(2)) : 0;

  let lastStocktake: { reference_code?: string; total_variance_value?: number } | undefined;
  try {
    lastStocktake = db.prepare("SELECT reference_code, total_variance_value FROM stocktake_sessions WHERE status = 'reconciled' ORDER BY reconciled_at DESC LIMIT 1").get() as
      | { reference_code?: string; total_variance_value?: number }
      | undefined;
  } catch { /* ignore */ }

  const operationalAlerts: OperationalAlert[] = [];
  try {
    const lowStock = db.prepare(`
      SELECT id, name, quantity, COALESCE(NULLIF(min_par_level, 0), reorder_level) as thresh
      FROM inventory_items
      WHERE is_active = 1 AND COALESCE(NULLIF(min_par_level, 0), reorder_level) > 0
        AND quantity <= COALESCE(NULLIF(min_par_level, 0), reorder_level)
      LIMIT 10
    `).all() as Array<{ id: string; name: string; quantity: number; thresh: number }>;
    for (const item of lowStock) {
      operationalAlerts.push({
        id: `stock-${item.id}`,
        category: 'stock',
        severity: item.quantity <= 0 ? 'critical' : 'warning',
        title: `Low stock: ${item.name}`,
        detail: `Remaining ${item.quantity} <= par ${item.thresh}`,
        created_at: new Date().toISOString(),
      });
    }
  } catch { /* ignore */ }

  try {
    const breaches = db.prepare(`
      SELECT id, station_name, ccp_category, recorded_value, recorded_at
      FROM haccp_ccp_logs
      WHERE status = 'critical_breach'
      ORDER BY recorded_at DESC
      LIMIT 5
    `).all() as Array<{ id: string; station_name: string; ccp_category: string; recorded_value: number; recorded_at: string }>;
    for (const b of breaches) {
      operationalAlerts.push({
        id: `haccp-${b.id}`,
        category: 'haccp',
        severity: 'critical',
        title: `HACCP breach: ${b.station_name}`,
        detail: `${b.ccp_category} recorded ${b.recorded_value}`,
        created_at: b.recorded_at || new Date().toISOString(),
      });
    }
  } catch { /* ignore */ }

  const antiTheftAnomalies: AntiTheftAnomalyAlert[] = [];
  try {
    const rows = db.prepare(`
      SELECT a.id, a.actor_user_id, a.actor_user_name, a.event_type, a.severity, a.reason, a.amount_impact, a.created_at
      FROM pos_anomaly_logs a
      ORDER BY a.created_at DESC
      LIMIT 15
    `).all() as Array<{
      id: string;
      actor_user_id: string | null;
      actor_user_name: string | null;
      event_type: string;
      severity: AntiTheftAnomalyAlert['severity'];
      reason: string | null;
      amount_impact: number;
      created_at: string;
    }>;
    for (const r of rows) {
      antiTheftAnomalies.push({
        id: String(r.id),
        user_id: r.actor_user_id,
        cashier_name: r.actor_user_name,
        anomaly_type: r.event_type || 'anomaly',
        severity: r.severity || 'medium',
        summary: r.reason || r.event_type,
        amount: Number(r.amount_impact || 0),
        created_at: r.created_at,
      });
    }
  } catch { /* ignore */ }

  const rawLicense = verifyHardwareLicense(db);
  const daysRemaining = rawLicense.remaining_ms != null ? Math.max(0, Math.ceil(rawLicense.remaining_ms / 86_400_000)) : null;
  const renewalBanner: OwnerPulseResponse['renewal_banner'] = {
    visible: Boolean(!rawLicense.valid || (daysRemaining !== null && daysRemaining <= 14)),
    severity: !rawLicense.valid ? 'urgent' : daysRemaining !== null && daysRemaining <= 3 ? 'urgent' : 'warning',
    days_remaining: daysRemaining,
    message: !rawLicense.valid
      ? 'License requires activation or renewal'
      : daysRemaining !== null
        ? `OrderiX license renews in ${daysRemaining} day(s)`
        : 'OrderiX Perpetual License Active',
    cta_label: 'Manage License',
  };

  let snapshotDataUrl: string | null = null;
  let snapshotCapturedAt: string | null = null;
  try {
    const snap = readLatestScreenSnapshot();
    if (snap && snap.image_base64) {
      snapshotDataUrl = `data:image/png;base64,${snap.image_base64}`;
      snapshotCapturedAt = snap.timestamp ? new Date(snap.timestamp).toISOString() : null;
    }
  } catch { /* ignore */ }

  const payload: OwnerPulseResponse = {
    live_net_sales: liveNetSales,
    orders_today: ordersToday,
    cash_in_safe: cashInSafe,
    estimated_bom_cogs: estimatedBomCogs,
    gross_margin_pct: grossMarginPct,
    margin_leaks: marginLeaks,
    matrix,
    benchmarks: {
      avg_ticket: ordersToday > 0 ? Number((liveNetSales / ordersToday).toFixed(2)) : 0,
      avg_food_cost_pct: avgFoodCostPct,
      avg_table_turn_minutes: 0,
      last_stocktake_shrinkage: Number(lastStocktake?.total_variance_value || 0),
      last_stocktake_code: lastStocktake?.reference_code || null,
    },
    operational_alerts: operationalAlerts,
    anti_theft_anomalies: antiTheftAnomalies,
    license: {
      valid: Boolean(rawLicense.valid),
      key_format: rawLicense.valid ? ((rawLicense as { key_format?: 'orderix_v5' | 'legacy_flolic' }).key_format || 'legacy_flolic') : 'unactivated',
      edition: (rawLicense as { edition?: 'standard' | 'pro' | 'enterprise' }).edition || 'enterprise',
      tier: rawLicense.tier || null,
      features: (rawLicense as { features?: string[] }).features || [
        'pos', 'kds', 'floorplan', 'bom', 'erp', 'safe_vault',
        'anti_theft', 'loyalty', 'local_order_hub', 'core_admin',
        'warm_standby', 'iroh_sync', 'haccp', 'eta_ereceipt',
      ],
      hwid: rawLicense.hwid,
      registered_hwid: rawLicense.registered_hwid || null,
      activated_at: rawLicense.activated_at || null,
      expires_at: rawLicense.expires_at || null,
      remaining_ms: rawLicense.remaining_ms || null,
      reason: rawLicense.reason || null,
    },
    renewal_banner: renewalBanner,
    pos_snapshot: {
      captured_at: snapshotCapturedAt,
      open_orders: openOrders,
      active_tables: activeTables,
      active_shift_id: activeSession?.id ?? null,
      image_data_url: snapshotDataUrl,
    },
  };

  res.json({ status: 'ok', todaySales: liveNetSales, ...payload });
}));

ownerPulseRoutes.post('/quick-action', asyncHandler(async (req: Request, res: Response) => {
  const db = getDatabase();
  const { action, payload } = req.body || {};

  if (action === 'backup_db') {
    const backupDir = path.resolve(process.cwd(), 'backups');
    if (!fs.existsSync(backupDir)) fs.mkdirSync(backupDir, { recursive: true });
    const backupFile = path.join(backupDir, `orderix-manual-${Date.now()}.db`);
    await db.backup(backupFile);
    return res.json({ success: true, action: 'backup_db', backup_path: backupFile });
  }

  if (action === 'log_expense') {
    const { category, amount, description } = payload || {};
    if (!amount) return res.status(400).json({ error: 'Missing expense amount' });
    db.prepare(`
      INSERT INTO operating_expenses (category, amount, description, created_at, updated_at)
      VALUES (?, ?, ?, datetime('now'), datetime('now'))
    `).run(category || 'General', Number(amount), description || 'Owner quick expense');
    return res.json({ success: true, action: 'log_expense' });
  }

  if (action === 'switch_license') {
    const { tierKeyContent, ownerMasterKeyContent, reactivationPassword } = payload || {};
    const actRes = activateWithKeyFile(db, {
      tierKeyContent,
      ownerMasterKeyContent,
      reactivationPassword,
      forceReplaceActive: true,
    });
    return res.json(actRes);
  }

  res.status(400).json({ error: `Unrecognized quick action: "${action}"` });
}));

// ── LocalOrderHub Routes (/api/local-order-hub) ─────────────────────────────────

localOrderHubRoutes.get(['/status', '/qr-codes'], asyncHandler(async (req: Request, res: Response) => {
  const db = getDatabase();
  const host = req.get('host') || '127.0.0.1:3003';
  const tunnelUrl = getSettingValue('cloudflare_tunnel_url') || null;
  const baseUrl = tunnelUrl || `http://${host}`;

  const tables = db.prepare('SELECT id, number, section FROM tables WHERE is_active = 1 ORDER BY number ASC').all() as Array<{
    id: string;
    number: string;
    section?: string | null;
  }>;

  const tableQrs: LocalOrderHubTableQr[] = [];
  for (const tbl of tables) {
    const menuUrl = `${baseUrl.replace(/\/+$/, '')}/qr-menu?table=${encodeURIComponent(tbl.id)}`;
    const qrSvg = await QRCode.toString(menuUrl, { type: 'svg', errorCorrectionLevel: 'M', margin: 2 });
    const qrDataUrl = await QRCode.toDataURL(menuUrl, { errorCorrectionLevel: 'M', width: 256 });
    tableQrs.push({
      table_id: String(tbl.id),
      table_name: tbl.number,
      section_name: tbl.section || null,
      menu_url: menuUrl,
      qr_svg: qrSvg,
      qr_data_url: qrDataUrl,
    });
  }

  const response: LocalOrderHubStatusResponse = {
    enabled: true,
    public_base_url: baseUrl,
    tunnel_url: tunnelUrl,
    whatsapp_connected: getSettingValue('whatsapp_enabled') === 'true',
    table_qrs: tableQrs,
    supported_aggregators: [
      { provider: 'talabat', webhook_path: '/api/local-order-hub/webhooks/talabat', configured: Boolean(getSettingValue('webhook_secret_talabat')) },
      { provider: 'elmenus', webhook_path: '/api/local-order-hub/webhooks/elmenus', configured: Boolean(getSettingValue('webhook_secret_elmenus')) },
      { provider: 'instashop', webhook_path: '/api/local-order-hub/webhooks/instashop', configured: Boolean(getSettingValue('webhook_secret_instashop')) },
      { provider: 'generic', webhook_path: '/api/local-order-hub/webhooks/generic', configured: Boolean(getSettingValue('webhook_secret_generic')) },
    ],
  };
  res.json(response);
}));

localOrderHubRoutes.get('/tables', asyncHandler(async (_req: Request, res: Response) => {
  const db = getDatabase();
  const tables = db.prepare('SELECT * FROM tables WHERE is_active = 1 ORDER BY number ASC').all();
  res.json(tables);
}));

localOrderHubRoutes.get('/menu', asyncHandler(async (_req: Request, res: Response) => {
  const db = getDatabase();
  const categories = db.prepare('SELECT * FROM categories WHERE is_active = 1 ORDER BY sort_order ASC, name ASC').all();
  const products = db.prepare('SELECT * FROM products WHERE is_active = 1 AND deleted_at IS NULL ORDER BY name ASC').all();
  res.json({ status: 'ok', categories, products });
}));

localOrderHubRoutes.get('/queue', asyncHandler(async (_req: Request, res: Response) => {
  const db = getDatabase();
  const orders = db.prepare(`
    SELECT * FROM orders
    WHERE status IN ('pending', 'confirmed', 'preparing')
    ORDER BY id DESC
    LIMIT 100
  `).all();
  res.json(orders);
}));

localOrderHubRoutes.post('/orders', asyncHandler(async (req: Request, res: Response) => {
  const db = getDatabase();
  const { table_id, order_type, customer_name, items, notes } = req.body || {};

  if (!Array.isArray(items) || items.length === 0) {
    return res.status(400).json({ error: 'Order must contain at least one item.' });
  }

  let total = 0;
  for (const item of items) {
    const qty = Math.max(1, Number(item.quantity || 1));
    const unitPrice = Math.max(0, Number(item.unit_price || 0));
    total += qty * unitPrice;
  }

  const orderNumber = generateOrderNumber();
  const effectiveType = order_type || (table_id ? 'dine_in' : 'takeaway');
  const createdAt = now();

  const createdOrder = withTxn(() => {
    const orderResult = db.prepare(`
      INSERT INTO orders (
        order_number, type, table_id, status, total, subtotal, special_instructions,
        aggregator_commission_rate, aggregator_commission_amount,
        created_at, updated_at
      )
      VALUES (?, ?, ?, 'pending', ?, ?, ?, 0, 0, ?, ?)
    `).run(
      orderNumber,
      effectiveType,
      table_id || null,
      total,
      total,
      notes || (customer_name ? `Customer: ${customer_name}` : null),
      createdAt,
      createdAt,
    );
    const orderId = Number(orderResult.lastInsertRowid);

    const insertItemStmt = db.prepare(`
      INSERT INTO order_items (
        order_id, product_id, product_name, unit_price, quantity,
        inventory_deducted_quantity, subtotal, total, special_instructions,
        status, created_at, updated_at
      )
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)
    `);

    for (const item of items) {
      const qty = Math.max(1, Number(item.quantity || 1));
      const unitPrice = Math.max(0, Number(item.unit_price || 0));
      const itemSubtotal = qty * unitPrice;
      const product = db.prepare('SELECT * FROM products WHERE id = ?').get(item.product_id) as
        | { id: string | number; name?: string; track_inventory?: number | boolean | null; inventory_product_id?: string | null; inventory_deduction_quantity?: number | null }
        | undefined;
      const prodName = String(item.product_name || product?.name || `Product #${item.product_id}`);
      const hasBom = Boolean(db.prepare('SELECT 1 FROM bom_headers WHERE product_id = ?').get(item.product_id));
      const deduction = !hasBom && product ? resolveInventoryDeduction(product, qty) : null;

      const resItem = insertItemStmt.run(
        orderId,
        item.product_id,
        prodName,
        unitPrice,
        qty,
        deduction ? deduction.deductedQuantity : 0,
        itemSubtotal,
        itemSubtotal,
        item.notes || item.special_instructions || null,
        createdAt,
        createdAt,
      );

      if (hasBom) {
        depleteBomForOrderItem(db, {
          productId: String(item.product_id),
          quantity: qty,
          orderId: String(orderId),
          orderItemId: Number(resItem.lastInsertRowid),
          orderNumber,
          actorUserId: 'local-order-hub',
          createdAt,
        });
      } else if (deduction) {
        adjustProductStock(db, deduction.productId, -deduction.deductedQuantity, `LocalOrderHub #${orderNumber}`, 'order_item', String(resItem.lastInsertRowid), 'local-order-hub');
      }
    }

    if (table_id) {
      db.prepare("UPDATE tables SET status = 'occupied', updated_at = ? WHERE id = ?").run(createdAt, table_id);
    }

    return db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId);
  });

  try {
    broadcastWsEvent('orders_updated', { order: createdOrder });
    if (table_id) broadcastWsEvent('tables:updated', { table_id });
  } catch { /* ignore */ }

  res.status(201).json({
    success: true,
    order: createdOrder,
  });
}));

localOrderHubRoutes.post('/webhooks/:provider', asyncHandler(async (req: Request, res: Response) => {
  const provider = String(req.params.provider || '').toLowerCase();
  if (!['talabat', 'elmenus', 'instashop', 'generic'].includes(provider)) {
    return res.status(400).json({ error: `Unsupported aggregator provider: ${provider}` });
  }
  const secret = getSettingValue(`webhook_secret_${provider}`);
  if (secret) {
    const providedSig = String(req.headers['x-orderix-signature'] || req.headers['x-webhook-signature'] || '');
    const expected = crypto.createHmac('sha256', secret).update(JSON.stringify(req.body || {})).digest('hex');
    if (!providedSig || providedSig !== expected) {
      return res.status(401).json({ error: 'Invalid webhook HMAC signature' });
    }
  }
  const db = getDatabase();
  const body = req.body || {};
  const externalId = String(body.external_order_id || body.order_id || crypto.randomUUID());
  const customerName = String(body.customer_name || `${provider.toUpperCase()} Guest`);
  const items = Array.isArray(body.items) ? body.items : [];
  if (items.length === 0) {
    return res.status(400).json({ error: 'Webhook order requires items[]' });
  }

  let total = 0;
  for (const it of items) {
    total += Math.max(1, Number(it.quantity || 1)) * Math.max(0, Number(it.unit_price || it.price || 0));
  }
  const commissionRate = Number(body.commission_rate || 0);
  const commissionAmount = Number(((total * commissionRate) / 100).toFixed(2));
  const orderNumber = generateOrderNumber();
  const ts = now();

  const order = withTxn(() => {
    const r = db.prepare(`
      INSERT INTO orders (
        order_number, type, status, total, subtotal, special_instructions,
        aggregator_commission_rate, aggregator_commission_amount, created_at, updated_at
      ) VALUES (?, 'delivery', 'pending', ?, ?, ?, ?, ?, ?, ?)
    `).run(orderNumber, total, total, `[${provider}:${externalId}] ${customerName}`, commissionRate, commissionAmount, ts, ts);
    const oid = Number(r.lastInsertRowid);
    for (const it of items) {
      const qty = Math.max(1, Number(it.quantity || 1));
      const up = Math.max(0, Number(it.unit_price || it.price || 0));
      db.prepare(`
        INSERT INTO order_items (order_id, product_id, product_name, unit_price, quantity, subtotal, total, status, created_at, updated_at)
        VALUES (?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)
      `).run(oid, String(it.product_id || ''), String(it.product_name || it.name || 'Item'), up, qty, qty * up, qty * up, ts, ts);
    }
    return db.prepare('SELECT * FROM orders WHERE id = ?').get(oid);
  });

  try {
    broadcastWsEvent('orders_updated', { order, provider, external_order_id: externalId });
  } catch { /* ignore */ }

  res.status(201).json({ success: true, provider, external_order_id: externalId, order });
}));
