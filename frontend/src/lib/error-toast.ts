import toast from 'react-hot-toast';

/**
 * Actionable error-toast registry (§3.3.3).
 * Maps HTTP status / backend error codes to a localized, actionable
 * message + next step instead of surfacing raw server strings.
 * Keys live in the `errors` i18n namespace.
 */
export type ErrorToastInput =
  | { status: number; code?: string; message?: string }
  | { error: unknown };

const STATUS_KEYS: Record<number, string> = {
  400: 'badRequest',
  401: 'unauthorized',
  402: 'licenseLocked',
  403: 'forbidden',
  404: 'notFound',
  409: 'conflict',
  422: 'validation',
  428: 'confirmationRequired',
  500: 'serverError',
  502: 'upstreamUnavailable',
  503: 'serviceUnavailable',
};

const CODE_KEYS: Record<string, string> = {
  HARDWARE_LICENSE_LOCKED: 'licenseLocked',
  permission_denied: 'forbidden',
  WORKER_UNAVAILABLE: 'serviceUnavailable',
};

export function errorKeyFor(input: ErrorToastInput): string {
  let status: number | undefined;
  let code: string | undefined;
  if ('error' in input) {
    const e = input.error as {
      response?: { status?: number; data?: { code?: string; error?: string } };
    };
    status = e?.response?.status;
    code = e?.response?.data?.code ?? e?.response?.data?.error;
  } else {
    status = input.status;
    code = input.code ?? input.message;
  }
  if (code && CODE_KEYS[code]) return CODE_KEYS[code];
  if (status !== undefined && STATUS_KEYS[status]) return STATUS_KEYS[status];
  // Network failure (no response) — offline mutation queue handles POSTs.
  return 'network';
}

export interface LocalizedErrorToastOptions {
  /** useTranslations('errors') bound in the caller, passed in to keep this lib free of hooks. */
  t: (key: string) => string;
  /** e.g. 'finance' | 'orders' — picks the `context.<ctx>` variant when present. */
  context?: string;
}

type Translator = (key: string) => string;

let registeredTranslator: Translator | null = null;
let registeredContext: string | undefined;

/**
 * Bind the app translator once (from a client root component) so the
 * axios interceptor can show localized actionable toasts without hooks.
 */
export function registerErrorTranslator(t: Translator, context?: string): void {
  registeredTranslator = t;
  registeredContext = context;
}

/** Show a localized actionable toast via the registered translator; no-op when unbound. Returns the i18n key used. */
export function showRegisteredErrorToast(input: ErrorToastInput): string {
  const key = errorKeyFor(input);
  if (!registeredTranslator) return key;
  showErrorToast(input, { t: registeredTranslator, context: registeredContext });
  return key;
}

/** Show a localized actionable toast for an error. Returns the i18n key used. */
export function showErrorToast(input: ErrorToastInput, opts: LocalizedErrorToastOptions): string {
  const key = errorKeyFor(input);
  const ctxKey = opts.context ? `context_${opts.context}_${key}` : null;
  let message = '';
  if (ctxKey) {
    try {
      message = opts.t(ctxKey);
    } catch {
      message = '';
    }
  }
  if (!message || message === ctxKey) message = opts.t(key);
  const action = opts.t(`${key}Action`);
  toast.error(action && action !== `${key}Action` ? `${message} ${action}` : message);
  return key;
}
