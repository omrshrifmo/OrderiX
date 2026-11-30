import { create } from 'zustand';
import type { Customer, Product, Addon, CartItem } from '@/lib/types';
import { generateCartItemId, normalizeCartItems } from '@/lib/cart-identity';
import type { ActiveCartPreliminaryPayload } from '@print/document';

export { generateCartItemId, normalizeCartItems } from '@/lib/cart-identity';

export function buildActiveCartPayload(
  cart: {
    items: CartItem[];
    orderType?: string;
    tableId?: string | null;
    customerId?: number | string | null;
    guestCount?: number;
    deliveryAddress?: string;
    onlinePlatform?: string;
    externalOrderId?: string;
    orderNotes?: string;
    discount?: { type: 'percentage' | 'amount'; value: number; reason?: string } | null;
  },
  discount?: { type: 'percentage' | 'amount'; value: number; reason?: string } | null,
): ActiveCartPreliminaryPayload {
  return {
    items: cart.items.map((item) => ({
      productId: Number(item.product.id),
      quantity: Number(item.quantity),
      specialInstructions: item.special_instructions || undefined,
      addons: item.addons?.map((addon) => ({
        id: Number(addon.id),
        name: addon.name,
        price: addon.price,
        quantity: typeof addon.quantity === 'number' ? addon.quantity : 1,
      })),
    })),
    orderType: (cart.orderType === 'takeaway' || cart.orderType === 'delivery' || cart.orderType === 'online')
      ? cart.orderType
      : 'dine_in',
    tableId: cart.tableId ? Number(cart.tableId) : null,
    customerId: cart.customerId ? Number(cart.customerId) : null,
    guestCount: cart.guestCount,
    deliveryAddress: cart.deliveryAddress || undefined,
    onlinePlatform: cart.onlinePlatform || undefined,
    externalOrderId: cart.externalOrderId || undefined,
    orderNotes: cart.orderNotes || undefined,
    discount: discount || cart.discount || null,
  };
}

interface CartState {
  items: CartItem[];
  orderType: 'dine_in' | 'takeaway' | 'delivery' | 'online';
  tableId: string | null;
  heldOrderId: string | null;
  customerId: number | string | null;
  customer: Customer | null;
  customerSource: 'explicit' | 'reservation' | null;
  guestCount: number;
  deliveryAddress: string;
  onlinePlatform: string;
  externalOrderId: string;
  orderNotes: string;
  deliveryChannelId: string | null;
  deliveryChannelName: string | null;
  aggregatorOrderRef: string;
  courierStaffId: string | null;
  courierName: string;
  scheduledFor: string | null;
  discount: { type: 'percentage' | 'amount'; value: number; reason?: string } | null;

  addItem: (product: Product, quantity?: number, addons?: Addon[], specialInstructions?: string) => void;
  updateItemDetails: (cartItemId: string, quantity: number, addons: Addon[], specialInstructions: string) => void;
  removeItem: (cartItemId: string) => void;
  updateQuantity: (cartItemId: string, quantity: number) => void;
  clearCart: () => void;
  loadItems: (items: CartItem[], tableId: string | null, customerId: number | string | null, guestCount: number, orderNotes?: string, heldOrderId?: string) => void;
  setOrderType: (type: CartState['orderType']) => void;
  setTableId: (id: string | null) => void;
  setCustomerId: (id: number | string | null) => void;
  setCustomer: (customer: Customer | null) => void;
  setReservationCustomer: (customer: Customer | null) => void;
  setGuestCount: (count: number) => void;
  setDeliveryAddress: (address: string) => void;
  setOnlinePlatform: (platform: string) => void;
  setExternalOrderId: (id: string) => void;
  setOrderNotes: (notes: string) => void;
  setDeliveryChannel: (id: string | null, name?: string | null) => void;
  setAggregatorOrderRef: (ref: string) => void;
  setCourier: (id: string | null, name?: string) => void;
  setScheduledFor: (scheduledFor: string | null) => void;
  setDiscount: (discount: CartState['discount']) => void;

  subtotal: () => number;
  itemCount: () => number;
}

