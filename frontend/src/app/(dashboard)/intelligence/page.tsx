'use client';

import React, { useEffect, useState } from 'react';
import { useTranslations, useLocale } from 'use-intl';
import BiCards from '@/components/BiCards';
import GenUiCards from '@/components/genui/GenUiCards';
import GuidedTour from '@/components/GuidedTour';
import { authFetch } from '@/lib/api';
import StateMessage from '@/components/ui/state-message';
import { useFormatCurrency } from '@/hooks/useFormatCurrency';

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
  const locale = useLocale();
  const fmt = useFormatCurrency();
  const [recs, setRecs] = useState<SolverRec[]>([]);
  const [health, setHealth] = useState<number | null>(null);
  const [cards, setCards] = useState<GenUiCard[]>([]);
  const [whatIfPct, setWhatIfPct] = useState<number>(5);
  const [status, setStatus] = useState<string>('');
  const [loadError, setLoadError] = useState(false);
  const [decided, setDecided] = useState<Record<string, 'approved' | 'ignored'>>({});
  const [decisionError, setDecisionError] = useState(false);

  const runSolvers = async () => {
    try {
      const res = await authFetch('/api/intel/run', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ branch_id: 'branch-1' }),
      });
      if (res.ok) {
        const data = await res.json();
        setHealth(data.bizarch?.bar_health_score ?? null);
        setRecs(data.recommendations ?? []);
        setLoadError(false);
      } else {
        setLoadError(true);
      }
    } catch {
      setLoadError(true);
    }
  };

  const loadGenui = async () => {
    try {
      const res = await authFetch('/api/intel/genui');
      if (res.ok) {
        const data = await res.json();
        setCards(data.cards ?? []);
        setLoadError(false);
      } else {
        setLoadError(true);
      }
    } catch {
      setLoadError(true);
    }
  };

  const decideRecommendation = async (rec: SolverRec, action: 'OWNER_APPROVED' | 'OWNER_IGNORED') => {
    setDecisionError(false);
    try {
      const res = await authFetch('/api/intel/decision-approve', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          decision_id: 1,
          owner_action: action,
          realized_minor: rec.projected_impact_minor,
          actor_id: 'owner-1',
        }),
      });
      if (res.ok) {
        setDecided((prev) => ({ ...prev, [rec.solver_name]: action === 'OWNER_APPROVED' ? 'approved' : 'ignored' }));
      } else {
        setDecisionError(true);
      }
    } catch {
      setDecisionError(true);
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
            <button onClick={loadGenui} className="px-4 py-2 rounded bg-[#6D28D9] text-white font-semibold min-h-11">
              {t('loadGenui')}
            </button>
          </div>
        </header>

        {status && <div className="text-sm text-[#10B981]">{status}</div>}

        {loadError && health === null && recs.length === 0 && (
          <>
            <StateMessage onRetry={() => void runSolvers()} />
            <p className="text-xs text-muted-foreground" role="status">{t('intelServiceNote')}</p>
          </>
        )}

        {decisionError && (
          <p className="text-sm text-red-600" role="alert">{t('intelDecisionFailed')}</p>
        )}
        {Object.keys(decided).length > 0 && (
          <p className="text-sm text-[#10B981]" role="status">{t('intelRecommendationSaved')}</p>
        )}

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
              <div key={c.component + c.title} className="bg-card p-4 rounded-lg border border-[#6D28D9] dark:border-violet-400/60 space-y-1">
                <div className="text-xs font-mono text-[#6D28D9] dark:text-violet-300">{c.component}</div>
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

        {recs.length > 0 && (
          <section aria-label={t('intelRecommendationsTitle')} className="space-y-3">
            <h2 className="font-semibold">{t('intelRecommendationsTitle')}</h2>
            <p className="text-xs text-muted-foreground">{t('intelNoAutoApply')}</p>
            <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
              {recs.map((r) => {
                const outcome = decided[r.solver_name];
                const impactMajor = (r.projected_impact_minor * (100 + whatIfPct)) / 10000;
                return (
                  <div key={r.solver_name} className="bg-card p-4 rounded-lg border border-border space-y-2">
                    <div className="font-semibold text-primary">
                      {t(`solverLabel${r.solver_name}` as never)}
                    </div>
                    <details className="text-xs text-muted-foreground">
                      <summary className="cursor-pointer">{t('solverDetailsLabel')}</summary>
                      <div className="font-mono pt-1" dir="ltr">{r.solver_name} · {r.solve_ms}ms</div>
                    </details>
                    <div>
                      <div className="text-[11px] font-semibold text-muted-foreground">{t('intelWhatColumn')}</div>
                      <div className="font-semibold" dir="auto">{r.summary_ar || r.summary_en}</div>
                      {locale.startsWith('ar') === false && r.summary_ar && r.summary_en && r.summary_ar !== r.summary_en && (
                        <div className="text-sm text-muted-foreground" dir="auto">{r.summary_en}</div>
                      )}
                    </div>
                    <div>
                      <div className="text-[11px] font-semibold text-muted-foreground">{t('intelWhyColumn')}</div>
                      <div className="text-sm">
                        {t('intelConfidenceLabel')}: {Math.round(r.confidence_bps / 100)}%
                      </div>
                    </div>
                    <div>
                      <div className="text-[11px] font-semibold text-muted-foreground">{t('intelExpectedImpactColumn')}</div>
                      <div className="text-sm font-semibold text-[#10B981]">
                        {t('intelProjectedImpact')} ({whatIfPct}%): {fmt(impactMajor)}
                      </div>
                    </div>
                    {outcome ? (
                      <p className="text-xs font-semibold text-[#10B981]" role="status">
                        {outcome === 'approved' ? t('intelApproveBtn') : t('intelIgnoreBtn')} ✓
                      </p>
                    ) : (
                      <div className="flex flex-wrap gap-2 pt-1">
                        <button
                          type="button"
                          onClick={() => void decideRecommendation(r, 'OWNER_APPROVED')}
                          className="px-4 py-2 rounded bg-[#10B981] text-primary-foreground text-sm font-semibold min-h-11"
                        >
                          {t('intelApproveBtn')}
                        </button>
                        <button
                          type="button"
                          onClick={() => void decideRecommendation(r, 'OWNER_IGNORED')}
                          className="px-4 py-2 rounded border border-border text-sm font-semibold min-h-11"
                        >
                          {t('intelIgnoreBtn')}
                        </button>
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          </section>
        )}

        <section className="bg-card p-4 rounded-lg border border-border space-y-2">
          <div className="font-semibold text-primary">{t('intelCfoBiTitle')}</div>
          <div className="flex flex-wrap gap-2">
            <button
              onClick={async () => {
                const r = await authFetch('/api/v6/intelligence/breakeven-meter');
                if (r.ok) setStatus(await r.text());
              }}
              className="px-3 py-1 rounded bg-[#3BA1E3] text-primary-foreground text-sm font-semibold"
            >
              {t('intelBreakevenMeter')}
            </button>
            <button
              onClick={async () => {
                const r = await authFetch('/api/v6/intelligence/cost-shocks');
                if (r.ok) setStatus(await r.text());
              }}
              className="px-3 py-1 rounded bg-[#F59E0B] text-primary-foreground text-sm font-semibold"
            >
              {t('intelCostShocks')}
            </button>
            <button
              onClick={async () => {
                const r = await authFetch('/api/v6/intelligence/runway-whatif');
                if (r.ok) setStatus(await r.text());
              }}
              className="px-3 py-1 rounded bg-[#10B981] text-primary-foreground text-sm font-semibold"
            >
              {t('intelRunway13w')}
            </button>
            <button
              onClick={async () => {
                const r = await authFetch('/api/v6/intelligence/flash-report');
                if (r.ok) setStatus(await r.text());
              }}
              className="px-3 py-1 rounded bg-[#6D28D9] text-white text-sm font-semibold"
            >
              {t('intelFlashReport')}
            </button>
          </div>
          {status && <div className="text-xs text-muted-foreground break-all">{status}</div>}
        </section>

        <GenUiCards />
        <BiCards />
        <SolverConfigSection t={t} />
        <GuidedTour />
      </div>
    </main>
  );
}

function SolverConfigSection({ t }: { t: ReturnType<typeof useTranslations> }) {
  const [cfg, setCfg] = useState({
    branch_id: 'branch-1', sku_id: '*', moq: 12, case_pack: 6,
    price_endings: '95,99,50', driver_capacity: 4, sla_window_min: 30,
  });
  const [branches, setBranches] = useState<string[]>([]);
  const [msg, setMsg] = useState('');

  const loadBranches = async () => {
    const r = await authFetch('/api/v6/intel/solver-config/list').catch(() => null);
    if (r?.ok) setBranches(((await r.json()).branches ?? []) as string[]);
  };
  useEffect(() => {
    let cancelled = false;
    void (async () => {
      const r = await authFetch('/api/v6/intel/solver-config/list').catch(() => null);
      if (!cancelled && r?.ok) setBranches(((await r.json()).branches ?? []) as string[]);
    })();
    return () => { cancelled = true; };
  }, []);

  const save = async () => {
    const payload = {
      branch_id: cfg.branch_id, sku_id: cfg.sku_id || '*',
      moq: Number(cfg.moq), case_pack: Number(cfg.case_pack),
      price_endings: cfg.price_endings.split(',').map((s) => Number(s.trim())).filter((n) => Number.isFinite(n)),
      driver_capacity: Number(cfg.driver_capacity), sla_window_min: Number(cfg.sla_window_min),
    };
    const r = await authFetch('/api/v6/intel/solver-config', {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(payload),
    }).catch(() => null);
    if (r?.ok) { setMsg(t('solverSaved')); void loadBranches(); }
  };

  const remove = async () => {
    const r = await authFetch(`/api/v6/intel/solver-config/${encodeURIComponent(cfg.branch_id)}`, { method: 'DELETE' }).catch(() => null);
    if (r?.ok) { setMsg(t('solverDeleted')); void loadBranches(); }
  };

  const field = (label: string, key: keyof typeof cfg, type: string = 'text') => (
    <label className="block text-xs space-y-1 text-muted-foreground">
      <span>{label}</span>
      <input type={type} value={String(cfg[key])}
        onChange={(e) => setCfg({ ...cfg, [key]: type === 'number' ? Number(e.target.value) : e.target.value })}
        className="block w-full rounded border border-border bg-background px-2 py-1.5 text-foreground" />
    </label>
  );

  return (
    <section className="bg-card p-4 rounded-lg border border-border space-y-3" aria-label={t('solverConfigTitle')}>
      <h2 className="font-semibold text-primary">{t('solverConfigTitle')}</h2>
      {branches.length > 0 && <div className="text-xs text-muted-foreground">{branches.join(', ')}</div>}
      <div className="grid grid-cols-2 md:grid-cols-3 gap-3">
        {field(t('solverBranchId'), 'branch_id')}
        {field(t('solverSkuId'), 'sku_id')}
        {field(t('solverMoq'), 'moq', 'number')}
        {field(t('solverCasePack'), 'case_pack', 'number')}
        {field(t('solverPriceEndings'), 'price_endings')}
        {field(t('solverDriverCap'), 'driver_capacity', 'number')}
        {field(t('solverSlaWindow'), 'sla_window_min', 'number')}
      </div>
      <div className="flex gap-2">
        <button type="button" onClick={() => void save()} className="px-3 py-1.5 rounded bg-primary text-primary-foreground text-xs font-semibold">{t('solverSave')}</button>
        <button type="button" onClick={() => void remove()} className="px-3 py-1.5 rounded border border-border text-xs">{t('solverDeleteBranch')}</button>
      </div>
      {msg && <div className="text-xs text-green-600" role="status">{msg}</div>}
    </section>
  );
}
