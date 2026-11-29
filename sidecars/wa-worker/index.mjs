#!/usr/bin/env node
/**
 * OrderiX Isolated Lazy-Loaded WhatsApp Sidecar (orderix-wa-worker)
 * Uses pinned stable @whiskeysockets/baileys 6.7.16 outside the main POS process.
 * Consumes 0 MB RAM when disabled; auto-reconnects on disconnect without impacting POS.
 */
import fs from 'node:fs';
import path from 'node:path';
import http from 'node:http';
import pino from 'pino';
import * as Baileys from '@whiskeysockets/baileys';

const {
  Browsers,
  DisconnectReason,
  fetchLatestWaWebVersion,
  useMultiFileAuthState,
} = Baileys;
const makeWASocket = Baileys.makeWASocket || Baileys.default?.default || Baileys.default;

const args = process.argv.slice(2);
function getArg(flag, fallback) {
  const idx = args.indexOf(flag);
  return idx >= 0 && args[idx + 1] ? args[idx + 1] : fallback;
}

const apiUrl = getArg('--api-url', 'http://127.0.0.1:3001');
const authDir = getArg('--auth-dir', path.join(process.cwd(), 'whatsapp-auth'));
const workerPort = Number(getArg('--port', '3011'));
const autoStart = args.includes('--connect');
fs.mkdirSync(authDir, { recursive: true });

const logger = pino({ level: process.env.WA_WORKER_LOG_LEVEL || 'warn' });

const connectionState = {
  connected: false,
  connecting: false,
  qr: null,
  jid: null,
  lastError: null,
  reconnectAttempts: 0,
};

let sock = null;
let reconnectTimer = null;
let shuttingDown = false;

function toWaJid(phoneOrJid) {
  const raw = String(phoneOrJid || '').trim();
  if (!raw) throw new Error('Recipient phone or JID is required');
  if (raw.includes('@')) return raw;
  const digits = raw.replace(/\D/g, '');
  if (!digits) throw new Error('Invalid recipient phone number');
  return `${digits}@s.whatsapp.net`;
}

async function startSocket() {
  if (shuttingDown || connectionState.connecting || connectionState.connected) return;
  connectionState.connecting = true;
  connectionState.lastError = null;

  try {
    const { state, saveCreds } = await useMultiFileAuthState(authDir);
    let version;
    try {
      ({ version } = await fetchLatestWaWebVersion({}));
    } catch {
      version = undefined;
    }

    sock = makeWASocket({
      auth: state,
      logger,
      browser: Browsers.macOS('OrderiX'),
      printQRInTerminal: false,
      ...(version ? { version } : {}),
    });

    sock.ev.on('creds.update', saveCreds);

    sock.ev.on('connection.update', (update) => {
      const { connection, lastDisconnect, qr } = update;
      if (qr) {
        connectionState.qr = qr;
      }
      if (connection === 'open') {
        connectionState.connected = true;
        connectionState.connecting = false;
        connectionState.qr = null;
        connectionState.jid = sock?.user?.id || null;
        connectionState.lastError = null;
        connectionState.reconnectAttempts = 0;
        console.log(`[orderix-wa-worker] connected as ${connectionState.jid || 'unknown'}`);
      } else if (connection === 'close') {
        connectionState.connected = false;
        connectionState.connecting = false;
        const statusCode = lastDisconnect?.error?.output?.statusCode;
        const shouldReconnect = !shuttingDown && statusCode !== DisconnectReason.loggedOut;
        connectionState.lastError = lastDisconnect?.error?.message || `closed (${statusCode ?? 'unknown'})`;
        sock = null;
        if (shouldReconnect) {
          connectionState.reconnectAttempts += 1;
          const delayMs = Math.min(30_000, 1000 * Math.pow(2, Math.min(connectionState.reconnectAttempts, 5)));
          clearTimeout(reconnectTimer);
          reconnectTimer = setTimeout(() => {
            void startSocket();
          }, delayMs);
        }
      }
    });
  } catch (err) {
    connectionState.connecting = false;
    connectionState.lastError = err?.message || String(err);
    console.error('[orderix-wa-worker] socket init failed:', connectionState.lastError);
  }
}

async function readJsonBody(req) {
  let body = '';
  for await (const chunk of req) body += chunk;
  return JSON.parse(body || '{}');
}

const server = http.createServer(async (req, res) => {
  res.setHeader('Content-Type', 'application/json');
  if (req.method === 'GET' && req.url === '/health') {
    res.end(JSON.stringify({ ok: true, worker: 'orderix-wa-worker', apiUrl, ...connectionState }));
    return;
  }
  if (req.method === 'GET' && req.url === '/qr') {
    res.end(JSON.stringify({ ok: true, qr: connectionState.qr, connected: connectionState.connected }));
    return;
  }
  if (req.method === 'POST' && req.url === '/connect') {
    await startSocket();
    res.end(JSON.stringify({ ok: true, ...connectionState }));
    return;
  }
  if (req.method === 'POST' && req.url === '/logout') {
    try {
      clearTimeout(reconnectTimer);
      if (sock) await sock.logout();
    } catch {
      // Ignore socket close error during logout
    } finally {
      sock = null;
      connectionState.connected = false;
      connectionState.connecting = false;
      connectionState.qr = null;
      connectionState.jid = null;
      fs.rmSync(authDir, { recursive: true, force: true });
      fs.mkdirSync(authDir, { recursive: true });
    }
    res.end(JSON.stringify({ ok: true }));
    return;
  }
  if (req.method === 'POST' && req.url === '/send') {
    try {
      const parsed = await readJsonBody(req);
      if (!parsed.to || !parsed.text) {
        res.statusCode = 400;
        res.end(JSON.stringify({ ok: false, error: 'to and text required' }));
        return;
      }
      if (!sock || !connectionState.connected) {
        res.statusCode = 503;
        res.end(JSON.stringify({ ok: false, error: 'WhatsApp sidecar is not connected', ...connectionState }));
        return;
      }
      const jid = toWaJid(parsed.to);
      const sent = await sock.sendMessage(jid, { text: String(parsed.text) });
      res.end(JSON.stringify({ ok: true, id: sent?.key?.id || null, to: jid }));
    } catch (err) {
      res.statusCode = 400;
      res.end(JSON.stringify({ ok: false, error: err?.message || String(err) }));
    }
    return;
  }
  res.statusCode = 404;
  res.end(JSON.stringify({ error: 'not found' }));
});

function shutdown() {
  shuttingDown = true;
  clearTimeout(reconnectTimer);
  try {
    sock?.end(undefined);
  } catch {}
  server.close(() => process.exit(0));
  setTimeout(() => process.exit(0), 2000).unref();
}

process.on('SIGINT', shutdown);
process.on('SIGTERM', shutdown);

server.listen(workerPort, '127.0.0.1', () => {
  console.log(`[orderix-wa-worker] listening on 127.0.0.1:${workerPort} -> POS ${apiUrl}`);
  if (autoStart) {
    void startSocket();
  }
});
