'use client';

import { useEffect, useState } from 'react';
import { useTranslations } from 'use-intl';
import toast from 'react-hot-toast';
import { PhoneCall, Send, Utensils, Users, Timer } from 'lucide-react';
import api from '@/lib/api';
import { Button } from '@/components/ui/button';
import { ElapsedClockProvider, useElapsedClockNow } from '@/components/kds/ElapsedTime';
import { useVisibilityPolling } from '@/hooks/useVisibilityPolling';

type TabKey = 'dispatch' | 'fine_dining' | 'tip_pool' | 'drive_thru';

interface DriveThruTicket {
  id: string;
  lane: number;
  order_number: string;
  car_label: string;
  started_at_ms: number;
  sla_target_sec: number;
}

function DriveThruTicketCard({
  ticket,
  onComplete,
}: {
  ticket: DriveThruTicket;
  onComplete: (id: string) => void;
}) {
  const t = useTranslations('callCenter');
  const tCommon = useTranslations('common');
  const sharedNowMs = useElapsedClockNow();
  const [fallbackNowMs, setFallbackNowMs] = useState(() => Date.now());

  useVisibilityPolling(() => {
    setFallbackNowMs(Date.now());
  }, {
    intervalMs: 1000,
    enabled: sharedNowMs === null,
  });

  const nowMs = sharedNowMs ?? fallbackNowMs;
  const elapsedSec = Math.max(0, Math.floor((nowMs - ticket.started_at_ms) / 1000));
  const slaColor = elapsedSec >= ticket.sla_target_sec
    ? 'border-red-500 text-red-500'
    : elapsedSec >= ticket.sla_target_sec * 0.75
      ? 'border-amber-500 text-amber-500'
      : 'border-emerald-500 text-emerald-500';

  return (
    <div className={`rounded-xl border-2 p-4 flex items-center justify-between ${slaColor}`}>
      <div>
        <div className="text-xs font-bold uppercase">{t('laneOrderLabel', { lane: ticket.lane, order: ticket.order_number })}</div>
        <div className="text-sm font-semibold text-foreground">{ticket.car_label}</div>
      </div>
      <div className="flex items-center gap-3">
        <span className="font-mono text-2xl font-black">{t('elapsedSec', { sec: elapsedSec })}</span>
        <Button size="sm" variant="outline" onClick={() => onComplete(ticket.id)}>{tCommon('done')}</Button>
      </div>
    </div>
  );
}

