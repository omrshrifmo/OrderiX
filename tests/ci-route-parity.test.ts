/**
 * CI Route Parity & Anti-Stub Verification Suite
 *
 * Scans:
 *   1. Frontend (`frontend/src/**`), legacy renderer (`renderer/**`), and Rust inline
 *      Lite POS (`crates/orderix-core/src/server.rs` `LITE_POS_HTML`) for all HTTP
 *      (`api.*`, `fetch`, `axios.*`, `callEndpoint`, `endpoints` maps) and WebSocket
 *      (`new WebSocket(...)`) endpoints.
 *   2. Rust Axum backend (`crates/orderix-core/src/**\/*.rs`) for all `.route(...)`
 *      registrations, HTTP methods, WebSocket upgrades, `native_parity_handler`
 *      `"native": true` fallthroughs, and known static echo stubs.
 *   3. Optional live HTTP probe mode when `ROUTE_PARITY_LIVE=1` or `E2E_BASE_URL` is set.
 *
 * Usage: ts-node --transpile-only -P tests/tsconfig.json tests/ci-route-parity.test.ts
 */

import * as fs from 'node:fs';
import * as http from 'node:http';
import * as https from 'node:https';
import * as path from 'node:path';
import * as crypto from 'node:crypto';

const Module = require('module');
const originalLoad = Module._load;
Module._load = function (request: string) {
  // Pure static + HTTP probe test: avoid native better-sqlite3 ABI coupling in test-setup.
  if (typeof request === 'string' && request.endsWith('/main/db')) {
    return {
      initDatabase() {},
      getDatabase() {},
      closeDatabase() {},
      now: () => '1970-01-01T00:00:00.000Z',
    };
  }
  return originalLoad.apply(this, arguments as unknown as [string, unknown, boolean]);
};

const { assertOrThrow, assertEqualOrThrow } = require('./helpers/test-setup');

export type HttpMethod = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE' | 'ANY';

export interface FrontendCall {
  method: HttpMethod;
  path: string;
  rawPath: string;
  source: string;
  file: string;
  line: number;
}

export interface WebSocketCall {
  path: string;
  rawPath: string;
  file: string;
  line: number;
}

export interface BackendRoute {
  path: string;
  rawPath: string;
  methods: Set<HttpMethod>;
  handlers: Array<{ method: HttpMethod; handler: string }>;
  isWebSocket: boolean;
  isNativeEchoStub: boolean;
  stubReason?: string;
  file: string;
  line: number;
}

export interface ParityReport {
  missingRoutes: Array<{ call: FrontendCall; reason: string }>;
  methodMismatches: Array<{ call: FrontendCall; backend: BackendRoute }>;
  wsMismatches: Array<{ ws: WebSocketCall; backendWsPaths: string[] }>;
  stubRoutes: Array<{ call?: FrontendCall; backend: BackendRoute; reason: string }>;
}

const REPO_ROOT = path.resolve(__dirname, '..');

function walkFiles(dir: string, exts: Set<string>, excludePatterns: RegExp[] = []): string[] {
  const results: string[] = [];
  if (!fs.existsSync(dir)) return results;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const fullPath = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === 'node_modules' || entry.name === '.next' || entry.name === 'out' || entry.name === 'target') {
        continue;
      }
      results.push(...walkFiles(fullPath, exts, excludePatterns));
    } else if (entry.isFile()) {
      const ext = path.extname(entry.name);
      if (!exts.has(ext)) continue;
      if (excludePatterns.some((re) => re.test(fullPath))) continue;
      results.push(fullPath);
    }
  }
  return results.sort();
}

function lineOfOffset(content: string, offset: number): number {
  let line = 1;
  for (let i = 0; i < offset && i < content.length; i++) {
    if (content.charCodeAt(i) === 10) line++;
  }
  return line;
}

/**
 * Replaces JS/TS comments with spaces while preserving line numbers and string/template literals.
 */
function stripJsComments(src: string): string {
  const out: string[] = [];
  let i = 0;
  const n = src.length;
  const tplBraceStack: number[] = [];

  while (i < n) {
    const ch = src[i];
    const next = src[i + 1];

    // Inside template literal text (not inside ${...})
    if (tplBraceStack.length > 0 && tplBraceStack[tplBraceStack.length - 1] === -1) {
      if (ch === '\\') {
        out.push(ch, next ?? '');
        i += 2;
        continue;
      }
      if (ch === '`') {
        tplBraceStack.pop();
        out.push(ch);
        i++;
        continue;
      }
      if (ch === '$' && next === '{') {
        tplBraceStack[tplBraceStack.length - 1] = 1;
        out.push('${');
        i += 2;
        continue;
      }
      out.push(ch);
      i++;
      continue;
    }

    // String literals
    if (ch === "'" || ch === '"') {
      const quote = ch;
      out.push(ch);
      i++;
      while (i < n) {
        const sc = src[i];
        if (sc === '\\') {
          out.push(sc, src[i + 1] ?? '');
          i += 2;
          continue;
        }
        out.push(sc);
        i++;
        if (sc === quote) break;
      }
      continue;
    }

    // Start template literal
    if (ch === '`') {
      tplBraceStack.push(-1);
      out.push(ch);
      i++;
      continue;
    }

    // Track braces inside ${...}
    if (tplBraceStack.length > 0 && tplBraceStack[tplBraceStack.length - 1] > 0) {
      if (ch === '{') {
        tplBraceStack[tplBraceStack.length - 1]++;
      } else if (ch === '}') {
        tplBraceStack[tplBraceStack.length - 1]--;
        if (tplBraceStack[tplBraceStack.length - 1] === 0) {
          tplBraceStack[tplBraceStack.length - 1] = -1;
        }
      }
    }

    // Line comment
    if (ch === '/' && next === '/') {
      while (i < n && src[i] !== '\n') {
        out.push(' ');
        i++;
      }
      continue;
    }

    // Block comment
    if (ch === '/' && next === '*') {
      out.push('  ');
      i += 2;
      while (i < n && !(src[i] === '*' && src[i + 1] === '/')) {
        out.push(src[i] === '\n' ? '\n' : ' ');
        i++;
      }
      if (i < n) {
        out.push('  ');
        i += 2;
      }
      continue;
    }

    out.push(ch);
    i++;
  }
  return out.join('');
}

/**
 * Replaces Rust comments with spaces while preserving line numbers and strings (including r#"..."#).
 */
