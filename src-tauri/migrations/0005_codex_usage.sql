-- Codex usage, parsed from local plain-JSONL rollout transcripts.
-- Turns are retained permanently even after rollout files are archived or compressed.

CREATE TABLE IF NOT EXISTS codex_turns (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    dedup_key          TEXT    NOT NULL UNIQUE,
    session_id         TEXT    NOT NULL,
    project_key        TEXT    NOT NULL,
    project_path       TEXT,
    project_label      TEXT,
    model              TEXT    NOT NULL,
    reasoning_effort   TEXT,
    created_at         INTEGER NOT NULL,
    input_tokens       INTEGER NOT NULL DEFAULT 0, -- disjoint uncached input
    output_tokens      INTEGER NOT NULL DEFAULT 0, -- includes reasoning_tokens
    cache_read_tokens  INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens   INTEGER NOT NULL DEFAULT 0, -- informational subset of output_tokens
    is_subagent        INTEGER NOT NULL DEFAULT 0,
    cost_usd           REAL    NOT NULL DEFAULT 0,
    priced             INTEGER NOT NULL DEFAULT 1,
    pricing_version    INTEGER NOT NULL DEFAULT 1,
    source_path        TEXT,
    inserted_at        INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_codex_turns_created_at
    ON codex_turns (created_at);
CREATE INDEX IF NOT EXISTS idx_codex_turns_project
    ON codex_turns (project_key, created_at);
CREATE INDEX IF NOT EXISTS idx_codex_turns_session
    ON codex_turns (session_id, created_at);
CREATE INDEX IF NOT EXISTS idx_codex_turns_model
    ON codex_turns (model, created_at);

CREATE TABLE IF NOT EXISTS codex_file_state (
    path               TEXT PRIMARY KEY,
    size               INTEGER NOT NULL DEFAULT 0,
    mtime              INTEGER NOT NULL DEFAULT 0,
    offset             INTEGER NOT NULL DEFAULT 0,
    session_id         TEXT,
    current_model      TEXT,
    current_cwd        TEXT,
    current_effort     TEXT,
    last_cum_input     INTEGER NOT NULL DEFAULT 0,
    last_cum_cached    INTEGER NOT NULL DEFAULT 0,
    last_cum_output    INTEGER NOT NULL DEFAULT 0,
    last_cum_reasoning INTEGER NOT NULL DEFAULT 0,
    last_cum_total     INTEGER NOT NULL DEFAULT 0,
    last_scanned_at    INTEGER NOT NULL DEFAULT 0,
    parse_errors       INTEGER NOT NULL DEFAULT 0,
    missing_since      INTEGER
);

CREATE TABLE IF NOT EXISTS codex_limit_windows (
    window_id     TEXT PRIMARY KEY,
    window_kind   TEXT NOT NULL,
    label         TEXT NOT NULL,
    limit_id      TEXT NOT NULL DEFAULT 'codex',
    is_additional INTEGER NOT NULL DEFAULT 0,
    sort_order    INTEGER NOT NULL DEFAULT 0,
    window_secs   INTEGER NOT NULL,
    used_percent  REAL NOT NULL,
    resets_at     INTEGER,
    source        TEXT NOT NULL,
    status        TEXT NOT NULL,
    sampled_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS codex_limits_samples (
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

CREATE INDEX IF NOT EXISTS idx_codex_limits_samples_sampled_at
    ON codex_limits_samples (sampled_at);

CREATE TABLE IF NOT EXISTS codex_limits_state (
    id                       INTEGER PRIMARY KEY CHECK (id = 1),
    plan_label               TEXT,
    credential_source        TEXT,
    reset_credits_count      INTEGER,
    reset_credits_expires_at INTEGER,
    last_success_at          INTEGER,
    last_error               TEXT,
    last_error_at            INTEGER
);

CREATE TABLE IF NOT EXISTS codex_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    last_scan_at    INTEGER,
    last_success_at INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER,
    files_seen      INTEGER NOT NULL DEFAULT 0,
    files_pending   INTEGER NOT NULL DEFAULT 0,
    indexing        INTEGER NOT NULL DEFAULT 0
);
