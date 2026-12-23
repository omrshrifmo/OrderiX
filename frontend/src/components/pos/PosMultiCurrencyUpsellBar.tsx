'use client';

import React, { useEffect, useState } from 'react';
import { useLocale } from 'use-intl';
import { authFetch } from '@/lib/api';

interface UpsellItem {
  product_id: string;
  name: string;
  price_minor: number;
}

interface Props {
  totalMinor: number;
  firstProductId?: string;
}

export function PosMultiCurrencyUpsellBar({ totalMinor, firstProductId }: Props) {
  const isAr = useLocale().startsWith('ar');
  const [upsell, setUpsell] = useState<UpsellItem | null>(null);
  const [fxCurrency, setFxCurrency] = useState('USD');
  const [fxRate, setFxRate] = useState('50');
  const [fxPreview, setFxPreview] = useState<string>('');
  const [promoMsg, setPromoMsg] = useState<string>('');
  const [showKeys, setShowKeys] = useState(false);

  useEffect(() => {
    authFetch('/api/catalog/upsell')
      .then((r) => (r.ok ? r.json() : { recommendations: [] }))
      .then((d) => {
        const first = Array.isArray(d.recommendations) ? d.recommendations[0] : null;
        if (first && first.product_id !== firstProductId) {
          setUpsell(first as UpsellItem);
        }
      })
      .catch(() => {});
  }, [firstProductId]);

  const checkFx = async () => {
    const rate = Number(fxRate || 50);
    if (!Number.isFinite(rate) || rate <= 0) return;
    const foreignMinor = Math.max(100, Math.ceil(totalMinor / rate));
    try {
      const r = await authFetch('/api/payments/fx/convert', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          amount_minor: foreignMinor,
          from_currency: fxCurrency,
          to_currency: 'EGP',
          rate,
        }),
      });
      if (r.ok) {
        const d = await r.json();
        const conv = Number(d.converted_minor || 0) / 100;
        const chg = Math.max(0, conv - totalMinor / 100);
        setFxPreview(`${(foreignMinor / 100).toFixed(2)} ${fxCurrency} = ${conv.toFixed(2)} EGP (chg ${chg.toFixed(2)})`);
      }
    } catch {}
  };

  const checkPromo = async () => {
    if (!firstProductId) return;
    try {
      const r = await authFetch('/api/catalog/promo-rules/evaluate', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          items: [{ product_id: firstProductId, quantity: 2, unit_price_minor: Math.max(100, totalMinor) }],
        }),
      });
      if (r.ok) {
        const d = await r.json();
        setPromoMsg(`${isAr ? 'الخصم' : 'Promo'}: ${(Number(d.total_discount_minor || 0) / 100).toFixed(2)}`);
      }
    } catch {}
  };

  return (
    <div className="px-3 py-2 border-t border-border bg-muted/30 space-y-1.5 text-[11px]">
      <div className="flex flex-wrap items-center gap-1.5">
        {upsell && (
          <span className="px-2 py-0.5 rounded bg-emerald-600/15 text-emerald-700 dark:text-emerald-300 font-semibold truncate max-w-[190px]">
            {isAr ? `مقترح: ${upsell.name}` : `Upsell: ${upsell.name}`} (+{(upsell.price_minor / 100).toFixed(2)})
          </span>
        )}
        <button type="button" onClick={checkPromo} className="px-2 py-0.5 rounded border border-border bg-card font-semibold">
          {isAr ? 'العروض' : 'Promo'}
        </button>
        <button type="button" onClick={() => setShowKeys((v) => !v)} className="ms-auto px-1.5 py-0.5 rounded border border-border font-mono">
          ?
        </button>
      </div>
      <div className="flex items-center gap-1">
        <select
          value={fxCurrency}
          onChange={(e) => setFxCurrency(e.target.value)}
          className="h-7 rounded border border-border bg-card px-1 text-[11px]"
          aria-label="FX currency"
        >
          <option value="USD">USD</option>
          <option value="EUR">EUR</option>
          <option value="GBP">GBP</option>
          <option value="SAR">SAR</option>
        </select>
        <input
          value={fxRate}
          onChange={(e) => setFxRate(e.target.value)}
          className="h-7 w-14 rounded border border-border bg-card px-1.5 text-[11px] font-mono"
          aria-label="FX rate"
        />
        <button type="button" onClick={checkFx} className="h-7 px-2 rounded bg-indigo-600 text-white font-semibold">
          FX
        </button>
        {(fxPreview || promoMsg) && (
          <span className="truncate text-muted-foreground ms-1">{fxPreview || promoMsg}</span>
        )}
      </div>
      {showKeys && (
        <div className="text-muted-foreground pt-0.5">
          {isAr ? 'F2 بحث • F9 دفع • Esc إغلاق • Enter تأكيد' : 'F2 Search • F9 Checkout • Esc Close • Enter Confirm'}
        </div>
      )}
    </div>
  );
}