function stripRustComments(src: string): string {
  const out: string[] = [];
  let i = 0;
  const n = src.length;
  while (i < n) {
    const ch = src[i];
    const next = src[i + 1];

    // Raw string r#"..."# or r"..."
    if (ch === 'r' && (next === '"' || next === '#')) {
      let hashes = 0;
      let j = i + 1;
      while (j < n && src[j] === '#') {
        hashes++;
        j++;
      }
      if (j < n && src[j] === '"') {
        out.push(src.slice(i, j + 1));
        i = j + 1;
        while (i < n) {
          if (src[i] === '"') {
            let match = true;
            for (let k = 1; k <= hashes; k++) {
              if (src[i + k] !== '#') {
                match = false;
                break;
              }
            }
            if (match) {
              out.push(src.slice(i, i + 1 + hashes));
              i += 1 + hashes;
              break;
            }
          }
          out.push(src[i]);
          i++;
        }
        continue;
      }
    }

    // Normal string
    if (ch === '"') {
      out.push(ch);
      i++;
      while (i < n) {
        const sc = src[i];
        if (sc === '\\') {
          out.push(sc, src[i + 1] ?? '');
          i += 2;
          continue;
        }
        out.push(sc);
        i++;
        if (sc === '"') break;
      }
      continue;
    }

    // Line comment
    if (ch === '/' && next === '/') {
      while (i < n && src[i] !== '\n') {
        out.push(' ');
        i++;
      }
      continue;
    }

    // Nested block comment
    if (ch === '/' && next === '*') {
      let depth = 1;
      out.push('  ');
      i += 2;
      while (i < n && depth > 0) {
        if (src[i] === '/' && src[i + 1] === '*') {
          depth++;
          out.push('  ');
          i += 2;
        } else if (src[i] === '*' && src[i + 1] === '/') {
          depth--;
          out.push('  ');
          i += 2;
        } else {
          out.push(src[i] === '\n' ? '\n' : ' ');
          i++;
        }
      }
      continue;
    }

    out.push(ch);
    i++;
  }
  return out.join('');
}

/**
 * Reads a balanced delimiter group starting at openIdx (`(` or `{` or `[`).
 */
function readBalanced(src: string, openIdx: number, openCh: string, closeCh: string): { content: string; endIdx: number } | null {
  if (src[openIdx] !== openCh) return null;
  let depth = 1;
  let i = openIdx + 1;
  const n = src.length;
  const tplBraceStack: number[] = [];

  while (i < n && depth > 0) {
    const ch = src[i];
    const next = src[i + 1];

    if (tplBraceStack.length > 0 && tplBraceStack[tplBraceStack.length - 1] === -1) {
      if (ch === '\\') {
        i += 2;
        continue;
      }
      if (ch === '`') {
        tplBraceStack.pop();
        i++;
        continue;
      }
      if (ch === '$' && next === '{') {
        tplBraceStack[tplBraceStack.length - 1] = 1;
        i += 2;
        continue;
      }
      i++;
      continue;
    }

    if (ch === "'" || ch === '"') {
      const q = ch;
      i++;
      while (i < n) {
        if (src[i] === '\\') {
          i += 2;
          continue;
        }
        i++;
        if (src[i - 1] === q) break;
      }
      continue;
    }

    if (ch === '`') {
      tplBraceStack.push(-1);
      i++;
      continue;
    }

    if (tplBraceStack.length > 0 && tplBraceStack[tplBraceStack.length - 1] > 0) {
      if (ch === '{') {
        tplBraceStack[tplBraceStack.length - 1]++;
        if (openCh === '{') depth++;
      } else if (ch === '}') {
        tplBraceStack[tplBraceStack.length - 1]--;
        if (tplBraceStack[tplBraceStack.length - 1] === 0) {
          tplBraceStack[tplBraceStack.length - 1] = -1;
        }
        if (openCh === '{') depth--;
      }
      i++;
      continue;
    }

    if (ch === openCh) depth++;
    else if (ch === closeCh) depth--;
    i++;
  }

  if (depth !== 0) return null;
  return { content: src.slice(openIdx + 1, i - 1), endIdx: i };
}

/**
 * Splits a top-level argument list on commas, ignoring nested parens/brackets/braces/strings.
 */
function splitTopLevelArgs(argText: string): string[] {
  const args: string[] = [];
  let cur = '';
  let paren = 0;
  let bracket = 0;
  let brace = 0;
  const tplBraceStack: number[] = [];
  let i = 0;
  const n = argText.length;

  while (i < n) {
    const ch = argText[i];
    const next = argText[i + 1];

    if (tplBraceStack.length > 0 && tplBraceStack[tplBraceStack.length - 1] === -1) {
      cur += ch;
      if (ch === '\\') {
        cur += next ?? '';
        i += 2;
        continue;
      }
      if (ch === '`') {
        tplBraceStack.pop();
      } else if (ch === '$' && next === '{') {
        tplBraceStack[tplBraceStack.length - 1] = 1;
        cur += '{';
        i += 2;
        continue;
      }
      i++;
      continue;
    }

    if (ch === "'" || ch === '"') {
      const q = ch;
      cur += ch;
      i++;
      while (i < n) {
        const sc = argText[i];
        cur += sc;
        if (sc === '\\') {
          cur += argText[i + 1] ?? '';
          i += 2;
          continue;
        }
        i++;
        if (sc === q) break;
      }
      continue;
    }

    if (ch === '`') {
      tplBraceStack.push(-1);
      cur += ch;
      i++;
      continue;
    }

    if (tplBraceStack.length > 0 && tplBraceStack[tplBraceStack.length - 1] > 0) {
      if (ch === '{') tplBraceStack[tplBraceStack.length - 1]++;
      else if (ch === '}') {
        tplBraceStack[tplBraceStack.length - 1]--;
        if (tplBraceStack[tplBraceStack.length - 1] === 0) {
          tplBraceStack[tplBraceStack.length - 1] = -1;
        }
      }
      cur += ch;
      i++;
      continue;
    }

    if (ch === '(') paren++;
    else if (ch === ')') paren--;
    else if (ch === '[') bracket++;
    else if (ch === ']') bracket--;
    else if (ch === '{') brace++;
    else if (ch === '}') brace--;
    else if (ch === ',' && paren === 0 && bracket === 0 && brace === 0) {
      args.push(cur.trim());
      cur = '';
      i++;
      continue;
    }

    cur += ch;
    i++;
  }
  if (cur.trim()) args.push(cur.trim());
  return args;
}

export function normalizeRoutePath(raw: string, assumeApiPrefix = false): string {
  let p = raw.trim();
  // Strip origin/baseURL placeholders if present at start
  p = p.replace(/^https?:\/\/[^/]+/i, '');
  p = p.replace(/^(?:\$\{[^}]+\})+(?=\/)/, '');
  // Strip query string (including dynamic ?foo=... or static ?foo=bar)
  const qIdx = p.indexOf('?');
  if (qIdx >= 0) p = p.slice(0, qIdx);
  // Normalize JS ${...} first, then Axum {param}/{*rest}, then :param
  p = p.replace(/\$\{[^}]+\}/g, ':param');
  p = p.replace(/\{\*[^}]+\}/g, ':wildcard');
  p = p.replace(/\{[^}]+\}/g, ':param');
  p = p.replace(/:[A-Za-z_][A-Za-z0-9_]*/g, (m) => (m === ':wildcard' ? ':wildcard' : ':param'));
  if (!p.startsWith('/')) p = `/${p}`;
  p = p.replace(/\/+/g, '/');
  if (p.length > 1 && p.endsWith('/')) p = p.slice(0, -1);
  if (assumeApiPrefix && !p.startsWith('/api/') && p !== '/api') {
    p = `/api${p}`;
  }
  return p;
}

