'use client';

import React, { useState } from 'react';
import { useTranslations } from 'use-intl';

interface SolverRec {
  solver_name: string;
  summary_en: string;
  summary_ar: string;
  projected_impact_minor: number;
  confidence_bps: number;
  solve_ms: number;
}

interface GenUiCard {
  component: string;
  title: string;
  props: Record<string, number | string>;
}

export default function IntelligencePage() {
  const t = useTranslations('v6Suite');
  const [recs, setRecs] = useState<SolverRec[]>([]);
  const [health, setHealth] = useState<number | null>(null);
  const [cards, setCards] = useState<GenUiCard[]>([]);
  const [whatIfPct, setWhatIfPct] = useState<number>(5);
  const [status, setStatus] = useState<string>('');

  const runSolvers = async () => {
    const res = await fetch('/api/intel/run', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ branch_id: 'branch-1' }),
    });
    if (res.ok) {
      const data = await res.json();
      setHealth(data.bizarch?.bar_health_score ?? null);
      setRecs(data.recommendations ?? []);
    }
  };

  const loadGenui = async () => {
    const res = await fetch('/api/intel/genui');
    if (res.ok) {
      const data = await res.json();
      setCards(data.cards ?? []);
    }
  };

  const approveLatestDecision = async () => {
    const res = await fetch('/api/intel/decision-approve', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        decision_id: 1,
        owner_action: 'OWNER_APPROVED',
        realized_minor: 45000,
        actor_id: 'owner-1',
      }),
    });
    if (res.ok) {
      setStatus('Decision Ledger reconciled with realized EAS P&L.');
    }
  };

  return (
    <main className="min-h-screen bg-background text-foreground p-6">
      <div className="max-w-5xl mx-auto space-y-6">
        <header className="flex flex-wrap items-center justify-between gap-4 border-b border-border pb-4">
          <div>
            <h1 className="text-2xl font-bold text-primary">{t('intelTitle')}</h1>
            <p className="text-sm text-muted-foreground">{t('intelSubtitle')}</p>
          </div>
          <div className="flex flex-wrap gap-2">
            <button onClick={runSolvers} className="px-4 py-2 rounded bg-[#00F0FF] text-primary-foreground font-semibold">
              {t('runSolvers')}
            </button>
            <button onClick={loadGenui} className="px-4 py-2 rounded bg-[#8B5CF6] text-white font-semibold">
              {t('loadGenui')}
            </button>
            <button onClick={approveLatestDecision} className="px-4 py-2 rounded bg-[#10B981] text-primary-foreground font-semibold">
              {t('intelApprove')}
            </button>
          </div>
        </header>

        {status && <div className="text-sm text-[#10B981]">{status}</div>}

        {health !== null && (
          <div className="bg-card p-4 rounded-lg border border-[#10B981]">
            {t('intelHealthScore')}: <b>{health}/100</b>
          </div>
        )}

        <div className="bg-card p-4 rounded-lg border border-border flex items-center gap-4">
          <span className="text-xs text-muted-foreground">{t('intelWhatIfMargin')}: +{whatIfPct}%</span>
          <input
            type="range"
            min={1}
            max={25}
            value={whatIfPct}
            onChange={(e) => setWhatIfPct(Number(e.target.value))}
            className="flex-1"
          />
        </div>

        {cards.length > 0 && (
          <section className="grid grid-cols-1 md:grid-cols-3 gap-4">
            {cards.map((c) => (
              <div key={c.component + c.title} className="bg-card p-4 rounded-lg border border-[#8B5CF6] space-y-1">
                <div className="text-xs font-mono text-[#8B5CF6]">{c.component}</div>
                <div className="font-semibold">{c.title}</div>
                <div className="grid grid-cols-2 gap-2 pt-2 text-xs">
                  {Object.entries(c.props ?? {}).map(([k, v]) => (
                    <div key={k} className="rounded bg-muted/50 px-2 py-1.5">
                      <div className="text-[10px] uppercase tracking-wide text-muted-foreground">{k.replace(/_/g, ' ')}</div>
                      <div className="font-medium text-foreground truncate">{typeof v === 'object' ? JSON.stringify(v) : String(v ?? '—')}</div>
                    </div>
                  ))}
                </div>
              </div>
            ))}
          </section>
        )}

        <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
          {recs.map((r) => (
            <div key={r.solver_name} className="bg-card p-4 rounded-lg border border-border space-y-1">
              <div className="text-xs font-mono text-[#3BA1E3]">
                {r.solver_name} · {r.solve_ms}ms
              </div>
              <div className="font-semibold">{r.summary_en}</div>
              <div className="text-sm text-muted-foreground" dir="rtl">
                {r.summary_ar}
              </div>
              <div className="text-xs text-[#10B981]">
                {t('intelProjectedImpact')} ({whatIfPct}%): {((r.projected_impact_minor * (100 + whatIfPct)) / 10000).toFixed(2)}
              </div>
            </div>
          ))}
        </div>

        <section className="bg-card p-4 rounded-lg border border-border space-y-2">
          <div className="font-semibold text-primary">{t('intelCfoBiTitle')}</div>
          <div className="flex flex-wrap gap-2">
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/intelligence/breakeven-meter');
                if (r.ok) setStatus(await r.text());
              }}
              className="px-3 py-1 rounded bg-[#3BA1E3] text-primary-foreground text-sm font-semibold"
            >
              {t('intelBreakevenMeter')}
            </button>
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/intelligence/cost-shocks');
                if (r.ok) setStatus(await r.text());
              }}
              className="px-3 py-1 rounded bg-[#F59E0B] text-primary-foreground text-sm font-semibold"
            >
              {t('intelCostShocks')}
            </button>
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/intelligence/runway-whatif');
                if (r.ok) setStatus(await r.text());
              }}
              className="px-3 py-1 rounded bg-[#10B981] text-primary-foreground text-sm font-semibold"
            >
              {t('intelRunway13w')}
            </button>
            <button
              onClick={async () => {
                const r = await fetch('/api/v6/intelligence/flash-report');
                if (r.ok) setStatus(await r.text());
              }}
              className="px-3 py-1 rounded bg-[#8B5CF6] text-foreground text-sm font-semibold"
            >
              {t('intelFlashReport')}
            </button>
          </div>
          {status && <div className="text-xs text-muted-foreground break-all">{status}</div>}
        </section>
      </div>
    </main>
  );
}
