'use client';

import React, { useEffect, useMemo, useState } from 'react';
import { useTranslations } from 'use-intl';

interface KioskCategory {
  id: string;
  name: string;
}

interface KioskProduct {
  id: string;
  category_id: string | null;
  name: string;
  price: number;
}

interface KioskCartItem {
  product: KioskProduct;
  quantity: number;
}

export default function KioskPresetPage() {
  const t = useTranslations('v6Suite');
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

  useEffect(() => {
    fetch('/api/public/kiosk/menu')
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
      const res = await fetch('/api/v6/presets/ui', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ preset: nextMode, locked }),
      });
      if (res.ok) {
        setStatus(`${nextMode} (${locked ? 'LOCKED' : 'UNLOCKED'})`);
      }
    } catch {
      setStatus(nextMode);
    }
  };

  const visibleProducts = useMemo(() => {
    if (selectedCat === 'all') return products;
    return products.filter((p) => p.category_id === selectedCat);
  }, [products, selectedCat]);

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
      const res = await fetch('/api/public/kiosk/orders', {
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
    <main className="min-h-screen bg-background text-foreground p-6">
      <div className="max-w-6xl mx-auto space-y-6">
        <header className="border-b border-border pb-4 flex flex-wrap items-center justify-between gap-4">
          <div>
            <h1 className="text-2xl font-bold text-primary">{t('kioskTitle')}</h1>
            <p className="text-sm text-muted-foreground">{t('kioskSubtitle')}</p>
          </div>
          <label className="flex items-center gap-2 text-xs text-muted-foreground">
            <input
              type="checkbox"
              checked={locked}
              onChange={(e) => setLocked(e.target.checked)}
            />
            {t('kioskLockToggle')}
          </label>
        </header>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
          <button
            onClick={() => applyPreset('self_ordering_kiosk')}
            className={`p-5 rounded-xl border text-left space-y-1 ${
              mode === 'self_ordering_kiosk'
                ? 'bg-card border-[#00F0FF]'
                : 'bg-card border-border'
            }`}
          >
            <div className="font-semibold text-primary">{t('kioskModeSelfOrder')}</div>
            <div className="text-xs text-muted-foreground">{t('kioskModeSelfOrderHint')}</div>
          </button>

          <button
            onClick={() => applyPreset('qr_pay_at_table')}
            className={`p-5 rounded-xl border text-left space-y-1 ${
              mode === 'qr_pay_at_table'
                ? 'bg-card border-[#10B981]'
                : 'bg-card border-border'
            }`}
          >
            <div className="font-semibold text-[#10B981]">{t('kioskModeQrPay')}</div>
            <div className="text-xs text-muted-foreground">{t('kioskModeQrPayHint')}</div>
          </button>
        </div>

        {mode === 'qr_pay_at_table' ? (
          <div className="bg-card p-4 rounded-lg border border-border flex flex-wrap items-center gap-3">
            <input
              type="text"
              value={tableId}
              onChange={(e) => setTableId(e.target.value)}
              aria-label={t('kioskTableLabel')}
              className="bg-background border border-border rounded px-3 py-1.5 text-sm w-32"
            />
            <span className="text-xs text-muted-foreground">
              QR: orderix://pay-at-table/{tableId}
            </span>
            <a
              href={`/pay-at-table?table=${encodeURIComponent(tableId)}`}
              className="ms-auto px-3 py-1.5 rounded bg-[#10B981] text-primary-foreground text-xs font-bold"
            >
              Open /pay-at-table
            </a>
          </div>
        ) : submittedOrderNo ? (
          <section className="rounded-2xl bg-card border border-[#10B981] p-8 text-center space-y-3">
            <div className="text-xs uppercase tracking-widest text-[#10B981]">Order Confirmed</div>
            <div className="text-5xl font-black text-white">#{submittedOrderNo}</div>
            <p className="text-sm text-muted-foreground">Please proceed to pickup counter. Screen resets automatically.</p>
          </section>
        ) : (
          <div className="grid grid-cols-1 lg:grid-cols-3 gap-6">
            <div className="lg:col-span-2 space-y-4">
              <div className="flex flex-wrap gap-2">
                <button
                  type="button"
                  onClick={() => setSelectedCat('all')}
                  className={`px-3 py-1.5 rounded-full text-xs font-semibold border ${
                    selectedCat === 'all' ? 'border-[#00F0FF] text-primary' : 'border-border text-muted-foreground'
                  }`}
                >
                  All
                </button>
                {categories.map((cat) => (
                  <button
                    key={cat.id}
                    type="button"
                    onClick={() => setSelectedCat(cat.id)}
                    className={`px-3 py-1.5 rounded-full text-xs font-semibold border ${
                      selectedCat === cat.id ? 'border-[#00F0FF] text-primary' : 'border-border text-muted-foreground'
                    }`}
                  >
                    {cat.name}
                  </button>
                ))}
              </div>

              <div className="grid grid-cols-2 sm:grid-cols-3 gap-3">
                {visibleProducts.map((product) => (
                  <button
                    key={product.id}
                    type="button"
                    onClick={() => addToCart(product)}
                    className="rounded-xl bg-card border border-border hover:border-[#00F0FF] p-4 text-start space-y-1 transition"
                  >
                    <div className="font-semibold text-sm truncate">{product.name}</div>
                    <div className="text-xs font-mono text-primary">{Number(product.price).toFixed(2)}</div>
                  </button>
                ))}
                {visibleProducts.length === 0 && (
                  <div className="col-span-full text-sm text-muted-foreground py-8 text-center">
                    Kiosk ready — tap items to start your order.
                  </div>
                )}
              </div>
            </div>

            <aside className="rounded-xl bg-card border border-border p-4 flex flex-col gap-3">
              <div className="font-bold text-sm text-primary">Your Kiosk Order</div>
              <div className="flex-1 space-y-2 max-h-72 overflow-y-auto">
                {cart.length === 0 ? (
                  <div className="text-xs text-muted-foreground">Tap menu items to add to order.</div>
                ) : (
                  cart.map((item) => (
                    <div key={item.product.id} className="flex items-center justify-between gap-2 text-xs border-b border-border pb-2">
                      <span className="truncate flex-1">{item.product.name}</span>
                      <div className="flex items-center gap-1">
                        <button type="button" onClick={() => updateQty(item.product.id, -1)} className="px-2 py-0.5 rounded bg-background">-</button>
                        <span className="w-5 text-center font-mono">{item.quantity}</span>
                        <button type="button" onClick={() => updateQty(item.product.id, 1)} className="px-2 py-0.5 rounded bg-background">+</button>
                      </div>
                    </div>
                  ))
                )}
              </div>
              <div className="border-t border-border pt-3 flex items-center justify-between font-bold">
                <span>Total</span>
                <span className="font-mono text-primary">{cartTotal.toFixed(2)}</span>
              </div>
              <button
                type="button"
                disabled={cart.length === 0 || submitting}
                onClick={placeKioskOrder}
                className="w-full py-3 rounded-xl bg-[#00F0FF] text-primary-foreground font-bold text-sm disabled:opacity-40"
              >
                {submitting ? 'Submitting...' : 'Submit Kiosk Order'}
              </button>
            </aside>
          </div>
        )}

        {status && <div className="text-xs font-mono text-[#10B981]">{status}</div>}
      </div>
    </main>
  );
}
