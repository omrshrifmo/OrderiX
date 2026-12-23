'use client';

import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { useLocale, useTranslations } from 'use-intl';
import { apiFetch, authFetch } from '@/lib/api';
import KioskAccessibilityBar from '@/components/kiosk/KioskAccessibilityBar';

interface KioskCategory {
  id: string;
  name: string;
  name_ar?: string | null;
}

interface KioskProduct {
  id: string;
  category_id: string | null;
  name: string;
  name_ar?: string | null;
  price: number;
}

interface KioskCartItem {
  product: KioskProduct;
  quantity: number;
}

export default function KioskPresetPage() {
  const locale = useLocale();
  const isAr = locale.startsWith('ar');
  const t = useTranslations('v6Suite');
  const tCommon = useTranslations('common');
  const tOrders = useTranslations('orders');
  const [mode, setMode] = useState<'self_ordering_kiosk' | 'qr_pay_at_table'>('self_ordering_kiosk');
  const [locked, setLocked] = useState(true);
  const [tableId, setTableId] = useState('T1');
  const [status, setStatus] = useState('');
  const [categories, setCategories] = useState<KioskCategory[]>([]);
  const [products, setProducts] = useState<KioskProduct[]>([]);
  const [selectedCat, setSelectedCat] = useState<string>('all');
  const [cart, setCart] = useState<KioskCartItem[]>([]);
  const [submittedOrderNo, setSubmittedOrderNo] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [largeText, setLargeText] = useState(false);
  const [highContrast, setHighContrast] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [allergenExclude, setAllergenExclude] = useState('');
  const [allergensMap, setAllergensMap] = useState<Record<string, string[]>>({});
  const handleAllergensLoaded = useCallback((map: Record<string, string[]>) => setAllergensMap(map), []);

  useEffect(() => {
    apiFetch('/api/public/kiosk/menu')
      .then((r) => (r.ok ? r.json() : { categories: [], products: [] }))
      .then((d) => {
        setCategories(Array.isArray(d.categories) ? d.categories : []);
        setProducts(Array.isArray(d.products) ? d.products : []);
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (!submittedOrderNo) return;
    const timer = setTimeout(() => {
      setSubmittedOrderNo(null);
      setCart([]);
    }, 15000);
    return () => clearTimeout(timer);
  }, [submittedOrderNo]);

  const applyPreset = async (nextMode: 'self_ordering_kiosk' | 'qr_pay_at_table') => {
    setMode(nextMode);
    try {
      const res = await authFetch('/api/v6/presets/ui', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ preset: nextMode, locked }),
      });
      if (res.ok) {
        setStatus(`${nextMode === 'qr_pay_at_table' ? t('kioskModeQrPay') : t('kioskModeSelfOrder')} (${locked ? t('kioskLocked') : t('kioskUnlocked')})`);
      }
    } catch {
      setStatus(nextMode === 'qr_pay_at_table' ? t('kioskModeQrPay') : t('kioskModeSelfOrder'));
    }
  };

  const visibleProducts = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return products.filter((p) => {
      if (selectedCat !== 'all' && p.category_id !== selectedCat) return false;
      if (q && !p.name.toLowerCase().includes(q) && !(p.name_ar || '').toLowerCase().includes(q)) return false;
      if (allergenExclude) {
        const list = allergensMap[p.id] || [];
        if (list.some((a) => a.toLowerCase() === allergenExclude)) return false;
      }
      return true;
    });
  }, [products, selectedCat, searchQuery, allergenExclude, allergensMap]);

  const cartTotal = useMemo(
    () => cart.reduce((sum, item) => sum + item.product.price * item.quantity, 0),
    [cart],
  );

  const addToCart = (product: KioskProduct) => {
    setCart((prev) => {
      const idx = prev.findIndex((i) => i.product.id === product.id);
      if (idx >= 0) {
        return prev.map((i, k) => (k === idx ? { ...i, quantity: i.quantity + 1 } : i));
      }
      return [...prev, { product, quantity: 1 }];
    });
  };

  const updateQty = (productId: string, delta: number) => {
    setCart((prev) =>
      prev
        .map((i) => (i.product.id === productId ? { ...i, quantity: i.quantity + delta } : i))
        .filter((i) => i.quantity > 0),
    );
  };

  const placeKioskOrder = async () => {
    if (cart.length === 0 || submitting) return;
    setSubmitting(true);
    try {
      const res = await apiFetch('/api/public/kiosk/orders', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          items: cart.map((c) => ({
            product_id: c.product.id,
            name: c.product.name,
            price: c.product.price,
            quantity: c.quantity,
          })),
        }),
      });
      if (res.ok) {
        const data = await res.json();
        setSubmittedOrderNo(String(data.order_number || 'K-101'));
      }
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <main className={`min-h-screen p-6 ${highContrast ? 'bg-black text-yellow-200' : 'bg-[#090A0F] text-[#F0F4FF]'} ${largeText ? 'text-lg' : ''}`}>
      <div className="max-w-6xl mx-auto space-y-6">
        <header className="border-b border-[#1E2438] pb-4 flex flex-wrap items-center justify-between gap-4">
          <div>
            <h1 className="text-2xl font-bold text-[#00F0FF]">{t('kioskTitle')}</h1>
            <p className="text-sm text-[#8A93B2]">{t('kioskSubtitle')}</p>
          </div>
          <label className="min-h-[48px] px-3 flex items-center gap-2 text-xs text-[#8A93B2]">
            <input
              type="checkbox"
              checked={locked}
              onChange={(e) => setLocked(e.target.checked)}
              className="w-5 h-5"
            />
            {t('kioskLockToggle')}
          </label>
        </header>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
          <button
            onClick={() => applyPreset('self_ordering_kiosk')}
            className={`min-h-[48px] p-5 rounded-xl border text-start space-y-1 ${
              mode === 'self_ordering_kiosk'
                ? 'bg-[#121521] border-[#00F0FF]'
                : 'bg-[#121521] border-[#1E2438]'
            }`}
          >
            <div className="font-semibold text-[#00F0FF]">{t('kioskModeSelfOrder')}</div>
            <div className="text-xs text-[#8A93B2]">{t('kioskModeSelfOrderHint')}</div>
          </button>

          <button
            onClick={() => applyPreset('qr_pay_at_table')}
            className={`min-h-[48px] p-5 rounded-xl border text-start space-y-1 ${
              mode === 'qr_pay_at_table'
                ? 'bg-[#121521] border-[#10B981]'
                : 'bg-[#121521] border-[#1E2438]'
            }`}
          >
            <div className="font-semibold text-[#10B981]">{t('kioskModeQrPay')}</div>
            <div className="text-xs text-[#8A93B2]">{t('kioskModeQrPayHint')}</div>
          </button>
        </div>

        <KioskAccessibilityBar
          largeText={largeText}
          highContrast={highContrast}
          searchQuery={searchQuery}
          selectedAllergenExclude={allergenExclude}
          onToggleLargeText={() => setLargeText((v) => !v)}
          onToggleHighContrast={() => setHighContrast((v) => !v)}
          onSearchChange={setSearchQuery}
          onAllergenExcludeChange={setAllergenExclude}
          onAllergensLoaded={handleAllergensLoaded}
        />

        {mode === 'qr_pay_at_table' ? (
          <div className="bg-[#121521] p-4 rounded-lg border border-[#1E2438] flex flex-wrap items-center gap-3">
            <input
              type="text"
              value={tableId}
              onChange={(e) => setTableId(e.target.value)}
              aria-label={t('kioskTableLabel')}
              className="min-h-[48px] bg-[#090A0F] border border-[#1E2438] rounded px-3 py-1.5 text-sm w-32"
            />
            <span className="text-xs text-[#8A93B2]">
              QR: orderix://pay-at-table/{tableId}
            </span>
            <a
              href={`/pay-at-table?table=${encodeURIComponent(tableId)}`}
              className="min-h-[48px] inline-flex items-center ms-auto px-4 rounded bg-[#10B981] text-[#090A0F] text-xs font-bold"
            >
              {t('kioskOpenPayAtTable')}
            </a>
          </div>
        ) : submittedOrderNo ? (
          <section className="rounded-2xl bg-[#121521] border border-[#10B981] p-8 text-center space-y-3">
            <div className="text-xs uppercase tracking-widest text-[#10B981]">{t('kioskOrderConfirmed')}</div>
            <div className="text-5xl font-black text-white">#{submittedOrderNo}</div>
            <p className="text-sm text-[#8A93B2]">{t('kioskPickupNotice')}</p>
          </section>
        ) : (
          <div className="grid grid-cols-1 lg:grid-cols-3 gap-6">
            <div className="lg:col-span-2 space-y-4">
              <div className="flex flex-wrap gap-2">
                <button
                  type="button"
                  onClick={() => setSelectedCat('all')}
                  className={`min-h-[48px] min-w-[48px] px-4 py-2.5 rounded-full text-xs font-semibold border ${
                    selectedCat === 'all' ? 'border-[#00F0FF] text-[#00F0FF]' : 'border-[#1E2438] text-[#8A93B2]'
                  }`}
                >
                  {tOrders('all')}
                </button>
                {categories.map((cat) => (
                  <button
                    key={cat.id}
                    type="button"
                    onClick={() => setSelectedCat(cat.id)}
                    className={`min-h-[48px] min-w-[48px] px-4 py-2.5 rounded-full text-xs font-semibold border ${
                      selectedCat === cat.id ? 'border-[#00F0FF] text-[#00F0FF]' : 'border-[#1E2438] text-[#8A93B2]'
                    }`}
                  >
                    {isAr && cat.name_ar ? cat.name_ar : cat.name}
                  </button>
                ))}
              </div>

              <div className="grid grid-cols-2 sm:grid-cols-3 gap-3">
                {visibleProducts.map((product) => (
                  <button
                    key={product.id}
                    type="button"
                    onClick={() => addToCart(product)}
                    className="min-h-[64px] rounded-xl bg-[#121521] border border-[#1E2438] hover:border-[#00F0FF] p-4 text-start space-y-1 transition text-[#F0F4FF]"
                  >
                    <div className="font-semibold text-sm truncate text-[#F0F4FF]">{isAr && product.name_ar ? product.name_ar : product.name}</div>
                    <div className="text-xs font-mono text-[#00F0FF]">{Number(product.price).toFixed(2)}</div>
                  </button>
                ))}
                {visibleProducts.length === 0 && (
                  <div className="col-span-full text-sm text-[#8A93B2] py-8 text-center">
                    {t('kioskReadyEmpty')}
                  </div>
                )}
              </div>
            </div>

            <aside className="rounded-xl bg-[#121521] border border-[#1E2438] p-4 flex flex-col gap-3">
              <div className="font-bold text-sm text-[#00F0FF]">{t('kioskYourOrder')}</div>
              <div className="flex-1 space-y-2 max-h-72 overflow-y-auto">
                {cart.length === 0 ? (
                  <div className="text-xs text-[#8A93B2]">{t('kioskTapToAdd')}</div>
                ) : (
                  cart.map((item) => (
                    <div key={item.product.id} className="flex items-center justify-between gap-2 text-xs border-b border-[#1E2438] pb-2">
                      <span className="truncate flex-1">{isAr && item.product.name_ar ? item.product.name_ar : item.product.name}</span>
                      <div className="flex items-center gap-1">
                        <button type="button" onClick={() => updateQty(item.product.id, -1)} className="min-h-[48px] min-w-[48px] rounded bg-[#090A0F]">-</button>
                        <span className="w-6 text-center font-mono">{item.quantity}</span>
                        <button type="button" onClick={() => updateQty(item.product.id, 1)} className="min-h-[48px] min-w-[48px] rounded bg-[#090A0F]">+</button>
                      </div>
                    </div>
                  ))
                )}
              </div>
              <div className="border-t border-[#1E2438] pt-3 flex items-center justify-between font-bold">
                <span>{tCommon('total')}</span>
                <span className="font-mono text-[#00F0FF]">{cartTotal.toFixed(2)}</span>
              </div>
              <button
                type="button"
                disabled={cart.length === 0 || submitting}
                onClick={placeKioskOrder}
                className="min-h-[52px] w-full py-3 rounded-xl bg-[#00F0FF] text-[#090A0F] font-bold text-sm disabled:opacity-40"
              >
                {submitting ? t('kioskSubmitting') : t('kioskSubmitOrder')}
              </button>
            </aside>
          </div>
        )}

        {status && <div className="text-xs font-mono text-[#10B981]">{status}</div>}
      </div>
    </main>
  );
}
