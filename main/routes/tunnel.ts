import { Router, type Request, type Response } from 'express';
import { requirePermission } from '../services/authorization';
import { TunnelService } from '../services/tunnel';
import { setSettingValue } from '../db';

export const tunnelRoutes = Router();

// Tunnel status (polled or pushed over WebSocket 'tunnel_updated', zero SSE)
tunnelRoutes.get('/status', requirePermission('mobile-access.manage'), (_req: Request, res: Response) => {
  res.json(TunnelService.getStatus());
});

// Configure tunnel
tunnelRoutes.post('/config', requirePermission('mobile-access.manage'), (req: Request, res: Response) => {
  try {
    const body = (req.body || {}) as { enabled?: boolean; subdomain?: string; token?: string };
    if (body.enabled !== undefined) {
      setSettingValue('tunnel_enabled', body.enabled ? '1' : '0');
    }
    if (body.subdomain !== undefined) {
      setSettingValue('tunnel_subdomain', String(body.subdomain).trim());
    }
    if (body.token !== undefined) {
      setSettingValue('tunnel_token', String(body.token).trim());
    }
    res.json(TunnelService.getStatus());
  } catch (error: unknown) {
    console.error('[API] Error configuring tunnel:', error);
    res.status(500).json({ error: 'Failed to configure tunnel' });
  }
});

// Start Cloudflare Quick/Named Tunnel
tunnelRoutes.post('/start', requirePermission('mobile-access.manage'), async (_req: Request, res: Response) => {
  try {
    const status = await TunnelService.startTunnel();
    res.json(status);
  } catch (error: unknown) {
    const msg = error instanceof Error ? error.message : 'Failed to start tunnel';
    console.error('[API] Error starting tunnel:', error);
    res.status(400).json({ error: msg });
  }
});

// Stop tunnel
tunnelRoutes.post('/stop', requirePermission('mobile-access.manage'), (_req: Request, res: Response) => {
  try {
    res.json(TunnelService.stopTunnel());
  } catch (error: unknown) {
    console.error('[API] Error stopping tunnel:', error);
    res.status(500).json({ error: 'Failed to stop tunnel' });
  }
});

// Emergency kill switch
tunnelRoutes.post('/kill', requirePermission('mobile-access.manage'), (_req: Request, res: Response) => {
  try {
    res.json(TunnelService.emergencyKill());
  } catch (error: unknown) {
    console.error('[API] Error triggering tunnel kill switch:', error);
    res.status(500).json({ error: 'Failed to trigger kill switch' });
  }
});

// Reset emergency kill switch
tunnelRoutes.post('/reset-kill', requirePermission('mobile-access.manage'), (_req: Request, res: Response) => {
  try {
    res.json(TunnelService.resetKillSwitch());
  } catch (error: unknown) {
    console.error('[API] Error resetting kill switch:', error);
    res.status(500).json({ error: 'Failed to reset kill switch' });
  }
});
