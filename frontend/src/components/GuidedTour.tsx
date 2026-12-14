'use client';

import React, { useState } from 'react';
import { useTranslations } from 'use-intl';

const STORAGE_KEY = 'orderix_tour_done';

export default function GuidedTour() {
  const t = useTranslations('v6Suite');
  const steps = [t('tourStep1'), t('tourStep2'), t('tourStep3'), t('tourStep4'), t('tourStep5'), t('tourStep6')];
  const [step, setStep] = useState(0);
  const [visible, setVisible] = useState(() => {
    try {
      return localStorage.getItem(STORAGE_KEY) !== '1';
    } catch {
      return true;
    }
  });

  const dismiss = () => {
    try { localStorage.setItem(STORAGE_KEY, '1'); } catch { /* storage unavailable */ }
    setVisible(false);
  };

  if (!visible) return null;

  // Inline-end anchoring (F-4.4): in RTL the sidebar sits at inline-start,
  // so start-anchoring collided with its Theme control; end-anchoring plus
  // viewport-width clamp keeps the card clear in both directions.
  const isLast = step === steps.length - 1;
  return (
    <div role="dialog" aria-modal="false" aria-label={t('tourTitle')}
      className="fixed bottom-4 end-4 z-50 w-[calc(100vw-2rem)] max-w-sm rounded-xl border border-border bg-card text-card-foreground p-4 shadow-lg space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="font-semibold text-sm text-card-foreground">{t('tourTitle')}</h2>
        <span className="text-xs text-muted-foreground" aria-label={`${step + 1}/${steps.length}`}>{step + 1}/{steps.length}</span>
      </div>
      <p className="text-sm text-card-foreground">{steps[step]}</p>
      <div className="flex items-center justify-between gap-2">
        <button type="button" onClick={dismiss} className="min-h-11 text-xs text-muted-foreground underline">
          {t('tourSkip')}
        </button>
        <div className="flex gap-2">
          <button type="button" onClick={dismiss} className="min-h-11 px-3 py-1.5 rounded text-xs border border-border text-card-foreground">
            {t('tourDismiss')}
          </button>
          <button type="button" onClick={() => (isLast ? dismiss() : setStep(step + 1))}
            className="min-h-11 px-3 py-1.5 rounded text-xs bg-primary text-primary-foreground font-semibold">
            {isLast ? t('tourComplete') : t('tourNext')}
          </button>
        </div>
      </div>
    </div>
  );
}
