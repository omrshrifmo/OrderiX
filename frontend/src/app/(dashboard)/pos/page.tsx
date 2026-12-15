'use client';

import { useState, useEffect, useRef, useCallback } from 'react';
import api from '@/lib/api';
import { useAuthStore } from '@/store/auth';
import { useCartStore } from '@/store/cart';
import { useHeldOrdersStore } from '@/store/held-orders';
import { usePosSettingsStore } from '@/store/pos-settings';
import { useSidebar } from '@/components/ui/sidebar';
import toast from 'react-hot-toast';
import { ShoppingCart, X } from 'lucide-react';
import type { Addon, Category, Product, Table, Bill, Order, CartItem } from '@/lib/types';
import { useConfirm } from '@/hooks/use-confirm';
import {
  Drawer, DrawerContent, DrawerTrigger,
} from '@/components/ui/drawer';

import ProductGrid from '@/components/pos/ProductGrid';
import CartPanel from '@/components/pos/CartPanel';
import AddonModal from '@/components/pos/AddonModal';
import CustomerSearch from '@/components/pos/CustomerSearch';
import TablePickerModal from '@/components/pos/TablePickerModal';
import TableCheckoutModal from '@/components/pos/TableCheckoutModal';
import PaymentModal from '@/components/pos/PaymentModal';
import PrepaidCheckoutModal, { type PrepaidPayment, type PrepaidDiscount } from '@/components/pos/PrepaidCheckoutModal';
import PosTopbar from '@/components/pos/PosTopbar';
import PaymentQueueDrawer from '@/components/pos/PaymentQueueDrawer';
import { FastTouchMode } from '@/components/pos/FastTouchMode';
import { ShiftOpenModal } from '@/components/dashboard/ShiftOpenModal';
import { ShiftCloseModal } from '@/components/dashboard/ShiftCloseModal';
import { useCashSession } from '@/hooks/useCashSession';
import { tenantCan } from '@/lib/permissions';
import { CashDrawerMovementModal } from '@/components/dashboard/CashDrawerMovementModal';
import { useCashDrawerMovements } from '@/hooks/useCashDrawerMovements';
import { usePrinterStore } from '@/hooks/usePrinter';
import { showPrintWarningsToast } from '@/lib/printer/warnings-toast';
import { formatKotErrorToast, formatReceiptErrorToast } from '@/lib/printer/warnings';
import { AI_HELP_PROVIDERS, copyPrinterDiagnostic } from '@/lib/printer/ai-help';
import { useBarcodeScanner } from '@/hooks/useBarcodeScanner';
import { useTranslations, useLocale } from 'use-intl';
import { Ltr } from '@/components/layout/Ltr';
import { useFormatCurrency } from '@/hooks/useFormatCurrency';
import { useSupportTicketStatus } from '@/hooks/useSupportTicketStatus';
import { useSupportDiagnosticsPreview } from '@/hooks/useSupportDiagnosticsPreview';
import { getCurrencySymbol, getCountryByCode } from '@/lib/countries';
import { resolveScannedProduct } from '@/lib/scale-barcode';
import {
  buildAppendItemsFingerprint,
  clearAppendAttempt,
  createSafeAppendAttemptStorage,
  getOrCreateAppendAttempt,
  LEGACY_POSTPAID_ATTEMPT_STORAGE_KEY,
  getPostpaidOrderAttemptStorageKey,
  migrateLegacyAppendAttempt,
  readAppendAttempt,
  type AppendAttempt,
  type AppendAttemptStorage,
} from '@/lib/append-attempt';
import {
  PREPAID_ATTEMPT_STORAGE_KEY,
  OrderAttemptStorageError,
  classifyOrderRequestFailure,
  clearOrderAttempt,
  getPrepaidOrderAttemptStorageKey,
  persistOrderAttempt,
  readOrderAttempt,
} from '@/lib/order-attempt';

const POSTPAID_ATTEMPT_STORAGE_KEY = 'flo.postpaid.order.attempt';

interface PostpaidAttempt {
  userId: string;
  fingerprint: string;
  idempotencyKey: string;
  order?: Order;
}

interface PrepaidAttempt {
  userId: string;
  cartFingerprint: string;
  paymentFingerprint: string;
  discount: PrepaidDiscount | null;
  order?: Order;
  bill?: Bill;
  orderIdempotencyKey: string;
  billIdempotencyKey?: string;
  paymentIdempotencyKey: string;
}

/** A stored attempt missing any of these is damaged, not absent: replacing it
 * with a fresh idempotency key could duplicate an order whose response was lost. */
const isUsablePostpaidAttempt = (attempt: PostpaidAttempt): boolean =>
  typeof attempt.fingerprint === 'string' && !!attempt.idempotencyKey;

const isUsablePrepaidAttempt = (attempt: PrepaidAttempt): boolean =>
  typeof attempt.cartFingerprint === 'string'
  && typeof attempt.paymentFingerprint === 'string'
  && !!attempt.orderIdempotencyKey
  && !!attempt.paymentIdempotencyKey;

