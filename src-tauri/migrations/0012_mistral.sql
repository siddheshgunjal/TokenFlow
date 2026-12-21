-- Mistral Vibe local session usage, quota windows, and Mistral API/Admin/Cookie billing.
-- Local sessions are indexed read-only from $VIBE_HOME/logs/session/ (default ~/.vibe/logs/session/).
-- Vibe 2.x writes cumulative session counters in meta.json (and legacy flat JSON);
-- Vibe 3.x writes token_usage in meta.json. Because counters grow cumulatively in place,
-- each session maps to one row keyed by dedup_key ('mistral:session:<session_id>') and
-- updates via ON CONFLICT(dedup_key) DO UPDATE.

CREATE TABLE IF NOT EXISTS mistral_turns (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    dedup_key           TEXT    NOT NULL UNIQUE, -- 'mistral:session:<session_id>'
    source_kind         TEXT    NOT NULL,        -- 'vibe_v3' | 'vibe_v2' | 'vibe_legacy'
    session_id          TEXT    NOT NULL,
    session_title       TEXT,
    project_key         TEXT    NOT NULL,
    project_path        TEXT,
    project_label       TEXT,
    model               TEXT    NOT NULL,
    created_at          INTEGER NOT NULL,        -- session start_time or updated_at unix secs
    updated_at          INTEGER NOT NULL,        -- session end_time or mtime unix secs
    input_tokens        INTEGER NOT NULL DEFAULT 0, -- disjoint uncached input (prompt - cached)
    output_tokens       INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens   INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens  INTEGER NOT NULL DEFAULT 0,
    cost_usd            REAL    NOT NULL DEFAULT 0,
    priced              INTEGER NOT NULL DEFAULT 1,
    pricing_version     INTEGER NOT NULL DEFAULT 1,
    source_path         TEXT,
    inserted_at         INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_mistral_turns_created_at
    ON mistral_turns (created_at);
CREATE INDEX IF NOT EXISTS idx_mistral_turns_project
    ON mistral_turns (project_key, created_at);
CREATE INDEX IF NOT EXISTS idx_mistral_turns_session
    ON mistral_turns (session_id, created_at);
CREATE INDEX IF NOT EXISTS idx_mistral_turns_model
    ON mistral_turns (model, created_at);

CREATE TABLE IF NOT EXISTS mistral_file_state (
    path            TEXT PRIMARY KEY,
    source_kind     TEXT    NOT NULL,
    size            INTEGER NOT NULL DEFAULT 0,
    mtime           INTEGER NOT NULL DEFAULT 0,
    last_scanned_at INTEGER NOT NULL DEFAULT 0,
    parse_errors    INTEGER NOT NULL DEFAULT 0,
    missing_since   INTEGER
);

CREATE TABLE IF NOT EXISTS mistral_limit_windows (
    window_id         TEXT PRIMARY KEY, -- 'vibe_5h' | 'vibe_week' | 'vibe_month' | 'vibe_seat_month' | 'api_month'
    window_kind       TEXT NOT NULL,    -- 'five_hour' | 'weekly' | 'monthly' | 'seat_monthly'
    scope             TEXT NOT NULL,    -- 'vibe' | 'api'
    label             TEXT NOT NULL,
    sort_order        INTEGER NOT NULL DEFAULT 0,
    window_secs       INTEGER NOT NULL,
    used_percent      REAL NOT NULL,
    used_amount       REAL,
    limit_amount      REAL,
    currency          TEXT,             -- 'EUR' | 'USD'
    counts_for        TEXT,             -- 'customer' | 'seat' | 'user'
    resets_at         INTEGER,
    reset_description TEXT,
    show_meter        INTEGER NOT NULL DEFAULT 1,
    source            TEXT NOT NULL,    -- 'standard_api' | 'web_cookie' | 'console_trpc'
    status            TEXT NOT NULL,
    sampled_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS mistral_limits_samples (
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

CREATE INDEX IF NOT EXISTS idx_mistral_limits_samples_sampled_at
    ON mistral_limits_samples (sampled_at);

CREATE TABLE IF NOT EXISTS mistral_limits_state (
    id                     INTEGER PRIMARY KEY CHECK (id = 1),
    plan_name              TEXT,             -- 'FREE' | 'INDIVIDUAL' | 'EDU' | 'TEAM'
    enterprise             INTEGER NOT NULL DEFAULT 0,
    payg_enabled           INTEGER NOT NULL DEFAULT 0,
    vibe_payg_enabled      INTEGER NOT NULL DEFAULT 0,
    account_email          TEXT,
    org_id                 TEXT,
    org_name               TEXT,
    workspace_name         TEXT,
    api_blocked_reason     TEXT,
    api_blocked_message    TEXT,
    vibe_blocked_reason    TEXT,
    vibe_blocked_message   TEXT,
    credential_source      TEXT,             -- 'environment' | 'keychain' | 'vibe_env' | 'vibe_keyring' | 'vibe_oidc' | 'cookie' | 'none'
    last_success_at        INTEGER,
    last_error             TEXT,
    last_error_at          INTEGER
);

CREATE TABLE IF NOT EXISTS mistral_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    last_scan_at    INTEGER,
    last_success_at INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER,
    files_seen      INTEGER NOT NULL DEFAULT 0,
    files_pending   INTEGER NOT NULL DEFAULT 0,
    indexing        INTEGER NOT NULL DEFAULT 0
);

-- Combined Mistral billing/balance sample for the Balance tab & BalanceChart.
-- Pruned after 90 days by Db::run_maintenance (matching openrouter_balances).
CREATE TABLE IF NOT EXISTS mistral_balances (
    id                        INTEGER PRIMARY KEY AUTOINCREMENT,
    is_available              INTEGER NOT NULL DEFAULT 1,
    currency                  TEXT    NOT NULL DEFAULT 'EUR',
    plan_name                 TEXT,
    enterprise                INTEGER NOT NULL DEFAULT 0,
    payg_enabled              INTEGER NOT NULL DEFAULT 0,
    vibe_payg_enabled         INTEGER NOT NULL DEFAULT 0,
    -- Auth capabilities active in this sample
    has_standard_access       INTEGER NOT NULL DEFAULT 0,
    has_admin_access          INTEGER NOT NULL DEFAULT 0,
    has_cookie_access         INTEGER NOT NULL DEFAULT 0,
    -- Standard API / Cookie: Included API & Vibe monthly budgets
    api_budget_initial        REAL,
    api_budget_used           REAL,
    api_budget_remaining      REAL,
    api_budget_used_pct       REAL,
    api_budget_resets_at      INTEGER,
    vibe_budget_initial       REAL,
    vibe_budget_used          REAL,
    vibe_budget_remaining     REAL,
    vibe_budget_used_pct      REAL,
    vibe_budget_resets_at     INTEGER,
    -- Cookie: Prepaid wallet credits
    wallet_credits_remaining  REAL,
    wallet_currency           TEXT,
    -- Admin API: Org PAYG monthly overage spending cap
    admin_cap_limit           REAL,
    admin_cap_used            REAL,
    admin_cap_no_limit        INTEGER,
    admin_cap_reached         INTEGER,
    admin_cap_currency        TEXT,
    admin_payment_failure     INTEGER,
    -- Admin API: Rate limits & seat summary (serialized JSON for details view)
    admin_rps                 INTEGER,
    admin_rate_limits_json    TEXT,
    admin_seat_summary_json   TEXT,
    -- Standard + Admin: Active spending limits & block status (serialized JSON)
    spending_limits_json      TEXT,
    api_blocked_reason        TEXT,
    api_blocked_message       TEXT,
    vibe_blocked_reason       TEXT,
    vibe_blocked_message      TEXT,
    sample_at                 INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_mistral_balances_sample_at
    ON mistral_balances (sample_at DESC);

CREATE TABLE IF NOT EXISTS mistral_billing_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    last_success_at INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER
);
