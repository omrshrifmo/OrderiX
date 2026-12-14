'use client';

import { useCallback, useEffect, useState } from 'react';
import { useTranslations, useLocale } from 'use-intl';
import toast from 'react-hot-toast';
import {
  Activity,
  AlertTriangle,
  Database,
  Monitor,
  QrCode,
  RefreshCw,
  Shield,
  ShieldAlert,
  TrendingUp,
  Vault,
} from 'lucide-react';
import api from '@/lib/api';
import Link from 'next/link';
import { Button } from '@/components/ui/button';
import { Badge } from '@/components/ui/badge';
import { useFormatCurrency } from '@/hooks/useFormatCurrency';
import { enforceLatnLocale } from '@/lib/countries';
import type { LocalOrderHubStatusResponse, OwnerPulseResponse } from '@shared/api-contracts';

interface CoreAdminTopologyState {
  topology?: {
    role: 'primary' | 'standby';
    primary_url: string | null;
    last_sync_at: string | null;
  };
}

export default function OwnerPulsePage() {
  const t = useTranslations('ownerPulse');
  const tSettings = useTranslations('settings');
  const tDashboard = useTranslations('dashboard');
  const locale = enforceLatnLocale(useLocale());
  const isArabic = locale.startsWith('ar');
  const fmt = useFormatCurrency();
  const [pulse, setPulse] = useState<OwnerPulseResponse | null>(null);
  const [hub, setHub] = useState<LocalOrderHubStatusResponse | null>(null);
  const [topology, setTopology] = useState<CoreAdminTopologyState['topology'] | null>(null);
  const [priceExceptions, setPriceExceptions] = useState<Array<Record<string, unknown>>>([]);
  const [totalPriceDelta, setTotalPriceDelta] = useState<number>(0);
  const [loading, setLoading] = useState(true);
  const [failoverPin, setFailoverPin] = useState('');
  const [promoting, setPromoting] = useState(false);

  const loadAll = useCallback(async () => {
    setLoading(true);
    try {
      const [pulseRes, hubRes, coreRes, excRes] = await Promise.all([
        api.get<OwnerPulseResponse>('/owner-pulse/live'),
        api.get<LocalOrderHubStatusResponse>('/local-order-hub/status'),
        api.get<CoreAdminTopologyState>('/core-admin/overview'),
        api.get('/reports/price-exceptions').catch(() => ({ data: { price_exceptions: [], total_price_delta: 0 } })),
      ]);
      setPulse(pulseRes.data);
      setHub(hubRes.data);
      setTopology(coreRes.data?.topology ?? null);
      setPriceExceptions(excRes.data?.price_exceptions ?? []);
      setTotalPriceDelta(Number(excRes.data?.total_price_delta ?? 0));
    } catch {
      toast.error(t('toastLoadFailed'));
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    let active = true;
    void Promise.resolve().then(() => {
      if (active) void loadAll();
    });
    return () => { active = false; };
  }, [loadAll]);

  const handlePromoteStandby = async () => {
    if (!failoverPin.trim()) {
      toast.error(t('toastPinFirst'));
      return;
    }
    setPromoting(true);
    try {
      await api.post('/core-admin/failover/promote', { pin: failoverPin.trim() });
      toast.success(t('toastNodePromoted'));
      setFailoverPin('');
      await loadAll();
    } catch {
      toast.error(t('toastPromoteFailed'));
    } finally {
      setPromoting(false);
    }
  };

  const handleManualBackup = async () => {
    try {
      const res = await api.post('/owner-pulse/quick-action', { action: 'backup_db' });
      toast.success(t('toastBackupCreated', { path: String(res.data?.backup_path || 'ok') }));
    } catch {
      toast.error(t('toastBackupFailed'));
    }
  };

  const handlePrintTableTents = () => {
    if (!hub || hub.table_qrs.length === 0) {
      toast.error(t('toastNoTables'));
      return;
    }
    const win = window.open('', '_blank', 'width=900,height=700');
    if (!win) return;
    const docDir = isArabic ? 'rtl' : 'ltr';
    const docLang = isArabic ? 'ar' : 'en';
    const cards = hub.table_qrs
      .map(
        (qr) =>
          `<div style="border:2px solid #0F766E;border-radius:12px;padding:16px;text-align:center;break-inside:avoid;">
            <h2 style="margin:0 0 6px;color:#0F766E;">OrderiX — ${qr.table_name}</h2>
            <img src="${qr.qr_data_url}" alt="${qr.table_name}" style="width:180px;height:180px;margin:8px auto;" />
            <p style="font-size:12px;color:#0F766E;font-weight:600;margin:4px 0;">${t('scanToOrder')}</p>
            <p style="font-size:11px;color:#475569;word-break:break-all;direction:ltr;">${qr.menu_url}</p>
          </div>`,
      )
      .join('');
    win.document.write(
      `<!doctype html><html lang="${docLang}" dir="${docDir}"><head><title>${t('tableTentsDocTitle')}</title></head><body style="font-family:sans-serif;padding:24px;"><div style="display:grid;grid-template-columns:repeat(2,1fr);gap:16px;">${cards}</div></body></html>`,
    );
    win.document.close();
    win.print();
  };

  return (
    <div className="p-6 space-y-6 max-w-7xl mx-auto">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-2xl font-bold tracking-tight flex items-center gap-2">
            <Activity className="h-6 w-6 text-teal-700" />
            {t('title')}
          </h1>
          <p className="text-sm text-muted-foreground">
            {t('subtitle')}
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Button variant="outline" size="sm" onClick={handleManualBackup}>
            <Database className="h-4 w-4 me-1.5" />
            {t('snapshotBackup')}
          </Button>
          <Button variant="outline" size="sm" onClick={() => void loadAll()} disabled={loading}>
            <RefreshCw className={`h-4 w-4 me-1.5 ${loading ? 'animate-spin' : ''}`} />
            {tSettings('refresh')}
          </Button>
        </div>
      </div>

      {pulse?.renewal_banner?.visible && (
        <div
          data-testid="remote-renewal-banner"
          className="rounded-lg border border-amber-500/40 bg-amber-500/10 p-4 flex flex-wrap items-center justify-between gap-3"
        >
          <div className="flex items-center gap-2.5 text-sm font-medium">
            <AlertTriangle className="h-5 w-5 text-amber-600 shrink-0" />
            <span>{pulse.renewal_banner.message}</span>
          </div>
          <Badge variant="outline">{pulse.license.edition.toUpperCase()}</Badge>
        </div>
      )}

      {/* Top 4 Executive KPIs */}
      <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-4">
        <div className="rounded-xl border bg-card p-4">
          <div className="text-xs text-muted-foreground">{t('liveNetSales')}</div>
          <div className="text-2xl font-bold mt-1">{fmt(pulse?.live_net_sales ?? 0)}</div>
          <div className="text-xs text-muted-foreground mt-1">
            {t('periodToday')} · {t('ordersCount', { count: pulse?.orders_today ?? 0 })}
          </div>
        </div>
        <div className="rounded-xl border bg-card p-4">
          <div className="text-xs text-muted-foreground flex items-center gap-1">
            <Vault className="h-3.5 w-3.5" />
            {t('cashInSafe')}
          </div>
          <div className="text-2xl font-bold mt-1">{fmt(pulse?.cash_in_safe ?? 0)}</div>
          <div className="text-xs text-muted-foreground mt-1">{t('threeTierCash')}</div>
        </div>
        <div className="rounded-xl border bg-card p-4">
          <div className="text-xs text-muted-foreground">{t('estimatedBomCogs')}</div>
          <div className="text-2xl font-bold mt-1">{fmt(pulse?.estimated_bom_cogs ?? 0)}</div>
          <div className="text-xs text-muted-foreground mt-1">
            {t('periodLast30Days')} · {t('grossMarginPct', { pct: pulse?.gross_margin_pct ?? 0 })}
          </div>
          <div className="text-xs text-muted-foreground mt-1">{t('grossMarginNote')}</div>
        </div>
        <div className="rounded-xl border bg-card p-4" data-testid="license-status-card">
          <div className="text-xs text-muted-foreground flex items-center gap-1">
            <Shield className="h-3.5 w-3.5" />
            {t('hardwareLicenseTitle')}
          </div>
          <div className="text-lg font-bold mt-1 flex items-center gap-2">
            <Badge variant={pulse?.license?.valid ? 'default' : 'destructive'}>
              {pulse?.license?.valid ? t('verified') : t('unactivated')}
            </Badge>
            <span className="text-xs text-muted-foreground">{pulse?.license?.key_format}</span>
          </div>
          <div className="text-xs text-muted-foreground mt-1 truncate">
            {t('hwidLabel')}: {pulse?.license?.hwid ?? '—'}
          </div>
        </div>
      </div>

      {/* Refund / void entry point: discoverable path to the Orders flow */}
      <div className="rounded-xl border bg-card p-4 flex flex-wrap items-center justify-between gap-3" data-testid="refund-void-entry">
        <div>
          <h2 className="font-semibold">{t('refundVoidEntryTitle')}</h2>
          <p className="text-xs text-muted-foreground mt-1 max-w-xl">{t('refundVoidEntryBody')}</p>
        </div>
        <Button asChild size="sm" className="min-h-11">
          <Link href="/orders">{t('goToOrders')}</Link>
        </Button>
      </div>

      {/* BCG Menu Matrix + Margin Leaks */}
      <div className="grid grid-cols-1 lg:grid-cols-3 gap-6">
        <div className="lg:col-span-2 rounded-xl border bg-card p-4 space-y-3" data-testid="bcg-matrix-section">
          <div className="flex items-center justify-between">
            <h2 className="font-semibold flex items-center gap-2">
              <TrendingUp className="h-4 w-4 text-teal-700" />
              {t('bcgMatrixTitle')}
            </h2>
            <span className="text-xs text-muted-foreground">
              {t('periodLast30Days')} · {t('itemsAnalyzed', { count: pulse?.matrix?.length ?? 0 })}
            </span>
          </div>
          <div className="overflow-x-auto">
            <table className="w-full text-sm">
              <thead>
                <tr className="border-b text-muted-foreground text-xs">
                  <th className="text-start py-2">{t('colItem')}</th>
                  <th className="text-end py-2">{t('colSold')}</th>
                  <th className="text-end py-2">{t('colRevenue')}</th>
                  <th className="text-end py-2">{t('colMarginPct')}</th>
                  <th className="text-end py-2">{t('colQuadrant')}</th>
                </tr>
              </thead>
              <tbody>
                {(pulse?.matrix ?? []).slice(0, 12).map((row) => (
                  <tr key={row.product_id} className="border-b last:border-0">
                    <td className="py-2 font-medium">{row.product_name}</td>
                    <td className="py-2 text-end">{row.units_sold}</td>
                    <td className="py-2 text-end">{fmt(row.revenue)}</td>
                    <td className="py-2 text-end">{row.margin_pct}%</td>
                    <td className="py-2 text-end">
                      <Badge variant="secondary" className="capitalize">{row.quadrant}</Badge>
                    </td>
                  </tr>
                ))}
                {(!pulse?.matrix || pulse.matrix.length === 0) && (
                  <tr>
                    <td colSpan={5} className="py-4 text-center text-muted-foreground">
                      {t('noActiveProducts')}
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>
        </div>

        {/* Live POS Screen Snapshot & Warm Standby */}
        <div className="space-y-4">
          <div className="rounded-xl border bg-card p-4 space-y-2">
            <h2 className="font-semibold flex items-center gap-2">
              <Monitor className="h-4 w-4 text-teal-700" />
              {t('livePosSnapshot')}
            </h2>
            <div className="text-xs text-muted-foreground">
              {t('openOrdersCount', { count: pulse?.pos_snapshot?.open_orders ?? 0 })} · {t('periodNow')} ·{' '}
              {t('activeTablesCount', { count: pulse?.pos_snapshot?.active_tables ?? 0 })}
            </div>
            {pulse?.pos_snapshot?.image_data_url ? (
              <img
                src={pulse.pos_snapshot.image_data_url}
                alt={t('livePosSnapshot')}
                className="w-full rounded border object-cover max-h-40"
              />
            ) : (
              <div className="rounded border border-dashed p-4 text-xs text-center text-muted-foreground">
                {t('telemetryActive')}
              </div>
            )}
          </div>

          <div className="rounded-xl border bg-card p-4 space-y-3">
            <h2 className="font-semibold flex items-center gap-2">
              <ShieldAlert className="h-4 w-4 text-amber-600" />
              {t('failoverAntiTheft')}
            </h2>
            <div className="text-xs text-muted-foreground">
              {t('nodeRole')} <strong className="uppercase">{topology?.role ?? 'primary'}</strong>
            </div>
            <div className="flex gap-2">
              <input
                type="password"
                value={failoverPin}
                onChange={(e) => setFailoverPin(e.target.value)}
                placeholder={t('pinPlaceholder')}
                className="flex-1 rounded-md border px-2.5 py-1.5 text-sm bg-background"
              />
              <Button size="sm" onClick={handlePromoteStandby} disabled={promoting}>
                {t('promotePrimary')}
              </Button>
            </div>
            <div className="text-xs space-y-1 max-h-36 overflow-y-auto">
              {(pulse?.anti_theft_anomalies ?? []).slice(0, 5).map((a) => (
                <div key={a.id} className="rounded bg-destructive/10 px-2 py-1 text-destructive">
                  [{a.severity}] {a.summary} ({fmt(a.amount)})
                </div>
              ))}
              {(!pulse?.anti_theft_anomalies || pulse.anti_theft_anomalies.length === 0) && (
                <div className="text-muted-foreground">{t('noAnomalies')}</div>
              )}
            </div>
          </div>
        </div>
      </div>

      {/* LocalOrderHub Real QR Ordering */}
      <div className="rounded-xl border bg-card p-4 space-y-3" data-testid="local-order-hub-section">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="font-semibold flex items-center gap-2">
              <QrCode className="h-4 w-4 text-teal-700" />
              {t('localOrderHubTitle')}
            </h2>
            <p className="text-xs text-muted-foreground">
              {t('publicUrlLabel')}: {hub?.public_base_url ?? '—'}
            </p>
          </div>
          <Button size="sm" variant="outline" onClick={handlePrintTableTents}>
            {t('printTableTents')}
          </Button>
        </div>

        <div className="grid grid-cols-2 sm:grid-cols-4 md:grid-cols-6 gap-3">
          {(hub?.table_qrs ?? []).slice(0, 12).map((qr) => (
            <div key={qr.table_id} className="rounded-lg border p-2 text-center space-y-1" data-testid={`table-qr-${qr.table_id}`}>
              <img src={qr.qr_data_url} alt={qr.table_name} className="w-24 h-24 mx-auto" />
              <div className="text-xs font-semibold truncate">{qr.table_name}</div>
              <div className="text-[10px] text-muted-foreground truncate">{qr.menu_url}</div>
            </div>
          ))}
        </div>
      </div>

      {/* Owner Price-Override Exceptions */}
      <div className="rounded-xl border bg-card p-4 space-y-3" data-testid="price-override-exceptions-section">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="font-semibold flex items-center gap-2">
            <AlertTriangle className="h-4 w-4 text-amber-600" />
            {t('priceExceptionsTitle')}
          </h2>
          <Badge variant="outline">
            {t('totalDelta')}: {fmt(totalPriceDelta)}
          </Badge>
        </div>
        {priceExceptions.length === 0 ? (
          <div className="text-xs text-muted-foreground">
            {t('noPriceOverrides')}
          </div>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-xs">
              <thead>
                <tr className="border-b text-muted-foreground text-start">
                  <th className="py-1.5 pe-3 text-start">{t('colItem')}</th>
                  <th className="py-1.5 pe-3 text-start">{t('colOriginal')}</th>
                  <th className="py-1.5 pe-3 text-start">{t('colOverride')}</th>
                  <th className="py-1.5 pe-3 text-start">{t('colDelta')}</th>
                  <th className="py-1.5 text-start">{tDashboard('movementReason')}</th>
                </tr>
              </thead>
              <tbody>
                {priceExceptions.slice(0, 10).map((ex, i) => (
                  <tr key={String(ex.id ?? i)} className="border-b last:border-0">
                    <td className="py-1.5 pe-3 font-medium">{String(ex.product_name ?? ex.product_id ?? '-')}</td>
                    <td className="py-1.5 pe-3">{fmt(Number(ex.original_unit_price ?? 0))}</td>
                    <td className="py-1.5 pe-3">{fmt(Number(ex.overridden_unit_price ?? 0))}</td>
                    <td className="py-1.5 pe-3 text-destructive font-semibold">{fmt(Number(ex.price_delta_total ?? 0))}</td>
                    <td className="py-1.5 text-muted-foreground">{String(ex.reason ?? '-')}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}
