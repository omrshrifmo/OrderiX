-- Append-only decision outcomes for 7d and 30d post-decision reconciliation
CREATE TABLE IF NOT EXISTS di_decision_outcomes (
    outcome_id INTEGER PRIMARY KEY AUTOINCREMENT,
    decision_id INTEGER NOT NULL REFERENCES di_decision_ledger(decision_id),
    horizon_days INTEGER NOT NULL CHECK (horizon_days IN (7, 30)),
    realized_minor INTEGER NOT NULL,
    counterfactual_minor INTEGER,
    recorded_at_ms INTEGER NOT NULL
);

CREATE TRIGGER IF NOT EXISTS trg_di_decision_outcomes_no_update
BEFORE UPDATE ON di_decision_outcomes BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;

CREATE TRIGGER IF NOT EXISTS trg_di_decision_outcomes_no_delete
BEFORE DELETE ON di_decision_outcomes BEGIN
    SELECT RAISE(ABORT, 'APPEND_ONLY_LEDGER');
END;

-- Read view joining di_decision_ledger with latest 7d and 30d outcomes
CREATE VIEW IF NOT EXISTS v_di_ledger_live AS
SELECT
    l.*,
    COALESCE(
        (SELECT o7.realized_minor FROM di_decision_outcomes o7
         WHERE o7.decision_id = l.decision_id AND o7.horizon_days = 7
         ORDER BY o7.recorded_at_ms DESC, o7.outcome_id DESC LIMIT 1),
        l.realized_7d_minor
    ) AS live_realized_7d_minor,
    COALESCE(
        (SELECT o30.realized_minor FROM di_decision_outcomes o30
         WHERE o30.decision_id = l.decision_id AND o30.horizon_days = 30
         ORDER BY o30.recorded_at_ms DESC, o30.outcome_id DESC LIMIT 1),
        l.realized_30d_minor
    ) AS live_realized_30d_minor
FROM di_decision_ledger l;
