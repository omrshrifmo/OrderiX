import { defineConfig, devices } from '@playwright/test';
import { E2E_BASE_URL, E2E_KDS_BASE_URL, E2E_SERVER_APP_BASE_URL } from './e2e/helpers/urls';
import path from 'node:path';

const useExternalServer = process.env.E2E_USE_EXTERNAL_SERVER === '1';
const useLegacySingleServer = process.env.E2E_LEGACY_SINGLE_SERVER === '1';

// Loopback health probes / browser navigations must bypass any ambient
// HTTP(S)_PROXY — otherwise the proxy answers the /api/health probe itself
// (400) and Playwright believes a server that never bound is "available".
if (!process.env.NO_PROXY && !process.env.no_proxy) {
  process.env.NO_PROXY = '127.0.0.1,localhost';
  process.env.no_proxy = '127.0.0.1,localhost';
}

// E2E-only storage state: pre-seed the "What's New" localStorage flag so the
// (dashboard) layout's version-gated modal never intercepts clicks in specs.
// Next.js persists it under the app origin (127.0.0.1:3001).
const e2eStorageState = {
  origins: [
    {
      origin: 'http://127.0.0.1:3001',
      localStorage: [{ name: 'orderix:lastSeenVersion', value: '6.3.2' }],
    },
  ],
  cookies: [],
};

export default defineConfig({
  testDir: './e2e',
  testMatch: /.*\.spec\.ts/,
  testIgnore: /.*\.electron\.spec\.ts/,
  workers: process.env.E2E_WORKERS ? Number(process.env.E2E_WORKERS) : 4,
  retries: process.env.CI ? 1 : 0,
  use: {
    trace: 'on-first-retry', // Upload traces for debugging CI flakes
    storageState: e2eStorageState,
  },
  ...(!useExternalServer && useLegacySingleServer
    ? {
        webServer: {
          command: 'node tests/e2e-server.cjs',
          // The server app starts last, so its health endpoint is the browser
          // harness's all-services-ready barrier.
          url: `${E2E_SERVER_APP_BASE_URL}/api/health`,
          reuseExistingServer: !process.env.CI,
          timeout: 120_000,
          cwd: path.resolve(__dirname, '..'),
          env: {
            ...process.env,
            E2E_TASK_LOCAL_PORTS: '1',
            E2E_BASE_URL,
            E2E_KDS_BASE_URL,
            E2E_SERVER_APP_BASE_URL,
          },
        },
      }
    : {}),
  projects: [
    {
      name: 'auth-rbac',
      testMatch: /tier1-2-auth-rbac-o1\.spec\.ts/,
      use: { ...devices['Desktop Chrome'] },
    },
    {
      name: 'pos-cash-orders',
      testMatch: /tier1-2-pos-cash-refund-zreport\.spec\.ts/,
      use: { ...devices['Desktop Chrome'] },
    },
    {
      name: 'kds-public-lite',
      testMatch: /tier1-2-kds-public-lite\.spec\.ts/,
      use: { ...devices['Desktop Chrome'] },
    },
    {
      name: 'visual-matrix',
      testMatch: /visual-matrix\.spec\.ts/,
      use: { ...devices['Desktop Chrome'] },
    },
    {
      name: 'perf-clock',
      testMatch: /perf-hidden-tab-clock\.spec\.ts/,
      use: { ...devices['Desktop Chrome'] },
    },
    {
      name: 'tier3-tier4',
      testMatch: /tier3-pairwise-workflows\.spec\.ts|tier4-shift-scenarios\.spec\.ts/,
      use: { ...devices['Desktop Chrome'] },
    },
    {
      name: 'legacy-e2e',
      testIgnore: [
        /.*\.electron\.spec\.ts/,
        /tier1-2-.*\.spec\.ts/,
        /tier3-.*\.spec\.ts/,
        /tier4-.*\.spec\.ts/,
        /visual-matrix\.spec\.ts/,
        /perf-hidden-tab-clock\.spec\.ts/,
      ],
      use: { ...devices['Desktop Chrome'], baseURL: E2E_BASE_URL },
    },
  ],
});
