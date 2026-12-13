# System overview

OrderiX is an offline-first Tauri 2 desktop point-of-sale application. The **packaged** runtime is
the pure-Rust `crates/orderix-*` workspace (`orderix-cli serve`): Axum/Tokio servers backed by
`rusqlite` WAL SQLite, serving the static-export frontend, the API, the kitchen display, and the
server app from one process with no separate backend host. A legacy TypeScript runtime under
`main/` (Express + `better-sqlite3`) still runs for development and tests (`node dev-server.js`,
the Playwright fixture) and is linked into packaged builds as a SEA sidecar that the Rust spine
proxies selected customer-app paths to. Both runtimes serve the same ports and frontend.

This page is the map. Each server and lifecycle rule has its own page; see the links at the end.

## Processes and ports

| Surface | Default port | Module | Purpose |
| --- | --- | --- | --- |
| Main API and POS UI | `3001` | `build_api_router` in [`crates/orderix-core/src/server.rs`](../../crates/orderix-core/src/server.rs) (`start_unified_servers`) | REST API under `/api`, the static-export frontend, and the KDS WebSocket upgrade. |
| Kitchen Display | `3002` | `build_kds_router` in `server.rs` | Standalone KDS page, KDS REST endpoints, and `/ws/kds`, for a second screen or a tablet. |
| Server App | `3003` | `build_pwa_router_with_worker_port` in `server.rs` | Standalone waiter/server UI under `/server-standalone/`; legacy `/waiter` and `/shift-manager` paths redirect there, `/menu` redirects to `/kiosk`. |
| Sentinel | `3009` | `build_sentinel_router` in `server.rs` | Health, checkpoint, and peer-discovery endpoints. |

The Rust servers are started by `start_unified_servers` (`crates/orderix-core/src/server.rs:1984`),
invoked from `orderix-cli serve` (`crates/orderix-cli/src/main.rs:261`). In dev/test, the legacy
TypeScript servers under `main/` (`main/server.ts`, `main/kds-server.ts`, `main/server-app.ts`) bind
the same ports instead; `frontend_parity.rs` proxies `/customer-app`, `/qr-menu`, and the `/api`
wildcard to the `main/` SEA sidecar at `ORDERIX_INTERNAL_API_PORT` when one is present.

The KDS WebSocket is served at path `/kds` on **both** `:3001` and `:3002`, plus `/ws/kds` on
`:3002`. In the TypeScript runtime both servers call the same handler,
`setupKdsWebSocket` in [`main/services/kds.ts`](../../main/services/kds.ts); in the Rust runtime the
handlers are `kds_upgrade_or_page_handler` (`/kds`) and `kds_ws_handler` (`/ws/kds`) in
`crates/orderix-core/src/server.rs`. A KDS client behaves identically whichever port it connects to.

```mermaid
flowchart TB
  subgraph main["Packaged runtime: Rust orderix-cli serve"]
    DB[(SQLite<br/>rusqlite WAL)]
    API["Axum API :3001<br/>/api + static export"]
    KDS["KDS server :3002<br/>/api/kds + /kds-standalone"]
    APP["Server App :3003<br/>/server-standalone/"]
    SENT["Sentinel :3009"]
    SEASIDE["TS SEA sidecar<br/>main/ via ORDERIX_INTERNAL_API_PORT"]
    WS["KDS WebSocket /kds<br/>shared handler"]
    IPC["Tauri 2 IPC<br/>narrow native surface"]
  end

  API --> DB
  KDS --> DB
  APP -->|"redirects /waiter /shift-manager to /server-standalone/"| API
  API -.->|"frontend_parity proxy"| SEASIDE
  API -.->|"upgrade /kds"| WS
  KDS -.->|"upgrade /kds"| WS
  WS --> DB

  subgraph windows["Windows (all load over HTTP)"]
    POS["POS window<br/>localhost:3001"]
    KDSW["KDS window<br/>LAN IP:3002"]
    SAPPW["Server App window<br/>localhost:3003"]
  end

  POS -->|"http://"| API
  KDSW -->|"http://"| KDS
  SAPPW -->|"http://"| APP
  POS <-->|"contextBridge"| IPC
```

## Every window loads over HTTP

