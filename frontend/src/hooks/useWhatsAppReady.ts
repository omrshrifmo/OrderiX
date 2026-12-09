'use client';

import { useCallback, useEffect, useRef, useState } from 'react';
import api from '@/lib/api';
import { useVisibilityPolling } from '@/hooks/useVisibilityPolling';

/** Returns true if WhatsApp integration is enabled and connected;
 * polls /whatsapp/status every 5s while visible. */
export function useWhatsAppReady(): boolean {
  const [ready, setReady] = useState(false);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const pollStatus = useCallback(async (signal: AbortSignal) => {
    const { data } = await api.get('/whatsapp/status', { signal });
    if (mountedRef.current && !signal.aborted) {
      setReady(!!data?.enabled && data?.state === 'connected');
    }
  }, []);

  useVisibilityPolling(pollStatus, {
    intervalMs: 5000,
    immediate: true,
  });

  return ready;
}
