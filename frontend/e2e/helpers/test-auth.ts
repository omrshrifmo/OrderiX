import { type APIRequestContext, Page, expect } from '@playwright/test';
import * as crypto from 'crypto';
import { E2E_BASE_URL } from './urls';

export const E2E_JWT_SECRET = process.env.JWT_SECRET || 'e2e-test-secret';
export const E2E_PASSWORD = process.env.E2E_PASSWORD || 'E2ePass123!';

export type E2eRole = 'owner' | 'manager' | 'cashier' | 'server' | 'chef';

export const E2E_OWNER_EMAIL = process.env.E2E_OWNER_EMAIL || 'owner@flo.local';
export const E2E_MANAGER_EMAIL = process.env.E2E_MANAGER_EMAIL || 'manager@flo.local';
export const E2E_CASHIER_EMAIL = process.env.E2E_CASHIER_EMAIL || 'cashier@flo.local';
export const E2E_SERVER_EMAIL = process.env.E2E_SERVER_EMAIL || 'server@flo.local';
export const E2E_CHEF_EMAIL = process.env.E2E_CHEF_EMAIL || 'chef@flo.local';

export const E2E_ROLE_DEFAULTS: Record<E2eRole, { userId: string; email: string }> = {
  owner: { userId: 'e2e-owner', email: E2E_OWNER_EMAIL },
  manager: { userId: 'e2e-manager', email: E2E_MANAGER_EMAIL },
  cashier: { userId: 'e2e-cashier', email: E2E_CASHIER_EMAIL },
  server: { userId: 'e2e-server', email: E2E_SERVER_EMAIL },
  chef: { userId: 'e2e-chef', email: E2E_CHEF_EMAIL },
};

function base64Url(data: string | Buffer): string {
  return Buffer.from(data).toString('base64url');
}

export function getRoleEmailCandidates(role: E2eRole): string[] {
  const configured = E2E_ROLE_DEFAULTS[role].email;
  const orderixEmail = `${role}@orderix.local`;
  const floEmail = `${role}@flo.local`;
  return Array.from(new Set([configured, orderixEmail, floEmail]));
}

/**
 * Generates an authoritative test JWT for E2E setup and teardown tasks
 * without requiring UI interaction or hardcoded network login requests.
 */
export function getE2eToken(
  userId = 'e2e-owner',
  email = E2E_OWNER_EMAIL,
  role = 'owner',
): string {
  const header = base64Url(JSON.stringify({ alg: 'HS256', typ: 'JWT' }));
  const payload = base64Url(
    JSON.stringify({
      userId,
      email,
      role,
      iat: Math.floor(Date.now() / 1000),
      exp: Math.floor(Date.now() / 1000) + 3600,
    }),
  );
  const signature = base64Url(
    crypto.createHmac('sha256', E2E_JWT_SECRET).update(`${header}.${payload}`).digest(),
  );
  return `${header}.${payload}.${signature}`;
}

export function getRoleToken(
  role: E2eRole,
  options?: { userId?: string; email?: string },
): string {
  const defaults = E2E_ROLE_DEFAULTS[role];
  return getE2eToken(
    options?.userId ?? defaults.userId,
    options?.email ?? defaults.email,
    role,
  );
}

export interface ApiLoginResult {
  status: number;
  ok: boolean;
  token: string | null;
  user: Record<string, unknown> | null;
  body: Record<string, unknown> | null;
}

export async function loginViaApi(
  request: APIRequestContext,
  baseUrl: string,
  email: string,
  password = E2E_PASSWORD,
): Promise<ApiLoginResult> {
  const target = `${baseUrl.replace(/\/$/, '')}/api/auth/login`;
  const res = await request.post(target, {
    data: { email, password },
  });
  let parsed: Record<string, unknown> | null = null;
  try {
    parsed = (await res.json()) as Record<string, unknown>;
  } catch {
    parsed = null;
  }
  const token =
    parsed && typeof parsed.token === 'string'
      ? parsed.token
      : null;
  const user =
    parsed && typeof parsed.user === 'object' && parsed.user !== null
      ? (parsed.user as Record<string, unknown>)
      : null;
  return {
    status: res.status(),
    ok: res.ok(),
    token,
    user,
    body: parsed,
  };
}

