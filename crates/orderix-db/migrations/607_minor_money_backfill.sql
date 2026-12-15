-- 607: backfill integer minor-unit money columns for rows written by Rust
-- order/settle handlers before v6.3.2 (float columns populated, *_minor = 0).
-- Guarded: only rows where the minor column is still 0 while the float is
-- non-zero are touched, so TS-written rows (already backfilled) are unchanged.
-- Also fixes bills.subtotal (never written by Rust settle) and orders.settled_at.

UPDATE orders
   SET subtotal_minor = CAST(ROUND(COALESCE(subtotal, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(subtotal_minor, 0) = 0 AND COALESCE(subtotal, 0.0) != 0.0;

UPDATE orders
   SET discount_amount_minor = CAST(ROUND(COALESCE(discount_amount, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(discount_amount_minor, 0) = 0 AND COALESCE(discount_amount, 0.0) != 0.0;

UPDATE orders
   SET tax_amount_minor = CAST(ROUND(COALESCE(tax_amount, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(tax_amount_minor, 0) = 0 AND COALESCE(tax_amount, 0.0) != 0.0;

UPDATE orders
   SET total_minor = CAST(ROUND(COALESCE(total, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(total_minor, 0) = 0 AND COALESCE(total, 0.0) != 0.0;

UPDATE order_items
   SET unit_price_minor = CAST(ROUND(COALESCE(unit_price, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(unit_price_minor, 0) = 0 AND COALESCE(unit_price, 0.0) != 0.0;

UPDATE order_items
   SET subtotal_minor = CAST(ROUND(COALESCE(subtotal, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(subtotal_minor, 0) = 0 AND COALESCE(subtotal, 0.0) != 0.0;

UPDATE order_items
   SET discount_amount_minor = CAST(ROUND(COALESCE(discount_amount, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(discount_amount_minor, 0) = 0 AND COALESCE(discount_amount, 0.0) != 0.0;

UPDATE order_items
   SET tax_amount_minor = CAST(ROUND(COALESCE(tax_amount, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(tax_amount_minor, 0) = 0 AND COALESCE(tax_amount, 0.0) != 0.0;

UPDATE order_items
   SET total_minor = CAST(ROUND(COALESCE(total, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(total_minor, 0) = 0 AND COALESCE(total, 0.0) != 0.0;

UPDATE bills
   SET subtotal_minor = CAST(ROUND(COALESCE(subtotal, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(subtotal_minor, 0) = 0 AND COALESCE(subtotal, 0.0) != 0.0;

UPDATE bills
   SET total_minor = CAST(ROUND(COALESCE(total, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(total_minor, 0) = 0 AND COALESCE(total, 0.0) != 0.0;

UPDATE bills
   SET paid_amount_minor = CAST(ROUND(COALESCE(paid_amount, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(paid_amount_minor, 0) = 0 AND COALESCE(paid_amount, 0.0) != 0.0;

UPDATE bills
   SET tendered_amount_minor = CAST(ROUND(COALESCE(tendered_amount, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(tendered_amount_minor, 0) = 0 AND COALESCE(tendered_amount, 0.0) != 0.0;

UPDATE bills
   SET balance_minor = CAST(ROUND(COALESCE(balance, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(balance_minor, 0) = 0 AND COALESCE(balance, 0.0) != 0.0;

-- bills.subtotal was never written by the Rust settle handler; recover it
-- from the parent order (authoritative float), then derive its minor column.
UPDATE bills
   SET subtotal = (SELECT COALESCE(o.subtotal, 0.0) FROM orders o WHERE o.id = bills.order_id)
 WHERE COALESCE(subtotal, 0.0) = 0.0
   AND EXISTS (SELECT 1 FROM orders o WHERE o.id = bills.order_id AND COALESCE(o.subtotal, 0.0) != 0.0);

UPDATE bills
   SET subtotal_minor = CAST(ROUND(COALESCE(subtotal, 0.0) * 100.0) AS INTEGER)
 WHERE COALESCE(subtotal_minor, 0) = 0 AND COALESCE(subtotal, 0.0) != 0.0;

-- Cash tenders recorded by Rust settle left cash_received at 0.
UPDATE bills
   SET cash_received = paid_amount
 WHERE COALESCE(cash_received, 0.0) = 0.0
   AND COALESCE(payment_method, '') = 'cash'
   AND COALESCE(paid_amount, 0.0) != 0.0;

-- orders.settled_at was never stamped by Rust settle; recover from the bill.
UPDATE orders
   SET settled_at = (
       SELECT b.paid_at FROM bills b
        WHERE b.order_id = orders.id AND b.paid_at IS NOT NULL
        ORDER BY b.paid_at ASC LIMIT 1
   )
 WHERE settled_at IS NULL
   AND status = 'completed'
   AND EXISTS (
       SELECT 1 FROM bills b WHERE b.order_id = orders.id AND b.paid_at IS NOT NULL
   );
