import type {
  ApplicationMenuEntry,
  DailySummary,
  ElectronAPI,
  ElectronActionResult,
  ElectronAppInfo,
  ElectronDbSafeFixesResult,
  ElectronIpcError,
  ElectronMasterPinStatus,
  ElectronPrinter,
  ElectronPrinterInput,
  ElectronStatus,
  HealthCheckReport,
  KdsInfo,
  UpdateFailureReason,
  UpdateStatus,
  WindowControlAction,
} from '@/types/electron';

export interface TauriInternalsLike {
  invoke: <T = unknown>(cmd: string, payload?: Record<string, unknown>) => Promise<T>;
  transformCallback?: (callback: (event: { payload: unknown }) => void, once?: boolean) => number;
  unregisterCallback?: (id: number) => void;
}

export interface TauriGlobalLike {
  event?: {
    listen: <T = unknown>(
      event: string,
      handler: (event: { payload: T }) => void,
    ) => Promise<() => void>;
  };
}

export interface TauriBridgeEnv {
  internals?: TauriInternalsLike;
  globalTauri?: TauriGlobalLike;
  userAgent?: string;
}

interface RasterIpcResponse {
  ok: boolean;
  data?: number[] | Uint8Array;
  rasterSelected?: boolean;
  rasterFailed?: boolean;
  warnings?: Array<{ field: string; text: string; message: string; kind?: string }>;
  error?: string;
}

interface UpdateStatusIpcResponse {
  status: UpdateStatus['status'];
  version?: string;
  percent?: number;
  reason?: UpdateFailureReason;
  error?: string;
  info: { version: string };
}

function getWindowTauriInternals(): TauriInternalsLike | undefined {
  if (typeof window === 'undefined') return undefined;
  const w = window as unknown as { __TAURI_INTERNALS__?: TauriInternalsLike };
  return w.__TAURI_INTERNALS__;
}

function getWindowGlobalTauri(): TauriGlobalLike | undefined {
  if (typeof window === 'undefined') return undefined;
  const w = window as unknown as { __TAURI__?: TauriGlobalLike };
  return w.__TAURI__;
}

export function isTauriRuntime(env?: TauriBridgeEnv): boolean {
  const internals = env?.internals ?? getWindowTauriInternals();
  return typeof internals?.invoke === 'function';
}

export function inferDesktopPlatform(userAgent?: string): string {
  const ua = (
    userAgent ?? (typeof navigator !== 'undefined' ? navigator.userAgent : '')
  ).toLowerCase();
  if (ua.includes('windows') || ua.includes('win32') || ua.includes('win64')) {
    return 'win32';
  }
  if (ua.includes('macintosh') || ua.includes('mac os') || ua.includes('darwin')) {
    return 'darwin';
  }
  return 'linux';
}

function subscribeTauriEvent<T>(
  eventName: string,
  callback: (payload: T) => void,
  env?: TauriBridgeEnv,
): () => void {
  const globalTauri = env?.globalTauri ?? getWindowGlobalTauri();
  const internals = env?.internals ?? getWindowTauriInternals();
  let disposed = false;
  let unlistenFn: (() => void) | null = null;

  if (typeof globalTauri?.event?.listen === 'function') {
    void globalTauri.event
      .listen<T>(eventName, (event) => {
        if (!disposed) callback(event.payload);
      })
      .then((unlisten) => {
        if (disposed) {
          unlisten();
        } else {
          unlistenFn = unlisten;
        }
      })
      .catch(() => {});
  } else if (
    typeof internals?.invoke === 'function' &&
    typeof internals.transformCallback === 'function'
  ) {
    const handlerId = internals.transformCallback((event) => {
      if (!disposed) callback(event.payload as T);
    });
    void internals
      .invoke<number>('plugin:event|listen', {
        event: eventName,
        target: { kind: 'Any' },
        handler: handlerId,
      })
      .then((eventId) => {
        if (disposed) {
          void internals.invoke('plugin:event|unlisten', { event: eventName, eventId }).catch(() => {});
          internals.unregisterCallback?.(handlerId);
        } else {
          unlistenFn = () => {
            void internals.invoke('plugin:event|unlisten', { event: eventName, eventId }).catch(() => {});
            internals.unregisterCallback?.(handlerId);
          };
        }
      })
      .catch(() => {
        internals.unregisterCallback?.(handlerId);
      });
  }

  return () => {
    disposed = true;
    if (unlistenFn) {
      unlistenFn();
      unlistenFn = null;
    }
  };
}

function normalizeRasterResponse(raw: RasterIpcResponse) {
  if (!raw.ok) {
    return {
      ok: false,
      rasterSelected: Boolean(raw.rasterSelected),
      rasterFailed: raw.rasterFailed ?? true,
      ...(raw.warnings ? { warnings: raw.warnings } : {}),
      ...(raw.error ? { error: raw.error } : {}),
    };
  }
  const bytes = raw.data instanceof Uint8Array
    ? raw.data
    : Array.isArray(raw.data)
      ? Uint8Array.from(raw.data)
      : undefined;
  return {
    ok: true,
    ...(bytes ? { data: bytes } : {}),
    rasterSelected: raw.rasterSelected ?? true,
    rasterFailed: Boolean(raw.rasterFailed),
    ...(raw.warnings ? { warnings: raw.warnings } : {}),
  };
}

