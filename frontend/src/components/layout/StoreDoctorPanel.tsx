'use client';

import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslations } from 'use-intl';
import { authFetch } from '@/lib/api';
import { showErrorToast } from '@/lib/error-toast';

interface StoreDoctorCheck {
  key: string;
  status: 'ok' | 'warn' | 'fail' | string;
  detail: string;
}

/** §3.3.1 Store Doctor: pre-service checkup over live probes + status. */
export default function StoreDoctorPanel() {
  const t = useTranslations('storeDoctor');
  const tErrors = useTranslations('errors');
  const [checks, setChecks] = useState<StoreDoctorCheck[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [lastRun, setLastRun] = useState<Date | null>(null);
  const pollRef = useRef<ReturnType<typeof setInterval> | null>(null);

  const run = useCallback(async () => {
    setLoading(true);
    try {
      const res = await authFetch('/api/diagnostics/store-doctor');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const body = await res.json();
      setChecks(Array.isArray(body?.checks) ? body.checks : []);
      setLastRun(new Date());
    } catch (e) {
      showErrorToast({ error: e }, { t: (k) => tErrors(k as never) });
    } finally {
      setLoading(false);
    }
  }, [tErrors]);

  // 30s poll while mounted; first run fires from the mount event below.
  useEffect(() => {
    const id = setInterval(() => void run(), 30_000);
    pollRef.current = id;
    return () => clearInterval(id);
  }, [run]);

  // Kick the first check on mount via a ref callback on the section node —
  // avoids synchronous setState in an effect (react-hooks/set-state-in-effect).
  const mountRef = useCallback(
    (node: HTMLElement | null) => {
      if (node) void run();
    },
    [run],
  );

  const summary = checks
    ? checks.some((c) => c.status === 'fail')
      ? t('summaryFail')
      : checks.some((c) => c.status === 'warn')
        ? t('summaryWarn')
        : t('summaryOk')
    : t('loading');

  return (
    <section ref={mountRef} aria-label={t('title')} className="rounded-2xl border border-border bg-card p-4">
      <div className="flex flex-wrap items-center gap-3">
        <h2 className="text-lg font-semibold text-card-foreground">{t('title')}</h2>
        <span className="rounded-full bg-muted px-2.5 py-1 text-xs font-medium text-muted-foreground">
          {summary}
        </span>
        {lastRun && (
          <span className="text-xs text-muted-foreground">
            {t('lastRun', { time: lastRun.toLocaleTimeString() })}
          </span>
        )}
        <button
          type="button"
          onClick={() => void run()}
          disabled={loading}
          className="ms-auto rounded-lg bg-primary px-3 py-1.5 text-sm font-medium text-primary-foreground disabled:opacity-50"
        >
          {loading ? t('running') : t('runAgain')}
        </button>
      </div>

      <ul className="mt-3 divide-y divide-border/60">
        {(checks ?? []).map((c) => (
          <li key={c.key} className="flex items-center gap-3 py-2">
            <span
              aria-hidden="true"
              className={`size-2.5 shrink-0 rounded-full ${
                c.status === 'ok'
                  ? 'bg-emerald-500'
                  : c.status === 'warn'
                    ? 'bg-amber-500'
                    : 'bg-red-500'
              }`}
            />
            <span className="font-medium text-card-foreground">{t(`check_${c.key}` as never)}</span>
            <span className="text-sm text-muted-foreground">{c.detail}</span>
            <span className="ms-auto text-xs font-medium text-muted-foreground">
              {t(`status_${c.status}` as never)}
            </span>
          </li>
        ))}
      </ul>

      <button
        type="button"
        onClick={() => void exportBundle((k) => tErrors(k as never))}
        className="mt-3 rounded-lg border border-border px-3 py-1.5 text-sm font-medium text-card-foreground hover:bg-accent"
      >
        {t('exportBundle')}
      </button>
    </section>
  );
}

async function exportBundle(tErrors: (key: string) => string): Promise<void> {
  try {
    const res = await authFetch('/api/v6/support/bundle');
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const blob = new Blob([await res.text()], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `orderix-support-bundle-${Date.now()}.json`;
    a.click();
    URL.revokeObjectURL(url);
  } catch (e) {
    showErrorToast({ error: e }, { t: tErrors });
  }
}
