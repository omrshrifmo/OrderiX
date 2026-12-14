'use client';

import { useEffect, useState } from 'react';
import { CheckCircle2, CloudOff, RefreshCw } from 'lucide-react';
import { useTranslations } from 'use-intl';
import { retryPendingSync } from '@/lib/api';
import { getSyncStatus, subscribeSyncStatus, type SyncStatus } from '@/lib/sync-status';
import { cn } from '@/lib/utils';

/**
 * Calm, honest sync indicator (Wave B-1 B2). Shows nothing alarming while
 * healthy: a quiet "synced" line. Only when changes are queued does it
 * show the pending count + a manual retry button.
 */
export default function SyncStatusBar() {
  const t = useTranslations('sync');
  const [status, setStatus] = useState<SyncStatus>(() => getSyncStatus());
  const [retrying, setRetrying] = useState(false);

  useEffect(() => subscribeSyncStatus(setStatus), []);

  if (status.pendingCount === 0 && status.online) return null;

  const handleRetry = async () => {
    setRetrying(true);
    try {
      await retryPendingSync();
    } finally {
      setRetrying(false);
    }
  };

  return (
    <div
      role="status"
      aria-live="polite"
      className={cn(
        'flex items-center justify-between gap-3 px-4 py-1.5 text-xs shrink-0 border-b',
        status.pendingCount > 0
          ? 'bg-amber-50 border-amber-100 text-amber-800'
          : 'bg-muted/40 border-border text-muted-foreground',
      )}
    >
      <span className="flex items-center gap-2 min-w-0">
        {status.pendingCount > 0 ? (
          <CloudOff className="size-3.5 shrink-0" aria-hidden />
        ) : (
          <CheckCircle2 className="size-3.5 shrink-0" aria-hidden />
        )}
        <span className="truncate">
          {status.pendingCount > 0
            ? t('pendingChanges', { count: status.pendingCount })
            : t('offlineWaiting')}
        </span>
      </span>
      {status.pendingCount > 0 && (
        <button
          type="button"
          onClick={() => void handleRetry()}
          disabled={retrying}
          className="inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 font-semibold bg-amber-600 text-white hover:bg-amber-700 disabled:opacity-60 shrink-0"
        >
          <RefreshCw className={cn('size-3.5', retrying && 'animate-spin')} aria-hidden />
          {t('retryNow')}
        </button>
      )}
    </div>
  );
}
