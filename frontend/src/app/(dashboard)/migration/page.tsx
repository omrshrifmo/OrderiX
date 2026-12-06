'use client';

import { useEffect, useState } from 'react';
import toast from 'react-hot-toast';
import {
  ArrowRight,
  CheckCircle2,
  Database,
  FileSpreadsheet,
  RotateCcw,
  ShieldAlert,
  Upload,
} from 'lucide-react';
import api from '@/lib/api';
import { Button } from '@/components/ui/button';
import { useAppLanguage } from '@/lib/i18n/bilingual';

type MigrationSource =
  | 'odoo'
  | 'quickbooks'
  | 'zoho'
  | 'foodics'
  | 'loyverse'
  | 'daftra'
  | 'excel_utf8_bom';

type MigrationKind =
  | 'catalog'
  | 'recipes'
  | 'customers'
  | 'suppliers'
  | 'coa'
  | 'opening_balances';

interface ImportReport {
  source: string;
  kind?: string;
  dry_run: boolean;
  total_rows: number;
  valid_rows: number;
  skipped_rows: number;
  errors: string[];
  preview: Array<Record<string, unknown>>;
  batch_id?: string | null;
  balanced?: boolean;
}

interface BatchSummary {
  batch_id: string;
  source: string;
  kind: string;
  status: string;
  row_count: number;
  created_at_ms: number;
  rolled_back_at_ms?: number | null;
}

const SOURCES: Array<{ id: MigrationSource; label: string; desc: string }> = [
  { id: 'odoo', label: 'Odoo', desc: 'Odoo POS / Inventory / Accounting CSV & JSON' },
  { id: 'quickbooks', label: 'QuickBooks', desc: 'QuickBooks Online / Desktop JSON & CSV' },
  { id: 'zoho', label: 'Zoho Books / POS', desc: 'Zoho Inventory & Books CSV / JSON' },
  { id: 'foodics', label: 'Foodics', desc: 'Foodics Menu, Recipes & Customers Export' },
  { id: 'loyverse', label: 'Loyverse', desc: 'Loyverse Items, Modifiers & CRM CSV' },
  { id: 'daftra', label: 'Daftra', desc: 'Daftra ERP Products, Suppliers & COA' },
  { id: 'excel_utf8_bom', label: 'Excel / CSV (UTF-8 BOM)', desc: 'Bilingual Arabic/English CSV or JSON' },
];

const KINDS: Array<{ id: MigrationKind; label: string }> = [
  { id: 'catalog', label: 'Catalog & Products' },
  { id: 'recipes', label: 'Recipes / BOM' },
  { id: 'customers', label: 'Customers (CRM)' },
  { id: 'suppliers', label: 'Suppliers & AP' },
  { id: 'coa', label: 'Chart of Accounts (COA)' },
  { id: 'opening_balances', label: 'Opening Balances' },
];

const SAMPLE_PAYLOADS: Record<MigrationKind, string> = {
  catalog: 'name,sku,price,cost,stock,category\nEspresso Double,ESP-02,65.00,18.00,120,Coffee\nCroissant Butter,CRS-01,55.00,22.00,45,Bakery',
  recipes: 'product_sku,ingredient_name,quantity,unit,waste_pct\nESP-02,Arabica Espresso Beans,18,g,5',
  customers: 'name,phone,email,loyalty_points,wallet_balance,tier\nNadia Mansour,+201001112233,nadia@example.com,320,150,gold',
  suppliers: 'name,contact_person,phone,payment_terms,lead_time_days,balance_due\nDelta Roasters,Karim,+201223334455,NET30,2,2400.00',
  coa: 'code,name,name_ar,type\n1010,Cash on Hand,النقدية بالصندوق,ASSET\n3010,Opening Equity,رأس المال الافتتاحي,EQUITY',
  opening_balances: 'account_id,account_name,debit,credit\n1010,Cash on Hand,15000.00,0\n3010,Opening Equity,0,15000.00',
};

