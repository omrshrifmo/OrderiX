import express, { Express, Request, Response, NextFunction } from 'express';
import cors from 'cors';
import { rateLimit as expressRateLimit } from 'express-rate-limit';
import jwt from 'jsonwebtoken';
import * as http from 'http';
import * as path from 'path';
import * as fs from 'fs';
import { randomUUID } from 'node:crypto';
import { closeServerResources, createShutdownCancellationError, getHttpRequestSignal, installHttpShutdownTracking, trackHttpRequestWork } from './shutdown';
import { databaseMaintenanceMiddleware, getDatabase, isServerAppEnabled } from './db';
import { getJWTSecret } from './security/jwt-secret';
import { authRateLimit, staticRouteRateLimit, corsOptions, isTokenRevoked, isTokenStale, rateLimit, revokeToken } from './middleware/security';
import { getServerPort } from './server';
import { getDefaultServerAppPort, getServerAppPort as getActiveServerAppPort, setServerAppPort } from './server-app-state';
import { API_JSON_BODY_LIMIT } from './http-limits';
import { buildCspHeader } from './csp';
import { resolveContainedPath } from './lib/path-containment';
import { RegionalNotConfiguredError, resolveRegionalSnapshot } from './countries';
import { effectivePermissionRevision, hasPermission, resolveEffectivePermissions } from './services/authorization';
import { getResourcesPath } from './runtime-env';
import { licenseRoutes } from './routes/license';

let serverApp: http.Server | null = null;
let stopPromise: Promise<void> | null = null;
let startReject: ((error: Error) => void) | null = null;
let stopping = false;
const SERVER_APP_PORT = getDefaultServerAppPort();

type ServerAppUser = {
  userId: string;
  email?: string;
  role: string;
  iat?: number;
};

function normalizeEmail(email: unknown): string {
  return String(email || '').trim().toLowerCase();
}

export function isServerAppRunning(): boolean {
  return serverApp !== null;
}

function getStaticDir(): string | null {
  const candidates = [
    path.join(__dirname, '../../frontend/out'),
    path.join(getResourcesPath(), 'frontend-out'),
  ];

  for (const dir of candidates) {
    if (fs.existsSync(path.join(dir, 'index.html'))) return dir;
  }
  return null;
}

function rewriteNextExportPath(reqPath: string): string {
  const nextIndex = reqPath.indexOf('__next.');
  if (nextIndex === -1) return reqPath;

  const prefix = reqPath.substring(0, nextIndex + '__next.'.length);
  const rest = reqPath.substring(nextIndex + '__next.'.length);
  const lastDotIndex = rest.lastIndexOf('.');
  if (lastDotIndex === -1) return reqPath;

  return prefix + rest.substring(0, lastDotIndex).replace(/\./g, '/') + rest.substring(lastDotIndex);
}

function requireServerAppAuth(req: Request, res: Response, next: NextFunction) {
  if (!isServerAppEnabled()) return res.status(404).json({ error: 'Not found' });

  const authHeader = req.headers.authorization;
  if (!authHeader?.startsWith('Bearer ')) {
    return res.status(401).json({ error: 'No token provided' });
  }

  const token = authHeader.split(' ')[1];
  if (isTokenRevoked(token)) return res.status(401).json({ error: 'Invalid token' });

  try {
    const decoded = jwt.verify(token, getJWTSecret()) as any;
    const db = getDatabase();
    const user = db.prepare('SELECT id, email, role, tokens_valid_after FROM users WHERE id = ? AND is_active = 1').get(decoded.userId) as any;
    if (!user || isTokenStale(decoded.iat, user.tokens_valid_after)) {
      return res.status(401).json({ error: 'Invalid token' });
    }
    if (!hasPermission(user.id, 'server-app.use')) {
      return res.status(403).json({ error: 'Access denied. Only server, manager, or owner accounts allowed.', code: 'permission_denied' });
    }

    (req as any).user = {
      userId: user.id,
      email: user.email,
      role: user.role,
      iat: decoded.iat,
    } satisfies ServerAppUser;
    next();
  } catch {
    return res.status(401).json({ error: 'Invalid token' });
  }
}

async function forwardToMainApi(req: Request, res: Response, targetPath: string) {
  return trackHttpRequestWork(req, forwardToMainApiImpl(req, res, targetPath));
}

