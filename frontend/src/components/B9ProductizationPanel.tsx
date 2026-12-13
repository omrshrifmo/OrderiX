'use client';

import React, { useEffect, useState } from 'react';
import Link from 'next/link';
import { useAuthStore } from '@/store/auth';
import { useTranslations } from 'use-intl';
import GuidedTour from '@/components/GuidedTour';
import { authFetch } from '@/lib/api';

interface LicenseStatus {
  tier: string;
  branch_limit: number;
  expires_at: number | null;
  grace_period_days: number;
  grace_period_active: boolean;
  expired: boolean;
  offline_signed: boolean;
}

const CHECKLIST_IDS = ['setup_store', 'import_menu', 'test_order', 'shift_backup'] as const;
const CHECKLIST_KEYS = ['b9CheckSetup', 'b9CheckImport', 'b9CheckOrder', 'b9CheckBackup'] as const;

export default function B9ProductizationPanel() {
  const t = useTranslations('v6Suite');
  const user = useAuthStore((s) => s.user);
  const role = (user as unknown as { role?: string } | null)?.role;
  const isOwnerOrAdmin = !user || role === 'owner' || role === 'admin';
  const [demoMode, setDemoMode] = useState(() => {
    if (typeof window === 'undefined') return false;
    try {
      return localStorage.getItem('orderix_demo_mode') === '1';
    } catch {
      return false;
    }
  });
  const [tableFirstPos, setTableFirstPos] = useState(() => {
    if (typeof window === 'undefined') return false;
    try {
      return localStorage.getItem('orderix_table_first_pos') === '1';
    } catch {
      return false;
    }
  });
  const [addonQty, setAddonQty] = useState(() => {
    if (typeof window === 'undefined') return true;
    try {
      return localStorage.getItem('orderix_addon_qty_enabled') !== '0';
    } catch {
      return true;
    }
  });
  const [onlinePay, setOnlinePay] = useState(() => {
    if (typeof window === 'undefined') return false;
    try {
      return localStorage.getItem('orderix_online_pay_enabled') === '1';
    } catch {
      return false;
    }
  });
  const [checklist, setChecklist] = useState<Record<string, boolean>>(() => {
    if (typeof window === 'undefined') return {};
    try {
      const saved = localStorage.getItem('orderix_practice_checklist');
      return saved ? JSON.parse(saved) : {};
    } catch {
      return {};
    }
  });
  const [wizard, setWizard] = useState({
    name: 'OrderiX Cafe',
    currency: 'EGP',
    taxRate: '14',
    language: 'en',
    receiptHeader: 'Thank you for visiting!',
  });
  const [license, setLicense] = useState<LicenseStatus | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);

  useEffect(() => {
    if (!isOwnerOrAdmin) return;
    authFetch('/api/v6/license/status')
      .then((r) => (r.ok ? r.json() : null))
      .then((d) => d && setLicense(d))
      .catch(() => {});
  }, [isOwnerOrAdmin]);

  const togglePref = (key: string, val: boolean, setter: (v: boolean) => void) => {
    setter(val);
    try {
      localStorage.setItem(key, val ? '1' : '0');
    } catch {
      // ignore
    }
  };

  const toggleCheck = (id: string) => {
    const next = { ...checklist, [id]: !checklist[id] };
    setChecklist(next);
    try {
      localStorage.setItem('orderix_practice_checklist', JSON.stringify(next));
    } catch {
      // ignore
    }
  };

  const exportSupportBundle = async () => {
    const r = await authFetch('/api/v6/support/bundle');
    if (!r.ok) return;
    const blob = new Blob([await r.text()], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `orderix-support-bundle-${Date.now()}.json`;
    a.click();
    URL.revokeObjectURL(url);
    setStatusMsg('Redacted support bundle exported.');
  };

  const triggerShiftBackup = async () => {
    const r = await authFetch('/api/v6/backup/shift-close', { method: 'POST' });
    if (r.ok) {
      const data = await r.json();
      setStatusMsg(`Encrypted shift-close backup created: ${data.backup_id}`);
    }
  };

  if (!isOwnerOrAdmin) return null;

  return (
    <div className="space-y-4 rounded-xl border border-[#1E2438] bg-[#121521] p-4 text-[#F0F4FF]">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 className="text-lg font-bold text-[#00F0FF]">{t('b9Title')}</h2>
          <p className="text-xs text-[#8A93B2]">
            {t('b9Subtitle')}
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          <button
            onClick={async () => {
              const next = !demoMode;
              const r = await authFetch(next ? '/api/v6/demo/activate' : '/api/v6/demo/exit', { method: 'POST' }).catch(() => null);
              if (!r?.ok) { setStatusMsg(`Demo ${next ? 'activate' : 'exit'} failed (${r?.status ?? 'network'}).`); return; }
              togglePref('orderix_demo_mode', next, setDemoMode);
              setStatusMsg(next ? 'Sample Cafe Demo Mode active (isolated DB).' : 'Exited Demo Mode.');
            }}
            className={`px-3 py-1.5 rounded text-xs font-semibold ${
              demoMode ? 'bg-[#EF4444] text-white' : 'bg-[#00F0FF] text-[#090A0F]'
            }`}
          >
            {demoMode ? t('b9DemoExit') : t('b9DemoTry')}
          </button>
          <button
            onClick={exportSupportBundle}
            className="px-3 py-1.5 rounded bg-[#3BA1E3] text-[#090A0F] text-xs font-semibold"
          >
            {t('b9ExportBundle')}
          </button>
          <button
            onClick={triggerShiftBackup}
            className="px-3 py-1.5 rounded bg-[#10B981] text-[#090A0F] text-xs font-semibold"
          >
            {t('b9ShiftBackup')}
          </button>
        </div>
      </div>

      {statusMsg && (
        <div className="rounded bg-[#090A0F] border border-[#00F0FF]/40 px-3 py-2 text-xs text-[#00F0FF]">
          {statusMsg}
        </div>
      )}

      <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
        {/* {t('b9TourTitle')} */}
        <div className="rounded-lg border border-[#1E2438] bg-[#090A0F] p-3 space-y-2">
          <h3 className="text-sm font-semibold text-[#F0F4FF]">{t('b9TourTitle')}</h3>
          {CHECKLIST_IDS.map((id, idx) => { const item = { id, label: t(CHECKLIST_KEYS[idx]) }; return (
            <label key={item.id} className="flex items-center gap-2 text-xs text-[#8A93B2] cursor-pointer">
              <input
                type="checkbox"
                checked={!!checklist[item.id]}
                onChange={() => toggleCheck(item.id)}
              />
              <span className={checklist[item.id] ? 'line-through text-[#10B981]' : ''}>
                {item.label}
              </span>
            </label>
          ); })}
        </div>

        {/* FloCafe-inspired POS Toggles */}
        <div className="rounded-lg border border-[#1E2438] bg-[#090A0F] p-3 space-y-2">
          <h3 className="text-sm font-semibold text-[#F0F4FF]">{t('b9PosPrefs')}</h3>
          <label className="flex items-center justify-between text-xs text-[#8A93B2]">
            <span>{t('b9TableFirst')}</span>
            <input
              type="checkbox"
              checked={tableFirstPos}
              onChange={(e) => togglePref('orderix_table_first_pos', e.target.checked, setTableFirstPos)}
            />
          </label>
          <label className="flex items-center justify-between text-xs text-[#8A93B2]">
            <span>{t('b9AddonQty')}</span>
            <input
              type="checkbox"
              checked={addonQty}
              onChange={(e) => togglePref('orderix_addon_qty_enabled', e.target.checked, setAddonQty)}
            />
          </label>
          <label className="flex items-center justify-between text-xs text-[#8A93B2]">
            <span>{t('b9OnlinePay')}</span>
            <input
              type="checkbox"
              checked={onlinePay}
              onChange={(e) => togglePref('orderix_online_pay_enabled', e.target.checked, setOnlinePay)}
            />
          </label>
        </div>

        {/* {t('b9LicenseTitle')} Status */}
        <div className="rounded-lg border border-[#1E2438] bg-[#090A0F] p-3 space-y-1 text-xs text-[#8A93B2]">
          <h3 className="text-sm font-semibold text-[#F0F4FF]">Offline-Signed License</h3>
          <div>{t('b9Tier')}: <span className="text-[#00F0FF] font-semibold">{license?.tier ?? 'COMMUNITY'}</span></div>
          <div>{t('b9BranchLimit')}: <span className="text-[#F0F4FF]">{license?.branch_limit ?? 3}</span></div>
          <div>{t('b9GracePeriod')}: <span className="text-[#10B981]">{license?.grace_period_days ?? 7} {t('b9Days')}</span></div>
          <div>{t('b9Status')}: <span className="text-[#F0F4FF]">{license?.expired ? t('b9Expired') : license?.grace_period_active ? t('b9GraceActive') : t('b9Active')}</span></div>
        </div>
      </div>

      <div className="flex flex-wrap gap-2 text-xs">
        <Link href="/setup" className="underline text-[#00F0FF]">{t('b9OpenSetup')}</Link>
        <Link href="/settings/restore" className="underline text-[#00F0FF]">{t('b9OpenRestore')}</Link>
        <Link href="/products/import" className="underline text-[#00F0FF]">{t('b9ImportProducts')}</Link>
        <button type="button" onClick={() => { try { localStorage.removeItem('orderix_tour_done'); } catch { /* ignore */ } window.location.reload(); }} className="underline text-[#00F0FF]">{t('b9StartTour')}</button>
      </div>
      <GuidedTour />

      {/* {t('b9WizardTitle')} */}
      <div className="rounded-lg border border-[#1E2438] bg-[#090A0F] p-3 space-y-2">
        <h3 className="text-sm font-semibold text-[#F0F4FF]">{t('b9WizardTitle')}</h3>
        <div className="grid grid-cols-2 md:grid-cols-5 gap-2 text-xs">
          <input
            value={wizard.name}
            onChange={(e) => setWizard({ ...wizard, name: e.target.value })}
            placeholder={t('b9StoreNamePh')}
            className="rounded border border-[#1E2438] bg-[#121521] text-[#F0F4FF] [color-scheme:dark] px-2 py-1"
          />
          <input
            value={wizard.currency}
            onChange={(e) => setWizard({ ...wizard, currency: e.target.value })}
            placeholder={t('b9CurrencyPh')}
            className="rounded border border-[#1E2438] bg-[#121521] px-2 py-1"
          />
          <input
            value={wizard.taxRate}
            onChange={(e) => setWizard({ ...wizard, taxRate: e.target.value })}
            placeholder={t('b9TaxPh')}
            className="rounded border border-[#1E2438] bg-[#121521] px-2 py-1"
          />
          <select
            value={wizard.language}
            onChange={(e) => setWizard({ ...wizard, language: e.target.value })}
            className="rounded border border-[#1E2438] bg-[#121521] px-2 py-1"
          >
            <option value="en">English</option>
            <option value="ar">العربية</option>
          </select>
          <button
            onClick={() => {
              localStorage.setItem('orderix_setup_wizard', JSON.stringify(wizard));
              setStatusMsg(`Setup wizard saved for ${wizard.name} (${wizard.currency}, ${wizard.taxRate}% tax).`);
            }}
            className="rounded bg-[#8B5CF6] text-white font-semibold px-2 py-1"
          >
            {t('b9SaveSetup')}
          </button>
        </div>
      </div>
    </div>
  );
}