export default function MigrationWizardPage() {
  const { tr } = useAppLanguage();
  const [source, setSource] = useState<MigrationSource>('odoo');
  const [kind, setKind] = useState<MigrationKind>('catalog');
  const [payload, setPayload] = useState<string>(SAMPLE_PAYLOADS.catalog);
  const [report, setReport] = useState<ImportReport | null>(null);
  const [batches, setBatches] = useState<BatchSummary[]>([]);
  const [busy, setBusy] = useState(false);

  const loadBatches = async () => {
    try {
      const { data } = await api.get('/v6/migration/batches');
      setBatches(Array.isArray(data?.batches) ? data.batches : []);
    } catch {
      // Ignore initial load error when unauthenticated or offline
    }
  };

  useEffect(() => {
    let active = true;
    api
      .get('/v6/migration/batches')
      .then(({ data }) => {
        if (active) setBatches(Array.isArray(data?.batches) ? data.batches : []);
      })
      .catch(() => {
        // Ignore initial load error when unauthenticated or offline
      });
    return () => {
      active = false;
    };
  }, []);

  const handleFileUpload = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    const text = await file.text();
    setPayload(text);
    setReport(null);
    toast.success(`Loaded ${file.name}`);
  };

  const runWizard = async (dryRun: boolean) => {
    setBusy(true);
    try {
      const { data } = await api.post('/v6/migration/import', {
        source,
        kind,
        payload,
        dry_run: dryRun,
      });
      setReport(data);
      if (dryRun) {
        toast.success(`Dry-run validated ${data.valid_rows} row(s)`);
      } else if (data.batch_id) {
        toast.success(`Committed batch ${data.batch_id}`);
        await loadBatches();
      } else {
        toast.error('Import blocked by validation errors');
      }
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : 'Migration request failed';
      toast.error(msg);
    } finally {
      setBusy(false);
    }
  };

  const handleRollback = async (batchId: string) => {
    setBusy(true);
    try {
      const { data } = await api.post('/v6/migration/rollback', { batch_id: batchId });
      toast.success(`Rolled back ${data.deleted_records} record(s)`);
      await loadBatches();
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : 'Rollback failed';
      toast.error(msg);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="p-6 max-w-6xl mx-auto space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div>
          <h1 className="text-2xl font-bold flex items-center gap-2">
            <Database className="h-6 w-6 text-cyan-500" />
            {tr('1-Click Migration Wizards', 'معالج الترحيل بنقرة واحدة')}
          </h1>
          <p className="text-sm text-muted-foreground mt-1">
            {tr(
              'Guided import from Odoo, QuickBooks, Zoho, Foodics, Loyverse, Daftra, and Excel/CSV with dry-run validation and atomic rollback.',
              'استيراد موجه من أودو وكويك بوكس وزوهو وفودكس ولويرس ودفترة وإكسل مع فحص مسبق وتراجع فوري.',
            )}
          </p>
        </div>
      </div>

      {/* Step 1: Source */}
      <section className="rounded-xl border bg-card p-5 space-y-3">
        <h2 className="font-semibold text-sm uppercase tracking-wide text-muted-foreground">
          {tr('1. Select Source System', '1. اختر النظام المصدر')}
        </h2>
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">
          {SOURCES.map((s) => (
            <button
              key={s.id}
              type="button"
              onClick={() => setSource(s.id)}
              className={`text-left p-3 rounded-lg border transition ${
                source === s.id
                  ? 'border-cyan-500 bg-cyan-500/10'
                  : 'border-border hover:border-cyan-500/40'
              }`}
            >
              <div className="font-semibold text-sm">{s.label}</div>
              <div className="text-xs text-muted-foreground mt-1">{s.desc}</div>
            </button>
          ))}
        </div>
      </section>

      {/* Step 2: Dataset */}
      <section className="rounded-xl border bg-card p-5 space-y-3">
        <h2 className="font-semibold text-sm uppercase tracking-wide text-muted-foreground">
          {tr('2. Select Dataset', '2. اختر نوع البيانات')}
        </h2>
        <div className="flex flex-wrap gap-2">
          {KINDS.map((k) => (
            <Button
              key={k.id}
              type="button"
              variant={kind === k.id ? 'default' : 'outline'}
              size="sm"
              onClick={() => {
                setKind(k.id);
                setPayload(SAMPLE_PAYLOADS[k.id]);
                setReport(null);
              }}
            >
              {k.label}
            </Button>
          ))}
        </div>
      </section>

      {/* Step 3: Payload & Dry-Run */}
      <section className="rounded-xl border bg-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="font-semibold text-sm uppercase tracking-wide text-muted-foreground flex items-center gap-2">
            <FileSpreadsheet className="h-4 w-4" />
            {tr('3. Upload CSV / JSON or Paste Data', '3. ارفع ملف CSV / JSON أو الصق البيانات')}
          </h2>
          <div className="flex items-center gap-2">
            <label className="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md border cursor-pointer hover:bg-muted">
              <Upload className="h-3.5 w-3.5" />
              {tr('Upload File', 'رفع ملف')}
              <input type="file" accept=".csv,.json,.txt" className="hidden" onChange={handleFileUpload} />
            </label>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => {
                setPayload(SAMPLE_PAYLOADS[kind]);
                setReport(null);
              }}
            >
              {tr('Load Sample', 'تحميل نموذج')}
            </Button>
          </div>
        </div>

        <textarea
          value={payload}
          onChange={(e) => setPayload(e.target.value)}
          rows={7}
          className="w-full rounded-lg border bg-background p-3 font-mono text-xs"
          placeholder="Paste CSV (UTF-8 BOM supported) or JSON array..."
        />

        <div className="flex flex-wrap items-center gap-3">
          <Button type="button" variant="outline" disabled={busy} onClick={() => runWizard(true)}>
            {tr('Run Dry-Run Validation', 'فحص مسبق (Dry-Run)')}
          </Button>
          <Button
            type="button"
            disabled={busy || (report !== null && report.errors.length > 0)}
            onClick={() => runWizard(false)}
          >
            {tr('Commit 1-Click Import', 'تنفيذ الاستيراد')}
            <ArrowRight className="h-4 w-4 ml-1.5" />
          </Button>
        </div>

        {report && (
          <div className="rounded-lg border p-4 space-y-2 bg-muted/30">
            <div className="flex flex-wrap items-center gap-4 text-sm">
              <span className="font-medium">
                {report.dry_run ? 'Dry-Run Preview' : 'Committed'}
              </span>
              <span>Total: {report.total_rows}</span>
              <span className="text-emerald-500 flex items-center gap-1">
                <CheckCircle2 className="h-4 w-4" /> Valid: {report.valid_rows}
              </span>
              {report.skipped_rows > 0 && (
                <span className="text-amber-500">Skipped: {report.skipped_rows}</span>
              )}
              {report.batch_id && (
                <span className="font-mono text-xs bg-background px-2 py-0.5 rounded border">
                  Batch: {report.batch_id}
                </span>
              )}
            </div>
            {report.errors.length > 0 && (
              <div className="text-xs text-red-500 space-y-1">
                <div className="font-semibold flex items-center gap-1">
                  <ShieldAlert className="h-3.5 w-3.5" /> Validation Errors:
                </div>
                {report.errors.slice(0, 10).map((err, i) => (
                  <div key={i}>• {err}</div>
                ))}
              </div>
            )}
          </div>
        )}
      </section>

      {/* Step 4: Rollback History */}
      <section className="rounded-xl border bg-card p-5 space-y-3">
        <h2 className="font-semibold text-sm uppercase tracking-wide text-muted-foreground">
          {tr('4. Import Batches & 1-Click Rollback', '4. سجل الاستيراد والتراجع الفوري')}
        </h2>
        {batches.length === 0 ? (
          <p className="text-xs text-muted-foreground">No migration batches recorded yet.</p>
        ) : (
          <div className="divide-y">
            {batches.map((b) => (
              <div key={b.batch_id} className="py-2.5 flex flex-wrap items-center justify-between gap-2 text-sm">
                <div className="space-y-0.5">
                  <div className="font-mono text-xs font-semibold">{b.batch_id}</div>
                  <div className="text-xs text-muted-foreground">
                    {b.source} • {b.kind} • {b.row_count} row(s) • {b.status}
                  </div>
                </div>
                {b.status === 'committed' && (
                  <Button
                    type="button"
                    variant="destructive"
                    size="sm"
                    disabled={busy}
                    onClick={() => handleRollback(b.batch_id)}
                  >
                    <RotateCcw className="h-3.5 w-3.5 mr-1" />
                    {tr('Rollback', 'تراجع')}
                  </Button>
                )}
              </div>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