No window loads a `file://` URL. The POS window loads
`http://localhost:<main port>` so that the browser sees a single HTTP origin, which avoids
`file://` CORS and routing problems and keeps development and packaged behaviour identical. The
KDS window loads `http://<LAN IP>:<kds port>/kds`. The server app window loads its own origin on
`:3003`.

The main server also serves the static frontend export when it can find it, looking for
`frontend/out/` relative to the compiled output and `resources/frontend-out` in a packaged build.
When the export is missing it serves a placeholder page telling the developer to run
`npm run build:frontend` rather than failing.

## The port retry ladder

Each server resolves its own port at bind time rather than assuming the default. On `EADDRINUSE`
or `EACCES` it increments the port and retries, up to ten attempts measured from the base port,
before rejecting. Because the active port can differ from the default, nothing may hard-code
`3001`, `3002`, or `3003`.

Read the live port from the accessor, never from a literal:

| Constant | Read with |
| --- | --- |
| Main API | `getServerPort()` from [`main/server-state.ts`](../../main/server-state.ts) |
| KDS | `getKdsPort()` |
| Server App | `getServerAppPort()` from [`main/server-app-state.ts`](../../main/server-app-state.ts) |

Defaults come from the `PORT`, `KDS_PORT`, and `SERVER_APP_PORT` environment variables.

## LAN discovery

On startup the app advertises its OrderiX mDNS service on host `orderix.local`
(`crates/orderix-core/src/discovery.rs` in the Rust runtime), so the POS
resolves at `orderix.local:<main port>` on the LAN. The TXT record carries the app version and the
paths and ports of the KDS and server app surfaces, and the startup log prints the LAN IP as a
fallback for networks where mDNS resolution fails.

mDNS advertisement is skipped when `FLO_E2E_SKIP_OPTIONAL_NETWORK` is `1`, which is how the
end-to-end suites keep an offline fixture uncontended.

## The server app is a filtered proxy, not a second API

In the packaged Rust runtime, `:3003` serves the standalone waiter/server UI directly
(`/server-standalone/`) and redirects the legacy `/waiter`, `/menu`, and `/shift-manager` paths
there (`/menu` redirects to `/kiosk`); it no longer proxies business logic (since `v6.3.0`). In the legacy TypeScript runtime,
`main/server-app.ts` is a filtered proxy: it authenticates the caller, checks the role against the
server-app role set, and forwards a fixed list of paths to `http://127.0.0.1:<main port>/api/...`,
relaying method, query string, `Authorization` header, `Idempotency-Key`, and JSON body. Two
consequences matter when you work on that runtime:

- **Adding an endpoint to `:3001` does not expose it on `:3003`.** A path becomes reachable from
  the server app only when an explicit forwarding route is added to `main/server-app.ts`.
- **An unreachable main API surfaces as `502`** from the forwarding layer, and an aborted request
  as `503`.

When the server app feature is disabled, the authenticated middleware answers `404` rather than
revealing that the surface exists.

## Capability-based title bar detection

Whether the main window uses native caption controls or HTML fallback buttons is decided by probing
the platform and the runtime, never by inspecting a user-agent string. `resolveTitleBarMode` in
`src-tauri/tauri.conf.json` returns `native-overlay` for macOS, and for
Windows and Linux only when the Tauri 2 major version is at least 33 **and**
`BrowserWindow.prototype.setTitleBarOverlay` is actually a function; otherwise it returns
`html-fallback`. The resolved mode is reported to the renderer through the `get-status` IPC handler.

See [Desktop build and window surfaces](desktop-build.md) for the rest of the title-bar contract.

## Where to go next

| Subject | Page |
| --- | --- |
| Startup order, shutdown order, runtime recovery, and the dev-server divergence | [Runtime and lifecycle](runtime-and-lifecycle.md) |
| Static export boundary, IPC surface, title bar | [Desktop build](desktop-build.md) |
| Database file, migrations, backup and restore | [Data and migrations](data-and-migrations.md) |
| Stored timestamps and business-day boundaries | [Business time](business-time.md) |
| Auth, roles, and the boundaries the app does not harden | [Authentication and authorization](authentication-and-authorization.md) |
| Print pipeline, renderers, transports | [Printing](printing.md) |
| Tax engine and data-only packs | [Taxation](taxation.md) |
| Optional network features and offline degradation | [Cloud integrations](cloud-integrations.md) |