export default function CallCenterAndHospitalityPage() {
  const t = useTranslations('callCenter');
  const [tab, setTab] = useState<TabKey>('dispatch');

  // Call Center Dispatch
  const [phone, setPhone] = useState('');
  const [customerName, setCustomerName] = useState('');
  const [address, setAddress] = useState('');
  const [branchId, setBranchId] = useState('branch-main');
  const [linkChannel, setLinkChannel] = useState<'whatsapp' | 'sms'>('whatsapp');
  const [total, setTotal] = useState('150');
  const [lastPaymentLink, setLastPaymentLink] = useState<string | null>(null);

  // Fine Dining Seat Coursing
  const [tableId, setTableId] = useState('T1');
  const [seatNo, setSeatNo] = useState('1');
  const [course, setCourse] = useState<'drinks' | 'appetizer' | 'main' | 'dessert'>('appetizer');
  const [itemName, setItemName] = useState('');
  const [courses, setCourses] = useState<Array<{ id: string; table_id: string; seat_number: number; course: string; item_name: string; status: string }>>([]);

  // Tip Pooling
  const [poolTotal, setPoolTotal] = useState('1200');
  const [payouts, setPayouts] = useState<Array<{ name: string; role: string; share_pct: number; payout: number }>>([]);

  // Drive-Thru SLA
  const [lane, setLane] = useState(1);
  const [carLabel, setCarLabel] = useState('');
  const [tickets, setTickets] = useState<DriveThruTicket[]>([]);

  const loadDriveThru = async () => {
    try {
      const { data } = await api.get('/hospitality/drive-thru/lanes');
      setTickets(data.tickets || []);
    } catch {}
  };

  const loadCourses = async () => {
    try {
      const { data } = await api.get('/hospitality/fine-dining/seat-course', { params: { table_id: tableId } });
      setCourses(data.courses || []);
    } catch {}
  };

  useEffect(() => {
    let active = true;
    if (tab === 'drive_thru') {
      api
        .get('/hospitality/drive-thru/lanes')
        .then(({ data }) => {
          if (active) setTickets(data.tickets || []);
        })
        .catch(() => {});
    }
    if (tab === 'fine_dining') {
      api
        .get('/hospitality/fine-dining/seat-course', { params: { table_id: tableId } })
        .then(({ data }) => {
          if (active) setCourses(data.courses || []);
        })
        .catch(() => {});
    }
    return () => {
      active = false;
    };
  }, [tab, tableId]);

  const handleDispatch = async () => {
    if (!phone.trim()) {
      toast.error(t('toastPhoneRequired'));
      return;
    }
    try {
      const { data } = await api.post('/hospitality/call-center/dispatch', {
        customer_phone: phone.trim(),
        customer_name: customerName.trim() || 'Guest',
        delivery_address: address.trim(),
        branch_id: branchId,
        link_channel: linkChannel,
        total: Number(total) || 100,
      });
      setLastPaymentLink(data.payment_link);
      toast.success(t('toastDispatched', { order: String(data.order_number ?? ''), branch: branchId }));
    } catch {
      toast.error(t('toastDispatchFailed'));
    }
  };

  const handleAddSeatCourse = async () => {
    if (!itemName.trim()) return;
    try {
      await api.post('/hospitality/fine-dining/seat-course', {
        table_id: tableId,
        seat_number: Number(seatNo) || 1,
        course,
        item_name: itemName.trim(),
      });
      setItemName('');
      await loadCourses();
    } catch {
      toast.error(t('toastSeatCourseFailed'));
    }
  };

  const handleFireCourse = async () => {
    try {
      const { data } = await api.post('/hospitality/fine-dining/fire-course', { table_id: tableId, course });
      toast.success(t('toastFiredCount', { count: Number(data.fired_count ?? 0) }));
      await loadCourses();
    } catch {}
  };

  const handleDistributeTips = async () => {
    try {
      const { data } = await api.post('/hospitality/tip-pool/distribute', {
        total_tips: Number(poolTotal) || 0,
        participants: [
          { user_id: 'srv-1', name: 'Server A', role: 'server', hours: 8, weight: 1.5 },
          { user_id: 'run-1', name: 'Runner B', role: 'runner', hours: 8, weight: 1.0 },
          { user_id: 'bar-1', name: 'Barista C', role: 'barista', hours: 6, weight: 1.2 },
        ],
      });
      setPayouts(data.payouts || []);
    } catch {}
  };

  const handleAddDriveThru = async () => {
    try {
      await api.post('/hospitality/drive-thru/lanes', {
        lane,
        car_label: carLabel.trim() || undefined,
        sla_target_sec: 120,
      });
      setCarLabel('');
      await loadDriveThru();
    } catch {}
  };

  const handleCompleteDriveThru = async (id: string) => {
    try {
      await api.post(`/hospitality/drive-thru/lanes/${id}/complete`);
      await loadDriveThru();
    } catch {}
  };

  const courseLabels: Record<'drinks' | 'appetizer' | 'main' | 'dessert', string> = {
    drinks: t('courseDrinks'),
    appetizer: t('courseAppetizer'),
    main: t('courseMain'),
    dessert: t('courseDessert'),
  };

  return (
    <div className="p-6 max-w-6xl mx-auto space-y-6">
      <header className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-2xl font-bold flex items-center gap-2">
            <PhoneCall className="h-6 w-6 text-brand" />
            {t('title')}
          </h1>
          <p className="text-sm text-muted-foreground">
            {t('subtitle')}
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          {([
            { id: 'dispatch', label: t('tabDispatch'), icon: Send },
            { id: 'fine_dining', label: t('tabSeatCoursing'), icon: Utensils },
            { id: 'tip_pool', label: t('tabTipPooling'), icon: Users },
            { id: 'drive_thru', label: t('tabDriveThru'), icon: Timer },
          ] as const).map((item) => (
            <Button
              key={item.id}
              size="sm"
              variant={tab === item.id ? 'default' : 'outline'}
              onClick={() => setTab(item.id)}
            >
              <item.icon className="h-4 w-4 me-1.5" />
              {item.label}
            </Button>
          ))}
        </div>
      </header>

      {tab === 'dispatch' && (
        <section className="rounded-xl border bg-card p-5 space-y-4">
          <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
            <input value={phone} onChange={(e) => setPhone(e.target.value)} placeholder={t('phonePlaceholder')} className="rounded-md border px-3 py-2 text-sm bg-background" />
            <input value={customerName} onChange={(e) => setCustomerName(e.target.value)} placeholder={t('namePlaceholder')} className="rounded-md border px-3 py-2 text-sm bg-background" />
            <input value={total} onChange={(e) => setTotal(e.target.value)} placeholder={t('totalPlaceholder')} className="rounded-md border px-3 py-2 text-sm bg-background" />
          </div>
          <input value={address} onChange={(e) => setAddress(e.target.value)} placeholder={t('addressPlaceholder')} className="w-full rounded-md border px-3 py-2 text-sm bg-background" />
          <div className="flex flex-wrap items-center gap-2">
            {['branch-main', 'branch-zamalek', 'branch-new-cairo'].map((b) => (
              <Button key={b} size="sm" variant={branchId === b ? 'default' : 'outline'} onClick={() => setBranchId(b)}>
                {b}
              </Button>
            ))}
            <div className="ms-auto flex gap-2">
              <Button size="sm" variant={linkChannel === 'whatsapp' ? 'default' : 'outline'} onClick={() => setLinkChannel('whatsapp')}>{t('whatsappLinkBtn')}</Button>
              <Button size="sm" variant={linkChannel === 'sms' ? 'default' : 'outline'} onClick={() => setLinkChannel('sms')}>{t('smsLinkBtn')}</Button>
              <Button size="sm" onClick={handleDispatch}>{t('dispatchBtn')}</Button>
            </div>
          </div>
          {lastPaymentLink && (
            <div className="rounded-lg bg-emerald-500/10 border border-emerald-500/30 p-3 text-xs font-mono text-emerald-700 dark:text-emerald-300">
              {t('paymentLinkBanner', { channel: linkChannel.toUpperCase(), link: lastPaymentLink })}
            </div>
          )}
        </section>
      )}

      {tab === 'fine_dining' && (
        <section className="rounded-xl border bg-card p-5 space-y-4">
          <div className="flex flex-wrap gap-2">
            <input value={tableId} onChange={(e) => setTableId(e.target.value)} placeholder={t('tablePlaceholder')} className="w-24 rounded-md border px-3 py-2 text-sm bg-background" />
            <input value={seatNo} onChange={(e) => setSeatNo(e.target.value)} placeholder={t('seatPlaceholder')} className="w-24 rounded-md border px-3 py-2 text-sm bg-background" />
            <select value={course} onChange={(e) => setCourse(e.target.value as 'drinks' | 'appetizer' | 'main' | 'dessert')} className="rounded-md border px-3 py-2 text-sm bg-background">
              <option value="drinks">{t('courseDrinks')}</option>
              <option value="appetizer">{t('courseAppetizer')}</option>
              <option value="main">{t('courseMain')}</option>
              <option value="dessert">{t('courseDessert')}</option>
            </select>
            <input value={itemName} onChange={(e) => setItemName(e.target.value)} placeholder={t('dishPlaceholder')} className="flex-1 rounded-md border px-3 py-2 text-sm bg-background" />
            <Button size="sm" onClick={handleAddSeatCourse}>{t('addToSeatBtn')}</Button>
            <Button size="sm" variant="outline" onClick={handleFireCourse}>{t('fireCourseBtn')}</Button>
          </div>
          <div className="space-y-1.5 text-sm">
            {courses.map((c) => (
              <div key={c.id} className="flex items-center justify-between rounded-lg border px-3 py-2">
                <span>{t('seatNumber', { seat: c.seat_number })} · <strong>{courseLabels[c.course as keyof typeof courseLabels] ?? c.course}</strong> · {c.item_name}</span>
                <span className="text-xs font-mono uppercase">{c.status}</span>
              </div>
            ))}
          </div>
        </section>
      )}

      {tab === 'tip_pool' && (
        <section className="rounded-xl border bg-card p-5 space-y-4">
          <div className="flex items-center gap-3">
            <input value={poolTotal} onChange={(e) => setPoolTotal(e.target.value)} placeholder={t('tipPoolPlaceholder')} className="w-40 rounded-md border px-3 py-2 text-sm bg-background" />
            <Button size="sm" onClick={handleDistributeTips}>{t('calcTipPoolBtn')}</Button>
          </div>
          <div className="space-y-1.5 text-sm">
            {payouts.map((p, idx) => (
              <div key={idx} className="flex items-center justify-between rounded-lg border px-3 py-2">
                <span>{p.name} ({p.role})</span>
                <span className="font-mono">{p.share_pct}% · {p.payout.toFixed(2)}</span>
              </div>
            ))}
          </div>
        </section>
      )}

      {tab === 'drive_thru' && (
        <section className="rounded-xl border bg-card p-5 space-y-4">
          <div className="flex flex-wrap items-center gap-2">
            {[1, 2].map((l) => (
              <Button key={l} size="sm" variant={lane === l ? 'default' : 'outline'} onClick={() => setLane(l)}>
                {t('laneBtn', { lane: l })}
              </Button>
            ))}
            <input value={carLabel} onChange={(e) => setCarLabel(e.target.value)} placeholder={t('vehiclePlatePlaceholder')} className="rounded-md border px-3 py-2 text-sm bg-background" />
            <Button size="sm" onClick={handleAddDriveThru}>{t('startSlaBtn')}</Button>
          </div>
          <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
            {tickets.length > 0 && (
              <ElapsedClockProvider>
                {tickets.map((tk) => (
                  <DriveThruTicketCard key={tk.id} ticket={tk} onComplete={handleCompleteDriveThru} />
                ))}
              </ElapsedClockProvider>
            )}
          </div>
        </section>
      )}
    </div>
  );
}
