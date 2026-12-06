import { Router, Request, Response } from 'express';
import { randomUUID } from 'crypto';
import { getDatabase, now } from '../db';
import { requirePermission } from '../services/authorization';

const router = Router();

interface DriveThruTicket {
  id: string;
  lane: number;
  order_number: string;
  car_label: string;
  started_at_ms: number;
  sla_target_sec: number;
  status: 'active' | 'completed';
}

const driveThruTickets: DriveThruTicket[] = [];
const seatCourses: Array<{
  id: string;
  table_id: string;
  seat_number: number;
  course: 'drinks' | 'appetizer' | 'main' | 'dessert';
  item_name: string;
  status: 'held' | 'fired' | 'served';
  created_at: string;
}> = [];

// 1-click Call Center dispatch with branch routing & WhatsApp/SMS payment link
router.post('/call-center/dispatch', requirePermission('orders.create'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const customerPhone = String(req.body?.customer_phone || '').trim();
    const customerName = String(req.body?.customer_name || 'Guest').trim();
    const branchId = String(req.body?.branch_id || 'branch-main').trim();
    const address = String(req.body?.delivery_address || '').trim();
    const channel = String(req.body?.link_channel || 'whatsapp').toLowerCase();
    const amount = Number(req.body?.total || 0);

    if (!customerPhone) return res.status(400).json({ error: 'customer_phone is required' });
    if (amount <= 0) return res.status(400).json({ error: 'total must be greater than zero' });

    const orderNumber = `CC-${String(Date.now()).slice(-4)}`;
    const timestamp = now();
    const info = db.prepare(`
      INSERT INTO orders (order_number, type, status, subtotal, total, notes, created_at, updated_at)
      VALUES (?, 'delivery', 'pending', ?, ?, ?, ?, ?)
    `).run(
      orderNumber,
      amount,
      amount,
      `CallCenter [${branchId}] ${customerName} (${customerPhone}) ${address}`.trim(),
      timestamp,
      timestamp,
    );

    const paymentToken = randomUUID().slice(0, 8);
    const paymentLink = `https://pay.orderix.local/cc/${orderNumber}?tok=${paymentToken}&branch=${encodeURIComponent(branchId)}`;
    const dispatchChannel = channel === 'sms' ? 'SMS' : 'WHATSAPP';

    res.status(201).json({
      success: true,
      order_id: info.lastInsertRowid,
      order_number: orderNumber,
      branch_id: branchId,
      dispatch_channel: dispatchChannel,
      payment_link: paymentLink,
    });
  } catch (error: any) {
    res.status(500).json({ error: error.message || 'Failed to dispatch call center order' });
  }
});

// Fine-dining seat-level ordering & coursing
router.get('/fine-dining/seat-course', requirePermission('orders.read'), (req: Request, res: Response) => {
  const tableId = String(req.query.table_id || '').trim();
  const list = tableId ? seatCourses.filter((s) => s.table_id === tableId) : seatCourses;
  res.json({ courses: list });
});

router.post('/fine-dining/seat-course', requirePermission('orders.create'), (req: Request, res: Response) => {
  const tableId = String(req.body?.table_id || 'T1').trim();
  const seatNumber = Math.max(1, Number(req.body?.seat_number || 1));
  const course = (['drinks', 'appetizer', 'main', 'dessert'].includes(String(req.body?.course))
    ? String(req.body.course)
    : 'main') as 'drinks' | 'appetizer' | 'main' | 'dessert';
  const itemName = String(req.body?.item_name || '').trim();
  const fireNow = Boolean(req.body?.fire_now);
  if (!itemName) return res.status(400).json({ error: 'item_name is required' });

  const entry = {
    id: randomUUID(),
    table_id: tableId,
    seat_number: seatNumber,
    course,
    item_name: itemName,
    status: (fireNow ? 'fired' : 'held') as 'held' | 'fired' | 'served',
    created_at: now(),
  };
  seatCourses.push(entry);
  res.status(201).json({ success: true, entry });
});

router.post('/fine-dining/fire-course', requirePermission('orders.status.update'), (req: Request, res: Response) => {
  const tableId = String(req.body?.table_id || '').trim();
  const course = String(req.body?.course || '').trim();
  let updated = 0;
  for (const item of seatCourses) {
    if ((!tableId || item.table_id === tableId) && (!course || item.course === course) && item.status === 'held') {
      item.status = 'fired';
      updated++;
    }
  }
  res.json({ success: true, fired_count: updated });
});

// Automated tip-pooling distribution
router.post('/tip-pool/distribute', requirePermission('reports.view'), (req: Request, res: Response) => {
  const totalTips = Number(req.body?.total_tips || 0);
  const participants = Array.isArray(req.body?.participants) ? req.body.participants : [];
  if (totalTips < 0 || participants.length === 0) {
    return res.status(400).json({ error: 'total_tips >= 0 and non-empty participants required' });
  }
  const weighted = participants.map((p: any) => {
    const hours = Math.max(0.1, Number(p.hours || 8));
    const weight = Math.max(0.1, Number(p.weight || 1));
    return {
      user_id: String(p.user_id || p.name || 'staff'),
      name: String(p.name || 'Staff'),
      role: String(p.role || 'server'),
      score: hours * weight,
    };
  });
  const totalScore = weighted.reduce((sum: number, p: { score: number }) => sum + p.score, 0);
  const payouts = weighted.map((p: { user_id: string; name: string; role: string; score: number }) => ({
    user_id: p.user_id,
    name: p.name,
    role: p.role,
    share_pct: Number(((p.score / totalScore) * 100).toFixed(2)),
    payout: Number(((totalTips * p.score) / totalScore).toFixed(2)),
  }));
  res.json({ success: true, total_tips: totalTips, payouts });
});

// Multi-lane QSR Drive-Thru SLA timers
router.get('/drive-thru/lanes', requirePermission('orders.read'), (_req: Request, res: Response) => {
  res.json({ tickets: driveThruTickets.filter((t) => t.status === 'active') });
});

router.post('/drive-thru/lanes', requirePermission('orders.create'), (req: Request, res: Response) => {
  const lane = Math.max(1, Math.min(4, Number(req.body?.lane || 1)));
  const carLabel = String(req.body?.car_label || `Car-${driveThruTickets.length + 1}`).trim();
  const slaTargetSec = Math.max(30, Number(req.body?.sla_target_sec || 120));
  const ticket: DriveThruTicket = {
    id: randomUUID(),
    lane,
    order_number: `DT-${lane}-${String(Date.now()).slice(-3)}`,
    car_label: carLabel,
    started_at_ms: Date.now(),
    sla_target_sec: slaTargetSec,
    status: 'active',
  };
  driveThruTickets.push(ticket);
  res.status(201).json({ success: true, ticket });
});

router.post('/drive-thru/lanes/:id/complete', requirePermission('orders.status.update'), (req: Request, res: Response) => {
  const found = driveThruTickets.find((t) => t.id === req.params.id);
  if (!found) return res.status(404).json({ error: 'Drive-thru ticket not found' });
  found.status = 'completed';
  res.json({ success: true, ticket: found });
});

export { router as hospitalityRoutes };
