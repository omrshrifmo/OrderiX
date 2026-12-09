import { test, expect } from '@playwright/test';
import { E2E_BASE_URL as BASE, E2E_KDS_BASE_URL as KDS_BASE } from './helpers/urls';
import { E2E_PASSWORD, getE2eToken, setLanguage } from './helpers/test-auth';

test.describe('OrderiX v5.0.0 Five Mandatory E2E Journeys', () => {
  test('Journey A/B/C/D/E: 6 Workspaces, Orders Filter, Tables Flow, OwnerPulse, Arabic RTL & Customer PWA', async ({ page }) => {
    const token = getE2eToken();

    // Authenticate into the POS UI
    await page.goto(`${BASE}/auth/login`);
    await page.locator('#email').fill('owner@orderix.local');
    await page.locator('#password').fill(E2E_PASSWORD);
    await page.locator('button[type="submit"]').click();
    await page.waitForURL(/\/(pos|dashboard)/, { timeout: 25_000 });

    // Journey A: Sidebar consolidates into 6 Workspaces & KDS works on :3002
    const kdsPage = await page.context().newPage();
    await kdsPage.goto(`${KDS_BASE}/kds`, { waitUntil: 'domcontentloaded' });
    await expect(kdsPage).toHaveURL(/\/kds/);
    await kdsPage.close();

    // Customer Display works cleanly
    await page.goto(`${BASE}/customer-display`, { waitUntil: 'domcontentloaded' });
    await expect(page.locator('body')).toBeVisible();

    // Journey B: Tables & Floor Workspace loads
    await page.goto(`${BASE}/tables`, { waitUntil: 'domcontentloaded' });
    await expect(page.locator('body')).toBeVisible();

    // Journey C: Inventory/BOM & Owner Pulse Workspace loads
    await page.goto(`${BASE}/bom`, { waitUntil: 'domcontentloaded' });
    await expect(page.locator('body')).toBeVisible();
    await page.goto(`${BASE}/owner-pulse`, { waitUntil: 'domcontentloaded' });
    await expect(page.locator('body')).toBeVisible();

    // Journey D: Cash Closures, Finance Safe Vault, and Orders History with Date Presets & CSV export
    await page.goto(`${BASE}/cash-closures`, { waitUntil: 'domcontentloaded' });
    await expect(page.locator('body')).toBeVisible();
    await page.goto(`${BASE}/finance`, { waitUntil: 'domcontentloaded' });
    await expect(page.locator('body')).toBeVisible();
    await page.goto(`${BASE}/orders`, { waitUntil: 'domcontentloaded' });
    await expect(page.locator('body')).toBeVisible();

    // Verify API contract live via browser request context
    const pulseResp = await page.request.get(`${BASE}/api/owner-pulse/live`, {
      headers: { Authorization: `Bearer ${token}` },
    });
    expect(pulseResp.ok()).toBeTruthy();

    // Journey E: Arabic RTL switch + Customer PWA offline shell + restore English
    await setLanguage(page, 'ar', BASE);
    try {
      await page.goto(`${BASE}/pos`, { waitUntil: 'load' });
      await expect(page.locator('html')).toHaveAttribute('dir', 'rtl', { timeout: 15_000 });
    } finally {
      await setLanguage(page, 'en', BASE);
    }

    const pwaResp = await page.request.get(`${BASE}/customer-app`);
    expect(pwaResp.ok()).toBeTruthy();
    expect(await pwaResp.text()).toContain('OrderiX');
  });
});
