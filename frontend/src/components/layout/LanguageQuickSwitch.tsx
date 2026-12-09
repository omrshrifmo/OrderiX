'use client';

import { Globe } from 'lucide-react';
import { usePosSettingsStore } from '@/store/pos-settings';
import { cn } from '@/lib/utils';

interface LanguageQuickSwitchProps {
  className?: string;
}

/** Persisted EN/AR language toggle backed by posSettingsStore (`localStorage['pos-settings']`). */
export function LanguageQuickSwitch({ className }: LanguageQuickSwitchProps) {
  const language = usePosSettingsStore((s) => s.language);
  const setLanguage = usePosSettingsStore((s) => s.setLanguage);
  const isArabic = language === 'ar';

  return (
    <div
      role="group"
      aria-label={isArabic ? 'تبديل اللغة إلى الإنجليزية' : 'Switch language to Arabic'}
      data-testid="language-quick-switch"
      className={cn(
        'inline-flex items-center gap-1 rounded-lg border border-border/80 bg-card/90 p-0.5 text-xs shadow-sm backdrop-blur',
        className
      )}
    >
      <Globe className="size-3.5 ms-1.5 text-muted-foreground shrink-0" aria-hidden="true" />
      <button
        type="button"
        onClick={() => setLanguage('en')}
        aria-pressed={!isArabic}
        className={cn(
          'rounded-md px-2 py-1 font-medium transition-colors',
          !isArabic
            ? 'bg-brand text-white'
            : 'text-muted-foreground hover:text-foreground hover:bg-muted/60'
        )}
      >
        EN
      </button>
      <button
        type="button"
        onClick={() => setLanguage('ar')}
        aria-pressed={isArabic}
        className={cn(
          'rounded-md px-2 py-1 font-medium transition-colors',
          isArabic
            ? 'bg-brand text-white'
            : 'text-muted-foreground hover:text-foreground hover:bg-muted/60'
        )}
      >
        العربية
      </button>
    </div>
  );
}
