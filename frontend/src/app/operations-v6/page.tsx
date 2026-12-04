'use client';

import React, { useState } from 'react';

export default function OperationsV6Page() {
  const [log, setLog] = useState<string>('');

  const callEndpoint = async (label: string, url: string, method: 'GET' | 'POST', body?: unknown) => {
    const res = await fetch(url, {
      method,
      headers: body ? { 'Content-Type': 'application/json' } : undefined,
      body: body ? JSON.stringify(body) : undefined,
    });
    const data = await res.json();
    setLog(`${label} (${res.status}): ${JSON.stringify(data)}`);
  };

  return (
    <main className="min-h-screen bg-[#090A0F] text-[#F0F4FF] p-6">
      <div className="max-w-5xl mx-auto space-y-6">
        <header className="border-b border-[#1E2438] pb-4">
          <h1 className="text-2xl font-bold text-[#00F0FF]">OrderiX v6.0.0 Operations &amp; Omnichannel</h1>
          <p className="text-sm text-[#8A93B2]">3-Way Match · CCTV Event Links · OpenWQ Local Messaging · Break-Glass · Diagnostics</p>
        </header>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
          <button
            onClick={() =>
              callEndpoint('3-Way Match', '/api/supply/three-way-match', 'POST', {
                po_id: 'PO-UI-1',
                item_id: 'beans',
                branch_id: 'branch-1',
                po_qty_micro: 10000000,
                grn_qty_micro: 10000000,
                bill_qty_micro: 10000000,
                po_unit_cost_minor: 40000,
                bill_unit_cost_minor: 40000,
                landed_cost_minor: 1500,
              })
            }
            className="p-4 rounded-lg bg-[#121521] border border-[#3BA1E3] text-left hover:border-[#00F0FF]"
          >
            <div className="font-semibold text-[#00F0FF]">Run PO -&gt; GRN -&gt; Bill 3-Way Match</div>
            <div className="text-xs text-[#8A93B2]">Posts GRN inventory ledger + landed cost variance check</div>
          </button>

          <button
            onClick={() =>
              callEndpoint('CCTV Event Link', '/api/cctv/event', 'POST', {
                camera_id: 'cam-1',
                event_kind: 'DRAWER_NO_SALE',
                pos_entity_type: 'DRAWER',
                pos_entity_id: 'drw-1',
                rtsp_bookmark: 'rtsp://127.0.0.1:554/ch1',
                retention_days: 14,
              })
            }
            className="p-4 rounded-lg bg-[#121521] border border-[#3BA1E3] text-left hover:border-[#00F0FF]"
          >
            <div className="font-semibold text-[#00F0FF]">Bookmark CCTV Event (PDPL 14d)</div>
            <div className="text-xs text-[#8A93B2]">Tier 0/1 event-only metadata (&lt; 5 MB RAM)</div>
          </button>

          <button
            onClick={() =>
              callEndpoint('OpenWQ Dispatch', '/api/messaging/dispatch', 'POST', {
                customer_id: 'cust-1',
                body: 'Order ready for pickup',
                is_transactional: true,
                driver: 'baileys_v7',
              })
            }
            className="p-4 rounded-lg bg-[#121521] border border-[#10B981] text-left hover:border-[#00F0FF]"
          >
            <div className="font-semibold text-[#10B981]">Dispatch OpenWQ Transactional Alert</div>
            <div className="text-xs text-[#8A93B2]">Zero-API-cost local WhatsApp + automatic SMS failover</div>
          </button>

          <button
            onClick={() => callEndpoint('Diagnostics', '/api/diagnostics/scrubbed-bundle', 'GET')}
            className="p-4 rounded-lg bg-[#121521] border border-[#8B5CF6] text-left hover:border-[#00F0FF]"
          >
            <div className="font-semibold text-[#8B5CF6]">Export Scrubbed Diagnostic Bundle</div>
            <div className="text-xs text-[#8A93B2]">Zero PII / zero keys health &amp; fiscal queue snapshot</div>
          </button>
        </div>

        {log && (
          <pre className="bg-[#121521] p-4 rounded-lg border border-[#1E2438] text-xs text-[#10B981] overflow-x-auto">
            {log}
          </pre>
        )}
      </div>
    </main>
  );
}
