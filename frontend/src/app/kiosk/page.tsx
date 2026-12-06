'use client';

import React, { useState } from 'react';
import { useTranslations } from 'use-intl';

export default function KioskPresetPage() {
  const t = useTranslations('v6Suite');
  const [mode, setMode] = useState<'self_ordering_kiosk' | 'qr_pay_at_table'>('self_ordering_kiosk');
  const [locked, setLocked] = useState(true);
  const [tableId, setTableId] = useState('T1');
  const [status, setStatus] = useState('');

  const applyPreset = async (nextMode: 'self_ordering_kiosk' | 'qr_pay_at_table') => {
    setMode(nextMode);
    try {
      const res = await fetch('/api/v6/presets/ui', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ preset: nextMode, locked }),
      });
      if (res.ok) {
        setStatus(`${nextMode} (${locked ? 'LOCKED' : 'UNLOCKED'})`);
      }
    } catch {
      setStatus(nextMode);
    }
  };

  return (
    <main className="min-h-screen bg-[#090A0F] text-[#F0F4FF] p-6">
      <div className="max-w-3xl mx-auto space-y-6">
        <header className="border-b border-[#1E2438] pb-4 flex items-center justify-between">
          <div>
            <h1 className="text-2xl font-bold text-[#00F0FF]">{t('kioskTitle')}</h1>
            <p className="text-sm text-[#8A93B2]">{t('kioskSubtitle')}</p>
          </div>
          <label className="flex items-center gap-2 text-xs text-[#8A93B2]">
            <input
              type="checkbox"
              checked={locked}
              onChange={(e) => setLocked(e.target.checked)}
            />
            {t('kioskLockToggle')}
          </label>
        </header>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
          <button
            onClick={() => applyPreset('self_ordering_kiosk')}
            className={`p-5 rounded-xl border text-left space-y-1 ${
              mode === 'self_ordering_kiosk'
                ? 'bg-[#121521] border-[#00F0FF]'
                : 'bg-[#121521] border-[#1E2438]'
            }`}
          >
            <div className="font-semibold text-[#00F0FF]">{t('kioskModeSelfOrder')}</div>
            <div className="text-xs text-[#8A93B2]">{t('kioskModeSelfOrderHint')}</div>
          </button>

          <button
            onClick={() => applyPreset('qr_pay_at_table')}
            className={`p-5 rounded-xl border text-left space-y-1 ${
              mode === 'qr_pay_at_table'
                ? 'bg-[#121521] border-[#10B981]'
                : 'bg-[#121521] border-[#1E2438]'
            }`}
          >
            <div className="font-semibold text-[#10B981]">{t('kioskModeQrPay')}</div>
            <div className="text-xs text-[#8A93B2]">{t('kioskModeQrPayHint')}</div>
          </button>
        </div>

        {mode === 'qr_pay_at_table' && (
          <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438] flex items-center gap-3">
            <input
              type="text"
              value={tableId}
              onChange={(e) => setTableId(e.target.value)}
              aria-label={t('kioskTableLabel')}
              className="bg-[#090A0F] border border-[#1E2438] rounded px-3 py-1.5 text-sm w-32"
            />
            <span className="text-xs text-[#8A93B2]">
              QR: orderix://pay-at-table/{tableId}
            </span>
          </div>
        )}

        {status && <div className="text-xs font-mono text-[#10B981]">{status}</div>}
      </div>
    </main>
  );
}
