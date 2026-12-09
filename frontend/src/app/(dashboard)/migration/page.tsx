'use client';

import { useEffect, useState } from 'react';
import { useTranslations } from 'use-intl';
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

const SAMPLE_PAYLOADS: Record<MigrationKind, string> = {
  catalog: 'name,sku,price,cost,stock,category\nEspresso Double,ESP-02,65.00,18.00,120,Coffee\nCroissant Butter,CRS-01,55.00,22.00,45,Bakery',
  recipes: 'product_sku,ingredient_name,quantity,unit,waste_pct\nESP-02,Arabica Espresso Beans,18,g,5',
  customers: 'name,phone,email,loyalty_points,wallet_balance,tier\nNadia Mansour,+201001112233,nadia@example.com,320,150,gold',
  suppliers: 'name,contact_person,phone,payment_terms,lead_time_days,balance_due\nDelta Roasters,Karim,+201223334455,NET30,2,2400.00',
  coa: 'code,name,name_ar,type\n1010,Cash on Hand,النقدية بالصندوق,ASSET\n3010,Opening Equity,رأس المال الافتتاحي,EQUITY',
  opening_balances: 'account_id,account_name,debit,credit\n1010,Cash on Hand,15000.00,0\n3010,Opening Equity,0,15000.00',
};

export default function MigrationWizardPage() {
  const t = useTranslations('migration');
  const [source, setSource] = useState<MigrationSource>('odoo');
  const [kind, setKind] = useState<MigrationKind>('catalog');
  const [payload, setPayload] = useState<string>(SAMPLE_PAYLOADS.catalog);
  const [report, setReport] = useState<ImportReport | null>(null);
  const [batches, setBatches] = useState<BatchSummary[]>([]);
  const [busy, setBusy] = useState(false);

  const sources: Array<{ id: MigrationSource; label: string; desc: string }> = [
    { id: 'odoo', label: 'Odoo', desc: t('srcOdooDesc') },
    { id: 'quickbooks', label: 'QuickBooks', desc: t('srcQuickbooksDesc') },
    { id: 'zoho', label: 'Zoho Books / POS', desc: t('srcZohoDesc') },
    { id: 'foodics', label: 'Foodics', desc: t('srcFoodicsDesc') },
    { id: 'loyverse', label: 'Loyverse', desc: t('srcLoyverseDesc') },
    { id: 'daftra', label: 'Daftra', desc: t('srcDaftraDesc') },
    { id: 'excel_utf8_bom', label: t('srcExcelLabel'), desc: t('srcExcelDesc') },
  ];

  const kinds: Array<{ id: MigrationKind; label: string }> = [
    { id: 'catalog', label: t('kindCatalog') },
    { id: 'recipes', label: t('kindRecipes') },
    { id: 'customers', label: t('kindCustomers') },
    { id: 'suppliers', label: t('kindSuppliers') },
    { id: 'coa', label: t('kindCoa') },
    { id: 'opening_balances', label: t('kindOpeningBalances') },
  ];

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
    toast.success(t('toastLoadedFile', { name: file.name }));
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
        toast.success(t('toastDryRunOk', { count: data.valid_rows }));
      } else if (data.batch_id) {
        toast.success(t('toastCommittedBatch', { id: String(data.batch_id) }));
        await loadBatches();
      } else {
        toast.error(t('toastBlockedErrors'));
      }
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : t('toastRequestFailed');
      toast.error(msg);
    } finally {
      setBusy(false);
    }
  };

  const handleRollback = async (batchId: string) => {
    setBusy(true);
    try {
      const { data } = await api.post('/v6/migration/rollback', { batch_id: batchId });
      toast.success(t('toastRollbackOk', { count: data.deleted_records }));
      await loadBatches();
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : t('toastRollbackFailed');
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
            {t('title')}
          </h1>
          <p className="text-sm text-muted-foreground mt-1">
            {t('subtitle')}
          </p>
        </div>
      </div>

      {/* Step 1: Source */}
      <section className="rounded-xl border bg-card p-5 space-y-3">
        <h2 className="font-semibold text-sm uppercase tracking-wide text-muted-foreground">
          {t('step1Title')}
        </h2>
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">
          {sources.map((s) => (
            <button
              key={s.id}
              type="button"
              onClick={() => setSource(s.id)}
              className={`text-start p-3 rounded-lg border transition ${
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
          {t('step2Title')}
        </h2>
        <div className="flex flex-wrap gap-2">
          {kinds.map((k) => (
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
            {t('step3Title')}
          </h2>
          <div className="flex items-center gap-2">
            <label className="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md border cursor-pointer hover:bg-muted">
              <Upload className="h-3.5 w-3.5" />
              {t('uploadFile')}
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
              {t('loadSample')}
            </Button>
          </div>
        </div>

        <textarea
          value={payload}
          onChange={(e) => setPayload(e.target.value)}
          rows={7}
          className="w-full rounded-lg border bg-background p-3 font-mono text-xs"
          placeholder={t('pastePlaceholder')}
        />

        <div className="flex flex-wrap items-center gap-3">
          <Button type="button" variant="outline" disabled={busy} onClick={() => runWizard(true)}>
            {t('runDryRun')}
          </Button>
          <Button
            type="button"
            disabled={busy || (report !== null && report.errors.length > 0)}
            onClick={() => runWizard(false)}
          >
            {t('commitImport')}
            <ArrowRight className="h-4 w-4 ms-1.5 rtl-flip" />
          </Button>
        </div>

        {report && (
          <div className="rounded-lg border p-4 space-y-2 bg-muted/30">
            <div className="flex flex-wrap items-center gap-4 text-sm">
              <span className="font-medium">
                {report.dry_run ? t('dryRunPreview') : t('committedBadge')}
              </span>
              <span>{t('totalRows', { count: report.total_rows })}</span>
              <span className="text-emerald-500 flex items-center gap-1">
                <CheckCircle2 className="h-4 w-4" /> {t('validRows', { count: report.valid_rows })}
              </span>
              {report.skipped_rows > 0 && (
                <span className="text-amber-500">{t('skippedRows', { count: report.skipped_rows })}</span>
              )}
              {report.batch_id && (
                <span className="font-mono text-xs bg-background px-2 py-0.5 rounded border">
                  {t('batchLabel', { id: report.batch_id })}
                </span>
              )}
            </div>
            {report.errors.length > 0 && (
              <div className="text-xs text-red-500 space-y-1">
                <div className="font-semibold flex items-center gap-1">
                  <ShieldAlert className="h-3.5 w-3.5" /> {t('validationErrorsTitle')}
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
          {t('step4Title')}
        </h2>
        {batches.length === 0 ? (
          <p className="text-xs text-muted-foreground">{t('noBatches')}</p>
        ) : (
          <div className="divide-y">
            {batches.map((b) => (
              <div key={b.batch_id} className="py-2.5 flex flex-wrap items-center justify-between gap-2 text-sm">
                <div className="space-y-0.5">
                  <div className="font-mono text-xs font-semibold">{b.batch_id}</div>
                  <div className="text-xs text-muted-foreground">
                    {b.source} • {b.kind} • {t('recordsCount', { count: b.row_count })} • {b.status === 'rolled_back' ? t('rolledBackTag') : b.status}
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
                    <RotateCcw className="h-3.5 w-3.5 me-1 rtl-flip" />
                    {t('rollbackBtn')}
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
