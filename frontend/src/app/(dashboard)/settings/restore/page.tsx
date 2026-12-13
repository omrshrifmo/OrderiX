'use client';

import React, { useEffect, useState } from 'react';
import { useTranslations } from 'use-intl';
import { useAuthStore } from '@/store/auth';
import { authFetch } from '@/lib/api';

interface BackupFile { file_name: string; size_bytes: number }

export default function RestorePage() {
  const t = useTranslations('v6Suite');
  const user = useAuthStore((s) => s.user);
  const [backups, setBackups] = useState<BackupFile[]>([]);
  const [passphrase, setPassphrase] = useState('');
  const [msg, setMsg] = useState('');
  const [err, setErr] = useState('');

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      const res = await authFetch('/api/v6/backup/list').catch(() => null);
      if (!cancelled && res?.ok) setBackups(((await res.json()).backups ?? []) as BackupFile[]);
    })();
    return () => { cancelled = true; };
  }, []);

  if (user && (user as unknown as { role?: string }).role !== 'owner' && (user as unknown as { role?: string }).role !== 'admin') {
    return <main className="p-6 text-sm" role="alert">403</main>;
  }

  const restore = async (fileName: string) => {
    setErr(''); setMsg('');
    const res = await authFetch('/api/v6/backup/restore', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ file_name: fileName, passphrase: passphrase || undefined }),
    }).catch(() => null);
    if (!res?.ok) {
      const body = await res?.json().catch(() => ({}));
      setErr(String(body?.error ?? res?.status ?? 'restore failed'));
      return;
    }
    setMsg('restored');
  };

  return (
    <main className="p-6 max-w-2xl mx-auto space-y-4">
      <h1 className="text-xl font-bold">{t('restoreTitle')}</h1>
      <label className="block text-sm space-y-1">
        <span>{t('restorePassphrase')}</span>
        <input type="password" value={passphrase} onChange={(e) => setPassphrase(e.target.value)}
          autoComplete="current-password"
          className="block w-full rounded border border-border bg-background px-3 py-2" />
      </label>
      {err && <div className="text-sm text-red-500" role="alert">{err}</div>}
      {msg && <div className="text-sm text-green-600" role="status">{msg}</div>}
      <ul className="space-y-2">
        {backups.map((b) => (
          <li key={b.file_name} className="flex items-center justify-between gap-3 rounded border border-border px-3 py-2">
            <span className="text-sm font-mono" dir="ltr">{b.file_name} · {b.size_bytes}</span>
            <button type="button" onClick={() => void restore(b.file_name)}
              className="px-3 py-1.5 rounded bg-primary text-primary-foreground text-xs font-semibold">
              {t('restoreAction')}
            </button>
          </li>
        ))}
      </ul>
    </main>
  );
}