export default function POSPage() {
  const { currentTenant, user } = useAuthStore();
  const isRestaurant = (currentTenant?.business_type ?? 'restaurant') === 'restaurant';
  const cart = useCartStore();
  const heldOrders = useHeldOrdersStore();
  const { customerMandatory, autoPrintKot, autoPrintBill, billingType, tablesRequired, kotPrintingEnabled, setBillingType, setTablesRequired, setKotPrintingEnabled } = usePosSettingsStore();
  const { open: leftSidebarOpen, setOpen: setLeftSidebarOpen } = useSidebar();

  // Tablet/narrow POS: collapse the dashboard sidebar so product cards keep
  // usable width (the menu toggle in the topbar still reopens it).
  useEffect(() => {
    if (typeof window !== 'undefined' && window.innerWidth <= 1024) setLeftSidebarOpen(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const t = useTranslations('pos');
  const locale = useLocale();
  const isArabic = locale.startsWith('ar');
  const tOrders = useTranslations('orders');
  const tSettings = useTranslations('settings');
  const tSupport = useTranslations('support');
  const currencyFmt = useFormatCurrency();
  const { confirm, ConfirmDialog } = useConfirm();
  const cashDrawer = useCashDrawerMovements();
  const shift = useCashSession();
  const [shiftCloseMode, setShiftCloseMode] = useState<'pre_blind_cashier' | 'full_day_close'>('pre_blind_cashier');
  // Shift actions follow the same owner/manager/cashier group as the
  // backend route gates (backend still enforces; this only hides the entry).
  const canUseShift = tenantCan(currentTenant, 'cash.shifts.view');

  const [categories, setCategories] = useState<Category[]>([]);
  const [products, setProducts] = useState<Product[]>([]);
  const [tables, setTables] = useState<Table[]>([]);
  const [selectedCategory, setSelectedCategory] = useState<string | null>(null);
  const [search, setSearch] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [mobileCartOpen, setMobileCartOpen] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const [fastTouchMode, setFastTouchMode] = useState(false);

  // Modal state
  const [showTablePicker, setShowTablePicker] = useState(false);
  const [addonProduct, setAddonProduct] = useState<Product | null>(null);
  const [editingCartItem, setEditingCartItem] = useState<CartItem | null>(null);
  const [checkoutTable, setCheckoutTable] = useState<Table | null>(null);
  const [paymentBill, setPaymentBill] = useState<Bill | null>(null);
  const [showCustomerPrompt, setShowCustomerPrompt] = useState(false);
  const [showPaymentQueue, setShowPaymentQueue] = useState(false);
  const [showPrepaidCheckout, setShowPrepaidCheckout] = useState(false);
  const [pendingOrder, setPendingOrder] = useState<Order | null>(null);
  const [supportError, setSupportError] = useState<{ title: string; subject: string; code: string; message: string; payload: Record<string, unknown> } | null>(null);
  const [sentTicketId, setSentTicketId] = useState<string | null>(null);
  // Persistent post-sale confirmation (order number + print outcome) shown
  // until the cashier dismisses it or starts the next sale.
  const [savedConfirmation, setSavedConfirmation] = useState<{ number: string; printStatus: 'sent' | 'off' } | null>(null);
  const delivery = useSupportTicketStatus(sentTicketId);
  const diagnosticsPreview = useSupportDiagnosticsPreview(
    supportError ? String(supportError.payload.category || 'general') : null,
  );
  const activeUserId = user?.id == null ? null : String(user.id);
  const pendingScaleQuantityRef = useRef<number | null>(null);
  const prepaidAttemptRef = useRef<PrepaidAttempt | null>(null);
  const prepaidAttemptKeyRef = useRef<string | null>(null);
  const postpaidAttemptRef = useRef<PostpaidAttempt | null>(null);
  const postpaidAttemptKeyRef = useRef<string | null>(null);
  const postpaidAttemptWasLegacyRef = useRef(false);
  const addItemsAttemptRef = useRef<AppendAttempt | null>(null);
  const appendRecoveryStartedUsersRef = useRef<Set<string>>(new Set());
  const appendAttemptStorageRef = useRef<AppendAttemptStorage | null>(null);

  const getAppendAttemptStorage = (): AppendAttemptStorage => {
    if (appendAttemptStorageRef.current) return appendAttemptStorageRef.current;
    let browserStorage: AppendAttemptStorage | null = null;
    let sessionStorage: AppendAttemptStorage | null = null;
    try {
      if (typeof window !== 'undefined') browserStorage = window.localStorage;
    } catch {
      // Private/restricted renderers may throw while reading localStorage.
    }
    try {
      if (typeof window !== 'undefined') sessionStorage = window.sessionStorage;
    } catch {
      // Session storage may also be restricted.
    }
    appendAttemptStorageRef.current = createSafeAppendAttemptStorage(
      browserStorage,
      sessionStorage,
    );
    return appendAttemptStorageRef.current;
  };

  const readPostpaidAttempt = () => {
    if (typeof window === 'undefined') return null;
    const storage = getAppendAttemptStorage();
    let sharedLegacyAppendRetained = false;
    try {
      const migratedAppend = migrateLegacyAppendAttempt(storage, { userId: activeUserId || undefined });
      sharedLegacyAppendRetained = migratedAppend !== null
        && storage.getItem(LEGACY_POSTPAID_ATTEMPT_STORAGE_KEY) !== null;
    } catch {
      throw new OrderAttemptStorageError();
    }
    if (postpaidAttemptRef.current?.userId === activeUserId) return postpaidAttemptRef.current;
    postpaidAttemptRef.current = null;
    postpaidAttemptKeyRef.current = null;
    postpaidAttemptWasLegacyRef.current = false;
    if (activeUserId) {
      const userStorageKey = getPostpaidOrderAttemptStorageKey(activeUserId);
      const scoped = readOrderAttempt<PostpaidAttempt>(storage, userStorageKey, activeUserId, { isValid: isUsablePostpaidAttempt });
      if (scoped) {
        postpaidAttemptRef.current = scoped;
        postpaidAttemptKeyRef.current = userStorageKey;
        return scoped;
      }
    }
    const legacy = sharedLegacyAppendRetained
      ? null
      : readOrderAttempt<PostpaidAttempt>(storage, POSTPAID_ATTEMPT_STORAGE_KEY, activeUserId || '', {
        sharedKey: true,
        isValid: isUsablePostpaidAttempt,
      });
    if (legacy) {
      postpaidAttemptRef.current = legacy;
      postpaidAttemptKeyRef.current = POSTPAID_ATTEMPT_STORAGE_KEY;
      postpaidAttemptWasLegacyRef.current = true;
    }
    return postpaidAttemptRef.current;
  };
  /** Only advance the in-memory attempt after a verified write: keys that never
   * reached a backend must not be executed from memory either. */
  const savePostpaidAttempt = (attempt: PostpaidAttempt): boolean => {
    const previous = postpaidAttemptRef.current;
    if (!activeUserId) return false;
    const storageKey = getPostpaidOrderAttemptStorageKey(activeUserId);
    try {
      persistOrderAttempt(getAppendAttemptStorage(), storageKey, attempt);
    } catch {
      postpaidAttemptRef.current = previous;
      return false;
    }
    postpaidAttemptRef.current = attempt;
    postpaidAttemptKeyRef.current = storageKey;
    return true;
  };
  const clearPostpaidAttempt = () => {
    const completedAttempt = postpaidAttemptRef.current;
    const storageKeys = [
      postpaidAttemptKeyRef.current,
      postpaidAttemptWasLegacyRef.current ? POSTPAID_ATTEMPT_STORAGE_KEY : null,
    ];
    postpaidAttemptRef.current = null;
    postpaidAttemptKeyRef.current = null;
    postpaidAttemptWasLegacyRef.current = false;
    if (!completedAttempt) return;
    const storage = getAppendAttemptStorage();
    for (const storageKey of storageKeys) {
      // The order is already placed: report a cleanup problem without turning a
      // completed sale into a failure.
      if (storageKey && !clearOrderAttempt(storage, storageKey, completedAttempt)) {
        console.error('Failed to close the postpaid retry attempt after the order was placed');
      }
    }
  };

  const stripPrepaidDiscountPin = (attempt: PrepaidAttempt): PrepaidAttempt => {
    if (!attempt.discount || !('override_pin' in attempt.discount)) return attempt;
    const safeDiscount = { ...attempt.discount };
    delete safeDiscount.override_pin;
    return { ...attempt, discount: safeDiscount };
  };

  const readPrepaidAttempt = (): PrepaidAttempt | null => {
    if (prepaidAttemptRef.current?.userId === activeUserId) return prepaidAttemptRef.current;
    prepaidAttemptRef.current = null;
    prepaidAttemptKeyRef.current = null;
    if (typeof window === 'undefined' || !activeUserId) return null;
    const storage = getAppendAttemptStorage();
    const scopedKey = getPrepaidOrderAttemptStorageKey(activeUserId);
    const scoped = readOrderAttempt<PrepaidAttempt>(storage, scopedKey, activeUserId, { isValid: isUsablePrepaidAttempt });
    if (scoped) {
      const safeAttempt = stripPrepaidDiscountPin(scoped);
      if (safeAttempt !== scoped) {
        if (!savePrepaidAttempt(safeAttempt)) throw new OrderAttemptStorageError();
      } else {
        prepaidAttemptRef.current = safeAttempt;
        prepaidAttemptKeyRef.current = scopedKey;
      }
      return safeAttempt;
    }
    // Builds before user-scoped attempts shared one global prepaid record.
    // Adopt it only for its owner and leave a foreign record untouched: clearing
    // another cashier's pending retry is what forced fresh keys onto a request
    // that may already have committed.
    const legacy = readOrderAttempt<PrepaidAttempt>(storage, PREPAID_ATTEMPT_STORAGE_KEY, activeUserId, {
      sharedKey: true,
      isValid: isUsablePrepaidAttempt,
    });
    if (!legacy) return null;
    const migrated = stripPrepaidDiscountPin(legacy);
    if (!savePrepaidAttempt(migrated)) throw new OrderAttemptStorageError();
    clearOrderAttempt(storage, PREPAID_ATTEMPT_STORAGE_KEY, migrated);
    return migrated;
  };
  const savePrepaidAttempt = (attempt: PrepaidAttempt): boolean => {
    const previous = prepaidAttemptRef.current;
    if (!activeUserId) return false;
    const storageKey = getPrepaidOrderAttemptStorageKey(activeUserId);
    const safeAttempt = stripPrepaidDiscountPin(attempt);
    try {
      persistOrderAttempt(getAppendAttemptStorage(), storageKey, safeAttempt);
    } catch {
      prepaidAttemptRef.current = previous;
      return false;
    }
    prepaidAttemptRef.current = safeAttempt;
    prepaidAttemptKeyRef.current = storageKey;
    return true;
  };
  /** Intermediate prepaid states are persisted too: a request that runs under a
   * key the next run cannot replay can capture the same payment twice. */
  const requirePrepaidAttemptSaved = (attempt: PrepaidAttempt) => {
    if (!savePrepaidAttempt(attempt)) throw new OrderAttemptStorageError();
  };
  const clearPrepaidAttempt = () => {
    const completedAttempt = prepaidAttemptRef.current;
    const storageKey = prepaidAttemptKeyRef.current;
    prepaidAttemptRef.current = null;
    prepaidAttemptKeyRef.current = null;
    if (!completedAttempt || !storageKey) return;
    // The payment is already captured: report a cleanup problem without turning
    // a completed sale into a failure.
    if (!clearOrderAttempt(getAppendAttemptStorage(), storageKey, completedAttempt)) {
      console.error('Failed to close the prepaid retry attempt after the payment was captured');
    }
  };

  /** Records a payload-free order failure for the support-ticket flow. */
  const reportOrderFailure = (entry: { code: string; title: string; message: string; detail: string; status: number | null }) => {
    setSupportError({
      title: entry.title,
      subject: 'OrderiX order problem',
      code: entry.code,
      message: entry.message,
      payload: {
        event_code: entry.code,
        message: entry.detail,
        category: 'bug',
        diagnostics: { stage: 'order_place', http_status: entry.status, message: entry.detail },
      },
    });
    // Fire-and-forget remote diagnostics: a dismissed support prompt must still
    // leave a record. Swallow every failure so telemetry never surfaces a toast.
    void api.post('/diagnostics/event', {
      event_code: entry.code,
      severity: 'error',
      message: entry.detail,
      metadata: { detail: entry.detail, status: entry.status, stage: 'order_place' },
    }).catch(() => {});
    toast.error(entry.message);
  };

  const reportOrderStorageFailure = (title: string) => {
    const message = t('orderStorageUnavailable');
    reportOrderFailure({
      code: 'order.place.storage_unavailable',
      title,
      message,
      detail: 'New-order attempt could not be persisted before the request was sent',
      status: null,
    });
  };

  const reportOrderRequestFailure = (error: unknown, title: string) => {
    const { code, detail, status } = classifyOrderRequestFailure(error);
    reportOrderFailure({ code, title, message: title, detail, status });
  };
  const newIdempotencyKey = () => typeof globalThis.crypto?.randomUUID === 'function'
    ? globalThis.crypto.randomUUID()
    : `payment-${Date.now()}-${Math.random().toString(36).slice(2)}`;

  const currency = getCurrencySymbol(currentTenant?.currency || '', getCountryByCode(currentTenant?.country ?? '')?.locale);
  const { printBill, printKot } = usePrinterStore();
  const tFastQueue = useTranslations('fastQueue');
  const [fastQueueMode, setFastQueueMode] = useState(false);
  const [fastQueueLast, setFastQueueLast] = useState<string | null>(null);
  const billingIsPrepaid = billingType === 'prepaid';
  const shouldTakePaymentNow = billingIsPrepaid;

  const printKotIfEnabled = async (order: Order) => {
    // Master kot_printing_enabled check gates both manual and automatic prints.
    if (!kotPrintingEnabled || !autoPrintKot) return false;

    try {
      const printWarnings = await printKot(order, order.items ? { items: order.items } : undefined);
      showPrintWarningsToast(printWarnings);
      return true;
    } catch (err) {
      console.error('[POS] KOT print failed:', err);
      const msg = err instanceof Error ? err.message : 'print failed';
      const code = `print.kot.${msg.toLowerCase().includes('spool') ? 'spooler_timeout' : 'failed'}`;
      setSupportError({
        title: t('printingFailed'),
        subject: 'OrderiX printing problem',
        code,
        message: t('kotPrintFailed'),
        payload: { event_code: code, message: msg, category: 'printer', diagnostics: { order_id: order.id, stage: 'kot_print' } },
      });
      toast.error(formatKotErrorToast(msg, t('kotPrintFailed')));
    }
    return false;
  };

  useEffect(() => {
    if (typeof window === 'undefined') return;

    if (window.electronAPI?.getWindowState) {
      window.electronAPI
        .getWindowState()
        .then((state) => {
          if (state && typeof state === 'object' && 'isMaximized' in state) {
            setFullscreen(Boolean(state.isMaximized || state.isFullScreen));
          }
        })
        .catch(() => {});

      if (window.electronAPI.onWindowStateChanged) {
        return window.electronAPI.onWindowStateChanged((state) => {
          setFullscreen(Boolean(state?.isMaximized || state?.isFullScreen));
        });
      }
      return;
    }

    const syncFullscreen = () => setFullscreen(document.fullscreenElement != null);
    syncFullscreen();
    document.addEventListener('fullscreenchange', syncFullscreen);
    return () => document.removeEventListener('fullscreenchange', syncFullscreen);
  }, []);

  const toggleFullscreen = useCallback(async () => {
    if (typeof window === 'undefined') return;

    if (window.electronAPI?.windowAction) {
      try {
        await window.electronAPI.windowAction('toggle-maximize');
      } catch {
        toast.error(t('fullscreenUnavailable'));
      }
      return;
    }

    if (typeof document === 'undefined') return;
    try {
      if (document.fullscreenElement) {
        await document.exitFullscreen();
      } else {
        await document.documentElement.requestFullscreen();
      }
    } catch {
      toast.error(t('fullscreenUnavailable'));
    }
  }, [t]);

  const fetchLatestBill = async (billId: number): Promise<Bill> => {
    const { data } = await api.get(`/bills/${billId}`);
    return data.bill as Bill;
  };

  const printBillForTenant = async (bill: Bill, force = false) => {
    if (!currentTenant) return;
    if (!force && !autoPrintBill) return;

    try {
      const printWarnings = await printBill(bill, currentTenant);
      showPrintWarningsToast(printWarnings);
    } catch (err) {
      // Non-fatal: print failure should not block the checkout flow.
      const msg = err instanceof Error ? err.message : 'print failed';
      const supportMessage = msg.startsWith('Receipt not printed:')
        ? 'Receipt not printed: unsupported financial row'
        : msg;
      const code = 'print.receipt.failed';
      setSupportError({
        title: t('printingFailed'),
        subject: 'OrderiX printing problem',
        code,
        message: t('receiptPrintFailed'),
        payload: { event_code: code, message: supportMessage, category: 'printer', diagnostics: { bill_id: bill.id, stage: 'receipt_print' } },
      });
      toast.error(formatReceiptErrorToast(msg, t('receiptPrintFailed')));
    }
  };

  const refreshTables = async () => {
    if (!isRestaurant || !tablesRequired) return;
    try {
      const { data } = await api.get('/tables?active=1');
      setTables(data.tables || []);
    } catch { /* ignore */ }
  };

  // Replay persisted append attempt on reload to recover lost in-flight responses.
  useEffect(() => {
    if (!activeUserId || appendRecoveryStartedUsersRef.current.has(activeUserId)) return;

    let pendingAttempt: AppendAttempt | null = null;
    try {
      pendingAttempt = readAppendAttempt(getAppendAttemptStorage(), { userId: activeUserId });
    } catch {
      return;
    }
    if (!pendingAttempt) return;

    appendRecoveryStartedUsersRef.current.add(activeUserId);
    addItemsAttemptRef.current = pendingAttempt;
    api.post(
      `/orders/${pendingAttempt.orderId}/items`,
      {
        items: pendingAttempt.items,
        special_instructions: pendingAttempt.specialInstructions,
      },
      { headers: { 'Idempotency-Key': pendingAttempt.idempotencyKey } },
    ).then(() => {
      const storage = getAppendAttemptStorage();
      if (!clearAppendAttempt(storage, pendingAttempt!)) {
        console.error('Unable to clear append retry state');
      }
      if (addItemsAttemptRef.current?.idempotencyKey !== pendingAttempt!.idempotencyKey) return;
      addItemsAttemptRef.current = null;
      // Do not clear cart or checkout state that may have been started while
      // recovery was in flight. A reload starts empty; any current UI is newer.
      const addedCount = (pendingAttempt!.items || []).reduce<number>((sum, item) => {
        const qty = typeof item === 'object' && item !== null && 'quantity' in item
          ? Number((item as { quantity?: number | string }).quantity)
          : 1;
        return sum + (Number.isFinite(qty) && qty > 0 ? qty : 1);
      }, 0);
      try {
        toast.success(t('itemsAddedToOrder', { count: addedCount, number: pendingAttempt!.orderNumber || pendingAttempt!.orderId }));
      } catch (err) {
        console.error('Toast notification failed for itemsAddedToOrder', err);
      }
      refreshTables();
    }).catch(() => {
      toast.error(t('addItemsFailed'));
    });
  // Runs once per user session to recover persisted append state.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeUserId]);

  useEffect(() => {
    const handleNewOrder = async () => {
      if (cart.items.length === 0) {
        toast.success(tOrders('newOrder'), { icon: '🛒' });
        const input = document.getElementById('pos-search-input') as HTMLInputElement | null;
        input?.focus();
        return;
      }
      const shouldClear = await confirm(
        tOrders('cartClearConfirm'),
        {
          title: tOrders('newOrder'),
          confirmLabel: tOrders('confirmCancel'),
        },
      );
      if (shouldClear) {
        cart.clearCart();
        const input = document.getElementById('pos-search-input') as HTMLInputElement | null;
        input?.focus();
      }
    };

    window.addEventListener('orderix-menu-new-order', handleNewOrder);
    return () => window.removeEventListener('orderix-menu-new-order', handleNewOrder);
  }, [cart, confirm, tOrders]);

  useEffect(() => {
    const fetchData = async () => {
      try {
        // 1. Fetch business settings first
        const settingsRes = await api.get('/settings/business');
        const d = settingsRes.data;
        setBillingType(d.billing_type === 'prepaid' ? 'prepaid' : 'postpaid');
        const isTablesRequired = typeof d.tables_required === 'boolean' ? d.tables_required : true;
        setTablesRequired(isTablesRequired);

        api.get('/settings/kot_printing_enabled')
          .then((res) => setKotPrintingEnabled(res.data.setting?.value !== 'false'))
          .catch(() => {});

        // 2. Fetch other menu data (paginated catalog; the grid window-renders
        // the loaded set and search filters client-side with Arabic folding)
        const requests: Promise<{ data: Record<string, unknown> }>[] = [
          api.get('/categories?active=1'),
          api.get('/products?active=1&limit=500&offset=0'),
        ];
        
        if (isRestaurant && isTablesRequired) {
          requests.push(api.get('/tables?active=1'));
        }
        
        const [catRes, prodRes, tableRes] = await Promise.all(requests);
        setCategories((catRes.data.categories as Category[]) || []);
        setProducts((prodRes.data.products as Product[]) || []);
        
        if (tableRes) {
          setTables((tableRes.data.tables as Table[]) || []);
        } else {
          setTables([]);
        }

        // 3. Fetch held orders conditionally
        if (isTablesRequired) {
          await heldOrders.fetchHeldOrders();
        }
      } catch {
        toast.error(t('menuLoadFailed'));
      }
    };
    fetchData();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isRestaurant, setBillingType, setTablesRequired, setKotPrintingEnabled]);

  useEffect(() => {
    let ws: globalThis.WebSocket | null = null;
    let reconnectTimeout: NodeJS.Timeout | null = null;
    const connectWS = () => {
      try {
        const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
        const wsUrl = `${protocol}//${window.location.host}/kds`;
        ws = new WebSocket(wsUrl);
        ws.onopen = () => {
          const token = localStorage.getItem('token');
          if (token) ws?.send(JSON.stringify({ type: 'auth', token }));
        };
        ws.onmessage = (event) => {
          try {
            const data = JSON.parse(event.data);
            if (['tables_updated', 'orders_updated', 'order_updated', 'orders', 'initial_data'].includes(data.type)) {
              void refreshTables();
              void heldOrders.fetchHeldOrders();
            }
          } catch {
            // Ignore parse errors
          }
        };
        ws.onclose = () => {
          reconnectTimeout = setTimeout(connectWS, 3000);
        };
        ws.onerror = () => {
          ws?.close();
        };
      } catch {
        // WS not supported
      }
    };
    connectWS();
    return () => {
      if (reconnectTimeout) clearTimeout(reconnectTimeout);
      if (ws) ws.close();
    };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isRestaurant, tablesRequired]);

  const handleProductClick = useCallback((product: Product) => {
    if (!shift.session) {
      toast.error(isArabic ? 'يجب فتح الوردية أولاً قبل إنشاء أو تسجيل أي طلب.' : 'You must open a shift first before making any orders.');
      shift.setOpenModalOpen(true);
      return;
    }
    // Fast path: products without any required addon group go straight to
    // the cart (with a visible confirmation) instead of forcing a modal.
    const groups = product.addon_groups ?? [];
    const hasRequiredGroup = groups.some(
      (g) => Boolean(g.is_required) || (g.min_selection ?? 0) > 0,
    );
    if (!hasRequiredGroup) {
      pendingScaleQuantityRef.current = null;
      cart.addItem(product, 1);
      toast.success(t('itemAdded', { name: product.name }), { duration: 1200 });
      return;
    }
    setAddonProduct(product);
  }, [shift.session, shift.setOpenModalOpen, isArabic, cart, t]);

  const handleAddonAdd = (product: Product, quantity: number, addons: Addon[], instructions: string) => {
    const qty = pendingScaleQuantityRef.current ?? quantity;
    pendingScaleQuantityRef.current = null;
    cart.addItem(product, qty, addons, instructions);
  };

  const handleEditItemSave = (_product: Product, quantity: number, addons: Addon[], instructions: string) => {
    if (!editingCartItem) return;
    cart.updateItemDetails(editingCartItem.id, quantity, addons, instructions);
  };

  // A modal already open means the scan (if one lands) isn't meant for the
  // product grid — e.g. it could be a barcode field inside that modal.
  const anyModalOpen = showTablePicker || !!addonProduct || !!editingCartItem || !!checkoutTable
    || !!paymentBill || showCustomerPrompt || showPrepaidCheckout || cashDrawer.open
    || shift.openModalOpen || shift.closeModalOpen;

  useBarcodeScanner((code) => {
    if (!shift.session) {
      toast.error(isArabic ? 'يجب فتح الوردية أولاً قبل إنشاء أو تسجيل أي طلب.' : 'You must open a shift first before making any orders.');
      shift.setOpenModalOpen(true);
      return;
    }
    const scan = resolveScannedProduct(code, products);
    if (scan) {
      if (scan.scaleBarcode && (!scan.product.addon_groups || scan.product.addon_groups.length === 0)) {
        cart.addItem(scan.product, scan.quantity);
      } else {
        if (scan.scaleBarcode) {
          pendingScaleQuantityRef.current = scan.quantity;
        }
        handleProductClick(scan.product);
      }
    } else {
      toast.error(t('barcodeNotFound', { code }));
    }
  }, !anyModalOpen);

  const handlePlaceOrder = async () => {
    if (submitting) return; // in-flight lock: rage clicks must not double-place
    if (!shift.session) {
      toast.error(isArabic ? 'يجب فتح الوردية أولاً قبل إنشاء أو تسجيل أي طلب.' : 'You must open a shift first before making any orders.');
      shift.setOpenModalOpen(true);
      return;
    }
    if (cart.items.length === 0) {
      toast.error(t('cartEmpty'));
      return;
    }
    if (customerMandatory && !cart.customerId) {
      setShowCustomerPrompt(true);
      return;
    }
    if (isRestaurant && cart.orderType === 'dine_in' && tablesRequired && !cart.tableId) {
      setShowTablePicker(true);
      return;
    }

    // Prepaid stores collect payment before finishing the order.
    if (shouldTakePaymentNow) {
      setShowPrepaidCheckout(true);
      return;
    }

    // Postpaid store / unpaid order → place order, kitchen gets the ticket, payment collected later
    setSubmitting(true);
    try {
      let orderForKot: Order;

      if (pendingOrder) {
        // Add new items to an existing order with a durable retry key.
        const newItems = cart.items.map((item) => ({
          product_id: item.product.id,
          quantity: item.quantity,
          addons: item.addons.length > 0
            ? item.addons.map((a) => ({ id: a.id, name: a.name, price: a.price, quantity: a.quantity || 1 }))
            : null,
          special_instructions: item.special_instructions || null,
        }));
        const specialInstructions = cart.orderNotes || undefined;
        const itemFingerprint = buildAppendItemsFingerprint(pendingOrder.id, newItems, specialInstructions);
        const storage = getAppendAttemptStorage();
        const itemAttempt = getOrCreateAppendAttempt(storage, {
          userId: activeUserId || '',
          orderId: pendingOrder.id,
          fingerprint: itemFingerprint,
          createKey: newIdempotencyKey,
          items: newItems,
          specialInstructions,
          orderNumber: pendingOrder.order_number,
        });
        addItemsAttemptRef.current = itemAttempt;
        const { data } = await api.post(
          `/orders/${pendingOrder.id}/items`,
          { items: newItems, special_instructions: specialInstructions },
          { headers: { 'Idempotency-Key': itemAttempt.idempotencyKey } },
        );
        const addedCount = newItems.reduce((sum, item) => sum + (Number(item.quantity) || 1), 0);
        try {
          toast.success(t('itemsAddedToOrder', { count: addedCount, number: pendingOrder.order_number }));
        } catch (err) {
          console.error('Toast notification failed for itemsAddedToOrder', err);
        }
        const updatedOrder = data.order as Order;
        const existingItemIds = new Set((pendingOrder.items || []).map((item) => Number(item.id)));
        const appendedItems = (updatedOrder.items || []).filter((item) => !existingItemIds.has(Number(item.id)));
        orderForKot = appendedItems.length > 0 ? { ...updatedOrder, items: appendedItems } : updatedOrder;
        if (!clearAppendAttempt(storage, itemAttempt)) {
          console.error('Unable to clear append retry state');
        }
        addItemsAttemptRef.current = null;
        setPendingOrder(null);
      } else {
        const orderPayload = {
          table_id: cart.tableId,
          customer_id: cart.customerId,
          type: cart.orderType,
          guest_count: cart.guestCount,
          special_instructions: cart.orderNotes || undefined,
          online_platform: cart.orderType === 'online' ? cart.onlinePlatform || undefined : undefined,
          external_order_id: cart.orderType === 'online' ? cart.externalOrderId || undefined : undefined,
          delivery_channel_id: cart.deliveryChannelId || undefined,
          delivery_channel_name: cart.deliveryChannelName || undefined,
          aggregator_order_ref: cart.aggregatorOrderRef || undefined,
          courier_staff_id: cart.courierStaffId || undefined,
          courier_name: cart.courierName || undefined,
          scheduled_for: cart.scheduledFor ? new Date(cart.scheduledFor).toISOString() : undefined,
          items: cart.items.map((item) => ({
            product_id: item.product.id,
            quantity: item.quantity,
            addons: item.addons.length > 0
              ? item.addons.map((a) => ({ id: a.id, name: a.name, price: a.price, quantity: a.quantity || 1 }))
              : null,
            special_instructions: item.special_instructions || null,
          })),
        };
        const orderFingerprint = JSON.stringify(orderPayload);
        const priorOrderAttempt = readPostpaidAttempt();
        const orderAttempt: PostpaidAttempt = priorOrderAttempt?.userId === activeUserId && priorOrderAttempt.fingerprint === orderFingerprint
          ? priorOrderAttempt
          : { userId: activeUserId || '', fingerprint: orderFingerprint, idempotencyKey: newIdempotencyKey() };
        if (!savePostpaidAttempt(orderAttempt)) throw new OrderAttemptStorageError();
        const { data } = orderAttempt.order
          ? { data: { order: orderAttempt.order } }
          : await api.post('/orders', orderPayload, { headers: { 'Idempotency-Key': orderAttempt.idempotencyKey }, suppressErrorToast: true });
        if (!orderAttempt.order && !savePostpaidAttempt({ ...orderAttempt, order: data.order as Order })) {
          console.error('Failed to cache postpaid attempt after successful order placement');
        }
        toast.success(t('orderPlaced', { number: data.order.order_number }));
        orderForKot = data.order as Order;
        clearPostpaidAttempt();
      }

      if (cart.tableId) {
        try {
          const deleted = await heldOrders.removeHeldOrder(cart.tableId, cart.heldOrderId || undefined);
          if (!deleted) await heldOrders.fetchHeldOrders();
        } catch (heldOrderError) {
          // The order has already been placed. Do not turn a cleanup failure
          // into a failed sale or leave an unhandled promise in the console.
          console.error('Failed to clear held order after placing order', heldOrderError);
        }
      }
      const placedTableId = cart.tableId;
      cart.clearCart();
      setMobileCartOpen(false);
      await refreshTables();

      if (fastTouchMode && placedTableId) {
        cart.setTableId(placedTableId);
        cart.setOrderType('dine_in');
        try {
          const { data } = await api.get(`/tables/${placedTableId}`);
          const freshTable = data.table;
          const freshActiveOrder = freshTable?.activeOrder || freshTable?.current_order;
          if (freshActiveOrder) {
            setPendingOrder(freshActiveOrder);
          }
        } catch (err) {
          console.error('Error syncing table after placing order in fast touch:', err);
        }
      }

      const kotSent = await printKotIfEnabled(orderForKot);
      setSavedConfirmation({
        number: String(orderForKot.order_number ?? ''),
        printStatus: kotSent ? 'sent' : 'off',
      });
      if (fastQueueMode) {
        const num = (orderForKot as { order_number?: string } | null)?.order_number;
        if (num) {
          setFastQueueLast(num);
          toast.success(tFastQueue('queueNumber', { number: num }));
        }
      }
    } catch (error) {
      if (error instanceof OrderAttemptStorageError) reportOrderStorageFailure(t('placeOrderFailed'));
      else reportOrderRequestFailure(error, t('placeOrderFailed'));
    } finally {
      setSubmitting(false);
    }
  };

  // Handle prepaid checkout - place order and pay in one step
  const handlePrepaidCheckout = async (payments: PrepaidPayment[], walletAmount: number, discount: PrepaidDiscount | null) => {
    if (!shift.session) {
      toast.error(isArabic ? 'يجب فتح الوردية أولاً قبل إنشاء أو تسجيل أي طلب.' : 'You must open a shift first before making any orders.');
      shift.setOpenModalOpen(true);
      return;
    }
    const isPrepaidCheckout = shouldTakePaymentNow;
    setShowPrepaidCheckout(false);
    setSubmitting(true);
    const orderItems = cart.items.map((item) => ({
      product_id: item.product.id,
      quantity: item.quantity,
      addons: item.addons.length > 0
        ? item.addons.map((a) => ({ id: a.id, name: a.name, price: a.price, quantity: a.quantity || 1 }))
        : null,
      special_instructions: item.special_instructions || null,
    }));
    const paymentLines = payments
      .filter((p) => p.amount > 0)
      .map((p) => ({
        method: p.method,
        ...(p.payment_method_id !== undefined ? { payment_method_id: p.payment_method_id } : {}),
        ...(p.method_id !== undefined ? { method_id: p.method_id } : {}),
        ...(p.method_name ? { method_name: p.method_name } : {}),
        amount: p.amount,
        ...(p.tendered !== undefined ? { tendered: p.tendered } : {}),
        ...(p.change !== undefined ? { change: p.change } : {}),
      }));
    if (walletAmount > 0) paymentLines.push({ method: 'wallet', method_name: 'wallet', amount: walletAmount });
    const paymentFingerprint = JSON.stringify({ payments: paymentLines, customer_id: cart.customerId });
    const cartFingerprint = JSON.stringify({
      table_id: cart.tableId,
      customer_id: cart.customerId,
      type: cart.orderType,
      guest_count: cart.guestCount,
      special_instructions: cart.orderNotes,
      online_platform: cart.orderType === 'online' ? cart.onlinePlatform : undefined,
      external_order_id: cart.orderType === 'online' ? cart.externalOrderId : undefined,
      delivery_channel_id: cart.deliveryChannelId || undefined,
      delivery_channel_name: cart.deliveryChannelName || undefined,
      aggregator_order_ref: cart.aggregatorOrderRef || undefined,
      courier_staff_id: cart.courierStaffId || undefined,
      courier_name: cart.courierName || undefined,
      items: orderItems,
    });
    let storedAttempt: PrepaidAttempt | null;
    try {
      storedAttempt = readPrepaidAttempt();
    } catch (error) {
      // An unreadable attempt cannot be safely replaced with a fresh key.
      if (!(error instanceof OrderAttemptStorageError)) throw error;
      reportOrderStorageFailure(t('processOrderFailed'));
      setSubmitting(false);
      return;
    }
    const existingAttempt = storedAttempt && storedAttempt.userId === activeUserId && storedAttempt.cartFingerprint === cartFingerprint
      && storedAttempt.orderIdempotencyKey && storedAttempt.paymentIdempotencyKey
      ? storedAttempt
      : null;
    const currentDiscount = discount && discount.value > 0 ? discount : null;
    const discountFingerprint = (value: PrepaidDiscount | null | undefined) => JSON.stringify(
      value ? { type: value.type, value: value.value, reason: value.reason } : null,
    );
    const discountChanged = !!existingAttempt
      && discountFingerprint(existingAttempt.discount) !== discountFingerprint(currentDiscount);
    const retryDiscount = currentDiscount;
    let attempt: PrepaidAttempt = existingAttempt
      ? {
        ...existingAttempt,
        discount: retryDiscount,
        bill: discountChanged ? undefined : existingAttempt.bill,
        paymentFingerprint,
        billIdempotencyKey: discountChanged ? newIdempotencyKey() : (existingAttempt.billIdempotencyKey || newIdempotencyKey()),
        paymentIdempotencyKey: existingAttempt.paymentFingerprint === paymentFingerprint && !discountChanged
          ? existingAttempt.paymentIdempotencyKey
          : newIdempotencyKey(),
      }
      : {
        userId: activeUserId || '',
        cartFingerprint,
        paymentFingerprint,
        discount: discount && discount.value > 0 ? discount : null,
        orderIdempotencyKey: newIdempotencyKey(),
        billIdempotencyKey: newIdempotencyKey(),
        paymentIdempotencyKey: newIdempotencyKey(),
      };
    // A lost payment response wins over a later UI edit: an already-settled or
    // unreadable bill must replay the original request. Resolving that before
    // the attempt is stored keeps the persisted keys identical to the keys the
    // request carries, even when a later write fails.
    let paymentMustBeReplayed = false;
    if (existingAttempt?.bill && discountChanged) {
      try {
        const { data: currentBillData } = await api.get(`/bills/${existingAttempt.bill.id}`);
        paymentMustBeReplayed = currentBillData.bill?.payment_status === 'paid';
      } catch {
        paymentMustBeReplayed = true;
      }
    }
    if (paymentMustBeReplayed && existingAttempt) {
      attempt = {
        ...attempt,
        discount: existingAttempt.discount,
        bill: existingAttempt.bill,
        paymentFingerprint: existingAttempt.paymentFingerprint,
        billIdempotencyKey: existingAttempt.billIdempotencyKey,
        paymentIdempotencyKey: existingAttempt.paymentIdempotencyKey,
      };
    }
    // Persist the keys before the first order mutation. The server replays the
    // order response if this renderer loses the response or restarts.
    if (!savePrepaidAttempt(attempt)) {
      reportOrderStorageFailure(t('processOrderFailed'));
      setSubmitting(false);
      return;
    }
    let orderData: { order: Order };
    let billData: { bill: Bill };
    try {
      if (attempt.order) {
        orderData = { order: attempt.order };
      } else {
        const { data } = await api.post('/orders', {
          table_id: cart.tableId,
          customer_id: cart.customerId,
          type: cart.orderType,
          guest_count: cart.guestCount,
          special_instructions: cart.orderNotes || undefined,
          online_platform: cart.orderType === 'online' ? cart.onlinePlatform || undefined : undefined,
          external_order_id: cart.orderType === 'online' ? cart.externalOrderId || undefined : undefined,
          delivery_channel_id: cart.deliveryChannelId || undefined,
          delivery_channel_name: cart.deliveryChannelName || undefined,
          aggregator_order_ref: cart.aggregatorOrderRef || undefined,
          courier_staff_id: cart.courierStaffId || undefined,
          courier_name: cart.courierName || undefined,
          items: orderItems,
        }, { headers: { 'Idempotency-Key': attempt.orderIdempotencyKey }, suppressErrorToast: true });
        orderData = data;
        requirePrepaidAttemptSaved({ ...attempt, order: data.order });
      }
      const orderId = orderData.order.id;

      // Apply discount before bill generation so bill totals reflect discounted net amounts.
      const effectiveDiscount = attempt.discount;
      const discountForRequest = effectiveDiscount && currentDiscount
        && discountFingerprint(effectiveDiscount) === discountFingerprint(currentDiscount)
        ? { ...effectiveDiscount, override_pin: currentDiscount.override_pin }
        : effectiveDiscount;
      let discountAlreadyApplied = false;
      if (!attempt.bill && (discountChanged || (effectiveDiscount && effectiveDiscount.value > 0)) && attempt.order) {
        try {
          const { data: currentOrderData } = await api.get(`/orders/${orderId}`);
          const serverDiscount = currentOrderData.order?.discount_type && Number(currentOrderData.order.discount_value) > 0
            ? {
              type: currentOrderData.order.discount_type,
              value: Number(currentOrderData.order.discount_value),
              reason: currentOrderData.order.discount_reason || undefined,
            }
            : null;
          discountAlreadyApplied = discountFingerprint(serverDiscount) === discountFingerprint(effectiveDiscount);
        } catch {
          // If the order cannot be read, retain the safe retry behavior below;
          // an approval PIN may be required to reapply an uncertain discount.
        }
      }
      if (!attempt.bill && !discountAlreadyApplied && (discountChanged || (effectiveDiscount && effectiveDiscount.value > 0))) {
        await api.patch(`/orders/${orderId}/discount`, {
          discount_type: discountForRequest?.type || 'percentage',
          discount_value: discountForRequest?.value || 0,
          discount_reason: discountForRequest?.reason,
          override_pin: discountForRequest?.override_pin,
        });
      }

      if (attempt.bill) {
        billData = { bill: attempt.bill };
      } else {
        const billKey = attempt.billIdempotencyKey || attempt.orderIdempotencyKey;
        const { data: generatedBill } = await api.post(
          '/bills/generate',
          { order_id: orderId },
          { headers: { 'Idempotency-Key': billKey } }
        );
        billData = generatedBill;
        requirePrepaidAttemptSaved({ ...attempt, order: orderData.order, bill: generatedBill.bill });
      }

      // Record every split in one atomic request. The persisted bill/key pair
      // makes a lost response safe to retry without creating a second order.
      const paymentResponse = await api.post(
        `/bills/${billData.bill.id}/payments`,
        { payments: paymentLines, customer_id: billData.bill.customer_id ?? orderData.order.customer_id ?? null },
        { headers: { 'Idempotency-Key': attempt.paymentIdempotencyKey } },
      );
      const paidBill: Bill = paymentResponse.data?.bill || billData.bill;
      const pointsEarned = paymentResponse.data?.loyaltyPointsEarned > 0
        ? paymentResponse.data.loyaltyPointsEarned
        : 0;

      if (paidBill.payment_status !== 'paid') {
        toast.error(t('paymentIncomplete', {
          amount: currencyFmt(Number(paidBill.balance) || 0),
        }));
        return;
      }

      const successMsg = pointsEarned > 0
        ? t('orderPaidWithPoints', { number: orderData.order.order_number, points: pointsEarned })
        : t('orderPaid', { number: orderData.order.order_number });
      toast.success(successMsg);
      if (cart.tableId) {
        try {
          const deleted = await heldOrders.removeHeldOrder(cart.tableId, cart.heldOrderId || undefined);
          if (!deleted) await heldOrders.fetchHeldOrders();
        } catch (heldOrderError) {
          // The payment is complete; clearing the held-order record is cleanup.
          console.error('Failed to clear held order after payment', heldOrderError);
        }
      }
      cart.clearCart();
      clearPrepaidAttempt();
      setMobileCartOpen(false);
      await refreshTables();

      const kotSent = await printKotIfEnabled(orderData.order);
      setSavedConfirmation({
        number: String(orderData.order.order_number ?? ''),
        printStatus: kotSent ? 'sent' : 'off',
      });

      await printBillForTenant(paidBill, isPrepaidCheckout);
    } catch (error) {
      if (error instanceof OrderAttemptStorageError) reportOrderStorageFailure(t('processOrderFailed'));
      else reportOrderRequestFailure(error, t('processOrderFailed'));
    } finally {
      setSubmitting(false);
    }
  };


  const handleSelectAvailableTable = (tableId: string, customer?: { id: string; name: string; phone: string } | null) => {
    const cartCustomerWasInherited = cart.customerSource === 'reservation';

    cart.setTableId(tableId);
    if (customer && (!cart.customerId || cartCustomerWasInherited)) {
      cart.setReservationCustomer({ ...customer, email: null, visits_count: 0, total_spent: 0, last_visit_at: null, country_code: '' });
    } else if (!customer && cartCustomerWasInherited) {
      cart.setCustomer(null);
    }
    setShowTablePicker(false);
  };

  const handleSelectOccupiedTable = async (table: Table) => {
    const activeOrder = table.current_order || table.activeOrder || null;
    const activeCustomerId = activeOrder?.customer_id;
    const activeCustomerName = activeOrder?.customer?.name || t('anotherCustomer');

    if (
      cart.customerId != null &&
      activeCustomerId != null &&
      String(cart.customerId) !== String(activeCustomerId)
    ) {
      const shouldProceed = await confirm(
        t('customerMismatchWarning', { customer: activeCustomerName }),
        {
          title: t('customerMismatchTitle'),
          confirmLabel: t('proceedAnyway'),
        },
      );

      if (!shouldProceed) return;
    }

    setShowTablePicker(false);
    if (fastTouchMode) {
      if (activeOrder) {
        handleAddItemsToOrder(table, activeOrder);
      } else {
        cart.setTableId(table.id);
        cart.setOrderType('dine_in');
      }
      return;
    }
    setCheckoutTable(table);
  };

  const handleSelectHeldTable = async (tableId: string) => {
    try {
      const held = await heldOrders.restoreOrder(tableId);
      if (held) {
        cart.loadItems(held.items, tableId, held.customerId, held.guestCount, held.orderNotes, held.id);
        cart.setOrderType('dine_in');
      } else {
        await heldOrders.fetchHeldOrders();
        toast.error(t('loadOrderFailed'));
      }
    } catch {
      toast.error(t('loadOrderFailed'));
    } finally {
      setShowTablePicker(false);
      await refreshTables();
    }
  };

  const handleHoldTable = async (tableId: string) => {
    if (cart.items.length === 0) {
      toast.error(t('cartEmpty'));
      return;
    }
    const tableName = tables.find((t) => t.id === tableId)?.name || tableId;
    try {
      await heldOrders.holdOrder(tableId, cart.items, cart.customerId, cart.guestCount, cart.orderNotes);
      cart.clearCart();
      setShowTablePicker(false);
      toast.success(t('orderHeld', { tableName }));
      await refreshTables();
    } catch {
      toast.error(t('holdOrderFailed'));
    }
  };

  const handleAddItemsToOrder = (table: Table, order: Order) => {
    setCheckoutTable(null);
    cart.setTableId(table.id);
    cart.setOrderType('dine_in');
    cart.setGuestCount(order.guest_count || 1);
    cart.setOrderNotes(order.special_instructions || '');
    setPendingOrder(order);
    toast(`${t('addingItemsToOrder', { number: order.order_number })} ${t('placeOrderReady')}`, { icon: 'ℹ️' });
  };

  // Add cart items directly to existing order
  const handleAddCartToOrder = async (table: Table, order: Order) => {
    if (cart.items.length === 0) {
      toast.error(t('cartEmpty'));
      return;
    }
    setSubmitting(true);
    try {
      const items = cart.items.map((item) => ({
        product_id: item.product.id,
        quantity: item.quantity,
        addons: item.addons.length > 0
          ? item.addons.map((a) => ({ id: a.id, name: a.name, price: a.price, quantity: a.quantity || 1 }))
          : null,
        special_instructions: item.special_instructions || null,
      }));
      const specialInstructions = order.special_instructions || undefined;
      const fingerprint = buildAppendItemsFingerprint(order.id, items, specialInstructions);
      const storage = getAppendAttemptStorage();
      const itemAttempt = getOrCreateAppendAttempt(storage, {
        userId: activeUserId || '',
        orderId: order.id,
        fingerprint,
        createKey: newIdempotencyKey,
        items,
        specialInstructions,
        orderNumber: order.order_number,
      });
      addItemsAttemptRef.current = itemAttempt;
      const { data } = await api.post(`/orders/${order.id}/items`, {
        items,
        special_instructions: specialInstructions,
      }, { headers: { 'Idempotency-Key': itemAttempt.idempotencyKey } });
      // A resolved response is the confirmation boundary. Keep the durable
      // attempt through all network errors so a lost response can replay it.
      if (!clearAppendAttempt(storage, itemAttempt)) {
        console.error('Unable to clear append retry state');
      }
      addItemsAttemptRef.current = null;
      const addedCount = items.reduce((sum, item) => sum + (Number(item.quantity) || 1), 0);
      try {
        toast.success(t('itemsAddedToOrder', { count: addedCount, number: order.order_number }));
      } catch (err) {
        console.error('Toast notification failed for itemsAddedToOrder', err);
      }
      const updatedOrder = data.order as Order;
      const existingItemIds = new Set((order.items || []).map((item) => Number(item.id)));
      const appendedItems = (updatedOrder.items || []).filter((item) => !existingItemIds.has(Number(item.id)));
      await printKotIfEnabled(appendedItems.length > 0 ? { ...updatedOrder, items: appendedItems } : updatedOrder);
      cart.clearCart();
      setCheckoutTable(null);
      refreshTables();
    } catch {
      toast.error(t('addItemsFailed'));
    } finally {
      setSubmitting(false);
    }
  };

  const handlePaymentComplete = async () => {
    const bill = paymentBill; // capture before clearing state
    setPaymentBill(null);
    setCheckoutTable(null);
    refreshTables();

    if (bill) {
      setSavedConfirmation({
        number: String((bill as { bill_number?: string }).bill_number ?? (bill as { order_number?: string }).order_number ?? ''),
        printStatus: 'off',
      });
      try {
        await printBillForTenant(await fetchLatestBill(bill.id));
      } catch {
        toast.error(t('receiptPrintFailed'));
      }
    }
  };

  const cartPanelProps = {
    tables,
    currency,
    submitting,
    onPlaceOrder: handlePlaceOrder,
    onShowTablePicker: () => setShowTablePicker(true),
    onEditItem: setEditingCartItem,
    existingOrder: pendingOrder,
  };

  const itemCount = cart.itemCount();

  useEffect(() => {
    const savedAccent = typeof window !== 'undefined' ? localStorage.getItem('orderix_accent') : null;
    if (savedAccent) {
      document.documentElement.dataset.accent = savedAccent;
    }
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Enter') return;
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;
      if (
        addonProduct ||
        editingCartItem ||
        checkoutTable ||
        paymentBill ||
        showPrepaidCheckout ||
        showTablePicker ||
        showCustomerPrompt ||
        showPaymentQueue ||
        submitting
      ) {
        return;
      }
      if (cart.items.length > 0) {
        e.preventDefault();
        setShowPrepaidCheckout(true);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    addonProduct,
    editingCartItem,
    checkoutTable,
    paymentBill,
    showPrepaidCheckout,
    showTablePicker,
    showCustomerPrompt,
    showPaymentQueue,
    submitting,
    cart.items.length,
  ]);

  return (
    <>
      {supportError && (
        <div className="fixed bottom-4 start-4 z-50 w-[min(28rem,calc(100vw-2rem))] rounded-xl border border-red-200 bg-card p-4 shadow-xl">
          {sentTicketId ? (
            <>
              <p className="font-semibold text-red-800">{tSupport('requestQueued')}</p>
              {delivery.status === 'delivered' && delivery.supportCode ? (
                <>
                  <p className="mt-1 text-sm font-semibold text-foreground">{tSupport('supportCode')}: <Ltr as="span" className="font-mono">{delivery.supportCode}</Ltr></p>
                  <p className="mt-0.5 text-xs text-muted-foreground">{tSupport('supportCodeHint')}</p>
                </>
              ) : (
                <p className="mt-1 text-xs text-muted-foreground">
                  {delivery.status === 'failed' ? tSupport('stillQueuedLocally') : tSupport('confirmingDelivery')}
                </p>
              )}
              <div className="mt-3">
                <button className="rounded border px-3 py-2 text-sm" onClick={() => { setSupportError(null); setSentTicketId(null); }}>{tSupport('dismiss')}</button>
              </div>
            </>
          ) : (
            <>
              <p className="font-semibold text-red-800">{supportError.title}</p>
              <p className="mt-1 text-sm text-muted-foreground">{supportError.message}</p>
              {typeof supportError.payload.diagnostics === 'object' && supportError.payload.diagnostics && 'message' in (supportError.payload.diagnostics as Record<string, unknown>) ? (
                <p className="mt-1 text-xs text-muted-foreground">{String((supportError.payload.diagnostics as Record<string, unknown>).message)}</p>
              ) : null}
              <details className="mt-2 text-xs text-muted-foreground">
                <summary className="cursor-pointer">{tSupport('showPayload')}</summary>
                <Ltr as="pre" className="mt-2 max-h-32 overflow-auto rounded bg-muted p-2">{JSON.stringify(
                  diagnosticsPreview
                    ? { ...supportError.payload, diagnostics: { ...(supportError.payload.diagnostics as Record<string, unknown> | undefined), ...diagnosticsPreview } }
                    : supportError.payload,
                  null, 2,
                )}</Ltr>
              </details>
              <div className="mt-3 flex flex-wrap gap-2">
                <button
                  className="rounded bg-brand px-3 py-2 text-sm font-medium text-white"
                  onClick={async () => {
                    const clientTicketId = crypto.randomUUID();
                    try {
                      await api.post('/support-ticket', {
                        ...supportError.payload,
                        subject: supportError.subject,
                        correlation_id: crypto.randomUUID(),
                        client_ticket_id: clientTicketId,
                      });
                      toast.success(tSupport('queued'));
                      setSentTicketId(clientTicketId);
                    } catch {
                      toast.error(t('supportRequestQueueFailed'));
                    }
                  }}
                >{tSupport('getHelp')}</button>
                {AI_HELP_PROVIDERS.map((provider) => (
                  <button
                    key={provider.id}
                    className="rounded border px-3 py-2 text-sm"
                    onClick={() => {
                      window.open(provider.url, '_blank', 'noopener,noreferrer');
                      void (async () => {
                        const diagnosticsMessage = typeof supportError.payload.message === 'string'
                          ? supportError.payload.message
                          : undefined;
                        const copied = await copyPrinterDiagnostic(supportError.message, diagnosticsMessage);
                        toast(copied ? tSupport('askAiCopied', { provider: provider.label }) : tSupport('askAiCopyFailed', { provider: provider.label }), { icon: copied ? '📋' : 'ℹ️' });
                      })();
                    }}
                  >{tSupport('askAi')} · {provider.label}</button>
                ))}
                <button className="rounded border px-3 py-2 text-sm" onClick={() => setSupportError(null)}>{tSupport('dismiss')}</button>
              </div>
            </>
          )}
        </div>
      )}
      <PosTopbar
        tables={tables}
        onShowTablePicker={() => setShowTablePicker(true)}
        onShowCashMovement={cashDrawer.openModal}
        onShowPaymentQueue={() => setShowPaymentQueue(true)}
        // Re-fetch on entry: the mount snapshot can be hours stale on a
        // multi-terminal POS (backend still guards stale operations). On a
        // load failure offer nothing — unknown state is not "no shift".
        onShowShift={async () => {
          const result = await shift.refresh();
          if (result.status !== 'ok') return;
          if (result.error) {
            toast.error(result.error || shift.shiftLoadFailedMessage);
            return;
          }
          if (result.session) {
            setShiftCloseMode('pre_blind_cashier');
            shift.setCloseModalOpen(true);
          } else {
            shift.setOpenModalOpen(true);
          }
        }}
        onShowFullDayClose={async () => {
          const result = await shift.refresh();
          if (result.status !== 'ok') return;
          setShiftCloseMode('full_day_close');
          shift.setCloseModalOpen(true);
        }}
        shiftHasOpenSession={!!shift.session}
        shiftOpenedByName={shift.session?.opened_by_name}
        shiftFloatFormatted={shift.session ? shift.fmt(shift.session.opening_float_cents / 100) : undefined}
        shiftLoading={shift.loading}
        shiftError={shift.error}
        canUseShift={canUseShift}
        fullscreen={fullscreen}
        onToggleFullscreen={toggleFullscreen}
        onToggleFastTouch={() => setFastTouchMode(true)}
      />

      {savedConfirmation && (
        <div
          data-testid="pos-saved-confirmation"
          role="status"
          className="mx-3 mt-2 flex items-center justify-between gap-3 rounded-xl border border-quantum-green/40 bg-quantum-green/10 px-4 py-2.5 text-sm"
        >
          <span className="font-semibold text-foreground">
            {t('orderSaved', { number: savedConfirmation.number })}
            {savedConfirmation.printStatus === 'sent' && (
              <span className="ms-2 font-normal text-muted-foreground">{t('printSentToKitchen')}</span>
            )}
          </span>
          <button
            type="button"
            onClick={() => setSavedConfirmation(null)}
            aria-label={t('close')}
            className="touch-target shrink-0 rounded-full text-muted-foreground hover:text-foreground"
          >
            <X size={16} />
          </button>
        </div>
      )}

      {fastTouchMode && (
        <FastTouchMode
          categories={categories}
          products={products}
          tables={tables}
          currency={currency}
          submitting={submitting}
          hasOpenShift={!!shift.session}
          onOpenShift={() => shift.setOpenModalOpen(true)}
          onExit={() => setFastTouchMode(false)}
          onProductClick={handleProductClick}
          onPlaceOrder={handlePlaceOrder}
          onShowTablePicker={() => setShowTablePicker(true)}
          onShowSplitMove={(table) => {
            if (table) {
              setCheckoutTable(table);
            } else {
              setShowTablePicker(true);
            }
          }}
          onTableCheckout={(table) => setCheckoutTable(table)}
          pendingOrder={pendingOrder}
          onEditItem={setEditingCartItem}
          onCheckout={() => setShowPrepaidCheckout(true)}
        />
      )}

      {/* Main content area — 3-column checkout workspace on desktop */}
      <div className="flex flex-1 min-h-0 overflow-hidden p-4 gap-4">
        {/* Column 1: Category & Accent Theme Rail (desktop) */}
        <aside className="hidden lg:flex lg:w-48 lg:shrink-0 h-full flex-col rounded-xl border bg-card p-3 gap-3 overflow-y-auto">
          <div className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
            {t('allCategories')}
          </div>
          <div className="flex flex-col gap-2 flex-1 overflow-y-auto">
            <button
              type="button"
              onClick={() => setSelectedCategory('all')}
              className={`w-full text-start px-2.5 py-2 min-h-11 inline-flex items-center rounded-lg text-sm font-medium transition ${
                selectedCategory === 'all' ? 'bg-brand text-white' : 'hover:bg-muted text-foreground'
              }`}
            >
              {t('allCategories')}
            </button>
            {categories.map((cat) => (
              <button
                key={cat.id}
                type="button"
                onClick={() => setSelectedCategory(cat.id)}
                className={`w-full text-start px-2.5 py-2 min-h-11 inline-flex items-center rounded-lg text-sm font-medium truncate transition ${
                  selectedCategory === cat.id ? 'bg-brand text-white' : 'hover:bg-muted text-foreground'
                }`}
              >
                {cat.name}
              </button>
            ))}
          </div>
        </aside>

        {/* Column 2: Product Grid — full width on mobile, flex-1 on desktop */}
        <div className="flex-1 min-w-0 h-full flex flex-col">
          <ProductGrid
            categories={categories}
            products={products}
            selectedCategory={selectedCategory}
            setSelectedCategory={setSelectedCategory}
            search={search}
            setSearch={setSearch}
            currency={currency}
            onProductClick={handleProductClick}
            sidebarOpen={leftSidebarOpen}
          />
        </div>

        {/* Column 3: Desktop Cart — always open at lg+, drawer below */}
        <div className="hidden lg:flex lg:w-80 lg:shrink-0 h-full">
          <CartPanel {...cartPanelProps} />
        </div>
      </div>

      {/* Mobile: Floating Cart Button + Bottom Sheet — outside flex container */}
      <Drawer open={mobileCartOpen} onOpenChange={setMobileCartOpen}>
        <DrawerTrigger asChild>
          <button className="touch-target fixed bottom-5 end-5 z-40 w-14 h-14 bg-brand text-white rounded-full shadow-lg hover:bg-brand-hover active:bg-brand-hover transition-colors lg:hidden" aria-label={t('cart')}>
            <ShoppingCart size={22} />
            {itemCount > 0 && (
              <span className="absolute -top-0.5 -end-0.5 bg-red-500 text-white text-xs w-5 h-5 rounded-full flex items-center justify-center font-bold">
                {itemCount}
              </span>
            )}
          </button>
        </DrawerTrigger>
        <DrawerContent className="max-h-[92dvh] md:max-h-[88dvh]">
          <div className="overflow-y-auto max-h-[86dvh] md:max-h-[82dvh] px-3 pb-3">
            <CartPanel {...cartPanelProps} variant="drawer" />
          </div>
        </DrawerContent>
      </Drawer>

      {/* Modals */}
      <CashDrawerMovementModal model={cashDrawer} />
      <ShiftOpenModal model={shift} />
      <ShiftCloseModal model={shift} mode={shiftCloseMode} onModeChange={setShiftCloseMode} />
      {isRestaurant && showTablePicker && (
        <TablePickerModal
          tables={tables}
          selectedTableId={cart.tableId}
          onSelectAvailable={handleSelectAvailableTable}
          onSelectOccupied={handleSelectOccupiedTable}
          onSelectHeld={handleSelectHeldTable}
          onPlaceOrder={handlePlaceOrder}
          onHoldTable={handleHoldTable}
          onClose={() => setShowTablePicker(false)}
        />
      )}

      {addonProduct && (
        <AddonModal
          product={addonProduct}
          currency={currency}
          onAdd={handleAddonAdd}
          onClose={() => setAddonProduct(null)}
        />
      )}

      {editingCartItem && (
        <AddonModal
          product={editingCartItem.product}
          currency={currency}
          mode="edit"
          initialQuantity={editingCartItem.quantity}
          initialAddons={editingCartItem.addons}
          initialInstructions={editingCartItem.special_instructions}
          onAdd={handleEditItemSave}
          onClose={() => setEditingCartItem(null)}
        />
      )}

      {checkoutTable && (
        <TableCheckoutModal
          table={checkoutTable}
          currency={currency}
          cartItemCount={cart.itemCount()}
          onClose={() => setCheckoutTable(null)}
          onAddItems={handleAddItemsToOrder}
          onPayment={(bill) => { setCheckoutTable(null); setPaymentBill(bill); }}
          onAddCartToOrder={handleAddCartToOrder}
        />
      )}

      {paymentBill && (
        <PaymentModal
          bill={paymentBill}
          currency={currency}
          onClose={() => setPaymentBill(null)}
          onPaid={handlePaymentComplete}
          onBillUpdate={(updated) => setPaymentBill(updated)}
        />
      )}

      <PaymentQueueDrawer
        open={showPaymentQueue}
        onClose={() => setShowPaymentQueue(false)}
        onPayBill={(bill) => setPaymentBill(bill)}
      />

      {showCustomerPrompt && (
        <div className="fixed inset-0 bg-black/50 flex items-center justify-center z-50 p-4">
          <div className="bg-card rounded-2xl p-5 w-full max-w-sm">
            <div className="flex justify-between items-center mb-4">
              <h3 className="text-lg font-bold">{t('selectCustomer')}</h3>
              <button onClick={() => setShowCustomerPrompt(false)} className="touch-target rounded-full text-gray-400 hover:text-muted-foreground active:bg-muted" aria-label={t('close')}>
                <X size={20} />
              </button>
            </div>
            <p className="text-sm text-muted-foreground mb-4">{t('customerRequiredBeforeOrder')}</p>
            <CustomerSearch onSelected={() => setShowCustomerPrompt(false)} />
          </div>
        </div>
      )}

      <div className="fixed bottom-[5.5rem] end-4 z-40 flex flex-col items-end gap-2 lg:hidden">
        {fastQueueLast && fastQueueMode && (
          <span className="rounded-full bg-primary px-3 py-1 text-sm font-semibold text-primary-foreground shadow">
            {tFastQueue('queueNumber', { number: fastQueueLast })}
          </span>
        )}
        <button
          type="button"
          aria-pressed={fastQueueMode}
          onClick={() => {
            const next = !fastQueueMode;
            setFastQueueMode(next);
            if (next) {
              cart.setOrderType('takeaway');
              if (!cart.tableId) cart.setTableId('takeaway');
            }
          }}
          className={`rounded-full px-4 py-2 text-sm font-semibold shadow ${
            fastQueueMode
              ? 'bg-primary text-primary-foreground'
              : 'bg-card text-card-foreground ring-1 ring-border'
          }`}
        >
          {tFastQueue('lane')}
        </button>
      </div>
      {ConfirmDialog}

      {/* Prepaid Checkout Modal - Payment BEFORE order is placed */}
      {showPrepaidCheckout && (
        <PrepaidCheckoutModal
          currency={currency}
          onClose={() => setShowPrepaidCheckout(false)}
          onConfirm={handlePrepaidCheckout}
        />
      )}

    </>
  );
}
