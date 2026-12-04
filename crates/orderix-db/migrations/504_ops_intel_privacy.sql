CREATE TABLE IF NOT EXISTS print_jobs (
    job_id          INTEGER PRIMARY KEY AUTOINCREMENT,
    printer_id      TEXT NOT NULL,
    job_type        TEXT NOT NULL,
    payload_bytes   BLOB NOT NULL,
    status          TEXT NOT NULL DEFAULT 'QUEUED',
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_retry_ms   INTEGER NOT NULL,
    last_error      TEXT,
    created_at_ms   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS device_registry (
    device_id       TEXT PRIMARY KEY,
    device_name     TEXT NOT NULL,
    role_scope      TEXT NOT NULL,
    token_hash      TEXT NOT NULL UNIQUE,
    revoked_at_ms   INTEGER,
    last_seen_ms    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS emergency_access_log (
    breakglass_id   INTEGER PRIMARY KEY AUTOINCREMENT,
    actor_id        TEXT NOT NULL,
    reason          TEXT NOT NULL,
    granted_at_ms   INTEGER NOT NULL,
    expires_at_ms   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS pdpl_consent_ledger (
    consent_id      INTEGER PRIMARY KEY AUTOINCREMENT,
    subject_type    TEXT NOT NULL,
    subject_id      TEXT NOT NULL,
    scope           TEXT NOT NULL,
    granted         INTEGER NOT NULL,
    retention_days  INTEGER NOT NULL DEFAULT 30,
    recorded_at_ms  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS cctv_event_links (
    link_id         INTEGER PRIMARY KEY AUTOINCREMENT,
    camera_id       TEXT NOT NULL,
    event_kind      TEXT NOT NULL,
    pos_entity_type TEXT,
    pos_entity_id   TEXT,
    clip_start_ms   INTEGER NOT NULL,
    clip_end_ms     INTEGER NOT NULL,
    rtsp_bookmark   TEXT NOT NULL,
    purge_after_ms  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS employee_kpis_okrs (
    metric_id       INTEGER PRIMARY KEY AUTOINCREMENT,
    employee_id     TEXT NOT NULL,
    period_key      TEXT NOT NULL,
    orders_count    INTEGER NOT NULL DEFAULT 0,
    avg_prep_sec    INTEGER NOT NULL DEFAULT 0,
    void_bps        INTEGER NOT NULL DEFAULT 0,
    waste_bps       INTEGER NOT NULL DEFAULT 0,
    sop_done_bps    INTEGER NOT NULL DEFAULT 0,
    lms_score_bps   INTEGER NOT NULL DEFAULT 0,
    active_min      INTEGER NOT NULL DEFAULT 0,
    idle_min        INTEGER NOT NULL DEFAULT 0,
    UNIQUE(employee_id, period_key)
);

CREATE TABLE IF NOT EXISTS ba_value_streams (
    stream_id       INTEGER PRIMARY KEY AUTOINCREMENT,
    branch_id       TEXT NOT NULL,
    stream_name     TEXT NOT NULL,
    hour_bucket     TEXT NOT NULL,
    p50_sec         INTEGER NOT NULL,
    p95_sec         INTEGER NOT NULL,
    bottleneck_node TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS ba_capability_scores (
    score_id        INTEGER PRIMARY KEY AUTOINCREMENT,
    branch_id       TEXT NOT NULL,
    capability      TEXT NOT NULL,
    health_score    INTEGER NOT NULL CHECK (health_score BETWEEN 0 AND 100),
    top_leak_minor  INTEGER NOT NULL,
    computed_at_ms  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ba_data_readiness (
    sku_id          TEXT PRIMARY KEY,
    has_bom         INTEGER NOT NULL,
    has_unit_cost   INTEGER NOT NULL,
    history_days    INTEGER NOT NULL,
    solver_eligible INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS or_recommendations (
    rec_id          INTEGER PRIMARY KEY AUTOINCREMENT,
    solver_name     TEXT NOT NULL,
    branch_id       TEXT NOT NULL,
    summary_en      TEXT NOT NULL,
    summary_ar      TEXT NOT NULL,
    projected_impact_minor INTEGER NOT NULL,
    confidence_bps  INTEGER NOT NULL,
    action_json     TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS di_policies (
    policy_id       TEXT PRIMARY KEY,
    dmn_version     TEXT NOT NULL DEFAULT '1.5',
    tier            TEXT NOT NULL,
    rules_json      TEXT NOT NULL,
    enabled         INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS di_decision_ledger (
    decision_id     INTEGER PRIMARY KEY AUTOINCREMENT,
    rec_id          INTEGER NOT NULL REFERENCES or_recommendations(rec_id),
    policy_id       TEXT NOT NULL REFERENCES di_policies(policy_id),
    execution_tier  TEXT NOT NULL,
    owner_action    TEXT NOT NULL,
    actor_id        TEXT NOT NULL,
    projected_minor INTEGER NOT NULL,
    realized_7d_minor  INTEGER,
    realized_30d_minor INTEGER,
    decided_at_ms   INTEGER NOT NULL
);