async function forwardToMainApiImpl(req: Request, res: Response, targetPath: string) {
  const target = new URL(`/api${targetPath}`, `http://127.0.0.1:${getServerPort()}`);
  for (const [key, value] of Object.entries(req.query)) {
    if (Array.isArray(value)) {
      value.forEach((entry) => target.searchParams.append(key, String(entry)));
    } else if (value !== undefined) {
      target.searchParams.set(key, String(value));
    }
  }

  try {
    const upstream = await fetch(target, {
      method: req.method,
      headers: {
        'Content-Type': 'application/json',
        ...(req.headers.authorization ? { Authorization: req.headers.authorization } : {}),
        ...(req.get('Idempotency-Key') ? { 'Idempotency-Key': req.get('Idempotency-Key')! } : {}),
      },
      body: ['GET', 'HEAD'].includes(req.method) ? undefined : JSON.stringify(req.body || {}),
      signal: getHttpRequestSignal(req),
    });
    const text = await upstream.text();
    res.status(upstream.status);
    res.type(upstream.headers.get('content-type') || 'application/json');
    res.send(text);
  } catch (error: any) {
    if (getHttpRequestSignal(req)?.aborted) {
      if (!res.headersSent) res.status(503).end();
      else if (!res.writableEnded) res.destroy();
      return;
    }
    console.error('[Server App] Main API forward failed:', error);
    res.status(502).json({ error: 'Could not reach the local POS API' });
  }
}

