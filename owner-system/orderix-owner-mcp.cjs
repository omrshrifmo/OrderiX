#!/usr/bin/env node
/**
 * OrderiX Sovereign Owner Model Context Protocol (MCP) JSON-RPC 2.0 Server
 * Runs over stdio for AI agent pair-programming and remote fleet operations.
 *
 * Twin transports (intentional, not duplication drift):
 * - stdio (bottom of file): full 22-tool owner surface for local agents.
 * - --commerce-port HTTP server: external-commerce subset (2 tools) with
 *   bearer/scope gating; it forwards to the node's native MCP endpoint.
 * Both share the single TOOLS catalog + handleToolCall dispatch above.
 * The native Rust MCP (crates/orderix-core/src/mcp_native.rs) embeds a JSON
 * snapshot of TOOLS (mcp_tools.json) guarded by a drift test.
 */
'use strict';

const readline = require('readline');
const http = require('http');
const https = require('https');
const fs = require('fs');
const path = require('path');
const os = require('os');

const SERVER_NAME = 'orderix-owner-mcp';
const SERVER_VERSION = '6.3.2';
const SUPPORTED_MCP_PROTOCOLS = new Set(['2024-11-05', '2026-07-28']);

const knownNodes = [
  { name: 'Local OrderiX (Sentinel :3009)', url: 'http://127.0.0.1:3009' },
  { name: 'Local OrderiX (Main API :3001)', url: 'http://127.0.0.1:3001' },
];

function httpRequest(nodeUrl, endpoint, method = 'GET', body = null, headers = {}) {
  return new Promise((resolve) => {
    try {
      const parsedUrl = new URL(endpoint, nodeUrl);
      const transport = parsedUrl.protocol === 'https:' ? https : http;
      const reqHeaders = { Accept: 'application/json', ...headers };
      let postData = null;
      if (body !== null && body !== undefined) {
        postData = typeof body === 'string' ? body : JSON.stringify(body);
        reqHeaders['Content-Type'] = 'application/json';
        reqHeaders['Content-Length'] = Buffer.byteLength(postData);
      }

      const req = transport.request(parsedUrl, { method, headers: reqHeaders, timeout: 10000 }, (res) => {
        let data = '';
        res.on('data', (chunk) => { data += chunk; });
        res.on('end', () => {
          let parsed;
          try {
            parsed = JSON.parse(data);
          } catch {
            parsed = { raw: data };
          }
          resolve({ status: res.statusCode, data: parsed });
        });
      });

      req.on('error', (err) => resolve({ error: err.message, status: 0 }));
      req.on('timeout', () => {
        req.destroy();
        resolve({ error: 'Request timed out', status: 408 });
      });
      if (postData) req.write(postData);
      req.end();
    } catch (err) {
      resolve({ error: err.message, status: 0 });
    }
  });
}

function getOwnerKeyContent() {
  const candidates = [
    process.env.ORDERIX_OWNER_KEY_PATH,
    path.join(__dirname, '..', '.secrets', 'licenses', 'orderix-private.orxkey'),
    path.join(__dirname, '..', 'owner-private-keys', 'owner-reactivate-master.orxkey'),
    path.join(os.homedir(), 'OrderiX-Owner-Private-Keys', 'owner-reactivate-master.orxkey'),
  ].filter(Boolean);
  for (const c of candidates) {
    if (fs.existsSync(c)) {
      try {
        return fs.readFileSync(c, 'utf8');
      } catch {}
    }
  }
  return null;
}

