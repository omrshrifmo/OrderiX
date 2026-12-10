'use client';

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useRouter } from 'next/navigation';
import { useTranslations, useLocale } from 'use-intl';
import api from '@/lib/api';
import { enforceLatnLocale } from '@/lib/countries';
import { useAuthStore } from '@/store/auth';
import type { Order } from '@/lib/types';
import { useVisibilityPolling } from '@/hooks/useVisibilityPolling';
import { ElapsedClockProvider, useElapsedClockNow } from '@/components/kds/ElapsedTime';

const ACTIVE_STATUSES = new Set<Order['status']>(['pending', 'preparing', 'ready']);
const REFRESH_INTERVAL_SEC = 3;

function getCustomerOrderNumber(order: Order): string {
  return order.bill?.bill_number || order.order_number;
}

function formatElapsedTimer(createdAtIso: string, nowMs: number): string {
  const createdMs = Date.parse(createdAtIso);
  if (!Number.isFinite(createdMs)) return '00:00';
  const totalSec = Math.max(0, Math.floor((nowMs - createdMs) / 1000));
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return `${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}`;
}

function SyncCountdown({ intervalSec }: { intervalSec: number }) {
  const t = useTranslations('customerDisplay');
  const [secondsLeft, setSecondsLeft] = useState(intervalSec);

  useVisibilityPolling(() => {
    setSecondsLeft((prev) => (prev <= 1 ? intervalSec : prev - 1));
  }, { intervalMs: 1000 });

  return <>{t('syncIn', { seconds: secondsLeft })}</>;
}

function CustomerDisplayElapsedTimer({
  createdAt,
  className,
}: {
  createdAt: string;
  className: string;
}) {
  const sharedNowMs = useElapsedClockNow();
  const [fallbackNowMs, setFallbackNowMs] = useState(() => Date.now());

  useVisibilityPolling(() => {
    setFallbackNowMs(Date.now());
  }, {
    intervalMs: 1000,
    enabled: sharedNowMs === null,
  });

  const nowMs = sharedNowMs ?? fallbackNowMs;
  return <div className={className}>{formatElapsedTimer(createdAt, nowMs)}</div>;
}

