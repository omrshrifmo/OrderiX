# OrderiX v6.2.0 — What's New / ما الجديد في v6.2.0

## For restaurant owners / لأصحاب المطاعم

### 5-minute setup wizard / معالج الإعداد في 5 دقائق

Open **Setup** after first login: store name → logo → currency → tax → language →
receipt preview. The system refuses a second setup run (`409`) so a finished store
can never be accidentally re-initialised. /products

### Guided tour / جولة تعريفية

On your first login after setup, a short 6-step tour walks you through POS,
products, shifts, and insights. Dismiss it any time — it will not reappear.
Restart it in **Settings → v6.2.0 Adoption → Start Guided Tour**.

### Sample Café demo mode / وضع الديمو

Settings → **Try with Sample Café Data** creates an isolated demo database —
practice orders never touch your real data. **Exit Sample Café Demo** deletes it.
Owner-only.

### Import your menu / استيراد القائمة

**Products → Import Products (CSV)**: pick a `.csv` file (max 10 MB), check the
preview table, then confirm. Invalid rows are reported and nothing is silently
half-imported.

### Encrypted backup & restore / النسخ الاحتياطي المشفر والاستعادة

Closing a shift writes an AES-256 encrypted `.orxbak` backup automatically.
**Settings → Restore Screen** lists backups; restoring verifies the encryption
MAC first, refuses while a cash shift is open, and rejects tampered files.

### Egypt statutory reports / التقارير القانونية المصرية

**Finance** now has Form 41 (WHT), EAS 24 deferred tax, and EAS 13 FX
revaluation downloads for the quarter you select.

### Business insights / رؤى الأعمال

**Intelligence** adds five live cards: revenue trend (7/30 days), top products,
inventory health, staff performance, and top customers by lifetime value —
all read-only, all computed on the server.

### Support bundle / حزمة الدعم

**Export Support Bundle (Redacted)** in Settings downloads a diagnostics file
with counts only — no customer names, phones, or secrets.

---

*Screenshots/GIFs: capture `/setup`, the guided tour, `/products/import`,
`/settings/restore`, and `/intelligence` BI cards on a seeded store.*
