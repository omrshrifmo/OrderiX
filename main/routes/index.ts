import { Express } from 'express';
import { authRoutes } from './auth';
import { requireAnyPermission, requirePermission } from '../services/authorization';
import { categoryRoutes } from './categories';
import { productRoutes } from './products';
import { addonGroupRoutes } from './addon-groups';
import { orderRoutes } from './orders';
import { orderItemRoutes } from './order-items';
import { billRoutes } from './bills';
import { refundRoutes } from './refunds';
import { cashClosureRoutes } from './cash-closures';
import { cashSessionRoutes } from './cash-sessions';
import { inventoryRoutes } from './inventory';
import { supplyRoutes } from './supplies';
import { tableRoutes } from './tables';
import { kitchenStationRoutes } from './kitchen-stations';
import { kitchenRoutes } from './kitchen';
import { customerRoutes, parseCustomer, getWalletBalance } from './customers';
import { staffRoutes } from './staff';
import { settingsRoutes } from './settings';
import { paymentMethodRoutes } from './payment-methods';
import { reportRoutes } from './reports';
import { kdsRoutes } from './kds';
import { kdsInfoRoutes } from './kds-info';
import { posInfoRoutes } from './pos-info';
import { serverAppInfoRoutes } from './server-app-info';
import { moreAppsRoutes } from './more-apps';
import { printerRoutes } from './printers';
import { databaseRoutes } from './database';
import { databaseToolsRoutes } from './database-tools';
import { menuCsvRoutes } from './menu-csv';
import { taxPackRoutes } from './tax-packs';
import { heldOrderRoutes } from './held-orders';
import { printTemplateRoutes } from './print-templates';
import { whatsappRoutes } from './whatsapp';
import { supportTicketRoutes } from './support-ticket';
import { diagnosticsRoutes } from './diagnostics';
import { authorizationRoutes } from './authorization';
import { financeRoutes } from './finance';
import { stocktakeRoutes } from './stocktake';
import { purchasingRoutes } from './purchasing';
import { bomCostingRoutes } from './bom-costing';
import { bomRoutes } from './bom';
import { hrmPayrollRoutes } from './hrm-payroll';
import { ownerAssistRoutes } from './owner-assist';
import { hrRoutes } from './hr';
import { haccpRoutes } from './haccp';
import { customerQrRoutes } from './customer-qr';
import { loyaltyRoutes } from './loyalty';
import { deliveryRoutes } from './delivery';
import { tunnelRoutes } from './tunnel';
import { migrationWizardRoutes } from './migration-wizard';
import { getDatabase, getSettingValue, getCachedPairingCode, setCachedPairingCode } from '../db';


import { getActiveCountryPack } from '../services/tax';
import { cloudSync } from '../services/cloud-sync';
import { parsePhoneE164, stripPhoneDigits } from '../lib/phone';
import QRCode from 'qrcode';
import { asyncHandler } from '../middleware/async-handler';
import { rateLimit as expressRateLimit } from 'express-rate-limit';

// Distinguish unregistered store error from cloud connectivity failure.
function isUnregisteredCloudError(error: any): boolean {
  return typeof error?.message === 'string' && error.message.includes('is not registered');
}

function mobilePairingErrorStatus(error: any): number {
  return isUnregisteredCloudError(error) ? 409 : 502;
}

function mobilePairingErrorMessage(error: any): string {
  if (isUnregisteredCloudError(error)) {
    return 'This POS hasn’t been claimed in CoreAdmin yet. Complete registration in CoreAdmin, then try generating a pairing code again.';
  }
  return error?.message || 'Could not reach CoreAdmin';
}

const inlineCustomerLookupRateLimit = expressRateLimit({ windowMs: 60 * 1000, limit: 120, standardHeaders: true, legacyHeaders: false });

import { licenseRoutes } from './license';
import { sentinelRoutes } from './sentinel';
import { coreAdminRoutes, ownerPulseRoutes, localOrderHubRoutes } from './sovereign-suites';
import { hospitalityRoutes } from './hospitality';
import { verifyHardwareLicense } from '../services/hardware-license';
import fs from 'fs';
import path from 'path';

