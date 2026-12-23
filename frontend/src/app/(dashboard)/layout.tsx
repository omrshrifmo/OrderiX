'use client';

import { usePathname } from 'next/navigation';
import AppSidebar from '@/components/layout/Sidebar';
import AuthGuard from '@/components/layout/AuthGuard';
import { SidebarProvider, SidebarInset, SidebarTrigger } from '@/components/ui/sidebar';
import StatusBar from '@/components/layout/StatusBar';
import GlobalNotifications from '@/components/layout/GlobalNotifications';
import SyncStatusBar from '@/components/layout/SyncStatusBar';
import TitleBar from '@/components/layout/TitleBar';
import LicenseRenewalBanner from '@/components/layout/LicenseRenewalBanner';
import LanFailoverBanner from '@/components/layout/LanFailoverBanner';
import { usePrinterStatusSync } from '@/hooks/usePrinter';
import CommandPalette from '@/components/layout/CommandPalette';
import { WhatsNewModal } from '@/components/layout/WhatsNewModal';

export default function DashboardLayout({ children }: { children: React.ReactNode }) {
  const pathname = usePathname();
  const normalizedPath = pathname?.replace(/\/$/, '') || '';
  const isKds = normalizedPath === '/kds';
  const isPos = normalizedPath === '/pos' || isKds;
  const isSettings = pathname === '/settings';
  // Sync printer status early so hardware and WebUSB reconnect before first print.
  usePrinterStatusSync();

  return (
    <AuthGuard>
      <SidebarProvider defaultOpen className="flex h-screen min-h-0 flex-col w-full" style={{ minHeight: 0 }}>
        <TitleBar />
        <LicenseRenewalBanner />
        <LanFailoverBanner />
        <SyncStatusBar />
        <div className="flex min-h-0 flex-1 w-full overflow-hidden">
          {!isKds && <AppSidebar />}
          <SidebarInset className="h-full min-h-0 overflow-hidden flex flex-col">
            {/* Mobile-only app bar: below md the sidebar renders as a Sheet with
                no opener, so expose the trigger here (Refs #241). */}
            {!isKds && (
              <div className="md:hidden flex items-center px-2 py-1.5 border-b border-border bg-card shrink-0">
                <SidebarTrigger className="size-8" aria-label="Open navigation" />
              </div>
            )}
            {!isPos && <GlobalNotifications />}
            <div className={isPos
              ? 'flex-1 min-h-0 flex flex-col overflow-hidden p-4'
              : isSettings
              ? 'flex-1 min-h-0 p-4 overflow-auto md:overflow-hidden min-w-0'
              : 'flex-1 p-4 overflow-auto min-w-0'
            }>
              {children}
            </div>
            <StatusBar showUpdateBadge={false} />
          </SidebarInset>
          <CommandPalette />
          <WhatsNewModal />
        </div>
      </SidebarProvider>
    </AuthGuard>
  );
}
