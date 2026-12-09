'use client';

import React, { useCallback, useEffect, useState } from 'react';
import { useTranslations } from 'use-intl';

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
    const res = await fetch('/api/finance/pulse');
    if (res.ok) {
      setPulse(await res.json());
    }
  }, []);

  const loadZeroEntryData = useCallback(async () => {
    const [ovhRes, lockRes, rcptRes, flashRes, runRes] = await Promise.all([
      fetch('/api/v6/finance/overheads').catch(() => null),
      fetch('/api/v6/finance/period-lock').catch(() => null),
      fetch('/api/v6/finance/receipt-inbox').catch(() => null),
      fetch('/api/v6/intelligence/flash-report').catch(() => null),
      fetch(`/api/v6/intelligence/runway-whatif?weekly_burn_delta_bps=${burnDeltaPct * 100}&revenue_uplift_bps=${revUpliftPct * 100}`).catch(() => null),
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
      fetch('/api/finance/pulse').then((r) => (r.ok ? r.json() : null)).catch(() => null),
      fetch('/api/v6/finance/overheads').then((r) => (r.ok ? r.json() : null)).catch(() => null),
      fetch('/api/v6/finance/period-lock').then((r) => (r.ok ? r.json() : null)).catch(() => null),
      fetch('/api/v6/finance/receipt-inbox').then((r) => (r.ok ? r.json() : null)).catch(() => null),
      fetch('/api/v6/intelligence/flash-report').then((r) => (r.ok ? r.json() : null)).catch(() => null),
      fetch(`/api/v6/intelligence/runway-whatif?weekly_burn_delta_bps=${burnDeltaPct * 100}&revenue_uplift_bps=${revUpliftPct * 100}`)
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
    setStatus('Configuring...');
    const res = await fetch('/api/finance/wizard', {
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
      setStatus('3-Minute Wizard Applied');
      await loadPulse();
    }
  };

  const exportCpa = async () => {
    const res = await fetch('/api/finance/cpa-vault');
    if (res.ok) {
      setVault(await res.json());
    }
  };

  const generateQr = async () => {
    const res = await fetch('/api/payments/qr-intent', {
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
      setStatus(`EMVCo QR (${qrLayer}) persisted: ${data.intent_id}`);
    }
  };

  const registerAsset = async () => {
    const res = await fetch('/api/finance/fixed-assets', {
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
      setStatus(`EAS 10 Asset Registered: ${data.asset_id}`);
    }
  };

  const runDepreciation = async () => {
    const res = await fetch('/api/finance/fixed-assets/depreciate', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ actor_id: 'owner-1' }),
    });
    if (res.ok) {
      const data = await res.json();
      setStatus(`EAS 10 Monthly Depreciation Posted: ${fmtMinor(data.total_dep_minor ?? 0)}`);
      await loadPulse();
    }
  };

  const reconcileBank = async () => {
    const res = await fetch('/api/finance/bank-reconcile', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        source_format: 'CSV',
        payload: 'date,amount,ref\n2026-12-05,150.00,INSTAPAY-001',
      }),
    });
    if (res.ok) {
      const data = await res.json();
      setStatus(`Bank Auto-Match: ${data.matched}/${data.total} matched`);
    }
  };

  return (
    <main className="min-h-screen bg-background text-foreground p-6">
      <div className="max-w-5xl mx-auto space-y-6">
        <header className="flex flex-wrap items-center justify-between gap-4 border-b border-border pb-4">
          <div>
            <h1 className="text-2xl font-bold text-primary">{t('financeTitle')}</h1>
            <p className="text-sm text-muted-foreground">{t('financeSubtitle')}</p>
          </div>
          <div className="flex flex-wrap gap-2">
            <button onClick={runWizard} className="px-4 py-2 rounded bg-[#3BA1E3] text-primary-foreground font-semibold">
              {t('runWizard')}
            </button>
            <button onClick={exportCpa} className="px-4 py-2 rounded bg-[#10B981] text-primary-foreground font-semibold">
              {t('downloadCpaZip')}
            </button>
            <a
              href="/api/finance/cpa-vault.zip"
              className="px-4 py-2 rounded border border-[#10B981] text-[#10B981] font-semibold"
            >
              ZIP
            </a>
          </div>
        </header>

        {status && <div className="text-sm text-[#10B981]">{status}</div>}

        {pulse && (
          <section className="grid grid-cols-1 md:grid-cols-4 gap-4">
            <div className="bg-card p-4 rounded-lg border border-border">
              <div className="text-xs text-muted-foreground">{t('finRealCash')}</div>
              <div className="text-2xl font-bold text-primary">{fmtMinor(pulse.real_cash_now_minor)}</div>
            </div>
            <div className="bg-card p-4 rounded-lg border border-border">
              <div className="text-xs text-muted-foreground">{t('finBankWallets')}</div>
              <div className="text-2xl font-bold text-[#3BA1E3]">{fmtMinor(pulse.bank_and_wallets_minor)}</div>
            </div>
            <div className="bg-card p-4 rounded-lg border border-border">
              <div className="text-xs text-muted-foreground">{t('finNetProfitToday')}</div>
              <div className="text-2xl font-bold text-[#10B981]">{fmtMinor(pulse.true_net_profit_today_minor)}</div>
            </div>
            <div className="bg-card p-4 rounded-lg border border-border">
              <div className="text-xs text-muted-foreground">{t('finRunway')}</div>
              <div className="text-2xl font-bold text-[#F59E0B]">{pulse.cash_runway_days}d</div>
            </div>
          </section>
        )}

        <section className="grid grid-cols-1 md:grid-cols-2 gap-4">
          <div className="bg-card p-4 rounded-lg border border-border space-y-3">
            <div className="font-semibold text-primary">{t('generateQr')}</div>
            <div className="flex flex-wrap gap-2">
              <select
                value={qrLayer}
                onChange={(e) => setQrLayer(e.target.value)}
                className="bg-background border border-border rounded px-2 py-1 text-sm"
              >
                <option value="INSTAPAY_QR">InstaPay QR (0% MDR)</option>
                <option value="MEEZA_QR">Meeza QR</option>
                <option value="SARIE_QR">SARIE / mada QR</option>
                <option value="WALLET_QR">Mobile Wallet QR</option>
                <option value="PAY_LINK">Payment Link</option>
              </select>
              <label className="flex flex-col gap-1 text-xs text-muted-foreground">
                <span>Amount (EGP)</span>
                <input
                  type="number"
                  step="0.01"
                  value={qrAmountMinor / 100}
                  onChange={(e) => setQrAmountMinor(Math.round((Number(e.target.value) || 0) * 100))}
                  aria-label="QR amount (EGP)"
                  className="bg-background text-foreground border border-input rounded px-2 py-1 text-sm w-28"
                />
              </label>
              <input
                type="text"
                value={qrAlias}
                onChange={(e) => setQrAlias(e.target.value)}
                className="bg-background border border-border rounded px-2 py-1 text-sm flex-1"
              />
              <button onClick={generateQr} className="px-3 py-1 rounded bg-[#8B5CF6] text-white text-sm font-semibold">
                {t('generateQr')}
              </button>
            </div>
            {qrResult && <div className="font-mono text-xs break-all text-[#10B981]">{qrResult}</div>}
          </div>

          <div className="bg-card p-4 rounded-lg border border-border space-y-3">
            <div className="font-semibold text-primary">{t('finEas10Title')}</div>
            <div className="flex flex-wrap gap-2">
              <label className="flex flex-col gap-1 text-xs text-muted-foreground">
                <span>Monthly Rent (EGP)</span>
                <input
                  type="number"
                  step="0.01"
                  value={rentMinor / 100}
                  onChange={(e) => setRentMinor(Math.round((Number(e.target.value) || 0) * 100))}
                  aria-label="Monthly Rent (EGP)"
                  className="bg-background text-foreground border border-input rounded px-2 py-1 text-sm w-28"
                />
              </label>
              <label className="flex flex-col gap-1 text-xs text-muted-foreground">
                <span>Monthly Salaries (EGP)</span>
                <input
                  type="number"
                  step="0.01"
                  value={salariesMinor / 100}
                  onChange={(e) => setSalariesMinor(Math.round((Number(e.target.value) || 0) * 100))}
                  aria-label="Monthly Salaries (EGP)"
                  className="bg-background text-foreground border border-input rounded px-2 py-1 text-sm w-28"
                />
              </label>
              <label className="flex flex-col gap-1 text-xs text-muted-foreground flex-1">
                <span>Asset Name</span>
                <input
                  type="text"
                  value={assetName}
                  onChange={(e) => setAssetName(e.target.value)}
                  aria-label="Asset Name"
                  className="bg-background text-foreground border border-input rounded px-2 py-1 text-sm w-full"
                />
              </label>
              <label className="flex flex-col gap-1 text-xs text-muted-foreground">
                <span>Asset Cost (EGP)</span>
                <input
                  type="number"
                  step="0.01"
                  value={assetCostMinor / 100}
                  onChange={(e) => setAssetCostMinor(Math.round((Number(e.target.value) || 0) * 100))}
                  aria-label="Asset Cost (EGP)"
                  className="bg-background text-foreground border border-input rounded px-2 py-1 text-sm w-28"
                />
              </label>
            </div>
            <div className="flex flex-wrap gap-2">
              <button onClick={registerAsset} className="px-3 py-1 rounded bg-[#3BA1E3] text-primary-foreground text-sm font-semibold">
                {t('finRegisterAsset')}
              </button>
              <button onClick={runDepreciation} className="px-3 py-1 rounded bg-[#F59E0B] text-primary-foreground text-sm font-semibold">
                {t('finDepreciate')}
              </button>
              <button onClick={reconcileBank} className="px-3 py-1 rounded bg-[#10B981] text-primary-foreground text-sm font-semibold">
                {t('finBankMatch')}
              </button>
            </div>
          </div>
        </section>

        {vault && (
          <section className="bg-card p-4 rounded-lg border border-[#10B981]">
            <div className="font-semibold">{t('finCpaVaultIntegrity')}: {vault.balanced ? 'BALANCED' : 'UNBALANCED'}</div>
            <div className="text-xs text-muted-foreground break-all">SHA-256: {vault.sha256_integrity_hash}</div>
          </section>
        )}

        <section className="bg-card p-4 rounded-lg border border-border space-y-4">
          <div className="font-semibold text-primary">{t('finZeroEntryTitle')}</div>
          <div className="flex flex-wrap gap-2">
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/finance/overheads', { method: 'POST' });
                if (r.ok) {
                  setStatus('Daily 1/30th overheads accrued');
                  await loadZeroEntryData();
                }
              }}
              className="px-3 py-1 rounded bg-[#3BA1E3] text-primary-foreground text-sm font-semibold"
            >
              {t('finAccrueOverheads')}
            </button>
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/finance/egypt-vat');
                if (r.ok) setStatus(`Egypt VAT: ${await r.text()}`);
              }}
              className="px-3 py-1 rounded bg-[#10B981] text-primary-foreground text-sm font-semibold"
            >
              {t('finEgyptVat')}
            </button>
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/finance/egypt-form41');
                if (r.ok) setStatus(`Form 41 WHT: ${await r.text()}`);
              }}
              className="px-3 py-1 rounded bg-[#8B5CF6] text-foreground text-sm font-semibold"
            >
              {t('finForm41Wht')}
            </button>
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/finance/eas24-deferred-tax');
                if (r.ok) setStatus(`EAS 24 Deferred Tax: ${await r.text()}`);
              }}
              className="px-3 py-1 rounded bg-[#F59E0B] text-primary-foreground text-sm font-semibold"
            >
              {t('finEas24Deferred')}
            </button>
          </div>

          {overheads.length > 0 && (
            <div className="text-xs text-muted-foreground space-y-1">
              {overheads.map((o) => (
                <div key={o.overhead_id} className="flex justify-between border-b border-border py-1">
                  <span>{o.name} ({o.category})</span>
                  <span>{fmtMinor(o.monthly_amount_minor)}/mo · Last: {o.last_accrued_date ?? 'Pending'}</span>
                </div>
              ))}
            </div>
          )}

          {/* Hard Fiscal Period Locks */}
          <div className="border-t border-border pt-3 space-y-2">
            <div className="text-sm font-semibold text-[#F59E0B]">Hard Fiscal Period Locks</div>
            <div className="flex flex-wrap gap-2">
              <input
                type="text"
                value={lockPeriodLabel}
                onChange={(e) => setLockPeriodLabel(e.target.value)}
                aria-label="Fiscal period label"
                placeholder="YYYY-MM"
                className="bg-background border border-border rounded px-2 py-1 text-sm w-28"
              />
              <input
                type="text"
                value={lockReason}
                onChange={(e) => setLockReason(e.target.value)}
                aria-label="Period lock reason"
                placeholder="Reason"
                className="bg-background border border-border rounded px-2 py-1 text-sm flex-1"
              />
              <button
                onClick={async () => {
                  const r = await fetch('/api/v6/finance/period-lock', {
                    method: 'POST',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({ period_label: lockPeriodLabel, locked_by: 'owner-1', reason: lockReason }),
                  });
                  if (r.ok) {
                    setStatus(`Hard-locked fiscal period ${lockPeriodLabel}`);
                    await loadZeroEntryData();
                  }
                }}
                className="px-3 py-1 rounded bg-[#EF4444] text-white text-sm font-semibold"
              >
                Lock Fiscal Period
              </button>
            </div>
            {periodLocks.length > 0 && (
              <div className="flex flex-wrap gap-2 text-xs">
                {periodLocks.map((lk) => (
                  <span key={lk.period_label} className="px-2 py-0.5 rounded bg-background border border-[#EF4444]/40 text-[#EF4444]">
                    {lk.period_label} ({lk.reason ?? 'Locked'})
                  </span>
                ))}
              </div>
            )}
          </div>
        </section>

        {/* Camera / WhatsApp Supplier Receipt OCR Inbox */}
        <section className="bg-card p-4 rounded-lg border border-border space-y-3">
          <div className="font-semibold text-primary">Supplier Receipt OCR Inbox (Camera / WhatsApp)</div>
          <div className="flex flex-wrap gap-2">
            <select
              value={rcptChannel}
              onChange={(e) => setRcptChannel(e.target.value)}
              aria-label="Receipt channel"
              className="bg-background border border-border rounded px-2 py-1 text-sm"
            >
              <option value="WHATSAPP_OCR">WhatsApp OCR</option>
              <option value="CAMERA_OCR">Camera OCR</option>
            </select>
            <input
              type="text"
              value={rcptSupplier}
              onChange={(e) => setRcptSupplier(e.target.value)}
              aria-label="Supplier name"
              className="bg-background border border-border rounded px-2 py-1 text-sm flex-1"
            />
            <label className="flex flex-col gap-1 text-xs text-muted-foreground">
              <span>Gross (EGP)</span>
              <input
                type="number"
                step="0.01"
                value={rcptGrossMinor / 100}
                onChange={(e) => setRcptGrossMinor(Math.round((Number(e.target.value) || 0) * 100))}
                aria-label="Receipt gross (EGP)"
                className="bg-background text-foreground border border-input rounded px-2 py-1 text-sm w-28"
              />
            </label>
            <label className="flex flex-col gap-1 text-xs text-muted-foreground">
              <span>VAT (EGP)</span>
              <input
                type="number"
                step="0.01"
                value={rcptVatMinor / 100}
                onChange={(e) => setRcptVatMinor(Math.round((Number(e.target.value) || 0) * 100))}
                aria-label="Receipt VAT (EGP)"
                className="bg-background text-foreground border border-input rounded px-2 py-1 text-sm w-24"
              />
            </label>
            <select
              value={rcptCreditAcct}
              onChange={(e) => setRcptCreditAcct(e.target.value)}
              aria-label="Settlement account"
              className="bg-background border border-border rounded px-2 py-1 text-sm"
            >
              <option value="2010">Cr Accounts Payable (2010)</option>
              <option value="1010">Cr Cash (1010)</option>
            </select>
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/finance/receipt-inbox', {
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
                  setStatus('Ingested supplier receipt into OCR inbox');
                  await loadZeroEntryData();
                }
              }}
              className="px-3 py-1 rounded bg-[#3BA1E3] text-primary-foreground text-sm font-semibold"
            >
              Ingest Receipt
            </button>
          </div>
          <div className="overflow-x-auto">
            <table className="w-full text-xs">
              <thead>
                <tr className="text-muted-foreground border-b border-border">
                  <th className="py-1.5 text-left">Supplier</th>
                  <th className="py-1.5 text-left">Channel</th>
                  <th className="py-1.5 text-right">Gross</th>
                  <th className="py-1.5 text-right">Input VAT</th>
                  <th className="py-1.5 text-left">Status</th>
                  <th className="py-1.5 text-right">Action</th>
                </tr>
              </thead>
              <tbody>
                {receipts.map((rc) => (
                  <tr key={rc.receipt_id} className="border-b border-border/60">
                    <td className="py-1.5">{rc.supplier_name}</td>
                    <td className="py-1.5 text-muted-foreground">{rc.source_channel}</td>
                    <td className="py-1.5 text-right">{fmtMinor(rc.gross_minor)}</td>
                    <td className="py-1.5 text-right">{fmtMinor(rc.vat_minor)}</td>
                    <td className="py-1.5">{rc.status}</td>
                    <td className="py-1.5 text-right">
                      {rc.status === 'PENDING' ? (
                        <button
                          onClick={async () => {
                            const r = await fetch('/api/v6/finance/receipt-inbox/confirm', {
                              method: 'POST',
                              headers: { 'Content-Type': 'application/json' },
                              body: JSON.stringify({ receipt_id: rc.receipt_id, credit_account_code: rcptCreditAcct }),
                            });
                            if (r.ok) {
                              setStatus(`Posted receipt ${rc.receipt_id} (Dr Inventory/Expense + Input VAT -> Cr ${rcptCreditAcct})`);
                              await loadZeroEntryData();
                              await loadPulse();
                            }
                          }}
                          className="px-2 py-0.5 rounded bg-[#10B981] text-primary-foreground font-semibold"
                        >
                          Confirm &amp; Post GL
                        </button>
                      ) : (
                        <span className="text-[#10B981]">{rc.posted_journal_id ?? 'POSTED'}</span>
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
          <div className="bg-card p-4 rounded-lg border border-border space-y-3">
            <div className="font-semibold text-primary">
              Master Budget vs. Actual ({flashReport?.period_label ?? 'Current'})
            </div>
            <table className="w-full text-xs">
              <thead>
                <tr className="text-muted-foreground border-b border-border">
                  <th className="py-1.5 text-left">Category</th>
                  <th className="py-1.5 text-right">Budget</th>
                  <th className="py-1.5 text-right">Actual</th>
                  <th className="py-1.5 text-right">Variance</th>
                </tr>
              </thead>
              <tbody>
                {(flashReport?.rows ?? []).map((row) => (
                  <tr key={row.category} className="border-b border-border/60">
                    <td className="py-1.5 font-medium">{row.category}</td>
                    <td className="py-1.5 text-right">{fmtMinor(row.budget_minor)}</td>
                    <td className="py-1.5 text-right">{fmtMinor(row.actual_minor)}</td>
                    <td className={`py-1.5 text-right ${row.variance_minor >= 0 ? 'text-[#10B981]' : 'text-[#EF4444]'}`}>
                      {fmtMinor(row.variance_minor)}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>

          <div className="bg-card p-4 rounded-lg border border-border space-y-3">
            <div className="flex items-center justify-between">
              <div className="font-semibold text-primary">13-Week Cash Runway &quot;What-If&quot; Simulator</div>
              <span className="text-xs font-bold text-[#F59E0B]">{runwaySim?.runway_weeks ?? 0}w runway</span>
            </div>
            <div className="grid grid-cols-2 gap-3 text-xs">
              <label className="space-y-1">
                <span>Weekly Burn Delta: {burnDeltaPct}%</span>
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
                <span>Revenue Uplift: {revUpliftPct}%</span>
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
                  <tr className="text-muted-foreground border-b border-border">
                    <th className="py-1 text-left">Week</th>
                    <th className="py-1 text-right">Burn</th>
                    <th className="py-1 text-right">Projected Cash</th>
                  </tr>
                </thead>
                <tbody>
                  {(runwaySim?.projection_13_weeks ?? []).map((wk) => (
                    <tr key={wk.week} className="border-b border-border/50">
                      <td className="py-1">W{wk.week}</td>
                      <td className="py-1 text-right text-muted-foreground">{fmtMinor(wk.weekly_burn_minor)}</td>
                      <td className={`py-1 text-right ${wk.projected_cash_minor >= 0 ? 'text-[#10B981]' : 'text-[#EF4444]'}`}>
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
