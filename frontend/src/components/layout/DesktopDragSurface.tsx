'use client';

import '@/lib/tauri-ipc';
import { useEffect, useSyncExternalStore } from 'react';
import WindowControls from './WindowControls';

const subscribeToElectronCapability = () => () => {};
const getElectronCapability = () => typeof window !== 'undefined' && Boolean(window.electronAPI?.getStatus);
const getServerElectronCapability = () => false;

export default function DesktopDragSurface() {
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

  if (!isElectron) return null;

  return (
    <>
      <div
        aria-hidden="true"
        data-testid="desktop-drag-surface"
        className="orderix-title-bar orderix-title-bar--root-drag flex shrink-0"
      />
      <WindowControls />
    </>
  );
}
