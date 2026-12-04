'use client';

import React, { useCallback, useEffect, useState } from 'react';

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
  const [pulse, setPulse] = useState<HumanPulse | null>(null);
  const [vault, setVault] = useState<CpaVault | null>(null);
  const [qrResult, setQrResult] = useState<string>('');
  const [status, setStatus] = useState<string>('');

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
        monthly_rent_minor: 1500000,
        monthly_utilities_minor: 300000,
        monthly_salaries_minor: 2400000,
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

  const generateInstaPayQr = async () => {
    const res = await fetch('/api/payments/qr-intent', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        layer: 'INSTAPAY_QR',
        order_id: 'PULSE-TEST',
        amount_minor: 15000,
        currency: 'EGP',
      }),
    });
    if (res.ok) {
      const data = await res.json();
      setQrResult(data.qr_payload ?? '');
    }
  };

  return (
    <main className="min-h-screen bg-[#090A0F] text-[#F0F4FF] p-6">
      <div className="max-w-5xl mx-auto space-y-6">
        <header className="flex flex-wrap items-center justify-between gap-4 border-b border-[#1E2438] pb-4">
          <div>
            <h1 className="text-2xl font-bold text-[#00F0FF]">Zero-Entry Owner Pulse</h1>
            <p className="text-sm text-[#8A93B2]">Plain-language cash, true daily net profit & 1-click CPA Vault</p>
          </div>
          <div className="flex gap-2">
            <button onClick={runWizard} className="px-4 py-2 rounded bg-[#3BA1E3] text-[#090A0F] font-semibold">
              Run 3-Min Wizard
            </button>
            <button onClick={exportCpa} className="px-4 py-2 rounded bg-[#10B981] text-[#090A0F] font-semibold">
              Send to My Accountant
            </button>
            <button onClick={generateInstaPayQr} className="px-4 py-2 rounded bg-[#8B5CF6] text-[#F0F4FF] font-semibold">
              InstaPay QR Test
            </button>
          </div>
        </header>

        {status && <div className="text-sm text-[#10B981]">{status}</div>}

        {pulse && (
          <section className="grid grid-cols-1 md:grid-cols-3 gap-4">
            <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438]">
              <div className="text-xs text-[#8A93B2]">Real Cash on Hand</div>
              <div className="text-2xl font-bold text-[#00F0FF]">{fmtMinor(pulse.real_cash_now_minor)}</div>
            </div>
            <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438]">
              <div className="text-xs text-[#8A93B2]">True Net Profit Today</div>
              <div className="text-2xl font-bold text-[#10B981]">{fmtMinor(pulse.true_net_profit_today_minor)}</div>
            </div>
            <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438]">
              <div className="text-xs text-[#8A93B2]">Cash Runway (Days)</div>
              <div className="text-2xl font-bold text-[#F59E0B]">{pulse.cash_runway_days}d</div>
            </div>
          </section>
        )}

        {vault && (
          <section className="bg-[#121521] p-4 rounded-lg border border-[#10B981]">
            <div className="font-semibold">CPA Vault Integrity: {vault.balanced ? 'BALANCED' : 'UNBALANCED'}</div>
            <div className="text-xs text-[#8A93B2] break-all">SHA-256: {vault.sha256_integrity_hash}</div>
          </section>
        )}

        {qrResult && (
          <section className="bg-[#121521] p-4 rounded-lg border border-[#8B5CF6]">
            <div className="text-xs text-[#8A93B2]">5-Layer Card Replacement QR Payload</div>
            <div className="font-mono text-sm break-all">{qrResult}</div>
          </section>
        )}
      </div>
    </main>
  );
}
