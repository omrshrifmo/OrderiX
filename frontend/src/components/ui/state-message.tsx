'use client';

import { AlertCircle, Inbox, RefreshCw } from 'lucide-react';
import { useTranslations } from 'use-intl';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';

/**
 * Reusable plain-language empty/error state (Wave B-1 B2).
 * Error variant: what happened (calm, no engineering jargon) + one clear
 * next action (Retry). Empty variant: what is missing + optional action.
 * Used so no screen shows a silent blank void indistinguishable from a
 * load failure.
 */
export default function StateMessage({
  variant = 'error',
  title,
  description,
  onRetry,
  className,
}: {
  variant?: 'error' | 'empty';
  title?: string;
  description?: string;
  onRetry?: () => void;
  className?: string;
}) {
  const t = useTranslations('sync');
  const isError = variant === 'error';
  const Icon = isError ? AlertCircle : Inbox;

  return (
    <div
      role={isError ? 'alert' : 'status'}
      className={cn(
        'flex flex-col items-center justify-center gap-2 rounded-lg border px-6 py-10 text-center',
        isError ? 'border-red-200 bg-red-50' : 'border-dashed border-border bg-muted/30',
        className,
      )}
    >
      <Icon
        className={cn('size-8', isError ? 'text-red-500' : 'text-muted-foreground')}
        aria-hidden
      />
      <p className={cn('text-sm font-semibold', isError ? 'text-red-900' : 'text-foreground')}>
        {title ?? (isError ? t('loadErrorTitle') : t('emptyTitle'))}
      </p>
      <p className={cn('max-w-md text-sm', isError ? 'text-red-700' : 'text-muted-foreground')}>
        {description ?? (isError ? t('loadErrorHint') : t('emptyHint'))}
      </p>
      {isError && onRetry && (
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={onRetry}
          className="mt-2 min-h-11 px-4"
        >
          <RefreshCw className="size-4 me-2" aria-hidden />
          {t('retryNow')}
        </Button>
      )}
    </div>
  );
}
