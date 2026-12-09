import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  createTauriElectronApi,
  inferDesktopPlatform,
  installTauriElectronApi,
  isTauriRuntime,
  type TauriBridgeEnv,
} from '../frontend/src/lib/tauri-ipc';

function createMockTauriEnv(userAgent = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64)'): {
  env: TauriBridgeEnv;
  invocations: Array<{ cmd: string; payload: Record<string, unknown> }>;
  emitEvent: (eventName: string, payload: unknown) => void;
} {
  const invocations: Array<{ cmd: string; payload: Record<string, unknown> }> = [];
  const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();

  const env: TauriBridgeEnv = {
    userAgent,
    internals: {
      invoke: async <T = unknown>(cmd: string, payload: Record<string, unknown> = {}) => {
        invocations.push({ cmd, payload });
        switch (cmd) {
          case 'desktop_get_app_info':
            return { version: '6.1.1', name: 'OrderiX', electron: 'tauri-2', node: 'rust-core', platform: 'win32' } as T;
          case 'desktop_get_status':
            return {
              server: 'running',
              kdsServer: 'http://127.0.0.1:3002',
              serverApp: 'http://127.0.0.1:3003',
              memory: { heapUsed: 30, heapTotal: 64, rss: 30 },
              uptime: 42,
              port: 3001,
              titleBarMode: 'native-overlay',
              titleBarEpoch: 1,
              titleBarDocumentNonce: 'nonce-1',
              effectiveTheme: 'dark',
            } as T;
          case 'desktop_get_window_state':
            return { isMaximized: true, isFullScreen: false } as T;
          case 'desktop_window_action':
          case 'desktop_window_ready':
          case 'desktop_set_theme_effective':
          case 'desktop_open_whatsapp_share':
          case 'desktop_open_application_menu':
          case 'desktop_report_renderer_error':
          case 'desktop_set_setting':
          case 'desktop_set_beta_channel':
          case 'desktop_restart_and_install':
          case 'desktop_save_printer':
            return { success: true } as T;
          case 'desktop_get_application_menu':
            return { entries: [{ key: 'file', label: 'File' }] } as T;
          case 'desktop_set_application_menu_locale':
            return { success: true, entries: [{ key: 'file', label: 'ملف' }] } as T;
          case 'desktop_rasterize_print_document':
          case 'desktop_rasterize_kot_document':
            return { ok: true, data: [0x1b, 0x40, 0x1d, 0x76, 0x30], rasterSelected: true, rasterFailed: false, warnings: [] } as T;
          case 'desktop_backup_database':
            return { success: true, path: 'C:\\Backups\\orderix.orxbak' } as T;
          case 'desktop_restore_backup':
            return { success: true } as T;
          case 'desktop_get_master_pin_status':
            return { available: true, isSet: true } as T;
          case 'desktop_get_log_tail':
            return { text: 'boot ok\n', truncated: false } as T;
          case 'desktop_get_settings':
            return { theme_mode: 'dark', language: 'ar' } as T;
          case 'desktop_get_update_status':
            return { status: 'up-to-date', info: { version: '6.1.1' } } as T;
          case 'desktop_get_beta_channel':
            return true as T;
          case 'desktop_check_for_updates':
          case 'desktop_open_kds_window':
            return undefined as T;
          case 'desktop_get_kds_info':
            return { url: 'http://127.0.0.1:3002', wsUrl: 'ws://127.0.0.1:3001/ws/kds', localIP: '127.0.0.1', port: 3002 } as T;
          case 'desktop_get_printers':
            return [] as T;
          case 'desktop_get_daily_summary':
            return { date: '2026-12-08', revenue: 100, bill_count: 2, covers: 2, pending_orders: 0 } as T;
          case 'desktop_db_health_check':
            return { generatedAt: '2026-12-08T00:00:00Z', liveSchemaVersion: 601, idealSchemaVersion: 601, findings: [], summary: { safeCount: 0, manualReviewCount: 0 } } as T;
          case 'desktop_db_apply_safe_fixes':
            return { applied: [], skipped: [], errors: [] } as T;
          case 'desktop_db_initialize':
            return { success: true, backupPath: '/tmp/pre-init.db' } as T;
          default:
            throw new Error(`Unexpected command: ${cmd}`);
        }
      },
    },
    globalTauri: {
      event: {
        listen: async <T = unknown>(eventName: string, handler: (event: { payload: T }) => void) => {
          const set = listeners.get(eventName) ?? new Set();
          set.add(handler as (event: { payload: unknown }) => void);
          listeners.set(eventName, set);
          return () => {
            set.delete(handler as (event: { payload: unknown }) => void);
          };
        },
      },
    },
  };

  return {
    env,
    invocations,
    emitEvent: (eventName: string, payload: unknown) => {
      for (const cb of listeners.get(eventName) ?? []) {
        cb({ payload });
      }
    },
  };
}

