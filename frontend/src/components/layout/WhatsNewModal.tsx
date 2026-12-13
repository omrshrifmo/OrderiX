'use client';

import { useEffect, useState } from 'react';
import { useTranslations } from 'use-intl';

/**
 * Version-gated "What's New" (§3.3.2). Shows once per release version:
 * `orderix:lastSeenVersion` in localStorage; dismiss persists. Content is
 * the release highlights (mirrors the CHANGELOG section for the version).
 */
const LS_KEY = 'orderix:lastSeenVersion';
const HIGHLIGHTS_VERSION = '6.3.0';

export function WhatsNewModal() {
  const t = useTranslations('whatsNew');
  const [open, setOpen] = useState(false);

  useEffect(() => {
    try {
      const seen = localStorage.getItem(LS_KEY);
      if (seen !== HIGHLIGHTS_VERSION) setOpen(true);
    } catch {
      /* storage unavailable (private mode) — stay closed */
    }
  }, []);

  const dismiss = () => {
    try {
      localStorage.setItem(LS_KEY, HIGHLIGHTS_VERSION);
    } catch {
      /* ignore */
    }
    setOpen(false);
  };

  if (!open) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-background/60 p-4 backdrop-blur-sm"
      role="dialog"
      aria-modal="true"
      aria-label={t('title', { version: HIGHLIGHTS_VERSION })}
    >
      <div className="w-full max-w-md rounded-2xl border border-border bg-card p-5 shadow-2xl">
        <h2 className="text-xl font-bold text-card-foreground">
          {t('title', { version: HIGHLIGHTS_VERSION })}
        </h2>
        <ul className="mt-3 list-disc space-y-1.5 ps-5 text-sm text-muted-foreground">
          <li>{t('item1')}</li>
          <li>{t('item2')}</li>
          <li>{t('item3')}</li>
          <li>{t('item4')}</li>
        </ul>
        <button
          type="button"
          onClick={dismiss}
          className="mt-4 w-full rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground"
        >
          {t('dismiss')}
        </button>
      </div>
    </div>
  );
}
