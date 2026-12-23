'use client';

import React, { useEffect, useState } from 'react';
import { useLocale } from 'use-intl';
import { apiFetch } from '@/lib/api';

interface Props {
  largeText: boolean;
  highContrast: boolean;
  searchQuery: string;
  selectedAllergenExclude: string;
  onToggleLargeText: () => void;
  onToggleHighContrast: () => void;
  onSearchChange: (q: string) => void;
  onAllergenExcludeChange: (allergen: string) => void;
  onAllergensLoaded: (map: Record<string, string[]>) => void;
}

const ALLERGENS = [
  { id: '', en: 'All Items', ar: 'جميع الأصناف' },
  { id: 'nuts', en: 'No Nuts', ar: 'بدون مكسرات' },
  { id: 'dairy', en: 'Dairy-Free', ar: 'بدون ألبان' },
  { id: 'gluten', en: 'Gluten-Free', ar: 'بدون جلوتين' },
  { id: 'eggs', en: 'Egg-Free', ar: 'بدون بيض' },
  { id: 'shellfish', en: 'No Shellfish', ar: 'بدون محار' },
];

export default function KioskAccessibilityBar({
  largeText,
  highContrast,
  searchQuery,
  selectedAllergenExclude,
  onToggleLargeText,
  onToggleHighContrast,
  onSearchChange,
  onAllergenExcludeChange,
  onAllergensLoaded,
}: Props) {
  const isAr = useLocale().startsWith('ar');
  const [listening, setListening] = useState(false);

  useEffect(() => {
    apiFetch('/api/public/allergens-map')
      .then((r) => (r.ok ? r.json() : { allergens: {} }))
      .then((d) => {
        if (d && typeof d.allergens === 'object' && d.allergens) {
          onAllergensLoaded(d.allergens as Record<string, string[]>);
        }
      })
      .catch(() => {});
  }, [onAllergensLoaded]);

  const startVoiceSearch = () => {
    type SpeechCtor = new () => {
      lang: string;
      interimResults: boolean;
      maxAlternatives: number;
      onresult: (e: { results: ArrayLike<ArrayLike<{ transcript: string }>> }) => void;
      onerror: () => void;
      onend: () => void;
      start: () => void;
    };
    const w = window as unknown as { SpeechRecognition?: SpeechCtor; webkitSpeechRecognition?: SpeechCtor };
    const Ctor = w.SpeechRecognition || w.webkitSpeechRecognition;
    if (!Ctor) return;
    const rec = new Ctor();
    rec.lang = isAr ? 'ar-EG' : 'en-US';
    rec.interimResults = false;
    rec.maxAlternatives = 1;
    setListening(true);
    rec.onresult = (ev) => {
      const text = ev.results?.[0]?.[0]?.transcript || '';
      if (text) onSearchChange(text);
    };
    rec.onerror = () => setListening(false);
    rec.onend = () => setListening(false);
    rec.start();
  };

  return (
    <section className="rounded-xl bg-[#121521] border border-[#1E2438] p-3 flex flex-wrap items-center gap-2">
      <input
        type="search"
        value={searchQuery}
        onChange={(e) => onSearchChange(e.target.value)}
        placeholder={isAr ? 'ابحث في القائمة أو استخدم الصوت...' : 'Search menu or use voice...'}
        aria-label={isAr ? 'بحث القائمة' : 'Menu search'}
        className="min-h-[48px] flex-1 min-w-[180px] rounded-lg bg-[#090A0F] border border-[#1E2438] px-3 text-sm text-[#F0F4FF]"
      />
      <button
        type="button"
        onClick={startVoiceSearch}
        className="min-h-[48px] min-w-[48px] px-4 rounded-lg border border-[#1E2438] bg-[#090A0F] text-[#00F0FF] text-xs font-bold"
      >
        {listening ? (isAr ? 'جارٍ الاستماع...' : 'Listening...') : isAr ? 'بحث صوتي' : 'Voice'}
      </button>
      <button
        type="button"
        onClick={onToggleLargeText}
        className={`min-h-[48px] min-w-[48px] px-4 rounded-lg border text-xs font-bold ${
          largeText ? 'border-[#00F0FF] bg-[#00F0FF]/15 text-[#00F0FF]' : 'border-[#1E2438] bg-[#090A0F] text-[#F0F4FF]'
        }`}
      >
        {isAr ? 'خط كبير A+' : 'A+ Text'}
      </button>
      <button
        type="button"
        onClick={onToggleHighContrast}
        className={`min-h-[48px] min-w-[48px] px-4 rounded-lg border text-xs font-bold ${
          highContrast ? 'border-[#FACC15] bg-[#FACC15]/20 text-[#FACC15]' : 'border-[#1E2438] bg-[#090A0F] text-[#F0F4FF]'
        }`}
      >
        {isAr ? 'تباين عالٍ' : 'Contrast'}
      </button>
      <div className="flex flex-wrap gap-1.5 w-full pt-1">
        {ALLERGENS.map((a) => (
          <button
            key={a.id || 'all'}
            type="button"
            onClick={() => onAllergenExcludeChange(a.id)}
            className={`min-h-[48px] px-3 rounded-full border text-xs font-semibold ${
              selectedAllergenExclude === a.id
                ? 'border-[#10B981] bg-[#10B981]/20 text-[#10B981]'
                : 'border-[#1E2438] bg-[#090A0F] text-[#CBD5E1]'
            }`}
          >
            {isAr ? a.ar : a.en}
          </button>
        ))}
      </div>
    </section>
  );
}
