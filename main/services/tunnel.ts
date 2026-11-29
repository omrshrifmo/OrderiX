import { spawn, type ChildProcess } from 'node:child_process';
import QRCode from 'qrcode';
import { getSettingValue, setSettingValue } from '../db';
import { broadcastWsEvent } from './kds';
import { sendMessage as sendWhatsappMessage } from './whatsapp';

export interface TunnelState {
  enabled: boolean;
  status: 'disabled' | 'stopped' | 'starting' | 'running' | 'killed' | 'error';
  killSwitchActive: boolean;
  subdomain: string;
  publicUrl: string | null;
  customerAppUrl: string | null;
  whatsappShareUrl: string | null;
  qrDataUrl: string | null;
  lastConnectedAt: string | null;
  retryCount: number;
  errorMessage?: string;
}

let activeProcess: ChildProcess | null = null;
let detectedPublicUrl: string | null = null;
let cachedQrDataUrl: string | null = null;
let lastConnectedTime: string | null = null;
let currentErrorMessage: string | undefined = undefined;
let retryCount = 0;
let retryTimer: ReturnType<typeof setTimeout> | null = null;
let manualStopped = false;

function broadcastTunnelUpdate(state: TunnelState): void {
  try {
    broadcastWsEvent('tunnel_updated', state);
  } catch {
    // WebSocket hub may not be initialized in isolated unit tests
  }
}

async function refreshQrForUrl(url: string | null): Promise<void> {
  if (!url) {
    cachedQrDataUrl = null;
    return;
  }
  try {
    cachedQrDataUrl = await QRCode.toDataURL(`${url}/customer-app`, { margin: 1, width: 240 });
  } catch {
    cachedQrDataUrl = null;
  }
}

async function dispatchTunnelLinkToOwner(publicUrl: string | null): Promise<void> {
  if (!publicUrl) return;
  const ownerPhone = (
    getSettingValue('owner_whatsapp_number') ||
    getSettingValue('owner_phone') ||
    getSettingValue('whatsapp_owner_number') ||
    ''
  ).trim();
  if (!ownerPhone) return;

  const storeName = getSettingValue('business_name') || 'OrderiX';
  const customerAppUrl = `${publicUrl}/customer-app`;
  const body = `${storeName} — Protected Remote Access is online: ${customerAppUrl}`;

  try {
    await sendWhatsappMessage({
      phoneE164: ownerPhone,
      body,
      billId: null,
      customerId: null,
      kind: 'auto_followup',
      userId: 'system',
    });
  } catch {
    // Non-fatal: WhatsApp sidecar may be offline or unconfigured
  }
}

export class TunnelService {
  static getStatus(): TunnelState {
    const enabled = getSettingValue('tunnel_enabled') === '1';
    const killSwitch = getSettingValue('tunnel_kill_switch') === '1';
    const subdomain = getSettingValue('tunnel_subdomain') || '';

    let status: TunnelState['status'] = 'disabled';
    if (killSwitch) {
      status = 'killed';
    } else if (!enabled) {
      status = 'disabled';
    } else if (activeProcess && detectedPublicUrl) {
      status = 'running';
    } else if (activeProcess) {
      status = 'starting';
    } else if (currentErrorMessage) {
      status = 'error';
    } else {
      status = 'stopped';
    }

    const publicUrl = detectedPublicUrl || (activeProcess && subdomain ? `https://${subdomain}` : null);
    const customerAppUrl = publicUrl ? `${publicUrl}/customer-app` : null;
    const storeName = getSettingValue('business_name') || 'OrderiX';
    const whatsappShareUrl = customerAppUrl
      ? `https://wa.me/?text=${encodeURIComponent(`Order online from ${storeName}: ${customerAppUrl}`)}`
      : null;

    return {
      enabled,
      status,
      killSwitchActive: killSwitch,
      subdomain,
      publicUrl,
      customerAppUrl,
      whatsappShareUrl,
      qrDataUrl: cachedQrDataUrl,
      lastConnectedAt: lastConnectedTime,
      retryCount,
      errorMessage: currentErrorMessage,
    };
  }