function toIpcError(err: unknown): ElectronIpcError {
  return { error: err instanceof Error ? err.message : String(err) };
}

export function createTauriElectronApi(env?: TauriBridgeEnv): ElectronAPI {
  const invoke = async <T = unknown>(
    cmd: string,
    payload: Record<string, unknown> = {},
  ): Promise<T> => {
    const internals = env?.internals ?? getWindowTauriInternals();
    if (!internals || typeof internals.invoke !== 'function') {
      throw new Error('Tauri runtime IPC is unavailable');
    }
    return internals.invoke<T>(cmd, payload);
  };

  let resolvedPlatform = inferDesktopPlatform(env?.userAgent);

  const api: ElectronAPI = {
    get platform() {
      return resolvedPlatform;
    },

    onMenuAction(callback: (action: string) => void) {
      return subscribeTauriEvent<string>('menu-action', callback, env);
    },

    async getApplicationMenu(locale?: string) {
      try {
        return await invoke<{ entries: ApplicationMenuEntry[] } | ElectronIpcError>(
          'desktop_get_application_menu',
          { locale: locale ?? null },
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async setApplicationMenuLocale(locale: string) {
      try {
        return await invoke<{ success: boolean; entries?: ApplicationMenuEntry[] } | ElectronIpcError>(
          'desktop_set_application_menu_locale',
          { locale },
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async openApplicationMenu(key: string, x: number, y: number) {
      try {
        return await invoke<ElectronActionResult | ElectronIpcError>(
          'desktop_open_application_menu',
          { key, x, y },
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async windowAction(action: WindowControlAction) {
      try {
        return await invoke<ElectronActionResult | ElectronIpcError>(
          'desktop_window_action',
          { action },
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async getWindowState() {
      try {
        return await invoke<{ isMaximized: boolean; isFullScreen: boolean }>(
          'desktop_get_window_state',
        );
      } catch {
        return { isMaximized: false, isFullScreen: false };
      }
    },

    onWindowStateChanged(callback: (state: { isMaximized: boolean; isFullScreen: boolean }) => void) {
      return subscribeTauriEvent<{ isMaximized: boolean; isFullScreen: boolean }>(
        'window-state-changed',
        callback,
        env,
      );
    },

    async backupDatabase(pin?: string) {
      try {
        return await invoke<{ success: boolean; path?: string; error?: string }>(
          'desktop_backup_database',
          { pin: pin ?? null },
        );
      } catch (err) {
        return { success: false, error: err instanceof Error ? err.message : String(err) };
      }
    },

    async restoreBackup(pin?: string, backupPath?: string) {
      try {
        return await invoke<{ success: boolean; error?: string }>(
          'desktop_restore_backup',
          { pin: pin ?? null, backupPath: backupPath ?? null },
        );
      } catch (err) {
        return { success: false, error: err instanceof Error ? err.message : String(err) };
      }
    },

    async dbHealthCheck() {
      try {
        return await invoke<HealthCheckReport | { error: string }>('desktop_db_health_check');
      } catch (err) {
        return toIpcError(err);
      }
    },

    async dbApplySafeFixes(findingIds?: string[]) {
      try {
        return await invoke<ElectronDbSafeFixesResult | ElectronIpcError>(
          'desktop_db_apply_safe_fixes',
          { findingIds: findingIds ?? null },
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async dbInitialize(pin: string, confirmationPhrase: string) {
      try {
        return await invoke<{ success: boolean; backupPath?: string; error?: string }>(
          'desktop_db_initialize',
          { pin, confirmationPhrase },
        );
      } catch (err) {
        return { success: false, error: err instanceof Error ? err.message : String(err) };
      }
    },

    async getMasterPinStatus() {
      try {
        return await invoke<ElectronMasterPinStatus | ElectronIpcError>(
          'desktop_get_master_pin_status',
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async getSettings() {
      try {
        return await invoke<Record<string, string | null> | ElectronIpcError>(
          'desktop_get_settings',
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async setSetting(key: string, value: string) {
      try {
        return await invoke<ElectronActionResult | ElectronIpcError>(
          'desktop_set_setting',
          { key, value },
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async setThemeEffective(isDark: boolean) {
      try {
        return await invoke<ElectronActionResult | ElectronIpcError>(
          'desktop_set_theme_effective',
          { isDark },
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async getKdsInfo() {
      try {
        return await invoke<KdsInfo | ElectronIpcError>('desktop_get_kds_info');
      } catch (err) {
        return toIpcError(err);
      }
    },

    async openKdsWindow() {
      try {
        await invoke<void>('desktop_open_kds_window');
      } catch (err) {
        return toIpcError(err);
      }
    },

    async getAppInfo() {
      try {
        const info = await invoke<ElectronAppInfo | ElectronIpcError>('desktop_get_app_info');
        if (info && !('error' in info) && typeof info.platform === 'string') {
          resolvedPlatform = info.platform;
        }
        return info;
      } catch (err) {
        return toIpcError(err);
      }
    },

    async getLogTail() {
      try {
        return await invoke<{ text: string; truncated: boolean } | ElectronIpcError>(
          'desktop_get_log_tail',
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async reportRendererError(report: {
      message?: string;
      stack?: string;
      digest?: string;
      route?: string;
    }) {
      try {
        return await invoke<ElectronActionResult>('desktop_report_renderer_error', { report });
      } catch (err) {
        return { success: false, error: err instanceof Error ? err.message : String(err) };
      }
    },

    async getPrinters() {
      try {
        return await invoke<ElectronPrinter[] | ElectronIpcError>('desktop_get_printers');
      } catch (err) {
        return toIpcError(err);
      }
    },

    async savePrinter(printer: ElectronPrinterInput) {
      try {
        return await invoke<ElectronActionResult | ElectronIpcError>(
          'desktop_save_printer',
          { printer },
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async rasterizePrintDocument(request: unknown) {
      try {
        const raw = await invoke<RasterIpcResponse>('desktop_rasterize_print_document', { request });
        return normalizeRasterResponse(raw);
      } catch (err) {
        return {
          ok: false,
          rasterSelected: false,
          rasterFailed: true,
          error: err instanceof Error ? err.message : String(err),
        };
      }
    },

    async rasterizeKotDocument(request: unknown) {
      try {
        const raw = await invoke<RasterIpcResponse>('desktop_rasterize_kot_document', { request });
        return normalizeRasterResponse(raw);
      } catch (err) {
        return {
          ok: false,
          rasterSelected: false,
          rasterFailed: true,
          error: err instanceof Error ? err.message : String(err),
        };
      }
    },

    async getDailySummary() {
      try {
        return await invoke<DailySummary | ElectronIpcError>('desktop_get_daily_summary');
      } catch (err) {
        return toIpcError(err);
      }
    },

    async getStatus() {
      try {
        return await invoke<ElectronStatus>('desktop_get_status');
      } catch {
        return {
          server: 'running',
          kdsServer: 'http://127.0.0.1:3002',
          serverApp: 'http://127.0.0.1:3003',
          memory: { heapUsed: 0, heapTotal: 0, rss: 0 },
          uptime: 0,
          port: 3001,
          titleBarMode: 'native-overlay',
        };
      }
    },

    async openWhatsAppShare(url: string) {
      try {
        return await invoke<ElectronActionResult | ElectronIpcError>(
          'desktop_open_whatsapp_share',
          { url },
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    async windowReady(payload: { epoch: number }) {
      try {
        return await invoke<ElectronActionResult | ElectronIpcError>(
          'desktop_window_ready',
          { payload },
        );
      } catch (err) {
        return toIpcError(err);
      }
    },

    onUpdateStatus(callback: (status: UpdateStatus) => void) {
      return subscribeTauriEvent<UpdateStatus>('update-status', callback, env);
    },

    async getUpdateStatus() {
      try {
        return await invoke<UpdateStatusIpcResponse>('desktop_get_update_status');
      } catch (err) {
        return {
          status: 'check-failed',
          reason: 'unknown',
          error: err instanceof Error ? err.message : String(err),
          info: { version: '' },
        };
      }
    },

    async getBetaChannel() {
      try {
        return await invoke<boolean>('desktop_get_beta_channel');
      } catch {
        return false;
      }
    },

    async setBetaChannel(enabled: boolean) {
      try {
        return await invoke<ElectronActionResult>('desktop_set_beta_channel', { enabled });
      } catch (err) {
        return { success: false, error: err instanceof Error ? err.message : String(err) };
      }
    },

    async checkForUpdates() {
      await invoke<void>('desktop_check_for_updates');
    },

    async restartAndInstall(pin?: string) {
      try {
        return await invoke<ElectronActionResult>('desktop_restart_and_install', {
          pin: pin ?? null,
        });
      } catch (err) {
        return { success: false, error: err instanceof Error ? err.message : String(err) };
      }
    },
  };

  return api;
}

export function installTauriElectronApi(env?: TauriBridgeEnv): boolean {
  if (typeof window === 'undefined') return false;
  if (window.electronAPI) return true;
  if (!isTauriRuntime(env)) return false;
  window.electronAPI = createTauriElectronApi(env);
  return true;
}

// Auto-initialize synchronously when loaded inside a Tauri WebView so
// useSyncExternalStore consumers see window.electronAPI on initial render.
if (typeof window !== 'undefined') {
  installTauriElectronApi();
}
