import { Router, type Request, type Response } from 'express';

export const customerPwaRoutes = Router();

const MANIFEST = {
  name: 'OrderiX Menu & Loyalty',
  short_name: 'OrderiX',
  description: 'Offline-capable LAN QR Menu, Self-Order & Loyalty Wallet',
  start_url: '/customer-app',
  scope: '/',
  display: 'standalone',
  background_color: '#090A0F',
  theme_color: '#0F766E',
  icons: [
    { src: '/assets/icon-192.png', sizes: '192x192', type: 'image/png', purpose: 'any maskable' },
    { src: '/assets/icon-512.png', sizes: '512x512', type: 'image/png', purpose: 'any maskable' },
  ],
};

const SERVICE_WORKER_JS = `
const CACHE_NAME = 'orderix-customer-pwa-v5.0.0';
const CORE_ASSETS = ['/customer-app', '/qr-menu', '/customer-app/manifest.json'];
self.addEventListener('install', (event) => {
  event.waitUntil(caches.open(CACHE_NAME).then((cache) => cache.addAll(CORE_ASSETS)).then(() => self.skipWaiting()));
});
self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches.keys().then((keys) => Promise.all(keys.filter((k) => k !== CACHE_NAME).map((k) => caches.delete(k))))
      .then(() => self.clients.claim())
  );
});
self.addEventListener('fetch', (event) => {
  const url = new URL(event.request.url);
  if (event.request.method !== 'GET') return;
  if (url.pathname.startsWith('/api/local-order-hub/menu')) {
    event.respondWith(
      fetch(event.request).then((res) => {
        const clone = res.clone();
        caches.open(CACHE_NAME).then((c) => c.put(event.request, clone));
        return res;
      }).catch(() => caches.match(event.request))
    );
    return;
  }
  event.respondWith(
    caches.match(event.request).then((cached) => cached || fetch(event.request))
  );
});
`.trim();

