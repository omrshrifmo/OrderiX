'use client';

import React, { useState } from 'react';
import { usePathname } from 'next/navigation';
import { useTranslations } from 'use-intl';

export type OperationsV6Tab =
  | 'all'
  | 'aggregators'
  | 'entertainment'
  | 'menu-engineering'
  | 'reservations'
  | 'unified-inbox';

interface OperationsV6PageProps {
  activeTab?: OperationsV6Tab;
}

export default function OperationsV6Page({ activeTab }: OperationsV6PageProps) {
  const pathname = usePathname();
  const resolvedTab: OperationsV6Tab =
    activeTab ??
    (pathname?.includes('/aggregators')
      ? 'aggregators'
      : pathname?.includes('/entertainment')
        ? 'entertainment'
        : pathname?.includes('/menu-engineering')
          ? 'menu-engineering'
          : pathname?.includes('/reservations')
            ? 'reservations'
            : pathname?.includes('/unified-inbox')
              ? 'unified-inbox'
              : 'all');
  const t = useTranslations('v6Suite');
  const [lastResult, setLastResult] = useState<{ label: string; status: number; data: Record<string, unknown> } | null>(null);
  const [sessionId, setSessionId] = useState<string>('');
  const [sku, setSku] = useState<string>('SHIRT');
  const [kdsLane, setKdsLane] = useState<string>('SHISHA');
  const [aggPlatform, setAggPlatform] = useState<string>('TALABAT');

  const callEndpoint = async (label: string, url: string, method: 'GET' | 'POST', body?: unknown) => {
    const res = await fetch(url, {
      method,
      headers: body ? { 'Content-Type': 'application/json' } : undefined,
      body: body ? JSON.stringify(body) : undefined,
    });
    const data = await res.json();
    if (data?.session_id) setSessionId(data.session_id);
    setLastResult({ label, status: res.status, data: typeof data === 'object' && data !== null ? data : { value: data } });
  };

  const tabTitle: Record<OperationsV6Tab, string> = {
    all: t('opsTitle'),
    aggregators: 'Aggregators & Delivery',
    entertainment: 'Entertainment & KDS Lanes',
    'menu-engineering': 'Menu Engineering & Variants',
    reservations: 'Reservations & Tables',
    'unified-inbox': 'Unified Inbox',
  };

  return (
    <main className="min-h-screen bg-background text-foreground p-6">
      <div className="max-w-5xl mx-auto space-y-6">
        <header className="flex flex-wrap items-center justify-between gap-4 border-b border-border pb-4">
          <div>
            <h1 className="text-2xl font-bold text-primary">{tabTitle[resolvedTab]}</h1>
            <p className="text-sm text-muted-foreground">{t('opsSubtitle')}</p>
          </div>
          <button
            onClick={() => callEndpoint('Profit Autopilot', '/api/workforce/profit-autopilot', 'GET')}
            className="px-4 py-2 rounded bg-[#10B981] text-primary-foreground font-semibold"
          >
            {t('scanAutopilot')}
          </button>
        </header>

        <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
          <div className="p-4 rounded-lg bg-card border border-border space-y-2">
            <div className="font-semibold text-primary">{t('opsKdsEntertainmentTitle')}</div>
            <select
              value={kdsLane}
              onChange={(e) => setKdsLane(e.target.value)}
              className="w-full bg-background border border-border rounded px-2 py-1 text-sm"
            >
              <option value="KITCHEN">KITCHEN</option>
              <option value="BARISTA">BARISTA</option>
              <option value="SHISHA">SHISHA</option>
              <option value="RUNNER">RUNNER</option>
            </select>
            <div className="flex flex-wrap gap-2">
              <button
                onClick={() =>
                  callEndpoint('KDS 4-Lane', '/api/verticals/kds-route', 'POST', {
                    lane: kdsLane,
                    course_state: 'FIRE',
                    item_name: 'Double Mint Mix',
                  })
                }
                className="px-3 py-1 rounded bg-[#3BA1E3] text-primary-foreground text-xs font-semibold"
              >
                {t('opsRouteKds')}
              </button>
              <button
                onClick={() =>
                  callEndpoint('Start Timed Session', '/api/verticals/entertainment/start', 'POST', {
                    station_name: 'PS5-VIP-1',
                    table_or_folio_id: 'T1',
                    rate_per_min_minor: 200,
                  })
                }
                className="px-3 py-1 rounded bg-[#6D28D9] text-white text-xs font-semibold"
              >
                {t('opsStartTimer')}
              </button>
              {sessionId && (
                <button
                  onClick={() =>
                    callEndpoint('Stop Timed Session', '/api/verticals/entertainment/stop', 'POST', {
                      session_id: sessionId,
                    })
                  }
                  className="px-3 py-1 rounded bg-[#F59E0B] text-primary-foreground text-xs font-semibold"
                >
                  {t('opsStopBill')}
                </button>
              )}
            </div>
          </div>

          <div className="p-4 rounded-lg bg-card border border-border space-y-2">
            <div className="font-semibold text-primary">{t('opsWorkforceTitle')}</div>
            <div className="flex flex-wrap gap-2">
              <button
                onClick={() =>
                  callEndpoint('SOP Complete', '/api/workforce/sop-complete', 'POST', {
                    role: 'CASHIER',
                    shift_phase: 'OPEN',
                    steps: ['Verify Float', 'Test Printer'],
                    employee_id: 'emp-1',
                  })
                }
                className="px-3 py-1 rounded bg-[#10B981] text-primary-foreground text-xs font-semibold"
              >
                {t('opsCompleteSop')}
              </button>
              <button
                onClick={() =>
                  callEndpoint('LMS Trigger', '/api/workforce/lms-trigger', 'POST', {
                    employee_id: 'emp-1',
                    trigger_mistake: 'VOID_ABUSE',
                    score: 95,
                  })
                }
                className="px-3 py-1 rounded bg-[#3BA1E3] text-primary-foreground text-xs font-semibold"
              >
                {t('opsLmsLesson')}
              </button>
              <button
                onClick={() =>
                  callEndpoint('KPI Refresh', '/api/workforce/kpi-refresh', 'POST', {
                    employee_id: 'emp-1',
                    period_label: '2026-12',
                  })
                }
                className="px-3 py-1 rounded bg-[#6D28D9] text-white text-xs font-semibold"
              >
                {t('opsRefreshKpi')}
              </button>
            </div>
          </div>

          <div className="p-4 rounded-lg bg-card border border-border space-y-2">
            <div className="font-semibold text-primary">{t('opsRetailAggTitle')}</div>
            <div className="flex gap-2">
              <input
                type="text"
                value={sku}
                onChange={(e) => setSku(e.target.value)}
                className="bg-background border border-border rounded px-2 py-1 text-xs w-24"
              />
              <select
                value={aggPlatform}
                onChange={(e) => setAggPlatform(e.target.value)}
                className="bg-background border border-border rounded px-2 py-1 text-xs flex-1"
              >
                <option value="TALABAT">TALABAT</option>
                <option value="ELMENUS">ELMENUS</option>
                <option value="HUNGERSTATION">HUNGERSTATION</option>
                <option value="JAHEZ">JAHEZ</option>
              </select>
            </div>
            <div className="flex flex-wrap gap-2">
              <button
                onClick={() =>
                  callEndpoint('Retail 3D Label', '/api/verticals/retail-label', 'POST', {
                    base_sku: sku,
                    size: 'L',
                    color: 'BLK',
                    material: 'CTN',
                    price_minor: 45000,
                  })
                }
                className="px-3 py-1 rounded bg-[#3BA1E3] text-primary-foreground text-xs font-semibold"
              >
                {t('opsEanLabel')}
              </button>
              <button
                onClick={() => callEndpoint('FEFO Alerts', '/api/verticals/fefo-alerts', 'GET')}
                className="px-3 py-1 rounded bg-[#F59E0B] text-primary-foreground text-xs font-semibold"
              >
                {t('opsFefo30d')}
              </button>
              <button
                onClick={() =>
                  callEndpoint('Aggregator Intake', '/api/aggregators/webhook', 'POST', {
                    ext_order_id: `AGG-${Date.now()}`,
                    platform: aggPlatform,
                    branch_id: 'branch-1',
                    item_id: 'beans',
                    gross_minor: 25000,
                    commission_minor: 3750,
                  })
                }
                className="px-3 py-1 rounded bg-[#10B981] text-primary-foreground text-xs font-semibold"
              >
                {t('opsAggregator')}
              </button>
              <button
                onClick={() => callEndpoint('Unified Inbox', '/api/messaging/inbox', 'GET')}
                className="px-3 py-1 rounded bg-[#6D28D9] text-white text-xs font-semibold"
              >
                {t('opsInbox')}
              </button>
            </div>
          </div>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
          <button
            onClick={() =>
              callEndpoint('3-Way Match', '/api/supply/three-way-match', 'POST', {
                po_id: 'PO-UI-1',
                item_id: 'beans',
                branch_id: 'branch-1',
                po_qty_micro: 10000000,
                grn_qty_micro: 10000000,
                bill_qty_micro: 10000000,
                po_unit_cost_minor: 40000,
                bill_unit_cost_minor: 40000,
                landed_cost_minor: 1500,
              })
            }
            className="p-3 rounded-lg bg-card border border-[#3BA1E3] text-start text-sm"
          >
            {t('opsThreeWayMatch')}
          </button>
          <button
            onClick={() =>
              callEndpoint('CCTV Bookmark', '/api/cctv/event', 'POST', {
                camera_id: 'cam-1',
                event_kind: 'DRAWER_NO_SALE',
                pos_entity_type: 'DRAWER',
                pos_entity_id: 'drw-1',
                rtsp_bookmark: 'rtsp://127.0.0.1:554/ch1',
                retention_days: 14,
              })
            }
            className="p-3 rounded-lg bg-card border border-[#3BA1E3] text-start text-sm"
          >
            {t('opsBookmarkCctv')}
          </button>
          <button
            onClick={() => callEndpoint('Diagnostics', '/api/diagnostics/scrubbed-bundle', 'GET')}
            className="p-3 rounded-lg bg-card border border-[#6D28D9] dark:border-violet-400/60 text-start text-sm"
          >
            {t('opsExportDiagnostics')}
          </button>
        </div>

        {lastResult && (
          <div className="bg-card p-4 rounded-lg border border-border space-y-2">
            <div className="flex items-center justify-between text-xs">
              <span className="font-semibold text-foreground">{lastResult.label}</span>
              <span className="rounded bg-emerald-500/15 px-2 py-0.5 font-mono text-emerald-600 dark:text-emerald-400">
                HTTP {lastResult.status}
              </span>
            </div>
            <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 gap-2 text-xs">
              {Object.entries(lastResult.data).map(([k, v]) => (
                <div key={k} className="rounded bg-muted/50 px-2.5 py-1.5">
                  <div className="text-[10px] uppercase tracking-wide text-muted-foreground">{k.replace(/_/g, ' ')}</div>
                  <div className="font-medium text-foreground break-all">
                    {typeof v === 'object' && v !== null ? JSON.stringify(v) : String(v ?? '—')}
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}
      </div>
    </main>
  );
}
