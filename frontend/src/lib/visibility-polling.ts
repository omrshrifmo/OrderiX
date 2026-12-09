export interface VisibilityPollingOptions {
  /** Base polling interval in milliseconds. */
  intervalMs: number;
  /** Run immediately when started (if visible). Defaults to false. */
  immediate?: boolean;
  /** Pause polling while document.visibilityState === 'hidden'. Defaults to true. */
  pauseWhenHidden?: boolean;
  /** Trigger an immediate poll when visibility returns to visible. Defaults to true. */
  runOnVisible?: boolean;
  /** Exponential backoff multiplier on consecutive failures. Defaults to 2. */
  backoffMultiplier?: number;
  /** Maximum backoff delay in ms. Defaults to Math.max(intervalMs * 8, 60_000). */
  maxBackoffMs?: number;
}

export type PollCallback = (signal: AbortSignal) => void | boolean | Promise<void | boolean>;

/**
 * Starts a visibility-aware polling loop with exponential backoff on errors.
 * Returns a cleanup function that aborts any in-flight poll and clears timers.
 */
export function startVisibilityPolling(
  callback: PollCallback,
  options: VisibilityPollingOptions,
): () => void {
  const {
    intervalMs,
    immediate = false,
    pauseWhenHidden = true,
    runOnVisible = true,
    backoffMultiplier = 2,
    maxBackoffMs = Math.max(intervalMs * 8, 60_000),
  } = options;

  let stopped = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let inFlightController: AbortController | null = null;
  let running = false;
  let consecutiveErrors = 0;

  const isHidden = (): boolean => {
    if (!pauseWhenHidden || typeof document === 'undefined') return false;
    return document.visibilityState === 'hidden';
  };

  const clearTimer = () => {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  };

  const getNextDelay = (): number => {
    if (consecutiveErrors === 0) return intervalMs;
    return Math.min(maxBackoffMs, intervalMs * Math.pow(backoffMultiplier, consecutiveErrors));
  };

  const scheduleNext = () => {
    if (stopped || isHidden()) return;
    clearTimer();
    timer = setTimeout(() => {
      timer = null;
      void execute();
    }, getNextDelay());
  };

  const execute = async () => {
    if (stopped || isHidden() || running) return;
    running = true;
    const controller = new AbortController();
    inFlightController = controller;
    let succeeded = true;
    try {
      const result = await callback(controller.signal);
      if (result === false) {
        succeeded = false;
      }
    } catch {
      succeeded = false;
    } finally {
      if (inFlightController === controller) {
        inFlightController = null;
        running = false;
      }
      if (!stopped && !controller.signal.aborted) {
        consecutiveErrors = succeeded ? 0 : consecutiveErrors + 1;
        scheduleNext();
      }
    }
  };

  const handleVisibilityChange = () => {
    if (stopped) return;
    if (isHidden()) {
      clearTimer();
      if (inFlightController) {
        inFlightController.abort();
        inFlightController = null;
        running = false;
      }
    } else if (runOnVisible) {
      clearTimer();
      void execute();
    } else {
      scheduleNext();
    }
  };

  if (pauseWhenHidden && typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', handleVisibilityChange);
  }

  if (!isHidden()) {
    if (immediate) {
      timer = setTimeout(() => {
        timer = null;
        void execute();
      }, 0);
    } else {
      scheduleNext();
    }
  }

  return () => {
    stopped = true;
    clearTimer();
    if (inFlightController) {
      inFlightController.abort();
      inFlightController = null;
    }
    running = false;
    if (pauseWhenHidden && typeof document !== 'undefined') {
      document.removeEventListener('visibilitychange', handleVisibilityChange);
    }
  };
}
