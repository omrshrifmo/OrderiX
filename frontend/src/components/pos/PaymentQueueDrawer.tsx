'use client';

import { useState, useEffect, useMemo, useRef, useCallback } from 'react';
import { X, Search, CreditCard, Loader2, Receipt } from 'lucide-react';
import api from '@/lib/api';
import { useTranslations } from 'use-intl';
import { useFormatCurrency } from '@/hooks/useFormatCurrency';
import { formatDailyToken } from '@/lib/utils';
import toast from 'react-hot-toast';
import type { Order, Bill } from '@/lib/types';

interface Props {
  open: boolean;
  onClose: () => void;
  onPayBill: (bill: Bill) => void;
}

export default function PaymentQueueDrawer({ open, onClose, onPayBill }: Props) {
  const t = useTranslations('pos');
  const tCommon = useTranslations('common');
  const fmt = useFormatCurrency();

  const [orders, setOrders] = useState<Order[]>([]);
  const [loading, setLoading] = useState(false);
  const [search, setSearch] = useState('');
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [payingOrderId, setPayingOrderId] = useState<number | null>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);

  const handleClose = useCallback(() => {
    setSearch('');
    setSelectedIndex(0);
    onClose();
  }, [onClose]);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    const focusTimer = setTimeout(() => {
      searchInputRef.current?.focus();
    }, 50);
    const fetchTimer = setTimeout(() => {
      if (cancelled) return;
      setLoading(true);
      api.get('/orders', { params: { limit: 100 } })
        .then(({ data }) => {
          if (cancelled) return;
          const raw: Order[] = Array.isArray(data) ? data : (data.orders || []);
          const unpaid = raw.filter((o) => {
            if (o.status === 'cancelled' || o.status === 'completed') return false;
            if (o.bill?.payment_status === 'paid') return false;
            return true;
          });
          setOrders(unpaid);
        })
        .catch(() => {
          if (!cancelled) toast.error(t('paymentQueueLoadFailed'));
        })
        .finally(() => {
          if (!cancelled) setLoading(false);
        });
    }, 0);
    return () => {
      cancelled = true;
      clearTimeout(focusTimer);
      clearTimeout(fetchTimer);
    };
  }, [open, t]);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return orders;
    return orders.filter((o) => {
      const tokenStr = formatDailyToken(o.daily_token)?.toLowerCase() || '';
      const orderNum = (o.order_number || '').toLowerCase();
      const customerName = (o.customer?.name || '').toLowerCase();
      const tableName = (o.table?.name || '').toLowerCase();
      const label = (o.internal_label || '').toLowerCase();
      return (
        orderNum.includes(q)
        || tokenStr.includes(q)
        || customerName.includes(q)
        || tableName.includes(q)
        || label.includes(q)
      );
    });
  }, [orders, search]);

  const activeIndex = Math.min(selectedIndex, Math.max(0, filtered.length - 1));

  const handlePayOrder = async (order: Order) => {
    if (payingOrderId !== null) return;
    setPayingOrderId(order.id);
    try {
      const { data } = await api.post('/bills/generate', { order_id: order.id });
      if (data?.bill) {
        handleClose();
        onPayBill(data.bill);
      }
    } catch {
      toast.error(t('paymentQueuePayFailed'));
    } finally {
      setPayingOrderId(null);
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      handleClose();
      return;
    }
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      setSelectedIndex((prev) => Math.min(prev + 1, Math.max(0, filtered.length - 1)));
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      setSelectedIndex((prev) => Math.max(0, prev - 1));
      return;
    }
    if (e.key === 'Enter' && filtered.length > 0) {
      e.preventDefault();
      const target = filtered[activeIndex] ?? filtered[0];
      if (target) handlePayOrder(target);
    }
  };

  if (!open) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex justify-end bg-black/50 backdrop-blur-sm"
      onClick={(e) => {
        if (e.target === e.currentTarget) handleClose();
      }}
      onKeyDown={handleKeyDown}
    >
      <div className="w-full max-w-md bg-card border-s border-border h-full flex flex-col shadow-2xl animate-in slide-in-from-right duration-200">
        <div className="flex items-center justify-between px-4 py-3 border-b border-border">
          <div className="flex items-center gap-2">
            <Receipt size={18} className="text-brand" />
            <h2 className="font-bold text-base text-foreground">{t('paymentQueueTitle')}</h2>
            <span className="px-2 py-0.5 rounded-full text-xs font-semibold bg-brand/15 text-brand">
              {filtered.length}
            </span>
          </div>
          <button
            type="button"
            onClick={handleClose}
            className="touch-target rounded-lg p-1.5 text-muted-foreground hover:bg-muted hover:text-foreground"
            aria-label={tCommon('close')}
          >
            <X size={18} />
          </button>
        </div>

        <div className="p-3 border-b border-border">
          <div className="relative">
            <Search size={16} className="absolute start-3 top-1/2 -translate-y-1/2 text-muted-foreground" />
            <input
              ref={searchInputRef}
              type="text"
              value={search}
              onChange={(e) => {
                setSearch(e.target.value);
                setSelectedIndex(0);
              }}
              placeholder={t('paymentQueueSearchPlaceholder')}
              className="w-full ps-9 pe-3 py-2 text-sm rounded-lg border border-border bg-background text-foreground outline-none focus:ring-2 focus:ring-brand/30 focus:border-brand"
            />
          </div>
          <p className="mt-1.5 text-[11px] text-muted-foreground">{t('paymentQueueEnterHint')}</p>
        </div>

        <div className="flex-1 overflow-y-auto p-3 space-y-2">
          {loading ? (
            <div className="flex items-center justify-center py-12 text-muted-foreground">
              <Loader2 size={20} className="animate-spin me-2" />
              <span className="text-sm">{tCommon('loading')}</span>
            </div>
          ) : filtered.length === 0 ? (
            <div className="text-center py-12 text-sm text-muted-foreground">
              {t('paymentQueueEmpty')}
            </div>
          ) : (
            filtered.map((order, idx) => {
              const token = formatDailyToken(order.daily_token);
              const isSelected = idx === activeIndex;
              const isBusy = payingOrderId === order.id;
              return (
                <button
                  key={order.id}
                  type="button"
                  onClick={() => handlePayOrder(order)}
                  disabled={payingOrderId !== null}
                  className={`w-full text-start rounded-xl border p-3 transition-colors flex items-center justify-between gap-3 ${
                    isSelected
                      ? 'border-brand bg-brand/10'
                      : 'border-border bg-background hover:bg-muted/50'
                  }`}
                >
                  <div className="min-w-0">
                    <div className="flex items-center gap-1.5 flex-wrap">
                      <span className="font-bold text-sm text-foreground">#{order.order_number}</span>
                      {token && (
                        <span className="px-1.5 py-0.5 rounded bg-amber-500/15 text-amber-600 text-[11px] font-mono font-bold border border-amber-500/40">
                          {token}
                        </span>
                      )}
                      {order.table?.name && (
                        <span className="px-1.5 py-0.5 rounded bg-muted text-muted-foreground text-[11px] font-medium">
                          {order.table.name}
                        </span>
                      )}
                    </div>
                    <div className="text-xs text-muted-foreground mt-0.5 truncate">
                      {order.customer?.name || order.internal_label || order.type}
                    </div>
                  </div>
                  <div className="flex items-center gap-2 shrink-0">
                    <span className="font-mono font-bold text-sm text-foreground">
                      {fmt(Number(order.total || 0))}
                    </span>
                    <span className="inline-flex items-center gap-1 rounded-lg bg-brand text-white px-2.5 py-1.5 text-xs font-semibold">
                      {isBusy ? <Loader2 size={14} className="animate-spin" /> : <CreditCard size={14} />}
                      {t('pay')}
                    </span>
                  </div>
                </button>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
}