  static async startTunnel(): Promise<TunnelState> {
    const status = this.getStatus();
    if (status.killSwitchActive) {
      throw new Error('Tunnel is blocked by emergency kill switch. Reset kill switch before starting.');
    }
    if (!status.enabled) {
      throw new Error('Tunnel is not enabled in settings. Owner must enable remote access first.');
    }

    if (activeProcess) {
      return this.getStatus();
    }

    manualStopped = false;
    if (retryTimer) {
      clearTimeout(retryTimer);
      retryTimer = null;
    }

    const token = (getSettingValue('tunnel_token') || '').trim();
    const port = Number(process.env.PORT || 3001);
    const args = token
      ? ['tunnel', '--no-autoupdate', 'run', '--token', token]
      : ['tunnel', '--no-autoupdate', '--protocol', 'http2', '--url', `http://127.0.0.1:${port}`];

    return new Promise((resolve, reject) => {
      let settled = false;
      currentErrorMessage = undefined;
      detectedPublicUrl = token && status.subdomain ? `https://${status.subdomain}` : null;

      try {
        const child = spawn('cloudflared', args, { stdio: ['ignore', 'pipe', 'pipe'] });
        activeProcess = child;

        const handleLine = (chunk: Buffer) => {
          const text = chunk.toString('utf8');
          const match = /https:\/\/[a-z0-9-]+\.trycloudflare\.com/i.exec(text);
          if (match) {
            detectedPublicUrl = match[0];
            lastConnectedTime = new Date().toISOString();
            retryCount = 0;
            currentErrorMessage = undefined;
            void refreshQrForUrl(detectedPublicUrl).then(() => {
              broadcastTunnelUpdate(TunnelService.getStatus());
            });
            void dispatchTunnelLinkToOwner(detectedPublicUrl);
            if (!settled) {
              settled = true;
              resolve(TunnelService.getStatus());
            }
          }
        };

        child.stdout?.on('data', handleLine);
        child.stderr?.on('data', handleLine);

        child.on('error', (err: Error) => {
          activeProcess = null;
          detectedPublicUrl = null;
          currentErrorMessage = `cloudflared launch error: ${err.message}`;
          broadcastTunnelUpdate(TunnelService.getStatus());
          if (!settled) {
            settled = true;
            reject(err);
          }
        });

        child.on('exit', (code) => {
          activeProcess = null;
          if (!manualStopped && getSettingValue('tunnel_kill_switch') !== '1' && getSettingValue('tunnel_enabled') === '1') {
            retryCount += 1;
            const delayMs = Math.min(30000, 1000 * Math.pow(2, Math.min(retryCount, 5)));
            currentErrorMessage = `cloudflared exited (code ${code}); retrying in ${Math.round(delayMs / 1000)}s`;
            broadcastTunnelUpdate(TunnelService.getStatus());
            retryTimer = setTimeout(() => {
              void TunnelService.startTunnel().catch(() => {});
            }, delayMs);
          }
        });

        // For named token tunnels, Resolve cleanly after spawn check
        setTimeout(() => {
          if (!settled) {
            settled = true;
            if (token && detectedPublicUrl) {
              lastConnectedTime = new Date().toISOString();
              void refreshQrForUrl(detectedPublicUrl);
              void dispatchTunnelLinkToOwner(detectedPublicUrl);
            }
            resolve(TunnelService.getStatus());
          }
        }, token ? 1500 : 4000);
      } catch (err: unknown) {
        const msg = err instanceof Error ? err.message : String(err);
        currentErrorMessage = msg;
        activeProcess = null;
        if (!settled) {
          settled = true;
          reject(err);
        }
      }
    });
  }

  static stopTunnel(): TunnelState {
    manualStopped = true;
    if (retryTimer) {
      clearTimeout(retryTimer);
      retryTimer = null;
    }
    if (activeProcess) {
      try {
        activeProcess.kill('SIGTERM');
      } catch {
        // ignore
      }
      activeProcess = null;
    }
    detectedPublicUrl = null;
    cachedQrDataUrl = null;
    const state = this.getStatus();
    broadcastTunnelUpdate(state);
    return state;
  }

  static emergencyKill(): TunnelState {
    setSettingValue('tunnel_kill_switch', '1');
    setSettingValue('tunnel_enabled', '0');
    currentErrorMessage = 'Emergency kill switch activated by owner.';
    return this.stopTunnel();
  }

  static resetKillSwitch(): TunnelState {
    setSettingValue('tunnel_kill_switch', '0');
    currentErrorMessage = undefined;
    retryCount = 0;
    const state = this.getStatus();
    broadcastTunnelUpdate(state);
    return state;
  }
}
