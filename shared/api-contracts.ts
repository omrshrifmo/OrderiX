/**
 * Canonical Shared Backend <-> Frontend Typed API Contracts for OrderiX v5.0.0.
 * Enforced at compile time across main/ Express/Axum handlers and frontend/src/.
 */

export type WorkspaceId =
  | 'pos-floor'
  | 'cash-shifts'
  | 'inventory-bom'
  | 'finance-pnl'
  | 'team-safety'
  | 'owner-pulse';

export interface MenuEngineeringMatrixItem {
  product_id: string;
  product_name: string;
  category: string;
  units_sold: number;
  revenue: number;
  cogs: number;
  gross_profit: number;
  margin_pct: number;
  quadrant: 'star' | 'plowhorse' | 'puzzle' | 'dog';
}

export interface AntiTheftAnomalyAlert {
  id: string;
  user_id: string | null;
  cashier_name: string | null;
  anomaly_type: string;
  severity: 'low' | 'medium' | 'high' | 'critical';
  summary: string;
  amount: number;
  created_at: string;
}

export interface OperationalAlert {
  id: string;
  category: 'stock' | 'haccp' | 'shrinkage' | 'license' | 'security';
  severity: 'info' | 'warning' | 'critical';
  title: string;
  detail: string;
  created_at: string;
}

export interface LicenseStatusContract {
  valid: boolean;
  key_format: 'orderix_v5' | 'legacy_flolic' | 'unactivated';
  edition: 'standard' | 'pro' | 'enterprise';
  tier: string | null;
  features: string[];
  hwid: string;
  registered_hwid?: string | null;
  activated_at?: number | null;
  expires_at?: number | null;
  remaining_ms?: number | null;
  reason?: string | null;
}

export interface RenewalBannerContract {
  visible: boolean;
  severity: 'info' | 'warning' | 'urgent';
  days_remaining: number | null;
  message: string;
  cta_label: string;
}

export interface OwnerPulseResponse {
  live_net_sales: number;
  orders_today: number;
  cash_in_safe: number;
  estimated_bom_cogs: number;
  gross_margin_pct: number;
  margin_leaks: Array<{
    product_id: string;
    product_name: string;
    food_cost_pct: number;
    target_food_cost_pct: number;
    leak_amount: number;
  }>;
  matrix: MenuEngineeringMatrixItem[];
  benchmarks: {
    avg_ticket: number;
    avg_food_cost_pct: number;
    avg_table_turn_minutes: number;
    last_stocktake_shrinkage: number;
    last_stocktake_code: string | null;
  };
  operational_alerts: OperationalAlert[];
  anti_theft_anomalies: AntiTheftAnomalyAlert[];
  license: LicenseStatusContract;
  renewal_banner: RenewalBannerContract;
  pos_snapshot: {
    captured_at: string | null;
    open_orders: number;
    active_tables: number;
    active_shift_id: number | null;
    image_data_url: string | null;
  };
}

export interface OrdersHistoryQueryContract {
  start_date?: string;
  end_date?: string;
  preset?: 'today' | 'yesterday' | '7d' | '30d' | 'this_year' | 'all' | 'custom';
  search?: string;
  status?: string;
  type?: string;
  payment_status?: string;
  before_id?: number;
  per_page?: number;
}

export interface LocalOrderHubTableQr {
  table_id: string;
  table_name: string;
  section_name: string | null;
  menu_url: string;
  qr_svg: string;
  qr_data_url: string;
}

export interface LocalOrderHubStatusResponse {
  enabled: boolean;
  public_base_url: string;
  tunnel_url: string | null;
  whatsapp_connected: boolean;
  table_qrs: LocalOrderHubTableQr[];
  supported_aggregators: Array<{
    provider: 'talabat' | 'elmenus' | 'instashop' | 'generic';
    webhook_path: string;
    configured: boolean;
  }>;
}

export interface WarmStandbyStatusResponse {
  role: 'primary' | 'standby';
  primary_url: string | null;
  last_synced_lsn: number;
  last_sync_at: string | null;
  healthy: boolean;
}
