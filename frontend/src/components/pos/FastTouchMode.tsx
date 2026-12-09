'use client';

import { useState, useMemo, useEffect, useRef } from 'react';
import { useCartStore, buildActiveCartPayload } from '@/store/cart';
import { useHeldOrdersStore, type HeldOrder } from '@/store/held-orders';
import { usePrinterStore } from '@/hooks/usePrinter';
import { useFormatCurrency } from '@/hooks/useFormatCurrency';
import { nameToColor } from '@/lib/image-utils';
import { Button } from '@/components/ui/button';
import { Badge } from '@/components/ui/badge';
import { useTranslations, useLocale } from 'use-intl';
import { enforceLatnLocale } from '@/lib/countries';
import api from '@/lib/api';
import axios from 'axios';
import { parseDbTimestamp, formatDailyToken } from '@/lib/utils';
import toast from 'react-hot-toast';
import type { Category, Product, Table, CartItem, Order, OrderItem, Customer } from '@/lib/types';
import { useAppLanguage } from '@/lib/i18n/bilingual';
import { ShiftCloseModal } from '@/components/dashboard/ShiftCloseModal';
import { useCashSession } from '@/hooks/useCashSession';
import {
  Zap,
  Repeat,
  Trash2,
  UtensilsCrossed,
  Package,
  Plus,
  Minus,
  Pause,
  Printer,
  ArrowRightLeft,
  CreditCard,
  MessageSquare,
  SquarePen,
  Users,
  Check,
  X,
  Search,
  Clock,
  RotateCcw,
  CheckCircle2,
  Lock,
  FileText,
  ArrowDownCircle,
  ShieldAlert,
} from 'lucide-react';

interface FastTouchModeProps {
  categories: Category[];
  products: Product[];
  tables?: Table[];
  currency?: string;
  submitting?: boolean;
  pendingOrder?: Order | null;
  onExit: () => void;
  onProductClick?: (product: Product) => void;
  onPlaceOrder?: () => void;
  onShowTablePicker?: () => void;
  onShowSplitMove?: (table?: Table) => void;
  onEditItem?: (item: CartItem) => void;
  onCheckout?: () => void;
  onTableCheckout?: (table: Table) => void;
  onQuickCheckout?: (method: 'cash' | 'card', tenderAmount?: number) => void;
  hasOpenShift?: boolean;
  onOpenShift?: () => void;
}

// Canonical Category Color Mapping matching OrderiX category palette
const CATEGORY_COLOR_MAP: Record<string, { bg: string; text: string; border: string; activeBg: string; activeText: string; accentStripe: string }> = {
  red: {
    bg: 'bg-red-50/80 dark:bg-red-950/30',
    text: 'text-red-700 dark:text-red-300',
    border: 'border-red-300 dark:border-red-800/50',
    activeBg: 'bg-red-600',
    activeText: 'text-white',
    accentStripe: 'bg-red-500',
  },
  orange: {
    bg: 'bg-orange-50/80 dark:bg-orange-950/30',
    text: 'text-orange-700 dark:text-orange-300',
    border: 'border-orange-300 dark:border-orange-800/50',
    activeBg: 'bg-orange-600',
    activeText: 'text-white',
    accentStripe: 'bg-orange-500',
  },
  amber: {
    bg: 'bg-amber-50/80 dark:bg-amber-950/30',
    text: 'text-amber-800 dark:text-amber-300',
    border: 'border-amber-300 dark:border-amber-800/50',
    activeBg: 'bg-amber-600',
    activeText: 'text-white',
    accentStripe: 'bg-amber-500',
  },
  yellow: {
    bg: 'bg-yellow-50/80 dark:bg-yellow-950/30',
    text: 'text-yellow-800 dark:text-yellow-300',
    border: 'border-yellow-300 dark:border-yellow-800/50',
    activeBg: 'bg-yellow-500',
    activeText: 'text-slate-950',
    accentStripe: 'bg-yellow-400',
  },
  lime: {
    bg: 'bg-lime-50/80 dark:bg-lime-950/30',
    text: 'text-lime-800 dark:text-lime-300',
    border: 'border-lime-300 dark:border-lime-800/50',
    activeBg: 'bg-lime-600',
    activeText: 'text-white',
    accentStripe: 'bg-lime-500',
  },
  green: {
    bg: 'bg-green-50/80 dark:bg-green-950/30',
    text: 'text-green-800 dark:text-green-300',
    border: 'border-green-300 dark:border-green-800/50',
    activeBg: 'bg-green-600',
    activeText: 'text-white',
    accentStripe: 'bg-green-500',
  },
  emerald: {
    bg: 'bg-emerald-50/80 dark:bg-emerald-950/30',
    text: 'text-emerald-800 dark:text-emerald-300',
    border: 'border-emerald-300 dark:border-emerald-800/50',
    activeBg: 'bg-emerald-600',
    activeText: 'text-white',
    accentStripe: 'bg-emerald-500',
  },
  teal: {
    bg: 'bg-teal-50/80 dark:bg-teal-950/30',
    text: 'text-teal-800 dark:text-teal-300',
    border: 'border-teal-300 dark:border-teal-800/50',
    activeBg: 'bg-teal-600',
    activeText: 'text-white',
    accentStripe: 'bg-teal-500',
  },
  cyan: {
    bg: 'bg-cyan-50/80 dark:bg-cyan-950/30',
    text: 'text-cyan-800 dark:text-cyan-300',
    border: 'border-cyan-300 dark:border-cyan-800/50',
    activeBg: 'bg-cyan-600',
    activeText: 'text-white',
    accentStripe: 'bg-cyan-500',
  },
  sky: {
    bg: 'bg-sky-50/80 dark:bg-sky-950/30',
    text: 'text-sky-800 dark:text-sky-300',
    border: 'border-sky-300 dark:border-sky-800/50',
    activeBg: 'bg-sky-600',
    activeText: 'text-white',
    accentStripe: 'bg-sky-500',
  },
  blue: {
    bg: 'bg-blue-50/80 dark:bg-blue-950/30',
    text: 'text-blue-800 dark:text-blue-300',
    border: 'border-blue-300 dark:border-blue-800/50',
    activeBg: 'bg-blue-600',
    activeText: 'text-white',
    accentStripe: 'bg-blue-500',
  },
  indigo: {
    bg: 'bg-indigo-50/80 dark:bg-indigo-950/30',
    text: 'text-indigo-800 dark:text-indigo-300',
    border: 'border-indigo-300 dark:border-indigo-800/50',
    activeBg: 'bg-indigo-600',
    activeText: 'text-white',
    accentStripe: 'bg-indigo-500',
  },
  violet: {
    bg: 'bg-violet-50/80 dark:bg-violet-950/30',
    text: 'text-violet-800 dark:text-violet-300',
    border: 'border-violet-300 dark:border-violet-800/50',
    activeBg: 'bg-violet-600',
    activeText: 'text-white',
    accentStripe: 'bg-violet-500',
  },
  purple: {
    bg: 'bg-purple-50/80 dark:bg-purple-950/30',
    text: 'text-purple-800 dark:text-purple-300',
    border: 'border-purple-300 dark:border-purple-800/50',
    activeBg: 'bg-purple-600',
    activeText: 'text-white',
    accentStripe: 'bg-purple-500',
  },
  fuchsia: {
    bg: 'bg-fuchsia-50/80 dark:bg-fuchsia-950/30',
    text: 'text-fuchsia-800 dark:text-fuchsia-300',
    border: 'border-fuchsia-300 dark:border-fuchsia-800/50',
    activeBg: 'bg-fuchsia-600',
    activeText: 'text-white',
    accentStripe: 'bg-fuchsia-500',
  },
  pink: {
    bg: 'bg-pink-50/80 dark:bg-pink-950/30',
    text: 'text-pink-800 dark:text-pink-300',
    border: 'border-pink-300 dark:border-pink-800/50',
    activeBg: 'bg-pink-600',
    activeText: 'text-white',
    accentStripe: 'bg-pink-500',
  },
  rose: {
    bg: 'bg-rose-50/80 dark:bg-rose-950/30',
    text: 'text-rose-800 dark:text-rose-300',
    border: 'border-rose-300 dark:border-rose-800/50',
    activeBg: 'bg-rose-600',
    activeText: 'text-white',
    accentStripe: 'bg-rose-500',
  },
  slate: {
    bg: 'bg-slate-100 dark:bg-slate-900/50',
    text: 'text-slate-800 dark:text-slate-200',
    border: 'border-slate-300 dark:border-slate-700',
    activeBg: 'bg-slate-700',
    activeText: 'text-white',
    accentStripe: 'bg-slate-600',
  },
  gray: {
    bg: 'bg-gray-100 dark:bg-gray-900/50',
    text: 'text-gray-800 dark:text-gray-200',
    border: 'border-gray-300 dark:border-gray-700',
    activeBg: 'bg-gray-700',
    activeText: 'text-white',
    accentStripe: 'bg-gray-600',
  },
};

const DEFAULT_CATEGORY_STYLE = {
  bg: 'bg-card',
  text: 'text-foreground',
  border: 'border-border',
  activeBg: 'bg-brand',
  activeText: 'text-white',
  accentStripe: 'bg-brand',
};

