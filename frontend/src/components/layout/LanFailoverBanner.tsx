'use client';

import React, { useEffect, useState } from 'react';
import { useLocale } from 'use-intl';
import { authFetch } from '@/lib/api';

interface FailoverState {
  role: string;
  epoch: number;
  auto_promoted: boolean;
  fenced_stale_nodes?: string[];
}

export default function LanFailoverBanner() {
  const isAr = useLocale().startsWith('ar');
  const [state, setState] = useState<FailoverState | null>(null);
  const [busy, setBusy] = useState(false);

  const loadStatus = () => {
    authFetch('/api/failover/status')
      .then((r) => (r.ok ? r.json() : null))
      .then((d) => {
        if (d && d.role) setState(d as FailoverState);
      })
      .catch(() => {});
  };

  useEffect(() => {
    loadStatus();
    const t = setInterval(loadStatus, 5000);
    return () => clearInterval(t);
  }, []);

  if (!state) return null;
  const show = state.role === 'warm_standby' || state.auto_promoted;
  if (!show) return null;

  const promote = async () => {
    setBusy(true);
    try {
      await authFetch('/api/failover/promote', { method: 'POST' });
      loadStatus();
    } finally {
      setBusy(false);
    }
  };

  const isStandby = state.role === 'warm_standby';
  return (
    <div
      className={`px-4 py-2 text-xs font-semibold flex flex-wrap items-center justify-between gap-2 border-b ${
        isStandby
          ? 'bg-amber-950/90 text-amber-100 border-amber-600'
          : 'bg-emerald-950/90 text-emerald-100 border-emerald-600'
      }`}
    >
      <span>
        {isStandby
          ? isAr
            ? `وضع الاستعداد الدافئ نشط (Epoch ${state.epoch}) — جاهز للتبديل التلقائي خلال <5 ثوانٍ`
            : `Warm Standby active (Epoch ${state.epoch}) — auto-failover armed (<5s)`
          : isAr
            ? `تمت الترقية التلقائية إلى الخادم الرئيسي (Epoch ${state.epoch})`
            : `Auto-promoted to Primary Hub (Epoch ${state.epoch}) — stale nodes fenced`}
      </span>
      {isStandby && (
        <button
          type="button"
          disabled={busy}
          onClick={promote}
          className="px-3 py-1 rounded bg-amber-500 text-black font-bold disabled:opacity-50"
        >
          {isAr ? 'ترقية الآن' : 'Promote Now'}
        </button>
      )}
    </div>
  );
}
