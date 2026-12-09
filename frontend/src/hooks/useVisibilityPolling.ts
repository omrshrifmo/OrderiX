'use client';

import { useEffect, useRef } from 'react';
import {
  startVisibilityPolling,
  type PollCallback,
  type VisibilityPollingOptions,
} from '@/lib/visibility-polling';

export type { PollCallback, VisibilityPollingOptions };

export interface UseVisibilityPollingOptions extends VisibilityPollingOptions {
  /** Whether polling is currently active. Defaults to true. */
  enabled?: boolean;
}

/**
 * Runs a polling callback at `intervalMs`, pausing while `document.visibilityState === 'hidden'`,
 * backing off exponentially on errors, and resuming when the tab becomes visible.
 */
export function useVisibilityPolling(
  callback: PollCallback,
  options: UseVisibilityPollingOptions,
): void {
  const {
    intervalMs,
    enabled = true,
    immediate = false,
    pauseWhenHidden = true,
    runOnVisible = true,
    backoffMultiplier = 2,
    maxBackoffMs,
  } = options;

  const callbackRef = useRef<PollCallback>(callback);
  useEffect(() => {
    callbackRef.current = callback;
  });

  useEffect(() => {
    if (!enabled) return;
    return startVisibilityPolling((signal) => callbackRef.current(signal), {
      intervalMs,
      immediate,
      pauseWhenHidden,
      runOnVisible,
      backoffMultiplier,
      maxBackoffMs,
    });
  }, [
    enabled,
    intervalMs,
    immediate,
    pauseWhenHidden,
    runOnVisible,
    backoffMultiplier,
    maxBackoffMs,
  ]);
}