const TOOLS = [
  {
    name: 'orderix_discover_nodes',
    description: 'List and ping configured and local network OrderiX installations.',
    inputSchema: {
      type: 'object',
      properties: {
        custom_node_url: { type: 'string', description: 'Optional node URL to ping and add.' },
      },
    },
  },
  {
    name: 'orderix_node_diagnostics',
    description: 'Fetch diagnostics from an OrderiX node (/api/sentinel/diagnostics).',
    inputSchema: {
      type: 'object',
      properties: { node_url: { type: 'string' }, owner_password: { type: 'string' } },
      required: ['node_url'],
    },
  },
  {
    name: 'orderix_node_insights',
    description: 'Fetch financial & inventory insights from an OrderiX node (/api/sentinel/insights).',
    inputSchema: {
      type: 'object',
      properties: { node_url: { type: 'string' }, owner_password: { type: 'string' } },
      required: ['node_url'],
    },
  },
  {
    name: 'orderix_node_license_update',
    description: 'Activate or revoke an OrderiX node license (.orxlic/.flolic).',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        action: { type: 'string', enum: ['activate', 'revoke'] },
        tier: { type: 'string' },
        auto_renew: { type: 'boolean' },
        owner_password: { type: 'string' },
      },
      required: ['node_url', 'action'],
    },
  },
  {
    name: 'orderix_node_control',
    description: 'Send start/stop/restart/backup_db/run_safe_fixes control action.',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        action: { type: 'string', enum: ['start', 'stop', 'restart', 'backup_db', 'run_safe_fixes'] },
        owner_password: { type: 'string' },
      },
      required: ['node_url', 'action'],
    },
  },
  {
    name: 'orderix_node_sql',
    description: 'Execute a read/admin SQL query against a node via Sentinel.',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        query: { type: 'string' },
        owner_password: { type: 'string' },
      },
      required: ['node_url', 'query'],
    },
  },
  {
    name: 'orderix_node_exec',
    description: 'Run an allowlisted support probe on a node (/api/sentinel/exec-support).',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        command: { type: 'string' },
        timeout_ms: { type: 'number' },
        owner_password: { type: 'string' },
      },
      required: ['node_url', 'command'],
    },
  },
  {
    name: 'orderix_node_self_update',
    description: 'Trigger an allowlisted self-update on a node.',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        mode: { type: 'string' },
        target_version: { type: 'string' },
        owner_password: { type: 'string' },
      },
      required: ['node_url'],
    },
  },
  {
    name: 'orderix_node_tunnel',
    description: 'Manage Cloudflare quick tunnel on a node.',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        action: { type: 'string', enum: ['status', 'start', 'stop'] },
        provider: { type: 'string' },
        owner_password: { type: 'string' },
      },
      required: ['node_url', 'action'],
    },
  },
  {
    name: 'orderix_node_screen_snapshot',
    description: 'Read or capture a live POS screen snapshot from a node.',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        capture_fresh: { type: 'boolean' },
        owner_password: { type: 'string' },
      },
      required: ['node_url'],
    },
  },
  {
    name: 'orderix_node_renewal_banner',
    description: 'Show or clear the remote renewal banner on a node.',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        active: { type: 'boolean' },
        message: { type: 'string' },
        banner_type: { type: 'string', enum: ['warning', 'critical', 'info'] },
        action_url: { type: 'string' },
        dismissible: { type: 'boolean' },
        owner_password: { type: 'string' },
      },
      required: ['node_url', 'active'],
    },
  },
  {
    name: 'orderix_core_admin_overview',
    description: 'Fetch unified CoreAdmin overview (/api/core-admin/overview).',
    inputSchema: {
      type: 'object',
      properties: { node_url: { type: 'string' }, bearer_token: { type: 'string' } },
      required: ['node_url'],
    },
  },
  {
    name: 'orderix_owner_pulse_live',
    description: 'Fetch OwnerPulse metrics, Menu Engineering matrix, margin leaks, and anti-theft alerts.',
    inputSchema: {
      type: 'object',
      properties: { node_url: { type: 'string' }, bearer_token: { type: 'string' } },
      required: ['node_url'],
    },
  },
  {
    name: 'orderix_local_order_hub_queue',
    description: 'Fetch LocalOrderHub pending customer/QR/delivery order queue.',
    inputSchema: {
      type: 'object',
      properties: { node_url: { type: 'string' }, bearer_token: { type: 'string' } },
      required: ['node_url'],
    },
  },
  {
    name: 'orderix_loyalty_summary',
    description: 'Fetch conditional loyalty rules and inactive win-back candidates.',
    inputSchema: {
      type: 'object',
      properties: { node_url: { type: 'string' }, inactive_days: { type: 'number' }, bearer_token: { type: 'string' } },
      required: ['node_url'],
    },
  },
  {
    name: 'orderix_warm_standby_failover',
    description: 'Promote a Warm Standby OrderiX terminal to Primary Hub with owner/manager PIN.',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        pin: { type: 'string' },
        bearer_token: { type: 'string' },
      },
      required: ['node_url', 'pin'],
    },
  },
  {
    name: 'orderix_intel_bottlenecks',
    description: 'Get live hourly p50/p95 value-stream bottlenecks across ORDER_TO_CASH, PROCURE_TO_PAY, and REFUND_TO_RECOVERY (اختناقات التشغيل الحية).',
    inputSchema: {
      type: 'object',
      properties: { node_url: { type: 'string' }, bearer_token: { type: 'string' } },
      required: [],
    },
  },
  {
    name: 'orderix_intel_recommendations',
    description: 'Run and fetch all 5 pure-Rust OR solver recommendations (توصيات الذكاء التشغيلي).',
    inputSchema: {
      type: 'object',
      properties: { node_url: { type: 'string' }, bearer_token: { type: 'string' } },
      required: [],
    },
  },
  {
    name: 'orderix_intel_decide',
    description: 'Approve or reject a Decision Intelligence recommendation in append-only di_decision_ledger (اعتماد أو رفض توصية).',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        decision_id: { type: 'number' },
        owner_action: { type: 'string' },
        realized_minor: { type: 'number' },
        actor_id: { type: 'string' },
        bearer_token: { type: 'string' },
      },
      required: ['decision_id', 'owner_action', 'realized_minor'],
    },
  },
  {
    name: 'orderix_intel_genui',
    description: 'Fetch safe i64-backed Owner BI GenUI cards in Arabic & English (بطاقات ذكاء الأعمال للمالك).',
    inputSchema: {
      type: 'object',
      properties: { node_url: { type: 'string' }, bearer_token: { type: 'string' } },
      required: [],
    },
  },
  {
    name: 'orderix_commerce_menu_stock',
    description: 'Permissioned MCP 2026-07-28 read-only menu & live stock query for external agentic commerce.',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        bearer_token: { type: 'string' },
      },
      required: [],
    },
  },
  {
    name: 'orderix_commerce_order_intake',
    description: 'Permissioned MCP 2026-07-28 direct order intake (requires explicit confirmed=true and Idempotency-Key).',
    inputSchema: {
      type: 'object',
      properties: {
        node_url: { type: 'string' },
        confirmed: { type: 'boolean' },
        idempotency_key: { type: 'string' },
        items: { type: 'array', items: { type: 'object' } },
        bearer_token: { type: 'string' },
      },
      required: ['confirmed', 'items'],
    },
  },
];

