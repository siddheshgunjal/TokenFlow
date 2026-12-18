-- OpenRouter pay-as-you-go credits, API-key spending limits, and spend.
-- Sampled from the OpenRouter `/key` and `/credits` endpoints with the stored
-- API key. `/credits` answers for Management keys (account-wide credits);
-- Standard API keys get 403 there and are tracked through `/key` limits and
-- usage only. USD amounts are stored as REAL columns; $0.00 is a valid
-- balance and is always recorded. Samples are pruned after 90 days by
-- `run_maintenance`, matching the OpenCode Zen credit history.

CREATE TABLE IF NOT EXISTS openrouter_balances (
    id                     INTEGER PRIMARY KEY AUTOINCREMENT,
    is_available           INTEGER NOT NULL,
    currency               TEXT    NOT NULL DEFAULT 'USD',
    key_type               TEXT    NOT NULL, -- 'management' | 'standard'
    plan_label             TEXT,             -- 'Management' | 'Pay-as-you-go' | 'Free'
    has_credits_access     INTEGER NOT NULL DEFAULT 0,
    remaining_credits_usd  REAL,
    total_credits_usd      REAL,
    total_usage_usd        REAL,
    key_limit_usd          REAL,
    key_limit_used_usd     REAL,
    key_limit_remaining_usd REAL,
    key_limit_reset        TEXT,             -- 'daily' | 'weekly' | 'monthly' | NULL (lifetime)
    include_byok_in_limit  INTEGER,
    usage_daily_usd        REAL,
    usage_weekly_usd       REAL,
    usage_monthly_usd      REAL,
    usage_all_time_usd     REAL,
    byok_usage_daily_usd   REAL,
    byok_usage_weekly_usd  REAL,
    byok_usage_monthly_usd REAL,
    byok_usage_all_time_usd REAL,
    sample_at              INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_openrouter_balances_sample_at
    ON openrouter_balances (sample_at DESC);

CREATE TABLE IF NOT EXISTS openrouter_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    last_success_at INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER
);
