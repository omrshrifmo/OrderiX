/**
 * Calm sync-status store (Wave B-1 B2).
 *
 * Single source of truth for the offline mutation queue's user-visible
 * state: how many changes are waiting, when the last successful sync
 * happened, and whether the browser currently believes it is online.
 * The axios interceptor and the thin-client queue notify this store; the
 * SyncStatusBar renders it. Replaces per-request "no connection" toasts
 * with one honest, persistent indicator.
 */

export interface SyncStatus {
  pendingCount: number;
  lastSyncMs: number | null;
  online: boolean;
}

type Listener = (status: SyncStatus) => void;

let status: SyncStatus = {
  pendingCount: 0,
  lastSyncMs: null,
  online: typeof navigator === 'undefined' ? true : navigator.onLine,
};
const listeners = new Set<Listener>();

function emit(): void {
  for (const listener of listeners) listener(status);
}

export function getSyncStatus(): SyncStatus {
  return status;
}

export function subscribeSyncStatus(listener: Listener): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function setSyncPendingCount(count: number): void {
  if (count === status.pendingCount) return;
  status = { ...status, pendingCount: Math.max(0, count) };
  emit();
}

export function noteSyncSuccess(): void {
  status = { ...status, lastSyncMs: Date.now(), pendingCount: 0, online: true };
  emit();
}

/** Any successful response proves connectivity; pending queue count is unchanged. */
export function noteSyncActivity(): void {
  status = { ...status, lastSyncMs: Date.now(), online: true };
  emit();
}

export function noteConnectivity(online: boolean): void {
  if (online === status.online) return;
  status = { ...status, online };
  emit();
}

if (typeof window !== 'undefined') {
  window.addEventListener('online', () => noteConnectivity(true));
  window.addEventListener('offline', () => noteConnectivity(false));
}
