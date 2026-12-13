'use client';

import { useEffect, useState } from 'react';
import { useTranslations } from 'use-intl';
import { authFetch } from '@/lib/api';

/**
 * §3.4 Generative UI — flag-gated, offline-safe.
 * Consumes the Rust SafeGenUiCard pipeline (`GET /api/intel/genui`) whose
 * server-side validator (`validate_genui_card`) restricts components to
 * ALLOWED_GENUI_COMPONENTS. This catalog mirrors that list 1:1; unknown
 * components are dropped client-side too (defense in depth).
 * Enable with NEXT_PUBLIC_ORDERIX_GENUI=1. When disabled or offline, the
 * intelligence page renders static <BiCards/> exactly as before.
 * Invariant #3: zero @openuidev imports in POS/KDS/kiosk paths — this
 * component is mounted only on /intelligence.
 */
export const GENUI_ENABLED = process.env.NEXT_PUBLIC_ORDERIX_GENUI === '1';

interface GenUiCard {
  component: string;
  title: string;
  props: Record<string, unknown>;
}

const KNOWN_COMPONENTS = new Set([
  'MetricTile',
  'ComparisonTable',
  'TrendSparkline',
  'LeakAlertCard',
  'WhatIfSlider',
  'DecisionApprovalCard',
]);

function num(props: Record<string, unknown>, key: string): number {
  const v = props[key];
  return typeof v === 'number' ? v : 0;
}

function fmtMinor(minor: number): string {
  return (minor / 100).toFixed(2);
}

function MetricTile({ title, props }: { title: string; props: Record<string, unknown> }) {
  const rows: Array<[string, number]> = [
    ['cash_on_hand_minor', num(props, 'cash_on_hand_minor')],
    ['bank_balance_minor', num(props, 'bank_balance_minor')],
    ['net_profit_today_minor', num(props, 'net_profit_today_minor')],
    ['revenue_today_minor', num(props, 'revenue_today_minor')],
    ['cogs_today_minor', num(props, 'cogs_today_minor')],
    ['ap_owed_minor', num(props, 'ap_owed_minor')],
  ];
  return (
    <section className="rounded-xl border border-border bg-card p-4">
      <h3 className="font-semibold text-card-foreground">{title}</h3>
      <dl className="mt-2 grid grid-cols-2 gap-2 text-sm sm:grid-cols-3">
        {rows.map(([k, v]) => (
          <div key={k}>
            <dt className="text-xs text-muted-foreground">{k.replace(/_minor$/, '')}</dt>
            <dd className="font-medium tabular-nums text-card-foreground">{fmtMinor(v)}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}

function LeakAlertCard({ title, props }: { title: string; props: Record<string, unknown> }) {
  const t = useTranslations('genui');
  return (
    <section className="rounded-xl border border-amber-300 bg-amber-50 p-4 dark:border-amber-700 dark:bg-amber-950/30">
      <h3 className="font-semibold text-card-foreground">{title}</h3>
      <p className="mt-1 text-sm text-muted-foreground">
        {t('voidsToday', { count: num(props, 'void_count_today') })} ·{' '}
        {t('topLeak', { amount: fmtMinor(num(props, 'top_leak_minor')) })}
      </p>
    </section>
  );
}

function WhatIfSlider({ title, props }: { title: string; props: Record<string, unknown> }) {
  const target = num(props, 'daily_break_even_target_minor');
  const progress = Math.max(0, Math.min(100, num(props, 'break_even_progress_bps') / 100));
  return (
    <section className="rounded-xl border border-border bg-card p-4">
      <h3 className="font-semibold text-card-foreground">{title}</h3>
      <div
        role="progressbar"
        aria-valuenow={Math.round(progress)}
        aria-valuemin={0}
        aria-valuemax={100}
        className="mt-3 h-2 overflow-hidden rounded-full bg-muted"
      >
        <div className="h-full bg-primary" style={{ width: `${progress}%` }} />
      </div>
      <p className="mt-2 text-sm text-muted-foreground">
        {fmtMinor(target)} · {progress.toFixed(0)}%
      </p>
    </section>
  );
}

function CardView({ card }: { card: GenUiCard }) {
  switch (card.component) {
    case 'MetricTile':
      return <MetricTile title={card.title} props={card.props} />;
    case 'LeakAlertCard':
      return <LeakAlertCard title={card.title} props={card.props} />;
    case 'WhatIfSlider':
      return <WhatIfSlider title={card.title} props={card.props} />;
    default:
      return null;
  }
}

export default function GenUiCards() {
  const [cards, setCards] = useState<GenUiCard[]>([]);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (!GENUI_ENABLED) return;
    let cancelled = false;
    void (async () => {
      try {
        const res = await authFetch('/api/intel/genui');
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const body = await res.json();
        const list: GenUiCard[] = Array.isArray(body?.cards) ? body.cards : [];
        if (!cancelled) {
          setCards(list.filter((c) => KNOWN_COMPONENTS.has(c.component)));
          setFailed(false);
        }
      } catch {
        if (!cancelled) setFailed(true);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  if (!GENUI_ENABLED || failed || cards.length === 0) return null;

  return (
    <div className="grid gap-4 md:grid-cols-2">
      {cards.map((c, i) => (
        <CardView key={`${c.component}-${i}`} card={c} />
      ))}
    </div>
  );
}
