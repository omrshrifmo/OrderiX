# OrderiX v6.2.0 — What's New / ما الجديد في v6.2.0

## For restaurant owners / لأصحاب المطاعم

### 5-minute setup wizard / معالج الإعداد في 5 دقائق

Open **Setup** after first login: store name → logo → currency → tax →
language → receipt preview. Setup runs once, so a finished store can never be
accidentally re-initialised.

افتح **الإعداد** بعد أول تسجيل دخول: اسم المحل → الشعار → العملة → الضريبة →
اللغة → معاينة الإيصال. يتم الإعداد مرة واحدة فقط، فلا يمكن إعادة تهيئة محل
منتهي الإعداد بالخطأ أبدًا.

### Guided tour / جولة تعريفية

On your first login after setup, a short 6-step tour walks you through POS,
products, shifts, and insights. Dismiss it any time — it will not reappear.
Restart it in **Settings → v6.2.0 Adoption → Start Guided Tour**.

في أول تسجيل دخول بعد الإعداد، تأخذك جولة قصيرة من 6 خطوات في نقاط البيع
والمنتجات والورديات والرؤى. يمكنك إغلاقها في أي وقت ولن تظهر مرة أخرى.
أعد تشغيلها من **الإعدادات → اعتماد v6.2.0 → بدء الجولة التعريفية**.

### Sample Café demo mode / وضع الديمو

Settings → **Try with Sample Café Data** creates an isolated demo database —
practice orders never touch your real data. **Exit Sample Café Demo** deletes
it. Owner-only.

من **الإعدادات → تجربة ببيانات مقهى تجريبي** تُنشأ قاعدة بيانات تجريبية
معزولة — الطلبات التجريبية لا تمسّ بياناتك الحقيقية أبدًا. و**الخروج من
وضع المقهى التجريبي** يحذفها. هذا الوضع مخصص للمالك فقط.

### Import your menu / استيراد القائمة

**Products → Import Products (CSV)**: pick a `.csv` file (max 10 MB), check
the preview table, then confirm. Invalid rows are reported and nothing is
silently half-imported.

من **المنتجات → استيراد المنتجات (CSV)**: اختر ملف `.csv` (بحد أقصى 10 MB)،
راجع جدول المعاينة، ثم أكّد. يتم الإبلاغ عن الصفوف غير الصالحة ولا يتم
استيراد أي شيء جزئيًا في الخفاء.

### Encrypted backup & restore / النسخ الاحتياطي المشفر والاستعادة

Closing a shift writes an AES-256 encrypted `.orxbak` backup automatically.
**Settings → Restore Screen** lists backups; restoring verifies the encryption
check first, refuses while a cash shift is open, and rejects tampered files.

عند إغلاق الوردية يُكتب نسخ احتياطي مشفر تلقائيًا بصيغة `.orxbak`. تعرض
**شاشة الاستعادة في الإعدادات** النسخ المتاحة؛ وتتحقق الاستعادة من سلامة
التشفير أولًا، وترفض العمل أثناء وردية نقدية مفتوحة، وترفض أي ملف مُعبَث به.

### Egypt statutory reports / التقارير القانونية المصرية

**Finance** now has Form 41 (WHT), EAS 24 deferred tax, and EAS 13 FX
revaluation downloads for the quarter you select.

أصبح في قسم **المالية** تنزيلات نموذج 41 (ضريبة الخصم)، ومعيار EAS 24
للضريبة المؤجلة، ومعيار EAS 13 لإعادة تقييم العملات الأجنبية للربع الذي
تختاره.

### Business insights / رؤى الأعمال

**Intelligence** adds five live cards: revenue trend (7/30 days), top products,
inventory health, staff performance, and top customers by lifetime value —
all read-only, all computed on the server.

يضيف قسم **الرؤى** خمس بطاقات مباشرة: اتجاه الإيرادات (7/30 يومًا)، وأفضل
المنتجات، وصحة المخزون، وأداء الموظفين، وأفضل العملاء حسب القيمة مدى
الحياة — كلها للقراءة فقط وتُحسب على الخادم.

جرّب هذه البطاقات على مشروعك بعد أول وردية: ستظهر صورة شغلك الحقيقية دون
الحاجة لأي تقارير يدوية.

### Support bundle / حزمة الدعم

**Export Support Bundle (Redacted)** in Settings downloads a diagnostics file
with counts only — no customer names, phones, or secrets.

ينزّل **تصدير حزمة الدعم (منقّحة)** في الإعدادات ملف تشخيص يحتوي على أعداد
فقط — دون أسماء عملاء أو أرقام هواتف أو أسرار.

---

*Screenshots/GIFs: capture `/setup`, the guided tour, `/products/import`,
`/settings/restore`, and `/intelligence` BI cards on a seeded store.*
