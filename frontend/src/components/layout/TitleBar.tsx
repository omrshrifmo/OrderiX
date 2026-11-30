'use client';

import { UserCircle } from 'lucide-react';
import { useEffect, useSyncExternalStore } from 'react';
import { useTranslations } from 'use-intl';
import { useAuthStore } from '@/store/auth';
import { SidebarTrigger } from '@/components/ui/sidebar';
import { Ltr } from './Ltr';
import ApplicationMenuRow from './ApplicationMenuRow';
import OperationalAlertsBell from './OperationalAlertsBell';
import UpdateBadge from './UpdateBadge';
import LicenseBadge from './LicenseBadge';

const subscribeToElectronCapability = () => () => {};
const getElectronCapability = () => typeof window !== 'undefined' && Boolean(window.electronAPI?.getStatus);
const getServerElectronCapability = () => false;

export default function TitleBar() {
  const { currentTenant, user } = useAuthStore();
  const tCommon = useTranslations('common');
  const tNav = useTranslations('nav');
  const tStaff = useTranslations('staff');
  const isElectron = useSyncExternalStore(
    subscribeToElectronCapability,
    getElectronCapability,
    getServerElectronCapability,
  );

  useEffect(() => {
    if (isElectron) {
      document.documentElement.dataset.orderixDesktopTitlebar = 'true';
      if (window.electronAPI?.platform) {
        document.documentElement.dataset.orderixPlatform = window.electronAPI.platform;
      }
    } else {
      delete document.documentElement.dataset.orderixDesktopTitlebar;
      delete document.documentElement.dataset.orderixPlatform;
    }
  }, [isElectron]);

  useEffect(() => {
    const handleFocus = () => {
      document.documentElement.dataset.orderixWindowFocused = 'true';
    };
    const handleBlur = () => {
      document.documentElement.dataset.orderixWindowFocused = 'false';
    };
    document.documentElement.dataset.orderixWindowFocused = typeof document !== 'undefined' && document.hasFocus() ? 'true' : 'false';
    window.addEventListener('focus', handleFocus);
    window.addEventListener('blur', handleBlur);
    return () => {
      window.removeEventListener('focus', handleFocus);
      window.removeEventListener('blur', handleBlur);
      delete document.documentElement.dataset.orderixWindowFocused;
    };
  }, []);

  if (!isElectron) return null;

  const businessName = currentTenant?.business_name || tCommon('brandName');
  const staffName = user?.name || user?.email || tNav('user');
  const staffIsEmail = !user?.name && Boolean(user?.email);

  const roleKey = currentTenant?.role;
  const roleLabel = roleKey
    ? (roleKey === 'owner'
      ? tStaff('roleOwner')
      : roleKey === 'manager'
      ? tStaff('roleManager')
      : roleKey === 'cashier'
      ? tStaff('roleCashier')
      : roleKey === 'server'
      ? tStaff('roleServer')
      : roleKey === 'chef'
      ? tStaff('roleChef')
      : roleKey.charAt(0).toUpperCase() + roleKey.slice(1))
    : null;

  return (
    <header
      data-testid="desktop-title-bar"
      className="orderix-title-bar hidden shrink-0 md:flex"
      aria-label={businessName}
    >
      <div className="orderix-title-bar__safe-area pointer-events-none flex items-center justify-between">
        {/* Leading edge: Sidebar toggle button (placed after traffic lights on macOS, top-left on Windows/Linux) */}
        <div className="orderix-title-bar__interactive pointer-events-auto flex items-center translate-y-[1.5px]">
          <SidebarTrigger
            aria-label={tNav('toggleSidebar')}
            className="size-7 rounded-md text-muted-foreground hover:text-foreground hover:bg-accent/60 transition-colors"
          />
        </div>

        {/* Windows/Linux: the frameless window has no native menu bar, so the
            top-level application menu is restored here (macOS keeps the native one). */}
        <ApplicationMenuRow />

        {/* Trailing edge: Alerts Bell, License Badge & Update badge */}
        <div className="orderix-title-bar__interactive pointer-events-auto ms-auto flex items-center gap-1.5">
          <LicenseBadge />
          <OperationalAlertsBell />
          <UpdateBadge />
        </div>
      </div>

      {/* Centered business name and user identity */}
      <div className="orderix-title-bar__identity pointer-events-none absolute inset-0 m-auto flex h-fit w-fit flex-col items-center justify-center leading-tight text-center max-w-[min(60vw,32rem)] select-none">
        <span className="truncate text-xs font-semibold text-foreground max-w-full" title={businessName}>
          {businessName}
        </span>
        <span
          className="flex items-center justify-center gap-1 text-[11px] text-muted-foreground max-w-full"
          title={`${staffName}${roleLabel ? ` (${roleLabel})` : ''}`}
        >
          <UserCircle aria-hidden="true" className="size-3 shrink-0" />
          <span className="truncate">
            {staffIsEmail ? <Ltr>{staffName}</Ltr> : staffName}
            {roleLabel ? ` (${roleLabel})` : ''}
          </span>
        </span>
      </div>
    </header>
  );
}
