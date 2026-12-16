-- Antigravity and Gemini CLI frontier provider usage, limits, and sync state.
-- Antigravity turns are parsed from the per-conversation SQLite `<uuid>.db`
-- stores (gen_metadata protobuf blobs) under ~/.gemini/antigravity* roots;
-- Gemini turns are parsed from ~/.gemini/tmp/<project>/chats JSON/JSONL
-- session files. Turns are retained permanently even after source files are
-- archived. Limits rows mirror copilot_limit_windows but track Cloud Code
-- Assist quota buckets (5-hour session and weekly windows).

CREATE TABLE IF NOT EXISTS antigravity_turns (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    dedup_key           TEXT    NOT NULL UNIQUE,
    source_kind         TEXT    NOT NULL, -- 'cli' | 'app' | 'ide' | 'vscode' | 'custom'
    session_id          TEXT    NOT NULL,
    project_key         TEXT    NOT NULL,
    project_path        TEXT,
    project_label       TEXT,
    model               TEXT    NOT NULL,
    created_at          INTEGER NOT NULL,
    created_at_ms       INTEGER NOT NULL DEFAULT 0,
    input_tokens        INTEGER NOT NULL DEFAULT 0, -- disjoint non-cached input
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

CREATE INDEX IF NOT EXISTS idx_antigravity_turns_created_at
    ON antigravity_turns (created_at);
CREATE INDEX IF NOT EXISTS idx_antigravity_turns_project
    ON antigravity_turns (project_key, created_at);
CREATE INDEX IF NOT EXISTS idx_antigravity_turns_session
    ON antigravity_turns (session_id, created_at);
CREATE INDEX IF NOT EXISTS idx_antigravity_turns_model
    ON antigravity_turns (model, created_at);

-- Incremental watermark for each conversation DB: (size, mtime, wal_size,
-- wal_mtime) detect file changes; last_gen_idx is the highest gen_metadata
-- idx already ingested. state_json is reserved for future per-file metadata.
CREATE TABLE IF NOT EXISTS antigravity_file_state (
    path             TEXT PRIMARY KEY,
    source_kind      TEXT    NOT NULL,
    size             INTEGER NOT NULL DEFAULT 0,
    mtime            INTEGER NOT NULL DEFAULT 0,
    wal_size         INTEGER NOT NULL DEFAULT 0,
    wal_mtime        INTEGER NOT NULL DEFAULT 0,
    last_gen_idx     INTEGER NOT NULL DEFAULT -1,
    state_json       TEXT,
    last_scanned_at  INTEGER NOT NULL DEFAULT 0,
    parse_errors     INTEGER NOT NULL DEFAULT 0,
    missing_since    INTEGER
);

CREATE TABLE IF NOT EXISTS antigravity_limit_windows (
    window_id         TEXT PRIMARY KEY,
    window_kind       TEXT NOT NULL, -- 'session' | 'weekly'
    group_name        TEXT,
    label             TEXT NOT NULL,
    sort_order        INTEGER NOT NULL DEFAULT 0,
    window_secs       INTEGER NOT NULL,
    used_percent      REAL NOT NULL,
    resets_at         INTEGER,
    reset_description TEXT,
    show_meter        INTEGER NOT NULL DEFAULT 1,
    source            TEXT NOT NULL, -- 'rpc' | 'cli' | 'oauth'
    status            TEXT NOT NULL,
    sampled_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS antigravity_limits_samples (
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

CREATE INDEX IF NOT EXISTS idx_antigravity_limits_samples_sampled_at
    ON antigravity_limits_samples (sampled_at);

CREATE TABLE IF NOT EXISTS antigravity_limits_state (
    id                  INTEGER PRIMARY KEY CHECK (id = 1),
    plan_label          TEXT,
    account_email       TEXT,
    credential_source   TEXT,
    source_detail       TEXT, -- 'app' | 'cli' | 'ide' | 'oauth'
    last_success_at     INTEGER,
    last_error          TEXT,
    last_error_at       INTEGER
);

CREATE TABLE IF NOT EXISTS antigravity_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    last_scan_at    INTEGER,
    last_success_at INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER,
    files_seen      INTEGER NOT NULL DEFAULT 0,
    files_pending   INTEGER NOT NULL DEFAULT 0,
    indexing        INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS gemini_turns (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    dedup_key           TEXT    NOT NULL UNIQUE,
    source_kind         TEXT    NOT NULL, -- 'cli-json' | 'cli-jsonl'
    session_id          TEXT    NOT NULL,
    project_key         TEXT    NOT NULL,
    project_path        TEXT,
    project_label       TEXT,
    model               TEXT    NOT NULL,
    created_at          INTEGER NOT NULL,
    created_at_ms       INTEGER NOT NULL DEFAULT 0,
    input_tokens        INTEGER NOT NULL DEFAULT 0, -- disjoint non-cached input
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

CREATE INDEX IF NOT EXISTS idx_gemini_turns_created_at
    ON gemini_turns (created_at);
CREATE INDEX IF NOT EXISTS idx_gemini_turns_project
    ON gemini_turns (project_key, created_at);
CREATE INDEX IF NOT EXISTS idx_gemini_turns_session
    ON gemini_turns (session_id, created_at);
CREATE INDEX IF NOT EXISTS idx_gemini_turns_model
    ON gemini_turns (model, created_at);

-- Incremental watermark for each Gemini CLI chat file: (size, mtime) detect
-- changes; offset is the byte position already ingested for JSONL streams.
CREATE TABLE IF NOT EXISTS gemini_file_state (
    path             TEXT PRIMARY KEY,
    source_kind      TEXT    NOT NULL,
    size             INTEGER NOT NULL DEFAULT 0,
    mtime            INTEGER NOT NULL DEFAULT 0,
    offset           INTEGER NOT NULL DEFAULT 0,
    state_json       TEXT,
    last_scanned_at  INTEGER NOT NULL DEFAULT 0,
    parse_errors     INTEGER NOT NULL DEFAULT 0,
    missing_since    INTEGER
);

CREATE TABLE IF NOT EXISTS gemini_limit_windows (
    window_id         TEXT PRIMARY KEY,
    window_kind       TEXT NOT NULL, -- 'session' | 'weekly'
    group_name        TEXT,
    label             TEXT NOT NULL,
    sort_order        INTEGER NOT NULL DEFAULT 0,
    window_secs       INTEGER NOT NULL,
    used_percent      REAL NOT NULL,
    resets_at         INTEGER,
    reset_description TEXT,
    show_meter        INTEGER NOT NULL DEFAULT 1,
    source            TEXT NOT NULL, -- 'oauth' | 'local_creds'
    status            TEXT NOT NULL,
    sampled_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS gemini_limits_samples (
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

CREATE INDEX IF NOT EXISTS idx_gemini_limits_samples_sampled_at
    ON gemini_limits_samples (sampled_at);

CREATE TABLE IF NOT EXISTS gemini_limits_state (
    id                  INTEGER PRIMARY KEY CHECK (id = 1),
    plan_label          TEXT,
    account_email       TEXT,
    credential_source   TEXT,
    source_detail       TEXT, -- 'local_creds' | 'oauth'
    last_success_at     INTEGER,
    last_error          TEXT,
    last_error_at       INTEGER
);

CREATE TABLE IF NOT EXISTS gemini_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    last_scan_at    INTEGER,
    last_success_at INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER,
    files_seen      INTEGER NOT NULL DEFAULT 0,
    files_pending   INTEGER NOT NULL DEFAULT 0,
    indexing        INTEGER NOT NULL DEFAULT 0
);