export function FastTouchMode({
  categories,
  products,
  tables = [],
  submitting = false,
  pendingOrder = null,
  onExit,
  onProductClick,
  onPlaceOrder,
  onShowTablePicker,
  onShowSplitMove,
  onEditItem,
  onCheckout,
  onTableCheckout,
  onQuickCheckout,
  hasOpenShift = true,
  onOpenShift,
}: FastTouchModeProps) {
  const cart = useCartStore();
  const heldOrders = useHeldOrdersStore();
  const fmtCurrency = useFormatCurrency();
  const locale = useLocale();
  const { isAr, tr } = useAppLanguage();
  const isArabic = isAr || locale.startsWith('ar');

  const cashSession = useCashSession();
  const [shiftCloseMode, setShiftCloseMode] = useState<'pre_blind_cashier' | 'full_day_close'>('pre_blind_cashier');

  const t = useTranslations('pos');
  const tPrint = useTranslations('print');

  const [selectedCatId, setSelectedCatId] = useState<string | 'all'>('all');
  const [searchQuery, setSearchQuery] = useState('');
  const [printingPreliminary, setPrintingPreliminary] = useState(false);
  const [showHeldModal, setShowHeldModal] = useState(false);
  const [checkingOut, setCheckingOut] = useState(false);
  const printPreliminaryReceipt = usePrinterStore((s) => s.printPreliminaryReceipt);

  // Quick item note inline editing state
  const [editingNoteItemId, setEditingNoteItemId] = useState<string | null>(null);
  const [itemNoteDraft, setItemNoteDraft] = useState('');

  // Served items state loaded from table's active order
  const [fetchedActiveOrder, setFetchedActiveOrder] = useState<Order | null>(null);
  const [loadingServedItems, setLoadingServedItems] = useState(false);

  // Table draft isolation across tables and order types
  const tableDraftsRef = useRef<Record<string, { items: CartItem[]; guestCount: number; orderNotes: string }>>({});
  const currentScopeKey = cart.orderType === 'dine_in' ? `table:${cart.tableId || 'none'}` : 'takeaway';
  const previousScopeKeyRef = useRef<string>(currentScopeKey);

  useEffect(() => {
    const prevKey = previousScopeKeyRef.current;
    if (prevKey !== currentScopeKey) {
      // Save items from previous scope
      const currentCartState = useCartStore.getState();
      tableDraftsRef.current[prevKey] = {
        items: currentCartState.items,
        guestCount: currentCartState.guestCount,
        orderNotes: currentCartState.orderNotes,
      };

      // Restore items for new scope
      const targetDraft = tableDraftsRef.current[currentScopeKey];
      if (targetDraft) {
        cart.loadItems(targetDraft.items, cart.tableId, cart.customerId, targetDraft.guestCount, targetDraft.orderNotes);
      } else {
        cart.loadItems([], cart.tableId, cart.customerId, cart.guestCount, '');
      }

      previousScopeKeyRef.current = currentScopeKey;
    }
  }, [currentScopeKey, cart.tableId, cart.customerId]);

  // Derive active order: pendingOrder takes precedence, followed by fetched table order
  const activeTableOrder = (cart.orderType === 'dine_in' && cart.tableId)
    ? (pendingOrder || fetchedActiveOrder)
    : null;

  // Fast-Touch Customer & Loyalty Stamp Card
  const [customerSearchQuery, setCustomerSearchQuery] = useState('');
  const [customerResults, setCustomerResults] = useState<Customer[]>([]);
  const [showCustomerDropdown, setShowCustomerDropdown] = useState(false);
  const [searchingCustomer, setSearchingCustomer] = useState(false);
  const [loyaltyPoints, setLoyaltyPoints] = useState<number | null>(null);

  const [customerFavorites, setCustomerFavorites] = useState<Array<{ product_id: string; name: string; price: number; total_ordered: number }>>([]);

  // 1-Tap Waste / Calibration State
  const [showWasteModal, setShowWasteModal] = useState(false);
  const [wasteType, setWasteType] = useState<'calibration' | 'waste' | 'staff_meal'>('calibration');
  const [wasteItemId, setWasteItemId] = useState<string>('');
  const [wasteQuantity, setWasteQuantity] = useState<number>(1);
  const [isLoggingWaste, setIsLoggingWaste] = useState(false);

  // 1-Tap Safe Drop & No-Sale Drawer State
  const [showSafeModal, setShowSafeModal] = useState(false);
  const [safeTab, setSafeTab] = useState<'drop' | 'no_sale'>('drop');
  const [dropAmount, setDropAmount] = useState('');
  const [dropReason, setDropReason] = useState('mid_shift_excess');
  const [dropNotes, setDropNotes] = useState('');
  const [noSaleReason, setNoSaleReason] = useState('');
  const [safeSubmitting, setSafeSubmitting] = useState(false);
  const [safeSuccessMsg, setSafeSuccessMsg] = useState<string | null>(null);

  const handleSafeAction = async (e: React.FormEvent) => {
    e.preventDefault();
    setSafeSubmitting(true);
    try {
      if (safeTab === 'drop') {
        const amt = parseFloat(dropAmount);
        if (isNaN(amt) || amt <= 0) {
          toast.error(tr('Please enter a valid amount', 'يرجى إدخال مبلغ صحيح'));
          setSafeSubmitting(false);
          return;
        }
        await api.post('/finance/safe-vault/drop', {
          amount: amt,
          reason: dropReason,
          notes: dropNotes || undefined,
        });
        setSafeSuccessMsg(tr('Safe Drop recorded! Funds vaulted.', 'تم تسجيل التوريد ونقل المبلغ إلى الخزنة!'));
      } else {
        await api.post('/finance/anti-theft/no-sale-drawer', {
          reason: noSaleReason || tr('Change / Inspection', 'فك فكة / فحص الدرج'),
        });
        setSafeSuccessMsg(tr('Drawer opened & logged in audit.', 'تم فتح الدرج وتوثيقه في التدقيق!'));
      }
      setTimeout(() => {
        setSafeSuccessMsg(null);
        setShowSafeModal(false);
        setDropAmount('');
        setDropNotes('');
        setNoSaleReason('');
      }, 1200);
    } catch {
      toast.error(tr('Action failed', 'فشلت العملية'));
    } finally {
      setSafeSubmitting(false);
    }
  };

  // Delivery Aggregator & Driver COD Settlement State
  const [selectedAggregator, setSelectedAggregator] = useState<string | null>(null);
  const [showDriverSettlementModal, setShowDriverSettlementModal] = useState(false);
  const [driverSettlements, setDriverSettlements] = useState<Array<{
    id: string | number;
    order_number?: string;
    total?: number;
    total_amount?: number;
    customer_name?: string;
    delivery_platform?: string;
    courier_name?: string;
    delivery_channel_name?: string;
    created_at?: string;
  }>>([]);
  const [loadingDriverSettlements, setLoadingDriverSettlements] = useState(false);
  const [isSettlingDriver, setIsSettlingDriver] = useState(false);

  useEffect(() => {
    if (!cart.customer?.id) {
      // eslint-disable-next-line react-hooks/set-state-in-effect
      setLoyaltyPoints(null);
      setCustomerFavorites([]);
      return;
    }
    const controller = new AbortController();
    api.get(`/customers/${cart.customer.id}/wallet`, { signal: controller.signal })
      .then((res) => {
        setLoyaltyPoints(res.data?.balance ?? 0);
      })
      .catch(() => setLoyaltyPoints(null));

    api.get(`/customers/${cart.customer.id}/favorites`, { signal: controller.signal })
      .then((res) => {
        setCustomerFavorites(res.data?.favorites || []);
      })
      .catch(() => setCustomerFavorites([]));

    return () => controller.abort();
  }, [cart.customer?.id]);

  useEffect(() => {
    const q = customerSearchQuery.trim();
    if (q.length < 2) {
      // eslint-disable-next-line react-hooks/set-state-in-effect
      setCustomerResults([]);
      setShowCustomerDropdown(false);
      return;
    }
    const controller = new AbortController();
    setSearchingCustomer(true);
    const timer = setTimeout(() => {
      api.get(`/customers-search?q=${encodeURIComponent(q)}`, { signal: controller.signal })
        .then((res) => {
          setCustomerResults(res.data?.customers || []);
          setShowCustomerDropdown(true);
        })
        .catch(() => {})
        .finally(() => setSearchingCustomer(false));
    }, 250);

    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [customerSearchQuery]);

  const handleSelectCustomer = (c: Customer) => {
    cart.setCustomer(c);
    cart.setCustomerId(c.id);
    setCustomerSearchQuery('');
    setShowCustomerDropdown(false);
  };

  const handleClearCustomer = () => {
    cart.setCustomer(null);
    cart.setCustomerId(null);
    setLoyaltyPoints(null);
    setCustomerFavorites([]);
    setCustomerSearchQuery('');
  };

  const customerObj = cart.customer as (Customer & { stamps_count?: number }) | null;
  const stampsCount = customerObj?.stamps_count !== undefined
    ? Number(customerObj.stamps_count)
    : Math.floor((loyaltyPoints ?? 0) % 10);
  const loyaltyStamps = stampsCount % 10;
  const freeRewardsEarned = Math.floor(stampsCount / 10);

  const handleRedeemFreeReward = () => {
    if (cart.items.length === 0) {
      toast.error('Add drinks to cart first to redeem reward');
      return;
    }
    cart.setDiscount({
      type: 'percentage',
      value: 100,
      reason: '10-Stamp Buy-X-Get-1-Free Reward',
    });
    toast.success('Free Reward Redeemed! 100% discount applied to drink.');
  };

  const handleQuickAddFavorite = (fav: { product_id: string; name: string; price: number }) => {
    const matched = products.find((p) => String(p.id) === String(fav.product_id));
    if (matched) {
      cart.addItem(matched, 1);
    } else {
      cart.addItem({
        id: fav.product_id,
        name: fav.name,
        price: fav.price,
        is_active: 1,
        category_id: 'fav',
      } as unknown as Product, 1);
    }
    toast.success(`+1 Favorite: ${fav.name}`);
  };

  const handleLogWaste = async () => {
    const item = products.find((p) => String(p.id) === String(wasteItemId)) || products[0];
    if (!item) {
      toast.error('Select a product to log');
      return;
    }
    try {
      setIsLoggingWaste(true);
      await api.post('/inventory/waste', {
        source_type: 'product',
        source_id: item.id,
        item_name: item.name,
        quantity: wasteQuantity,
        waste_type: wasteType,
        reason: wasteType === 'calibration' ? 'dial_in' : wasteType === 'staff_meal' ? 'staff_meal' : 'waste',
      });
      toast.success(`Logged ${wasteType}: ${wasteQuantity}x ${item.name}`);
      setShowWasteModal(false);
    } catch {
      toast.error('Failed to log waste');
    } finally {
      setIsLoggingWaste(false);
    }
  };

  const loadDriverSettlements = async () => {
    try {
      setLoadingDriverSettlements(true);
      const res = await api.get('/orders/driver-settlements');
      setDriverSettlements(res.data?.unsettled_orders || []);
    } catch {
      toast.error('Failed to load driver settlements');
    } finally {
      setLoadingDriverSettlements(false);
    }
  };

  const handleSettleDriverCod = async () => {
    try {
      setIsSettlingDriver(true);
      const res = await api.post('/orders/driver-settlements/settle', {});
      toast.success(`Settled ${res.data?.settled_count || 0} orders into cash drawer!`);
      setShowDriverSettlementModal(false);
    } catch {
      toast.error('Failed to settle driver COD');
    } finally {
      setIsSettlingDriver(false);
    }
  };

  // Global Escape keyboard listener to exit Fast-Touch
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        onExit();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [onExit]);

  // Selected table
  const currentTable = useMemo(() => {
    if (!cart.tableId) return null;
    return tables.find((tb) => String(tb.id) === String(cart.tableId)) || null;
  }, [tables, cart.tableId]);

  // Asynchronously load served order items when selected table changes without pendingOrder
  useEffect(() => {
    let isCancelled = false;
    if (!pendingOrder && cart.orderType === 'dine_in' && cart.tableId) {
      Promise.resolve().then(async () => {
        if (isCancelled) return;
        setLoadingServedItems(true);
        try {
          const { data } = await api.get(`/tables/${cart.tableId}`);
          if (isCancelled) return;
          const tbl = data.table;
          const order = tbl?.activeOrder || tbl?.current_order;
          if (order?.id) {
            const orderRes = await api.get(`/orders/${order.id}`);
            if (!isCancelled) setFetchedActiveOrder(orderRes.data.order || order);
          } else if (!isCancelled) {
            setFetchedActiveOrder(null);
          }
        } catch {
          if (!isCancelled) setFetchedActiveOrder(null);
        } finally {
          if (!isCancelled) setLoadingServedItems(false);
        }
      });
    } else {
      Promise.resolve().then(() => {
        if (!isCancelled) {
          setFetchedActiveOrder(null);
          setLoadingServedItems(false);
        }
      });
    }
    return () => {
      isCancelled = true;
    };
  }, [cart.tableId, cart.orderType, pendingOrder, tables]);

  useEffect(() => {
    if (cart.items.length === 0 && tableDraftsRef.current[currentScopeKey]) {
      delete tableDraftsRef.current[currentScopeKey];
    }
  }, [cart.items.length, currentScopeKey]);

  const servedItems: OrderItem[] = useMemo(() => {
    if (!activeTableOrder?.items) return [];
    return activeTableOrder.items.filter((item) => item.status !== 'cancelled' && item.status !== 'voided');
  }, [activeTableOrder]);

  const servedSubtotal = useMemo(() => {
    return servedItems.reduce((sum, item) => sum + (Number(item.total) || Number(item.subtotal) || (Number(item.unit_price) * item.quantity)), 0);
  }, [servedItems]);

  const cartSubtotal = cart.subtotal();
  const grandTotal = servedSubtotal + cartSubtotal;

  const allHeldOrdersList = useMemo(() => {
    return Object.values(heldOrders.orders || {});
  }, [heldOrders.orders]);

  // Category map for fast lookup
  const categoryMap = useMemo(() => {
    const map = new Map<string, Category>();
    categories.forEach((cat) => map.set(String(cat.id), cat));
    return map;
  }, [categories]);

  const filteredProducts = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return products.filter((p) => {
      if (!p.is_active) return false;
      if (selectedCatId !== 'all' && String(p.category_id) !== String(selectedCatId)) return false;
      if (q) {
        const matchesName = p.name.toLowerCase().includes(q);
        const matchesBarcode = p.barcode ? p.barcode.toLowerCase().includes(q) : false;
        const matchesSku = p.sku ? p.sku.toLowerCase().includes(q) : false;
        if (!matchesName && !matchesBarcode && !matchesSku) return false;
      }
      return true;
    });
  }, [products, selectedCatId, searchQuery]);

  // Repeat Last Item
  const handleRepeatLast = () => {
    if (hasOpenShift === false) {
      toast.error(isArabic ? 'يجب فتح الوردية أولاً قبل إنشاء أو تسجيل أي طلب.' : 'You must open a shift first before making any orders.');
      onOpenShift?.();
      return;
    }
    if (cart.items.length === 0) {
      toast.error(isArabic ? 'لا توجد عناصر في الطلب لتكرارها' : 'No items in order to repeat');
      return;
    }
    const lastItem = cart.items[cart.items.length - 1];
    cart.addItem(lastItem.product, 1, lastItem.addons, lastItem.special_instructions);
    toast.success(isArabic ? `تم تكرار: ${lastItem.product.name}` : `Repeated: ${lastItem.product.name}`);
  };

  // Pre-checkout receipt print
  const handlePrintPreliminary = async () => {
    if (printingPreliminary) return;
    if (cart.items.length === 0 && servedItems.length === 0) {
      toast.error(t('cartEmpty'));
      return;
    }
    setPrintingPreliminary(true);
    try {
      const cartPayload = buildActiveCartPayload(cart);
      const warnings = await printPreliminaryReceipt({ cart: cartPayload });
      if (warnings.length > 0) {
        toast(warnings[0].message || tPrint('preliminaryTitle'), { icon: '⚠️' });
      } else {
        toast.success(tPrint('preliminaryTitle'));
      }
    } catch (err: unknown) {
      toast.error(err instanceof Error ? err.message : (isArabic ? 'فشل طباعة الفاتورة الأولية' : 'Failed to print preliminary receipt'));
    } finally {
      setPrintingPreliminary(false);
    }
  };

  // Hold order
  const handleHold = async () => {
    if (hasOpenShift === false) {
      toast.error(isArabic ? 'يجب فتح الوردية أولاً قبل إنشاء أو تسجيل أي طلب.' : 'You must open a shift first before making any orders.');
      onOpenShift?.();
      return;
    }
    if (cart.orderType === 'dine_in' && !cart.tableId) {
      toast.error(t('selectTableFirst'));
      return;
    }
    if (cart.items.length === 0) {
      toast.error(t('cartEmpty'));
      return;
    }
    const tableId = cart.tableId || 'takeaway';
    const tableName = currentTable?.name || (isArabic ? 'سفري' : 'Takeaway');
    try {
      await heldOrders.holdOrder(tableId, cart.items, cart.customerId, cart.guestCount, cart.orderNotes);
      cart.clearCart();
      toast.success(isArabic ? `تم تعليق الطلب لـ ${tableName}` : t('orderHeldFor', { table: tableName }));
    } catch {
      toast.error(t('holdOrderFailed'));
    }
  };

  // Restore held order
  const handleRestoreHeldOrder = async (held: HeldOrder) => {
    try {
      const restored = await heldOrders.restoreOrder(held.tableId);
      if (restored) {
        cart.loadItems(restored.items, restored.tableId, restored.customerId, restored.guestCount, restored.orderNotes, restored.id);
        cart.setOrderType(restored.tableId === 'takeaway' ? 'takeaway' : 'dine_in');
        setShowHeldModal(false);
        toast.success(isArabic ? 'تم استرجاع الطلب المعلق بنجاح' : 'Held order restored');
      } else {
        await heldOrders.fetchHeldOrders();
        toast.error(t('loadOrderFailed'));
      }
    } catch {
      toast.error(t('loadOrderFailed'));
    }
  };

  // Split / Move
  const handleSplitMove = () => {
    if (currentTable) {
      const hasOrder = currentTable.status === 'occupied' || Boolean(currentTable.current_order) || Boolean(currentTable.activeOrder);
      if (hasOrder) {
        onShowSplitMove?.(currentTable);
        return;
      }
      toast(isArabic ? 'اختر طاولة مشغولة تحتوي على طلب فعال للنقل أو التقسيم' : 'Select an occupied table with an active order to split or move', { icon: 'ℹ️' });
      onShowTablePicker?.();
    } else if (onShowTablePicker) {
      onShowTablePicker();
    }
  };

  // Serve Order
  const handleServeOrder = async () => {
    if (hasOpenShift === false) {
      toast.error(isArabic ? 'يجب فتح الوردية أولاً قبل إنشاء أو تسجيل أي طلب.' : 'You must open a shift first before making any orders.');
      onOpenShift?.();
      return;
    }
    if (cart.items.length === 0) {
      toast.error(t('cartEmpty'));
      return;
    }
    if (cart.orderType === 'dine_in' && !cart.tableId) {
      toast.error(t('selectTableFirst'));
      onShowTablePicker?.();
      return;
    }

    if (activeTableOrder?.id && cart.orderType === 'dine_in') {
      try {
        const itemsPayload = cart.items.map((item) => ({
          product_id: Number(item.product.id),
          quantity: Number(item.quantity),
          unit_price: Number(item.product.price),
          notes: item.special_instructions || null,
          addons: item.addons?.map((addon) => ({
            addon_id: Number(addon.id),
            addon_name: addon.name,
            price: Number(addon.price),
            quantity: typeof addon.quantity === 'number' ? addon.quantity : 1,
          })) || [],
        }));
        await api.post(`/orders/${activeTableOrder.id}/items`, { items: itemsPayload });
        cart.clearCart();
        if (currentScopeKey) delete tableDraftsRef.current[currentScopeKey];
        toast.success(isArabic ? 'تمت إضافة الأصناف إلى الطلب القائم بنجاح' : 'Items added to active order');
        const orderRes = await api.get(`/orders/${activeTableOrder.id}`);
        setFetchedActiveOrder(orderRes.data.order);
      } catch (err: unknown) {
        const msg = axios.isAxiosError(err) ? err.response?.data?.error || err.message : 'Failed to add items to order';
        toast.error(msg);
      }
      return;
    }

    onPlaceOrder?.();
  };

  // Handle direct checkout
  const handleCheckoutClick = async () => {
    if (hasOpenShift === false) {
      toast.error(isArabic ? 'يجب فتح الوردية أولاً قبل إنشاء أو تسجيل أي طلب.' : 'You must open a shift first before making any orders.');
      onOpenShift?.();
      return;
    }
    if (cart.items.length === 0 && servedItems.length === 0) {
      toast.error(t('cartEmpty'));
      return;
    }

    if (activeTableOrder && currentTable) {
      // If there are unsubmitted cart items for this table, append them first so the order is unified
      if (cart.items.length > 0) {
        setCheckingOut(true);
        try {
          const itemsPayload = cart.items.map((item) => ({
            product_id: Number(item.product.id),
            quantity: Number(item.quantity),
            unit_price: Number(item.product.price),
            notes: item.special_instructions || null,
            addons: item.addons?.map((addon) => ({
              addon_id: Number(addon.id),
              addon_name: addon.name,
              price: Number(addon.price),
              quantity: typeof addon.quantity === 'number' ? addon.quantity : 1,
            })) || [],
          }));

          await api.post(`/orders/${activeTableOrder.id}/items`, { items: itemsPayload });
          cart.clearCart();
          delete tableDraftsRef.current[currentScopeKey];
          // Refresh order and table state
          const { data } = await api.get(`/orders/${activeTableOrder.id}`);
          if (data?.order) setFetchedActiveOrder(data.order);
        } catch (err: unknown) {
          const msg = axios.isAxiosError(err) && err.response?.data?.error
            ? err.response.data.error
            : (isArabic ? 'فشل إضافة العناصر إلى الطلب' : 'Failed to add items to table order');
          toast.error(msg);
          setCheckingOut(false);
          return;
        } finally {
          setCheckingOut(false);
        }
      }

      if (onTableCheckout) {
        onTableCheckout(currentTable);
        return;
      }
      if (onShowSplitMove) {
        onShowSplitMove(currentTable);
        return;
      }
    }

    if (onCheckout) {
      onCheckout();
    } else if (onQuickCheckout) {
      onQuickCheckout('cash', grandTotal);
    }
  };

  // Tap product: 1-TAP DIRECT ADD if product has NO addons!
  const handleTileClick = (prod: Product) => {
    if (hasOpenShift === false) {
      toast.error(isArabic ? 'يجب فتح الوردية أولاً قبل إنشاء أو تسجيل أي طلب.' : 'You must open a shift first before making any orders.');
      onOpenShift?.();
      return;
    }
    const hasAddons = Boolean(
      prod.addon_groups &&
      prod.addon_groups.length > 0 &&
      prod.addon_groups.some((g) => g.is_active !== false && g.addons && g.addons.length > 0)
    );

    if (hasAddons && onProductClick) {
      onProductClick(prod);
    } else {
      cart.addItem(prod);
    }
  };

  // Save inline item note
  const handleSaveItemNote = (itemId: string) => {
    const item = cart.items.find((i) => i.id === itemId);
    if (!item) return;
    cart.updateItemDetails(itemId, item.quantity, item.addons, itemNoteDraft.trim());
    setEditingNoteItemId(null);
    setItemNoteDraft('');
  };

  return (
    <div
      style={{ WebkitAppRegion: 'no-drag' } as React.CSSProperties}
      className="fixed inset-x-0 bottom-0 top-[var(--orderix-titlebar-height,40px)] z-40 bg-background flex flex-col overflow-hidden select-none app-region-no-drag"
    >
      {/* =========================================================================
          TOP BAR:
          Physical Left: Bulletproof Exit Button & App Title
          Center: Order Type Switcher (Dine In / Takeaway) + Table Picker & Guest Count
          Physical Right: Held Orders, Repeat Last Item, Clear Cart
         ========================================================================= */}
      <div
        style={{ WebkitAppRegion: 'no-drag' } as React.CSSProperties}
        className="h-16 px-4 bg-card border-b border-border flex items-center justify-between shrink-0 gap-3 app-region-no-drag relative z-50 pointer-events-auto select-none"
        dir="ltr"
      >
        {/* 1. PHYSICAL LEFT: Exit button & Title */}
        <div className="flex items-center gap-3 shrink-0">
          <button
            type="button"
            id="exit-fast-touch-btn"
            onClick={(e) => {
              e.stopPropagation();
              onExit();
            }}
            className="flex items-center gap-2 h-11 min-h-[44px] px-4 rounded-xl border border-rose-500/50 text-rose-600 dark:text-rose-400 bg-rose-500/10 hover:bg-rose-500/20 active:scale-[0.98] transition-all text-sm font-black shadow-sm cursor-pointer z-50 shrink-0 touch-manipulation select-none"
            title="Exit Fast-Touch POS (Esc)"
          >
            <X className="h-4 w-4 stroke-[2.5]" />
            <span>{tr('Exit Fast-Touch', 'خروج من اللمس السريع')}</span>
          </button>

          <div className="hidden sm:flex items-center gap-2">
            <div className="p-2 bg-amber-500/10 text-amber-500 rounded-lg">
              <Zap className="h-4 w-4" />
            </div>
            <span className="font-extrabold text-sm text-foreground">
              {tr('Fast-Touch Express POS', 'نقاط البيع السريع')}
            </span>
          </div>
        </div>

        {/* 2. TOP CENTER: Order Type (Dine In / Takeaway) + Table Selection & Guests */}
        <div className="flex items-center gap-2 sm:gap-3 flex-wrap justify-center" dir={isArabic ? 'rtl' : 'ltr'}>
          {/* Order Type Switcher */}
          <div className="flex items-center bg-muted/60 p-1 rounded-xl border border-border shrink-0 h-11">
            <button
              type="button"
              onClick={() => cart.setOrderType('dine_in')}
              className={`flex items-center gap-2 h-9 min-h-[36px] px-3.5 rounded-lg text-sm font-extrabold transition-all cursor-pointer touch-manipulation select-none ${
                cart.orderType === 'dine_in'
                  ? 'bg-brand text-white shadow-sm'
                  : 'text-muted-foreground hover:text-foreground'
              }`}
            >
              <UtensilsCrossed className="h-4 w-4" />
              <span>{t('orderTypeDineIn')}</span>
            </button>

            <button
              type="button"
              onClick={() => cart.setOrderType('takeaway')}
              className={`flex items-center gap-2 h-9 min-h-[36px] px-3.5 rounded-lg text-sm font-extrabold transition-all cursor-pointer touch-manipulation select-none ${
                cart.orderType === 'takeaway'
                  ? 'bg-brand text-white shadow-sm'
                  : 'text-muted-foreground hover:text-foreground'
              }`}
            >
              <Package className="h-4 w-4" />
              <span>{t('orderTypeTakeaway')}</span>
            </button>
          </div>

          {/* Delivery Aggregator & Driver COD Quick Bar */}
          <div className="flex items-center gap-1 bg-muted/60 p-1 rounded-xl border border-border shrink-0 h-11">
            {(['Talabat', 'Elmenus', 'Breadfast', 'Instashop'] as const).map((agg) => (
              <button
                key={agg}
                type="button"
                onClick={() => {
                  if (selectedAggregator === agg) {
                    setSelectedAggregator(null);
                  } else {
                    setSelectedAggregator(agg);
                    cart.setOrderType('delivery');
                  }
                }}
                className={`h-9 px-2 rounded-lg text-xs font-bold transition-all cursor-pointer touch-manipulation ${
                  selectedAggregator === agg
                    ? 'bg-purple-600 text-white shadow-xs'
                    : 'text-muted-foreground hover:text-foreground hover:bg-muted'
                }`}
              >
                {agg}
              </button>
            ))}
            <button
              type="button"
              onClick={() => {
                setShowDriverSettlementModal(true);
                loadDriverSettlements();
              }}
              className="h-9 px-2.5 rounded-lg text-xs font-bold bg-blue-500/10 text-blue-700 dark:text-blue-300 border border-blue-500/30 hover:bg-blue-500/20 cursor-pointer touch-manipulation"
            >
              {tr('Driver COD', 'توصيل عهدة السائق')}
            </button>
          </div>

          {/* Table Selector & Guests Stepper (Only active if Dine In) */}
          {cart.orderType === 'dine_in' && (
            <div className="flex items-center gap-2 shrink-0">
              {/* Table Button */}
              <button
                type="button"
                onClick={onShowTablePicker}
                className={`flex items-center gap-2.5 h-11 min-h-[44px] px-4 rounded-xl border text-sm font-extrabold transition-all cursor-pointer shadow-sm touch-manipulation select-none active:scale-[0.98] ${
                  currentTable
                    ? 'bg-card border-brand/50 text-foreground hover:bg-muted'
                    : 'bg-amber-500/15 border-amber-500/50 text-amber-900 dark:text-amber-200 animate-pulse'
                }`}
              >
                <UtensilsCrossed className="h-4 w-4 text-brand" />
                <span>
                  {currentTable
                    ? `${t('tableLabel')}: ${currentTable.name}`
                    : tr('Select Table', 'اختر طاولة')}
                </span>

                {currentTable?.status === 'occupied' && (
                  <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-xs font-black bg-orange-500/20 text-orange-600 dark:text-orange-300">
                    <span className="w-1.5 h-1.5 rounded-full bg-orange-500" />
                    {tr('Occupied', 'مشغولة')}
                  </span>
                )}

                <span className="text-xs text-brand underline font-bold ms-0.5">
                  {tr('Change', 'تغيير')}
                </span>
              </button>

              {/* Guest Count Stepper */}
              <div className="flex items-center gap-1.5 bg-muted/60 px-2 py-0.5 rounded-xl border border-border h-11">
                <Users className="h-4 w-4 text-muted-foreground" />
                <button
                  type="button"
                  onClick={() => cart.setGuestCount(Math.max(1, cart.guestCount - 1))}
                  className="h-9 w-9 rounded-lg bg-card border border-border flex items-center justify-center text-sm font-bold hover:bg-muted active:scale-95 cursor-pointer touch-manipulation"
                >
                  <Minus className="h-4 w-4" />
                </button>
                <span className="text-sm font-black w-6 text-center font-mono">{cart.guestCount}</span>
                <button
                  type="button"
                  onClick={() => cart.setGuestCount(Math.min(99, cart.guestCount + 1))}
                  className="h-9 w-9 rounded-lg bg-card border border-border flex items-center justify-center text-sm font-bold hover:bg-muted active:scale-95 cursor-pointer touch-manipulation"
                >
                  <Plus className="h-4 w-4" />
                </button>
              </div>
            </div>
          )}
        </div>

        {/* 3. PHYSICAL RIGHT: Held Orders, Repeat Last Item & Clear Cart */}
        <div className="flex items-center gap-2 shrink-0">
          {hasOpenShift === false && (
            <button
              type="button"
              onClick={onOpenShift}
              className="flex items-center gap-2 h-11 min-h-[44px] px-4 rounded-xl border border-amber-500/50 bg-amber-500/10 text-amber-700 dark:text-amber-300 font-extrabold text-sm animate-pulse cursor-pointer hover:bg-amber-500/20 active:scale-[0.98] transition-all touch-manipulation"
            >
              <Lock className="h-4 w-4" />
              <span>{tr('Shift Closed - Open Shift', 'الوردية مغلقة - افتح الوردية')}</span>
            </button>
          )}

          {allHeldOrdersList.length > 0 && (
            <button
              type="button"
              onClick={() => setShowHeldModal(true)}
              className="flex items-center gap-2 h-11 min-h-[44px] px-4 rounded-xl text-sm bg-amber-500/10 text-amber-700 dark:text-amber-300 border border-amber-500/30 hover:bg-amber-500/20 font-bold active:scale-[0.98] transition-all touch-manipulation cursor-pointer"
            >
              <Clock className="h-4 w-4" />
              <span>{tr('Held Orders', 'الطلبات المعلقة')} ({allHeldOrdersList.length})</span>
            </button>
          )}

          {/* Pre-Blind Cashier Shift Close */}
          <button
            type="button"
            onClick={() => {
              setShiftCloseMode('pre_blind_cashier');
              cashSession.setCloseModalOpen(true);
            }}
            className="flex items-center gap-1.5 h-11 min-h-[44px] px-3 rounded-xl text-xs font-black bg-brand/10 text-brand border border-brand/40 hover:bg-brand/20 active:scale-[0.98] transition-all touch-manipulation cursor-pointer"
            title={tr('Cashier Pre-Blind Shift Handover', 'إغلاق وردية مبدئي أعمى للكاشير')}
          >
            <Lock className="h-4 w-4" />
            <span className="hidden sm:inline">{tr('Pre-Blind Close', 'إغلاق وردية مبدئي أعمى للكاشير')}</span>
          </button>

          {/* Full Day Close (Z-Report) */}
          <button
            type="button"
            onClick={() => {
              setShiftCloseMode('full_day_close');
              cashSession.setCloseModalOpen(true);
            }}
            className="flex items-center gap-1.5 h-11 min-h-[44px] px-3 rounded-xl text-xs font-black bg-purple-600/10 text-purple-700 dark:text-purple-300 border border-purple-500/40 hover:bg-purple-600/20 active:scale-[0.98] transition-all touch-manipulation cursor-pointer"
            title={tr('Owner/Manager Full Day Close (Z-Report)', 'إغلاق اليوم الشامل للمالك والمدير - Z-Report')}
          >
            <FileText className="h-4 w-4" />
            <span className="hidden sm:inline">{tr('Full Day Close (Z-Report)', 'إغلاق اليوم الشامل للمالك والمدير - Z-Report')}</span>
          </button>

          {/* 1-Tap Waste / Calibration Button */}
          <button
            type="button"
            onClick={() => setShowWasteModal(true)}
            className="flex items-center gap-1.5 h-11 min-h-[44px] px-3.5 rounded-xl text-sm border border-amber-500/40 text-amber-700 dark:text-amber-300 bg-amber-500/10 hover:bg-amber-500/20 font-bold active:scale-[0.98] transition-all touch-manipulation cursor-pointer"
            title={tr('Log Morning Calibration, Spoilage, or Staff Shift Meal', 'تسجيل معايرة صباحية أو هدر تالف أو وجبة موظف')}
          >
            <Trash2 className="h-4 w-4 text-amber-600 dark:text-amber-400" />
            <span className="hidden sm:inline">{tr('1-Tap Waste', 'تسجيل هدر سريع')}</span>
          </button>

          {/* 1-Tap Safe Drop / Drawer Button */}
          <button
            type="button"
            onClick={() => setShowSafeModal(true)}
            className="flex items-center gap-1.5 h-11 min-h-[44px] px-3.5 rounded-xl text-sm border border-emerald-500/40 text-emerald-700 dark:text-emerald-300 bg-emerald-500/10 hover:bg-emerald-500/20 font-bold active:scale-[0.98] transition-all touch-manipulation cursor-pointer"
            title={tr('Safe Drop or Open Drawer', 'توريد للخزنة أو فتح الدرج')}
          >
            <ArrowDownCircle className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />
            <span className="hidden sm:inline">{tr('Safe Drop', 'توريد للخزنة')}</span>
          </button>

          <button
            type="button"
            onClick={handleRepeatLast}
            disabled={cart.items.length === 0}
            className="flex items-center gap-2 h-11 min-h-[44px] px-4 rounded-xl text-sm text-brand border border-brand/30 hover:bg-brand/10 font-bold active:scale-[0.98] transition-all touch-manipulation cursor-pointer disabled:opacity-40 disabled:pointer-events-none"
          >
            <Repeat className="h-4 w-4" />
            <span className="hidden sm:inline">{tr('Repeat Last', 'تكرار آخر صنف')}</span>
          </button>

          {cart.items.length > 0 && (
            <button
              type="button"
              onClick={() => {
                cart.clearCart();
                delete tableDraftsRef.current[currentScopeKey];
              }}
              className="flex items-center gap-2 h-11 min-h-[44px] px-3.5 rounded-xl text-sm text-rose-600 hover:text-rose-700 hover:bg-rose-50 dark:hover:bg-rose-950/30 font-bold active:scale-[0.98] transition-all touch-manipulation cursor-pointer"
            >
              <Trash2 className="h-4 w-4" />
              <span className="hidden sm:inline ms-1">{tr('Clear', 'إفراغ')}</span>
            </button>
          )}
        </div>

        {/* 4. TOP-RIGHT 25% EMPTY SPACE: User requested the top-right 25% space to remain completely empty */}
        <div className="w-[25%] shrink-0 hidden md:block pointer-events-none" />
      </div>

      {/* =========================================================================
          MAIN 3-COLUMN VIEW:
          Column 1 (Left): Cart with Served Items, Pending Additions, Order Notes & 5 Bottom Buttons
          Column 2 (Center): Instant Search & Big Touch Product Grid
          Column 3 (Right): Category List with Assigned Colors & Icons
         ========================================================================= */}
      <div className="flex-1 flex overflow-hidden" dir="ltr">
        {/* =====================================================================
            1. LEFT COLUMN: Cart Panel with Served Items, New Items & Action Buttons
           ===================================================================== */}
        <div className="w-[380px] lg:w-[420px] bg-card border-r border-border shrink-0 flex flex-col overflow-hidden">
          <div className="flex-1 flex flex-col p-3 gap-2.5 overflow-hidden" dir={isArabic ? 'rtl' : 'ltr'}>
            {/* Table & Order status banner */}
            <div className="flex items-center justify-between p-2.5 rounded-xl bg-muted/40 border border-border shrink-0">
              <div className="flex items-center gap-2">
                <UtensilsCrossed className="h-4 w-4 text-brand" />
                <div>
                  <div className="text-xs font-black text-foreground">
                    {cart.orderType === 'dine_in'
                      ? (currentTable ? `${t('tableLabel')}: ${currentTable.name}` : tr('No Table Selected', 'طاولة غير محددة'))
                      : tr('Takeaway Order', 'طلب سفري')}
                  </div>
                  {activeTableOrder && (
                    <div className="text-[10px] text-muted-foreground font-mono flex items-center gap-1.5">
                      <span>#{activeTableOrder.order_number} · {activeTableOrder.status}</span>
                      {formatDailyToken(activeTableOrder.daily_token) && (
                        <span className="px-1.5 py-0.2 rounded bg-amber-500/15 text-amber-600 font-bold border border-amber-500/40">
                          {formatDailyToken(activeTableOrder.daily_token)}
                        </span>
                      )}
                    </div>
                  )}
                </div>
              </div>

              {currentTable && (
                <span className={`text-[11px] font-black px-2 py-0.5 rounded-full ${
                  servedItems.length > 0
                    ? 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300 border border-emerald-500/30'
                    : 'bg-muted text-muted-foreground'
                }`}>
                  {servedItems.length > 0
                    ? `${servedItems.length} ${tr('served', 'صنف مقدم')}`
                    : tr('New Table', 'طاولة شاغرة')}
                </span>
              )}
            </div>

            {/* Customer & Loyalty Stamp Card */}
            {cart.customer ? (
              <div className="p-2.5 rounded-xl border border-amber-500/30 bg-amber-500/10 flex flex-col gap-2 shrink-0">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2 min-w-0">
                    <div className="h-8 w-8 rounded-lg bg-amber-500/20 text-amber-600 flex items-center justify-center font-bold text-sm shrink-0">
                      ☕
                    </div>
                    <div className="min-w-0">
                      <div className="text-xs font-black text-foreground truncate flex items-center gap-1.5">
                        <span>{cart.customer.name}</span>
                        {cart.customer.phone && (
                          <span className="text-[10px] text-muted-foreground font-mono font-normal">
                            ({cart.customer.phone})
                          </span>
                        )}
                      </div>
                      <div className="flex items-center gap-1 text-[11px] font-semibold text-amber-800 dark:text-amber-200 flex-wrap">
                        <span>{tr('Stamp Card', 'بطاقة الأختام')}:</span>
                        <span className="font-mono font-black">{loyaltyStamps}/10</span>
                        <div className="flex items-center gap-0.5 ms-1">
                          {[...Array(10)].map((_, i) => (
                            <span
                              key={i}
                              className={`inline-block size-2 rounded-full ${
                                i < loyaltyStamps ? 'bg-amber-500 shadow-xs' : 'bg-muted-foreground/30'
                              }`}
                            />
                          ))}
                        </div>
                        {freeRewardsEarned > 0 && (
                          <Badge variant="default" className="ms-1.5 text-[9px] bg-amber-600 text-white font-bold h-4 px-1">
                            🎉 {freeRewardsEarned} {tr('Free', 'مجانا')}
                          </Badge>
                        )}
                        {(freeRewardsEarned > 0 || stampsCount >= 10) && (
                          <button
                            type="button"
                            onClick={handleRedeemFreeReward}
                            className="ms-1.5 px-2 py-0.5 text-[10px] bg-amber-600 hover:bg-amber-700 text-white font-bold rounded-md shadow-xs active:scale-95 transition-all cursor-pointer"
                          >
                            {tr('Redeem Free Reward', 'استبدال المكافأة المجانية')}
                          </button>
                        )}
                      </div>
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={handleClearCustomer}
                    className="p-1 rounded-md text-muted-foreground hover:text-foreground shrink-0 cursor-pointer"
                    title={tr('Remove customer', 'إزالة العميل')}
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                </div>

                {customerFavorites && customerFavorites.length > 0 && (
                  <div className="pt-1.5 border-t border-amber-500/20 flex items-center gap-1.5 flex-wrap">
                    <span className="text-[10px] font-bold text-amber-900 dark:text-amber-200">
                      {tr('Top Favorites', 'المفضلة')}:
                    </span>
                    {customerFavorites.slice(0, 3).map((fav) => (
                      <button
                        key={fav.product_id}
                        type="button"
                        onClick={() => handleQuickAddFavorite(fav)}
                        className="text-[10px] font-bold px-2 py-0.5 rounded-full bg-amber-500/20 hover:bg-amber-500/30 text-amber-900 dark:text-amber-100 border border-amber-500/30 flex items-center gap-1 cursor-pointer active:scale-95 transition-all"
                        title={`Click to add ${fav.name}`}
                      >
                        <span>⭐ {fav.name}</span>
                      </button>
                    ))}
                  </div>
                )}
              </div>
            ) : (
              <div className="relative shrink-0">
                <div className="relative">
                  <Search className="absolute start-2.5 top-1/2 -translate-y-1/2 h-3.5 w-3.5 text-muted-foreground" />
                  <input
                    type="text"
                    placeholder={tr('Customer phone or name - Loyalty Stamp', 'بحث عن العميل بالهاتف أو الاسم - بطاقة الأختام')}
                    value={customerSearchQuery}
                    onChange={(e) => setCustomerSearchQuery(e.target.value)}
                    className="w-full ps-8 pe-3 py-1.5 bg-muted/40 border border-border rounded-xl text-xs outline-none focus:ring-1 focus:ring-brand text-foreground"
                  />
                  {searchingCustomer && (
                    <div className="absolute end-2.5 top-1/2 -translate-y-1/2 text-[10px] text-muted-foreground animate-pulse">
                      ...
                    </div>
                  )}
                </div>

                {showCustomerDropdown && customerResults.length > 0 && (
                  <div className="absolute top-full start-0 end-0 mt-1 bg-popover border border-border rounded-xl shadow-lg z-50 max-h-48 overflow-y-auto divide-y divide-border text-xs">
                    {customerResults.map((c) => (
                      <button
                        key={c.id}
                        type="button"
                        onClick={() => handleSelectCustomer(c)}
                        className="w-full p-2 text-start hover:bg-muted flex items-center justify-between cursor-pointer"
                      >
                        <div>
                          <div className="font-bold text-foreground">{c.name}</div>
                          <div className="text-[10px] text-muted-foreground font-mono">{c.phone || tr('No phone', 'بدون هاتف')}</div>
                        </div>
                        <div className="text-[10px] font-mono text-brand font-bold">
                          {c.loyalty_points ?? c.wallet_balance ?? 0} {tr('pts', 'نقطة')}
                        </div>
                      </button>
                    ))}
                  </div>
                )}
              </div>
            )}

            {/* Scrollable Items Container (Served Items + New Pending Items) */}
            <div className="flex-1 overflow-y-auto space-y-3 pe-1">
              {/* SECTION A: SERVED ITEMS (Items already ordered/served on this table) */}
              {servedItems.length > 0 && (
                <div className="rounded-xl border border-emerald-500/30 bg-emerald-500/5 p-2.5 space-y-2">
                  <div className="flex items-center justify-between pb-1.5 border-b border-emerald-500/20 text-emerald-800 dark:text-emerald-200">
                    <div className="flex items-center gap-1.5 text-xs font-black">
                      <CheckCircle2 className="h-3.5 w-3.5 text-emerald-600 dark:text-emerald-400" />
                      <span>{tr('Served Items on Table', 'عناصر مقدمة للطاولة سابقاً')}</span>
                    </div>
                    <span className="text-xs font-mono font-bold">{fmtCurrency(servedSubtotal)}</span>
                  </div>

                  <div className="space-y-1.5">
                    {servedItems.map((item) => {
                      const itemTotal = Number(item.total) || Number(item.subtotal) || (Number(item.unit_price) * item.quantity);
                      return (
                        <div
                          key={item.id}
                          className="flex items-center justify-between p-2 rounded-lg bg-card/80 border border-emerald-500/20 text-xs"
                        >
                          <div className="flex-1 min-w-0 pe-2">
                            <div className="flex items-center gap-1.5">
                              <span className="px-1.5 py-0.2 rounded font-black text-[11px] bg-emerald-600 text-white font-mono shrink-0">
                                {item.quantity}×
                              </span>
                              <span className="font-bold text-foreground truncate">
                                {item.product_name}
                              </span>
                            </div>

                            {item.addons && item.addons.length > 0 && (
                              <div className="text-[10px] text-muted-foreground ps-6 truncate">
                                + {item.addons.map((a) => a.name).join(', ')}
                              </div>
                            )}

                            {item.special_instructions && (
                              <div className="text-[10px] text-amber-600 dark:text-amber-400 ps-6 italic truncate">
                                💬 {item.special_instructions}
                              </div>
                            )}
                          </div>

                          <div className="text-end shrink-0">
                            <span className="font-extrabold font-mono text-xs text-foreground">
                              {fmtCurrency(itemTotal)}
                            </span>
                            <div className="text-[9px] font-bold text-emerald-600 dark:text-emerald-400 uppercase">
                              {tr('Served', 'مقدم')}
                            </div>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}

              {loadingServedItems && (
                <div className="p-3 text-center text-xs text-muted-foreground animate-pulse">
                  {tr('Loading served table items...', 'جاري تحميل الأصناف السابقة للطاولة...')}
                </div>
              )}

              {/* SECTION B: NEW ITEMS TO ADD */}
              <div className="space-y-2">
                <div className="flex items-center justify-between text-xs font-black text-foreground px-1">
                  <span>
                    {tr('New Items in Cart', 'أصناف جديدة قيد الطلب')} ({cart.items.length})
                  </span>
                  {cart.items.length > 0 && (
                    <span className="font-mono text-brand font-bold">{fmtCurrency(cartSubtotal)}</span>
                  )}
                </div>

                {cart.items.length === 0 ? (
                  <div className="text-center py-6 px-4 border border-dashed border-border rounded-xl bg-muted/20 text-muted-foreground text-xs">
                    {tr('Cart is empty. Tap any product on the right to add it directly.', 'لا توجد أصناف جديدة مضافة. اضغط على أي صنف من القائمة لإضافته مباشرة بنقرة واحدة.')}
                  </div>
                ) : (
                  <div className="space-y-2">
                    {cart.items.map((line) => (
                      <div
                        key={line.id}
                        className="p-2.5 rounded-xl border border-border bg-card shadow-2xs space-y-1.5"
                      >
                        {/* Line Item Header: Name, Quantity & Price */}
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex-1 min-w-0">
                            <span className="font-bold text-xs text-foreground truncate block">
                              {line.product.name}
                            </span>
                            <div className="text-[11px] text-muted-foreground font-mono">
                              {fmtCurrency(line.product.price)}
                            </div>
                          </div>

                          {/* Stepper */}
                          <div className="flex items-center gap-1 shrink-0 bg-muted/60 p-0.5 rounded-lg border border-border">
                            <button
                              type="button"
                              onClick={() => cart.updateQuantity(line.id, line.quantity - 1)}
                              className="h-6 w-6 rounded-md bg-card flex items-center justify-center text-xs font-bold hover:bg-muted active:scale-95 cursor-pointer"
                            >
                              <Minus className="h-3 w-3" />
                            </button>
                            <span className="text-xs font-black w-6 text-center font-mono">
                              {line.quantity}
                            </span>
                            <button
                              type="button"
                              onClick={() => cart.updateQuantity(line.id, line.quantity + 1)}
                              className="h-6 w-6 rounded-md bg-card flex items-center justify-center text-xs font-bold hover:bg-muted active:scale-95 cursor-pointer"
                            >
                              <Plus className="h-3 w-3" />
                            </button>
                          </div>

                          {/* Total for this line */}
                          <span className="text-xs font-black font-mono text-foreground shrink-0 w-16 text-end">
                            {fmtCurrency((line.product.price + line.addons.reduce((s, a) => s + a.price, 0)) * line.quantity)}
                          </span>

                          {/* Delete Item */}
                          <button
                            type="button"
                            onClick={() => cart.removeItem(line.id)}
                            className="p-1 rounded-md text-muted-foreground hover:text-rose-600 hover:bg-rose-50 dark:hover:bg-rose-950/30 cursor-pointer shrink-0"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        </div>

                        {/* Addons summary */}
                        {line.addons.length > 0 && (
                          <div className="text-[11px] text-muted-foreground ps-1 flex flex-wrap gap-1">
                            {line.addons.map((addon) => (
                              <span key={addon.id} className="bg-muted px-1.5 py-0.5 rounded text-[10px]">
                                + {addon.name} ({fmtCurrency(addon.price)})
                              </span>
                            ))}
                          </div>
                        )}

                        {/* Special instructions / Inline Item Note */}
                        {line.special_instructions && (
                          <div className="text-[11px] text-amber-700 dark:text-amber-300 bg-amber-500/10 px-2 py-0.5 rounded-md flex items-center justify-between">
                            <span>💬 {line.special_instructions}</span>
                            <button
                              type="button"
                              onClick={() => {
                                setEditingNoteItemId(line.id);
                                setItemNoteDraft(line.special_instructions || '');
                              }}
                              className="text-[10px] text-brand underline cursor-pointer"
                            >
                              {isArabic ? 'تعديل' : 'Edit'}
                            </button>
                          </div>
                        )}

                        {/* Inline Note Editor */}
                        {editingNoteItemId === line.id ? (
                          <div className="flex items-center gap-1.5 pt-1">
                            <input
                              type="text"
                              value={itemNoteDraft}
                              onChange={(e) => setItemNoteDraft(e.target.value)}
                              placeholder={isArabic ? 'ملاحظة للصنف (بدون سكر، زيادة ثلج...)' : 'Item note...'}
                              className="flex-1 text-xs px-2 py-1 rounded border border-brand bg-background focus:outline-none"
                              autoFocus
                              onKeyDown={(e) => {
                                if (e.key === 'Enter') handleSaveItemNote(line.id);
                                if (e.key === 'Escape') setEditingNoteItemId(null);
                              }}
                            />
                            <button
                              type="button"
                              onClick={() => handleSaveItemNote(line.id)}
                              className="p-1 rounded bg-brand text-white hover:bg-brand/90 cursor-pointer"
                            >
                              <Check className="h-3.5 w-3.5" />
                            </button>
                            <button
                              type="button"
                              onClick={() => setEditingNoteItemId(null)}
                              className="p-1 rounded bg-muted text-muted-foreground hover:bg-muted/80 cursor-pointer"
                            >
                              <X className="h-3.5 w-3.5" />
                            </button>
                          </div>
                        ) : (
                          <div className="flex items-center gap-2 pt-0.5">
                            {!line.special_instructions && (
                              <button
                                type="button"
                                onClick={() => {
                                  setEditingNoteItemId(line.id);
                                  setItemNoteDraft('');
                                }}
                                className="flex items-center gap-1 text-[11px] text-muted-foreground hover:text-brand cursor-pointer"
                              >
                                <MessageSquare className="h-3 w-3" />
                                <span>{isArabic ? 'إضافة ملاحظة للصنف' : 'Add Note'}</span>
                              </button>
                            )}

                            {onEditItem && (
                              <button
                                type="button"
                                onClick={() => onEditItem(line)}
                                className="flex items-center gap-1 text-[11px] text-muted-foreground hover:text-brand ms-auto cursor-pointer"
                              >
                                <SquarePen className="h-3 w-3" />
                                <span>{isArabic ? 'تعديل الخيارات' : 'Edit Options'}</span>
                              </button>
                            )}
                          </div>
                        )}
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </div>

            {/* Whole Order Notes Textarea */}
            <div className="shrink-0 space-y-1">
              <div className="flex items-center justify-between text-[11px] text-muted-foreground font-semibold">
                <span className="flex items-center gap-1">
                  <MessageSquare className="h-3 w-3" />
                  {isArabic ? 'ملاحظات الطلب العام' : 'Order Notes'}
                </span>
                <span>{cart.orderNotes.length}/200</span>
              </div>
              <textarea
                value={cart.orderNotes}
                onChange={(e) => cart.setOrderNotes(e.target.value.slice(0, 200))}
                placeholder={isArabic ? 'اكتب ملاحظات عامة للطلب هنا...' : t('orderNotesPlaceholder')}
                rows={1}
                maxLength={200}
                className="w-full text-xs px-2.5 py-1.5 rounded-lg border border-border bg-background focus:outline-none focus:ring-1 focus:ring-brand resize-none"
              />
            </div>

            {/* Subtotal & Grand Total Display */}
            <div className="p-2.5 bg-muted/40 rounded-xl border border-border space-y-1 shrink-0">
              {servedItems.length > 0 && (
                <div className="flex items-center justify-between text-xs text-muted-foreground">
                  <span>{isArabic ? 'أصناف مقدمة سابقة:' : 'Served subtotal:'}</span>
                  <span className="font-mono font-bold">{fmtCurrency(servedSubtotal)}</span>
                </div>
              )}

              {cart.items.length > 0 && servedItems.length > 0 && (
                <div className="flex items-center justify-between text-xs text-muted-foreground">
                  <span>{isArabic ? 'أصناف جديدة مضافة:' : 'New items subtotal:'}</span>
                  <span className="font-mono font-bold">{fmtCurrency(cartSubtotal)}</span>
                </div>
              )}

              <div className="flex items-center justify-between pt-1 border-t border-border/60">
                <div>
                  <span className="text-xs text-muted-foreground font-bold">{t('total')}</span>
                  <div className="text-[10px] text-muted-foreground">
                    {servedItems.length + cart.itemCount()} {t('items')}
                  </div>
                </div>
                <span className="text-2xl font-black text-foreground font-mono">{fmtCurrency(grandTotal)}</span>
              </div>
            </div>

            {/* The 5 Bottom Action Buttons */}
            <div className="space-y-2 shrink-0 pt-0.5">
              <div className="grid grid-cols-2 gap-2">
                {/* 1. Serve Order Button */}
                <Button
                  size="default"
                  disabled={cart.items.length === 0 || submitting}
                  onClick={handleServeOrder}
                  className="h-11 bg-brand hover:bg-brand/90 text-white font-bold text-xs gap-1.5 rounded-xl shadow-2xs cursor-pointer"
                >
                  <UtensilsCrossed className="h-4 w-4" />
                  <span>{isArabic ? 'تقديم الطلب (للمطبخ)' : t('placeOrderButton')}</span>
                </Button>

                {/* 2. Hold Order Button */}
                <Button
                  variant="outline"
                  size="default"
                  disabled={cart.items.length === 0}
                  onClick={handleHold}
                  className="h-11 text-xs font-bold gap-1.5 rounded-xl border-amber-500/40 text-amber-700 dark:text-amber-300 hover:bg-amber-500/10 cursor-pointer"
                >
                  <Pause className="h-4 w-4" />
                  <span>{isArabic ? 'تعليق الطلب' : t('holdButton')}</span>
                </Button>
              </div>

              <div className="grid grid-cols-2 gap-2">
                {/* 3. Order Splitting and Moving Button */}
                <Button
                  variant="outline"
                  size="default"
                  onClick={handleSplitMove}
                  className="h-11 text-xs font-bold gap-1.5 rounded-xl border-border text-foreground hover:bg-muted cursor-pointer"
                >
                  <ArrowRightLeft className="h-4 w-4 text-muted-foreground" />
                  <span>{isArabic ? 'تقسيم / نقل' : 'Split / Move'}</span>
                </Button>

                {/* 4. Pre-checkout Receipt Print Button */}
                <Button
                  variant="outline"
                  size="default"
                  disabled={(cart.items.length === 0 && servedItems.length === 0) || printingPreliminary}
                  onClick={handlePrintPreliminary}
                  className="h-11 text-xs font-bold gap-1.5 rounded-xl border-border text-foreground hover:bg-muted cursor-pointer"
                >
                  <Printer className="h-4 w-4 text-muted-foreground" />
                  <span>{printingPreliminary ? (isArabic ? 'جاري الطباعة...' : 'Printing...') : (isArabic ? 'طباعة أولية' : t('printBill'))}</span>
                </Button>
              </div>

              {/* 5. Single Direct Checkout Button */}
              <Button
                size="lg"
                disabled={(cart.items.length === 0 && servedItems.length === 0) || checkingOut}
                onClick={handleCheckoutClick}
                className="w-full h-12 bg-emerald-600 hover:bg-emerald-700 active:bg-emerald-800 text-white font-black text-sm gap-2 rounded-xl shadow-md transition-all active:scale-[0.99] cursor-pointer"
              >
                <CreditCard className="h-5 w-5" />
                <span>
                  {checkingOut
                    ? (isArabic ? 'جاري تجهيز الحساب...' : 'Preparing Checkout...')
                    : (isArabic ? 'الدفع وإنهاء الحساب' : t('checkout'))} · {fmtCurrency(grandTotal)}
                </span>
              </Button>
            </div>
          </div>
        </div>

        {/* =====================================================================
            2. CENTER COLUMN: Instant Search & Products Grid with Guaranteed Names
           ===================================================================== */}
        <div className="flex-1 flex flex-col p-3 overflow-hidden gap-2">
          {/* Quick search input */}
          <div className="flex items-center gap-2 bg-card px-3 py-2 rounded-xl border border-border shadow-2xs shrink-0" dir={isArabic ? 'rtl' : 'ltr'}>
            <Search className="h-4 w-4 text-muted-foreground shrink-0" />
            <input
              type="text"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder={isArabic ? `بحث في الأصناف والباركود (${filteredProducts.length} صنف)...` : `Search items & barcodes (${filteredProducts.length} products)...`}
              className="flex-1 bg-transparent text-xs focus:outline-none text-foreground placeholder:text-muted-foreground"
            />
            {searchQuery && (
              <button
                type="button"
                onClick={() => setSearchQuery('')}
                className="p-1 rounded-full text-muted-foreground hover:bg-muted cursor-pointer"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            )}
          </div>

          {/* Product Big Touch Tiles Grid */}
          <div className="flex-1 overflow-y-auto grid grid-cols-2 sm:grid-cols-3 md:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5 gap-3 p-1 content-start" dir={isArabic ? 'rtl' : 'ltr'}>
            {filteredProducts.map((prod) => {
              const category = categoryMap.get(String(prod.category_id));
              const catColorKey = category?.color?.toLowerCase() || '';
              const style = CATEGORY_COLOR_MAP[catColorKey] || DEFAULT_CATEGORY_STYLE;

              const hasAddons = Boolean(
                prod.addon_groups &&
                prod.addon_groups.length > 0 &&
                prod.addon_groups.some((g) => g.is_active !== false && g.addons && g.addons.length > 0)
              );

              const prodWithImg = prod as Product & { image_url?: string; image?: string };
              const hasImg = prod.has_image || Boolean(prodWithImg.image_url) || Boolean(prodWithImg.image);
              const imgUrl = hasImg
                ? (prodWithImg.image_url || prodWithImg.image || `${api.defaults.baseURL}/products/${prod.id}/image?t=${prod.updated_at ? parseDbTimestamp(prod.updated_at).getTime() : 0}`)
                : null;

              // Check quantity in active cart
              const inCartQty = cart.items
                .filter((line) => line.product.id === prod.id)
                .reduce((sum, line) => sum + line.quantity, 0);

              return (
                <button
                  key={prod.id}
                  type="button"
                  onClick={() => handleTileClick(prod)}
                  className={`min-h-[175px] rounded-2xl border flex flex-col justify-between text-start transition-all active:scale-[0.97] shadow-2xs hover:shadow-md relative overflow-hidden bg-card ${style.border} cursor-pointer group`}
                >
                  {/* Category Accent Stripe at the top of tile */}
                  <div className={`h-1.5 w-full shrink-0 ${style.accentStripe}`} />

                  {/* In-cart count badge */}
                  {inCartQty > 0 && (
                    <div className="absolute top-2.5 end-2.5 z-10 bg-brand text-white text-[11px] font-black h-5 min-w-5 px-1.5 rounded-full flex items-center justify-center shadow-md">
                      {inCartQty}×
                    </div>
                  )}

                  {/* Product Image / Color Initial */}
                  <div className="p-2.5 pb-1 flex-1 flex flex-col">
                    <div className="relative w-full h-20 rounded-xl overflow-hidden mb-2 bg-muted shrink-0">
                      <div
                        className="absolute inset-0 flex items-center justify-center font-black text-xl text-white/95"
                        style={{ backgroundColor: nameToColor(prod.name) }}
                      >
                        {prod.name.substring(0, 2).toUpperCase()}
                      </div>
                      {imgUrl ? (
                        <img
                          src={imgUrl}
                          alt={prod.name}
                          loading="lazy"
                          decoding="async"
                          className="absolute inset-0 w-full h-full object-cover group-hover:scale-105 transition-transform duration-200"
                          onError={(e) => {
                            (e.target as HTMLElement).style.display = 'none';
                          }}
                        />
                      ) : null}
                    </div>

                    {/* ITEM NAME: Always visible, bold, high-contrast, clean 2-line clamp */}
                    <div className="font-bold text-xs sm:text-sm text-foreground leading-snug line-clamp-2 min-h-[2rem]">
                      {prod.name}
                    </div>
                  </div>

                  {/* Price & 1-Tap Add Indicator */}
                  <div className="p-2.5 pt-0 mt-auto flex items-center justify-between gap-1 border-t border-border/40 bg-muted/20">
                    <span className="font-black text-xs sm:text-sm font-mono text-foreground">
                      {fmtCurrency(prod.price)}
                    </span>

                    {hasAddons ? (
                      <span
                        className="text-[10px] font-black px-2 py-0.5 rounded-md bg-amber-500/20 text-amber-700 dark:text-amber-300"
                      >
                        + {isArabic ? 'خيارات' : 'Options'}
                      </span>
                    ) : (
                      <div className={`h-6 w-6 rounded-lg flex items-center justify-center text-white ${style.activeBg} shadow-2xs`}>
                        <Plus className="h-3.5 w-3.5 stroke-[2.5]" />
                      </div>
                    )}
                  </div>
                </button>
              );
            })}
          </div>
        </div>

        {/* =====================================================================
            3. RIGHT COLUMN: Categories Column with Assigned Colors & Icons
           ===================================================================== */}
        <div className="w-48 lg:w-56 bg-card border-l border-border flex flex-col p-2.5 gap-2 shrink-0 overflow-hidden">
          <div className="text-xs font-black text-muted-foreground uppercase px-2 py-1 tracking-wider" dir={isArabic ? 'rtl' : 'ltr'}>
            {isArabic ? 'الفئات' : 'Categories'}
          </div>

          <div className="flex-1 overflow-y-auto space-y-1.5 pe-1" dir={isArabic ? 'rtl' : 'ltr'}>
            {/* All Items Button */}
            <button
              type="button"
              onClick={() => setSelectedCatId('all')}
              className={`w-full px-3 py-2.5 rounded-xl text-xs font-black transition-all flex items-center justify-between border cursor-pointer ${
                selectedCatId === 'all'
                  ? 'bg-brand text-white border-brand shadow-sm'
                  : 'bg-card text-foreground border-border hover:bg-muted'
              }`}
            >
              <span className="flex items-center gap-1.5">
                <span>🌟</span>
                <span>{t('allCategories')}</span>
              </span>
              <span className={`text-[11px] px-1.5 py-0.5 rounded-md font-mono ${selectedCatId === 'all' ? 'bg-white/20 text-white' : 'bg-muted text-muted-foreground'}`}>
                {products.length}
              </span>
            </button>

            {/* Individual Category Buttons with Assigned Database Colors & Icons */}
            {categories.map((cat) => {
              const isSelected = String(selectedCatId) === String(cat.id);
              const count = products.filter((p) => p.is_active && String(p.category_id) === String(cat.id)).length;
              const catColorKey = cat.color?.toLowerCase() || '';
              const style = CATEGORY_COLOR_MAP[catColorKey] || DEFAULT_CATEGORY_STYLE;

              return (
                <button
                  key={cat.id}
                  type="button"
                  onClick={() => setSelectedCatId(cat.id)}
                  className={`w-full px-3 py-2.5 rounded-xl text-xs font-black transition-all flex items-center justify-between border cursor-pointer ${
                    isSelected
                      ? `${style.activeBg} ${style.activeText} border-transparent shadow-md ring-2 ring-foreground/20`
                      : `${style.bg} ${style.text} ${style.border} hover:brightness-95`
                  }`}
                >
                  <span className="flex items-center gap-1.5 truncate me-1">
                    {cat.icon && <span className="text-sm shrink-0">{cat.icon}</span>}
                    <span className="truncate">{cat.name}</span>
                  </span>
                  <span className={`text-[11px] px-1.5 py-0.5 rounded-md font-mono shrink-0 ${isSelected ? 'bg-black/20 text-white' : 'bg-black/5 dark:bg-white/10 text-inherit'}`}>
                    {count}
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      </div>

      {/* =========================================================================
          HELD ORDERS MODAL
         ========================================================================= */}
      {showHeldModal && (
        <div className="fixed inset-0 z-50 bg-black/60 backdrop-blur-xs flex items-center justify-center p-4" dir={isArabic ? 'rtl' : 'ltr'}>
          <div className="bg-card w-full max-w-lg rounded-2xl border border-border shadow-2xl p-5 flex flex-col max-h-[80vh]">
            <div className="flex items-center justify-between pb-3 border-b border-border">
              <div className="flex items-center gap-2">
                <Clock className="h-5 w-5 text-amber-500" />
                <h3 className="font-bold text-base text-foreground">
                  {isArabic ? 'الطلبات المعلقة' : 'Held Orders'} ({allHeldOrdersList.length})
                </h3>
              </div>
              <button
                type="button"
                onClick={() => setShowHeldModal(false)}
                className="p-1.5 rounded-lg text-muted-foreground hover:bg-muted cursor-pointer"
              >
                <X className="h-5 w-5" />
              </button>
            </div>

            <div className="flex-1 overflow-y-auto py-3 space-y-2.5">
              {allHeldOrdersList.length === 0 ? (
                <div className="text-center py-8 text-muted-foreground text-xs">
                  {isArabic ? 'لا توجد طلبات معلقة حالياً' : 'No held orders at the moment'}
                </div>
              ) : (
                allHeldOrdersList.map((held) => {
                  const heldTable = tables.find((t) => String(t.id) === String(held.tableId));
                  const heldTitle = heldTable?.name || (held.tableId === 'takeaway' ? (isArabic ? 'سفري' : 'Takeaway') : held.tableId);
                  const heldTotal = held.items.reduce((sum, item) => sum + (item.product.price * item.quantity), 0);

                  return (
                    <div
                      key={held.tableId}
                      className="p-3 rounded-xl border border-border bg-muted/30 flex items-center justify-between gap-3"
                    >
                      <div>
                        <div className="font-bold text-sm text-foreground flex items-center gap-2">
                          <span>{heldTitle}</span>
                          <span className="text-[11px] font-normal text-muted-foreground font-mono">
                            ({held.items.length} {t('items')})
                          </span>
                        </div>
                        <div className="text-xs font-bold text-brand font-mono mt-0.5">
                          {fmtCurrency(heldTotal)}
                        </div>
                        {held.orderNotes && (
                          <div className="text-[11px] text-muted-foreground mt-1 truncate max-w-xs">
                            💬 {held.orderNotes}
                          </div>
                        )}
                      </div>

                      <Button
                        size="sm"
                        onClick={() => handleRestoreHeldOrder(held)}
                        className="bg-brand hover:bg-brand/90 text-white font-bold text-xs gap-1.5 rounded-lg shrink-0 cursor-pointer"
                      >
                        <RotateCcw className="h-3.5 w-3.5" />
                        <span>{isArabic ? 'استرجاع الطلب' : 'Restore'}</span>
                      </Button>
                    </div>
                  );
                })
              )}
            </div>
          </div>
        </div>
      )}

      {/* 1-Tap Waste / Calibration Modal */}
      {showWasteModal && (
        <div className="fixed inset-0 z-50 bg-black/60 backdrop-blur-xs flex items-center justify-center p-4">
          <div className="bg-card border border-border rounded-2xl shadow-2xl max-w-md w-full p-6 space-y-4">
            <div className="flex items-center justify-between pb-3 border-b border-border">
              <div className="flex items-center gap-2">
                <Trash2 className="h-5 w-5 text-amber-500" />
                <h3 className="font-bold text-base text-foreground">
                  {tr('1-Tap Waste & Calibration', 'تسجيل هدر / معايرة سريعة')}
                </h3>
              </div>
              <button
                type="button"
                onClick={() => setShowWasteModal(false)}
                className="p-1 rounded-lg text-muted-foreground hover:bg-muted cursor-pointer"
              >
                <X className="h-5 w-5" />
              </button>
            </div>

            {/* Waste Type Selector */}
            <div className="grid grid-cols-3 gap-2">
              {[
                { id: 'calibration', label: tr('Morning Dial-In', 'معايرة صباحية') },
                { id: 'waste', label: tr('Spoilage / Expired', 'تالف / منتهي') },
                { id: 'staff_meal', label: tr('Staff Meal', 'وجبة موظف') },
              ].map((t) => (
                <button
                  key={t.id}
                  type="button"
                  onClick={() => setWasteType(t.id as 'calibration' | 'waste' | 'staff_meal')}
                  className={`py-2 px-1 text-xs font-bold rounded-xl border text-center transition-all cursor-pointer ${
                    wasteType === t.id
                      ? 'bg-amber-500 text-slate-950 border-amber-600 shadow-xs'
                      : 'bg-muted/40 border-border text-muted-foreground hover:bg-muted'
                  }`}
                >
                  {t.label}
                </button>
              ))}
            </div>

            {/* Product Selector */}
            <div className="space-y-1.5">
              <label className="text-xs font-bold text-foreground">
                {tr('Select Item / Recipe', 'الصنف المراد تسجيله')}
              </label>
              <select
                value={wasteItemId}
                onChange={(e) => setWasteItemId(e.target.value)}
                className="w-full p-2.5 bg-muted/30 border border-border rounded-xl text-xs font-bold text-foreground outline-none focus:ring-1 focus:ring-brand"
              >
                <option value="">-- {tr('Select Product', 'اختر صنف')} --</option>
                {products.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name} ({fmtCurrency(p.price)})
                  </option>
                ))}
              </select>
            </div>

            {/* Quantity Stepper */}
            <div className="flex items-center justify-between p-3 rounded-xl bg-muted/30 border border-border">
              <span className="text-xs font-bold text-foreground">
                {tr('Portions / Quantity', 'الكمية')}
              </span>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => setWasteQuantity(Math.max(1, wasteQuantity - 1))}
                  className="h-8 w-8 rounded-lg bg-card border border-border flex items-center justify-center font-bold text-sm cursor-pointer"
                >
                  <Minus className="h-3.5 w-3.5" />
                </button>
                <span className="font-mono font-bold text-sm w-6 text-center">{wasteQuantity}</span>
                <button
                  type="button"
                  onClick={() => setWasteQuantity(wasteQuantity + 1)}
                  className="h-8 w-8 rounded-lg bg-card border border-border flex items-center justify-center font-bold text-sm cursor-pointer"
                >
                  <Plus className="h-3.5 w-3.5" />
                </button>
              </div>
            </div>

            <Button
              onClick={handleLogWaste}
              disabled={isLoggingWaste || (!wasteItemId && products.length === 0)}
              className="w-full bg-amber-600 hover:bg-amber-700 text-white font-bold h-11 rounded-xl shadow-xs cursor-pointer"
            >
              {isLoggingWaste
                ? tr('Logging Waste...', 'جارِ التسجيل...')
                : tr('Confirm Waste Deduction', 'تأكيد الخصم من المخزون')}
            </Button>
          </div>
        </div>
      )}

      {/* 🗄️ 1-Tap Safe Drop & Drawer Modal */}
      {showSafeModal && (
        <div className="fixed inset-0 z-50 bg-black/60 backdrop-blur-xs flex items-center justify-center p-4">
          <div className="bg-card border border-border rounded-2xl shadow-2xl max-w-md w-full p-6 space-y-4 animate-in fade-in zoom-in-95">
            <div className="flex items-center justify-between pb-3 border-b border-border">
              <div className="flex items-center gap-2">
                <ArrowDownCircle className="h-5 w-5 text-emerald-600" />
                <h3 className="font-bold text-base text-foreground">
                  {tr('Safe Drop & Drawer Operations', 'عمليات الخزنة ودرج النقدية')}
                </h3>
              </div>
              <button
                type="button"
                onClick={() => setShowSafeModal(false)}
                className="p-1 rounded-lg text-muted-foreground hover:bg-muted cursor-pointer"
              >
                <X className="h-5 w-5" />
              </button>
            </div>

            {safeSuccessMsg ? (
              <div className="py-6 text-center text-emerald-600 font-bold text-base animate-in fade-in">
                ✓ {safeSuccessMsg}
              </div>
            ) : (
              <form onSubmit={handleSafeAction} className="space-y-4">
                <div className="flex rounded-xl bg-muted p-1">
                  <button
                    type="button"
                    onClick={() => setSafeTab('drop')}
                    className={`flex-1 py-1.5 text-xs font-bold rounded-lg transition-all ${
                      safeTab === 'drop' ? 'bg-card text-emerald-600 shadow-sm' : 'text-muted-foreground'
                    }`}
                  >
                    {tr('Mid-Shift Safe Drop', 'توريد للخزنة (Safe Drop)')}
                  </button>
                  <button
                    type="button"
                    onClick={() => setSafeTab('no_sale')}
                    className={`flex-1 py-1.5 text-xs font-bold rounded-lg transition-all ${
                      safeTab === 'no_sale' ? 'bg-card text-amber-600 shadow-sm' : 'text-muted-foreground'
                    }`}
                  >
                    {tr('Open Drawer (No Sale)', 'فتح الدرج بدون بيع')}
                  </button>
                </div>

                {safeTab === 'drop' ? (
                  <>
                    <div>
                      <label className="text-xs font-semibold uppercase text-muted-foreground block mb-1">
                        {tr('Transfer Amount to Safe Vault', 'المبلغ المحول إلى الخزنة')}
                      </label>
                      <input
                        type="number"
                        step="0.01"
                        min="0.01"
                        value={dropAmount}
                        onChange={(e) => setDropAmount(e.target.value)}
                        placeholder="0.00"
                        className="w-full rounded-xl border border-input bg-background px-3 py-2 text-base font-bold focus:ring-2 focus:ring-emerald-500"
                        required
                        autoFocus
                      />
                    </div>
                    <div>
                      <label className="text-xs font-semibold uppercase text-muted-foreground block mb-1">
                        {tr('Reason', 'السبب')}
                      </label>
                      <select
                        value={dropReason}
                        onChange={(e) => setDropReason(e.target.value)}
                        className="w-full rounded-xl border border-input bg-background px-3 py-2 text-sm font-medium focus:ring-2 focus:ring-emerald-500"
                      >
                        <option value="mid_shift_excess">{tr('Mid-Shift Cash Skim (Excess Cash)', 'تخفيف نقدية الدرج الزائدة')}</option>
                        <option value="high_cash_security">{tr('High Cash Security Vaulting', 'إيداع أمني لمبالغ كبيرة')}</option>
                        <option value="shift_change_handover">{tr('Shift Change Partial Drop', 'توريد جزئي قبل تبديل الوردية')}</option>
                      </select>
                    </div>
                    <div>
                      <label className="text-xs font-semibold uppercase text-muted-foreground block mb-1">
                        {tr('Notes / Envelope #', 'ملاحظات / رقم المظروف')}
                      </label>
                      <input
                        type="text"
                        placeholder={tr('e.g. Envelope #42 / Manager count', 'مثال: مظروف رقم 42 / عد المدير')}
                        value={dropNotes}
                        onChange={(e) => setDropNotes(e.target.value)}
                        className="w-full rounded-xl border border-input bg-background px-3 py-2 text-sm"
                      />
                    </div>
                  </>
                ) : (
                  <>
                    <div className="rounded-xl bg-amber-500/10 border border-amber-500/30 p-3 text-xs text-amber-700 dark:text-amber-300">
                      <ShieldAlert className="inline me-1" size={14} />
                      {tr(
                        'Audit Warning: No-sale drawer opens are recorded in cashier anti-theft logs and flagged on Z-Report.',
                        'تنبيه تدقيق: فتح الدرج بدون بيع يتم تسجيله في سجل نزاهة الكاشير ويظهر في تقرير Z.'
                      )}
                    </div>
                    <div>
                      <label className="text-xs font-semibold uppercase text-muted-foreground block mb-1">
                        {tr('Reason for Opening Drawer', 'سبب فتح الدرج')}
                      </label>
                      <input
                        type="text"
                        placeholder={tr('e.g. Making change / Routine check', 'مثال: فك فكة للعميل / جرد دوري')}
                        value={noSaleReason}
                        onChange={(e) => setNoSaleReason(e.target.value)}
                        className="w-full rounded-xl border border-input bg-background px-3 py-2 text-sm focus:ring-2 focus:ring-amber-500"
                        required
                        autoFocus
                      />
                    </div>
                  </>
                )}

                <div className="flex gap-2 pt-2">
                  <button
                    type="button"
                    onClick={() => setShowSafeModal(false)}
                    className="flex-1 rounded-xl border border-border py-2 text-sm font-medium hover:bg-muted"
                  >
                    {tr('Cancel', 'إلغاء')}
                  </button>
                  <button
                    type="submit"
                    disabled={safeSubmitting}
                    className={`flex-1 rounded-xl py-2 text-sm font-bold text-white disabled:opacity-50 ${
                      safeTab === 'drop' ? 'bg-emerald-600 hover:bg-emerald-700' : 'bg-amber-600 hover:bg-amber-700'
                    }`}
                  >
                    {safeSubmitting
                      ? tr('Processing...', 'جاري المعالجة...')
                      : safeTab === 'drop'
                        ? tr('Confirm Safe Drop', 'تأكيد التوريد للخزنة')
                        : tr('Open Drawer & Log', 'فتح الدرج وتوثيق')}
                  </button>
                </div>
              </form>
            )}
          </div>
        </div>
      )}

      {/* In-House Driver COD Settlement Modal */}
      {showDriverSettlementModal && (
        <div className="fixed inset-0 z-50 bg-black/60 backdrop-blur-xs flex items-center justify-center p-4">
          <div className="bg-card border border-border rounded-2xl shadow-2xl max-w-xl w-full p-6 space-y-4">
            <div className="flex items-center justify-between pb-3 border-b border-border">
              <div>
                <h3 className="font-bold text-base text-foreground">
                  {tr('In-House Driver COD Settlement', 'تسوية عهدة السائقين')}
                </h3>
                <p className="text-xs text-muted-foreground mt-0.5">
                  {tr('Review and reconcile pending cash held by in-house delivery drivers', 'مراجعة وتسوية مبالغ التوصيل المعلقة في عهدة السائقين')}
                </p>
              </div>
              <button
                type="button"
                onClick={() => setShowDriverSettlementModal(false)}
                className="p-1 rounded-lg text-muted-foreground hover:bg-muted cursor-pointer"
              >
                <X className="h-5 w-5" />
              </button>
            </div>

            <div className="max-h-64 overflow-y-auto space-y-2 pe-1">
              {loadingDriverSettlements ? (
                <div className="py-8 text-center text-xs text-muted-foreground animate-pulse">
                  {tr('Loading unsettled driver orders...', 'جارِ تحميل الطلبات المعلقة...')}
                </div>
              ) : driverSettlements.length === 0 ? (
                <div className="py-8 text-center text-xs text-emerald-600 font-bold">
                  ✓ {tr('All delivery orders are settled! No pending driver cash.', 'جميع طلبات التوصيل مسواة، لا توجد عهدة معلقة')}
                </div>
              ) : (
                driverSettlements.map((ord) => (
                  <div
                    key={ord.id}
                    className="p-2.5 rounded-xl border border-border bg-muted/20 flex items-center justify-between text-xs"
                  >
                    <div>
                      <div className="font-bold text-foreground flex items-center gap-1.5">
                        <span>{tr('Order #', 'طلب رقم #')}{ord.order_number || String(ord.id).slice(0, 8)}</span>
                        {formatDailyToken((ord as Order).daily_token) && (
                          <span className="px-1.5 py-0.2 rounded bg-amber-500/15 text-amber-600 text-[10px] font-mono border border-amber-500/40">
                            {formatDailyToken((ord as Order).daily_token)}
                          </span>
                        )}
                      </div>
                      <div className="text-[11px] text-muted-foreground">
                        {tr('Driver', 'السائق')}: <span className="font-semibold text-foreground">{ord.courier_name || tr('In-House Courier', 'سائق المتجر')}</span>
                        {ord.delivery_channel_name && ` • Channel: ${ord.delivery_channel_name}`}
                      </div>
                    </div>
                    <div className="text-end">
                      <div className="font-mono font-bold text-brand">{fmtCurrency(ord.total ?? ord.total_amount ?? 0)}</div>
                      <div className="text-[10px] text-muted-foreground font-mono">
                        {ord.created_at ? parseDbTimestamp(ord.created_at).toLocaleTimeString(enforceLatnLocale(locale)) : ''}
                      </div>
                    </div>
                  </div>
                ))
              )}
            </div>

            {driverSettlements.length > 0 && (
              <div className="p-3 rounded-xl bg-blue-500/10 border border-blue-500/20 flex items-center justify-between">
                <span className="text-xs font-bold text-blue-900 dark:text-blue-200">
                  {tr('Total Unsettled COD Cash', 'إجمالي المبالغ المعلقة')}
                </span>
                <span className="font-mono font-bold text-sm text-blue-700 dark:text-blue-300">
                  {fmtCurrency(driverSettlements.reduce((sum, o) => sum + (Number(o.total ?? o.total_amount ?? 0)), 0))}
                </span>
              </div>
            )}

            <div className="flex gap-2">
              <Button
                variant="outline"
                onClick={() => setShowDriverSettlementModal(false)}
                className="flex-1 rounded-xl text-xs font-bold h-10"
              >
                {tr('Close', 'إغلاق')}
              </Button>
              <Button
                onClick={handleSettleDriverCod}
                disabled={isSettlingDriver || driverSettlements.length === 0}
                className="flex-1 bg-brand hover:bg-brand/90 text-white font-bold rounded-xl text-xs h-10 cursor-pointer"
              >
                {isSettlingDriver
                  ? tr('Settling COD...', 'جارِ التسوية...')
                  : tr('Settle All Into Cash Drawer', 'تسوية وتوريد للدرج')}
              </Button>
            </div>
          </div>
        </div>
      )}

      {cashSession.closeModalOpen && (
        <ShiftCloseModal
          model={cashSession}
          mode={shiftCloseMode}
          onModeChange={setShiftCloseMode}
        />
      )}
    </div>
  );
}
