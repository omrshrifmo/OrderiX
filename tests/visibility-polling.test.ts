import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { startVisibilityPolling } from '../frontend/src/lib/visibility-polling';

type Listener = () => void;

function createMockDocument(initialState: 'visible' | 'hidden') {
  const listeners = new Set<Listener>();
  const doc = {
    visibilityState: initialState,
    addEventListener(event: string, fn: Listener) {
      if (event === 'visibilitychange') listeners.add(fn);
    },
    removeEventListener(event: string, fn: Listener) {
      if (event === 'visibilitychange') listeners.delete(fn);
    },
    setVisibility(state: 'visible' | 'hidden') {
      doc.visibilityState = state;
      for (const fn of [...listeners]) fn();
    },
    listenerCount() {
      return listeners.size;
    },
  };
  return doc;
}

function walkFiles(dir: string): string[] {
  const results: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...walkFiles(full));
    } else if (/\.(ts|tsx|js|jsx)$/.test(entry.name)) {
      results.push(full);
    }
  }
  return results;
}

async function testVisibilityPauseAndResume(): Promise<void> {
  const origDoc = (globalThis as { document?: unknown }).document;
  const mockDoc = createMockDocument('hidden');
  (globalThis as { document?: unknown }).document = mockDoc;

  try {
    let calls = 0;
    const stop = startVisibilityPolling(
      () => {
        calls += 1;
      },
      { intervalMs: 25, immediate: true },
    );

    assert.equal(mockDoc.listenerCount(), 1, 'visibilitychange listener attached');
    await new Promise((r) => setTimeout(r, 60));
    assert.equal(calls, 0, 'zero calls while document is hidden');

    mockDoc.setVisibility('visible');
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(calls, 1, 'runs immediately when document becomes visible');

    mockDoc.setVisibility('hidden');
    const callsWhenHidden = calls;
    await new Promise((r) => setTimeout(r, 60));
    assert.equal(calls, callsWhenHidden, 'pauses again when hidden');

    stop();
    assert.equal(mockDoc.listenerCount(), 0, 'visibilitychange listener removed on cleanup');
  } finally {
    if (origDoc === undefined) {
      delete (globalThis as { document?: unknown }).document;
    } else {
      (globalThis as { document?: unknown }).document = origDoc;
    }
  }
}

async function testErrorBackoffAndAbortOnHide(): Promise<void> {
  const origDoc = (globalThis as { document?: unknown }).document;
  const mockDoc = createMockDocument('visible');
  (globalThis as { document?: unknown }).document = mockDoc;

  try {
    const timestamps: number[] = [];
    let shouldFail = true;
    const stop = startVisibilityPolling(
      () => {
        timestamps.push(Date.now());
        if (shouldFail) throw new Error('boom');
      },
      { intervalMs: 20, immediate: true, maxBackoffMs: 80 },
    );

    await new Promise((r) => setTimeout(r, 190));
    stop();

    // Immediate (0ms) -> error #1 -> +40ms -> error #2 -> +80ms -> error #3 -> +80ms
    assert.ok(timestamps.length >= 3 && timestamps.length <= 4, `backoff reduced poll count (got ${timestamps.length})`);
    const firstGap = timestamps[1] - timestamps[0];
    const secondGap = timestamps[2] - timestamps[1];
    assert.ok(secondGap >= firstGap, `backoff delay grows on consecutive errors (${firstGap}ms -> ${secondGap}ms)`);

    // Verify AbortSignal aborts when tab hides during an in-flight call
    let observedAbort = false;
    const stopAbort = startVisibilityPolling(
      (signal) =>
        new Promise<void>((resolve) => {
          signal.addEventListener('abort', () => {
            observedAbort = true;
            resolve();
          });
        }),
      { intervalMs: 50, immediate: true },
    );
    await new Promise((r) => setTimeout(r, 15));
    mockDoc.setVisibility('hidden');
    await new Promise((r) => setTimeout(r, 15));
    stopAbort();
    assert.equal(observedAbort, true, 'in-flight poll signal aborted on hidden');
  } finally {
    if (origDoc === undefined) {
      delete (globalThis as { document?: unknown }).document;
    } else {
      (globalThis as { document?: unknown }).document = origDoc;
    }
  }
}

function testStaticInvariants(): void {
  const frontendSrc = path.join(process.cwd(), 'frontend/src');
  const setIntervalHits: string[] = [];
  for (const file of walkFiles(frontendSrc)) {
    const content = fs.readFileSync(file, 'utf8');
    if (/\bsetInterval\b/.test(content)) {
      setIntervalHits.push(path.relative(process.cwd(), file));
    }
  }
  assert.deepEqual(setIntervalHits, [], `no setInterval polling loops remain in frontend/src: ${setIntervalHits.join(', ')}`);

  const elapsedSrc = fs.readFileSync(path.join(frontendSrc, 'components/kds/ElapsedTime.tsx'), 'utf8');
  assert.match(elapsedSrc, /createContext/, 'ElapsedTime uses React context');
  assert.match(elapsedSrc, /ElapsedClockProvider/, 'ElapsedTime exports ElapsedClockProvider');

  const workspaceSrc = fs.readFileSync(path.join(frontendSrc, 'components/kds/KdsWorkspace.tsx'), 'utf8');
  assert.match(workspaceSrc, /<ElapsedClockProvider>/, 'KdsWorkspace wraps views in ElapsedClockProvider');

  const callCenterSrc = fs.readFileSync(path.join(frontendSrc, 'app/(dashboard)/call-center/page.tsx'), 'utf8');
  assert.match(callCenterSrc, /function DriveThruTicketCard/, 'call-center isolates 1s clock in DriveThruTicketCard leaf');

  const customerDisplaySrc = fs.readFileSync(path.join(frontendSrc, 'app/customer-display/page.tsx'), 'utf8');
  assert.match(customerDisplaySrc, /function SyncCountdown/, 'customer-display isolates 1s countdown in SyncCountdown leaf');
  assert.match(customerDisplaySrc, /function CustomerDisplayElapsedTimer/, 'customer-display isolates 1s elapsed timer in leaf');
}

async function main(): Promise<void> {
  await testVisibilityPauseAndResume();
  await testErrorBackoffAndAbortOnHide();
  testStaticInvariants();
  console.log('✅ Visibility polling & clock isolation tests passed');
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
