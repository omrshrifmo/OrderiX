'use client';

import { useCallback, useEffect, useState } from 'react';
import api from '@/lib/api';
import { useAuthStore } from '@/store/auth';
import { Button } from '@/components/ui/button';
import { Badge } from '@/components/ui/badge';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import toast from 'react-hot-toast';
import { Plus, Search, X, Edit, Trash2, ArrowDownCircle, ArrowUpCircle, PackageMinus, ClipboardList, Scale } from 'lucide-react';
import { useTranslations } from 'use-intl';
import { useFormatDate } from '@/hooks/useFormatDate';
import { useFormatNumber } from '@/hooks/useFormatNumber';
import { useFormatCurrency } from '@/hooks/useFormatCurrency';
import { tenantCan } from '@/lib/permissions';
import { StocktakeManager } from '@/components/inventory/StocktakeManager';
import StateMessage from '@/components/ui/state-message';
import { PurchasingManager } from '@/components/inventory/PurchasingManager';
import { useAppLanguage } from '@/lib/i18n/bilingual';

const SUPPLY_UNITS = ['each', 'g', 'kg', 'ml', 'l'] as const;
type SupplyUnit = (typeof SUPPLY_UNITS)[number];

interface WasteLog {
  id: string;
  waste_type: 'dial_in' | 'staff_meal' | 'spoilage' | 'damaged' | 'expired';
  source_type: 'product' | 'inventory_item' | 'supply';
  source_id: string;
  source_name: string;
  quantity: number;
  estimated_cost: number;
  reason: string | null;
  logged_by: string;
  logged_at: string;
}

interface Supply {
  id: string;
  name: string;
  base_unit: SupplyUnit;
  stock_quantity: number;
  low_stock_threshold: number | null;
  is_active: number;
  is_low_stock?: number;
}

interface SupplyMovement {
  id: number;
  supply_id: string;
  supply_name: string | null;
  quantity_delta: number;
  movement_type: string;
  unit: SupplyUnit;
  stock_after: number;
  reason: string | null;
  actor_name: string | null;
  created_at: string;
}

interface RecipeItem {
  supply_id: string;
  supply_name: string;
  base_unit: SupplyUnit;
  quantity: number;
  unit: SupplyUnit;
  quantity_in_base: number;
}

interface Recipe {
  id: string;
  product_id: string;
  product_name: string | null;
  yield_quantity: number;
  is_active: number;
  items: RecipeItem[];
}

interface Product {
  id: string;
  name: string;
}

const movementTypeIcons: Record<string, typeof ArrowUpCircle> = {
  receive: ArrowUpCircle,
  count: Scale,
  adjustment: Edit,
  waste: PackageMinus,
  recipe_depletion: ArrowDownCircle,
  recipe_restore: ArrowUpCircle,
};

