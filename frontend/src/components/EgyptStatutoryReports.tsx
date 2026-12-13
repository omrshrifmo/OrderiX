'use client';

import React, { useState } from 'react';
import { useTranslations } from 'use-intl';
import { authFetch } from '@/lib/api';

function downloadText(name: string, text: string) {
  const blob = new Blob([text], { type: 'application/json' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url; a.download = name; a.click();
  URL.revokeObjectURL(url);
}

export default function EgyptStatutoryReports() {
  const t = useTranslations('v6Suite');
  const [period, setPeriod] = useState('2026-Q4');
  const [msg, setMsg] = useState('');

  const getReport = async (path: string, name: string) => {
    const sep = path.includes('?') ? '&' : '?';
    const r = await fetch(`${path}${sep}period=${encodeURIComponent(period)}`).catch(() => null);
    if (!r?.ok) { setMsg(`${t('biError')} ${r?.status ?? ''}`); return; }
    downloadText(name, await r.text());
    setMsg(t('reportDownloaded'));
  };

  const runEas13 = async () => {
    const r = await authFetch('/api/v6/finance/eas13-fx-reval', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ currency: 'USD', closing_rate_bps: 485000, book_rate_bps: 480000, foreign_balance_minor: 0 }),
    }).catch(() => null);
    if (!r?.ok) { setMsg(`${t('biError')} ${r?.status ?? ''}`); return; }
    downloadText('eas13-revaluation.json', await r.text());
    setMsg(t('reportDownloaded'));
  };

  return (
    <section className="space-y-3 rounded-xl border border-border bg-card p-4" aria-label={t('egyptStatReports')}>
      <h2 className="font-semibold">{t('egyptStatReports')}</h2>
      <label className="block text-xs space-y-1 text-muted-foreground">
        <span>{t('selectPeriod')}</span>
        <input value={period} onChange={(e) => setPeriod(e.target.value)} placeholder="2026-Q4"
          className="block rounded border border-border bg-background px-2 py-1.5 text-foreground" />
      </label>
      <div className="flex flex-wrap gap-2">
        <button type="button" onClick={() => void getReport('/api/v6/finance/form-41', `form-41-${period}.json`)}
          className="px-3 py-1.5 rounded bg-primary text-primary-foreground text-xs font-semibold">{t('form41Download')}</button>
        <button type="button" onClick={() => void getReport('/api/v6/finance/eas24-deferred-tax', 'eas24-deferred-tax.json')}
          className="px-3 py-1.5 rounded bg-muted text-xs font-semibold">{t('eas24Download')}</button>
        <button type="button" onClick={() => void runEas13()}
          className="px-3 py-1.5 rounded border border-border text-xs">{t('eas13Revalue')}</button>
      </div>
      {msg && <div className="text-xs" role="status">{msg}</div>}
    </section>
  );
}
