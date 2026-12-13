'use client';

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useRouter } from 'next/navigation';
import { useTranslations } from 'use-intl';
import { Search } from 'lucide-react';

export interface PaletteEntry {
  href: string;
  /** nav-namespace label key when available, else raw label. */
  labelKey?: string;
  label?: string;
  workspace: string;
}

const ENTRIES: PaletteEntry[] = [
  { href: '/pos', labelKey: 'pos', workspace: 'pos-floor' },
  { href: '/tables', labelKey: 'tables', workspace: 'pos-floor' },
  { href: '/kds', labelKey: 'kds', workspace: 'pos-floor' },
  { href: '/orders', labelKey: 'orders', workspace: 'pos-floor' },
  { href: '/cash-closures', label: 'Cash & Shifts', workspace: 'cash-shifts' },
  { href: '/products', labelKey: 'products', workspace: 'inventory-bom' },
  { href: '/bom', label: 'BOM Costing', workspace: 'inventory-bom' },
  { href: '/inventory', labelKey: 'inventory', workspace: 'inventory-bom' },
  { href: '/finance', label: 'Finance & P&L', workspace: 'finance-pnl' },
  { href: '/finance-pulse', label: 'Finance Pulse', workspace: 'finance-pnl' },
  { href: '/staff', labelKey: 'staff', workspace: 'team-safety' },
  { href: '/customers', labelKey: 'customers', workspace: 'team-safety' },
  { href: '/haccp', labelKey: 'haccpSafety', workspace: 'team-safety' },
  { href: '/owner-pulse', label: 'Owner Pulse', workspace: 'owner-pulse' },
  { href: '/intelligence', label: 'Intelligence', workspace: 'owner-pulse' },
  { href: '/operations-v6', label: 'Operations v6', workspace: 'owner-pulse' },
  { href: '/whatsapp', labelKey: 'whatsapp', workspace: 'owner-pulse' },
  { href: '/settings', labelKey: 'settings', workspace: 'owner-pulse' },
  { href: '/support', labelKey: 'support', workspace: 'owner-pulse' },
];

function normalize(s: string): string {
  return s.toLocaleLowerCase().replace(/[\u064B-\u0652]/g, '').trim();
}

export default function CommandPalette() {
  const tNav = useTranslations('nav');
  const tPal = useTranslations('palette');
  const router = useRouter();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [active, setActive] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  const labelFor = useCallback(
    (e: PaletteEntry) => (e.labelKey ? tNav(e.labelKey as never) : (e.label ?? e.href)),
    [tNav],
  );

  const results = useMemo(() => {
    const q = normalize(query);
    if (!q) return ENTRIES;
    return ENTRIES.filter(
      (e) =>
        normalize(labelFor(e)).includes(q) ||
        e.href.toLowerCase().includes(q) ||
        normalize(e.workspace).includes(q),
    );
  }, [query, labelFor]);

  // Focus is scheduled from the toggle handler itself (no effect setState).
  const toggle = useCallback(() => {
    setOpen((v) => !v);
    setQuery('');
    setActive(0);
    requestAnimationFrame(() => inputRef.current?.focus());
  }, []);

  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'k') {
        ev.preventDefault();
        toggle();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [toggle]);

  const go = useCallback(
    (href: string) => {
      setOpen(false);
      router.push(href);
    },
    [router],
  );

  if (!open) return null;

  const onInputKey = (ev: React.KeyboardEvent) => {
    if (ev.key === 'Escape') setOpen(false);
    if (ev.key === 'ArrowDown') {
      ev.preventDefault();
      setActive((a) => Math.min(a + 1, results.length - 1));
    }
    if (ev.key === 'ArrowUp') {
      ev.preventDefault();
      setActive((a) => Math.max(a - 1, 0));
    }
    if (ev.key === 'Enter' && results[active]) {
      ev.preventDefault();
      go(results[active].href);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-background/60 p-4 pt-[12vh] backdrop-blur-sm"
      role="dialog"
      aria-modal="true"
      aria-label={tPal('title')}
      onClick={() => setOpen(false)}
    >
      <div
        className="w-full max-w-lg overflow-hidden rounded-2xl border border-border bg-card shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center gap-2 border-b border-border px-4">
          <Search size={16} className="shrink-0 text-muted-foreground" aria-hidden="true" />
          <input
            ref={inputRef}
            value={query}
            onChange={(e) => { setQuery(e.target.value); setActive(0); }}
            onKeyDown={onInputKey}
            placeholder={tPal('placeholder')}
            aria-label={tPal('placeholder')}
            className="h-12 w-full bg-transparent text-base text-card-foreground outline-none placeholder:text-muted-foreground"
          />
          <kbd className="shrink-0 rounded border border-border px-1.5 py-0.5 text-[10px] text-muted-foreground">
            Esc
          </kbd>
        </div>
        <ul role="listbox" aria-activedescendant={results[active] ? `palette-${results[active].href}` : undefined} className="max-h-[50vh] overflow-y-auto p-2">
          {results.map((e, i) => (
            <li key={e.href}>
              <button
                id={`palette-${e.href}`}
                type="button"
                role="option"
                aria-selected={i === active}
                onMouseEnter={() => setActive(i)}
                onClick={() => go(e.href)}
                className={`flex w-full items-center gap-3 rounded-lg px-3 py-2 text-start text-sm ${
                  i === active ? 'bg-accent text-accent-foreground' : 'text-card-foreground'
                }`}
              >
                <span className="font-medium">{labelFor(e)}</span>
                <span className="ms-auto text-xs text-muted-foreground">{e.href}</span>
              </button>
            </li>
          ))}
          {results.length === 0 && (
            <li className="px-3 py-6 text-center text-sm text-muted-foreground">{tPal('empty')}</li>
          )}
        </ul>
      </div>
    </div>
  );
}
