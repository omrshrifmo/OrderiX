'use client';

import React, { useState } from 'react';
import { useLocale } from 'use-intl';
import { authFetch } from '@/lib/api';

type PanelResult = { label: string; status: number; data: unknown };

export default function GlobalOpsPanel() {
  const isAr = useLocale().startsWith('ar');
  const [country, setCountry] = useState('EG');
  const [fuzzyQuery, setFuzzyQuery] = useState('ahwa');
  const [fxAmount, setFxAmount] = useState('10');
  const [fxRate, setFxRate] = useState('50');
  const [nosiSalary, setNosiSalary] = useState('10000');
  const [tipTotal, setTipTotal] = useState('1000');
  const [uomQty, setUomQty] = useState('2.5');
  const [uomYield, setUomYield] = useState('85');
  const [a4DocType, setA4DocType] = useState('vat_invoice');
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<PanelResult | null>(null);

  const runJson = async (label: string, path: string, method: 'GET' | 'POST' = 'GET', body?: unknown) => {
    setBusy(true);
    try {
      const res = await authFetch(path, {
        method,
        headers: body ? { 'Content-Type': 'application/json' } : undefined,
        body: body ? JSON.stringify(body) : undefined,
      });
      const text = await res.text();
      let parsed: unknown;
      try {
        parsed = JSON.parse(text);
      } catch {
        parsed = { raw: text.slice(0, 600) };
      }
      setResult({ label, status: res.status, data: parsed });
    } catch (err) {
      setResult({ label, status: 0, data: { error: err instanceof Error ? err.message : String(err) } });
    } finally {
      setBusy(false);
    }
  };

  const downloadA4Pdf = async () => {
    setBusy(true);
    try {
      const res = await authFetch('/api/documents/a4/pdf', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          doc_type: a4DocType,
          doc_number: `ORX-${Date.now().toString().slice(-6)}`,
          lang: isAr ? 'ar-EG' : 'en',
          company_name: 'OrderiX Store',
          company_tax_id: '482910357',
          counterparty_name: 'Client',
          currency: 'EGP',
          issue_date: new Date().toISOString().slice(0, 10),
          lines: [{ label: 'Sample Item', qty: 2, unit_price: 95, amount: 190 }],
          subtotal: 190,
          service_charge: 22.8,
          tax_amount: 29.79,
          total: 242.59,
        }),
      });
      if (res.ok) {
        const blob = await res.blob();
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = `${a4DocType}.pdf`;
        a.click();
        URL.revokeObjectURL(url);
        setResult({ label: 'A4 PDF', status: res.status, data: { downloaded: true, bytes: blob.size } });
      } else {
        setResult({ label: 'A4 PDF', status: res.status, data: { error: await res.text() } });
      }
    } finally {
      setBusy(false);
    }
  };

  const btn = 'px-3 py-1.5 rounded text-xs font-semibold text-white transition disabled:opacity-50';
  const input = 'bg-background border border-border rounded px-2.5 py-1.5 text-xs w-full';

  return (
    <section className="space-y-4 pt-4 border-t border-border">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 className="text-lg font-bold text-foreground">
            {isAr ? 'مركز العمليات العالمية والامتثال والمدفوعات' : 'Global Ops, PSP, Fiscal, Payroll & Enterprise Suite'}
          </h2>
          <p className="text-xs text-muted-foreground">
            {isAr
              ? 'بوابات الدفع، الفاتورة الإلكترونية ETA v1.2، 162 عملة، الرواتب، مستندات A4، النسخ الاحتياطي، وOLAP'
              : 'Omnichannel PSPs, Egypt ETA v1.2, 162 Currencies, Payroll/WPS/NOSI, A4 PDFs, 3-2-1 Restore Drill & OLAP'}
          </p>
        </div>
      </div>

      <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
        <div className="bg-card p-4 rounded-xl border border-border space-y-2.5">
          <div className="font-semibold text-sm">{isAr ? 'بوابات الدفع و 162 عملة' : 'PSPs & 162 Currencies / FX'}</div>
          <div className="grid grid-cols-2 gap-2">
            <input className={input} value={country} onChange={(e) => setCountry(e.target.value)} aria-label="Country" />
            <button
              type="button"
              disabled={busy}
              onClick={() => runJson('PSPs', `/api/payments/psps?country=${encodeURIComponent(country)}`)}
              className={`${btn} bg-blue-600 hover:bg-blue-700`}
            >
              {isAr ? 'عرض البوابات' : 'List PSPs'}
            </button>
          </div>
          <div className="grid grid-cols-2 gap-2">
            <input className={input} value={fxAmount} onChange={(e) => setFxAmount(e.target.value)} aria-label="USD Amount" />
            <input className={input} value={fxRate} onChange={(e) => setFxRate(e.target.value)} aria-label="FX Rate" />
          </div>
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              disabled={busy}
              onClick={() =>
                runJson('Tourist FX', '/api/payments/fx/convert', 'POST', {
                  amount_minor: Math.round(Number(fxAmount || 0) * 100),
                  from_currency: 'USD',
                  to_currency: 'EGP',
                  rate: Number(fxRate || 50),
                })
              }
              className={`${btn} bg-indigo-600 hover:bg-indigo-700`}
            >
              {isAr ? 'تحويل عملة' : 'FX Convert'}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => runJson('162 Currencies', '/api/currency/catalog')}
              className={`${btn} bg-slate-700 hover:bg-slate-800`}
            >
              {isAr ? '162 عملة' : '162 Currencies'}
            </button>
          </div>
        </div>

        <div className="bg-card p-4 rounded-xl border border-border space-y-2.5">
          <div className="font-semibold text-sm">{isAr ? 'الضرائب ETA v1.2 والبحث العربي' : 'Egypt ETA v1.2 & Arabizi Search'}</div>
          <div className="flex gap-2">
            <input className={input} value={fuzzyQuery} onChange={(e) => setFuzzyQuery(e.target.value)} aria-label="Fuzzy query" />
            <button
              type="button"
              disabled={busy}
              onClick={() => runJson('Arabic/Arabizi Search', `/api/catalog/search-fuzzy?q=${encodeURIComponent(fuzzyQuery)}`)}
              className={`${btn} bg-teal-600 hover:bg-teal-700 shrink-0`}
            >
              {isAr ? 'بحث' : 'Search'}
            </button>
          </div>
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              disabled={busy}
              onClick={() => runJson('ETA v1.2 Queue', '/api/fiscal/eta/v12/queue')}
              className={`${btn} bg-emerald-600 hover:bg-emerald-700`}
            >
              {isAr ? 'طابور ETA' : 'ETA Queue'}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => runJson('Accreditation Matrix', '/api/compliance/accreditation-matrix')}
              className={`${btn} bg-amber-600 hover:bg-amber-700`}
            >
              {isAr ? 'مصفوفة الاعتماد' : 'Accreditation'}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => runJson('Audit Chain', '/api/audit/verify-chain?limit=1000')}
              className={`${btn} bg-slate-700 hover:bg-slate-800`}
            >
              {isAr ? 'فحص سلسلة التدقيق' : 'Audit Chain'}
            </button>
          </div>
        </div>

        <div className="bg-card p-4 rounded-xl border border-border space-y-2.5">
          <div className="font-semibold text-sm">{isAr ? 'الرواتب، الوحدات، A4 والنسخ الاحتياطي' : 'Payroll, UOM, A4 PDF & Restore Drill'}</div>
          <div className="grid grid-cols-2 gap-2">
            <input className={input} value={nosiSalary} onChange={(e) => setNosiSalary(e.target.value)} aria-label="Salary" />
            <input className={input} value={tipTotal} onChange={(e) => setTipTotal(e.target.value)} aria-label="Tips" />
          </div>
          <div className="grid grid-cols-2 gap-2">
            <input className={input} value={uomQty} onChange={(e) => setUomQty(e.target.value)} aria-label="KG" />
            <input className={input} value={uomYield} onChange={(e) => setUomYield(e.target.value)} aria-label="Yield %" />
          </div>
          <div className="flex flex-wrap gap-1.5">
            <button
              type="button"
              disabled={busy}
              onClick={() =>
                runJson('Egypt NOSI', '/api/hr/payroll/egypt-nosi', 'POST', {
                  insurable_salary_minor: Math.round(Number(nosiSalary || 0) * 100),
                })
              }
              className={`${btn} bg-purple-600 hover:bg-purple-700`}
            >
              NOSI
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() =>
                runJson('Tip Pool', '/api/hr/payroll/tip-pool', 'POST', {
                  total_tips_minor: Math.round(Number(tipTotal || 0) * 100),
                  mode: 'equal',
                  participants: [{ employee_id: 'staff-1' }, { employee_id: 'staff-2' }, { employee_id: 'staff-3' }],
                })
              }
              className={`${btn} bg-fuchsia-600 hover:bg-fuchsia-700`}
            >
              {isAr ? 'توزيع البقشيش' : 'Tip Pool'}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() =>
                runJson('UOM Yield', '/api/inventory/uom/convert', 'POST', {
                  quantity: Number(uomQty || 1),
                  from_unit: 'kg',
                  to_unit: 'g',
                  yield_pct: Number(uomYield || 100),
                })
              }
              className={`${btn} bg-cyan-700 hover:bg-cyan-800`}
            >
              UOM
            </button>
          </div>
        </div>
      </div>

      <div className="bg-card p-4 rounded-xl border border-border flex flex-wrap items-center gap-2">
        <select
          className="bg-background border border-border rounded px-2.5 py-1.5 text-xs"
          value={a4DocType}
          onChange={(e) => setA4DocType(e.target.value)}
          aria-label="A4 Document Type"
        >
          <option value="vat_invoice">VAT Invoice / فاتورة ضريبية</option>
          <option value="quotation">Quotation / عرض سعر</option>
          <option value="purchase_order">Purchase Order / أمر شراء</option>
          <option value="grn">GRN / إذن استلام</option>
          <option value="payslip">Payslip / قسيمة راتب</option>
          <option value="statement_of_account">Statement / كشف حساب</option>
          <option value="balance_sheet">Balance Sheet / ميزانية</option>
          <option value="income_statement">P&amp;L / قائمة الدخل</option>
          <option value="cash_flow">Cash Flow / التدفقات</option>
        </select>
        <button type="button" disabled={busy} onClick={downloadA4Pdf} className={`${btn} bg-rose-600 hover:bg-rose-700`}>
          {isAr ? 'تحميل A4 PDF' : 'Download A4 PDF'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('3-2-1 Restore Drill', '/api/backup/restore-drill', 'POST', {})}
          className={`${btn} bg-emerald-700 hover:bg-emerald-800`}
        >
          {isAr ? 'اختبار النسخ الاحتياطي' : '3-2-1 Restore Drill'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('Storage Tiers', '/api/enterprise/storage/tiers')}
          className={`${btn} bg-sky-700 hover:bg-sky-800`}
        >
          {isAr ? 'طبقات التخزين' : 'Storage Tiers'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('OLAP Summary', '/api/analytics/olap/summary')}
          className={`${btn} bg-violet-700 hover:bg-violet-800`}
        >
          {isAr ? 'ملخص OLAP' : 'OLAP Summary'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('PostgreSQL 17 HQ DDL', '/api/enterprise/postgres-hq/schema')}
          className={`${btn} bg-slate-700 hover:bg-slate-800`}
        >
          PG17 HQ DDL
        </button>
      </div>

      <div className="bg-card p-4 rounded-xl border border-border flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('Store Doctor Repair', '/api/diagnostics/store-doctor/repair', 'POST', {})}
          className={`${btn} bg-emerald-600 hover:bg-emerald-700`}
        >
          {isAr ? 'إصلاح تلقائي للنظام' : 'Store Doctor Repair'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('Operations Alert Radar', '/api/operations/alerts/radar')}
          className={`${btn} bg-amber-600 hover:bg-amber-700`}
        >
          {isAr ? 'رادار التنبيهات' : 'Alert Radar'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            runJson('Bulk Inflation Reprice (Dry-Run +10%)', '/api/catalog/bulk-reprice', 'POST', {
              percent_delta: 10,
              round_to_minor: 500,
              dry_run: true,
            })
          }
          className={`${btn} bg-orange-600 hover:bg-orange-700`}
        >
          {isAr ? 'معاينة تعديل الأسعار +10%' : 'Bulk Reprice +10% (Dry-Run)'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('Ensure Country Tax Pack', '/api/tax-packs/ensure-country', 'POST', { country })}
          className={`${btn} bg-teal-600 hover:bg-teal-700`}
        >
          {isAr ? 'تفعيل حزمة الضرائب' : 'Ensure Tax Pack'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            runJson('Issue Gift Card (250 EGP)', '/api/loyalty/gift-cards/issue', 'POST', {
              initial_balance_minor: 25000,
            })
          }
          className={`${btn} bg-pink-600 hover:bg-pink-700`}
        >
          {isAr ? 'إصدار بطاقة هدية' : 'Issue Gift Card'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('Guest NPS Summary', '/api/crm/nps/summary')}
          className={`${btn} bg-indigo-600 hover:bg-indigo-700`}
        >
          {isAr ? 'ملخص رضا العملاء NPS' : 'NPS Summary'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('LAN Failover Status', '/api/failover/status')}
          className={`${btn} bg-sky-600 hover:bg-sky-700`}
        >
          {isAr ? 'حالة التكرار LAN' : 'LAN Failover'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('Migration Batches', '/api/v6/migration/batches')}
          className={`${btn} bg-slate-600 hover:bg-slate-700`}
        >
          {isAr ? 'دفعات الترحيل' : 'Migration Batches'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('5 Vertical Blueprints', '/api/os/blueprints')}
          className={`${btn} bg-cyan-700 hover:bg-cyan-800`}
        >
          {isAr ? 'قوالب الأنشطة (5)' : 'Blueprints (5)'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('12 .orxmod Modules', '/api/os/modules')}
          className={`${btn} bg-violet-700 hover:bg-violet-800`}
        >
          {isAr ? 'الوحدات (12)' : '.orxmod Modules'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('Ontology Graph', '/api/ontology/graph')}
          className={`${btn} bg-fuchsia-700 hover:bg-fuchsia-800`}
        >
          {isAr ? 'مخطط البيانات' : 'Ontology Graph'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            runJson('OLAP Menu Engineering', '/api/analytics/olap/query', 'POST', {
              report_type: 'menu_engineering',
              limit: 20,
            })
          }
          className={`${btn} bg-indigo-700 hover:bg-indigo-800`}
        >
          {isAr ? 'تحليل OLAP' : 'OLAP Query'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            runJson('Payout Reconciliation', '/api/payments/reconcile-payouts', 'POST', {
              batches: [{ channel: 'talabat', gross_minor: 100000, actual_deposited_minor: 78000 }],
            })
          }
          className={`${btn} bg-emerald-700 hover:bg-emerald-800`}
        >
          {isAr ? 'تسوية المدفوعات' : 'Payout Recon'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('Global Fiscal Authorities', '/api/fiscal/global/authorities')}
          className={`${btn} bg-amber-700 hover:bg-amber-800`}
        >
          {isAr ? 'الجهات الضريبية' : 'Fiscal Matrix'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            runJson('Cold-Tier Compaction (Dry-Run)', '/api/enterprise/storage/compact-cold-tier', 'POST', {
              retention_days: 365,
              dry_run: true,
            })
          }
          className={`${btn} bg-stone-700 hover:bg-stone-800`}
        >
          {isAr ? 'أرشفة السجلات' : 'Cold Compact'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('Fraud Shield Alerts', '/api/security/fraud-alerts')}
          className={`${btn} bg-red-700 hover:bg-red-800`}
        >
          {isAr ? 'تنبيهات الاحتيال' : 'Fraud Alerts'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('Compliance Expiries', '/api/operations/compliance-expiries')}
          className={`${btn} bg-rose-700 hover:bg-rose-800`}
        >
          {isAr ? 'انتهاء الصلاحيات' : 'Expiry Radar'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => runJson('OpenAPI 3.1 Spec', '/api/openapi.json')}
          className={`${btn} bg-zinc-700 hover:bg-zinc-800`}
        >
          OpenAPI 3.1
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            runJson('EWA Advance (Preview)', '/api/hr/ewa/advance', 'POST', {
              employee_id: 'emp-1',
              provider: 'khazna',
              amount_minor: 50000,
              currency: 'EGP',
            })
          }
          className={`${btn} bg-lime-700 hover:bg-lime-800`}
        >
          {isAr ? 'سلفة EWA' : 'EWA Advance'}
        </button>
      </div>

      {result && (
        <div className="bg-card p-3 rounded-lg border border-border space-y-1 text-xs">
          <div className="flex items-center justify-between font-semibold">
            <span>{result.label}</span>
            <span className="font-mono text-emerald-500">HTTP {result.status}</span>
          </div>
          <pre className="max-h-56 overflow-auto rounded bg-muted/40 p-2 font-mono text-[11px] whitespace-pre-wrap">
            {JSON.stringify(result.data, null, 2)}
          </pre>
        </div>
      )}
    </section>
  );
}