export async function loginAsRoleViaApi(
  request: APIRequestContext,
  baseUrl: string,
  role: E2eRole,
  password = E2E_PASSWORD,
): Promise<ApiLoginResult> {
  const candidates = getRoleEmailCandidates(role);
  let lastResult: ApiLoginResult = {
    status: 0,
    ok: false,
    token: null,
    user: null,
    body: null,
  };
  for (const candidate of candidates) {
    lastResult = await loginViaApi(request, baseUrl, candidate, password);
    if (lastResult.ok && lastResult.token) {
      return lastResult;
    }
    if (lastResult.status !== 401 && lastResult.status !== 404) {
      return lastResult;
    }
  }
  return lastResult;
}

/**
 * Sets the active tenant language on both backend API and frontend local storage,
 * asserting that the API update succeeds. Guarantees that teardown never silently
 * leaves the shared database with contaminated state.
 */
export async function setLanguage(
  page: Page,
  value: string,
  base = E2E_BASE_URL,
): Promise<void> {
  const token =
    (await page.evaluate(() => localStorage.getItem('token')).catch(() => null)) ||
    getE2eToken();

  const res = await page.request.put(`${base}/api/settings/language`, {
    headers: { Authorization: `Bearer ${token}` },
    data: { value },
  });
  expect(
    res.ok(),
    `setting language=${value} on ${base} must succeed (got status ${res.status()})`,
  ).toBeTruthy();

  await page.evaluate((lang) => {
    try {
      const raw = localStorage.getItem('pos-settings');
      const parsed = raw ? JSON.parse(raw) : { state: {} };
      parsed.state = { ...parsed.state, language: lang };
      localStorage.setItem('pos-settings', JSON.stringify(parsed));
    } catch {}
  }, value).catch(() => {});
}

export interface PageBusinessSettingsOverrides {
  billing_type?: 'prepaid' | 'postpaid';
  tables_required?: boolean;
  language?: string;
}

/**
 * Scopes business settings and tenant language overrides to a single Playwright
 * page so parallel workers sharing one E2E server never race on global DB rows.
 */
export async function isolatePageBusinessSettings(
  page: Page,
  overrides: PageBusinessSettingsOverrides,
): Promise<void> {
  await page.route('**/api/settings/business', async (route) => {
    try {
      if (route.request().method() !== 'GET') {
        await route.continue();
        return;
      }
      const response = await route.fetch();
      const contentType = response.headers()['content-type'] || '';
      if (!contentType.includes('application/json')) {
        await route.fulfill({ response });
        return;
      }
      const json = (await response.json()) as Record<string, unknown>;
      await route.fulfill({ response, json: { ...json, ...overrides } });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (/disposed|already handled|closed|aborted/i.test(msg)) return;
      throw err;
    }
  });

  if (overrides.language) {
    await page.route(/\/api\/auth\/(login|me)$/, async (route) => {
      try {
        const lang = overrides.language;
        const response = await route.fetch();
        const contentType = response.headers()['content-type'] || '';
        if (!contentType.includes('application/json') || !lang) {
          await route.fulfill({ response });
          return;
        }
        const json = (await response.json()) as Record<string, unknown>;
        if (Array.isArray(json.tenants)) {
          json.tenants = json.tenants.map((t) =>
            t && typeof t === 'object' ? { ...(t as Record<string, unknown>), language: lang } : t,
          );
        }
        if (json.tenant && typeof json.tenant === 'object') {
          json.tenant = { ...(json.tenant as Record<string, unknown>), language: lang };
        }
        await route.fulfill({ response, json });
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        if (/disposed|already handled|closed|aborted/i.test(msg)) return;
        throw err;
      }
    });
  }
}
