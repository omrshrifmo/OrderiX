import { test, expect, Page } from '@playwright/test';
import * as path from 'path';
import * as fs from 'fs';
import * as os from 'os';
import { E2E_BASE_URL as BASE } from './helpers/urls';

const EVIDENCE_DIR =
  process.env.EVIDENCE_DIR ||
  path.join(os.tmpdir(), 'no-mistakes-evidence', '01M0D6PY3HABMDFH71W637DKE8');

async function captureScreenshot(page: Page, filename: string): Promise<void> {
  if (!fs.existsSync(EVIDENCE_DIR)) {
    fs.mkdirSync(EVIDENCE_DIR, { recursive: true });
  }
  await page.screenshot({ path: path.join(EVIDENCE_DIR, filename), fullPage: true });
}

import { E2E_PASSWORD } from './helpers/test-auth';

async function login(page: Page, email: string): Promise<void> {
  await page.goto(`${BASE}/auth/login`);
  await page.locator('#email').fill(email);
  await page.locator('#password').fill(E2E_PASSWORD);
  await page.locator('button[type="submit"]').click();
  await page.waitForURL('**/pos/**', { timeout: 20000 });
  await page.waitForFunction(() => !!localStorage.getItem('token'));
}

test('Batch 5C Pages (Dashboard, Orders, Tables, Customers, OrderHistoryGrid) render correctly in English and Persian', async ({ page }) => {
  test.setTimeout(90_000);

  // Isolate UI language per test context so parallel workers never clobber
  // the shared database language setting mid-run.
  let activeLanguage = 'en';
  await page.route(/\/api\/auth\/(login|me)$/, async (route) => {
    const response = await route.fetch();
    const contentType = response.headers()['content-type'] || '';
    if (!contentType.includes('application/json')) {
      await route.fulfill({ response });
      return;
    }
    const json = (await response.json()) as Record<string, unknown>;
    if (Array.isArray(json.tenants)) {
      json.tenants = json.tenants.map((t) =>
        t && typeof t === 'object' ? { ...(t as Record<string, unknown>), language: activeLanguage } : t,
      );
    }
    if (json.tenant && typeof json.tenant === 'object') {
      json.tenant = { ...(json.tenant as Record<string, unknown>), language: activeLanguage };
    }
    await route.fulfill({ response, json });
  });

  const setLocalLanguage = async (lang: string): Promise<void> => {
    activeLanguage = lang;
    await page.evaluate((nextLang) => {
      try {
        const raw = localStorage.getItem('pos-settings');
        const parsed = raw ? JSON.parse(raw) : { state: {} };
        parsed.state = { ...parsed.state, language: nextLang };
        localStorage.setItem('pos-settings', JSON.stringify(parsed));

        const tenantRaw = localStorage.getItem('tenant');
        if (tenantRaw) {
          const tenant = JSON.parse(tenantRaw);
          if (tenant && typeof tenant === 'object') {
            tenant.language = nextLang;
            localStorage.setItem('tenant', JSON.stringify(tenant));
          }
        }
      } catch {}
    }, lang).catch(() => {});
  };

  await login(page, 'owner@orderix.local');

  // ==========================================
  // 1. ENGLISH (EN) BASELINE
  // ==========================================
  await setLocalLanguage('en');

  // 1a. Dashboard (EN) -> redirects/renders Owner Pulse
  await page.goto(`${BASE}/dashboard`);
  await expect(page.locator('html')).toHaveAttribute('dir', 'ltr');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Owner Pulse & Sovereign Fleet');
  await captureScreenshot(page, 'dashboard-en.png');

  // 1b. Orders (EN)
  await page.goto(`${BASE}/orders`);
  await expect(page.locator('html')).toHaveAttribute('dir', 'ltr');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Orders');
  await expect(page.getByPlaceholder('Search by order number, name, or phone…')).toBeVisible();
  await captureScreenshot(page, 'orders-en.png');

  // 1c. Tables (EN)
  await page.goto(`${BASE}/tables`);
  await expect(page.locator('html')).toHaveAttribute('dir', 'ltr');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Tables');
  // The default view is the list; switch to the floor plan second view.
  await page.getByRole('button', { name: 'Floor plan' }).click();
  await expect(page.getByRole('button', { name: 'Edit layout' })).toBeVisible();
  await captureScreenshot(page, 'tables-en.png');

  // 1d. Customers (EN)
  await page.goto(`${BASE}/customers`);
  await expect(page.locator('html')).toHaveAttribute('dir', 'ltr');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Customers');
  await expect(page.getByText('Add Customer')).toBeVisible();
  await captureScreenshot(page, 'customers-en.png');

  // ==========================================
  // 2. PERSIAN (FA) RTL
  // ==========================================
  try {
    await setLocalLanguage('fa');

    // 2a. Dashboard (FA)
    await page.goto(`${BASE}/dashboard`);
    await expect(page.locator('html')).toHaveAttribute('dir', 'rtl');
    await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
    await captureScreenshot(page, 'dashboard-fa.png');

    // 2b. Orders (FA)
    await page.goto(`${BASE}/orders`);
    await expect(page.locator('html')).toHaveAttribute('dir', 'rtl');
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('سفارش‌ها');
    await expect(page.getByPlaceholder('بر پایه شماره سفارش، نام یا تلفن جستجو کنید…')).toBeVisible();
    await captureScreenshot(page, 'orders-fa.png');

    // 2c. Tables (FA)
    await page.goto(`${BASE}/tables`);
    await expect(page.locator('html')).toHaveAttribute('dir', 'rtl');
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('میزها');
    await page.getByRole('button', { name: 'نقشه سالن' }).click();
    await expect(page.getByRole('button', { name: 'ویرایش چیدمان' })).toBeVisible();
    await captureScreenshot(page, 'tables-fa.png');

    // 2d. Customers (FA)
    await page.goto(`${BASE}/customers`);
    await expect(page.locator('html')).toHaveAttribute('dir', 'rtl');
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('مشتریان');
    await expect(page.getByText('افزودن مشتری').first()).toBeVisible();
    await captureScreenshot(page, 'customers-fa.png');

  } finally {
    await setLocalLanguage('en');
  }
});