export default function InventoryPage() {
  const { currentTenant } = useAuthStore();
  const t = useTranslations('inventory');
  const tNav = useTranslations('nav');
  const tCommon = useTranslations('common');
  const tInventory = useTranslations('inventory');
  const { formatDate } = useFormatDate();
  const fmtNum = useFormatNumber();
  const fmtCurrency = useFormatCurrency();
  const { tr, dir } = useAppLanguage();
  const canManage = tenantCan(currentTenant, 'inventory.manage');

  const [tab, setTab] = useState('supplies');
  const [supplies, setSupplies] = useState<Supply[]>([]);
  const [suppliesLoadError, setSuppliesLoadError] = useState(false);
  const [recipes, setRecipes] = useState<Recipe[]>([]);
  const [movements, setMovements] = useState<SupplyMovement[]>([]);
  const [wasteLogs, setWasteLogs] = useState<WasteLog[]>([]);
  const [loadingWaste, setLoadingWaste] = useState(false);
  const [nextCursor, setNextCursor] = useState<number | null>(null);
  const [products, setProducts] = useState<Product[]>([]);
  const [search, setSearch] = useState('');
  const [lowStockOnly, setLowStockOnly] = useState(false);
  const [includeInactive, setIncludeInactive] = useState(false);
  const [refreshKey, setRefreshKey] = useState(0);

  const [showSupplyForm, setShowSupplyForm] = useState(false);
  const [editingSupply, setEditingSupply] = useState<Supply | null>(null);
  const [supplyForm, setSupplyForm] = useState({ name: '', base_unit: 'each' as SupplyUnit, stock_quantity: '0', low_stock_threshold: '' });

  const [movementSupply, setMovementSupply] = useState<Supply | null>(null);
  const [movementForm, setMovementForm] = useState({ movement_type: 'receive', quantity: '', unit: 'each' as SupplyUnit, reason: '' });

  const [showRecipeForm, setShowRecipeForm] = useState(false);
  const [editingRecipe, setEditingRecipe] = useState<Recipe | null>(null);
  const [recipeForm, setRecipeForm] = useState({ product_id: '', yield_quantity: '1', items: [] as { supply_id: string; quantity: string; unit: SupplyUnit }[] });

  const [deletingSupply, setDeletingSupply] = useState<Supply | null>(null);
  const [deletingRecipe, setDeletingRecipe] = useState<Recipe | null>(null);

  const refresh = useCallback(() => setRefreshKey((k) => k + 1), []);

  useEffect(() => {
    if (!canManage) return;
    const controller = new AbortController();
    const params: Record<string, string> = {};
    if (search) params.search = search;
    if (lowStockOnly) params.low_stock = 'true';
    if (includeInactive) params.include_inactive = 'true';
    api.get('/supplies', { params, signal: controller.signal })
      .then(({ data }) => { setSupplies(data.supplies || []); setSuppliesLoadError(false); })
      .catch((err: unknown) => {
        if (!(err instanceof Error && (err.name === 'CanceledError' || err.name === 'AbortError'))) {
          setSuppliesLoadError(true);
          toast.error(t('loadFailed'));
        }
      });
    return () => controller.abort();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [search, lowStockOnly, includeInactive, refreshKey, canManage]);

  useEffect(() => {
    if (!canManage || tab !== 'recipes') return;
    const controller = new AbortController();
    Promise.all([
      api.get('/recipes', { signal: controller.signal }),
      api.get('/products', { signal: controller.signal }),
    ])
      .then(([recipesRes, productsRes]) => {
        setRecipes(recipesRes.data.recipes || []);
        setProducts(productsRes.data.products || []);
      })
      .catch((err: unknown) => {
        if (!(err instanceof Error && (err.name === 'CanceledError' || err.name === 'AbortError'))) toast.error(t('loadFailed'));
      });
    return () => controller.abort();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab, refreshKey, canManage]);

  const loadMovements = useCallback(async (cursor?: number | null) => {
    try {
      const params: Record<string, string | number> = { per_page: 50 };
      if (cursor) params.before_id = cursor;
      const { data } = await api.get('/supplies/movements', { params });
      setMovements((prev) => (cursor ? [...prev, ...(data.movements || [])] : data.movements || []));
      setNextCursor(data.nextCursor ?? null);
    } catch {
      toast.error(t('loadFailed'));
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [refreshKey]);

  useEffect(() => {
    if (!canManage || tab !== 'movements') return;
    const controller = new AbortController();
    api.get('/supplies/movements', { params: { per_page: 50 }, signal: controller.signal })
      .then(({ data }) => {
        setMovements(data.movements || []);
        setNextCursor(data.nextCursor ?? null);
      })
      .catch((err: unknown) => {
        if (!(err instanceof Error && (err.name === 'CanceledError' || err.name === 'AbortError'))) toast.error(t('loadFailed'));
      });
    return () => controller.abort();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab, refreshKey, canManage]);

  useEffect(() => {
    if (!canManage || tab !== 'waste') return;
    const controller = new AbortController();
    // eslint-disable-next-line react-hooks/set-state-in-effect
    setLoadingWaste(true);
    api.get('/inventory/waste-logs', { signal: controller.signal })
      .then(({ data }) => setWasteLogs(data.waste_logs || []))
      .catch((err: unknown) => {
        if (!(err instanceof Error && (err.name === 'CanceledError' || err.name === 'AbortError'))) toast.error('Failed to load waste records');
      })
      .finally(() => setLoadingWaste(false));
    return () => controller.abort();
  }, [tab, refreshKey, canManage]);

  const openAddSupply = () => {
    setEditingSupply(null);
    setSupplyForm({ name: '', base_unit: 'each', stock_quantity: '0', low_stock_threshold: '' });
    setShowSupplyForm(true);
  };

  const openEditSupply = (s: Supply) => {
    setEditingSupply(s);
    setSupplyForm({
      name: s.name,
      base_unit: s.base_unit,
      stock_quantity: String(s.stock_quantity),
      low_stock_threshold: s.low_stock_threshold === null ? '' : String(s.low_stock_threshold),
    });
    setShowSupplyForm(true);
  };

  const handleSaveSupply = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      const payload = {
        name: supplyForm.name,
        base_unit: supplyForm.base_unit,
        stock_quantity: Number(supplyForm.stock_quantity),
        low_stock_threshold: supplyForm.low_stock_threshold === '' ? null : Number(supplyForm.low_stock_threshold),
      };
      if (editingSupply) {
        await api.put(`/supplies/${editingSupply.id}`, {
          name: payload.name,
          low_stock_threshold: payload.low_stock_threshold,
        });
        toast.success(tCommon('save'));
      } else {
        await api.post('/supplies', payload);
        toast.success(tCommon('save'));
      }
      setShowSupplyForm(false);
      refresh();
    } catch (err: unknown) {
      const message = err instanceof Error && 'response' in err
        ? (err as { response?: { data?: { error?: string } } }).response?.data?.error
        : undefined;
      toast.error(message || t('saveFailed'));
    }
  };

  const handleRecordMovement = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!movementSupply) return;
    try {
      await api.post(`/supplies/${movementSupply.id}/movements`, {
        movement_type: movementForm.movement_type,
        quantity: Number(movementForm.quantity),
        unit: movementForm.unit,
        reason: movementForm.reason || undefined,
      });
      toast.success(tCommon('save'));
      setMovementSupply(null);
      setMovementForm({ movement_type: 'receive', quantity: '', unit: 'each', reason: '' });
      refresh();
      if (tab === 'movements') loadMovements(null);
    } catch (err: unknown) {
      const message = err instanceof Error && 'response' in err
        ? (err as { response?: { data?: { error?: string } } }).response?.data?.error
        : undefined;
      toast.error(message || t('saveFailed'));
    }
  };

  const openAddRecipe = () => {
    setEditingRecipe(null);
    setRecipeForm({ product_id: '', yield_quantity: '1', items: [] });
    setShowRecipeForm(true);
  };

  const openEditRecipe = (r: Recipe) => {
    setEditingRecipe(r);
    setRecipeForm({
      product_id: r.product_id,
      yield_quantity: String(r.yield_quantity),
      items: r.items.map((item) => ({ supply_id: item.supply_id, quantity: String(item.quantity), unit: item.unit })),
    });
    setShowRecipeForm(true);
  };

  const handleSaveRecipe = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      await api.put(`/recipes/product/${recipeForm.product_id}`, {
        yield_quantity: Number(recipeForm.yield_quantity),
        items: recipeForm.items.map((item) => ({
          supply_id: item.supply_id,
          quantity: Number(item.quantity),
          unit: item.unit,
        })),
      });
      toast.success(tCommon('save'));
      setShowRecipeForm(false);
      refresh();
    } catch (err: unknown) {
      const message = err instanceof Error && 'response' in err
        ? (err as { response?: { data?: { error?: string } } }).response?.data?.error
        : undefined;
      toast.error(message || t('saveFailed'));
    }
  };

  const handleDeleteSupply = async () => {
    if (!deletingSupply) return;
    try {
      await api.delete(`/supplies/${deletingSupply.id}`);
      toast.success(tCommon('delete'));
      setDeletingSupply(null);
      refresh();
    } catch (err: unknown) {
      const message = err instanceof Error && 'response' in err
        ? (err as { response?: { data?: { error?: string } } }).response?.data?.error
        : undefined;
      toast.error(message || t('deleteFailed'));
    }
  };

  const handleDeleteRecipe = async () => {
    if (!deletingRecipe) return;
    try {
      await api.delete(`/recipes/product/${deletingRecipe.product_id}`);
      toast.success(tCommon('delete'));
      setDeletingRecipe(null);
      refresh();
    } catch {
      toast.error(t('deleteFailed'));
    }
  };

  if (!canManage) {
    return (
      <div className="flex flex-col items-center justify-center py-24 text-center">
        <h1 className="text-xl font-bold text-foreground mb-2">{tNav('inventory')}</h1>
        <p className="text-muted-foreground">{t('noAccess')}</p>
      </div>
    );
  }

  return (
    <div>
      <div className="flex justify-between items-center mb-6">
        <h1 className="text-2xl font-bold text-foreground">{tr('Inventory & Materials Management', 'إدارة المخزون والمواد الخام')}</h1>
        {tab === 'supplies' && (
          <Button onClick={openAddSupply}><Plus size={16} className="me-1" /> {tr('Add Supply Material', 'إضافة مادة خام')}</Button>
        )}
        {tab === 'recipes' && (
          <Button onClick={openAddRecipe}><Plus size={16} className="me-1" /> {tr('Add Prep Recipe', 'إضافة وصفة تحضير')}</Button>
        )}
      </div>

      <Tabs value={tab} onValueChange={setTab} dir={dir}>
        <TabsList className="flex flex-wrap gap-1">
          <TabsTrigger value="supplies">{tr('Supplies & Raw Materials', 'الخامات والمواد')}</TabsTrigger>
          <TabsTrigger value="recipes">{tInventory('prepBatchesAndRecipes')}</TabsTrigger>
          <TabsTrigger value="movements">{tr('Stock Movements', 'حركات المخزون')}</TabsTrigger>
          <TabsTrigger value="stocktakes">{tr('Physical Stocktake', 'الجرد الفعلي')}</TabsTrigger>
          <TabsTrigger value="purchasing">{tr('Purchasing & Suppliers', 'المشتريات والموردين')}</TabsTrigger>
          <TabsTrigger value="waste">{tr('Waste & Spoilage', 'تسجيل الهدر والمعايرة ووجبات الموظفين')}</TabsTrigger>
        </TabsList>

        <TabsContent value="supplies">
          <div className="flex flex-wrap items-center gap-3 mb-4">
            <div className="relative flex-1 min-w-48">
              <Search size={18} className="absolute start-3 top-1/2 -translate-y-1/2 text-gray-400" />
              <input
                type="text" value={search} onChange={(e) => setSearch(e.target.value)}
                placeholder={tr('Search raw materials and supplies...', 'البحث في الخامات والمواد الخام...')}
                className="w-full ps-10 pe-4 py-2.5 bg-card border border-border rounded-lg focus:ring-2 focus:ring-brand outline-none"
              />
            </div>
            <label className="flex items-center gap-2 text-sm text-muted-foreground whitespace-nowrap">
              <input type="checkbox" checked={lowStockOnly} onChange={(e) => setLowStockOnly(e.target.checked)} />
              {tr('Low Stock Only', 'الأصناف المنخفضة فقط')}
            </label>
            <label className="flex items-center gap-2 text-sm text-muted-foreground whitespace-nowrap">
              <input type="checkbox" checked={includeInactive} onChange={(e) => setIncludeInactive(e.target.checked)} />
              {tr('Include Inactive', 'تضمين غير النشطة')}
            </label>
          </div>

          <div className="bg-card rounded-xl border border-border overflow-hidden">
            <table className="w-full">
              <thead className="bg-muted">
                <tr>
                  <th className="text-start p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Supply Name', 'اسم المادة الخام')}</th>
                  <th className="text-center p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Base Unit', 'وحدة القياس')}</th>
                  <th className="text-end p-4 text-xs font-medium text-muted-foreground uppercase">{tr('On-Hand Stock', 'الرصيد الحالي')}</th>
                  <th className="text-end p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Min Threshold', 'الحد الأدنى')}</th>
                  <th className="text-center p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Status', 'الحالة')}</th>
                  <th className="text-center p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Actions', 'الإجراءات')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border">
                {supplies.map((s) => (
                  <tr key={s.id} className="hover:bg-muted">
                    <td className="p-4 font-medium text-foreground">
                      {s.name}
                      {s.is_low_stock === 1 && (
                        <Badge variant="destructive" className="ms-2">{tr('Low Stock', 'منخفض المخزون')}</Badge>
                      )}
                    </td>
                    <td className="p-4 text-center text-sm text-muted-foreground">{s.base_unit}</td>
                    <td className={`p-4 text-end text-sm font-medium ${Number(s.stock_quantity) < 0 ? 'text-red-600' : ''}`}>{fmtNum(Number(s.stock_quantity))} {s.base_unit}</td>
                    <td className="p-4 text-end text-sm text-muted-foreground">
                      {s.low_stock_threshold === null ? '—' : fmtNum(Number(s.low_stock_threshold))}
                    </td>
                    <td className="p-4 text-center text-sm">
                      {s.is_active === 1 ? tr('Active', 'نشط') : tr('Inactive', 'معطل')}
                    </td>
                    <td className="p-4 text-center">
                      <div className="flex items-center justify-center gap-1">
                        <Button variant="ghost" size="sm" onClick={() => {
                          setMovementSupply(s);
                          setMovementForm({ movement_type: 'receive', quantity: '', unit: s.base_unit, reason: '' });
                        }} title={tr('Record Movement', 'تسجيل حركة مخزنية')}>
                          <ArrowDownCircle size={14} />
                        </Button>
                        <Button variant="ghost" size="sm" onClick={() => openEditSupply(s)} title={tr('Edit Supply', 'تعديل المادة الخام')}>
                          <Edit size={14} />
                        </Button>
                        <Button variant="ghost" size="sm" onClick={() => setDeletingSupply(s)} title={tr('Delete Supply', 'حذف المادة الخام')}>
                          <Trash2 size={14} />
                        </Button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            {suppliesLoadError ? (
              <StateMessage onRetry={refresh} className="m-4" />
            ) : (
              supplies.length === 0 && <p className="text-center text-muted-foreground py-12">{tr('No raw materials or supplies found.', 'لا توجد خامات أو مواد مسجلة.')}</p>
            )}
          </div>
        </TabsContent>

        <TabsContent value="recipes">
          <div className="bg-card rounded-xl border border-border overflow-hidden">
            <table className="w-full">
              <thead className="bg-muted">
                <tr>
                  <th className="text-start p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Product / Prep Item', 'المنتج / صنف التحضير')}</th>
                  <th className="text-center p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Batch Yield', 'حجم دفعة الإنتاج')}</th>
                  <th className="text-start p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Raw Components', 'المكونات والخامات')}</th>
                  <th className="text-center p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Actions', 'الإجراءات')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border">
                {recipes.map((r) => (
                  <tr key={r.id} className="hover:bg-muted">
                    <td className="p-4 font-medium text-foreground">{r.product_name || r.product_id}</td>
                    <td className="p-4 text-center text-sm">{fmtNum(Number(r.yield_quantity))}</td>
                    <td className="p-4 text-sm text-muted-foreground">
                      <ul className="space-y-0.5">
                        {r.items.map((item) => (
                          <li key={item.supply_id}>
                            {item.supply_name}: {fmtNum(Number(item.quantity))} {item.unit}
                          </li>
                        ))}
                      </ul>
                    </td>
                    <td className="p-4 text-center">
                      <div className="flex items-center justify-center gap-1">
                        <Button variant="ghost" size="sm" onClick={() => openEditRecipe(r)} title={tr('Edit Recipe', 'تعديل الوصفة')}>
                          <Edit size={14} />
                        </Button>
                        <Button variant="ghost" size="sm" onClick={() => setDeletingRecipe(r)} title={tr('Delete Recipe', 'حذف الوصفة')}>
                          <Trash2 size={14} />
                        </Button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            {recipes.length === 0 && <p className="text-center text-muted-foreground py-12">{tr('No prep recipes found.', 'لا توجد وصفات تحضير مسجلة.')}</p>}
          </div>
        </TabsContent>

        <TabsContent value="movements">
          <div className="bg-card rounded-xl border border-border overflow-hidden">
            <table className="w-full">
              <thead className="bg-muted">
                <tr>
                  <th className="text-start p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Movement Date', 'تاريخ الحركة')}</th>
                  <th className="text-start p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Supply Item', 'المادة الخام')}</th>
                  <th className="text-center p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Movement Type', 'نوع الحركة')}</th>
                  <th className="text-end p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Quantity Delta', 'الكمية المحولة')}</th>
                  <th className="text-end p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Stock After', 'الرصيد بعد الحركة')}</th>
                  <th className="text-start p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Reason / Reference', 'السبب / المرجع')}</th>
                  <th className="text-start p-4 text-xs font-medium text-muted-foreground uppercase">{tr('Logged By', 'بواسطة')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border">
                {movements.map((m) => {
                  const Icon = movementTypeIcons[m.movement_type] || ClipboardList;
                  const label = m.movement_type === 'recipe_depletion' ? tr('Recipe Depletion', 'خصم مبيعات آلي')
                    : m.movement_type === 'recipe_restore' ? tr('Recipe Restore', 'استرجاع مبيعات')
                    : m.movement_type === 'receive' ? tr('Stock Receiving', 'استلام وتوريد')
                    : m.movement_type === 'count' ? tr('Stock Count', 'جرد دوري')
                    : m.movement_type === 'adjustment' ? tr('Stock Adjustment', 'تسوية مخزنية')
                    : tr('Waste / Damage', 'هدر وتالف');
                  return (
                    <tr key={m.id} className="hover:bg-muted">
                      <td className="p-4 text-sm text-muted-foreground whitespace-nowrap">{formatDate(m.created_at)}</td>
                      <td className="p-4 text-sm font-medium text-foreground">{m.supply_name || m.supply_id}</td>
                      <td className="p-4 text-center text-sm">
                        <span className="inline-flex items-center gap-1.5">
                          <Icon size={14} className="text-muted-foreground" />
                          {label}
                        </span>
                      </td>
                      <td className={`p-4 text-end text-sm font-medium whitespace-nowrap ${Number(m.quantity_delta) < 0 ? 'text-red-600' : 'text-emerald-600'}`}>
                        {Number(m.quantity_delta) > 0 ? '+' : ''}{fmtNum(Number(m.quantity_delta))} {m.unit}
                      </td>
                      <td className="p-4 text-end text-sm text-muted-foreground whitespace-nowrap">{fmtNum(Number(m.stock_after))} {m.unit}</td>
                      <td className="p-4 text-sm text-muted-foreground">{m.reason || '—'}</td>
                      <td className="p-4 text-sm text-muted-foreground">{m.actor_name || '—'}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            {movements.length === 0 && <p className="text-center text-muted-foreground py-12">{tr('No inventory movements recorded yet.', 'لا توجد حركات مخزنية مسجلة بعد.')}</p>}
            {nextCursor !== null && (
              <div className="text-center py-3 border-t border-border">
                <Button variant="outline" size="sm" onClick={() => loadMovements(nextCursor)}>{tr('Load More Movements', 'تحميل المزيد من الحركات')}</Button>
              </div>
            )}
          </div>
        </TabsContent>

        <TabsContent value="stocktakes">
          <StocktakeManager />
        </TabsContent>

        <TabsContent value="purchasing">
          <PurchasingManager />
        </TabsContent>

        <TabsContent value="waste">
          <div className="bg-card rounded-xl border border-border overflow-hidden">
            <div className="p-4 border-b border-border flex items-center justify-between">
              <div>
                <h3 className="font-bold text-base text-foreground">{tr('Waste & Spoilage Ledger', 'سجل الهدر والتالف والمعايرة')}</h3>
                <p className="text-xs text-muted-foreground">{tr('Authorized waste, barista dial-in shots, staff meals, and damaged goods', 'الهدر المعتمد، معايرة الإسبريسو، وجبات الموظفين، والتالف المخزني')}</p>
              </div>
              <Button size="sm" variant="outline" onClick={() => setRefreshKey((k) => k + 1)}>
                {tr('Refresh Ledger', 'تحديث السجل')}
              </Button>
            </div>
            <div className="overflow-x-auto">
              <table className="w-full text-xs">
                <thead className="bg-muted text-muted-foreground font-semibold">
                  <tr>
                    <th className="p-3 text-start">{tr('Type / Reason', 'النوع / السبب')}</th>
                    <th className="p-3 text-start">{tr('Item Name', 'اسم الصنف')}</th>
                    <th className="p-3 text-end">{tr('Wasted Quantity', 'الكمية المهدرة')}</th>
                    <th className="p-3 text-end">{tr('Estimated Loss', 'الخسارة المقدرة')}</th>
                    <th className="p-3 text-start">{tr('Logged By Staff', 'الموظف المسؤول')}</th>
                    <th className="p-3 text-start">{tr('Date & Time', 'التاريخ والوقت')}</th>
                    <th className="p-3 text-start">{tr('Notes', 'الملاحظات')}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border">
                  {wasteLogs.map((log) => (
                    <tr key={log.id} className="hover:bg-muted/20">
                      <td className="p-3">
                        <Badge
                          variant={
                            log.waste_type === 'dial_in'
                              ? 'secondary'
                              : log.waste_type === 'staff_meal'
                              ? 'default'
                              : 'destructive'
                          }
                          className="capitalize text-[10px]"
                        >
                          {log.waste_type === 'dial_in'
                            ? tr('Dial-in Calibration', 'معايرة ماكينة')
                            : log.waste_type === 'staff_meal'
                            ? tr('Staff Meal', 'وجبة موظف')
                            : tr('Spoilage / Waste', 'تالف / هدر')}
                        </Badge>
                      </td>
                      <td className="p-3 font-semibold text-foreground">{log.source_name}</td>
                      <td className="p-3 text-end font-mono font-bold">{fmtNum(log.quantity)}</td>
                      <td className="p-3 text-end font-bold text-rose-600 dark:text-rose-400">
                        {fmtCurrency(log.estimated_cost)}
                      </td>
                      <td className="p-3 text-muted-foreground">{log.logged_by}</td>
                      <td className="p-3 text-muted-foreground">{formatDate(log.logged_at)}</td>
                      <td className="p-3 text-muted-foreground truncate max-w-xs">{log.reason || '—'}</td>
                    </tr>
                  ))}
                  {wasteLogs.length === 0 && (
                    <tr>
                      <td colSpan={7} className="p-8 text-center text-muted-foreground">
                        {loadingWaste ? tr('Loading waste records...', 'جاري تحميل سجلات الهدر...') : tr('No waste records logged.', 'لا توجد سجلات هدر مسجلة.')}
                      </td>
                    </tr>
                  )}
                </tbody>
              </table>
            </div>
          </div>
        </TabsContent>
      </Tabs>

      {showSupplyForm && (
        <div className="fixed inset-0 bg-black/50 flex items-center justify-center z-50">
          <div className="bg-card rounded-2xl p-6 w-full max-w-sm">
            <div className="flex justify-between items-center mb-4">
              <h2 className="text-lg font-bold">{editingSupply ? t('editSupply') : t('addSupply')}</h2>
              <button onClick={() => setShowSupplyForm(false)}><X size={20} className="text-gray-400" /></button>
            </div>
            <form onSubmit={handleSaveSupply} className="space-y-4">
              <input type="text" placeholder={t('supplyName')} value={supplyForm.name}
                onChange={(e) => setSupplyForm({ ...supplyForm, name: e.target.value })}
                className="w-full px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand" required />
              {!editingSupply && (
                <>
                  <select value={supplyForm.base_unit}
                    onChange={(e) => setSupplyForm({ ...supplyForm, base_unit: e.target.value as SupplyUnit })}
                    className="w-full px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand bg-card">
                    {SUPPLY_UNITS.map((u) => <option key={u} value={u}>{u}</option>)}
                  </select>
                  <input type="number" step="any" min="0" placeholder={t('stock')} value={supplyForm.stock_quantity}
                    onChange={(e) => setSupplyForm({ ...supplyForm, stock_quantity: e.target.value })}
                    className="w-full px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand" required />
                </>
              )}
              <input type="number" step="any" min="0" placeholder={t('threshold')} value={supplyForm.low_stock_threshold}
                onChange={(e) => setSupplyForm({ ...supplyForm, low_stock_threshold: e.target.value })}
                className="w-full px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand" />
              <Button type="submit" className="w-full">{tCommon('save')}</Button>
            </form>
          </div>
        </div>
      )}

      {movementSupply && (
        <div className="fixed inset-0 bg-black/50 flex items-center justify-center z-50">
          <div className="bg-card rounded-2xl p-6 w-full max-w-sm">
            <div className="flex justify-between items-center mb-4">
              <h2 className="text-lg font-bold">{t('recordMovement')}</h2>
              <button onClick={() => setMovementSupply(null)}><X size={20} className="text-gray-400" /></button>
            </div>
            <p className="text-sm text-muted-foreground mb-4">{movementSupply.name}</p>
            <form onSubmit={handleRecordMovement} className="space-y-4">
              <select value={movementForm.movement_type}
                onChange={(e) => setMovementForm({ ...movementForm, movement_type: e.target.value })}
                className="w-full px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand bg-card">
                <option value="receive">{t('receive')}</option>
                <option value="count">{t('count')}</option>
                <option value="adjustment">{t('adjustment')}</option>
                <option value="waste">{t('waste')}</option>
              </select>
              <div className="flex gap-2">
                <input type="number" step="any" min={movementForm.movement_type === 'adjustment' ? undefined : 0} placeholder={t('quantity')} value={movementForm.quantity}
                  onChange={(e) => setMovementForm({ ...movementForm, quantity: e.target.value })}
                  className="flex-1 px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand" required />
                <select value={movementForm.unit}
                  onChange={(e) => setMovementForm({ ...movementForm, unit: e.target.value as SupplyUnit })}
                  className="px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand bg-card">
                  {SUPPLY_UNITS.map((u) => <option key={u} value={u}>{u}</option>)}
                </select>
              </div>
              <input type="text" placeholder={t('reason')} value={movementForm.reason}
                onChange={(e) => setMovementForm({ ...movementForm, reason: e.target.value })}
                className="w-full px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand"
                required={movementForm.movement_type === 'adjustment' || movementForm.movement_type === 'waste'} />
              <Button type="submit" className="w-full">{tCommon('save')}</Button>
            </form>
          </div>
        </div>
      )}

      {showRecipeForm && (
        <div className="fixed inset-0 bg-black/50 flex items-center justify-center z-50">
          <div className="bg-card rounded-2xl p-6 w-full max-w-md max-h-[85vh] overflow-y-auto">
            <div className="flex justify-between items-center mb-4">
              <h2 className="text-lg font-bold">{editingRecipe ? t('editRecipe') : t('addRecipe')}</h2>
              <button onClick={() => setShowRecipeForm(false)}><X size={20} className="text-gray-400" /></button>
            </div>
            <form onSubmit={handleSaveRecipe} className="space-y-4">
              <select value={recipeForm.product_id}
                onChange={(e) => setRecipeForm({ ...recipeForm, product_id: e.target.value })}
                className="w-full px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand bg-card"
                required disabled={Boolean(editingRecipe)}>
                <option value="">{t('product')}</option>
                {products.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
              </select>
              <input type="number" step="any" min="0.00000001" placeholder={t('yield')} value={recipeForm.yield_quantity}
                onChange={(e) => setRecipeForm({ ...recipeForm, yield_quantity: e.target.value })}
                className="w-full px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand" required />

              <div>
                <div className="flex items-center justify-between mb-2">
                  <span className="text-sm font-medium text-foreground">{t('components')}</span>
                  <Button type="button" variant="outline" size="sm"
                    onClick={() => setRecipeForm({
                      ...recipeForm,
                      items: [...recipeForm.items, { supply_id: supplies[0]?.id || '', quantity: '1', unit: (supplies[0]?.base_unit || 'each') as SupplyUnit }],
                    })}>
                    <Plus size={14} /> {t('addComponent')}
                  </Button>
                </div>
                {recipeForm.items.map((item, index) => (
                  <div key={index} className="flex gap-2 mb-2">
                    <select value={item.supply_id}
                      onChange={(e) => {
                        const items = [...recipeForm.items];
                        const targetSupply = supplies.find((s) => s.id === e.target.value);
                        items[index] = {
                          ...items[index],
                          supply_id: e.target.value,
                          unit: (targetSupply?.base_unit || 'each') as SupplyUnit,
                        };
                        setRecipeForm({ ...recipeForm, items });
                      }}
                      className="flex-1 min-w-0 px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand bg-card">
                      <option value="">{t('supply')}</option>
                      {supplies.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
                    </select>
                    <input type="number" step="any" min="0.00000001" placeholder={t('quantity')} value={item.quantity}
                      onChange={(e) => {
                        const items = [...recipeForm.items];
                        items[index] = { ...items[index], quantity: e.target.value };
                        setRecipeForm({ ...recipeForm, items });
                      }}
                      className="w-24 px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand" required />
                    <select value={item.unit}
                      onChange={(e) => {
                        const items = [...recipeForm.items];
                        items[index] = { ...items[index], unit: e.target.value as SupplyUnit };
                        setRecipeForm({ ...recipeForm, items });
                      }}
                      className="px-3 py-2 border rounded-lg outline-none focus:ring-2 focus:ring-brand bg-card">
                      {SUPPLY_UNITS.map((u) => <option key={u} value={u}>{u}</option>)}
                    </select>
                    <Button type="button" variant="ghost" size="icon-sm"
                      onClick={() => setRecipeForm({ ...recipeForm, items: recipeForm.items.filter((_, i) => i !== index) })}>
                      <X size={14} />
                    </Button>
                  </div>
                ))}
              </div>
              <Button type="submit" className="w-full" disabled={recipeForm.items.length === 0}>{tCommon('save')}</Button>
            </form>
          </div>
        </div>
      )}

      {deletingSupply && (
        <div className="fixed inset-0 bg-black/50 flex items-center justify-center z-50">
          <div className="bg-card rounded-2xl p-6 w-full max-w-sm">
            <h2 className="text-lg font-bold mb-2">{tCommon('delete')}</h2>
            <p className="text-sm text-muted-foreground mb-4">{t('confirmDeleteSupply', { name: deletingSupply.name })}</p>
            <div className="flex gap-2 justify-end">
              <Button variant="outline" onClick={() => setDeletingSupply(null)}>{tCommon('cancel')}</Button>
              <Button variant="destructive" onClick={handleDeleteSupply}>{tCommon('delete')}</Button>
            </div>
          </div>
        </div>
      )}

      {deletingRecipe && (
        <div className="fixed inset-0 bg-black/50 flex items-center justify-center z-50">
          <div className="bg-card rounded-2xl p-6 w-full max-w-sm">
            <h2 className="text-lg font-bold mb-2">{tCommon('delete')}</h2>
            <p className="text-sm text-muted-foreground mb-4">{t('confirmDeleteRecipe', { name: deletingRecipe.product_name || deletingRecipe.product_id })}</p>
            <div className="flex gap-2 justify-end">
              <Button variant="outline" onClick={() => setDeletingRecipe(null)}>{tCommon('cancel')}</Button>
              <Button variant="destructive" onClick={handleDeleteRecipe}>{tCommon('delete')}</Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
