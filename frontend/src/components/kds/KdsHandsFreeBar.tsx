'use client';

import React, { useEffect, useState } from 'react';
import { useLocale } from 'use-intl';
import type { KdsOrder, KitchenStatus } from '@/hooks/useKdsConnection';

interface Props {
  orders: KdsOrder[];
  updateItemStatus: (
    itemId: number,
    status: KitchenStatus,
    opts?: { silent?: boolean; expectedStatus?: KitchenStatus },
  ) => Promise<boolean>;
}

export function KdsHandsFreeBar({ orders, updateItemStatus }: Props) {
  const isAr = useLocale().startsWith('ar');
  const [showHelp, setShowHelp] = useState(false);
  const [chimeEnabled, setChimeEnabled] = useState(false);
  const [voiceActive, setVoiceActive] = useState(false);

  const bumpOldest = () => {
    for (const ord of orders) {
      const items = ord.items || [];
      const pending = items.find((i) => i.status === 'pending' || i.status === 'preparing');
      if (pending) {
        const nextStatus: KitchenStatus = pending.status === 'pending' ? 'preparing' : 'ready';
        void updateItemStatus(pending.id, nextStatus);
        if (chimeEnabled) {
          try {
            const Ctx = window.AudioContext || (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
            if (Ctx) {
              const ctx = new Ctx();
              const osc = ctx.createOscillator();
              osc.frequency.setValueAtTime(660, ctx.currentTime);
              osc.connect(ctx.destination);
              osc.start();
              osc.stop(ctx.currentTime + 0.1);
            }
          } catch {}
        }
        return;
      }
    }
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === 'INPUT' || tag === 'TEXTAREA') return;
      if (e.code === 'Space') {
        e.preventDefault();
        bumpOldest();
      } else if (e.key === '?') {
        setShowHelp((v) => !v);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  const startVoiceBump = () => {
    type SpeechCtor = new () => {
      lang: string;
      continuous: boolean;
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
    rec.continuous = false;
    setVoiceActive(true);
    rec.onresult = (ev) => {
      const raw = (ev.results?.[0]?.[0]?.transcript || '').toLowerCase();
      if (raw.includes('bump') || raw.includes('ready') || raw.includes('تم') || raw.includes('جاهز')) {
        bumpOldest();
      }
    };
    rec.onerror = () => setVoiceActive(false);
    rec.onend = () => setVoiceActive(false);
    rec.start();
  };

  return (
    <div className="px-3 py-1.5 border-b border-border bg-card flex flex-wrap items-center gap-2 text-xs">
      <button
        type="button"
        onClick={bumpOldest}
        className="min-h-[36px] px-3 rounded bg-emerald-600 text-white font-bold"
      >
        {isAr ? 'إنهاء أقدم طلب [Space]' : 'Bump Oldest [Space]'}
      </button>
      <button
        type="button"
        onClick={startVoiceBump}
        className={`min-h-[36px] px-3 rounded border font-semibold ${voiceActive ? 'border-cyan-400 text-cyan-400' : 'border-border'}`}
      >
        {voiceActive ? (isAr ? 'يستمع...' : 'Listening...') : isAr ? 'أمر صوتي' : 'Voice Bump'}
      </button>
      <button
        type="button"
        onClick={() => setChimeEnabled((c) => !c)}
        className={`min-h-[36px] px-3 rounded border font-semibold ${chimeEnabled ? 'border-amber-400 text-amber-400' : 'border-border'}`}
      >
        {chimeEnabled ? (isAr ? 'جرس: مفعل' : 'Chime: ON') : isAr ? 'جرس: مغلق' : 'Chime: OFF'}
      </button>
      <button
        type="button"
        onClick={() => setShowHelp((s) => !s)}
        className="min-h-[36px] px-2.5 rounded border border-border ms-auto font-mono"
      >
        ?
      </button>
      <span className="flex items-center gap-2 text-[11px] text-muted-foreground">
        <span>● {isAr ? 'جديد' : 'Pending'}</span>
        <span>▲ {isAr ? 'تجهيز' : 'Prep'}</span>
        <span>■ {isAr ? 'جاهز' : 'Ready'}</span>
      </span>
      {showHelp && (
        <div className="w-full pt-1 text-[11px] text-muted-foreground">
          {isAr
            ? 'اختصارات: [Space] أو دواسة USB لإنهاء أقدم صنف • [?] عرض/إخفاء المساعدة • الأوامر الصوتية: "تم" / "جاهز"'
            : 'Shortcuts: [Space] / USB Foot-Pedal bumps oldest active item • [?] Toggle help • Voice: "bump" / "ready"'}
        </div>
      )}
    </div>
  );
}
