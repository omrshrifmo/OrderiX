'use client';

import React, { useCallback, useEffect, useState, useRef } from 'react';
import { useTranslations } from 'use-intl';
import { ShieldAlert, ShieldCheck, KeyRound, Copy, Check, Lock, RefreshCw, AlertTriangle, Key } from 'lucide-react';
import { useLicenseStore, type LicenseStatus } from '@/store/license';
import { LanguageQuickSwitch } from '@/components/layout/LanguageQuickSwitch';
import { useVisibilityPolling } from '@/hooks/useVisibilityPolling';
import api from '@/lib/api';

export default function HardwareLicenseGate({ children }: { children: React.ReactNode }) {
  const t = useTranslations('license');
  const tSettings = useTranslations('settings');
  const { status, loading, error, failedUrl, fetchStatus, setStatus } = useLicenseStore();
  const [tierKeyContent, setTierKeyContent] = useState<string>('');
  const [tierKeyFileName, setTierKeyFileName] = useState<string>('');
  const [tierKeyFilePath, setTierKeyFilePath] = useState<string | undefined>(undefined);
  const [tierKeyInfo, setTierKeyInfo] = useState<{ tier?: string; label?: string; usage_count?: number } | null>(null);

  const [ownerMasterContent, setOwnerMasterContent] = useState<string>('');
  const [ownerMasterFileName, setOwnerMasterFileName] = useState<string>('');
  const [reactivationPassword, setReactivationPassword] = useState<string>('');
  const [userExpandedOverride, setUserExpandedOverride] = useState<boolean>(false);

  const [copiedHwid, setCopiedHwid] = useState<boolean>(false);
  const [submitting, setSubmitting] = useState<boolean>(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [successMsg, setSuccessMsg] = useState<string | null>(null);

  const tierFileInputRef = useRef<HTMLInputElement>(null);
  const masterFileInputRef = useRef<HTMLInputElement>(null);

  const pollLicenseStatus = useCallback(async () => {
    const result = await fetchStatus();
    if (!result) {
      throw new Error('Failed to fetch license status');
    }
  }, [fetchStatus]);

  useVisibilityPolling(pollLicenseStatus, {
    intervalMs: 60_000,
    immediate: true,
  });

  useEffect(() => {
    const handleLockEvent = (e: Event) => {
      const custom = e as CustomEvent<LicenseStatus>;
      if (custom.detail) {
        setStatus(custom.detail);
      } else {
        void fetchStatus();
      }
    };

    const handleFocus = () => {
      void fetchStatus();
    };

    window.addEventListener('flo:hardware-license-locked', handleLockEvent);
    window.addEventListener('focus', handleFocus);

    return () => {
      window.removeEventListener('flo:hardware-license-locked', handleLockEvent);
      window.removeEventListener('focus', handleFocus);
    };
  }, [fetchStatus, setStatus]);

  const isOverrideMandatory = Boolean(
    status?.requires_owner_override ||
    (tierKeyInfo?.usage_count !== undefined && tierKeyInfo.usage_count > 0)
  );
  const showOverridePanel = userExpandedOverride || isOverrideMandatory;

  const handleCopyHwid = async () => {
    if (!status?.hwid) return;
    try {
      await navigator.clipboard.writeText(status.hwid);
      setCopiedHwid(true);
      setTimeout(() => setCopiedHwid(false), 2500);
    } catch {
      // Fallback
    }
  };

  const handleTierKeySelected = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    setTierKeyFileName(file.name);
    const filePath = (file as unknown as { path?: string })?.path;
    setTierKeyFilePath(filePath || undefined);
    setErrorMsg(null);
    const reader = new FileReader();
    reader.onload = (event) => {
      const text = event.target?.result as string;
      setTierKeyContent(text);
      try {
        const parsed = JSON.parse(text);
        setTierKeyInfo({
          tier: parsed.tier,
          label: parsed.label,
          usage_count: Number(parsed.usage_count) || 0,
        });
        if ((Number(parsed.usage_count) || 0) > 0) {
          setUserExpandedOverride(true);
        }
      } catch {
        setTierKeyInfo(null);
      }
    };
    reader.readAsText(file);
  };

  const handleMasterKeySelected = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    setOwnerMasterFileName(file.name);
    setErrorMsg(null);
    const reader = new FileReader();
    reader.onload = (event) => {
      const text = event.target?.result as string;
      setOwnerMasterContent(text);
    };
    reader.readAsText(file);
  };

  const handleActivate = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!tierKeyContent.trim()) {
      setErrorMsg(t('errSelectDurationKey'));
      return;
    }

    setSubmitting(true);
    setErrorMsg(null);
    setSuccessMsg(null);

    try {
      const res = await api.post('/license/activate', {
        tierKeyContent,
        tierKeyFilePath,
        ownerMasterKeyContent: ownerMasterContent.trim() ? ownerMasterContent : undefined,
        reactivationPassword: reactivationPassword.trim() ? reactivationPassword : undefined,
      });

      if (res.data?.success) {
        setSuccessMsg(res.data.message || t('activatedMsg'));
        const updated = await fetchStatus();
        if (updated?.valid) {
          // Clear inputs on success
          setTierKeyContent('');
          setTierKeyFileName('');
          setTierKeyFilePath(undefined);
          setTierKeyInfo(null);
          setOwnerMasterContent('');
          setOwnerMasterFileName('');
          setReactivationPassword('');
        }
      } else if (res.data?.requires_owner_override) {
        setUserExpandedOverride(true);
        setErrorMsg(res.data.message || t('errOverrideRequired'));
      } else {
        setErrorMsg(res.data?.message || t('errActivationFailed'));
      }
    } catch (err: unknown) {
      const error = err as { response?: { data?: { error?: string; message?: string } } };
      const msg = error.response?.data?.message || error.response?.data?.error || t('errActivateGeneric');
      setErrorMsg(msg);
      if (msg.toLowerCase().includes('owner') || msg.toLowerCase().includes('override') || msg.toLowerCase().includes('master')) {
        setUserExpandedOverride(true);
      }
    } finally {
      setSubmitting(false);
    }
  };

  if (loading && !status) {
    return (
      <div className="min-h-screen flex items-center justify-center bg-slate-950 text-slate-200 relative">
        <div className="fixed top-4 end-4 z-10">
          <LanguageQuickSwitch />
        </div>
        <div className="flex flex-col items-center gap-3">
          <RefreshCw className="w-8 h-8 animate-spin text-blue-500" />
          <p className="text-sm text-slate-400">{t('verifying')}</p>
        </div>
      </div>
    );
  }

  // Never spin forever when the backend cannot be reached: surface the exact URL + Retry.
  if (!status && error) {
    return (
      <div className="min-h-screen flex items-center justify-center bg-slate-950 text-slate-200 p-6 relative">
        <div className="fixed top-4 end-4 z-10">
          <LanguageQuickSwitch />
        </div>
        <div className="max-w-lg w-full rounded-xl border border-red-500/30 bg-slate-900/90 p-6 shadow-2xl space-y-4">
          <div className="flex items-center gap-3 text-red-400">
            <AlertTriangle className="w-6 h-6 shrink-0" />
            <h1 className="text-lg font-semibold">{t('reasonRequiredTitle')}</h1>
          </div>
          <p className="text-sm text-slate-300">{error}</p>
          {failedUrl && (
            <div className="rounded-md bg-slate-950 border border-slate-800 px-3 py-2 text-xs font-mono text-slate-400 break-all">
              {failedUrl}
            </div>
          )}
          <div className="flex flex-wrap gap-3 pt-2">
            <button
              type="button"
              onClick={() => void fetchStatus()}
              className="inline-flex items-center gap-2 rounded-lg bg-blue-600 hover:bg-blue-500 px-4 py-2 text-sm font-medium text-white transition"
            >
              <RefreshCw className="w-4 h-4" />
              {tSettings('retry')}
            </button>
            <button
              type="button"
              onClick={() => {
                const diag = `OrderiX License Check Error\nURL: ${failedUrl ?? 'unknown'}\nError: ${error}`;
                void navigator.clipboard?.writeText(diag).catch(() => undefined);
              }}
              className="inline-flex items-center gap-2 rounded-lg border border-slate-700 hover:bg-slate-800 px-4 py-2 text-sm font-medium text-slate-200 transition"
            >
              <Copy className="w-4 h-4" />
              {t('copyBtn')}
            </button>
          </div>
        </div>
      </div>
    );
  }

  // If license is valid, pass through to normal app
  if (status?.valid) {
    return <>{children}</>;
  }

  // Reason mapping
  const lockReason = status?.reason;
  let reasonTitle = t('reasonRequiredTitle');
  let reasonDescription = t('reasonRequiredDesc');
  let badgeColor = 'bg-amber-500/10 text-amber-400 border-amber-500/20';

  if (lockReason === 'hardware_mismatch') {
    reasonTitle = t('reasonMismatchTitle');
    reasonDescription = t('reasonMismatchDesc');
    badgeColor = 'bg-red-500/10 text-red-400 border-red-500/20';
  } else if (lockReason === 'license_expired') {
    reasonTitle = t('reasonExpiredTitle');
    reasonDescription = t('reasonExpiredDesc', { tier: status?.tier || '' });
    badgeColor = 'bg-orange-500/10 text-orange-400 border-orange-500/20';
  } else if (lockReason === 'clock_tamper_detected') {
    reasonTitle = t('reasonClockTitle');
    reasonDescription = t('reasonClockDesc');
    badgeColor = 'bg-red-500/10 text-red-400 border-red-500/20';
  } else if (lockReason === 'invalid_signature') {
    reasonTitle = t('reasonSigTitle');
    reasonDescription = t('reasonSigDesc');
    badgeColor = 'bg-red-500/10 text-red-400 border-red-500/20';
  }

  return (
    <div className="fixed inset-0 z-[999999] flex items-center justify-center bg-slate-950/95 backdrop-blur-md p-4 overflow-y-auto text-slate-100 font-sans">
      <div className="w-full max-w-xl bg-slate-900 border border-slate-800 rounded-2xl shadow-2xl p-6 sm:p-8 space-y-6 app-region-no-drag my-auto">
        <div className="flex justify-end">
          <LanguageQuickSwitch />
        </div>
        {/* Header */}
        <div className="flex items-start gap-4">
          <div className="size-12 rounded-xl bg-red-500/10 border border-red-500/20 text-red-400 flex items-center justify-center shrink-0">
            <ShieldAlert className="size-6" />
          </div>
          <div className="min-w-0 flex-1">
            <h2 className="text-xl font-bold text-white tracking-tight flex items-center gap-2">
              {t('titleSecurity')}
            </h2>
            <div className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-xs font-medium border mt-2 ${badgeColor}`}>
              <AlertTriangle className="size-3.5 shrink-0" />
              <span>{reasonTitle}</span>
            </div>
            <p className="text-xs text-slate-400 mt-2 leading-relaxed">
              {reasonDescription}
            </p>
          </div>
        </div>

        {/* HWID Card */}
        <div className="bg-slate-950/70 border border-slate-800 rounded-xl p-4 space-y-2">
          <div className="flex items-center justify-between text-xs text-slate-400">
            <span className="font-semibold uppercase tracking-wider text-slate-300">{t('hwidHeader')}</span>
            <span className="text-[11px] text-slate-500">{t('offlineBinding')}</span>
          </div>
          <div className="flex items-center gap-2 bg-slate-900 border border-slate-700/60 rounded-lg p-2.5 font-mono text-xs sm:text-sm text-cyan-300">
            <span className="truncate flex-1 select-all font-semibold tracking-wide">
              {status?.hwid || t('detectingHwid')}
            </span>
            <button
              type="button"
              onClick={handleCopyHwid}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded bg-slate-800 hover:bg-slate-700 text-slate-200 text-xs transition-colors shrink-0"
              title={t('copyHwidTitle')}
            >
              {copiedHwid ? <Check className="size-3.5 text-emerald-400" /> : <Copy className="size-3.5" />}
              <span>{copiedHwid ? t('copiedBtn') : t('copyBtn')}</span>
            </button>
          </div>
          <p className="text-[11px] text-slate-500">
            {t('hwidProvideHint')}
          </p>
        </div>

        {/* Activation Form */}
        <form onSubmit={handleActivate} className="space-y-4">
          {/* Primary Key File Picker */}
          <div className="space-y-2">
            <label className="block text-xs font-semibold text-slate-300 uppercase tracking-wider">
              {t('loadDurationStep')}
            </label>
            <input
              type="file"
              ref={tierFileInputRef}
              onChange={handleTierKeySelected}
              accept=".orxkey,.orxlic,.flokey,.json,.pem"
              className="hidden"
            />
            <div
              onClick={() => tierFileInputRef.current?.click()}
              className="border-2 border-dashed border-slate-700 hover:border-blue-500/80 rounded-xl p-4 cursor-pointer transition-colors bg-slate-950/40 hover:bg-slate-950/80 flex flex-col items-center justify-center gap-2 text-center"
            >
              <KeyRound className="size-6 text-blue-400" />
              {tierKeyFileName ? (
                <div>
                  <p className="text-sm font-medium text-white">{tierKeyFileName}</p>
                  {tierKeyInfo && (
                    <p className="text-xs text-blue-400 font-mono mt-0.5">
                      {t('tierLabel', { tier: tierKeyInfo.label || tierKeyInfo.tier || '' })} {tierKeyInfo.usage_count ? `• ${t('usedCount', { count: tierKeyInfo.usage_count })}` : ''}
                    </p>
                  )}
                </div>
              ) : (
                <div>
                  <p className="text-xs font-medium text-slate-300">{t('clickChooseKey')}</p>
                  <p className="text-[11px] text-slate-500">{'forever.orxkey, 1y.orxkey, 6m.orxkey, 3m.orxkey, 1m.orxkey, 1w.orxkey, 3d.orxkey, 24h.orxkey'}</p>
                </div>
              )}
            </div>
          </div>

          {/* Toggle for Owner Override */}
          <div className="flex items-center justify-between pt-1">
            <button
              type="button"
              onClick={() => setUserExpandedOverride(!showOverridePanel)}
              className="text-xs text-blue-400 hover:text-blue-300 underline font-medium"
            >
              {showOverridePanel ? t('hideOwnerOverride') : t('showOwnerOverride')}
            </button>
          </div>

          {/* Owner Override Panel */}
          {showOverridePanel && (
            <div className="bg-slate-950/90 border border-amber-500/30 rounded-xl p-4 space-y-3">
              <div className="flex items-center gap-2 text-amber-400 text-xs font-semibold">
                <Lock className="size-4 shrink-0" />
                <span>{t('ownerOverrideTitle')}</span>
              </div>
              <p className="text-[11px] text-slate-400">
                {t('ownerOverrideHint')}
              </p>

              {/* Password */}
              <div className="space-y-1">
                <label className="block text-[11px] font-semibold text-slate-300 uppercase tracking-wider">
                  {t('ownerPasswordLabel')}
                </label>
                <input
                  type="password"
                  value={reactivationPassword}
                  onChange={(e) => setReactivationPassword(e.target.value)}
                  placeholder={t('enterOwnerPassword')}
                  className="w-full bg-slate-900 border border-slate-700 rounded-lg px-3 py-2 text-xs text-white placeholder-slate-500 focus:outline-none focus:border-blue-500"
                />
              </div>

              {/* Master Key File Picker */}
              <div className="space-y-1">
                <label className="block text-[11px] font-semibold text-slate-300 uppercase tracking-wider">
                  {t('ownerMasterKeyLabel')}
                </label>
                <input
                  type="file"
                  ref={masterFileInputRef}
                  onChange={handleMasterKeySelected}
                  accept=".orxkey,.orxlic,.flokey,.json,.pem"
                  className="hidden"
                />
                <button
                  type="button"
                  onClick={() => masterFileInputRef.current?.click()}
                  className="w-full inline-flex items-center justify-center gap-2 bg-slate-900 hover:bg-slate-800 border border-slate-700 rounded-lg px-3 py-2 text-xs text-slate-200 transition-colors"
                >
                  <Key className="size-3.5 text-amber-400" />
                  <span className="truncate">{ownerMasterFileName || t('selectMasterKeyBtn')}</span>
                </button>
              </div>
            </div>
          )}

          {/* Error Message */}
          {errorMsg && (
            <div className="bg-red-500/10 border border-red-500/20 rounded-lg p-3 text-xs text-red-300 flex items-start gap-2">
              <AlertTriangle className="size-4 shrink-0 mt-0.5 text-red-400" />
              <span>{errorMsg}</span>
            </div>
          )}

          {/* Success Message */}
          {successMsg && (
            <div className="bg-emerald-500/10 border border-emerald-500/20 rounded-lg p-3 text-xs text-emerald-300 flex items-start gap-2">
              <ShieldCheck className="size-4 shrink-0 mt-0.5 text-emerald-400" />
              <span>{successMsg}</span>
            </div>
          )}

          {/* Submit Button */}
          <button
            type="submit"
            disabled={submitting || !tierKeyContent.trim()}
            className="w-full flex items-center justify-center gap-2 bg-blue-600 hover:bg-blue-500 disabled:bg-slate-800 disabled:text-slate-500 text-white font-semibold py-2.5 px-4 rounded-xl text-sm transition-colors shadow-lg shadow-blue-600/20 cursor-pointer disabled:cursor-not-allowed"
          >
            {submitting ? (
              <>
                <RefreshCw className="size-4 animate-spin" />
                <span>{t('verifyingSignature')}</span>
              </>
            ) : (
              <>
                <ShieldCheck className="size-4" />
                <span>{t('verifyActivateBtn')}</span>
              </>
            )}
          </button>
        </form>

        <div className="text-center pt-2 border-t border-slate-800/80">
          <p className="text-[11px] text-slate-500">
            {t('footerBrandVersion')}
          </p>
        </div>
      </div>
    </div>
  );
}