test('isTauriRuntime and inferDesktopPlatform detect desktop platforms accurately', () => {
  assert.equal(isTauriRuntime({}), false);
  assert.equal(isTauriRuntime(createMockTauriEnv().env), true);
  assert.equal(inferDesktopPlatform('Mozilla/5.0 (Windows NT 10.0)'), 'win32');
  assert.equal(inferDesktopPlatform('Mozilla/5.0 (Macintosh; Intel Mac OS X)'), 'darwin');
  assert.equal(inferDesktopPlatform('Mozilla/5.0 (X11; Linux x86_64)'), 'linux');
});

test('createTauriElectronApi implements all 28+ window.electronAPI members and routes commands', async () => {
  const { env, invocations, emitEvent } = createMockTauriEnv();
  const api = createTauriElectronApi(env);

  const requiredMembers = [
    'getAppInfo', 'checkForUpdates', 'getUpdateStatus', 'onUpdateStatus', 'restartAndInstall',
    'getBetaChannel', 'setBetaChannel', 'getStatus', 'platform', 'windowAction', 'getWindowState',
    'onWindowStateChanged', 'windowReady', 'getApplicationMenu', 'openApplicationMenu', 'onMenuAction',
    'rasterizePrintDocument', 'rasterizeKotDocument', 'backupDatabase', 'restoreBackup',
    'getMasterPinStatus', 'getLogTail', 'reportRendererError', 'getSettings', 'setThemeEffective',
    'openWhatsAppShare', 'setSetting', 'getKdsInfo', 'openKdsWindow', 'getPrinters', 'savePrinter',
    'getDailySummary', 'dbHealthCheck', 'dbApplySafeFixes', 'dbInitialize', 'setApplicationMenuLocale',
  ] as const;
  for (const key of requiredMembers) {
    assert.ok(api[key] !== undefined, `missing ElectronAPI member: ${key}`);
  }

  assert.equal(api.platform, 'win32');
  const appInfo = await api.getAppInfo();
  assert.ok(!('error' in appInfo) && appInfo.version === '6.1.1');

  await api.checkForUpdates();
  const upd = await api.getUpdateStatus();
  assert.equal(upd.status, 'up-to-date');
  assert.equal(await api.getBetaChannel(), true);
  assert.deepEqual(await api.setBetaChannel(false), { success: true });
  assert.deepEqual(await api.restartAndInstall('1234'), { success: true });

  const status = await api.getStatus();
  assert.equal(status.port, 3001);
  assert.equal(status.titleBarMode, 'native-overlay');
  assert.deepEqual(await api.windowAction('toggle-maximize'), { success: true });
  assert.deepEqual(await api.getWindowState?.(), { isMaximized: true, isFullScreen: false });
  assert.deepEqual(await api.windowReady({ epoch: 1 }), { success: true });

  const menu = await api.getApplicationMenu('en');
  assert.ok('entries' in menu && menu.entries[0]?.key === 'file');
  assert.deepEqual(await api.openApplicationMenu('file', 10, 40), { success: true });

  const billRaster = await api.rasterizePrintDocument({ document: {} });
  assert.equal(billRaster.ok, true);
  assert.ok(billRaster.data instanceof Uint8Array);
  assert.deepEqual(Array.from(billRaster.data), [0x1b, 0x40, 0x1d, 0x76, 0x30]);

  const kotRaster = await api.rasterizeKotDocument({ document: {} });
  assert.equal(kotRaster.ok, true);
  assert.ok(kotRaster.data instanceof Uint8Array);

  assert.deepEqual(await api.backupDatabase('1234'), { success: true, path: 'C:\\Backups\\orderix.orxbak' });
  assert.deepEqual(await api.restoreBackup('1234', '/tmp/b.orxbak'), { success: true });
  assert.deepEqual(await api.getMasterPinStatus(), { available: true, isSet: true });
  assert.deepEqual(await api.getLogTail(), { text: 'boot ok\n', truncated: false });
  assert.deepEqual(await api.reportRendererError?.({ message: 'boom', route: '/pos' }), { success: true });
  assert.deepEqual(await api.getSettings(), { theme_mode: 'dark', language: 'ar' });
  assert.deepEqual(await api.setThemeEffective(true), { success: true });
  assert.deepEqual(await api.openWhatsAppShare('https://wa.me/201000000000'), { success: true });

  // Event subscriptions receive emitted payloads and honor unsubscribe
  const receivedUpdates: string[] = [];
  const unsubUpdate = api.onUpdateStatus((s) => receivedUpdates.push(s.status));
  const receivedMenu: string[] = [];
  const unsubMenu = api.onMenuAction((a) => receivedMenu.push(a));
  const receivedWin: boolean[] = [];
  const unsubWin = api.onWindowStateChanged?.((st) => receivedWin.push(st.isMaximized));
  await new Promise((r) => setTimeout(r, 0));

  emitEvent('update-status', { status: 'downloading', percent: 45 });
  emitEvent('menu-action', 'backup-database');
  emitEvent('window-state-changed', { isMaximized: false, isFullScreen: false });

  assert.deepEqual(receivedUpdates, ['downloading']);
  assert.deepEqual(receivedMenu, ['backup-database']);
  assert.deepEqual(receivedWin, [false]);

  unsubUpdate();
  unsubMenu();
  unsubWin?.();
  emitEvent('menu-action', 'after-unsub');
  assert.deepEqual(receivedMenu, ['backup-database']);
  assert.ok(invocations.length >= 18);
});

test('installTauriElectronApi attaches window.electronAPI only in Tauri runtime without overwriting existing Electron preload', () => {
  const globalAny = globalThis as unknown as { window?: { electronAPI?: unknown; __TAURI_INTERNALS__?: unknown } };
  const prevWindow = globalAny.window;
  try {
    // Browser mode (no __TAURI_INTERNALS__): must stay undefined
    globalAny.window = {};
    assert.equal(installTauriElectronApi(), false);
    assert.equal(globalAny.window.electronAPI, undefined);

    // Tauri mode: installs window.electronAPI
    const { env } = createMockTauriEnv();
    globalAny.window = { __TAURI_INTERNALS__: env.internals };
    assert.equal(installTauriElectronApi(env), true);
    assert.ok(globalAny.window.electronAPI);

    // Existing Electron preload is never overwritten
    const sentinel = { platform: 'electron-sentinel' };
    globalAny.window = { electronAPI: sentinel, __TAURI_INTERNALS__: env.internals };
    assert.equal(installTauriElectronApi(env), true);
    assert.equal(globalAny.window.electronAPI, sentinel);
  } finally {
    if (prevWindow === undefined) {
      delete globalAny.window;
    } else {
      globalAny.window = prevWindow;
    }
  }
});
