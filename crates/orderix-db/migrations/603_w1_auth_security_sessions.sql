-- W1 Security & Auth Foundation: sessions, RBAC catalog/overrides/audit, Master PIN hash.

CREATE TABLE IF NOT EXISTS revoked_tokens (
    jti TEXT PRIMARY KEY,
    user_id TEXT,
    expires_at TEXT,
    expires_at_ms INTEGER,
    revoked_at TEXT DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_revoked_tokens_user
    ON revoked_tokens(user_id);

CREATE TABLE IF NOT EXISTS user_sessions (
    session_id TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    user_id TEXT NOT NULL,
    role TEXT NOT NULL,
    tenant_id INTEGER NOT NULL DEFAULT 1,
    expires_at_ms INTEGER NOT NULL,
    revoked_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_user_sessions_token_hash
    ON user_sessions(token_hash);

CREATE INDEX IF NOT EXISTS idx_user_sessions_user
    ON user_sessions(user_id);

CREATE TABLE IF NOT EXISTS authorization_roles (
    role TEXT PRIMARY KEY,
    permissions_json TEXT NOT NULL,
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS authorization_user_overrides (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    permission_id TEXT NOT NULL,
    effect TEXT NOT NULL CHECK (effect IN ('grant', 'deny')),
    reason TEXT,
    updated_by TEXT,
    updated_at TEXT DEFAULT (datetime('now')),
    UNIQUE(user_id, permission_id)
);

CREATE TABLE IF NOT EXISTS authorization_audit_logs (
    id TEXT PRIMARY KEY,
    actor_user_id TEXT,
    action TEXT NOT NULL,
    target_type TEXT,
    target_id TEXT,
    details_json TEXT,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_authz_audit_created
    ON authorization_audit_logs(created_at DESC);

CREATE TABLE IF NOT EXISTS master_pin_config (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    pin_hash TEXT NOT NULL,
    updated_at TEXT DEFAULT (datetime('now'))
);