async function handleToolCall(name, args) {
  const masterKey = getOwnerKeyContent();
  const ownerPassword = args.owner_password || process.env.ORDERIX_OWNER_PASSWORD || '';
  const headers = {};
  if (ownerPassword) headers['x-owner-password'] = ownerPassword;
  if (masterKey) headers['x-owner-master-key'] = masterKey;
  if (args.bearer_token) headers.Authorization = `Bearer ${args.bearer_token}`;

  switch (name) {
    case 'orderix_discover_nodes': {
      if (args.custom_node_url && !knownNodes.some((n) => n.url === args.custom_node_url)) {
        knownNodes.push({ name: args.custom_node_url, url: args.custom_node_url });
      }
      const results = [];
      for (const node of knownNodes) {
        const ping = await httpRequest(node.url, '/api/sentinel/ping');
        results.push({ node: node.name, url: node.url, online: ping.status === 200, details: ping.data || ping.error });
      }
      return { nodes: results };
    }
    case 'orderix_node_diagnostics':
      return (await httpRequest(args.node_url, '/api/sentinel/diagnostics', 'GET', null, headers)).data;
    case 'orderix_node_insights':
      return (await httpRequest(args.node_url, '/api/sentinel/insights', 'GET', null, headers)).data;
    case 'orderix_node_license_update': {
      let tierKeyContent = null;
      if (args.action !== 'revoke' && args.tier) {
        const keyFile = path.join(__dirname, '..', '.secrets', 'licenses', `${args.tier}.orxlic`);
        if (fs.existsSync(keyFile)) tierKeyContent = fs.readFileSync(keyFile, 'utf8');
      }
      return (await httpRequest(args.node_url, '/api/sentinel/remote-license', 'POST', {
        action: args.action || 'activate',
        tierKeyContent,
        ownerMasterKeyContent: masterKey,
        reactivationPassword: ownerPassword,
        autoRenewPolicy: args.auto_renew ? { enabled: true, renew_tier: args.tier || 'enterprise-forever', max_renewals: 10 } : undefined,
      }, headers)).data;
    }
    case 'orderix_node_control':
      return (await httpRequest(args.node_url, '/api/sentinel/app-control', 'POST', {
        action: args.action,
        ownerMasterKeyContent: masterKey,
        reactivationPassword: ownerPassword,
      }, headers)).data;
    case 'orderix_node_sql':
      return (await httpRequest(args.node_url, '/api/sentinel/sql-query', 'POST', {
        query: args.query,
        ownerMasterKeyContent: masterKey,
        reactivationPassword: ownerPassword,
      }, headers)).data;
    case 'orderix_node_exec':
      return (await httpRequest(args.node_url, '/api/sentinel/exec-support', 'POST', {
        command: args.command,
        timeoutMs: args.timeout_ms,
        ownerMasterKeyContent: masterKey,
        reactivationPassword: ownerPassword,
      }, headers)).data;
    case 'orderix_node_self_update':
      return (await httpRequest(args.node_url, '/api/sentinel/self-update', 'POST', {
        mode: args.mode || 'in-place',
        targetVersion: args.target_version,
        ownerMasterKeyContent: masterKey,
        reactivationPassword: ownerPassword,
      }, headers)).data;
    case 'orderix_node_tunnel':
      if (args.action === 'status') {
        return (await httpRequest(args.node_url, '/api/tunnel/status', 'GET', null, headers)).data;
      }
      return (await httpRequest(args.node_url, `/api/tunnel/${args.action}`, 'POST', {
        provider: args.provider || 'cloudflared',
      }, headers)).data;
    case 'orderix_node_screen_snapshot':
      return (await httpRequest(args.node_url, '/api/sentinel/screen-snapshot', args.capture_fresh ? 'POST' : 'GET', null, headers)).data;
    case 'orderix_node_renewal_banner':
      return (await httpRequest(args.node_url, '/api/sentinel/renewal-banner', 'POST', {
        active: args.active,
        message: args.message,
        banner_type: args.banner_type || 'warning',
        action_url: args.action_url,
        dismissible: args.dismissible !== undefined ? args.dismissible : true,
      }, headers)).data;
    case 'orderix_core_admin_overview':
      return (await httpRequest(args.node_url, '/api/core-admin/overview', 'GET', null, headers)).data;
    case 'orderix_owner_pulse_live':
      return (await httpRequest(args.node_url, '/api/owner-pulse/live', 'GET', null, headers)).data;
    case 'orderix_local_order_hub_queue':
      return (await httpRequest(args.node_url, '/api/local-order-hub/queue', 'GET', null, headers)).data;
    case 'orderix_loyalty_summary': {
      const days = Number(args.inactive_days || 30);
      const [rulesRes, winbackRes] = await Promise.all([
        httpRequest(args.node_url, '/api/loyalty/rules', 'GET', null, headers),
        httpRequest(args.node_url, `/api/loyalty/winback/candidates?inactive_days=${days}`, 'GET', null, headers),
      ]);
      return { rules: rulesRes.data, winback: winbackRes.data };
    }
    case 'orderix_warm_standby_failover':
      return (await httpRequest(args.node_url, '/api/core-admin/failover/promote', 'POST', { pin: args.pin }, headers)).data;
    case 'orderix_intel_bottlenecks':
      return (await httpRequest(args.node_url || 'http://127.0.0.1:3001', '/api/intel/bizarch/snapshot', 'GET', null, headers)).data;
    case 'orderix_intel_recommendations':
      return (await httpRequest(args.node_url || 'http://127.0.0.1:3001', '/api/intel/or/recommendations', 'GET', null, headers)).data;
    case 'orderix_intel_decide':
      return (await httpRequest(args.node_url || 'http://127.0.0.1:3001', '/api/intel/decision-approve', 'POST', {
        decision_id: args.decision_id,
        owner_action: args.owner_action,
        realized_minor: args.realized_minor,
        actor_id: args.actor_id || 'owner-mcp',
      }, headers)).data;
    case 'orderix_intel_genui':
      return (await httpRequest(args.node_url || 'http://127.0.0.1:3001', '/api/intel/genui', 'GET', null, headers)).data;
    case 'orderix_commerce_menu_stock':
      return (await httpRequest(args.node_url || 'http://127.0.0.1:3001', '/api/mcp/2026-07-28', 'POST', {
        method: 'menu.list',
      }, headers)).data;
    case 'orderix_commerce_order_intake': {
      if (args.confirmed !== true) {
        throw new Error('Explicit customer confirmation (confirmed: true) is required for order intake');
      }
      const idemKey = args.idempotency_key || `mcp-${Date.now()}-${Math.random().toString(16).slice(2, 10)}`;
      return (await httpRequest(args.node_url || 'http://127.0.0.1:3001', '/api/mcp/2026-07-28', 'POST', {
        method: 'order.submit',
        confirmed: true,
        items: args.items || [],
      }, { ...headers, 'Idempotency-Key': idemKey })).data;
    }
    default:
      throw new Error(`Unknown tool: ${name}`);
  }
}

