import type { Metadata } from 'next';
import { Cairo } from 'next/font/google';
import '../globals.css';
import { DirectionalToaster } from '@/components/layout/DirectionalToaster';
import { KdsHtmlLang } from '@/components/kds/KdsHtmlLang';

const cairoFont = Cairo({
  subsets: ['arabic', 'latin'],
  weight: ['400', '500', '600', '700', '800'],
  variable: '--font-cairo',
  display: 'swap',
});

export const metadata: Metadata = {
  title: 'OrderiX Server App',
  description: 'Tableside ordering for OrderiX',
};

export default function ServerStandaloneLayout({
  children,
}: {
  children: React.ReactNode;
}) {
  return (
    <html lang="en" suppressHydrationWarning className="h-full">
      <head>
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
      <body className={`${cairoFont.variable} font-sans antialiased h-full bg-slate-50 dark:bg-background`}>
        <KdsHtmlLang />
        <DirectionalToaster />
        {children}
      </body>
    </html>
  );
}
