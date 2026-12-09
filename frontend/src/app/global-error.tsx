'use client';

import { useEffect, useRef, useState } from 'react';
import { reportRendererError } from '@/lib/report-renderer-error';

function resolveGlobalErrorArabic(): boolean {
  if (typeof window === 'undefined') return false;
  try {
    const raw = localStorage.getItem('pos-settings');
    if (raw) {
      const parsed = JSON.parse(raw);
      const lang = String(parsed?.state?.language || '').toLowerCase();
      if (lang) return lang.startsWith('ar');
    }
  } catch {
    // Fall back to navigator language
  }
  return typeof navigator !== 'undefined' && String(navigator.language || '').toLowerCase().startsWith('ar');
}

/** Root error boundary catching layout-level exceptions;
 * renders dedicated html/body wrapper. */
export default function GlobalError({ error, reset }: { error: Error & { digest?: string }; reset: () => void }) {
  const reportedDigest = useRef<string | undefined>(undefined);
  const [reportStatus, setReportStatus] = useState<'pending' | 'sent' | 'failed'>('pending');
  const [isArabic] = useState<boolean>(() => resolveGlobalErrorArabic());

  useEffect(() => {
    const digest = error.digest ?? error.message;
    if (reportedDigest.current !== digest) {
      reportedDigest.current = digest;
      setReportStatus('pending');
      void reportRendererError(error).then((sent) => {
        // Avoid overwriting status if a newer error occurred while in flight.
        if (reportedDigest.current === digest) setReportStatus(sent ? 'sent' : 'failed');
      });
    }
  }, [error]);

  return (
    <html lang={isArabic ? 'ar-SA' : 'en'} dir={isArabic ? 'rtl' : 'ltr'}>
      <body style={{ margin: 0, fontFamily: isArabic ? '"Cairo", "Almarai", system-ui, sans-serif' : 'system-ui, sans-serif', background: '#f8f8f8', color: '#1a1a1a' }}>
        <div style={{ display: 'flex', minHeight: '100vh', alignItems: 'center', justifyContent: 'center', padding: 16 }}>
          <div style={{ maxWidth: 420, textAlign: 'center' }}>
            <h1 style={{ fontSize: 18, fontWeight: 600, marginBottom: 8 }}>
              {isArabic ? 'يحتاج OrderiX إلى إعادة التشغيل' : 'OrderiX needs to restart'}
            </h1>
            <p style={{ fontSize: 14, color: '#555', marginBottom: 16 }}>
              {isArabic ? 'حدث خطأ أثناء تحميل النظام. بياناتك آمنة. ' : 'Something went wrong loading OrderiX. Your data is safe. '}
              {reportStatus === 'pending' && (isArabic ? 'جاري إرسال بلاغ تشخيصي…' : 'Sending a diagnostic report…')}
              {reportStatus === 'sent' && (isArabic ? 'تم إرسال بلاغ تشخيصي تلقائياً.' : 'A diagnostic report was sent automatically.')}
              {reportStatus === 'failed' && (isArabic ? 'تعذر إرسال البلاغ التشخيصي تلقائياً.' : "Couldn't send a diagnostic report automatically.")}
            </p>
            <div style={{ display: 'flex', gap: 8, justifyContent: 'center' }}>
              <button
                onClick={() => reset()}
                style={{ padding: '8px 16px', borderRadius: 6, border: 'none', background: '#3248FF', color: '#fff', cursor: 'pointer' }}
              >
                {isArabic ? 'إعادة المحاولة' : 'Try Again'}
              </button>
              <button
                onClick={() => window.location.reload()}
                style={{ padding: '8px 16px', borderRadius: 6, border: '1px solid #ccc', background: '#fff', cursor: 'pointer' }}
              >
                {isArabic ? 'إعادة التحميل' : 'Reload OrderiX'}
              </button>
            </div>
          </div>
        </div>
      </body>
    </html>
  );
}