function negotiateProtocol(clientVersion) {
  return SUPPORTED_MCP_PROTOCOLS.has(clientVersion) ? clientVersion : '2024-11-05';
}

function hasCommercePermission(scopeHeader, requiredScope) {
  const configuredToken = process.env.ORDERIX_COMMERCE_MCP_TOKEN || '';
  if (configuredToken && scopeHeader.bearer !== configuredToken) {
    return false;
  }
  const scopes = (scopeHeader.scopes || 'commerce:read,commerce:order')
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
  return scopes.includes(requiredScope);
}

function startExternalCommerceServer(port) {
  const commerceTools = TOOLS.filter((t) =>
    t.name === 'orderix_commerce_menu_stock' || t.name === 'orderix_commerce_order_intake',
  );
  const srv = http.createServer((req, res) => {
    if (req.method !== 'POST' || req.url !== '/mcp/2026-07-28') {
      res.writeHead(404, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ error: 'Not Found' }));
      return;
    }
    let body = '';
    req.on('data', (chunk) => { body += chunk; });
    req.on('end', async () => {
      let msg;
      try {
        msg = JSON.parse(body || '{}');
      } catch {
        res.writeHead(400, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } }));
        return;
      }
      const { id, method, params } = msg;
      const auth = String(req.headers.authorization || '');
      const bearer = auth.startsWith('Bearer ') ? auth.slice(7).trim() : '';
      const scopes = String(req.headers['x-orderix-scopes'] || 'commerce:read,commerce:order');
      if (method === 'initialize') {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({
          jsonrpc: '2.0',
          id,
          result: {
            protocolVersion: '2026-07-28',
            capabilities: { tools: {} },
            serverInfo: { name: `${SERVER_NAME}-commerce`, version: SERVER_VERSION },
          },
        }));
        return;
      }
      if (method === 'tools/list') {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ jsonrpc: '2.0', id, result: { tools: commerceTools } }));
        return;
      }
      if (method === 'tools/call') {
        const { name, arguments: toolArgs } = params || {};
        const reqScope = name === 'orderix_commerce_order_intake' ? 'commerce:order' : 'commerce:read';
        if ((name !== 'orderix_commerce_menu_stock' && name !== 'orderix_commerce_order_intake')
          || !hasCommercePermission({ bearer, scopes }, reqScope)) {
          res.writeHead(403, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ jsonrpc: '2.0', id, error: { code: -32003, message: 'Forbidden: insufficient commerce scope' } }));
          return;
        }
        try {
          const result = await handleToolCall(name, toolArgs || {});
          res.writeHead(200, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({
            jsonrpc: '2.0',
            id,
            result: { content: [{ type: 'text', text: JSON.stringify(result, null, 2) }] },
          }));
        } catch (err) {
          res.writeHead(400, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ jsonrpc: '2.0', id, error: { code: -32000, message: err.message } }));
        }
        return;
      }
      res.writeHead(404, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ jsonrpc: '2.0', id, error: { code: -32601, message: `Method not found: ${method}` } }));
    });
  });
  srv.listen(port, '127.0.0.1');
}

