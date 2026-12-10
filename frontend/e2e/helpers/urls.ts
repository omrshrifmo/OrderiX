const e2eKdsPort = process.env.E2E_KDS_PORT || '3002';
const e2eServerAppPort = process.env.E2E_SERVER_APP_PORT || '3003';

export const E2E_BASE_URL = process.env.E2E_BASE_URL || 'http://127.0.0.1:3001';
export const E2E_KDS_BASE_URL = process.env.E2E_KDS_BASE_URL
  || (process.env.E2E_KDS_PORT ? `http://127.0.0.1:${e2eKdsPort}` : process.env.KDS_BASE_URL)
  || 'http://127.0.0.1:3002';
export const E2E_SERVER_APP_BASE_URL = process.env.E2E_SERVER_APP_BASE_URL
  || `http://127.0.0.1:${e2eServerAppPort}`;

export interface WorkerUrls {
  baseUrl: string;
  kdsUrl: string;
  serverAppUrl: string;
  sentinelUrl: string;
  apiPort: number;
  kdsPort: number;
  serverAppPort: number;
  sentinelPort: number;
}

export function resolveWorkerUrls(workerIndex: number): WorkerUrls {
  const offset = Math.max(0, Math.floor(workerIndex)) * 10;
  const apiPort = 3101 + offset;
  const kdsPort = 3102 + offset;
  const serverAppPort = 3103 + offset;
  const sentinelPort = 3109 + offset;

  return {
    baseUrl: `http://127.0.0.1:${apiPort}`,
    kdsUrl: `http://127.0.0.1:${kdsPort}`,
    serverAppUrl: `http://127.0.0.1:${serverAppPort}`,
    sentinelUrl: `http://127.0.0.1:${sentinelPort}`,
    apiPort,
    kdsPort,
    serverAppPort,
    sentinelPort,
  };
}
