'use client';

import React, { useEffect, useState } from 'react';
import { useTranslations } from 'use-intl';
import { authFetch } from '@/lib/api';

interface RevenuePoint { day: string; revenue_minor: number }
interface TopSku { name: string; units_sold: number; revenue_minor: number }
interface InventoryHealth { total: number; low_stock: number; health_pct: number }
interface StaffRow { name: string; orders_handled: number; orders_per_hr: number }
interface CustomerRow { name: string; phone_last4: string; ltv_minor: number; visit_count: number }

function fmtMinor(minor: number): string {
  return (minor / 100).toFixed(2);
}

export default function BiCards() {
  const t = useTranslations('v6Suite');
  const [days, setDays] = useState(7);
  const [trend, setTrend] = useState<RevenuePoint[]>([]);
  const [skus, setSkus] = useState<TopSku[]>([]);
  const [inv, setInv] = useState<InventoryHealth | null>(null);
  const [staff, setStaff] = useState<StaffRow[]>([]);
  const [customers, setCustomers] = useState<CustomerRow[]>([]);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const [r1, r2, r3, r4, r5] = await Promise.all([
          authFetch(`/api/v6/intelligence/revenue-trend?days=${days}`),
          authFetch('/api/v6/intelligence/top-skus?limit=10'),
          authFetch('/api/v6/intelligence/inventory-health'),
          authFetch('/api/v6/intelligence/staff-performance'),
          authFetch('/api/v6/intelligence/customer-ltv'),
        ]);
        if (cancelled) return;
        if (!r1.ok || !r2.ok || !r3.ok || !r4.ok || !r5.ok) throw new Error('load failed');
        setTrend((await r1.json()).points ?? []);
        setSkus((await r2.json()).skus ?? []);
        setInv(await r3.json());
        setStaff((await r4.json()).staff ?? []);
        setCustomers((await r5.json()).customers ?? []);
        setError('');
      } catch {
        if (!cancelled) setError(t('biError'));
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => { cancelled = true; };
  }, [days, t]);

  const maxRevenue = Math.max(1, ...trend.map((p) => p.revenue_minor));

  return (
    <section aria-label={t('biRevenueTrend')} className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
      {loading && <div className="text-xs text-muted-foreground" role="status">{t('biLoading')}</div>}
      {error && <div className="text-xs text-red-500" role="alert">{error}</div>}

      <div data-testid="bi-revenue-trend" className="bg-card p-4 rounded-lg border border-border space-y-2">
        <div className="flex items-center justify-between">
          <h3 className="font-semibold text-sm">{t('biRevenueTrend')}</h3>
          <div className="flex gap-1" role="group" aria-label={t('biRevenueTrend')}>
            <button type="button" onClick={() => { setDays(7); setLoading(true); setError(''); }} aria-pressed={days === 7}
              className={`px-2 py-1 rounded text-xs ${days === 7 ? 'bg-primary text-primary-foreground' : 'bg-muted'}`}>{t('bi7Day')}</button>
            <button type="button" onClick={() => { setDays(30); setLoading(true); setError(''); }} aria-pressed={days === 30}
              className={`px-2 py-1 rounded text-xs ${days === 30 ? 'bg-primary text-primary-foreground' : 'bg-muted'}`}>{t('bi30Day')}</button>
          </div>
        </div>
        <div className="flex items-end gap-1 h-24" role="img" aria-label={t('biRevenueTrend')}>
          {trend.map((p) => (
            <div key={p.day} className="flex-1 bg-primary/70 rounded-sm" title={`${p.day}: ${fmtMinor(p.revenue_minor)}`}
              style={{ height: `${Math.max(4, (p.revenue_minor / maxRevenue) * 100)}%` }} />
          ))}
        </div>
        <div className="text-xs text-muted-foreground">{trend.length} {t('biRevenue')}</div>
      </div>

      <div data-testid="bi-top-skus" className="bg-card p-4 rounded-lg border border-border space-y-2">
        <h3 className="font-semibold text-sm">{t('biTopSkus')}</h3>
        <table className="w-full text-xs">
          <thead><tr className="text-start text-muted-foreground">
            <th className="text-start font-medium">{t('biTopSkus')}</th>
            <th className="text-end font-medium">{t('biUnits')}</th>
            <th className="text-end font-medium">{t('biRevenue')}</th>
          </tr></thead>
          <tbody>
            {skus.map((s) => (
              <tr key={s.name}>
                <td className="py-1">{s.name}</td>
                <td className="py-1 text-end">{s.units_sold}</td>
                <td className="py-1 text-end">{fmtMinor(s.revenue_minor)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      <div data-testid="bi-inventory-health" className="bg-card p-4 rounded-lg border border-border space-y-2">
        <h3 className="font-semibold text-sm">{t('biInventoryHealth')}</h3>
        {inv && (<>
          <div className="text-2xl font-bold">{inv.health_pct}%</div>
          <div className="text-xs text-muted-foreground">{t('biHealthPct')} · {inv.total}</div>
          <div className="text-xs">{t('biLowStock')}: <b>{inv.low_stock}</b></div>
        </>)}
      </div>

      <div data-testid="bi-staff-performance" className="bg-card p-4 rounded-lg border border-border space-y-2">
        <h3 className="font-semibold text-sm">{t('biStaffPerf')}</h3>
        <table className="w-full text-xs">
          <thead><tr className="text-muted-foreground">
            <th className="text-start font-medium">{t('biStaffPerf')}</th>
            <th className="text-end font-medium">{t('biOrdersHandled')}</th>
            <th className="text-end font-medium">{t('biOrdersPerHr')}</th>
          </tr></thead>
          <tbody>
            {staff.map((s) => (
              <tr key={s.name}>
                <td className="py-1">{s.name}</td>
                <td className="py-1 text-end">{s.orders_handled}</td>
                <td className="py-1 text-end">{s.orders_per_hr}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      <div data-testid="bi-customer-ltv" className="bg-card p-4 rounded-lg border border-border space-y-2">
        <h3 className="font-semibold text-sm">{t('biCustomerLtv')}</h3>
        <table className="w-full text-xs">
          <thead><tr className="text-muted-foreground">
            <th className="text-start font-medium">{t('biCustomerLtv')}</th>
            <th className="text-end font-medium">{t('biVisits')}</th>
            <th className="text-end font-medium">{t('biLtv')}</th>
          </tr></thead>
          <tbody>
            {customers.map((c) => (
              <tr key={`${c.name}-${c.phone_last4}`}>
                <td className="py-1">{c.name} ····{c.phone_last4}</td>
                <td className="py-1 text-end">{c.visit_count}</td>
                <td className="py-1 text-end">{fmtMinor(c.ltv_minor)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}