export const useCartStore = create<CartState>((set, get) => ({
  items: [],
  orderType: 'dine_in',
  tableId: null,
  heldOrderId: null,
  customerId: null,
  customer: null,
  scheduledFor: null,
  customerSource: null,
  guestCount: 1,
  deliveryAddress: '',
  onlinePlatform: '',
  externalOrderId: '',
  orderNotes: '',
  deliveryChannelId: null,
  deliveryChannelName: null,
  aggregatorOrderRef: '',
  courierStaffId: null,
  courierName: '',
  discount: null,

  addItem: (product, quantity = 1, addons = [], specialInstructions = '') => {
    const itemId = generateCartItemId(product.id, addons, specialInstructions);
    set((state) => {
      const existing = state.items.find((i) => i.id === itemId);
      if (existing) {
        return {
          items: state.items.map((i) =>
            i.id === itemId ? { ...i, quantity: i.quantity + quantity } : i
          ),
        };
      }
      return {
        items: [...state.items, { id: itemId, product, quantity, addons, special_instructions: specialInstructions }],
      };
    });
  },

  updateItemDetails: (cartItemId, quantity, addons, specialInstructions) => {
    set((state) => {
      const target = state.items.find((i) => i.id === cartItemId);
      if (!target) return state;

      const newId = generateCartItemId(target.product.id, addons, specialInstructions);
      if (newId === cartItemId) {
        return {
          items: state.items.map((i) =>
            i.id === cartItemId ? { ...i, quantity, addons, special_instructions: specialInstructions } : i
          ),
        };
      }

      // The edit produced a config that matches another existing line — merge into it.
      const collision = state.items.find((i) => i.id === newId && i.id !== cartItemId);
      if (collision) {
        return {
          items: state.items
            .filter((i) => i.id !== cartItemId)
            .map((i) => (i.id === newId ? { ...i, quantity: i.quantity + quantity } : i)),
        };
      }
      return {
        items: state.items.map((i) =>
          i.id === cartItemId ? { ...i, id: newId, quantity, addons, special_instructions: specialInstructions } : i
        ),
      };
    });
  },

  removeItem: (cartItemId) => {
    set((state) => ({ items: state.items.filter((i) => i.id !== cartItemId) }));
  },

  updateQuantity: (cartItemId, quantity) => {
    if (quantity <= 0) {
      get().removeItem(cartItemId);
      return;
    }
    set((state) => ({
      items: state.items.map((i) =>
        i.id === cartItemId ? { ...i, quantity } : i
      ),
    }));
  },

  clearCart: () => {
    set({ items: [], tableId: null, heldOrderId: null, customerId: null, customer: null, customerSource: null, guestCount: 1, orderType: 'dine_in', deliveryAddress: '', onlinePlatform: '', externalOrderId: '', orderNotes: '', scheduledFor: null, discount: null });
  },

  loadItems: (items, tableId, customerId, guestCount, orderNotes, heldOrderId) => {
    set({ items: normalizeCartItems(items), tableId, heldOrderId: heldOrderId || null, customerId, customerSource: customerId == null ? null : 'explicit', guestCount, orderNotes: orderNotes || '' });
  },

  setOrderType: (type) => set((state) => ({
    orderType: type,
    deliveryAddress: type !== 'delivery' ? '' : state.deliveryAddress,
    onlinePlatform: type !== 'online' ? '' : state.onlinePlatform,
    externalOrderId: type !== 'online' ? '' : state.externalOrderId,
  })),
  setTableId: (id) => set({ tableId: id, heldOrderId: null }),
  setCustomerId: (id) => set({ customerId: id, customerSource: id == null ? null : 'explicit' }),
  setCustomer: (customer) => set({ customer, customerId: customer?.id ?? null, customerSource: customer ? 'explicit' : null }),
  setReservationCustomer: (customer) => set({ customer, customerId: customer?.id ?? null, customerSource: customer ? 'reservation' : null }),
  setGuestCount: (count) => set({ guestCount: count }),
  setDeliveryAddress: (address) => set({ deliveryAddress: address }),
  setOnlinePlatform: (platform) => set({ onlinePlatform: platform }),
  setExternalOrderId: (id) => set({ externalOrderId: id }),
  setOrderNotes: (notes) => set({ orderNotes: notes }),
  setDeliveryChannel: (id, name = null) => set({ deliveryChannelId: id, deliveryChannelName: name }),
  setAggregatorOrderRef: (ref) => set({ aggregatorOrderRef: ref }),
  setCourier: (id, name = '') => set({ courierStaffId: id, courierName: name }),
  setScheduledFor: (scheduledFor) => set({ scheduledFor }),
  setDiscount: (discount) => set({ discount }),

  subtotal: () => {
    return get().items.reduce((sum, item) => {
      const itemPrice = Number(item.product?.price) || 0;
      const itemQty = Number(item.quantity) || 1;
      const addonTotal = (item.addons || []).reduce((a, addon) => a + (Number(addon.price) || 0) * (Number(addon.quantity) || 1), 0);
      return sum + (itemPrice + addonTotal) * itemQty;
    }, 0);
  },

  itemCount: () => {
    return get().items.reduce((sum, item) => sum + item.quantity, 0);
  },
}));
