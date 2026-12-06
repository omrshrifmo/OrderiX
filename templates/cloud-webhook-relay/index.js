// Stateless Cloud Webhook Relay Template for Dynamic-IP / CGNAT Merchants
const http = require('http');

const PORT = process.env.PORT || 8787;
const TARGET_TUNNEL = process.env.ORDERIX_TUNNEL_URL || 'http://127.0.0.1:3001';

http.createServer((req, res) => {
  res.writeHead(200, { 'Content-Type': 'application/json' });
  res.end(JSON.stringify({ ok: true, relay_target: TARGET_TUNNEL }));
}).listen(PORT, () => console.log(`OrderiX Webhook Relay listening on :${PORT}`));
