import { test as base, expect } from '@playwright/test';
import { spawn, type ChildProcess } from 'node:child_process';
import * as fs from 'node:fs';
import * as http from 'node:http';
import * as os from 'node:os';
import * as path from 'node:path';
import {
  E2E_BASE_URL,
  E2E_KDS_BASE_URL,
  E2E_SERVER_APP_BASE_URL,
  resolveWorkerUrls,
} from './urls';

export interface WorkerServerEnv {
  baseUrl: string;
  kdsUrl: string;
  serverAppUrl: string;
  sentinelUrl: string;
  dataDir: string;
  workerIndex: number;
}

const REPO_ROOT = path.resolve(__dirname, '..', '..', '..');

function httpGetStatus(urlStr: string): Promise<number> {
  return new Promise((resolve) => {
    const req = http.get(urlStr, { timeout: 1500 }, (res) => {
      res.resume();
      resolve(res.statusCode ?? 0);
    });
    req.on('error', () => resolve(0));
    req.on('timeout', () => {
      req.destroy();
      resolve(0);
    });
  });
}

async function waitForHealth(
  urls: string[],
  child: ChildProcess,
  outputTail: () => string,
  timeoutMs = 120_000,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(
        `Worker server exited early with code ${child.exitCode}.\nOutput:\n${outputTail()}`,
      );
    }
    const statuses = await Promise.all(urls.map((u) => httpGetStatus(u)));
    if (statuses.every((s) => s >= 200 && s < 400)) {
      return;
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error(
    `Timed out waiting ${timeoutMs}ms for worker server health (${urls.join(', ')}).\nOutput:\n${outputTail()}`,
  );
}

async function stopChild(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null) return;
  await new Promise<void>((resolve) => {
    const forceTimer = setTimeout(() => {
      if (child.exitCode === null) {
        child.kill('SIGKILL');
      }
      resolve();
    }, 5000);

    child.once('exit', () => {
      clearTimeout(forceTimer);
      resolve();
    });
    child.kill('SIGTERM');
  });
}

function resolveRustCliBinary(): string {
  if (process.env.ORDERIX_CLI_BIN) {
    return process.env.ORDERIX_CLI_BIN;
  }
  const releaseBin = path.join(REPO_ROOT, 'target', 'release', 'orderix-cli');
  if (fs.existsSync(releaseBin)) return releaseBin;
  const debugBin = path.join(REPO_ROOT, 'target', 'debug', 'orderix-cli');
  if (fs.existsSync(debugBin)) return debugBin;
  return 'orderix-cli';
}

export const test = base.extend<{ baseURL: string }, { serverEnv: WorkerServerEnv }>({
  serverEnv: [
    async ({}, use, workerInfo) => {
      const workerIndex = workerInfo.parallelIndex;
      const useExternal =
        process.env.E2E_USE_EXTERNAL_SERVER === '1' ||
        process.env.E2E_LEGACY_SINGLE_SERVER === '1';

      if (useExternal) {
        // eslint-disable-next-line react-hooks/rules-of-hooks
        await use({
          baseUrl: E2E_BASE_URL,
          kdsUrl: E2E_KDS_BASE_URL,
          serverAppUrl: E2E_SERVER_APP_BASE_URL,
          sentinelUrl: process.env.E2E_SENTINEL_BASE_URL || 'http://127.0.0.1:3009',
          dataDir: process.env.ORDERIX_DATA_DIR || '',
          workerIndex,
        });
        return;
      }

      const urls = resolveWorkerUrls(workerIndex);
      const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), `orderix-e2e-w${workerIndex}-`));
      const useRust = process.env.E2E_SERVER_BACKEND === 'rust';

      const childEnv: NodeJS.ProcessEnv = {
        ...process.env,
        NODE_ENV: 'test',
        ORDERIX_PACKAGED: '1',
        ORDERIX_DATA_DIR: dataDir,
        E2E_TASK_LOCAL_PORTS: '1',
        E2E_BASE_URL: urls.baseUrl,
        E2E_KDS_BASE_URL: urls.kdsUrl,
        E2E_SERVER_APP_BASE_URL: urls.serverAppUrl,
        PORT: String(urls.apiPort),
        KDS_PORT: String(urls.kdsPort),
        SERVER_APP_PORT: String(urls.serverAppPort),
        ORDERIX_API_PORT: String(urls.apiPort),
        ORDERIX_KDS_PORT: String(urls.kdsPort),
        ORDERIX_PWA_PORT: String(urls.serverAppPort),
        ORDERIX_SENTINEL_PORT: String(urls.sentinelPort),
        ORDERIX_FRONTEND_DIR:
          process.env.ORDERIX_FRONTEND_DIR || path.join(REPO_ROOT, 'frontend', 'out'),
        NO_PROXY: '127.0.0.1,localhost',
        no_proxy: '127.0.0.1,localhost',
      };

      const cmd = useRust ? resolveRustCliBinary() : process.execPath;
      const args = useRust
        ? [
            'serve',
            '--db',
            path.join(dataDir, 'orderix.db'),
            '--data-dir',
            dataDir,
            '--e2e-seed',
            '--api-port',
            String(urls.apiPort),
            '--kds-port',
            String(urls.kdsPort),
            '--pwa-port',
            String(urls.serverAppPort),
            '--sentinel-port',
            String(urls.sentinelPort),
          ]
        : [path.join(REPO_ROOT, 'tests', 'e2e-server.cjs')];

      const child = spawn(cmd, args, {
        cwd: REPO_ROOT,
        env: childEnv,
        stdio: ['ignore', 'pipe', 'pipe'],
      });

      const logs: string[] = [];
      const appendLog = (chunk: Buffer) => {
        logs.push(chunk.toString('utf8'));
        if (logs.length > 60) logs.shift();
      };
      child.stdout?.on('data', appendLog);
      child.stderr?.on('data', appendLog);

      const healthUrls = useRust
        ? [`${urls.baseUrl}/api/health`, `${urls.kdsUrl}/api/health`, `${urls.serverAppUrl}/health`]
        : [`${urls.baseUrl}/api/health`, `${urls.serverAppUrl}/api/health`];

      try {
        await waitForHealth(healthUrls, child, () => logs.join(''));
        // eslint-disable-next-line react-hooks/rules-of-hooks
        await use({
          baseUrl: urls.baseUrl,
          kdsUrl: urls.kdsUrl,
          serverAppUrl: urls.serverAppUrl,
          sentinelUrl: urls.sentinelUrl,
          dataDir,
          workerIndex,
        });
      } finally {
        await stopChild(child);
        try {
          fs.rmSync(dataDir, { recursive: true, force: true });
        } catch {
          // Best-effort temp cleanup
        }
      }
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ serverEnv }, use) => {
    // eslint-disable-next-line react-hooks/rules-of-hooks
    await use(serverEnv.baseUrl);
  },
});

export { expect };