function buildCustomerAppHtml(): string {
  return `<!DOCTYPE html>
<html lang="en" dir="ltr">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=5" />
<meta name="theme-color" content="#0F766E" />
<link rel="manifest" href="/customer-app/manifest.json" />
<title>OrderiX — Menu & Loyalty</title>
<style>
  :root{--bg:#090A0F;--card:#121521;--teal:#0F766E;--amber:#B45309;--text:#F0F4FF;--muted:#8A93B2;--border:#24293D}
  *{box-sizing:border-box} body{margin:0;background:var(--bg);color:var(--text);font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif}
  header{display:flex;align-items:center;justify-content:space-between;padding:14px 16px;background:linear-gradient(135deg,#0F766E,#115E59);border-bottom:1px solid var(--border);position:sticky;top:0;z-index:20}
  .brand{display:flex;align-items:center;gap:10px;font-weight:700;font-size:18px}
  .btn{border:0;border-radius:10px;padding:9px 14px;font-weight:600;cursor:pointer;font-size:13px}
  .btn-primary{background:var(--teal);color:#fff} .btn-amber{background:var(--amber);color:#fff} .btn-ghost{background:#1D2234;color:var(--text);border:1px solid var(--border)}
  .wrap{max-width:980px;margin:0 auto;padding:16px}
  .tabs{display:flex;gap:8px;margin-bottom:14px;flex-wrap:wrap}
  .grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(210px,1fr));gap:12px}
  .card{background:var(--card);border:1px solid var(--border);border-radius:14px;padding:14px}
  .price{color:#34D399;font-weight:700;margin-top:4px}
  .row{display:flex;justify-content:space-between;align-items:center;gap:8px}
  input{background:#0E1019;border:1px solid var(--border);color:var(--text);border-radius:10px;padding:10px 12px;width:100%}
  .badge{display:inline-block;padding:2px 8px;border-radius:999px;font-size:11px;background:#1B3B38;color:#5EEAD4}
</style>
</head>
<body>
<header>
  <div class="brand">OrderiX <span class="badge" id="tableBadge">Takeaway / Dine-In</span></div>
  <div style="display:flex;gap:8px">
    <button class="btn btn-ghost" onclick="toggleLang()" id="langBtn">العربية</button>
    <button class="btn btn-amber" onclick="callWaiter()">Waiter / Bill</button>
  </div>
</header>
<main class="wrap">
  <div class="tabs">
    <button class="btn btn-primary" onclick="showPane('menu')" id="tabMenu">Menu</button>
    <button class="btn btn-ghost" onclick="showPane('cart')" id="tabCart">Cart (<span id="cartCount">0</span>)</button>
    <button class="btn btn-ghost" onclick="showPane('wallet')" id="tabWallet">Loyalty Wallet</button>
    <button class="btn btn-ghost" onclick="showPane('tracker')" id="tabTracker">Order Status</button>
  </div>
  <section id="paneMenu">
    <div id="menuGrid" class="grid"></div>
  </section>
  <section id="paneCart" style="display:none">
    <div class="card">
      <div id="cartItems"></div>
      <div class="row" style="margin-top:14px">
        <input id="custName" placeholder="Your name (optional)" />
        <input id="custPhone" placeholder="Phone (optional)" />
      </div>
      <div class="row" style="margin-top:12px">
        <strong>Total: <span id="cartTotal">0.00</span></strong>
        <button class="btn btn-primary" onclick="placeOrder()">Send Order</button>
      </div>
    </div>
  </section>
  <section id="paneWallet" style="display:none">
    <div class="card">
      <div class="row">
        <input id="walletPhone" placeholder="Enter your phone to view points & vouchers" />
        <button class="btn btn-primary" onclick="loadWallet()">Check</button>
      </div>
      <div id="walletResult" style="margin-top:12px"></div>
    </div>
  </section>
  <section id="paneTracker" style="display:none">
    <div class="card" id="trackerBox">No recent order placed on this device yet.</div>
  </section>
</main>
<script>
const params = new URLSearchParams(location.search);
const tableId = params.get('table') || '';
const tableToken = params.get('token') || '';
if (tableId) document.getElementById('tableBadge').textContent = 'Table #' + tableId;
let lang = 'en', products = [], cart = [];
function toggleLang(){
  lang = lang === 'en' ? 'ar' : 'en';
  document.documentElement.dir = lang === 'ar' ? 'rtl' : 'ltr';
  document.getElementById('langBtn').textContent = lang === 'ar' ? 'English' : 'العربية';
  document.getElementById('tabMenu').textContent = lang === 'ar' ? 'القائمة' : 'Menu';
  document.getElementById('tabWallet').textContent = lang === 'ar' ? 'محفظة الولاء' : 'Loyalty Wallet';
  document.getElementById('tabTracker').textContent = lang === 'ar' ? 'حالة الطلب' : 'Order Status';
}
function showPane(name){
  ['menu','cart','wallet','tracker'].forEach(p=>{
    document.getElementById('pane'+p[0].toUpperCase()+p.slice(1)).style.display = p===name ? 'block':'none';
  });
}
function renderMenu(){
  const g = document.getElementById('menuGrid');
  g.innerHTML = products.map(p=>\`<div class="card"><strong>\${p.name}</strong><div class="price">\${Number(p.price).toFixed(2)}</div><button class="btn btn-primary" style="margin-top:8px;width:100%" onclick="addCart('\${p.id}')">+ Add</button></div>\`).join('');
}
function addCart(id){
  const p = products.find(x=>String(x.id)===String(id));
  if(!p) return;
  const ex = cart.find(x=>String(x.product_id)===String(id));
  if(ex) ex.quantity += 1; else cart.push({product_id:p.id,product_name:p.name,quantity:1,unit_price:Number(p.price)});
  updateCart();
}
function updateCart(){
  document.getElementById('cartCount').textContent = String(cart.reduce((s,x)=>s+x.quantity,0));
  document.getElementById('cartTotal').textContent = cart.reduce((s,x)=>s+x.quantity*x.unit_price,0).toFixed(2);
  document.getElementById('cartItems').innerHTML = cart.length ? cart.map((c,i)=>\`<div class="row" style="padding:6px 0;border-bottom:1px solid #24293D"><span>\${c.product_name} x\${c.quantity}</span><button class="btn btn-ghost" onclick="cart.splice(\${i},1);updateCart()">Remove</button></div>\`).join('') : 'Cart is empty';
}
async function loadMenu(){
  try {
    const r = await fetch('/api/local-order-hub/menu');
    const d = await r.json();
    products = d.products || [];
    localStorage.setItem('orderix_cached_menu', JSON.stringify(products));
  } catch {
    products = JSON.parse(localStorage.getItem('orderix_cached_menu') || '[]');
  }
  renderMenu(); updateCart();
}
async function placeOrder(){
  if(!cart.length) return;
  const body = { order_type: tableId ? 'dine_in' : 'takeaway', table_id: tableId || null, customer_name: document.getElementById('custName').value, customer_phone: document.getElementById('custPhone').value, items: cart };
  const r = await fetch('/api/local-order-hub/orders',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
  const d = await r.json();
  if(d.order){
    localStorage.setItem('orderix_last_order', JSON.stringify(d.order));
    cart = []; updateCart();
    document.getElementById('trackerBox').innerHTML = '<strong>Order #' + (d.order.order_number || d.order.id) + '</strong> — Status: ' + d.order.status;
    showPane('tracker');
  }
}
async function callWaiter(){
  if(!tableId || !tableToken) return alert('Scan a table QR code to request a waiter.');
  await fetch('/api/customer-qr/call-waiter',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({table_id:tableId,token:tableToken,request_type:'call_waiter'})});
  alert('Waiter notified!');
}
async function loadWallet(){
  const ph = document.getElementById('walletPhone').value.trim();
  if(!ph) return;
  const r = await fetch('/api/loyalty/wallet/' + encodeURIComponent(ph));
  if(!r.ok){ document.getElementById('walletResult').textContent = 'Not found'; return; }
  const d = await r.json();
  document.getElementById('walletResult').innerHTML = '<div><strong>' + d.name + '</strong> — Points: ' + d.points_balance + '</div>' +
    (d.vouchers || []).map(v=>'<div class="card" style="margin-top:8px">Voucher: <strong>' + v.code + '</strong> (' + v.discount_value + (v.discount_type==='percent'?'%':'') + ')</div>').join('');
}
if('serviceWorker' in navigator){ navigator.serviceWorker.register('/customer-app/sw.js').catch(()=>{}); }
loadMenu();
</script>
</body>
</html>`;
}

customerPwaRoutes.get(['/customer-app', '/qr-menu'], (_req: Request, res: Response) => {
  res.setHeader('Content-Type', 'text/html; charset=utf-8');
  res.send(buildCustomerAppHtml());
});

customerPwaRoutes.get('/customer-app/manifest.json', (_req: Request, res: Response) => {
  res.setHeader('Content-Type', 'application/manifest+json');
  res.json(MANIFEST);
});

customerPwaRoutes.get('/customer-app/sw.js', (_req: Request, res: Response) => {
  res.setHeader('Content-Type', 'application/javascript');
  res.send(SERVICE_WORKER_JS);
});
