import { create } from 'zustand';
import api, { resolveApiUrl } from '@/lib/api';

export interface LicenseStatus {
  valid: boolean;
  reason?: 'not_activated' | 'hardware_mismatch' | 'license_expired' | 'clock_tamper_detected' | 'invalid_signature' | 'database_tamper' | string;
  hwid: string;
  tier?: string;
  tier_label?: string;
  activated_at?: number;
  expires_at?: number | null;
  remaining_ms?: number | null;
  requires_owner_override?: boolean;
  message?: string;
}

interface LicenseStore {
  status: LicenseStatus | null;
  loading: boolean;
  error: string | null;
  failedUrl: string | null;
  setStatus: (status: LicenseStatus) => void;
  fetchStatus: () => Promise<LicenseStatus | null>;
}

export const useLicenseStore = create<LicenseStore>((set) => ({
  status: null,
  loading: true,
  error: null,
  failedUrl: null,
  setStatus: (status) => set({ status, loading: false, error: null, failedUrl: null }),
  fetchStatus: async () => {
    const requestUrl = resolveApiUrl('/api/license/status');
    try {
      const res = await api.get('/license/status', { timeout: 10_000, suppressErrorToast: true });
      if (res.data) {
        set({ status: res.data, loading: false, error: null, failedUrl: null });
        return res.data;
      }
      set({ loading: false, error: 'Empty response from license status endpoint', failedUrl: requestUrl });
    } catch (err: unknown) {
      const error = err as {
        message?: string;
        response?: { status?: number; data?: { licenseStatus?: LicenseStatus; error?: string; message?: string } };
      };
      if (error.response?.data?.licenseStatus) {
        set({ status: error.response.data.licenseStatus, loading: false, error: null, failedUrl: null });
        return error.response.data.licenseStatus;
      }
      const statusText = error.response?.status ? `HTTP ${error.response.status}: ` : '';
      const detail =
        error.response?.data?.message ||
        error.response?.data?.error ||
        error.message ||
        'Unable to reach OrderiX backend';
      set({ loading: false, error: `${statusText}${detail}`, failedUrl: requestUrl });
    }
    return null;
  },
}));
