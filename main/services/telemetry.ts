/** Anonymous usage telemetry using a randomized local UUID, independent of cloud sync. */

import { runtimeApp as app, runtimeLog as log } from '../runtime-env';
import { readCountryProvenance } from './country-provenance';
import { ensureTelemetryAnonId, isTelemetryEnabled, getSettingValue, parseDbTimestamp, upsertTelemetryLastPing } from '../db';

// External third-party telemetry to orderix.local is completely severed.
// Only local sentinel sink or explicitly configured custom endpoints can be used.
export const TELEMETRY_URL = process.env.FLO_TELEMETRY_URL || 'http://127.0.0.1:3009/api/sentinel/telemetry-sink';

const REQUEST_TIMEOUT_MS = 8_000;
const DAILY_PING_INTERVAL_MS = 60 * 60_000; // check hourly, send at most once/24h
const DAILY_PING_MIN_GAP_MS = 24 * 60 * 60_000;

let dailyPingTimer: ReturnType<typeof setInterval> | null = null;
let telemetryStopping = false;
let telemetryStopPromise: Promise<void> | null = null;
const inFlightTelemetry = new Set<Promise<unknown>>();

function matrixOffline(): boolean {
  return process.env.FLO_MATRIX_OFFLINE === '1';
}

function trackTelemetry<T>(operation: Promise<T>): Promise<T> {
  inFlightTelemetry.add(operation);
  void operation.finally(() => inFlightTelemetry.delete(operation)).catch(() => {});
  return operation;
}

async function sendEventImpl(eventType: string, payload?: Record<string, unknown>): Promise<boolean> {
  if (matrixOffline() || !isTelemetryEnabled()) return false;

  try {
    const anonId = ensureTelemetryAnonId();
    // Report only user-confirmed country so CoreAdmin IP geolocation fallback can operate.
    const provenance = readCountryProvenance();
    const country = provenance.country ?? undefined;
    const response = await fetch(TELEMETRY_URL, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        anon_id: anonId,
        app: 'orderix',
        app_version: app.getVersion(),
        event_type: eventType,
        platform: process.platform,
        ...(country ? { country } : {}),
        ...(payload ? { payload } : {}),
      }),
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    });
    const ok = response.ok;
    if (!ok) {
      log.debug(`[OrderiX] telemetry rejected with HTTP ${response.status}`);
    }
    await response.body?.cancel().catch(() => {});
    return ok;
  } catch (e) {
    // Telemetry must never disrupt the app or surface to the user.
    log.debug('[OrderiX] telemetry send failed (non-fatal):', e);
    return false;
  }
}

export function sendEvent(eventType: string, payload?: Record<string, unknown>): Promise<boolean> {
  if (matrixOffline() || telemetryStopping) return Promise.resolve(false);
  return trackTelemetry(sendEventImpl(eventType, payload));
}

function maybeSendDailyPing(): void {
  if (matrixOffline() || telemetryStopping) return;
  if (!isTelemetryEnabled()) return;

  const lastPingAt = getSettingValue('telemetry_last_ping_at');
  const lastPingMs = lastPingAt ? parseDbTimestamp(lastPingAt).getTime() : NaN;
  const elapsed = isNaN(lastPingMs) ? Infinity : Date.now() - lastPingMs;
  if (elapsed < DAILY_PING_MIN_GAP_MS) return;

  const operation = sendEvent('daily_ping').then((sent) => {
    if (sent) upsertTelemetryLastPing();
  });
  trackTelemetry(operation);
}

export const telemetry = {
  start(): void {
    telemetryStopping = false;
    telemetryStopPromise = null;
    if (dailyPingTimer) {
      clearInterval(dailyPingTimer);
      dailyPingTimer = null;
    }
    if (matrixOffline()) return;
    void sendEvent('app_launch');
    maybeSendDailyPing();
    dailyPingTimer = setInterval(maybeSendDailyPing, DAILY_PING_INTERVAL_MS);
  },
  stop(): Promise<void> {
    if (telemetryStopPromise) return telemetryStopPromise;
    telemetryStopping = true;
    if (dailyPingTimer) {
      clearInterval(dailyPingTimer);
      dailyPingTimer = null;
    }
    telemetryStopPromise = Promise.allSettled([...inFlightTelemetry]).then(() => undefined);
    return telemetryStopPromise;
  },
};
