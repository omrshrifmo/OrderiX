import { useCallback, useState } from 'react';
import { AlertCircle, ChevronRight } from 'lucide-react';
import Link from 'next/link';
import { usePathname } from 'next/navigation';
import { useTranslations } from 'use-intl';
import api from '@/lib/api';
import { useVisibilityPolling } from '@/hooks/useVisibilityPolling';

export default function GlobalNotifications() {
  const tCustomers = useTranslations('customers');
  const tCommon = useTranslations('common');
  const [invalidPhonesCount, setInvalidPhonesCount] = useState(0);
  // Wave B-1 B2: customer-data hygiene belongs on customer/settings
  // screens only — never on money/reporting screens (finance, closures,
  // owner pulse, dashboard). Pathname with trailing slash normalized.
  const normalizedPath = usePathname()?.replace(/\/$/, '') || '';
  const inScope = normalizedPath === '/customers' || normalizedPath === '/settings';

  const fetchAlerts = useCallback(async (signal: AbortSignal) => {
    try {
      const res = await api.get('/customers/alerts', { signal });
      if (!signal.aborted) {
        setInvalidPhonesCount(res.data?.invalidPhonesCount || 0);
      }
    } catch (err) {
      if (signal.aborted) return;
      console.warn('[Notifications] Failed to fetch customer alerts:', (err as Error)?.message);
      throw err;
    }
  }, []);

  useVisibilityPolling(fetchAlerts, {
    intervalMs: 10000,
    immediate: true,
  });

  if (!inScope || invalidPhonesCount === 0) return null;

  const displayMsg = tCustomers('invalidPhoneCount', { count: invalidPhonesCount });

  return (
    <div className="bg-red-50 border-b border-red-100 px-4 py-2 flex items-center justify-between shrink-0">
      <div className="flex items-center gap-3">
        <AlertCircle className="text-red-500 w-5 h-5 shrink-0" />
        <p className="text-sm text-red-800 font-medium">
          {displayMsg}
        </p>
        <Link 
          href="/customers?filter=invalid_phones" 
          className="text-sm text-red-600 hover:text-red-700 font-bold flex items-center underline underline-offset-2"
        >
          {tCommon('reviewFix')} <ChevronRight className="w-4 h-4 ms-0.5 rtl-flip" />
        </Link>
      </div>
    </div>
  );
}
