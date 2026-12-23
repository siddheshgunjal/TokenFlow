-- OpenCode usage, Go quota limits, and Zen pay-as-you-go credit balance.
-- Turns are parsed read-only from the shared OpenCode CLI/Desktop SQLite store
-- (~/.local/share/opencode/opencode.db): OpenCode 2.x session_v2/session_message
-- with a legacy 1.x session/message fallback. Claude Code / Claude Agent turns
-- are excluded at parse time because the Claude CLI records its own usage under
-- ~/.claude/projects, which TokenFlow's Claude tab already tracks.
-- Turns are retained permanently even after source files are archived.

CREATE TABLE IF NOT EXISTS opencode_turns (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    dedup_key           TEXT    NOT NULL UNIQUE, -- 'opencode:<session_id>:<message_id>'
    source_kind         TEXT    NOT NULL, -- 'v2' | 'v1'
    provider_id         TEXT    NOT NULL DEFAULT '', -- underlying provider (opencode, opencode-go, anthropic, ...)
    session_id          TEXT    NOT NULL,
    project_key         TEXT    NOT NULL,
    project_path        TEXT,
    project_label       TEXT,
    model               TEXT    NOT NULL,
    created_at          INTEGER NOT NULL,
    created_at_ms       INTEGER NOT NULL DEFAULT 0,
    input_tokens        INTEGER NOT NULL DEFAULT 0, -- disjoint uncached new input
    output_tokens       INTEGER NOT NULL DEFAULT 0, -- includes reasoning_tokens where reported
    cache_read_tokens   INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens  INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens    INTEGER NOT NULL DEFAULT 0, -- informational subset of output_tokens
    cost_usd            REAL    NOT NULL DEFAULT 0,
    priced              INTEGER NOT NULL DEFAULT 1,
    pricing_version     INTEGER NOT NULL DEFAULT 1,
    source_path         TEXT,
    inserted_at         INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_opencode_turns_created_at
    ON opencode_turns (created_at);
CREATE INDEX IF NOT EXISTS idx_opencode_turns_project
    ON opencode_turns (project_key, created_at);
CREATE INDEX IF NOT EXISTS idx_opencode_turns_session
    ON opencode_turns (session_id, created_at);
CREATE INDEX IF NOT EXISTS idx_opencode_turns_model
    ON opencode_turns (model, created_at);

-- Incremental watermark for the shared opencode.db: (size, mtime, wal_size,
-- wal_mtime) detect file changes; last_seq is the highest session_message.seq
-- already ingested; last_created_ms guards against clock-skewed inserts.
CREATE TABLE IF NOT EXISTS opencode_file_state (
    path             TEXT PRIMARY KEY,
    source_kind      TEXT    NOT NULL,
    size             INTEGER NOT NULL DEFAULT 0,
    mtime            INTEGER NOT NULL DEFAULT 0,
    wal_size         INTEGER NOT NULL DEFAULT 0,
    wal_mtime        INTEGER NOT NULL DEFAULT 0,
    last_seq         INTEGER NOT NULL DEFAULT -1,
    last_created_ms  INTEGER NOT NULL DEFAULT 0,
    state_json       TEXT,
    last_scanned_at  INTEGER NOT NULL DEFAULT 0,
    parse_errors     INTEGER NOT NULL DEFAULT 0,
    missing_since    INTEGER
);

CREATE TABLE IF NOT EXISTS opencode_limit_windows (
    window_id         TEXT PRIMARY KEY, -- 'five_hour' | 'weekly' | 'monthly'
    window_kind       TEXT NOT NULL,    -- 'five_hour' | 'weekly' | 'monthly'
    label             TEXT NOT NULL,
    sort_order        INTEGER NOT NULL DEFAULT 0,
    window_secs       INTEGER NOT NULL,
    used_percent      REAL NOT NULL,
    resets_at         INTEGER,
    reset_description TEXT,
    show_meter        INTEGER NOT NULL DEFAULT 1,
    source            TEXT NOT NULL, -- 'zen_api' | 'console_api'
    status            TEXT NOT NULL,
    sampled_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS opencode_limits_samples (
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

CREATE INDEX IF NOT EXISTS idx_opencode_limits_samples_sampled_at
    ON opencode_limits_samples (sampled_at);

CREATE TABLE IF NOT EXISTS opencode_limits_state (
    id                  INTEGER PRIMARY KEY CHECK (id = 1),
    has_go_plan         INTEGER NOT NULL DEFAULT 0,
    plan_label          TEXT, -- 'Go' when subscribed, 'Zen' when pay-as-you-go only
    account_email       TEXT,
    org_id              TEXT,
    org_name            TEXT,
    credential_source   TEXT, -- 'keychain' | 'local_db' | 'cookie' | 'none'
    last_success_at     INTEGER,
    last_error          TEXT,
    last_error_at       INTEGER
);

CREATE TABLE IF NOT EXISTS opencode_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    last_scan_at    INTEGER,
    last_success_at INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER,
    files_seen      INTEGER NOT NULL DEFAULT 0,
    files_pending   INTEGER NOT NULL DEFAULT 0,
    indexing        INTEGER NOT NULL DEFAULT 0
);

-- Zen pay-as-you-go credit balance history for the shared BalanceChart
-- (mirrors copilot_credit_balances). USD amounts are stored as formatted
-- decimal strings to preserve exact billing-API values; $0.00 and negative
-- balances are always recorded.
CREATE TABLE IF NOT EXISTS opencode_credit_balances (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    is_available       INTEGER NOT NULL DEFAULT 1,
    source             TEXT    NOT NULL, -- 'oauth' | 'go_key' | 'cookie'
    billing_mode       TEXT    NOT NULL, -- 'prepaid'
    mode               TEXT    NOT NULL, -- 'pay-as-you-go'
    org_id             TEXT,
    org_name           TEXT,
    currency           TEXT    NOT NULL DEFAULT 'USD',
    balance_usd        TEXT    NOT NULL,
    credit_limit_usd   TEXT,
    available_usd      TEXT,
    sample_at          INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_opencode_credit_balances_sample_at
    ON opencode_credit_balances (sample_at);

CREATE TABLE IF NOT EXISTS opencode_billing_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    last_success_at INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER
);