/**
 * Evaluates a JS string / template literal / concatenation expression into candidate raw paths,
 * resolving local string constants and simple ternary literal branches when provided.
 */
function resolveJsUrlExprs(expr: string, localConsts: Map<string, string>): string[] {
  const trimmed = expr.trim();
  if (!trimmed) return [];

  // Direct identifier reference (e.g. `mePath`, `loginPath`, `activateUrl`)
  if (/^[A-Za-z_$][A-Za-z0-9_$]*$/.test(trimmed)) {
    const val = localConsts.get(trimmed);
    return val ? [val] : [];
  }

  // Handle `expr.replace(':itemId', ...)`
  const replaceMatch = trimmed.match(/^([A-Za-z_$][A-Za-z0-9_$]*)\.replace\(/);
  if (replaceMatch) {
    const val = localConsts.get(replaceMatch[1]);
    return val ? [val] : [];
  }

  // Handle `A + B` concatenation (e.g. `"/api/catalog/search?q=" + encodeURIComponent(q)`)
  if (!trimmed.startsWith('`') && !trimmed.startsWith("'") && !trimmed.startsWith('"')) {
    const plusIdx = trimmed.indexOf('+');
    if (plusIdx > 0) {
      const firstPart = trimmed.slice(0, plusIdx).trim();
      const firstResolved = resolveJsUrlExprs(firstPart, localConsts);
      if (firstResolved.length > 0) {
        return firstResolved;
      }
    }
  }

  // Quoted string literal
  if ((trimmed.startsWith("'") && trimmed.endsWith("'")) || (trimmed.startsWith('"') && trimmed.endsWith('"'))) {
    return [trimmed.slice(1, -1)];
  }

  // Template literal
  if (trimmed.startsWith('`') && trimmed.endsWith('`')) {
    const inner = trimmed.slice(1, -1);
    let branches: string[] = [''];
    let i = 0;
    while (i < inner.length) {
      if (inner[i] === '$' && inner[i + 1] === '{') {
        const balanced = readBalanced(inner, i + 1, '{', '}');
        if (!balanced) return [];
        const innerExpr = balanced.content.trim();
        const ternaryMatch = innerExpr.match(/\?\s*(['"])([^'"]+)\1\s*:\s*(['"])([^'"]+)\3\s*$/);
        const isStart = branches.every((b) => b === '');

        if (isStart && localConsts.has(innerExpr)) {
          const v = localConsts.get(innerExpr)!;
          branches = branches.map((b) => b + v);
        } else if (
          isStart &&
          /^(?:baseUrl|origin|apiBase|BACKEND_URL|E2E_BASE_URL|window\.location\.(?:origin|host))$/i.test(innerExpr)
        ) {
          // Strip leading origin/baseUrl placeholder
        } else if (branches.every((b) => /^https?:\/\/\$\{/.test(b) || /^ws:\/\/\$\{/.test(b) || b === '${protocol}//')) {
          branches = branches.map((b) => b + ':host');
        } else if (
          branches.every((b) => b.endsWith('?') || b.endsWith('&')) ||
          /^(?:qs|query|queryString|searchParams)$/i.test(innerExpr)
        ) {
          if (branches.every((b) => !b.includes('?') && !b.endsWith('/'))) {
            break;
          }
          branches = branches.map((b) => b + ':param');
        } else if (branches.every((b) => b.includes('?'))) {
          branches = branches.map((b) => b + ':param');
        } else if (innerExpr.includes('?') && !ternaryMatch && branches.every((b) => !b.endsWith('/'))) {
          break;
        } else if (ternaryMatch && branches.length <= 4) {
          const optA = ternaryMatch[2];
          const optB = ternaryMatch[4];
          branches = branches.flatMap((b) => [b + optA, b + optB]);
        } else {
          branches = branches.map((b) => b + ':param');
        }
        i = balanced.endIdx;
      } else {
        const ch = inner[i];
        branches = branches.map((b) => b + ch);
        i++;
      }
    }
    return branches.filter((r) => Boolean(r) && r !== ':param');
  }

  // String concatenation starting with a quote or template literal
  const quoteConcat = trimmed.match(/^(['"`])((?:\\.|(?!\1)[\s\S])*)\1\s*\+/);
  if (quoteConcat) {
    return [quoteConcat[2]];
  }

  return [];
}

function extractMethodFromOptions(optText: string | undefined): HttpMethod {
  if (!optText) return 'GET';
  const m = optText.match(/\bmethod\s*:\s*['"`](GET|POST|PUT|PATCH|DELETE)['"`]/i);
  return m ? (m[1].toUpperCase() as HttpMethod) : 'GET';
}

export function extractFrontendCalls(repoRoot = REPO_ROOT): { httpCalls: FrontendCall[]; wsCalls: WebSocketCall[] } {
  const httpCalls: FrontendCall[] = [];
  const wsCalls: WebSocketCall[] = [];

  const frontendSrcDir = path.join(repoRoot, 'frontend', 'src');
  const rendererDir = path.join(repoRoot, 'renderer');

  const tsFiles = walkFiles(frontendSrcDir, new Set(['.ts', '.tsx', '.js', '.jsx']), [/\.test\./, /__tests__/]);

  for (const file of tsFiles) {
    const rawContent = fs.readFileSync(file, 'utf8');
    const clean = stripJsComments(rawContent);
    const relFile = path.relative(repoRoot, file);

    // Determine whether `api` in this file is lib/api (baseURL = .../api) or a standalone origin client
    const importsLibApi = /import\s+\w+\s+from\s+['"](?:@\/lib\/api|(?:\.\.?\/)+lib\/api)['"]/.test(clean);
    const hasStandaloneOriginClient = /axios\.create\(\s*\{\s*baseURL\s*:\s*window\.location\.origin/.test(clean);

    // Collect simple local string constants for resolving endpoint aliases (e.g. LOGIN_ENDPOINT)
    const localConsts = new Map<string, string>();
    const constRe = /\b(?:const|let)\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(['"`])((?:\\.|(?!\2)[^\\])*)\2/g;
    let cm: RegExpExecArray | null;
    while ((cm = constRe.exec(clean)) !== null) {
      if (cm[2] === '`') {
        const evaluated = resolveJsUrlExprs('`' + cm[3] + '`', localConsts);
        if (evaluated.length > 0) localConsts.set(cm[1], evaluated[0]);
      } else {
        localConsts.set(cm[1], cm[3]);
      }
    }
    // Handle `const loginPath = endpoints?.login ?? LOGIN_ENDPOINT;`
    const aliasRe = /\bconst\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*endpoints\?\.[A-Za-z0-9_]+\s*\?\?\s*([A-Za-z_][A-Za-z0-9_]*|['"][^'"]+['"])/g;
    while ((cm = aliasRe.exec(clean)) !== null) {
      const rhs = cm[2];
      if (rhs.startsWith("'") || rhs.startsWith('"')) {
        localConsts.set(cm[1], rhs.slice(1, -1));
      } else if (localConsts.has(rhs)) {
        localConsts.set(cm[1], localConsts.get(rhs)!);
      }
    }

    // Check if this file uses lib/api via parameter `api` (e.g. useKdsConnection)
    const isUseKdsHook = relFile.endsWith('useKdsConnection.ts');

    // 1. Scan `api.(get|post|put|patch|delete|request)` and `axios.(get|post|put|patch|delete|request)`
    const apiCallRe = /\b(api|axios)\.(get|post|put|patch|delete|request)\s*(?:<[^>()]*>)?\s*\(/g;
    let match: RegExpExecArray | null;
    while ((match = apiCallRe.exec(clean)) !== null) {
      const client = match[1];
      const verb = match[2].toUpperCase();
      const parenIdx = match.index + match[0].length - 1;
      const balanced = readBalanced(clean, parenIdx, '(', ')');
      if (!balanced) continue;

      const args = splitTopLevelArgs(balanced.content);
      const line = lineOfOffset(clean, match.index);
      const assumeApiPrefix =
        client === 'api' && !hasStandaloneOriginClient && (importsLibApi || isUseKdsHook);

      if (verb === 'REQUEST') {
        const objArg = args[0] || '';
        const urlMatch = objArg.match(/\burl\s*:\s*([^,}\n]+)/);
        const methodMatch = objArg.match(/\bmethod\s*:\s*['"`](GET|POST|PUT|PATCH|DELETE)['"`]/i);
        if (urlMatch && methodMatch) {
          for (const raw of resolveJsUrlExprs(urlMatch[1], localConsts)) {
            if (raw.startsWith('/')) {
              httpCalls.push({
                method: methodMatch[1].toUpperCase() as HttpMethod,
                path: normalizeRoutePath(raw, assumeApiPrefix),
                rawPath: raw,
                source: `${client}.request`,
                file: relFile,
                line,
              });
            }
          }
        }
        continue;
      }

      if (args.length === 0) continue;
      for (const raw of resolveJsUrlExprs(args[0], localConsts)) {
        if (!raw.startsWith('/') && !raw.startsWith('http')) continue;
        const norm = normalizeRoutePath(raw, assumeApiPrefix);
        if (!norm.startsWith('/api/') && !assumeApiPrefix) continue;

        httpCalls.push({
          method: verb as HttpMethod,
          path: norm,
          rawPath: raw,
          source: `${client}.${verb.toLowerCase()}`,
          file: relFile,
          line,
        });
      }
    }

    // 2. Scan `fetch(...)`
    const fetchRe = /\bfetch\s*\(/g;
    while ((match = fetchRe.exec(clean)) !== null) {
      // Avoid matching declarations like `function fetch(`
      const prevSlice = clean.slice(Math.max(0, match.index - 16), match.index);
      if (/\bfunction\s+$/.test(prevSlice)) continue;
      const parenIdx = match.index + match[0].length - 1;
      const balanced = readBalanced(clean, parenIdx, '(', ')');
      if (!balanced) continue;
      const args = splitTopLevelArgs(balanced.content);
      if (args.length === 0) continue;
      const method = extractMethodFromOptions(args[1]);
      for (const raw of resolveJsUrlExprs(args[0], localConsts)) {
        // Ignore external URLs
        if (/^https?:\/\//i.test(raw) && !/localhost|127\.0\.0\.1|\$\{/.test(raw)) {
          continue;
        }
        const norm = normalizeRoutePath(raw, false);
        if (!norm.startsWith('/api/')) continue;
        httpCalls.push({
          method,
          path: norm,
          rawPath: raw,
          source: 'fetch',
          file: relFile,
          line: lineOfOffset(clean, match.index),
        });
      }
    }

    // 3. Scan `standaloneEndpoints` object in kds-standalone/page.tsx
    const endpointsObjRe = /\bstandaloneEndpoints\s*=\s*\{/g;
    while ((match = endpointsObjRe.exec(clean)) !== null) {
      const braceIdx = match.index + match[0].length - 1;
      const balanced = readBalanced(clean, braceIdx, '{', '}');
      if (!balanced) continue;
      const methodMap: Record<string, HttpMethod> = {
        login: 'POST',
        me: 'GET',
        logout: 'POST',
        orders: 'GET',
        itemStatus: 'PATCH',
      };
      const kvRe = /\b(login|me|logout|orders|itemStatus)\s*:\s*['"`]([^'"`]+)['"`]/g;
      let kv: RegExpExecArray | null;
      while ((kv = kvRe.exec(balanced.content)) !== null) {
        const method = methodMap[kv[1]] || 'GET';
        httpCalls.push({
          method,
          path: normalizeRoutePath(kv[2], false),
          rawPath: kv[2],
          source: 'standaloneEndpoints',
          file: relFile,
          line: lineOfOffset(clean, match.index),
        });
      }
    }

    // 4. Scan `callEndpoint(..., '/api/...', 'GET|POST', ...)` in operations-v6/page.tsx
    const callEndpointRe = /\bcallEndpoint\s*\(/g;
    while ((match = callEndpointRe.exec(clean)) !== null) {
      const prevSlice = clean.slice(Math.max(0, match.index - 16), match.index);
      if (/\b(?:const|let|function)\s+$/.test(prevSlice)) continue;
      const parenIdx = match.index + match[0].length - 1;
      const balanced = readBalanced(clean, parenIdx, '(', ')');
      if (!balanced) continue;
      const args = splitTopLevelArgs(balanced.content);
      if (args.length < 3) continue;
      const resolvedUrls = resolveJsUrlExprs(args[1], localConsts);
      const methodMatch = args[2].match(/^['"`](GET|POST|PUT|PATCH|DELETE)['"`]$/i);
      if (resolvedUrls.length > 0 && methodMatch) {
        for (const raw of resolvedUrls) {
          httpCalls.push({
            method: methodMatch[1].toUpperCase() as HttpMethod,
            path: normalizeRoutePath(raw, false),
            rawPath: raw,
            source: 'callEndpoint',
            file: relFile,
            line: lineOfOffset(clean, match.index),
          });
        }
      }
    }

    // 5. Scan `useSyncServerLanguage('/api/...')` / `fetchServerInfo(..., '/api/...')` defaults
    const syncLangRe = /\b(?:useSyncServerLanguage|fetchServerInfo)\s*\(([^)]+)\)/g;
    while ((match = syncLangRe.exec(clean)) !== null) {
      const apiMatch = match[1].match(/['"`](\/api\/[^'"`]+)['"`]/);
      if (apiMatch) {
        httpCalls.push({
          method: 'GET',
          path: normalizeRoutePath(apiMatch[1], false),
          rawPath: apiMatch[1],
          source: 'server-language',
          file: relFile,
          line: lineOfOffset(clean, match.index),
        });
      }
    }

    // 6. Scan `new WebSocket(...)`
    const wsRe = /\bnew\s+WebSocket\s*\(/g;
    while ((match = wsRe.exec(clean)) !== null) {
      const parenIdx = match.index + match[0].length - 1;
      const balanced = readBalanced(clean, parenIdx, '(', ')');
      if (!balanced) continue;
      const arg = balanced.content.trim();
      let wsExpr = arg;
      if (/^[A-Za-z_$][A-Za-z0-9_$]*$/.test(arg)) {
        // Look backwards in the file for the closest assignment to <arg> (preferring non-empty value)
        const before = clean.slice(Math.max(0, match.index - 1200), match.index);
        const assignMatches = [...before.matchAll(new RegExp(`\\b(?:(?:const|let|var)\\s+)?${arg}\\s*=\\s*([^;=\\n][^;\\n]*)`, 'g'))]
          .map((m) => m[1].trim())
          .filter((rhs) => rhs !== "''" && rhs !== '""' && rhs !== '``');
        if (assignMatches.length > 0) {
          wsExpr = assignMatches[assignMatches.length - 1];
        }
      }
      const resolveHelperMatch = wsExpr.match(/\bresolveWsUrl\s*\(\s*(['"`])([^'"`]+)\1/);
      const wsPathMatch = wsExpr.match(/\/\/(?:\$\{[^}]+\}|[^/`'"]+)(\/[^`'"]*)/);
      const rawWsPath = resolveHelperMatch
        ? resolveHelperMatch[2]
        : wsPathMatch
          ? wsPathMatch[1]
          : wsExpr;
      wsCalls.push({
        path: normalizeRoutePath(rawWsPath, false),
        rawPath: rawWsPath,
        file: relFile,
        line: lineOfOffset(clean, match.index),
      });
    }
  }

  // Scan renderer/** (.html / .js / .ts)
  const rendererFiles = walkFiles(rendererDir, new Set(['.html', '.js', '.ts']));
  for (const file of rendererFiles) {
    const raw = fs.readFileSync(file, 'utf8');
    const relFile = path.relative(repoRoot, file);
    const clean = stripJsComments(raw);
    const fetchRe = /\bfetch\s*\(([^)]+)\)/g;
    let m: RegExpExecArray | null;
    while ((m = fetchRe.exec(clean)) !== null) {
      const args = splitTopLevelArgs(m[1]);
      const urlExpr = args[0] || '';
      const apiIdx = urlExpr.indexOf('/api/');
      if (apiIdx >= 0) {
        const endQuote = urlExpr.slice(apiIdx).search(/['"`]/);
        const rawPath = endQuote >= 0 ? urlExpr.slice(apiIdx, apiIdx + endQuote) : urlExpr.slice(apiIdx);
        httpCalls.push({
          method: extractMethodFromOptions(args[1]),
          path: normalizeRoutePath(rawPath, false),
          rawPath,
          source: 'renderer-fetch',
          file: relFile,
          line: lineOfOffset(raw, m.index),
        });
      }
    }
    const wsRe = /\bnew\s+WebSocket\s*\(([^)]+)\)/g;
    while ((m = wsRe.exec(clean)) !== null) {
      const arg = m[1].trim();
      let wsExpr = arg;
      if (/^[A-Za-z_$][A-Za-z0-9_$]*$/.test(arg)) {
        const before = clean.slice(Math.max(0, m.index - 600), m.index);
        const assignMatches = [...before.matchAll(new RegExp(`\\b(?:const|let|var)\\s+${arg}\\s*=\\s*([^;\\n]+)`, 'g'))];
        if (assignMatches.length > 0) wsExpr = assignMatches[assignMatches.length - 1][1].trim();
      }
      const wsPathMatch = wsExpr.match(/\/\/(?:\$\{[^}]+\}|[^/`'"]+)(\/[^`'"]*)/);
      const rawWsPath = wsPathMatch ? wsPathMatch[1] : wsExpr;
      wsCalls.push({
        path: normalizeRoutePath(rawWsPath, false),
        rawPath: rawWsPath,
        file: relFile,
        line: lineOfOffset(raw, m.index),
      });
    }
  }

  // Scan LITE_POS_HTML inside crates/orderix-core/src/server.rs
  const serverRsPath = path.join(repoRoot, 'crates', 'orderix-core', 'src', 'server.rs');
  if (fs.existsSync(serverRsPath)) {
    const serverRs = fs.readFileSync(serverRsPath, 'utf8');
    const liteMatch = serverRs.match(/const\s+LITE_POS_HTML\s*:\s*&str\s*=\s*r#"([\s\S]*?)"#;/);
    if (liteMatch) {
      const liteHtml = liteMatch[1];
      const baseLine = lineOfOffset(serverRs, liteMatch.index || 0);
      const reqRe = /\breq\s*\(\s*['"](GET|POST|PUT|PATCH|DELETE)['"]\s*,\s*(['"][^'"]+['"][^,)]*)/g;
      let m: RegExpExecArray | null;
      while ((m = reqRe.exec(liteHtml)) !== null) {
        const literal = m[2].match(/^['"]([^'"]+)['"]/);
        if (literal) {
          httpCalls.push({
            method: m[1].toUpperCase() as HttpMethod,
            path: normalizeRoutePath(literal[1], false),
            rawPath: literal[1],
            source: 'LITE_POS_HTML',
            file: 'crates/orderix-core/src/server.rs (LITE_POS_HTML)',
            line: baseLine + lineOfOffset(liteHtml, m.index) - 1,
          });
        }
      }
      const liteFetchRe = /\bfetch\s*\(\s*(['"`][^'"`]+['"`])/g;
      while ((m = liteFetchRe.exec(liteHtml)) !== null) {
        const rawPath = m[1].slice(1, -1);
        if (rawPath.startsWith('/api/')) {
          httpCalls.push({
            method: 'GET',
            path: normalizeRoutePath(rawPath, false),
            rawPath,
            source: 'LITE_POS_HTML',
            file: 'crates/orderix-core/src/server.rs (LITE_POS_HTML)',
            line: baseLine + lineOfOffset(liteHtml, m.index) - 1,
          });
        }
      }
    }
  }

  return { httpCalls, wsCalls };
}

interface RustFnInfo {
  name: string;
  body: string;
  file: string;
}

/**
 * Extracts `async fn <name>(...) ... { ... }` bodies across crates/orderix-core/src/**\/*.rs.
 */
function extractRustFunctions(rsFiles: string[]): Map<string, RustFnInfo> {
  const fns = new Map<string, RustFnInfo>();
  for (const file of rsFiles) {
    const clean = stripRustComments(fs.readFileSync(file, 'utf8'));
    const fnRe = /\b(?:pub(?:\([^)]*\))?\s+)?async\s+fn\s+([a-zA-Z0-9_]+)\s*\(/g;
    let m: RegExpExecArray | null;
    while ((m = fnRe.exec(clean)) !== null) {
      const name = m[1];
      const braceIdx = clean.indexOf('{', m.index + m[0].length);
      if (braceIdx < 0) continue;
      // Find balanced `{ ... }` before function signature ends
      const sigPart = clean.slice(m.index, braceIdx);
      if (sigPart.includes(';')) continue;
      const balanced = readBalanced(clean, braceIdx, '{', '}');
      if (!balanced) continue;
      fns.set(name, { name, body: balanced.content, file });
    }
  }
  return fns;
}

/**
 * Parses `native_parity_handler` in `frontend_parity.rs` to determine which path prefixes/exact paths
 * are genuinely handled before falling through to `json!({ "ok": true, "native": true, ... })`.
 */
function parseNativeParityCoveredMatcher(fnBody: string | undefined): (normPath: string, methods: Set<HttpMethod>) => boolean {
  if (!fnBody || !fnBody.includes('"native": true')) {
    return () => true;
  }
  // Extract exact matches (`path == "..."`) and prefix matches (`path.starts_with("...")`)
  // occurring before the `"native": true` fallback line.
  const fallbackIdx = fnBody.indexOf('"native": true');
  const activeSlice = fnBody.slice(0, fallbackIdx);

  const exactMatches = new Set<string>();
  const prefixMatches: string[] = [];

  for (const m of activeSlice.matchAll(/path\s*==\s*"([^"]+)"/g)) {
    exactMatches.add(normalizeRoutePath(m[1], false));
  }
  for (const m of activeSlice.matchAll(/path\.starts_with\(\s*"([^"]+)"\s*\)/g)) {
    // Ignore sub-path `/api/bills/` check paired with `ends_with` unless `/api/bills` is also present
    prefixMatches.push(m[1]);
  }

  return (normPath: string) => {
    if (exactMatches.has(normPath)) return true;
    for (const prefix of prefixMatches) {
      if (prefix === '/api/bills/') {
        if (normPath.startsWith('/api/bills/') && (normPath.endsWith('/payments') || normPath.endsWith('/pay'))) {
          return true;
        }
        continue;
      }
      if (normPath.startsWith(prefix)) return true;
    }
    return false;
  };
}

function classifyStubHandler(
  handlerName: string,
  normPath: string,
  methods: Set<HttpMethod>,
  rustFns: Map<string, RustFnInfo>,
  nativeCovered: (normPath: string, methods: Set<HttpMethod>) => boolean,
): { isStub: boolean; reason?: string } {
  if (handlerName === 'native_parity_handler') {
    if (!nativeCovered(normPath, methods)) {
      return {
        isStub: true,
        reason: `falls through to native_parity_handler "native": true echo`,
      };
    }
    return { isStub: false };
  }

  const fnInfo = rustFns.get(handlerName);
  if (!fnInfo) return { isStub: false };
  const body = fnInfo.body;

  if (/"native"\s*:\s*true/.test(body)) {
    return { isStub: true, reason: `${handlerName} returns "native": true echo` };
  }

  if (/"printed"\s*:\s*true/.test(body)) {
    const hasRealTransport =
      /orderix_print|TcpStream|std::process::Command|tokio::process::Command|send_to_printer|dispatch_print|execute_print|print_raw_bytes|spool/i.test(
        body,
      );
    if (!hasRealTransport) {
      return { isStub: true, reason: `${handlerName} returns "printed": true without print transport I/O` };
    }
  }

  if (/"found"\s*:\s*false/.test(body) && !/\b(?:conn|db|query_row|prepare|SELECT)\b/.test(body)) {
    return { isStub: true, reason: `${handlerName} returns static "found": false without DB query` };
  }

  if (/"loggedOut"\s*:\s*true/.test(body) && !/\b(?:conn|db|revoke|revoked_tokens|DELETE|INSERT|UPDATE)\b/i.test(body)) {
    return { isStub: true, reason: `${handlerName} returns "loggedOut": true without server-side token revocation` };
  }

  if (
    /item_status|kds_item_status/.test(handlerName) &&
    /"ok"\s*:\s*true/.test(body) &&
    !/\b(?:conn|db|UPDATE|INSERT)\b/.test(body)
  ) {
    return { isStub: true, reason: `${handlerName} echoes item status without persisting to SQLite` };
  }

  return { isStub: false };
}

export function extractBackendRoutes(repoRoot = REPO_ROOT): BackendRoute[] {
  const coreSrcDir = path.join(repoRoot, 'crates', 'orderix-core', 'src');
  const rsFiles = walkFiles(coreSrcDir, new Set(['.rs']));
  const rustFns = extractRustFunctions(rsFiles);
  const nativeFn = rustFns.get('native_parity_handler');
  const nativeCovered = parseNativeParityCoveredMatcher(nativeFn?.body);

  const routes: BackendRoute[] = [];

  for (const file of rsFiles) {
    const raw = fs.readFileSync(file, 'utf8');
    const clean = stripRustComments(raw);
    const relFile = path.relative(repoRoot, file);

    // Find boundaries of build_pwa_router* so we don't treat port 3003's `/api/{*rest}` reverse proxy as an API route
    let pwaStart = -1;
    let pwaEnd = -1;
    const pwaMatch = clean.match(/pub\s+fn\s+build_pwa_router_with_worker_port\b[^{]*\{/);
    if (pwaMatch && pwaMatch.index !== undefined) {
      const braceIdx = pwaMatch.index + pwaMatch[0].length - 1;
      const bal = readBalanced(clean, braceIdx, '{', '}');
      if (bal) {
        pwaStart = pwaMatch.index;
        pwaEnd = bal.endIdx;
      }
    }

    const routeRe = /\.route\s*\(/g;
    let m: RegExpExecArray | null;
    while ((m = routeRe.exec(clean)) !== null) {
      if (pwaStart >= 0 && m.index >= pwaStart && m.index <= pwaEnd) {
        // Only keep explicit non-wildcard PWA endpoints, skip `/api/{*rest}` and `/assets/{*rest}` reverse proxy
        const preview = clean.slice(m.index, m.index + 80);
        if (preview.includes('/api/{*rest}') || preview.includes('/assets/{*rest}')) {
          continue;
        }
      }

      const parenIdx = m.index + m[0].length - 1;
      const balanced = readBalanced(clean, parenIdx, '(', ')');
      if (!balanced) continue;
      const args = splitTopLevelArgs(balanced.content);
      if (args.length < 2) continue;

      const pathMatch = args[0].match(/^"([^"]+)"$/);
      if (!pathMatch) continue;
      const rawPath = pathMatch[1];
      const normPath = normalizeRoutePath(rawPath, false);
      const handlerExpr = args.slice(1).join(', ');

      const methods = new Set<HttpMethod>();
      const handlers: Array<{ method: HttpMethod; handler: string }> = [];
      let isWebSocket = false;

      const methodCallRe = /\b(get|post|put|patch|delete|any)\s*\(/g;
      let hm: RegExpExecArray | null;
      while ((hm = methodCallRe.exec(handlerExpr)) !== null) {
        const verb = hm[1].toUpperCase() as HttpMethod;
        const hParen = hm.index + hm[0].length - 1;
        const hBal = readBalanced(handlerExpr, hParen, '(', ')');
        const handlerName = hBal ? hBal.content.trim().split(/[\s(]/)[0] : '';

        if (verb === 'ANY') {
          for (const mv of ['GET', 'POST', 'PUT', 'PATCH', 'DELETE'] as HttpMethod[]) {
            methods.add(mv);
          }
          handlers.push({ method: 'ANY', handler: handlerName });
        } else {
          methods.add(verb);
          handlers.push({ method: verb, handler: handlerName });
        }

        if (handlerName) {
          const bareName = handlerName.split('::').pop() || handlerName;
          const fnBody = rustFns.get(bareName)?.body || rustFns.get(handlerName)?.body || '';
          if (bareName.includes('ws_handler') || bareName.includes('_ws_') || /WebSocketUpgrade|on_upgrade/.test(fnBody)) {
            isWebSocket = true;
          }
        }
      }

      // Check inline closure WebSocketUpgrade or ws_handler reference
      if (/ws_handler|_ws_|WebSocketUpgrade|on_upgrade/.test(handlerExpr)) {
        isWebSocket = true;
      }

      let isNativeEchoStub = false;
      let stubReason: string | undefined;
      for (const h of handlers) {
        if (!h.handler) continue;
        const stubCheck = classifyStubHandler(h.handler, normPath, methods, rustFns, nativeCovered);
        if (stubCheck.isStub) {
          isNativeEchoStub = true;
          stubReason = stubCheck.reason;
          break;
        }
      }

      routes.push({
        path: normPath,
        rawPath,
        methods,
        handlers,
        isWebSocket,
        isNativeEchoStub,
        stubReason,
        file: relFile,
        line: lineOfOffset(raw, m.index),
      });
    }
  }

  return routes;
}

export function pathsMatch(frontendPath: string, backendPath: string): boolean {
  if (frontendPath === backendPath) return true;
  const fSegs = frontendPath.split('/').filter(Boolean);
  const bSegs = backendPath.split('/').filter(Boolean);

  for (let i = 0; i < bSegs.length; i++) {
    const bSeg = bSegs[i];
    if (bSeg === ':wildcard') {
      return fSegs.length >= i;
    }
    if (i >= fSegs.length) return false;
    const fSeg = fSegs[i];
    if (bSeg === ':param' || fSeg === ':param') continue;
    if (bSeg !== fSeg) return false;
  }

  return fSegs.length === bSegs.length;
}

export function verifyParity(
  httpCalls: FrontendCall[],
  wsCalls: WebSocketCall[],
  backendRoutes: BackendRoute[],
): ParityReport {
  const missingRoutes: ParityReport['missingRoutes'] = [];
  const methodMismatches: ParityReport['methodMismatches'] = [];
  const wsMismatches: ParityReport['wsMismatches'] = [];
  const stubRoutes: ParityReport['stubRoutes'] = [];
  const seenStubBackends = new Set<string>();

  for (const call of httpCalls) {
    const matchingBackends = backendRoutes.filter((r) => pathsMatch(call.path, r.path));
    if (matchingBackends.length === 0) {
      missingRoutes.push({ call, reason: `No backend Axum route matches ${call.method} ${call.path}` });
      continue;
    }

    const methodCompatible = matchingBackends.find(
      (r) => r.methods.has(call.method) || r.methods.has('ANY'),
    );
    if (!methodCompatible) {
      methodMismatches.push({ call, backend: matchingBackends[0] });
      continue;
    }

    if (methodCompatible.isNativeEchoStub) {
      const key = `${methodCompatible.file}:${methodCompatible.line}:${methodCompatible.path}`;
      seenStubBackends.add(key);
      stubRoutes.push({
        call,
        backend: methodCompatible,
        reason: methodCompatible.stubReason || 'stub handler',
      });
    }
  }

  // Also flag every backend parity route that falls through to native echo or static stub
  for (const br of backendRoutes) {
    if (!br.isNativeEchoStub) continue;
    const key = `${br.file}:${br.line}:${br.path}`;
    if (!seenStubBackends.has(key)) {
      seenStubBackends.add(key);
      stubRoutes.push({
        backend: br,
        reason: br.stubReason || 'stub handler',
      });
    }
  }

  const backendWsRoutes = backendRoutes.filter((r) => r.isWebSocket);
  const backendWsPaths = backendWsRoutes.map((r) => r.path);
  for (const ws of wsCalls) {
    const matched = backendWsRoutes.some((r) => pathsMatch(ws.path, r.path));
    if (!matched) {
      wsMismatches.push({ ws, backendWsPaths });
    }
  }

  return { missingRoutes, methodMismatches, wsMismatches, stubRoutes };
}

function mintProbeToken(): string {
  const secret = process.env.JWT_SECRET || 'e2e-test-secret';
  const header = Buffer.from(JSON.stringify({ alg: 'HS256', typ: 'JWT' })).toString('base64url');
  const payload = Buffer.from(
    JSON.stringify({
      userId: 'e2e-owner',
      email: 'owner@orderix.local',
      role: 'owner',
      iat: Math.floor(Date.now() / 1000),
      exp: Math.floor(Date.now() / 1000) + 3600,
    }),
  ).toString('base64url');
  const sig = crypto.createHmac('sha256', secret).update(`${header}.${payload}`).digest('base64url');
  return `${header}.${payload}.${sig}`;
}

function sendDirectHttpRequest(
  targetUrl: string,
  method: string,
  token: string,
): Promise<{ status: number; body: string }> {
  return new Promise((resolve, reject) => {
    const urlObj = new URL(targetUrl);
    const transport = urlObj.protocol === 'https:' ? https : http;
    const hasBody = method === 'POST' || method === 'PUT' || method === 'PATCH';
    const bodyText = hasBody ? '{}' : undefined;
    const req = transport.request(
      {
        hostname: urlObj.hostname,
        port: urlObj.port,
        path: urlObj.pathname + urlObj.search,
        method,
        timeout: 5000,
        headers: {
          Authorization: `Bearer ${token}`,
          Accept: 'application/json',
          ...(hasBody ? { 'Content-Type': 'application/json', 'Content-Length': String(Buffer.byteLength(bodyText!)) } : {}),
        },
      },
      (res) => {
        const chunks: Buffer[] = [];
        res.on('data', (chunk) => chunks.push(chunk));
        res.on('end', () => {
          resolve({
            status: res.statusCode ?? 0,
            body: Buffer.concat(chunks).toString('utf8'),
          });
        });
      },
    );
    req.on('timeout', () => req.destroy(new Error(`HTTP timeout for ${method} ${targetUrl}`)));
    req.on('error', reject);
    if (bodyText) req.write(bodyText);
    req.end();
  });
}

async function runLiveHttpProbes(baseUrl: string, httpCalls: FrontendCall[]): Promise<string[]> {
  process.env.NO_PROXY = process.env.NO_PROXY || '127.0.0.1,localhost';
  const token = process.env.ROUTE_PARITY_TOKEN || mintProbeToken();
  const seen = new Set<string>();
  const failures: string[] = [];

  for (const call of httpCalls) {
    const concretePath = call.path.replace(/:param/g, 'probe-id-1').replace(/:wildcard/g, 'probe-id-1');
    const key = `${call.method} ${concretePath}`;
    if (seen.has(key)) continue;
    seen.add(key);

    const url = `${baseUrl.replace(/\/$/, '')}${concretePath}`;
    const res = await sendDirectHttpRequest(url, call.method, token);
    if (res.status === 404 || res.status === 405) {
      failures.push(`${key} returned HTTP ${res.status}`);
      continue;
    }
    try {
      const parsed = JSON.parse(res.body);
      if (parsed && parsed.native === true) {
        failures.push(`${key} returned {"native": true} echo stub`);
      }
    } catch {
      // Non-JSON responses (e.g. binary/CSV) are fine as long as not 404/405
    }
  }
  return failures;
}

function runSelfCheck(): void {
  console.log('CI Route Parity — Self-Check (synthetic defect detection)');

  const syntheticBackend: BackendRoute[] = [
    {
      path: '/api/health',
      rawPath: '/api/health',
      methods: new Set(['GET']),
      handlers: [{ method: 'GET', handler: 'health_handler' }],
      isWebSocket: false,
      isNativeEchoStub: false,
      file: 'synthetic.rs',
      line: 1,
    },
    {
      path: '/api/stub-echo',
      rawPath: '/api/stub-echo',
      methods: new Set(['GET', 'POST', 'PUT', 'PATCH', 'DELETE']),
      handlers: [{ method: 'ANY', handler: 'native_parity_handler' }],
      isWebSocket: false,
      isNativeEchoStub: true,
      stubReason: 'synthetic "native": true echo',
      file: 'synthetic.rs',
      line: 2,
    },
    {
      path: '/ws',
      rawPath: '/ws',
      methods: new Set(['GET']),
      handlers: [{ method: 'GET', handler: 'ws_handler' }],
      isWebSocket: true,
      isNativeEchoStub: false,
      file: 'synthetic.rs',
      line: 3,
    },
  ];

  const missingReport = verifyParity(
    [{ method: 'GET', path: '/api/does-not-exist', rawPath: '/does-not-exist', source: 'self-check', file: 'synthetic.ts', line: 1 }],
    [],
    syntheticBackend,
  );
  assertEqualOrThrow(missingReport.missingRoutes.length, 1, 'self-check detects synthetic missing route /api/does-not-exist');

  const methodReport = verifyParity(
    [{ method: 'POST', path: '/api/health', rawPath: '/health', source: 'self-check', file: 'synthetic.ts', line: 2 }],
    [],
    syntheticBackend,
  );
  assertEqualOrThrow(methodReport.methodMismatches.length, 1, 'self-check detects synthetic 405 method mismatch');

  const stubReport = verifyParity(
    [{ method: 'GET', path: '/api/stub-echo', rawPath: '/stub-echo', source: 'self-check', file: 'synthetic.ts', line: 3 }],
    [],
    syntheticBackend,
  );
  assertOrThrow(stubReport.stubRoutes.length >= 1, 'self-check detects synthetic "native": true echo route');

  const wsReport = verifyParity(
    [],
    [{ path: '/ws/kds', rawPath: '/ws/kds', file: 'synthetic.ts', line: 4 }],
    syntheticBackend,
  );
  assertEqualOrThrow(wsReport.wsMismatches.length, 1, 'self-check detects synthetic WebSocket mismatch /ws/kds');
}

async function main() {
  runSelfCheck();

  console.log('\nCI Route Parity — Repository Scan');
  const { httpCalls, wsCalls } = extractFrontendCalls(REPO_ROOT);
  const backendRoutes = extractBackendRoutes(REPO_ROOT);

  console.log(`  Extracted ${httpCalls.length} frontend HTTP call sites, ${wsCalls.length} WebSocket call sites, ${backendRoutes.length} backend Axum routes.`);
  assertOrThrow(httpCalls.length > 50, `expected >50 frontend HTTP call sites, got ${httpCalls.length}`);
  assertOrThrow(backendRoutes.length > 50, `expected >50 backend Axum routes, got ${backendRoutes.length}`);

  const report = verifyParity(httpCalls, wsCalls, backendRoutes);

  if (report.missingRoutes.length > 0) {
    console.error(`\n  Missing backend routes (${report.missingRoutes.length}):`);
    for (const item of report.missingRoutes) {
      console.error(`    - ${item.call.method} ${item.call.path} (${item.call.file}:${item.call.line})`);
    }
  }
  if (report.methodMismatches.length > 0) {
    console.error(`\n  HTTP method mismatches / 405 (${report.methodMismatches.length}):`);
    for (const item of report.methodMismatches) {
      console.error(
        `    - ${item.call.method} ${item.call.path} (${item.call.file}:${item.call.line}) vs backend [${[...item.backend.methods].join(',')}] (${item.backend.file}:${item.backend.line})`,
      );
    }
  }
  if (report.wsMismatches.length > 0) {
    console.error(`\n  WebSocket route mismatches (${report.wsMismatches.length}):`);
    for (const item of report.wsMismatches) {
      console.error(
        `    - WS ${item.ws.path} (${item.ws.file}:${item.ws.line}) — backend WS routes: [${item.backendWsPaths.join(', ')}]`,
      );
    }
  }
  if (report.stubRoutes.length > 0) {
    console.error(`\n  Native echo / static stub routes (${report.stubRoutes.length}):`);
    for (const item of report.stubRoutes) {
      const ref = item.call ? ` [frontend ${item.call.file}:${item.call.line}]` : '';
      console.error(`    - ${item.backend.path} (${item.backend.file}:${item.backend.line}): ${item.reason}${ref}`);
    }
  }

  assertEqualOrThrow(report.missingRoutes.length, 0, 'all frontend-referenced HTTP endpoints must resolve to a backend route (no 404)');
  assertEqualOrThrow(report.methodMismatches.length, 0, 'all frontend-referenced HTTP methods must match backend route methods (no 405)');
  assertEqualOrThrow(report.wsMismatches.length, 0, 'all frontend WebSocket endpoints must resolve to a backend WebSocket route');
  assertEqualOrThrow(report.stubRoutes.length, 0, 'zero frontend or backend parity routes may fall through to native:true or static stubs');

  const liveBaseUrl = process.env.ROUTE_PARITY_LIVE === '1'
    ? (process.env.E2E_BASE_URL || 'http://127.0.0.1:3001')
    : process.env.E2E_BASE_URL;

  if (liveBaseUrl) {
    console.log(`\nCI Route Parity — Live HTTP Probe against ${liveBaseUrl}`);
    const liveFailures = await runLiveHttpProbes(liveBaseUrl, httpCalls);
    if (liveFailures.length > 0) {
      for (const f of liveFailures) console.error(`    - ${f}`);
    }
    assertEqualOrThrow(liveFailures.length, 0, `live HTTP probes against ${liveBaseUrl} must return != 404/405 and no native:true echo`);
  }

  console.log('\n  ✓ CI Route Parity passed with 0 missing routes, 0 method mismatches, 0 WS mismatches, and 0 stubs.');
}

if (require.main === module) {
  main().catch((err) => {
    console.error(`\nCI Route Parity FAILED: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  });
}
