'use client';

import React, { useCallback, useEffect, useState } from 'react';
import { useTranslations } from 'use-intl';
import { authFetch } from '@/lib/api';
import StateMessage from '@/components/ui/state-message';

interface HumanPulse {
  real_cash_now_minor: number;
  bank_and_wallets_minor: number;
  today_revenue_minor: number;
  today_cogs_minor: number;
  today_overhead_minor: number;
  true_net_profit_today_minor: number;
  daily_break_even_target_minor: number;
  break_even_progress_bps: number;
  owed_to_suppliers_minor: number;
  cash_runway_days: number;
}

interface CpaVault {
  balanced: boolean;
  total_debits_minor: number;
  total_credits_minor: number;
  eas1_net_profit_minor: number;
  sha256_integrity_hash: string;
}

interface OverheadRow {
  overhead_id: string;
  name: string;
  category: string;
  monthly_amount_minor: number;
  last_accrued_date: string | null;
}

interface PeriodLockRow {
  period_label: string;
  locked_by: string;
  locked_at_ms: number;
  reason: string | null;
}

interface ReceiptInboxRow {
  receipt_id: string;
  source_channel: string;
  supplier_name: string;
  gross_minor: number;
  vat_minor: number;
  wht_minor: number;
  net_payable_minor: number;
  status: string;
  posted_journal_id: string | null;
}

interface BudgetRow {
  category: string;
  budget_minor: number;
  actual_minor: number;
  variance_minor: number;
}

interface FlashReport {
  period_label: string;
  budget_target_minor: number;
  actual_revenue_minor: number;
  variance_minor: number;
  rows?: BudgetRow[];
}

interface RunwayWeek {
  week: number;
  projected_cash_minor: number;
  weekly_inflow_minor: number;
  weekly_burn_minor: number;
}

interface RunwaySim {
  cash_on_hand_minor: number;
  weekly_burn_minor: number;
  adjusted_weekly_burn_minor: number;
  runway_weeks: number;
  projection_13_weeks?: RunwayWeek[];
}

function fmtMinor(v: number): string {
  return (v / 100).toFixed(2);
}

