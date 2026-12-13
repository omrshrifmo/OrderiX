import axios from 'axios';
import { enqueueOfflineMutation, registerThinClientReconnectSync } from './thin-client-queue';

let authRedirectInProgress = false;

// Base URL derived from window.location.origin so LAN clients connect to host IP.
declare module 'axios' {
  interface AxiosRequestConfig {
    /** Opt out of the global localized error toast (caller reports the error itself). */
    suppressErrorToast?: boolean;
  }
}

const api = axios.create({
  baseURL: typeof window !== 'undefined' ? `${window.location.origin}/api` : '/api',
  headers: {
    'Content-Type': 'application/json',
    'Accept': 'application/json',
  },
});

// Attach JWT token to every request
api.interceptors.request.use((config) => {
  if (typeof window !== 'undefined') {
    const token = localStorage.getItem('token');
    if (token) {
      config.headers.Authorization = `Bearer ${token}`;
    }
  }
  return config;
});

// Handle 401 responses
api.interceptors.response.use(
  (response) => response,
  (error) => {
    if (error.response?.status === 401 && typeof window !== 'undefined') {
      // KDS routes render inline login; avoid redirecting away to /auth/login.
      const isKdsPath = window.location.pathname.startsWith('/kds');
      localStorage.removeItem('token');
      if (isKdsPath) return Promise.reject(error);
      // Don't redirect when already on the login page — let the login handler show the error
      if (!window.location.pathname.includes('/auth/login') && !authRedirectInProgress) {
        authRedirectInProgress = true;
        localStorage.removeItem('tenant');
        window.location.href = '/auth/login';
      }
    }
    if (error.response?.status === 403 && error.response?.data?.code === 'permission_denied' && typeof window !== 'undefined') {
      window.dispatchEvent(new Event('flo:authorization-denied'));
    }
    if (error.response?.status === 402 && error.response?.data?.error === 'HARDWARE_LICENSE_LOCKED' && typeof window !== 'undefined') {
      window.dispatchEvent(new CustomEvent('flo:hardware-license-locked', { detail: error.response.data.licenseStatus }));
    }
    if (error.config && typeof window !== 'undefined' && !error.config.suppressErrorToast) {
      if (error.response?.status !== 401) {
        // Localized actionable toast (§3.3.3 registry); callers with their
        // own handling set `suppressErrorToast` on the request config.
        void import('./error-toast').then((m) =>
          m.showRegisteredErrorToast({
            status: error.response?.status ?? 0,
            code: error.response?.data?.code ?? error.response?.data?.error,
          }),
        ).catch(() => undefined);
      }
    }
    if (!error.response && error.config && typeof window !== 'undefined') {
      const method = String(error.config.method || '').toUpperCase();
      if (method === 'POST' || method === 'PUT' || method === 'PATCH' || method === 'DELETE') {
        const existingKey =
          (error.config.headers?.['Idempotency-Key'] as string | undefined) ||
          (error.config.headers?.['idempotency-key'] as string | undefined);
        void enqueueOfflineMutation({
          idempotencyKey: existingKey,
          method,
          url: String(error.config.url || ''),
          body: error.config.data ? JSON.parse(String(error.config.data)) : undefined,
        });
      }
    }
    return Promise.reject(error);
  }
);

if (typeof window !== 'undefined') {
  registerThinClientReconnectSync(async (entry, headers) => {
    try {
      const res = await api.request({
        method: entry.method,
        url: entry.url,
        data: entry.body,
        headers,
      });
      return { ok: res.status >= 200 && res.status < 300, status: res.status };
    } catch (err: unknown) {
      const status = (err as { response?: { status?: number } })?.response?.status ?? 0;
      return { ok: false, status };
    }
  });
}

export default api;

/**
 * Authenticated fetch for call sites that need raw Response semantics
 * (streaming text, blob downloads, fire-and-forget probes) instead of the
 * shared axios client. Attaches the same Bearer token the interceptor uses.
 * Public endpoints (login page probes, kiosk/pay-at-table `/api/public/*`)
 * should keep using bare fetch — they are auth-exempt server-side.
 */
export async function authFetch(input: string, init: RequestInit = {}): Promise<Response> {
  const token = typeof window !== 'undefined' ? localStorage.getItem('token') : null;
  const headers = new Headers(init.headers);
  if (token && !headers.has('Authorization')) {
    headers.set('Authorization', `Bearer ${token}`);
  }
  if (init.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }
  return fetch(input, { ...init, headers });
}