export function startServerApp(): Promise<void> {
  stopPromise = null;
  stopping = false;
  return new Promise((resolve, reject) => {
    startReject = reject;
    const app: Express = express();

    app.use(cors(corsOptions));
    app.use((req: Request, res: Response, next: NextFunction) => {
      res.setHeader('X-Content-Type-Options', 'nosniff');
      res.setHeader('Content-Security-Policy', buildCspHeader(req));
      next();
    });
    app.use(express.json({ limit: API_JSON_BODY_LIMIT }));
    app.use((error: any, _req: Request, res: Response, next: NextFunction) => {
      if (error?.type === 'entity.too.large') {
        res.status(413).json({
          error: `Request body is too large. JSON imports are limited to ${API_JSON_BODY_LIMIT}; use Backup/Restore for full database migration.`,
        });
        return;
      }
      next(error);
    });
    app.use((req: Request, _res: Response, next: NextFunction) => {
      if (req.body === undefined) req.body = {};
      next();
    });
    app.use(databaseMaintenanceMiddleware);
    app.use('/api', rateLimit({ windowMs: 60 * 1000, max: 150 }));

    app.get('/api/health', (_req: Request, res: Response) => {
      res.json({
        status: 'ok',
        service: 'OrderiX Server App',
        version: process.env.npm_package_version || '6.3.3',
        timestamp: new Date().toISOString(),
      });
    });
    app.use('/api/license', licenseRoutes);

    app.get('/api/server-app/info', (_req: Request, res: Response) => {
      if (!isServerAppEnabled()) return res.status(404).json({ error: 'Not found' });
      const rows = getDatabase().prepare('SELECT key, value FROM settings').all() as { key: string; value: string }[];
      const settings: Record<string, string> = {};
      for (const row of rows) settings[row.key] = row.value;
      let snapshot;
      try {
        snapshot = resolveRegionalSnapshot(settings);
      } catch (error) {
        if (error instanceof RegionalNotConfiguredError) return res.status(409).json({ error: 'regional_not_configured' });
        throw error;
      }
      res.json({
        language: settings.language || null,
        country: snapshot.country,
        currency: snapshot.currency,
        currency_symbol: snapshot.currencySymbol,
        currency_position: snapshot.currencyPosition,
        currency_fraction_digits: snapshot.currencyFractionDigits,
        kds_enabled: settings.kds_enabled !== 'false',
      });
    });

    app.post('/api/auth/login', authRateLimit({ skipSuccessfulRequests: true }), (req: Request, res: Response) => {
      if (!isServerAppEnabled()) return res.status(404).json({ error: 'Not found' });
      try {
        const email = normalizeEmail(req.body?.email);
        const { password, remember_me } = req.body;
        if (!email || !password) return res.status(400).json({ error: 'Email and password required' });

        const db = getDatabase();
        const bcrypt = require('bcryptjs');
        const user = db.prepare('SELECT * FROM users WHERE email = ? AND is_active = 1').get(email) as any;
        let passwordMatches = false;
        if (user) {
          try {
            passwordMatches = bcrypt.compareSync(password, user.password);
          } catch {
            passwordMatches = false;
          }
        }
        if (!user || !passwordMatches) {
          return res.status(401).json({ error: 'Invalid credentials' });
        }
        if (!hasPermission(user.id, 'server-app.use')) {
          return res.status(403).json({ error: 'Access denied. Only server, manager, or owner accounts allowed.', code: 'permission_denied' });
        }

        const token = jwt.sign(
          { userId: user.id, email: user.email, role: user.role, jti: randomUUID() },
          getJWTSecret(),
          { expiresIn: remember_me ? '10d' : '24h' },
        );

        res.json({
          access_token: token,
          user: {
            id: user.id,
            name: user.name,
            email: user.email,
            role: user.role,
            permission_ids: [...(resolveEffectivePermissions(user.id)?.permissionIds ?? [])],
            authorization_revision: effectivePermissionRevision(user.id),
          },
        });
      } catch (error: any) {
        console.error('[Server App] Login error:', error);
        res.status(500).json({ error: 'Internal server error' });
      }
    });

    app.get('/api/auth/me', requireServerAppAuth, (req: Request, res: Response) => {
      const user = (req as any).user as ServerAppUser;
      const row = getDatabase().prepare('SELECT id, name, email, role FROM users WHERE id = ? AND is_active = 1').get(user.userId) as any;
      if (!row) return res.status(401).json({ error: 'Invalid token' });
      res.json({
        user: {
          ...row,
          permission_ids: [...(resolveEffectivePermissions(row.id)?.permissionIds ?? [])],
          authorization_revision: effectivePermissionRevision(row.id),
        },
      });
    });

    app.post('/api/auth/logout', requireServerAppAuth, (req: Request, res: Response) => {
      const token = req.headers.authorization?.split(' ')[1];
      if (token) revokeToken(token);
      res.json({ success: true });
    });

    app.get('/api/categories', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/categories'));
    app.get('/api/products', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/products'));
    app.get('/api/tables', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/tables'));
    app.post('/api/tables/:id/transfer', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, `/tables/${encodeURIComponent(String(req.params.id))}/transfer`));
    app.get('/api/payment-methods', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/payment-methods'));
    app.get('/api/orders', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/orders'));
    app.post('/api/orders', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/orders'));
    app.post('/api/orders/:id/items', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, `/orders/${encodeURIComponent(String(req.params.id))}/items`));
    app.post('/api/orders/:id/transfer-items', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, `/orders/${encodeURIComponent(String(req.params.id))}/transfer-items`));
    app.post('/api/orders/:id/checkout-prepaid', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, `/orders/${encodeURIComponent(String(req.params.id))}/checkout-prepaid`));
    app.get('/api/bills/order/:orderId', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, `/bills/order/${encodeURIComponent(String(req.params.orderId))}`));
    app.post('/api/bills', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/bills'));
    app.post('/api/bills/order/:orderId/split', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, `/bills/order/${encodeURIComponent(String(req.params.orderId))}/split`));
    app.post('/api/bills/:id/pay', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, `/bills/${encodeURIComponent(String(req.params.id))}/pay`));
    app.get('/api/customers-search', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/customers-search'));
    app.get('/api/crm/lookup', requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/crm/lookup'));
    const customerWriteRateLimit = expressRateLimit({
      windowMs: 60 * 1000,
      limit: 150,
      standardHeaders: true,
      legacyHeaders: false,
    });
    app.post('/api/customers', customerWriteRateLimit, requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/customers'));
    const printForwardRateLimit = expressRateLimit({
      windowMs: 60 * 1000,
      limit: 30,
      standardHeaders: true,
      legacyHeaders: false,
    });
    app.post('/api/printers/print-kot', printForwardRateLimit, requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/printers/print-kot'));
    app.post('/api/printers/print-bill', printForwardRateLimit, requireServerAppAuth, (req, res) => forwardToMainApi(req, res, '/printers/print-bill'));

    // Public guest endpoints for :3003/kiosk and :3003/pay-at-table
    app.get('/api/public/kiosk/menu', (_req: Request, res: Response) => {
      if (!isServerAppEnabled()) return res.status(404).json({ error: 'Not found' });
      try {
        const db = getDatabase();
        const categories = db.prepare('SELECT id, name FROM categories WHERE is_active = 1 ORDER BY sort_order ASC, name ASC').all();
        const products = db.prepare('SELECT id, category_id, name, price, image_url FROM products WHERE is_active = 1 ORDER BY name ASC').all();
        res.json({ categories, products });
      } catch (err: any) {
        res.status(500).json({ error: err.message || 'Failed to load kiosk menu' });
      }
    });

    app.post('/api/public/kiosk/orders', (req: Request, res: Response) => {
      if (!isServerAppEnabled()) return res.status(404).json({ error: 'Not found' });
      const items = Array.isArray(req.body?.items) ? req.body.items : [];
      if (items.length === 0) return res.status(400).json({ error: 'At least one item is required' });
      try {
        const db = getDatabase();
        const orderNumber = `K-${String(Date.now()).slice(-4)}`;
        const total = items.reduce((sum: number, it: any) => sum + Number(it.price || 0) * Math.max(1, Number(it.quantity || 1)), 0);
        const nowIso = new Date().toISOString();
        const info = db.prepare(`
          INSERT INTO orders (order_number, type, status, subtotal, total, notes, created_at, updated_at)
          VALUES (?, 'takeaway', 'pending', ?, ?, 'Self-Ordering Kiosk', ?, ?)
        `).run(orderNumber, total, total, nowIso, nowIso);
        res.status(201).json({ success: true, order_id: info.lastInsertRowid, order_number: orderNumber, total });
      } catch (err: any) {
        res.status(500).json({ error: err.message || 'Failed to place kiosk order' });
      }
    });

    app.get('/api/public/pay-at-table/bill', (req: Request, res: Response) => {
      if (!isServerAppEnabled()) return res.status(404).json({ error: 'Not found' });
      const tableRef = String(req.query.table || 'T1').trim();
      try {
        const db = getDatabase();
        const bill = db.prepare(`
          SELECT b.id, b.bill_number, b.total_amount, b.paid_amount, b.payment_status, o.order_number, t.name as table_name
          FROM bills b
          JOIN orders o ON b.order_id = o.id
          LEFT JOIN tables t ON o.table_id = t.id
          WHERE (t.name = ? OR t.id = ? OR o.table_id = ?) AND b.payment_status != 'paid'
          ORDER BY b.created_at DESC LIMIT 1
        `).get(tableRef, tableRef, tableRef) as any;
        if (!bill) {
          return res.json({
            table: tableRef,
            bill: null,
            message: 'No open bill found for this table',
          });
        }
        const items = db.prepare(`
          SELECT oi.id, p.name as product_name, oi.quantity, oi.unit_price, oi.total_price
          FROM order_items oi
          LEFT JOIN products p ON oi.product_id = p.id
          JOIN orders o ON oi.order_id = o.id
          JOIN bills b ON b.order_id = o.id
          WHERE b.id = ? AND oi.status NOT IN ('cancelled', 'voided')
        `).all(bill.id);
        res.json({ table: tableRef, bill, items });
      } catch (err: any) {
        res.status(500).json({ error: err.message || 'Failed to load table bill' });
      }
    });

    app.post('/api/public/pay-at-table/pay', (req: Request, res: Response) => {
      if (!isServerAppEnabled()) return res.status(404).json({ error: 'Not found' });
      const billId = Number(req.body?.bill_id || 0);
      const method = String(req.body?.method || 'card').toLowerCase();
      const amount = Number(req.body?.amount || 0);
      const tipAmount = Math.max(0, Number(req.body?.tip_amount || 0));
      if (!['card', 'instapay', 'apple_pay'].includes(method)) {
        return res.status(400).json({ error: 'Unsupported payment method (card|instapay|apple_pay)' });
      }
      if (amount <= 0) return res.status(400).json({ error: 'Payment amount must be greater than zero' });
      try {
        const db = getDatabase();
        const reference = `PAT-${method.toUpperCase()}-${Date.now().toString(36).toUpperCase()}`;
        if (billId > 0) {
          const bill = db.prepare('SELECT id, total_amount, paid_amount FROM bills WHERE id = ?').get(billId) as any;
          if (!bill) return res.status(404).json({ error: 'Bill not found' });
          const nextPaid = Number(bill.paid_amount || 0) + amount;
          const nextStatus = nextPaid + 0.01 >= Number(bill.total_amount || 0) ? 'paid' : 'partial';
          db.prepare('UPDATE bills SET paid_amount = ?, payment_status = ?, payment_method = ?, updated_at = ? WHERE id = ?')
            .run(nextPaid, nextStatus, method, new Date().toISOString(), billId);
        }
        res.json({ success: true, reference, method, amount, tip_amount: tipAmount, status: 'SETTLED' });
      } catch (err: any) {
        res.status(500).json({ error: err.message || 'Failed to settle table payment' });
      }
    });

    const staticDir = getStaticDir();
    if (staticDir) {
      console.log(`[Server App] Serving static files from: ${staticDir}`);
      if (process.platform === 'win32') {
        app.use(staticRouteRateLimit(), (req: Request, _res: Response, next: NextFunction) => {
          if (req.path.includes('__next.')) {
            const rewritten = rewriteNextExportPath(req.path);
            if (rewritten !== req.path) {
              const fullPath = resolveContainedPath(staticDir, rewritten);
              if (fullPath && fs.existsSync(fullPath)) {
                req.url = rewritten;
              }
            }
          }
          next();
        });
      }
      app.use(express.static(staticDir, { dotfiles: 'allow', index: false }));
      app.get('/', (_req: Request, res: Response) => res.redirect('/server-standalone'));
      app.get('/*splat', staticRouteRateLimit(), (req: Request, res: Response) => {
        const routePath = resolveContainedPath(staticDir, `.${req.path}`, 'index.html');
        if (routePath && fs.existsSync(routePath)) {
          res.sendFile(routePath, { dotfiles: 'allow' });
        } else {
          res.sendFile(path.join(staticDir, 'server-standalone', 'index.html'), { dotfiles: 'allow' });
        }
      });
    } else {
      console.warn('[Server App] Static build not found. Run `npm run build:frontend` first.');
      app.get('/', (_req: Request, res: Response) => {
        res.send(`
          <html><body style="font-family:sans-serif;padding:2rem">
            <h2>OrderiX Server App - Build not found</h2>
            <p>Run <code>npm run build:frontend</code> then restart the app.</p>
          </body></html>
        `);
      });
    }

    app.use((err: Error, _req: Request, res: Response, _next: NextFunction) => {
      console.error('[Server App] Error:', err);
      res.status(500).json({ error: 'Internal server error' });
    });

    const baseServerAppPort = parseInt(process.env.SERVER_APP_PORT || String(SERVER_APP_PORT), 10);
    let currentPort = baseServerAppPort;
    let attempts = 0;
    const listeningServer = http.createServer(app);
    serverApp = listeningServer;
    installHttpShutdownTracking(listeningServer);

    const tryListen = () => {
      const attemptedPort = currentPort;
      const onListening = () => {
        if (stopping) {
          try { listeningServer.close(); } catch { return; }
          return;
        }
        startReject = null;
        listeningServer.off('error', onError);
        setServerAppPort(attemptedPort);
        console.log(`[Server App] HTTP server running on http://localhost:${getActiveServerAppPort()}`);
        resolve();
      };
      const onError = (err: NodeJS.ErrnoException) => {
        if (stopping) return;
        listeningServer.off('listening', onListening);
        if (err.code === 'EADDRINUSE' || err.code === 'EACCES') {
          attempts++;
          if (attempts >= 10) {
            const errorMsg = `[Server App] Failed to bind to any port after 10 attempts starting from ${baseServerAppPort}`;
            console.error(errorMsg);
            reject(new Error(errorMsg));
            return;
          }
          currentPort++;
          console.log(`[Server App] Port ${attemptedPort} in use (${err.code}), trying ${currentPort}`);
          tryListen();
          return;
        }
        reject(err);
      };

      listeningServer.once('listening', onListening);
      listeningServer.once('error', onError);
      listeningServer.listen(attemptedPort, '0.0.0.0');
    };

    tryListen();
  });
}

export function stopServerApp(): Promise<void> {
  if (stopPromise) return stopPromise;

  stopping = true;
  const rejectStart = startReject;
  startReject = null;
  rejectStart?.(createShutdownCancellationError('Server App'));
  const serverToClose = serverApp;
  // Mark the server unavailable immediately while active requests drain.
  serverApp = null;

  stopPromise = closeServerResources(serverToClose, null, 'Server App')
    .then(() => {
      console.log('[Server App] HTTP server stopped');
    });
  return stopPromise;
}

export function getServerAppPort(): number {
  return getActiveServerAppPort();
}