export default function FinancePulsePage() {
  const t = useTranslations('v6Suite');
  const [pulse, setPulse] = useState<HumanPulse | null>(null);
  const [pulseLoadError, setPulseLoadError] = useState(false);
  const [vault, setVault] = useState<CpaVault | null>(null);
  const [qrResult, setQrResult] = useState<string>('');
  const [status, setStatus] = useState<string>('');

  const [rentMinor, setRentMinor] = useState<number>(1500000);
  const [salariesMinor, setSalariesMinor] = useState<number>(2400000);
  const [qrLayer, setQrLayer] = useState<string>('INSTAPAY_QR');
  const [qrAmountMinor, setQrAmountMinor] = useState<number>(15000);
  const [qrAlias, setQrAlias] = useState<string>('orderix@instapay');
  const [assetName, setAssetName] = useState<string>('Espresso Machine');
  const [assetCostMinor, setAssetCostMinor] = useState<number>(12000000);

  // Zero-Entry Finance states
  const [overheads, setOverheads] = useState<OverheadRow[]>([]);
  const [periodLocks, setPeriodLocks] = useState<PeriodLockRow[]>([]);
  const [lockPeriodLabel, setLockPeriodLabel] = useState<string>(new Date().toISOString().slice(0, 7));
  const [lockReason, setLockReason] = useState<string>('Month-end close');
  const [receipts, setReceipts] = useState<ReceiptInboxRow[]>([]);
  const [rcptChannel, setRcptChannel] = useState<string>('WHATSAPP_OCR');
  const [rcptSupplier, setRcptSupplier] = useState<string>('Cairo Roasters');
  const [rcptGrossMinor, setRcptGrossMinor] = useState<number>(114000);
  const [rcptVatMinor, setRcptVatMinor] = useState<number>(14000);
  const [rcptCreditAcct, setRcptCreditAcct] = useState<string>('2010');
  const [flashReport, setFlashReport] = useState<FlashReport | null>(null);
  const [burnDeltaPct, setBurnDeltaPct] = useState<number>(0);
  const [revUpliftPct, setRevUpliftPct] = useState<number>(0);
  const [runwaySim, setRunwaySim] = useState<RunwaySim | null>(null);

  const loadPulse = useCallback(async () => {
    try {
      const res = await authFetch('/api/finance/pulse');
      if (res.ok) {
        setPulse(await res.json());
        setPulseLoadError(false);
      } else {
        setPulseLoadError(true);
      }
    } catch {
      setPulseLoadError(true);
    }
  }, []);

  const loadZeroEntryData = useCallback(async () => {
    const [ovhRes, lockRes, rcptRes, flashRes, runRes] = await Promise.all([
      authFetch('/api/v6/finance/overheads').catch(() => null),
      authFetch('/api/v6/finance/period-lock').catch(() => null),
      authFetch('/api/v6/finance/receipt-inbox').catch(() => null),
      authFetch('/api/v6/intelligence/flash-report').catch(() => null),
      authFetch(`/api/v6/intelligence/runway-whatif?weekly_burn_delta_bps=${burnDeltaPct * 100}&revenue_uplift_bps=${revUpliftPct * 100}`).catch(() => null),
    ]);
    if (ovhRes?.ok) {
      const d = await ovhRes.json();
      setOverheads(d.overheads ?? []);
    }
    if (lockRes?.ok) {
      const d = await lockRes.json();
      setPeriodLocks(d.locks ?? []);
    }
    if (rcptRes?.ok) {
      const d = await rcptRes.json();
      setReceipts(d.receipts ?? []);
    }
    if (flashRes?.ok) {
      setFlashReport(await flashRes.json());
    }
    if (runRes?.ok) {
      setRunwaySim(await runRes.json());
    }
  }, [burnDeltaPct, revUpliftPct]);

  useEffect(() => {
    let active = true;
    Promise.all([
      authFetch('/api/finance/pulse').then((r) => (r.ok ? r.json() : null)).catch(() => null),
      authFetch('/api/v6/finance/overheads').then((r) => (r.ok ? r.json() : null)).catch(() => null),
      authFetch('/api/v6/finance/period-lock').then((r) => (r.ok ? r.json() : null)).catch(() => null),
      authFetch('/api/v6/finance/receipt-inbox').then((r) => (r.ok ? r.json() : null)).catch(() => null),
      authFetch('/api/v6/intelligence/flash-report').then((r) => (r.ok ? r.json() : null)).catch(() => null),
      authFetch(`/api/v6/intelligence/runway-whatif?weekly_burn_delta_bps=${burnDeltaPct * 100}&revenue_uplift_bps=${revUpliftPct * 100}`)
        .then((r) => (r.ok ? r.json() : null))
        .catch(() => null),
    ]).then(([pulseData, ovhData, lockData, rcptData, flashData, runData]) => {
      if (!active) return;
      if (pulseData) setPulse(pulseData as HumanPulse);
      if (ovhData) setOverheads(ovhData.overheads ?? []);
      if (lockData) setPeriodLocks(lockData.locks ?? []);
      if (rcptData) setReceipts(rcptData.receipts ?? []);
      if (flashData) setFlashReport(flashData as FlashReport);
      if (runData) setRunwaySim(runData as RunwaySim);
    });
    return () => {
      active = false;
    };
  }, [burnDeltaPct, revUpliftPct]);

  const runWizard = async () => {
    setStatus(t('finStatusConfiguring'));
    const res = await authFetch('/api/finance/wizard', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        business_type: 'cafe',
        branch_id: 'branch-1',
        actor_id: 'owner-1',
        monthly_rent_minor: rentMinor,
        monthly_utilities_minor: 300000,
        monthly_salaries_minor: salariesMinor,
        equipment_depreciation_monthly_minor: 300000,
        opening_cash_minor: 500000,
        opening_bank_minor: 2500000,
        opening_equipment_minor: 10000000,
      }),
    });
    if (res.ok) {
      setStatus(t('finStatusWizardApplied'));
      await loadPulse();
    }
  };

  const exportCpa = async () => {
    const res = await authFetch('/api/finance/cpa-vault');
    if (res.ok) {
      setVault(await res.json());
    }
  };

  const generateQr = async () => {
    const res = await authFetch('/api/payments/qr-intent', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        layer: qrLayer,
        order_id: `PULSE-${Date.now()}`,
        amount_minor: qrAmountMinor,
        currency: qrLayer === 'SARIE_QR' ? 'SAR' : 'EGP',
        merchant_alias: qrAlias,
      }),
    });
    if (res.ok) {
      const data = await res.json();
      setQrResult(data.qr_payload ?? '');
      setStatus(t('finStatusQrPersisted', { layer: qrLayer, id: String(data.intent_id ?? '') }));
    }
  };

  const registerAsset = async () => {
    const res = await authFetch('/api/finance/fixed-assets', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        name: assetName,
        cost_minor: assetCostMinor,
        salvage_minor: 0,
        useful_life_months: 60,
      }),
    });
    if (res.ok) {
      const data = await res.json();
      setStatus(t('finStatusAssetRegistered', { id: String(data.asset_id ?? '') }));
    }
  };

  const runDepreciation = async () => {
    const res = await authFetch('/api/finance/fixed-assets/depreciate', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ actor_id: 'owner-1' }),
    });
    if (res.ok) {
      const data = await res.json();
      setStatus(t('finStatusDepreciationPosted', { amount: fmtMinor(data.total_dep_minor ?? 0) }));
      await loadPulse();
    }
  };

  const reconcileBank = async () => {
    const res = await authFetch('/api/finance/bank-reconcile', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        source_format: 'CSV',
        payload: 'date,amount,ref\n2026-12-05,150.00,INSTAPAY-001',
      }),
    });
    if (res.ok) {
      const data = await res.json();
      setStatus(t('finStatusBankAutoMatch', { matched: String(data.matched ?? 0), total: String(data.total ?? 0) }));
    }
  };

  return (
    <main className="min-h-screen bg-[#090A0F] text-[#F0F4FF] p-6">
      <div className="max-w-5xl mx-auto space-y-6">
        <header className="flex flex-wrap items-center justify-between gap-4 border-b border-[#1E2438] pb-4">
          <div>
            <h1 className="text-2xl font-bold text-[#00F0FF]">{t('financeTitle')}</h1>
            <p className="text-sm text-[#8A93B2]">{t('financeSubtitle')}</p>
          </div>
          <div className="flex flex-wrap gap-2">
            <button onClick={runWizard} className="px-4 py-2 rounded bg-[#3BA1E3] text-[#090A0F] font-semibold">
              {t('runWizard')}
            </button>
            <button onClick={exportCpa} className="px-4 py-2 rounded bg-[#10B981] text-[#090A0F] font-semibold">
              {t('downloadCpaZip')}
            </button>
            <a
              href="/api/finance/cpa-vault.zip"
              className="px-4 py-2 rounded border border-[#10B981] text-[#10B981] font-semibold"
            >
              {t('finDownloadZip')}
            </a>
          </div>
        </header>

        {status && <div className="text-sm text-[#10B981]">{status}</div>}

        {pulseLoadError && !pulse && <StateMessage onRetry={() => void loadPulse()} />}

        {pulse && (
          <section className="grid grid-cols-1 md:grid-cols-4 gap-4">
            <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438]">
              <div className="text-xs text-[#8A93B2]">{t('finRealCash')}</div>
              <div className="text-2xl font-bold text-[#00F0FF]">{fmtMinor(pulse.real_cash_now_minor)}</div>
            </div>
            <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438]">
              <div className="text-xs text-[#8A93B2]">{t('finBankWallets')}</div>
              <div className="text-2xl font-bold text-[#3BA1E3]">{fmtMinor(pulse.bank_and_wallets_minor)}</div>
            </div>
            <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438]">
              <div className="text-xs text-[#8A93B2]">{t('finNetProfitToday')}</div>
              <div className="text-2xl font-bold text-[#10B981]">{fmtMinor(pulse.true_net_profit_today_minor)}</div>
            </div>
            <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438]">
              <div className="text-xs text-[#8A93B2]">{t('finRunway')}</div>
              <div className="text-2xl font-bold text-[#F59E0B]">{t('finDaysShort', { days: pulse.cash_runway_days })}</div>
            </div>
          </section>
        )}

        <section className="grid grid-cols-1 md:grid-cols-2 gap-4">
          <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438] space-y-3">
            <div className="font-semibold text-[#00F0FF]">{t('generateQr')}</div>
            <div className="flex flex-wrap gap-2">
              <select
                value={qrLayer}
                onChange={(e) => setQrLayer(e.target.value)}
                className="bg-[#090A0F] text-[#F0F4FF] [color-scheme:dark] border border-[#1E2438] rounded px-2 py-1 text-sm"
              >
                <option value="INSTAPAY_QR">{t('finQrInstapay')}</option>
                <option value="MEEZA_QR">{t('finQrMeeza')}</option>
                <option value="SARIE_QR">{t('finQrSarie')}</option>
                <option value="WALLET_QR">{t('finQrWallet')}</option>
                <option value="PAY_LINK">{t('finQrPayLink')}</option>
              </select>
              <input
                type="number"
                value={qrAmountMinor}
                onChange={(e) => setQrAmountMinor(Number(e.target.value))}
                className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm w-28"
              />
              <input
                type="text"
                value={qrAlias}
                onChange={(e) => setQrAlias(e.target.value)}
                className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm flex-1"
              />
              <button onClick={generateQr} className="px-3 py-1 rounded bg-[#6D28D9] text-white text-sm font-semibold">
                {t('generateQr')}
              </button>
            </div>
            {qrResult && <div className="font-mono text-xs break-all text-[#10B981]">{qrResult}</div>}
          </div>

          <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438] space-y-3">
            <div className="font-semibold text-[#00F0FF]">{t('finEas10Title')}</div>
            <div className="flex flex-wrap gap-2">
              <input
                type="number"
                value={rentMinor}
                onChange={(e) => setRentMinor(Number(e.target.value))}
                aria-label={t('finRentMinorAria')}
                className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm w-28"
              />
              <input
                type="number"
                value={salariesMinor}
                onChange={(e) => setSalariesMinor(Number(e.target.value))}
                aria-label={t('finSalariesMinorAria')}
                className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm w-28"
              />
              <input
                type="text"
                value={assetName}
                onChange={(e) => setAssetName(e.target.value)}
                className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm flex-1"
              />
              <input
                type="number"
                value={assetCostMinor}
                onChange={(e) => setAssetCostMinor(Number(e.target.value))}
                className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm w-28"
              />
            </div>
            <div className="flex flex-wrap gap-2">
              <button onClick={registerAsset} className="px-3 py-1 rounded bg-[#3BA1E3] text-[#090A0F] text-sm font-semibold">
                {t('finRegisterAsset')}
              </button>
              <button onClick={runDepreciation} className="px-3 py-1 rounded bg-[#F59E0B] text-[#090A0F] text-sm font-semibold">
                {t('finDepreciate')}
              </button>
              <button onClick={reconcileBank} className="px-3 py-1 rounded bg-[#10B981] text-[#090A0F] text-sm font-semibold">
                {t('finBankMatch')}
              </button>
            </div>
          </div>
        </section>

        {vault && (
          <section className="bg-[#121521] p-4 rounded-lg border border-[#10B981]">
            <div className="font-semibold">{t('finCpaVaultIntegrity')}: {vault.balanced ? t('finVaultBalanced') : t('finVaultUnbalanced')}</div>
            <div className="text-xs text-[#8A93B2] break-all">{t('finSha256Label', { hash: vault.sha256_integrity_hash })}</div>
          </section>
        )}

        <section className="bg-[#121521] p-4 rounded-lg border border-[#1E2438] space-y-4">
          <div className="font-semibold text-[#00F0FF]">{t('finZeroEntryTitle')}</div>
          <div className="flex flex-wrap gap-2">
            <button
              onClick={async () => {
                const r = await authFetch('/api/v6/finance/overheads', { method: 'POST' });
                if (r.ok) {
                  setStatus(t('finStatusOverheadsAccrued'));
                  await loadZeroEntryData();
                }
              }}
              className="px-3 py-1 rounded bg-[#3BA1E3] text-[#090A0F] text-sm font-semibold"
            >
              {t('finAccrueOverheads')}
            </button>
            <button
              onClick={async () => {
                const r = await authFetch('/api/v6/finance/egypt-vat');
                if (r.ok) setStatus(t('finEgyptVatLabel', { text: await r.text() }));
              }}
              className="px-3 py-1 rounded bg-[#10B981] text-[#090A0F] text-sm font-semibold"
            >
              {t('finEgyptVat')}
            </button>
            <button
              onClick={async () => {
                const r = await authFetch('/api/v6/finance/egypt-form41');
                if (r.ok) setStatus(t('finForm41Label', { text: await r.text() }));
              }}
              className="px-3 py-1 rounded bg-[#6D28D9] text-white text-sm font-semibold"
            >
              {t('finForm41Wht')}
            </button>
            <button
              onClick={async () => {
                const r = await authFetch('/api/v6/finance/eas24-deferred-tax');
                if (r.ok) setStatus(t('finEas24Label', { text: await r.text() }));
              }}
              className="px-3 py-1 rounded bg-[#F59E0B] text-[#090A0F] text-sm font-semibold"
            >
              {t('finEas24Deferred')}
            </button>
            <button
              onClick={async () => {
                const r = await authFetch('/api/v6/finance/eas13-fx-reval', {
                  method: 'POST',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({ currency: 'USD', closing_rate_bps: 5050, book_rate_bps: 4950, balance_minor: 100000 }),
                });
                if (r.ok) setStatus(t('finEas13Label', { text: await r.text() }));
              }}
              className="px-3 py-1 rounded bg-[#3BA1E3] text-[#090A0F] text-sm font-semibold"
            >
              {t('finEas13Btn')}
            </button>
            <button
              onClick={async () => {
                const period = new Date().toISOString().slice(0, 7);
                const r = await authFetch('/api/v6/finance/period-lock', {
                  method: 'POST',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({ period_label: period, locked_by: 'owner', reason: 'Statutory Month Close' }),
                });
                if (r.ok) setStatus(t('finStatusPeriodLockedShort', { period, text: await r.text() }));
              }}
              className="px-3 py-1 rounded bg-[#B91C1C] text-white text-sm font-semibold"
            >
              {t('finLockFiscalBtn')}
            </button>
          </div>

          {overheads.length > 0 && (
            <div className="text-xs text-[#8A93B2] space-y-1">
              {overheads.map((o) => (
                <div key={o.overhead_id} className="flex justify-between border-b border-[#1E2438] py-1">
                  <span>{o.name} ({o.category})</span>
                  <span>{t('finOverheadPerMonth', { amount: fmtMinor(o.monthly_amount_minor), date: o.last_accrued_date ?? t('finPending') })}</span>
                </div>
              ))}
            </div>
          )}

          {/* Hard Fiscal Period Locks */}
          <div className="border-t border-[#1E2438] pt-3 space-y-2">
            <div className="text-sm font-semibold text-[#F59E0B]">{t('finHardPeriodLocksTitle')}</div>
            <div className="flex flex-wrap gap-2">
              <input
                type="text"
                value={lockPeriodLabel}
                onChange={(e) => setLockPeriodLabel(e.target.value)}
                aria-label={t('finFiscalPeriodAria')}
                placeholder="YYYY-MM"
                className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm w-28"
              />
              <input
                type="text"
                value={lockReason}
                onChange={(e) => setLockReason(e.target.value)}
                aria-label={t('finLockReasonAria')}
                placeholder={t('finLockReasonPlaceholder')}
                className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm flex-1"
              />
              <button
                onClick={async () => {
                  const r = await authFetch('/api/v6/finance/period-lock', {
                    method: 'POST',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({ period_label: lockPeriodLabel, locked_by: 'owner-1', reason: lockReason }),
                  });
                  if (r.ok) {
                    setStatus(t('finStatusPeriodLocked', { period: lockPeriodLabel }));
                    await loadZeroEntryData();
                  }
                }}
                className="px-3 py-1 rounded bg-[#B91C1C] text-white text-sm font-semibold"
              >
                {t('finLockPeriodBtn')}
              </button>
            </div>
            {periodLocks.length > 0 && (
              <div className="flex flex-wrap gap-2 text-xs">
                {periodLocks.map((lk) => (
                  <span key={lk.period_label} className="px-2 py-0.5 rounded bg-[#090A0F] border border-[#B91C1C]/60 text-[#B91C1C] dark:text-red-400">
                    {lk.period_label} ({lk.reason ?? t('finLockedFallback')})
                  </span>
                ))}
              </div>
            )}
          </div>
        </section>

        {/* Camera / WhatsApp Supplier Receipt OCR Inbox */}
        <section className="bg-[#121521] p-4 rounded-lg border border-[#1E2438] space-y-3">
          <div className="font-semibold text-[#00F0FF]">{t('finOcrInboxTitle')}</div>
          <div className="flex flex-wrap gap-2">
            <select
              value={rcptChannel}
              onChange={(e) => setRcptChannel(e.target.value)}
              aria-label={t('finChannelAria')}
              className="bg-[#090A0F] text-[#F0F4FF] [color-scheme:dark] border border-[#1E2438] rounded px-2 py-1 text-sm"
            >
              <option value="WHATSAPP_OCR">{t('finChannelWhatsappOcr')}</option>
              <option value="CAMERA_OCR">{t('finChannelCameraOcr')}</option>
            </select>
            <input
              type="text"
              value={rcptSupplier}
              onChange={(e) => setRcptSupplier(e.target.value)}
              aria-label={t('finSupplierNameAria')}
              className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm flex-1"
            />
            <input
              type="number"
              value={rcptGrossMinor}
              onChange={(e) => setRcptGrossMinor(Number(e.target.value))}
              aria-label={t('finGrossMinorAria')}
              className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm w-28"
            />
            <input
              type="number"
              value={rcptVatMinor}
              onChange={(e) => setRcptVatMinor(Number(e.target.value))}
              aria-label={t('finVatMinorAria')}
              className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm w-24"
            />
            <select
              value={rcptCreditAcct}
              onChange={(e) => setRcptCreditAcct(e.target.value)}
              aria-label={t('finSettlementAcctAria')}
              className="bg-[#090A0F] text-[#F0F4FF] [color-scheme:dark] border border-[#1E2438] rounded px-2 py-1 text-sm"
            >
              <option value="2010">{t('finAcctPayable')}</option>
              <option value="1010">{t('finAcctCash')}</option>
            </select>
            <button
              onClick={async () => {
                const r = await authFetch('/api/v6/finance/receipt-inbox', {
                  method: 'POST',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({
                    source_channel: rcptChannel,
                    supplier_name: rcptSupplier,
                    gross_minor: rcptGrossMinor,
                    vat_minor: rcptVatMinor,
                    wht_minor: 0,
                  }),
                });
                if (r.ok) {
                  setStatus(t('finStatusReceiptIngested'));
                  await loadZeroEntryData();
                }
              }}
              className="px-3 py-1 rounded bg-[#3BA1E3] text-[#090A0F] text-sm font-semibold"
            >
              {t('finIngestReceiptBtn')}
            </button>
          </div>
          <div className="overflow-x-auto">
            <table className="w-full text-xs">
              <thead>
                <tr className="text-[#8A93B2] border-b border-[#1E2438]">
                  <th className="py-1.5 text-start">{t('finColSupplier')}</th>
                  <th className="py-1.5 text-start">{t('finColChannel')}</th>
                  <th className="py-1.5 text-end">{t('finColGross')}</th>
                  <th className="py-1.5 text-end">{t('finColInputVat')}</th>
                  <th className="py-1.5 text-start">{t('finColStatus')}</th>
                  <th className="py-1.5 text-end">{t('finColAction')}</th>
                </tr>
              </thead>
              <tbody>
                {receipts.map((rc) => (
                  <tr key={rc.receipt_id} className="border-b border-[#1E2438]/60">
                    <td className="py-1.5">{rc.supplier_name}</td>
                    <td className="py-1.5 text-[#8A93B2]">{rc.source_channel}</td>
                    <td className="py-1.5 text-end">{fmtMinor(rc.gross_minor)}</td>
                    <td className="py-1.5 text-end">{fmtMinor(rc.vat_minor)}</td>
                    <td className="py-1.5">{rc.status}</td>
                    <td className="py-1.5 text-end">
                      {rc.status === 'PENDING' ? (
                        <button
                          onClick={async () => {
                            const r = await authFetch('/api/v6/finance/receipt-inbox/confirm', {
                              method: 'POST',
                              headers: { 'Content-Type': 'application/json' },
                              body: JSON.stringify({ receipt_id: rc.receipt_id, credit_account_code: rcptCreditAcct }),
                            });
                            if (r.ok) {
                              setStatus(t('finStatusReceiptPosted', { id: rc.receipt_id, acct: rcptCreditAcct }));
                              await loadZeroEntryData();
                              await loadPulse();
                            }
                          }}
                          className="px-2 py-0.5 rounded bg-[#10B981] text-[#090A0F] font-semibold"
                        >
                          {t('finConfirmPostGl')}
                        </button>
                      ) : (
                        <span className="inline-flex items-center gap-2">
                          <span className="text-[#10B981]">{rc.posted_journal_id ?? t('finPostedBadge')}</span>
                          {rc.posted_journal_id ? (
                            <button
                              onClick={async () => {
                                if (!window.confirm(t('finReverseConfirm'))) return;
                                const r = await authFetch(`/api/v6/finance/journals/${encodeURIComponent(rc.posted_journal_id as string)}/reverse`, {
                                  method: 'POST',
                                  headers: { 'Content-Type': 'application/json' },
                                  body: JSON.stringify({ reason: 'finance-pulse UI' }),
                                });
                                if (r.ok) {
                                  setStatus(t('finReverseDone'));
                                  await loadZeroEntryData();
                                  await loadPulse();
                                } else {
                                  setStatus(`${r.status}`);
                                }
                              }}
                              className="px-2 py-0.5 rounded border border-[#F59E0B] text-[#F59E0B] font-semibold"
                            >
                              {t('finReverseJournal')}
                            </button>
                          ) : null}
                        </span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>

        {/* Master Budget vs Actual Variance & 13-Week Cash Runway What-If Simulator */}
        <section className="grid grid-cols-1 md:grid-cols-2 gap-4">
          <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438] space-y-3">
            <div className="font-semibold text-[#00F0FF]">
              {t('finBudgetVsActualTitle', { period: flashReport?.period_label ?? t('finPeriodCurrent') })}
            </div>
            <table className="w-full text-xs">
              <thead>
                <tr className="text-[#8A93B2] border-b border-[#1E2438]">
                  <th className="py-1.5 text-start">{t('finColCategory')}</th>
                  <th className="py-1.5 text-end">{t('finColBudget')}</th>
                  <th className="py-1.5 text-end">{t('finColActual')}</th>
                  <th className="py-1.5 text-end">{t('finColVariance')}</th>
                </tr>
              </thead>
              <tbody>
                {(flashReport?.rows ?? []).map((row) => (
                  <tr key={row.category} className="border-b border-[#1E2438]/60">
                    <td className="py-1.5 font-medium">{row.category}</td>
                    <td className="py-1.5 text-end">{fmtMinor(row.budget_minor)}</td>
                    <td className="py-1.5 text-end">{fmtMinor(row.actual_minor)}</td>
                    <td className={`py-1.5 text-end ${row.variance_minor >= 0 ? 'text-[#10B981]' : 'text-[#B91C1C] dark:text-red-400'}`}>
                      {fmtMinor(row.variance_minor)}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>

          <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438] space-y-3">
            <div className="flex items-center justify-between">
              <div className="font-semibold text-[#00F0FF]">{t('finRunwaySimTitle')}</div>
              <span className="text-xs font-bold text-[#F59E0B]">{t('finWeeksRunway', { weeks: runwaySim?.runway_weeks ?? 0 })}</span>
            </div>
            <div className="grid grid-cols-2 gap-3 text-xs">
              <label className="space-y-1">
                <span>{t('finWeeklyBurnDelta', { pct: burnDeltaPct })}</span>
                <input
                  type="range"
                  min={-40}
                  max={40}
                  value={burnDeltaPct}
                  onChange={(e) => setBurnDeltaPct(Number(e.target.value))}
                  className="w-full"
                />
              </label>
              <label className="space-y-1">
                <span>{t('finRevenueUplift', { pct: revUpliftPct })}</span>
                <input
                  type="range"
                  min={-30}
                  max={50}
                  value={revUpliftPct}
                  onChange={(e) => setRevUpliftPct(Number(e.target.value))}
                  className="w-full"
                />
              </label>
            </div>
            <div className="max-h-40 overflow-y-auto text-xs">
              <table className="w-full">
                <thead>
                  <tr className="text-[#8A93B2] border-b border-[#1E2438]">
                    <th className="py-1 text-start">{t('finColWeek')}</th>
                    <th className="py-1 text-end">{t('finColBurn')}</th>
                    <th className="py-1 text-end">{t('finColProjectedCash')}</th>
                  </tr>
                </thead>
                <tbody>
                  {(runwaySim?.projection_13_weeks ?? []).map((wk) => (
                    <tr key={wk.week} className="border-b border-[#1E2438]/50">
                      <td className="py-1">{t('finWeekLabel', { week: wk.week })}</td>
                      <td className="py-1 text-end text-[#8A93B2]">{fmtMinor(wk.weekly_burn_minor)}</td>
                      <td className={`py-1 text-end ${wk.projected_cash_minor >= 0 ? 'text-[#10B981]' : 'text-[#B91C1C] dark:text-red-400'}`}>
                        {fmtMinor(wk.projected_cash_minor)}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        </section>
      </div>
    </main>
  );
}
