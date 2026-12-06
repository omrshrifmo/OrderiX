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

  const loadPulse = useCallback(async () => {
    const res = await fetch('/api/finance/pulse');
    if (res.ok) {
      setPulse(await res.json());
    }
  }, []);

  useEffect(() => {
    let active = true;
    fetch('/api/finance/pulse')
      .then((res) => (res.ok ? res.json() : null))
      .then((data: HumanPulse | null) => {
        if (active && data) {
          setPulse(data);
        }
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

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
              ZIP
            </a>
          </div>
        </header>

        {status && <div className="text-sm text-[#10B981]">{status}</div>}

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
              <div className="text-2xl font-bold text-[#F59E0B]">{pulse.cash_runway_days}d</div>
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
                className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm"
              >
                <option value="INSTAPAY_QR">InstaPay QR (0% MDR)</option>
                <option value="MEEZA_QR">Meeza QR</option>
                <option value="SARIE_QR">SARIE / mada QR</option>
                <option value="WALLET_QR">Mobile Wallet QR</option>
                <option value="PAY_LINK">Payment Link</option>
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
              <button onClick={generateQr} className="px-3 py-1 rounded bg-[#8B5CF6] text-white text-sm font-semibold">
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
                aria-label="Rent minor"
                className="bg-[#090A0F] border border-[#1E2438] rounded px-2 py-1 text-sm w-28"
              />
              <input
                type="number"
                value={salariesMinor}
                onChange={(e) => setSalariesMinor(Number(e.target.value))}
                aria-label="Salaries minor"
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
            <div className="font-semibold">{t('finCpaVaultIntegrity')}: {vault.balanced ? 'BALANCED' : 'UNBALANCED'}</div>
            <div className="text-xs text-[#8A93B2] break-all">SHA-256: {vault.sha256_integrity_hash}</div>
          </section>
        )}

        <section className="bg-[#121521] p-4 rounded-lg border border-[#1E2438] space-y-3">
          <div className="font-semibold text-[#00F0FF]">{t('finZeroEntryTitle')}</div>
          <div className="flex flex-wrap gap-2">
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/finance/overheads', { method: 'POST' });
                if (r.ok) setStatus('Daily 1/30th overheads accrued');
              }}
              className="px-3 py-1 rounded bg-[#3BA1E3] text-[#090A0F] text-sm font-semibold"
            >
              {t('finAccrueOverheads')}
            </button>
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/finance/egypt-vat');
                if (r.ok) setStatus(`Egypt VAT: ${await r.text()}`);
              }}
              className="px-3 py-1 rounded bg-[#10B981] text-[#090A0F] text-sm font-semibold"
            >
              {t('finEgyptVat')}
            </button>
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/finance/egypt-form41');
                if (r.ok) setStatus(`Form 41 WHT: ${await r.text()}`);
              }}
              className="px-3 py-1 rounded bg-[#8B5CF6] text-[#F0F4FF] text-sm font-semibold"
            >
              {t('finForm41Wht')}
            </button>
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/finance/eas24-deferred-tax');
                if (r.ok) setStatus(`EAS 24 Deferred Tax: ${await r.text()}`);
              }}
              className="px-3 py-1 rounded bg-[#F59E0B] text-[#090A0F] text-sm font-semibold"
            >
              {t('finEas24Deferred')}
            </button>
          </div>
        </section>
      </div>
    </main>
  );
}