const commercePortIdx = process.argv.indexOf('--commerce-port');
const commercePort = commercePortIdx !== -1
  ? Number(process.argv[commercePortIdx + 1])
  : Number(process.env.ORDERIX_COMMERCE_MCP_PORT || 0);
if (commercePort > 0) {
  startExternalCommerceServer(commercePort);
}

const rl = readline.createInterface({ input: process.stdin, output: process.stdout, terminal: false });

rl.on('line', async (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  let msg;
  try {
    msg = JSON.parse(trimmed);
  } catch {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } }) + '\n');
    return;
  }

  const { id, method, params } = msg;
  if (method === 'initialize') {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0',
      id,
      result: {
        protocolVersion: negotiateProtocol(params && params.protocolVersion),
        capabilities: { tools: {} },
        serverInfo: { name: SERVER_NAME, version: SERVER_VERSION },
      },
    }) + '\n');
    return;
  }
  if (method === 'notifications/initialized') return;
  if (method === 'ping') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id, result: {} }) + '\n');
    return;
  }
  if (method === 'tools/list') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id, result: { tools: TOOLS } }) + '\n');
    return;
  }
  if (method === 'tools/call') {
    const { name, arguments: toolArgs } = params || {};
    try {
      const result = await handleToolCall(name, toolArgs || {});
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0',
        id,
        result: { content: [{ type: 'text', text: JSON.stringify(result, null, 2) }] },
      }) + '\n');
    } catch (err) {
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0',
        id,
        result: { content: [{ type: 'text', text: `Error executing tool: ${err.message}` }], isError: true },
      }) + '\n');
    }
    return;
  }
  if (id !== undefined && id !== null) {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0',
      id,
      error: { code: -32601, message: `Method not found: ${method}` },
    }) + '\n');
  }
});
