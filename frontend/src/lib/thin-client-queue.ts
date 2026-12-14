/**
 * ThinClient IndexedDB offline mutation queue.
 * Persists queued mutations locally while offline and replays them with
 * `Idempotency-Key` headers backed by SQLite `idempotency_keys` on reconnect.
 */

export interface QueuedMutation {
  idempotencyKey: string;
  method: 'POST' | 'PUT' | 'PATCH' | 'DELETE';
  url: string;
  body?: unknown;
  createdAtMs: number;
}

const DB_NAME = 'orderix_thin_client';
const STORE_NAME = 'offline_mutations';
const memoryFallback = new Map<string, QueuedMutation>();

function createIdempotencyKey(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, (c) => {
    const r = (Math.random() * 16) | 0;
    return (c === 'x' ? r : (r & 0x3) | 0x8).toString(16);
  });
}

function openQueueDb(): Promise<IDBDatabase | null> {
  if (typeof window === 'undefined' || typeof window.indexedDB === 'undefined') {
    return Promise.resolve(null);
  }
  return new Promise((resolve) => {
    const req = window.indexedDB.open(DB_NAME, 1);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(STORE_NAME)) {
        db.createObjectStore(STORE_NAME, { keyPath: 'idempotencyKey' });
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => resolve(null);
  });
}

export async function enqueueOfflineMutation(
  mutation: Omit<QueuedMutation, 'idempotencyKey' | 'createdAtMs'> & { idempotencyKey?: string },
): Promise<QueuedMutation> {
  const entry: QueuedMutation = {
    idempotencyKey: mutation.idempotencyKey || createIdempotencyKey(),
    method: mutation.method,
    url: mutation.url,
    body: mutation.body,
    createdAtMs: Date.now(),
  };

  const db = await openQueueDb();
  if (!db) {
    memoryFallback.set(entry.idempotencyKey, entry);
    notifyQueueChanged();
    return entry;
  }

  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, 'readwrite');
    tx.objectStore(STORE_NAME).put(entry);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
  db.close();
  notifyQueueChanged();
  return entry;
}

function notifyQueueChanged(): void {
  void import('./sync-status').then((m) =>
    listOfflineMutations().then((items) => m.setSyncPendingCount(items.length)).catch(() => undefined),
  ).catch(() => undefined);
}

export async function listOfflineMutations(): Promise<QueuedMutation[]> {
  const db = await openQueueDb();
  if (!db) {
    return Array.from(memoryFallback.values()).sort((a, b) => a.createdAtMs - b.createdAtMs);
  }
  const items = await new Promise<QueuedMutation[]>((resolve) => {
    const tx = db.transaction(STORE_NAME, 'readonly');
    const req = tx.objectStore(STORE_NAME).getAll();
    req.onsuccess = () => resolve((req.result as QueuedMutation[]) || []);
    req.onerror = () => resolve([]);
  });
  db.close();
  return items.sort((a, b) => a.createdAtMs - b.createdAtMs);
}

async function removeOfflineMutation(idempotencyKey: string): Promise<void> {
  const db = await openQueueDb();
  if (!db) {
    memoryFallback.delete(idempotencyKey);
    return;
  }
  await new Promise<void>((resolve) => {
    const tx = db.transaction(STORE_NAME, 'readwrite');
    tx.objectStore(STORE_NAME).delete(idempotencyKey);
    tx.oncomplete = () => resolve();
    tx.onerror = () => resolve();
  });
  db.close();
}

export async function drainOfflineQueue(
  sender: (entry: QueuedMutation, headers: Record<string, string>) => Promise<{ ok: boolean; status: number }>,
): Promise<{ replayed: number; remaining: number }> {
  const queued = await listOfflineMutations();
  let replayed = 0;
  for (const entry of queued) {
    const headers = { 'Idempotency-Key': entry.idempotencyKey };
    try {
      const res = await sender(entry, headers);
      if (res.ok || res.status === 409) {
        await removeOfflineMutation(entry.idempotencyKey);
        replayed += 1;
      } else {
        break;
      }
    } catch {
      break;
    }
  }
  const remaining = (await listOfflineMutations()).length;
  if (replayed > 0) {
    void import('./sync-status').then((m) => {
      m.setSyncPendingCount(remaining);
      if (remaining === 0) m.noteSyncSuccess();
    }).catch(() => undefined);
  }
  return { replayed, remaining };
}

export function registerThinClientReconnectSync(
  sender: (entry: QueuedMutation, headers: Record<string, string>) => Promise<{ ok: boolean; status: number }>,
): () => void {
  if (typeof window === 'undefined') return () => {};
  const onOnline = () => {
    void drainOfflineQueue(sender);
  };
  window.addEventListener('online', onOnline);
  return () => window.removeEventListener('online', onOnline);
}
