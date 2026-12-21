'use client';

import React, { useEffect, useMemo, useState } from 'react';
import { useTranslations } from 'use-intl';
import { apiFetch } from '@/lib/api';

interface TableBillItem {
  id: number;
  product_name: string;
  quantity: number;
  unit_price: number;
  total_price: number;
}

interface TableBill {
  id: number;
  bill_number: string;
  total_amount: number;
  paid_amount: number;
  payment_status: string;
  order_number: string;
  table_name?: string;
}

export default function PayAtTablePage() {
  const t = useTranslations('payAtTable');
  const tCommon = useTranslations('common');
  const tPos = useTranslations('pos');
  const [tableRef, setTableRef] = useState(() => {
    if (typeof window === 'undefined') return 'T1';
    return new URLSearchParams(window.location.search).get('table') || 'T1';
  });
  const [bill, setBill] = useState<TableBill | null>(null);
  const [items, setItems] = useState<TableBillItem[]>([]);
  const [splitWays, setSplitWays] = useState<number>(1);
  const [tipPct, setTipPct] = useState<number>(10);
  const [method, setMethod] = useState<'card' | 'instapay' | 'apple_pay'>('card');
  const [receiptRef, setReceiptRef] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  const loadBill = async (tbl: string) => {
    setLoading(true);
    try {
      const res = await apiFetch(`/api/public/pay-at-table/bill?table=${encodeURIComponent(tbl)}`);
      if (res.ok) {
        const data = await res.json();
        setBill(data.bill || null);
        setItems(Array.isArray(data.items) ? data.items : []);
      }
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    let active = true;
    const initial =
      typeof window !== 'undefined'
        ? new URLSearchParams(window.location.search).get('table') || 'T1'
        : 'T1';
    apiFetch(`/api/public/pay-at-table/bill?table=${encodeURIComponent(initial)}`)
      .then((res) => (res.ok ? res.json() : null))
      .then((data) => {
        if (!active || !data) return;
        setBill(data.bill || null);
        setItems(Array.isArray(data.items) ? data.items : []);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  const remainingDue = useMemo(() => {
    if (!bill) return 0;
    return Math.max(0, Number(bill.total_amount || 0) - Number(bill.paid_amount || 0));
  }, [bill]);

  const shareAmount = useMemo(() => remainingDue / Math.max(1, splitWays), [remainingDue, splitWays]);
  const tipAmount = useMemo(() => Number(((shareAmount * tipPct) / 100).toFixed(2)), [shareAmount, tipPct]);
  const grandTotal = useMemo(() => Number((shareAmount + tipAmount).toFixed(2)), [shareAmount, tipAmount]);

  const handlePay = async () => {
    if (!bill || grandTotal <= 0) return;
    setLoading(true);
    try {
      const res = await apiFetch('/api/public/pay-at-table/pay', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          bill_id: bill.id,
          method,
          amount: shareAmount,
          tip_amount: tipAmount,
        }),
      });
      if (res.ok) {
        const data = await res.json();
        setReceiptRef(String(data.reference || 'SETTLED'));
        await loadBill(tableRef);
      }
    } finally {
      setLoading(false);
    }
  };

  const methodLabels: Record<'card' | 'instapay' | 'apple_pay', string> = {
    card: tPos('methodCard'),
    instapay: t('methodInstapay'),
    apple_pay: t('methodApplePay'),
  };

  return (
    <main className="min-h-screen bg-[#090A0F] dark:bg-[#090A0F] bg-slate-100 text-[#F0F4FF] dark:text-[#F0F4FF] text-slate-900 p-6">
      <div className="max-w-xl mx-auto space-y-6">
        <header className="border-b border-[#1E2438] pb-4 flex items-center justify-between gap-3">
          <div>
            <h1 className="text-2xl font-bold text-[#10B981]">{t('title')}</h1>
            <p className="text-xs text-[#8A93B2]">{t('subtitle')}</p>
          </div>
          <div className="flex items-center gap-2">
            <input
              type="text"
              value={tableRef}
              onChange={(e) => setTableRef(e.target.value)}
              aria-label={tCommon('tableFallback')}
              className="w-20 rounded bg-[#121521] border border-[#1E2438] px-2.5 py-1.5 text-sm"
            />
            <button
              type="button"
              onClick={() => void loadBill(tableRef)}
              className="px-3 py-1.5 rounded bg-[#121521] border border-[#1E2438] text-xs font-semibold"
            >
              {t('loadBtn')}
            </button>
          </div>
        </header>

        {receiptRef && (
          <div className="rounded-xl bg-[#10B981]/15 border border-[#10B981] p-4 text-sm text-[#10B981] font-mono">
            {t('paymentSettled', { reference: receiptRef })}
          </div>
        )}

        {!bill ? (
          <div className="rounded-xl bg-[#121521] border border-[#1E2438] p-6 text-center text-sm text-[#8A93B2]">
            {loading ? t('loadingBill') : t('noOpenBill', { table: tableRef })}
          </div>
        ) : (
          <section className="rounded-2xl bg-[#121521] border border-[#1E2438] p-5 space-y-5">
            <div className="flex items-center justify-between">
              <div>
                <div className="text-xs text-[#8A93B2]">{t('billNumber', { number: bill.bill_number })}</div>
                <div className="font-bold text-lg">{t('tableName', { name: bill.table_name || tableRef })}</div>
              </div>
              <div className="text-end font-mono">
                <div className="text-xs text-[#8A93B2]">{t('remaining')}</div>
                <div className="text-xl font-black text-[#00F0FF]">{remainingDue.toFixed(2)}</div>
              </div>
            </div>

            <div className="space-y-1.5 border-y border-[#1E2438] py-3 text-sm">
              {items.map((item) => (
                <div key={item.id} className="flex justify-between">
                  <span>{item.quantity}× {item.product_name}</span>
                  <span className="font-mono">{Number(item.total_price).toFixed(2)}</span>
                </div>
              ))}
            </div>

            <div className="space-y-2">
              <div className="text-xs text-[#8A93B2]">{t('splitCheck')}</div>
              <div className="flex gap-2">
                {[1, 2, 3, 4].map((n) => (
                  <button
                    key={n}
                    type="button"
                    onClick={() => setSplitWays(n)}
                    className={`flex-1 py-2 rounded-lg border text-xs font-bold ${
                      splitWays === n ? 'border-[#00F0FF] text-[#00F0FF]' : 'border-[#1E2438] text-[#8A93B2]'
                    }`}
                  >
                    {n === 1 ? t('splitFull') : `1/${n}`}
                  </button>
                ))}
              </div>
            </div>

            <div className="space-y-2">
              <div className="text-xs text-[#8A93B2]">{t('addTip')}</div>
              <div className="flex gap-2">
                {[0, 10, 15, 20].map((pct) => (
                  <button
                    key={pct}
                    type="button"
                    onClick={() => setTipPct(pct)}
                    className={`flex-1 py-2 rounded-lg border text-xs font-bold ${
                      tipPct === pct ? 'border-[#10B981] text-[#10B981]' : 'border-[#1E2438] text-[#8A93B2]'
                    }`}
                  >
                    {pct}%
                  </button>
                ))}
              </div>
            </div>

            <div className="space-y-2">
              <div className="text-xs text-[#8A93B2]">{t('paymentMethod')}</div>
              <div className="grid grid-cols-3 gap-2">
                {([
                  { id: 'card', label: methodLabels.card },
                  { id: 'instapay', label: methodLabels.instapay },
                  { id: 'apple_pay', label: methodLabels.apple_pay },
                ] as const).map((m) => (
                  <button
                    key={m.id}
                    type="button"
                    onClick={() => setMethod(m.id)}
                    className={`py-2.5 rounded-lg border text-xs font-bold ${
                      method === m.id ? 'border-[#00F0FF] bg-[#00F0FF]/10 text-[#00F0FF]' : 'border-[#1E2438] text-[#8A93B2]'
                    }`}
                  >
                    {m.label}
                  </button>
                ))}
              </div>
            </div>

            <button
              type="button"
              disabled={loading || grandTotal <= 0}
              onClick={handlePay}
              className="w-full py-3.5 rounded-xl bg-[#10B981] text-[#090A0F] font-black text-sm disabled:opacity-40"
            >
              {t('payCta', { amount: grandTotal.toFixed(2), method: methodLabels[method] })}
            </button>
          </section>
        )}
      </div>
    </main>
  );
}
