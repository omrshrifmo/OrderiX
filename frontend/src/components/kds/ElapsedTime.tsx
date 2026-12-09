'use client';

import { createContext, useContext, useState, type ReactNode } from 'react';
import { parseDbTimestamp } from '@/lib/utils';
import { useVisibilityPolling } from '@/hooks/useVisibilityPolling';

const ElapsedClockContext = createContext<number | null>(null);

function formatElapsed(dateStr: string, nowMs: number): string {
  const timestamp = parseDbTimestamp(dateStr).getTime();
  if (!Number.isFinite(timestamp)) return '—';
  const totalSeconds = Math.max(0, Math.floor((nowMs - timestamp) / 1000));
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  const mm = String(minutes).padStart(2, '0');
  const ss = String(seconds).padStart(2, '0');
  return hours > 0 ? `${hours}:${mm}:${ss}` : `${mm}:${ss}`;
}

/** Shared 1-second visibility-aware clock provider so ElapsedTime leaves share one timer. */
export function ElapsedClockProvider({ children }: { children: ReactNode }) {
  const [nowMs, setNowMs] = useState(() => Date.now());

  useVisibilityPolling(() => {
    setNowMs(Date.now());
  }, { intervalMs: 1000 });

  return (
    <ElapsedClockContext.Provider value={nowMs}>
      {children}
    </ElapsedClockContext.Provider>
  );
}

/** Reads the shared clock timestamp inside ElapsedClockProvider (falls back to standalone local state). */
export function useElapsedClockNow(): number | null {
  return useContext(ElapsedClockContext);
}

function StandaloneElapsedTime({ dateStr }: { dateStr: string }) {
  const [nowMs, setNowMs] = useState(() => Date.now());

  useVisibilityPolling(() => {
    setNowMs(Date.now());
  }, { intervalMs: 1000 });

  return <span>{formatElapsed(dateStr, nowMs)}</span>;
}

/** Renders elapsed time for an order using the shared KDS clock context when present,
 * avoiding per-card intervals and parent re-renders. */
export function ElapsedTime({ dateStr }: { dateStr: string }) {
  const sharedNowMs = useContext(ElapsedClockContext);
  if (sharedNowMs !== null) {
    return <span>{formatElapsed(dateStr, sharedNowMs)}</span>;
  }
  return <StandaloneElapsedTime dateStr={dateStr} />;
}