export function registerRoutes(app: Express): void {
  // License & Sentinel routes (exempt from auth and license gate)
  app.use('/api/license', licenseRoutes);
  app.use('/api/sentinel', sentinelRoutes);

  // Standalone PWA Owner App
  const ownerHtmlPath = path.resolve(__dirname, '../../owner-system/orderix-owner-control.html');
  app.get('/owner-app', (_req, res) => {
    res.setHeader('Content-Type', 'text/html; charset=utf-8');
    if (fs.existsSync(ownerHtmlPath)) {
      res.sendFile(ownerHtmlPath);
    } else {
      res.send('<!DOCTYPE html><html><body><h1>OrderiX Owner Control</h1></body></html>');
    }
  });
  app.get('/owner-app/manifest.json', (_req, res) => {
    res.setHeader('Content-Type', 'application/manifest+json');
    res.json({
      name: 'OrderiX Owner Control System',
      short_name: 'OrderiX Owner',
      start_url: '/owner-app',
      display: 'standalone',
      background_color: '#0F766E',
      theme_color: '#0F766E',
      icons: [
        { src: '/assets/icon-192.png', sizes: '192x192', type: 'image/png' },
        { src: '/assets/icon-512.png', sizes: '512x512', type: 'image/png' },
      ],
    });
  });
  app.get('/owner-app/sw.js', (_req, res) => {
    res.setHeader('Content-Type', 'application/javascript');
    res.send(`const CACHE_NAME='orderix-owner-cache-v6.3.3';self.addEventListener('install',e=>e.waitUntil(caches.open(CACHE_NAME).then(c=>c.addAll(['/owner-app','/owner-app/manifest.json'])).then(()=>self.skipWaiting())));self.addEventListener('activate',e=>e.waitUntil(self.clients.claim()));self.addEventListener('fetch',e=>e.respondWith(caches.match(e.request).then(r=>r||fetch(e.request))));`);
  });

  // OrderiX Sovereign Suites (CoreAdmin, Owner Pulse, LocalOrderHub)
  app.use('/api/core-admin', coreAdminRoutes);
  app.use('/api/owner-pulse', ownerPulseRoutes);
  app.use('/api/local-order-hub', localOrderHubRoutes);
app.use('/api/hospitality', hospitalityRoutes);

  // Hardware license gate, mounted per protected router below so route
  // matching happens first: unknown paths fall through to 404 instead of 402.
  const licenseGate = (req: any, res: any, next: any) => {
    if (
      req.path === '/api/health' ||
      req.path === '/api/license' ||
      req.path.startsWith('/api/license/') ||
      req.path === '/api/sentinel' ||
      req.path.startsWith('/api/sentinel/')
    ) {
      return next();
    }
    const licenseStatus = verifyHardwareLicense(getDatabase());
    if (!licenseStatus.valid) {
      return res.status(402).json({
        error: 'HARDWARE_LICENSE_LOCKED',
        licenseStatus,
      });
    }
    next();
  };

  // Auth routes
  app.use('/api/auth', licenseGate, authRoutes);
  app.use('/api/v6/migration', licenseGate, migrationWizardRoutes);

  // Resource routes
  app.use('/api/categories', licenseGate, categoryRoutes);
  app.use('/api/products', licenseGate, productRoutes);
  app.use('/api/addon-groups', licenseGate, addonGroupRoutes);
  app.use('/api/orders', licenseGate, orderRoutes);
  app.use('/api/order-items', licenseGate, orderItemRoutes);
  app.use('/api/kitchen', licenseGate, kitchenRoutes);
  app.use('/api/bills', licenseGate, billRoutes);
  app.use('/api/refunds', licenseGate, refundRoutes);
  app.use('/api/cash-closures', licenseGate, cashClosureRoutes);
  app.use('/api/cash-sessions', licenseGate, cashSessionRoutes);
  app.use('/api/inventory', licenseGate, inventoryRoutes);
  app.use('/api/supplies', licenseGate, supplyRoutes);
  app.use('/api/tables', licenseGate, tableRoutes);
  app.use('/api/kitchen-stations', licenseGate, kitchenStationRoutes);
  app.use('/api/customers', licenseGate, customerRoutes);
  app.use('/api/staff', licenseGate, staffRoutes);   // users with POS roles
  app.use('/api/users', licenseGate, staffRoutes);   // same router, dual-mounted
  app.use('/api/settings', licenseGate, settingsRoutes);
  app.use('/api/payment-methods', licenseGate, paymentMethodRoutes);
  app.use('/api/reports', licenseGate, reportRoutes);
  app.use('/api/kds', licenseGate, kdsRoutes);
  app.use('/api/kds-info', licenseGate, kdsInfoRoutes);
  app.use('/api/pos-info', licenseGate, posInfoRoutes);
  app.use('/api/server-app-info', licenseGate, serverAppInfoRoutes);
  app.use('/api/more-apps', licenseGate, moreAppsRoutes);
  app.use('/api/printers', licenseGate, printerRoutes);
  app.use('/api/db', licenseGate, databaseRoutes);
  app.use('/api/database', licenseGate, databaseRoutes);
  app.use('/api/db-tools', licenseGate, databaseToolsRoutes);
  app.use('/api/menu-csv', licenseGate, menuCsvRoutes);
  app.use('/api/tax-packs', licenseGate, taxPackRoutes);
  app.use('/api/held-orders', licenseGate, heldOrderRoutes);
  app.use('/api/print-templates', licenseGate, printTemplateRoutes);
  app.use('/api/whatsapp', licenseGate, whatsappRoutes);
  app.use('/api/support-ticket', licenseGate, supportTicketRoutes);
  app.use('/api/diagnostics', licenseGate, diagnosticsRoutes);
  app.use('/api/authorization', licenseGate, authorizationRoutes);
  app.use('/api/finance', licenseGate, financeRoutes);
  app.use('/api/stocktakes', licenseGate, stocktakeRoutes);
  app.use('/api/purchasing', licenseGate, purchasingRoutes);
  app.use('/api/bom-costing', licenseGate, bomCostingRoutes);
  app.use('/api/bom', licenseGate, bomRoutes);
  app.use('/api/hrm', licenseGate, hrmPayrollRoutes);
  app.use('/api/owner-assist', licenseGate, ownerAssistRoutes);
  app.use('/api/hr', licenseGate, hrRoutes);
  app.use('/api/haccp', licenseGate, haccpRoutes);
  app.use('/api/customer-qr', licenseGate, customerQrRoutes);
  app.use('/api/loyalty', licenseGate, loyaltyRoutes);
  app.use('/api/delivery', licenseGate, deliveryRoutes);
  app.use('/api/tunnel', licenseGate, tunnelRoutes);


  // Tax preview. Priced on every cart change in the prepaid checkout modal, so it
  // has to admit every role that can run a sale; `tax-packs.view-test` (owner and
  // manager) would 403 a cashier mid-checkout, and a 403 makes the API client
  // refresh the whole auth context. Any one of the three sale-facing permissions
  // resolves to the same role set the ungated endpoint had before this migration.
  app.post('/api/tax/preview', licenseGate, requireAnyPermission('pos.use', 'orders.create', 'kitchen.use'), asyncHandler(async (req, res) => {
    const { calculateTaxPreview } = await import('../services/tax');
    calculateTaxPreview(req, res);
  }));

  // Returns active tax categories for product configuration.
  app.get('/api/tax/categories', licenseGate, requirePermission('tax-packs.view-test'), asyncHandler(async (req, res) => {
    try {
      const { getActiveCountryPack, hasConfiguredTaxCategories, previewCategoryRate } = await import('../services/tax');
      const country = getSettingValue('country') || '';
      const businessType = getSettingValue('business_type') || 'restaurant';
      const pack = getActiveCountryPack(country);
      const configurationReady = hasConfiguredTaxCategories(pack, businessType);
      res.json({
        pack_id: pack.id,
        country: pack.country,
        // Categories available only when configuration is ready.
        categories: configurationReady
          ? pack.categories.map((category) => {
            const preview = previewCategoryRate(pack, businessType, category.id);
            return {
              id: category.id,
              label: category.label,
              rate_percent: preview?.percent ?? null,
              rate_label: preview?.label ?? null,
            };
          })
          : [],
        default_category_id: configurationReady ? pack.defaultCategories.product : null,
        configuration_ready: configurationReady,
        unclassified_category_id: pack.unclassifiedCategoryId,
      });
    } catch (error: any) {
      console.error('[API] Internal error:', error);
      res.status(500).json({ error: 'Internal server error' });
    }
  }));

  // Returns cached mobile pairing code or generates fresh code if missing or expired.
  app.get('/api/mobile/pairing-code', licenseGate, requirePermission('mobile-access.manage'), asyncHandler(async (req, res) => {
    try {
      const cached = getCachedPairingCode();
      if (cached) {
        return res.json({
          pairing_code: cached.code,
          expires_at: cached.expiresAt,
          qr_data_url: await QRCode.toDataURL(cached.code, { errorCorrectionLevel: 'M', width: 256 }),
        });
      }
      const { code, expires_at } = await cloudSync.generatePairingCode(false);
      setCachedPairingCode(code, expires_at);
      res.json({
        pairing_code: code,
        expires_at,
        qr_data_url: await QRCode.toDataURL(code, { errorCorrectionLevel: 'M', width: 256 }),
      });
    } catch (error: any) {
      res.status(mobilePairingErrorStatus(error)).json({ error: mobilePairingErrorMessage(error) });
    }
  }));

  // Explicit rotate — disconnects every currently-paired RevFlo device.
  app.post('/api/mobile/rotate-code', licenseGate, requirePermission('mobile-access.manage'), asyncHandler(async (req, res) => {
    try {
      const { code, expires_at } = await cloudSync.generatePairingCode(true);
      setCachedPairingCode(code, expires_at);
      res.json({
        pairing_code: code,
        expires_at,
        qr_data_url: await QRCode.toDataURL(code, { errorCorrectionLevel: 'M', width: 256 }),
      });
    } catch (error: any) {
      res.status(mobilePairingErrorStatus(error)).json({ error: mobilePairingErrorMessage(error) });
    }
  }));

  // Paired RevFlo devices for this store — Settings > Mobile App session list.
  app.get('/api/mobile/devices', licenseGate, requirePermission('mobile-access.manage'), asyncHandler(async (req, res) => {
    try {
      const devices = await cloudSync.listPairedDevices();
      res.json({ devices });
    } catch (error: any) {
      console.error('[API] CoreAdmin request failed:', error);
      res.status(502).json({ error: 'Could not reach CoreAdmin' });
    }
  }));

  // Legacy/flat customer search endpoint (frontend uses this)
  app.get('/api/customers-search', licenseGate, inlineCustomerLookupRateLimit, requirePermission('customers.view'), (req, res) => {
    try {
      const { q } = req.query;
      const rawSearch = String(q || '').trim();
      if (rawSearch.length < 2) {
        return res.json([]);
      }

      const db = getDatabase();
      const digitsSearch = stripPhoneDigits(rawSearch);
      const isPhoneLikeSearch = digitsSearch.length > 0 && !/\p{L}/u.test(rawSearch);
      const searchTerm = `%${rawSearch}%`;
      const phoneDigitsSearch = `REPLACE(phone_digits, '/', '')`;
      const query = isPhoneLikeSearch
        ? `
        SELECT * FROM customers
        WHERE is_active = 1 AND (${phoneDigitsSearch} LIKE ? OR name LIKE ? OR email LIKE ?)
        ORDER BY name LIMIT 20
      `
        : `
        SELECT * FROM customers
        WHERE is_active = 1 AND (name LIKE ? OR email LIKE ?)
        ORDER BY name LIMIT 20
      `;
      const params = isPhoneLikeSearch
        ? [`%${digitsSearch}%`, searchTerm, searchTerm]
        : [searchTerm, searchTerm];

      const customers = db.prepare(query).all(...params) as Array<{ id: number; [key: string]: unknown }>;

      const results = customers.map((c) => ({
        ...parseCustomer(c as Parameters<typeof parseCustomer>[0]),
        wallet_balance: getWalletBalance(c.id),
      }));

      res.json(results);
    } catch (error: any) {
      console.error("[API] Internal error:", error);
      res.status(500).json({ error: "Internal server error" });
    }
  });

  // CRM lookup endpoint (frontend uses this)
  app.get('/api/crm/lookup', licenseGate, inlineCustomerLookupRateLimit, requirePermission('customers.view'), (req, res) => {
    try {
      const { phone, country_code } = req.query;
      if (!phone) {
        return res.status(400).json({ error: 'Phone number required' });
      }

      const db = getDatabase();
      const tenantCountry = getSettingValue('country') || '';
      const parsed = parsePhoneE164(String(phone).trim(), tenantCountry);
      const lookupPhone = parsed ? parsed.e164 : String(phone).trim();
      const phoneDigits = stripPhoneDigits(lookupPhone);

      const customer = db.prepare('SELECT * FROM customers WHERE phone_digits = ?').get(phoneDigits);

      if (customer) {
        res.json({ found: true, customer });
      } else {
        res.json({ found: false, customer: null });
      }
    } catch (error: any) {
      console.error("[API] Internal error:", error);
      res.status(500).json({ error: "Internal server error" });
    }
  });
}
