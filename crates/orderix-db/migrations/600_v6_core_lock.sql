-- Module migrations registry for ix-abi v1 (.orxmod / WASM plugins)
CREATE TABLE IF NOT EXISTS module_migrations (
    module_id       TEXT NOT NULL,
    version         INTEGER NOT NULL,
    checksum_md5    TEXT NOT NULL,
    applied_at      INTEGER NOT NULL,
    PRIMARY KEY (module_id, version)
);

-- Append-only enforcement triggers across financial, stock, fiscal, and decision ledgers
CREATE TRIGGER IF NOT EXISTS trg_payments_no_update
BEFORE UPDATE ON payments BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;
CREATE TRIGGER IF NOT EXISTS trg_payments_no_delete
BEFORE DELETE ON payments BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;

CREATE TRIGGER IF NOT EXISTS trg_payment_reversals_no_update
BEFORE UPDATE ON payment_reversals BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;
CREATE TRIGGER IF NOT EXISTS trg_payment_reversals_no_delete
BEFORE DELETE ON payment_reversals BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;

CREATE TRIGGER IF NOT EXISTS trg_inventory_ledger_no_update
BEFORE UPDATE ON inventory_ledger BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;
CREATE TRIGGER IF NOT EXISTS trg_inventory_ledger_no_delete
BEFORE DELETE ON inventory_ledger BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;

CREATE TRIGGER IF NOT EXISTS trg_journal_entries_no_update
BEFORE UPDATE ON journal_entries BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;
CREATE TRIGGER IF NOT EXISTS trg_journal_entries_no_delete
BEFORE DELETE ON journal_entries BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;

CREATE TRIGGER IF NOT EXISTS trg_journal_lines_no_update
BEFORE UPDATE ON journal_lines BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;
CREATE TRIGGER IF NOT EXISTS trg_journal_lines_no_delete
BEFORE DELETE ON journal_lines BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;

CREATE TRIGGER IF NOT EXISTS trg_fiscal_documents_no_update
BEFORE UPDATE ON fiscal_documents BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;
CREATE TRIGGER IF NOT EXISTS trg_fiscal_documents_no_delete
BEFORE DELETE ON fiscal_documents BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;

CREATE TRIGGER IF NOT EXISTS trg_di_decision_ledger_no_update
BEFORE UPDATE ON di_decision_ledger BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;
CREATE TRIGGER IF NOT EXISTS trg_di_decision_ledger_no_delete
BEFORE DELETE ON di_decision_ledger BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;

-- Read-only ix-abi v1 views
CREATE VIEW IF NOT EXISTS v_shift_closures AS
SELECT id, business_date, scope, closure_type, shift_id, expected_cash, actual_cash, deficit_amount, surplus_amount, total_sales, total_tax, total_refunds
FROM cash_closures;
