import type { Metadata, Viewport } from "next";
import localFont from "next/font/local";
import "./globals.css";
import MenuActionHandler from "@/components/layout/MenuActionHandler";
import AuthGuard from "@/components/layout/AuthGuard";
import { HtmlLangSync } from "@/components/layout/HtmlLangSync";
import { ThemeSync } from "@/components/layout/ThemeSync";
import { NumberInputWheelGuard } from "@/components/layout/NumberInputWheelGuard";
import { DirectionalToaster } from "@/components/layout/DirectionalToaster";
import DesktopDragSurface from "@/components/layout/DesktopDragSurface";
import HardwareLicenseGate from "@/components/layout/HardwareLicenseGate";
import { I18nProvider } from "@/components/providers/I18nProvider";

const cairoFont = localFont({
  src: [
    { path: "./fonts/Cairo-Regular.ttf", weight: "400", style: "normal" },
    { path: "./fonts/Cairo-Bold.ttf", weight: "700", style: "normal" },
  ],
  variable: "--font-cairo",
  display: "swap",
});

export const metadata: Metadata = {
  title: "OrderiX",
  description: "OrderiX Offline-First Restaurant POS, KDS & Unified BOM/ERP",
  manifest: "/manifest.json",
  appleWebApp: {
    capable: true,
    statusBarStyle: "default",
    title: "OrderiX",
  },
  icons: {
    icon: [
      { url: "/favicon-32x32.png", sizes: "32x32", type: "image/png" },
      { url: "/favicon-16x16.png", sizes: "16x16", type: "image/png" },
    ],
    apple: "/apple-touch-icon.png",
  },
};

export const viewport: Viewport = {
  themeColor: "#0F766E",
  width: "device-width",
  initialScale: 1,
  maximumScale: 5,
  userScalable: true,
};

export default function RootLayout({
  children,
}: Readonly<{
  children: React.ReactNode;
}>) {
  return (
    <html lang="en" suppressHydrationWarning>
      <head>
        {/* gh-513 FOUC guard: apply the last-resolved palette before first
            paint. Priority: ?theme= URL param (standalone windows opened by
            main with the current palette) → localStorage mirror → system
            matchMedia. try/catch: worst case is one light flash. */}
        <script
          dangerouslySetInnerHTML={{
            __html:
              "(function(){try{var p=new URLSearchParams(location.search).get('theme');" +
              "var t=(p==='dark'||p==='light')?p:localStorage.getItem('orderix-theme-resolved');" +
              "if(t==='dark'||(t!=='light'&&window.matchMedia&&window.matchMedia('(prefers-color-scheme: dark)').matches)){" +
              'document.documentElement.classList.add(\'dark\');}}catch(e){}})();',
          }}
        />
        <script
          dangerouslySetInnerHTML={{
            __html:
              "(function(){try{var l=new URLSearchParams(location.search).get('lang');" +
              "if(!l){var r=localStorage.getItem('pos-settings');if(r){var s=JSON.parse(r);l=s&&s.state&&s.state.language;}}" +
              "if(!l&&typeof navigator!=='undefined'){l=(navigator.languages&&navigator.languages[0])||navigator.language||'';}" +
              "var c=String(l||'').toLowerCase().split(/[-_]/)[0];" +
              "var rtl={ar:'ar-SA',fa:'fa-IR',ur:'ur-PK',he:'he-IL'};" +
              "var el=document.documentElement;" +
              "if(c&&rtl[c]){el.dir='rtl';el.lang=rtl[c];}else if(c){el.dir='ltr';el.lang=c==='en'?'en-US':l;}}catch(e){}})();",
          }}
        />
      </head>
      <body
        className={`${cairoFont.variable} font-sans antialiased`}
      >
        <I18nProvider>
          <DesktopDragSurface />
          <MenuActionHandler />
          <HtmlLangSync />
          <ThemeSync />
          <NumberInputWheelGuard />
          <HardwareLicenseGate>
            <AuthGuard>{children}</AuthGuard>
          </HardwareLicenseGate>
          <DirectionalToaster />
        </I18nProvider>
        <script
          dangerouslySetInnerHTML={{
            __html: `
              if ('serviceWorker' in navigator) {
                window.addEventListener('load', () => {
                  navigator.serviceWorker.register('/sw.js').catch(() => {});
                });
              }
            `,
          }}
        />
      </body>
    </html>
  );
}
