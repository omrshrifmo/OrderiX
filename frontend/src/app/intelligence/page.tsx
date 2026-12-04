'use client';

import React, { useState } from 'react';

interface SolverRec {
  solver_name: string;
  summary_en: string;
  summary_ar: string;
  projected_impact_minor: number;
  confidence_bps: number;
  solve_ms: number;
}

export default function IntelligencePage() {
  const [recs, setRecs] = useState<SolverRec[]>([]);
  const [health, setHealth] = useState<number | null>(null);

  const runSolvers = async () => {
    const res = await fetch('/api/intel/run', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ branch_id: 'branch-1' }),
    });
    if (res.ok) {
      const data = await res.json();
      setHealth(data.bizarch?.bar_health_score ?? null);
      setRecs(data.recommendations ?? []);
    }
  };

  return (
    <main className="min-h-screen bg-[#090A0F] text-[#F0F4FF] p-6">
      <div className="max-w-5xl mx-auto space-y-6">
        <header className="flex items-center justify-between border-b border-[#1E2438] pb-4">
          <div>
            <h1 className="text-2xl font-bold text-[#00F0FF]">Business Architecture & OR Autopilot</h1>
            <p className="text-sm text-[#8A93B2]">14-Day Shadow Mode Active · Pure-Rust Solvers</p>
          </div>
          <button onClick={runSolvers} className="px-4 py-2 rounded bg-[#00F0FF] text-[#090A0F] font-semibold">
            Run 5 OR Solvers
          </button>
        </header>

        {health !== null && (
          <div className="bg-[#121521] p-4 rounded-lg border border-[#10B981]">
            Bar Capability Health Score: <b>{health}/100</b>
          </div>
        )}

        <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
          {recs.map((r) => (
            <div key={r.solver_name} className="bg-[#121521] p-4 rounded-lg border border-[#1E2438] space-y-1">
              <div className="text-xs font-mono text-[#3BA1E3]">{r.solver_name} · {r.solve_ms}ms</div>
              <div className="font-semibold">{r.summary_en}</div>
              <div className="text-sm text-[#8A93B2]" dir="rtl">{r.summary_ar}</div>
              <div className="text-xs text-[#10B981]">Projected Impact: {(r.projected_impact_minor / 100).toFixed(2)}</div>
            </div>
          ))}
        </div>
      </div>
    </main>
  );
}
