'use client';

import React, { useState } from 'react';
import Link from 'next/link';
import { useTranslations } from 'use-intl';
import { useAuthStore } from '@/store/auth';
import { authFetch } from '@/lib/api';

const MAX_BYTES = 10 * 1024 * 1024;

export default function MenuImportPage() {
  const t = useTranslations('v6Suite');
  const user = useAuthStore((s) => s.user);
  const [file, setFile] = useState<File | null>(null);
  const [csvText, setCsvText] = useState('');
  const [preview, setPreview] = useState<string[][]>([]);
  const [msg, setMsg] = useState('');
  const [err, setErr] = useState('');

  if (user && (user as unknown as { role?: string }).role !== 'owner' && (user as unknown as { role?: string }).role !== 'admin' && (user as unknown as { role?: string }).role !== 'manager') {
    return <main className="p-6 text-sm" role="alert">403</main>;
  }

  const onFile = async (f: File | null) => {
    setErr(''); setMsg(''); setPreview([]); setFile(f);
    if (!f) return;
    if (!f.name.toLowerCase().endsWith('.csv')) { setErr(t('importCsvOnly')); return; }
    if (f.size > MAX_BYTES) { setErr(t('importTooLarge')); return; }
    const text = await f.text();
    setCsvText(text);
    const rows = text.split(/\r?\n/).filter((r) => r.trim()).slice(0, 6).map((r) => r.split(','));
    setPreview(rows);
  };

  const confirm = async () => {
    setErr(''); setMsg('');
    const res = await authFetch('/api/menu-csv/import/products', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ csv: csvText }),
    }).catch(() => null);
    if (!res?.ok) { setErr(`${t('importError')} ${res?.status ?? ''}`); return; }
    const data = await res.json().catch(() => ({}));
    setMsg(t('importSuccess', { count: String(data.created ?? data.imported ?? 0) }));
  };

  return (
    <main className="p-6 max-w-3xl mx-auto space-y-4">
      <h1 className="text-xl font-bold">{t('importMenuTitle')}</h1>
      <p className="text-sm text-muted-foreground">{t('importMenuDesc')}</p>
      <label className="block text-sm space-y-1">
        <span>{t('selectCsvFile')}</span>
        <input type="file" accept=".csv,text/csv" aria-label={t('selectCsvFile')}
          onChange={(e) => void onFile(e.target.files?.[0] ?? null)}
          className="block w-full rounded border border-border bg-background px-3 py-2" />
      </label>
      {err && <div className="text-sm text-red-500" role="alert">{err}</div>}
      {msg && <div className="text-sm text-green-600" role="status">{msg}</div>}
      {preview.length > 0 && (
        <section aria-label={t('importPreview')}>
          <h2 className="font-semibold text-sm mb-2">{t('importPreview')}</h2>
          <div className="overflow-x-auto border border-border rounded">
            <table className="w-full text-xs">
              <tbody>
                {preview.map((row, i) => (
                  <tr key={i} className={i === 0 ? 'font-semibold bg-muted/50' : ''}>
                    {row.map((c, j) => <td key={j} className="px-2 py-1 border-s border-border">{c}</td>)}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <button type="button" onClick={() => void confirm()} disabled={!file}
            className="mt-3 px-4 py-2 rounded bg-primary text-primary-foreground text-sm font-semibold disabled:opacity-50">
            {t('confirmImport')}
          </button>
        </section>
      )}
      <div><Link href="/products" className="text-sm underline">{t('biTopSkus')}</Link></div>
    </main>
  );
}
