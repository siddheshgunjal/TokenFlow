-- GitHub Copilot usage, limits, and credit balance tracking.
-- Turns are parsed from VS Code-family chatSessions JSONL (Code, Code -
-- Insiders, VSCodium), ~/.copilot CLI/Desktop session state + SQLite stores,
-- and optional OpenTelemetry JSONL exports. Cursor is explicitly excluded.
-- Turns are retained permanently even after source files are archived.

CREATE TABLE IF NOT EXISTS copilot_turns (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    dedup_key           TEXT    NOT NULL UNIQUE,
    source_kind         TEXT    NOT NULL, -- 'vscode' | 'vscode-insiders' | 'vscodium' | 'cli-state' | 'cli-store' | 'desktop' | 'otel'
    session_id          TEXT    NOT NULL,
    project_key         TEXT    NOT NULL,
    project_path        TEXT,
    project_label       TEXT,
    model               TEXT    NOT NULL,
    created_at          INTEGER NOT NULL,
    created_at_ms       INTEGER NOT NULL DEFAULT 0, -- used for ±20 ms cross-source deduplication
    input_tokens        INTEGER NOT NULL DEFAULT 0, -- disjoint uncached new input
    output_tokens       INTEGER NOT NULL DEFAULT 0, -- includes reasoning_tokens where reported
    cache_read_tokens   INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens  INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens    INTEGER NOT NULL DEFAULT 0, -- informational subset of output_tokens
    duration_ms         INTEGER,
    cost_usd            REAL    NOT NULL DEFAULT 0,
    premium_multiplier  REAL, -- e.g. usage.cost (0.33, 1.0, 3.0) when present in CLI logs
    priced              INTEGER NOT NULL DEFAULT 1,
    pricing_version     INTEGER NOT NULL DEFAULT 1,
    source_path         TEXT,
    inserted_at         INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_copilot_turns_created_at
    ON copilot_turns (created_at);
CREATE INDEX IF NOT EXISTS idx_copilot_turns_project
    ON copilot_turns (project_key, created_at);
CREATE INDEX IF NOT EXISTS idx_copilot_turns_session
    ON copilot_turns (session_id, created_at);
CREATE INDEX IF NOT EXISTS idx_copilot_turns_model
    ON copilot_turns (model, created_at);
CREATE INDEX IF NOT EXISTS idx_copilot_turns_session_ms
    ON copilot_turns (session_id, created_at_ms);

CREATE TABLE IF NOT EXISTS copilot_file_state (
    path             TEXT PRIMARY KEY,
    source_kind      TEXT    NOT NULL,
    size             INTEGER NOT NULL DEFAULT 0,
    mtime            INTEGER NOT NULL DEFAULT 0,
    offset           INTEGER NOT NULL DEFAULT 0,
    state_json       TEXT, -- VS Code kind 0/1/2 session reconstruction or Desktop cumulative watermarks
    last_scanned_at  INTEGER NOT NULL DEFAULT 0,
    parse_errors     INTEGER NOT NULL DEFAULT 0,
    missing_since    INTEGER
);

CREATE TABLE IF NOT EXISTS copilot_limit_windows (
    window_id     TEXT PRIMARY KEY,
    window_kind   TEXT NOT NULL,
    label         TEXT NOT NULL,
    sort_order    INTEGER NOT NULL DEFAULT 0,
    window_secs   INTEGER NOT NULL,
    used_percent  REAL NOT NULL,
    entitlement   INTEGER,
    remaining     INTEGER,
    unlimited     INTEGER NOT NULL DEFAULT 0,
    resets_at     INTEGER,
    source        TEXT NOT NULL,
    status        TEXT NOT NULL,
    sampled_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS copilot_limits_samples (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    window_id     TEXT NOT NULL,
    window_kind   TEXT NOT NULL,
    window_secs   INTEGER NOT NULL,
    used_percent  REAL NOT NULL,
    resets_at     INTEGER,
    source        TEXT NOT NULL,
    status        TEXT NOT NULL,
    sampled_at    INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_copilot_limits_samples_sampled_at
    ON copilot_limits_samples (sampled_at);

CREATE TABLE IF NOT EXISTS copilot_limits_state (
    id                  INTEGER PRIMARY KEY CHECK (id = 1),
    plan_label          TEXT,
    account_login       TEXT,
    enterprise_host     TEXT,
    token_based_billing INTEGER NOT NULL DEFAULT 0,
    credential_source   TEXT,
    reset_date          INTEGER,
    last_success_at     INTEGER,
    last_error          TEXT,
    last_error_at       INTEGER
);

CREATE TABLE IF NOT EXISTS copilot_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    last_scan_at    INTEGER,
    last_success_at INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER,
    files_seen      INTEGER NOT NULL DEFAULT 0,
    files_pending   INTEGER NOT NULL DEFAULT 0,
    indexing        INTEGER NOT NULL DEFAULT 0
);

-- Credit balance history for the shared BalanceChart (mirrors
-- deepseek_balances + deepseek_sync). USD amounts are stored as formatted
-- decimal strings to preserve exact billing-API values.
CREATE TABLE IF NOT EXISTS copilot_credit_balances (
    id                    INTEGER PRIMARY KEY AUTOINCREMENT,
    is_available          INTEGER NOT NULL DEFAULT 1,
    source                TEXT    NOT NULL, -- 'billing_api' (PAT) | 'quota_estimate' (Sign-in fallback)
    scope                 TEXT    NOT NULL, -- 'personal' | 'org:<org_name>'
    currency              TEXT    NOT NULL DEFAULT 'USD',
    remaining_balance     TEXT    NOT NULL,
    gross_used_usd        TEXT    NOT NULL,
    included_discount_usd TEXT    NOT NULL,
    net_overage_usd       TEXT    NOT NULL,
    gross_ai_credits      REAL,
    monthly_budget_usd    TEXT,
    period_key            TEXT    NOT NULL, -- YYYY-MM billing period
    sample_at             INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_copilot_credit_balances_sample_at
    ON copilot_credit_balances (sample_at);
CREATE INDEX IF NOT EXISTS idx_copilot_credit_balances_period
    ON copilot_credit_balances (period_key, sample_at);

CREATE TABLE IF NOT EXISTS copilot_billing_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    last_success_at INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER,
    detected_sku    TEXT -- 'ai_credits' | 'premium_requests' | 'mixed'
);
