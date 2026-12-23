'use client';

import React, { useEffect, useRef, useState } from 'react';
import { apiFetch } from '@/lib/api';

interface PickupTicket {
  order_number: string;
  status: string;
  type: string;
}

interface SoldOutItem {
  id: string;
  name: string;
  name_ar?: string | null;
}

export default function PickupBoardPage() {
  const [preparing, setPreparing] = useState<PickupTicket[]>([]);
  const [ready, setReady] = useState<PickupTicket[]>([]);
  const [soldOut, setSoldOut] = useState<SoldOutItem[]>([]);
  const [soundOn, setSoundOn] = useState(false);
  const [lang, setLang] = useState<'bilingual' | 'ar' | 'en'>('bilingual');
  const prevReadyRef = useRef<Set<string>>(new Set());

  const playChime = () => {
    try {
      const Ctx = window.AudioContext || (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (!Ctx) return;
      const ctx = new Ctx();
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = 'sine';
      osc.frequency.setValueAtTime(880, ctx.currentTime);
      gain.gain.setValueAtTime(0.08, ctx.currentTime);
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start();
      osc.stop(ctx.currentTime + 0.18);
    } catch {}
  };

  useEffect(() => {
    const load = () => {
      apiFetch('/api/public/pickup-board')
        .then((r) => (r.ok ? r.json() : { preparing: [], ready: [], sold_out_items: [] }))
        .then((d) => {
          const nextReady: PickupTicket[] = Array.isArray(d.ready) ? d.ready : [];
          setPreparing(Array.isArray(d.preparing) ? d.preparing : []);
          setReady(nextReady);
          setSoldOut(Array.isArray(d.sold_out_items) ? d.sold_out_items : []);
          const hasNew = nextReady.some((t) => !prevReadyRef.current.has(t.order_number));
          if (hasNew && soundOn && prevReadyRef.current.size > 0) {
            playChime();
          }
          prevReadyRef.current = new Set(nextReady.map((t) => t.order_number));
        })
        .catch(() => {});
    };
    load();
    const timer = setInterval(load, 3000);
    return () => clearInterval(timer);
  }, [soundOn]);

  return (
    <main
      dir={lang === 'ar' ? 'rtl' : 'ltr'}
      className="min-h-screen bg-[#070A12] text-[#F8FAFC] p-6 flex flex-col gap-6"
    >
      <header className="flex flex-wrap items-center justify-between gap-4 border-b border-[#1E293B] pb-4">
        <div>
          <h1 className="text-3xl font-black tracking-tight text-[#00F0FF]">
            {lang === 'ar' ? 'شاشة استلام الطلبات' : lang === 'en' ? 'Order Pickup Board' : 'Order Pickup / شاشة استلام الطلبات'}
          </h1>
          <p className="text-sm text-[#94A3B8]">
            OrderiX Live Queue Display & Digital Signage
          </p>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setSoundOn((s) => !s)}
            className={`min-h-[48px] px-4 rounded-lg border text-sm font-bold ${
              soundOn ? 'border-[#10B981] bg-[#10B981]/20 text-[#10B981]' : 'border-[#334155] text-[#CBD5E1]'
            }`}
          >
            {soundOn ? 'Chime ON / الصوت مفعل' : 'Chime OFF / الصوت مغلق'}
          </button>
          <button
            type="button"
            onClick={() => setLang((l) => (l === 'bilingual' ? 'ar' : l === 'ar' ? 'en' : 'bilingual'))}
            className="min-h-[48px] px-4 rounded-lg border border-[#334155] text-sm font-bold"
          >
            {lang === 'bilingual' ? 'EN/AR' : lang.toUpperCase()}
          </button>
        </div>
      </header>

      <div className="grid grid-cols-1 md:grid-cols-2 gap-6 flex-1">
        <section className="rounded-2xl bg-[#0F172A] border border-[#F59E0B]/40 p-6 space-y-4">
          <h2 className="text-2xl font-extrabold text-[#FBBF24] flex items-center justify-between">
            <span>{lang === 'ar' ? 'قيد التحضير' : lang === 'en' ? 'Preparing' : 'Preparing / قيد التحضير'}</span>
            <span className="text-lg font-mono">{preparing.length}</span>
          </h2>
          <div className="grid grid-cols-2 sm:grid-cols-3 gap-3">
            {preparing.map((t) => (
              <div
                key={t.order_number}
                className="rounded-xl bg-[#1E293B] border border-[#F59E0B]/30 py-6 text-center text-3xl font-black font-mono text-[#FDE68A]"
              >
                #{t.order_number}
              </div>
            ))}
            {preparing.length === 0 && (
              <p className="col-span-full text-[#94A3B8] py-8 text-center">
                {lang === 'ar' ? 'لا توجد طلبات قيد التحضير' : 'No orders preparing'}
              </p>
            )}
          </div>
        </section>

        <section className="rounded-2xl bg-[#0F172A] border border-[#10B981]/50 p-6 space-y-4">
          <h2 className="text-2xl font-extrabold text-[#34D399] flex items-center justify-between">
            <span>{lang === 'ar' ? 'جاهز للاستلام' : lang === 'en' ? 'Ready for Pickup' : 'Ready / جاهز للاستلام'}</span>
            <span className="text-lg font-mono">{ready.length}</span>
          </h2>
          <div className="grid grid-cols-2 sm:grid-cols-3 gap-3">
            {ready.map((t) => (
              <div
                key={t.order_number}
                className="rounded-xl bg-[#064E3B] border border-[#10B981] py-6 text-center text-4xl font-black font-mono text-white"
              >
                #{t.order_number}
              </div>
            ))}
            {ready.length === 0 && (
              <p className="col-span-full text-[#94A3B8] py-8 text-center">
                {lang === 'ar' ? 'لا توجد طلبات جاهزة الآن' : 'No orders ready right now'}
              </p>
            )}
          </div>
        </section>
      </div>

      {soldOut.length > 0 && (
        <footer className="rounded-xl bg-[#450A0A] border border-[#EF4444]/60 px-4 py-3 text-sm text-[#FECACA] flex flex-wrap gap-3 items-center">
          <strong className="uppercase tracking-wider">86 / Sold Out / نفدت الكمية:</strong>
          {soldOut.map((item) => (
            <span key={item.id} className="px-2 py-0.5 rounded bg-[#7F1D1D]">
              {lang === 'ar' && item.name_ar ? item.name_ar : item.name}
            </span>
          ))}
        </footer>
      )}
    </main>
  );
}