export default function CustomerDisplayPage() {
  const router = useRouter();
  const t = useTranslations('customerDisplay');
  const tCommon = useTranslations('common');
  const tOrders = useTranslations('orders');
  const locale = enforceLatnLocale(useLocale());
  const { user, currentTenant, loading: authLoading, loadFromStorage } = useAuthStore();
  const [orders, setOrders] = useState<Order[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState(false);
  const [lastUpdated, setLastUpdated] = useState<Date | null>(null);
  const [typeFilter, setTypeFilter] = useState<'all' | 'dine_in' | 'takeaway' | 'delivery'>('all');
  const [tvMode, setTvMode] = useState<boolean>(() => {
    if (typeof window === 'undefined') return false;
    return new URLSearchParams(window.location.search).get('mode') === 'tv';
  });
  const [chimeEnabled, setChimeEnabled] = useState<boolean>(false);
  const prevReadyCountRef = useRef<number>(0);

  useEffect(() => {
    loadFromStorage();
  }, [loadFromStorage]);

  useEffect(() => {
    if (!authLoading && !user) {
      router.replace('/auth/login?redirect=/customer-display');
    }
  }, [authLoading, user, router]);

  const fetchOrders = useCallback(async (signal?: AbortSignal) => {
    try {
      const { data } = await api.get('/orders', { params: { per_page: 50 }, signal });
      if (signal?.aborted) return;
      const nextOrders = (data.orders || [])
        .filter((order: Order) => ACTIVE_STATUSES.has(order.status))
        .sort((a: Order, b: Order) => a.created_at.localeCompare(b.created_at));
      setOrders(nextOrders);
      setError(false);
      setLastUpdated(new Date());
    } catch (err) {
      if (signal?.aborted) return;
      setError(true);
      throw err;
    } finally {
      if (!signal?.aborted) setLoading(false);
    }
  }, []);

  useVisibilityPolling(fetchOrders, {
    intervalMs: REFRESH_INTERVAL_SEC * 1000,
    enabled: Boolean(user && currentTenant),
    immediate: true,
  });

  const filteredOrders = useMemo(() => {
    if (typeFilter === 'all') return orders;
    return orders.filter((o) => o.type === typeFilter);
  }, [orders, typeFilter]);

  const preparing = useMemo(
    () => filteredOrders.filter((order) => order.status === 'pending' || order.status === 'preparing'),
    [filteredOrders],
  );
  const ready = useMemo(() => filteredOrders.filter((order) => order.status === 'ready'), [filteredOrders]);

  useEffect(() => {
    if (chimeEnabled && ready.length > prevReadyCountRef.current && typeof window !== 'undefined') {
      try {
        const AudioCtx = window.AudioContext || (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
        if (AudioCtx) {
          const ctx = new AudioCtx();
          const osc = ctx.createOscillator();
          const gain = ctx.createGain();
          osc.type = 'sine';
          osc.frequency.setValueAtTime(880, ctx.currentTime);
          gain.gain.setValueAtTime(0.1, ctx.currentTime);
          osc.connect(gain);
          gain.connect(ctx.destination);
          osc.start();
          osc.stop(ctx.currentTime + 0.18);
        }
      } catch {
        // Ignore audio errors when autoplay is blocked
      }
    }
    prevReadyCountRef.current = ready.length;
  }, [ready.length, chimeEnabled]);

  if (authLoading || !user || !currentTenant) {
    return (
      <main className="min-h-screen bg-slate-950 text-white flex items-center justify-center">
        <div className="text-slate-400">{tCommon('loading')}</div>
      </main>
    );
  }

  const filterLabels: Record<'all' | 'dine_in' | 'takeaway' | 'delivery', string> = {
    all: tOrders('all'),
    dine_in: tOrders('dineIn'),
    takeaway: tOrders('takeaway'),
    delivery: tOrders('delivery'),
  };

  return (
    <main className="min-h-screen bg-slate-950 text-white p-6 md:p-10 select-none">
      <header className="max-w-7xl mx-auto flex flex-wrap items-end justify-between gap-4 mb-6">
        <div>
          <div className="text-2xl md:text-3xl font-bold tracking-tight">{currentTenant.business_name}</div>
          <div className="text-slate-400 mt-1 text-sm md:text-base">
            {tvMode ? t('tvBoardSubtitle') : t('orderStatusSubtitle')}
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {(['all', 'dine_in', 'takeaway', 'delivery'] as const).map((filterKey) => (
            <button
              key={filterKey}
              type="button"
              onClick={() => setTypeFilter(filterKey)}
              className={`px-3 py-1.5 rounded-full text-xs font-semibold border transition ${
                typeFilter === filterKey
                  ? 'bg-cyan-500/20 border-cyan-400 text-cyan-200'
                  : 'bg-slate-900 border-slate-800 text-slate-400 hover:text-white'
              }`}
            >
              {filterLabels[filterKey]}
            </button>
          ))}
          <button
            type="button"
            onClick={() => setTvMode((v) => !v)}
            className={`px-3 py-1.5 rounded-full text-xs font-semibold border transition ${
              tvMode ? 'bg-emerald-500/20 border-emerald-400 text-emerald-200' : 'bg-slate-900 border-slate-800 text-slate-300'
            }`}
          >
            {tvMode ? t('tvBoardOn') : t('tvBoardOff')}
          </button>
          <button
            type="button"
            onClick={() => setChimeEnabled((v) => !v)}
            className={`px-3 py-1.5 rounded-full text-xs font-semibold border transition ${
              chimeEnabled ? 'bg-amber-500/20 border-amber-400 text-amber-200' : 'bg-slate-900 border-slate-800 text-slate-400'
            }`}
          >
            {chimeEnabled ? t('chimeOn') : t('chimeOff')}
          </button>
          <div className="text-end text-xs text-slate-400 font-mono ms-2">
            {error ? t('retrying') : <SyncCountdown key={lastUpdated?.getTime() ?? 0} intervalSec={REFRESH_INTERVAL_SEC} />}
            {lastUpdated ? ` · ${lastUpdated.toLocaleTimeString(locale)}` : ''}
          </div>
        </div>
      </header>

      {tvMode && ready.length > 0 && (
        <section className="max-w-7xl mx-auto mb-6 rounded-3xl bg-emerald-600/20 border-2 border-emerald-400/70 p-6 flex flex-wrap items-center justify-between gap-4">
          <div>
            <div className="text-xs uppercase tracking-widest text-emerald-300 font-bold">{t('nowServing')}</div>
            <div className="text-4xl md:text-6xl font-black text-white tracking-tight mt-1">
              #{getCustomerOrderNumber(ready[0])}
            </div>
          </div>
          <div className="text-emerald-200 font-mono text-lg">
            {t('ordersReadyCount', { count: ready.length })}
          </div>
        </section>
      )}

      {loading ? (
        <div className="max-w-7xl mx-auto text-center text-slate-400 py-20">{t('loadingOrders')}</div>
      ) : (
        <ElapsedClockProvider>
          <div className="max-w-7xl mx-auto grid grid-cols-1 md:grid-cols-2 gap-6">
            <section className="rounded-3xl bg-blue-950/60 border border-blue-900/70 overflow-hidden">
              <div className="px-6 py-5 bg-blue-900/50 border-b border-blue-800/60">
                <h1 className="text-2xl md:text-3xl font-extrabold tracking-wide">{t('preparingHeading')}</h1>
                <p className="text-blue-200/70 mt-1">{t('preparingSubheading')}</p>
              </div>
              <div className="p-6 grid grid-cols-2 sm:grid-cols-3 gap-4">
                {preparing.length === 0 ? (
                  <div className="col-span-full py-12 text-center text-slate-500 text-lg">{t('noPreparingOrders')}</div>
                ) : preparing.map((order) => (
                  <div key={order.id} className="rounded-2xl bg-slate-900/80 border border-blue-900/60 p-5 text-center">
                    <div className="text-xs uppercase tracking-widest text-slate-500 mb-2">{t('orderLabel')}</div>
                    <div className={tvMode ? 'text-4xl md:text-5xl font-black' : 'text-3xl md:text-4xl font-black'}>
                      {getCustomerOrderNumber(order)}
                    </div>
                    <CustomerDisplayElapsedTimer
                      createdAt={order.created_at}
                      className="mt-2 font-mono text-xs text-blue-300 tabular-nums"
                    />
                  </div>
                ))}
              </div>
            </section>

            <section className="rounded-3xl bg-emerald-950/60 border border-emerald-900/70 overflow-hidden">
              <div className="px-6 py-5 bg-emerald-900/50 border-b border-emerald-800/60">
                <h1 className="text-2xl md:text-3xl font-extrabold tracking-wide">{t('readyHeading')}</h1>
                <p className="text-emerald-200/70 mt-1">{t('readySubheading')}</p>
              </div>
              <div className="p-6 grid grid-cols-2 sm:grid-cols-3 gap-4">
                {ready.length === 0 ? (
                  <div className="col-span-full py-12 text-center text-slate-500 text-lg">{t('noReadyOrders')}</div>
                ) : ready.map((order) => (
                  <div key={order.id} className="rounded-2xl bg-slate-900/80 border border-emerald-900/60 p-5 text-center">
                    <div className="text-xs uppercase tracking-widest text-slate-500 mb-2">{t('orderLabel')}</div>
                    <div className={tvMode ? 'text-4xl md:text-5xl font-black text-emerald-300' : 'text-3xl md:text-4xl font-black'}>
                      {getCustomerOrderNumber(order)}
                    </div>
                    <CustomerDisplayElapsedTimer
                      createdAt={order.created_at}
                      className="mt-2 font-mono text-xs text-emerald-300 tabular-nums"
                    />
                  </div>
                ))}
              </div>
            </section>
          </div>
        </ElapsedClockProvider>
      )}
    </main>
  );
}
