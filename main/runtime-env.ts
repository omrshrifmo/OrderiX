import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { execFile } from 'node:child_process';

function resolveDefaultDataDir(): string {
  const override = process.env.ORDERIX_DATA_DIR || process.env.FLOCAFE_DATA_DIR;
  if (override && override.trim()) {
    return path.resolve(override.trim());
  }
  if (process.platform === 'win32' && process.env.APPDATA) {
    return path.join(process.env.APPDATA, 'OrderiX');
  }
  return path.join(os.homedir(), '.config', 'OrderiX');
}

export const runtimeApp = {
  get isPackaged(): boolean {
    return process.env.ORDERIX_PACKAGED === '1';
  },
  isReady(): boolean {
    return true;
  },
  getVersion(): string {
    return '6.2.0';
  },
  getName(): string {
    return 'OrderiX';
  },
  getAppPath(): string {
    return path.resolve(__dirname, '..');
  },
  getLocaleCountryCode(): string {
    const lang = process.env.LC_ALL || process.env.LANG || Intl.DateTimeFormat().resolvedOptions().locale || '';
    const match = /[_-]([A-Za-z]{2})(?:\b|\.)/.exec(lang);
    return match ? match[1].toUpperCase() : '';
  },
  getLocale(): string {
    return process.env.LC_ALL || process.env.LANG || Intl.DateTimeFormat().resolvedOptions().locale || 'en-US';
  },
  getPath(name: string): string {
    const userData = resolveDefaultDataDir();
    switch (name) {
      case 'userData':
        return userData;
      case 'appData':
        return path.dirname(userData);
      case 'documents':
        return path.join(os.homedir(), 'Documents');
      case 'temp':
        return os.tmpdir();
      case 'logs':
        return path.join(userData, 'logs');
      case 'home':
        return os.homedir();
      default:
        return userData;
    }
  },
  on(_event: string, _listener: (...args: unknown[]) => void): void {
    // Lifecycle managed by Tauri 2 host / Node CLI
  },
  quit(): void {
    process.exit(0);
  },
  exit(code = 0): void {
    process.exit(code);
  },
};

function getKeyMaterialPath(): string {
  return path.join(runtimeApp.getPath('userData'), '.orderix-keystore.key');
}

function getOrCreateMasterKey(): Buffer {
  const keyPath = getKeyMaterialPath();
  if (fs.existsSync(keyPath)) {
    const raw = fs.readFileSync(keyPath);
    if (raw.length === 32) return raw;
  }
  fs.mkdirSync(path.dirname(keyPath), { recursive: true });
  const key = crypto.randomBytes(32);
  fs.writeFileSync(keyPath, key, { mode: 0o600 });
  return key;
}

export const runtimeSafeStorage = {
  isEncryptionAvailable(): boolean {
    return true;
  },
  getSelectedStorageBackend(): string {
    return 'orderix-aes256-gcm';
  },
  encryptString(plainText: string): Buffer {
    const key = getOrCreateMasterKey();
    const iv = crypto.randomBytes(12);
    const cipher = crypto.createCipheriv('aes-256-gcm', key, iv);
    const enc = Buffer.concat([cipher.update(plainText, 'utf8'), cipher.final()]);
    const tag = cipher.getAuthTag();
    return Buffer.concat([Buffer.from('ORX1'), iv, tag, enc]);
  },
  decryptString(encrypted: Buffer): string {
    if (!Buffer.isBuffer(encrypted) || encrypted.length < 32 || !encrypted.subarray(0, 4).equals(Buffer.from('ORX1'))) {
      throw new Error('Invalid encrypted payload format');
    }
    const key = getOrCreateMasterKey();
    const iv = encrypted.subarray(4, 16);
    const tag = encrypted.subarray(16, 32);
    const body = encrypted.subarray(32);
    const decipher = crypto.createDecipheriv('aes-256-gcm', key, iv);
    decipher.setAuthTag(tag);
    return Buffer.concat([decipher.update(body), decipher.final()]).toString('utf8');
  },
};

export const runtimeShell = {
  openExternal(url: string): Promise<void> {
    return new Promise((resolve, reject) => {
      let parsed: URL;
      try {
        parsed = new URL(url);
      } catch (err) {
        reject(err);
        return;
      }
      if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
        reject(new Error(`Blocked external URL scheme: ${parsed.protocol}`));
        return;
      }
      const cmd = process.platform === 'win32' ? 'rundll32' : process.platform === 'darwin' ? 'open' : 'xdg-open';
      const args = process.platform === 'win32' ? ['url.dll,FileProtocolHandler', parsed.toString()] : [parsed.toString()];
      execFile(cmd, args, (err) => {
        if (err) reject(err);
        else resolve();
      });
    });
  },
  openPath(targetPath: string): Promise<string> {
    return new Promise((resolve) => {
      const cmd = process.platform === 'win32' ? 'explorer' : process.platform === 'darwin' ? 'open' : 'xdg-open';
      execFile(cmd, [targetPath], (err) => {
        resolve(err ? err.message : '');
      });
    });
  },
};

function appendLog(level: string, args: unknown[]): void {
  const line = `[${new Date().toISOString()}] [${level}] ${args.map((a) => (typeof a === 'string' ? a : JSON.stringify(a))).join(' ')}`;
  if (level === 'error') console.error(line);
  else if (level === 'warn') console.warn(line);
  else if (level === 'debug') console.debug(line);
  else console.info(line);
}

export const runtimeLog = {
  info: (...args: unknown[]): void => appendLog('info', args),
  warn: (...args: unknown[]): void => appendLog('warn', args),
  error: (...args: unknown[]): void => appendLog('error', args),
  debug: (...args: unknown[]): void => appendLog('debug', args),
  log: (...args: unknown[]): void => appendLog('info', args),
  transports: {
    file: {
      level: 'info',
      maxSize: 1024 * 1024,
      getFile: (): { path: string; readLines: () => string[] } => {
        const logPath = path.join(runtimeApp.getPath('logs'), 'main.log');
        return {
          path: logPath,
          readLines: () => (fs.existsSync(logPath) ? fs.readFileSync(logPath, 'utf8').split('\n') : []),
        };
      },
    },
    console: { level: 'info' },
  },
};

export function getResourcesPath(): string {
  if (process.env.ORDERIX_RESOURCES_PATH) return process.env.ORDERIX_RESOURCES_PATH;
  const legacy = (process as { resourcesPath?: string }).resourcesPath;
  if (legacy) return legacy;
  return path.resolve(__dirname, '..');
}
