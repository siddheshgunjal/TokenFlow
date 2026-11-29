-- Claude Code usage, parsed from local transcripts.
-- Timestamps are Unix epoch seconds (UTC); dates are projected to local time
-- in queries, matching the Ollama tables.

CREATE TABLE IF NOT EXISTS claude_turns (
    id                        INTEGER PRIMARY KEY AUTOINCREMENT,
    dedup_key                 TEXT    NOT NULL UNIQUE,
    message_id                TEXT,
    request_id                TEXT,
    session_id                TEXT    NOT NULL,
    project_key               TEXT    NOT NULL,
    project_path              TEXT,
    project_label             TEXT,
    model                     TEXT    NOT NULL,
    created_at                INTEGER NOT NULL,
    input_tokens              INTEGER NOT NULL DEFAULT 0,
    output_tokens             INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens         INTEGER NOT NULL DEFAULT 0,
    cache_creation_tokens     INTEGER NOT NULL DEFAULT 0,
    cache_creation_1h_tokens  INTEGER NOT NULL DEFAULT 0,
    is_sidechain              INTEGER NOT NULL DEFAULT 0,
    agent_type                TEXT,
    cost_usd                  REAL    NOT NULL DEFAULT 0,
    priced                    INTEGER NOT NULL DEFAULT 1,
    pricing_version           INTEGER NOT NULL DEFAULT 1,
    source_path               TEXT,
    inserted_at               INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_claude_turns_created_at
    ON claude_turns (created_at);
CREATE INDEX IF NOT EXISTS idx_claude_turns_project
    ON claude_turns (project_key, created_at);
CREATE INDEX IF NOT EXISTS idx_claude_turns_session
    ON claude_turns (session_id, created_at);
CREATE INDEX IF NOT EXISTS idx_claude_turns_model
    ON claude_turns (model, created_at);

CREATE TABLE IF NOT EXISTS claude_file_state (
    path             TEXT PRIMARY KEY,
    size             INTEGER NOT NULL DEFAULT 0,
    mtime            INTEGER NOT NULL DEFAULT 0,
    offset           INTEGER NOT NULL DEFAULT 0,
    last_scanned_at  INTEGER NOT NULL DEFAULT 0,
    parse_errors     INTEGER NOT NULL DEFAULT 0,
    missing_since    INTEGER
);

CREATE TABLE IF NOT EXISTS claude_limit_windows (
    window_kind   TEXT PRIMARY KEY,
    used_percent  REAL NOT NULL,
    resets_at     INTEGER,
    source        TEXT NOT NULL,
    status        TEXT NOT NULL,
    plan_label    TEXT,
    sampled_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS claude_limits_samples (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    window_kind   TEXT NOT NULL,
    used_percent  REAL NOT NULL,
    resets_at     INTEGER,
    source        TEXT NOT NULL,
    status        TEXT NOT NULL,
    sampled_at    INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_claude_limits_samples_sampled_at
    ON claude_limits_samples (sampled_at);

CREATE TABLE IF NOT EXISTS claude_limits_state (
    id                 INTEGER PRIMARY KEY CHECK (id = 1),
    plan_label         TEXT,
    credential_source  TEXT,
    last_success_at    INTEGER,
    last_error         TEXT,
    last_error_at      INTEGER
);

CREATE TABLE IF NOT EXISTS claude_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    last_scan_at    INTEGER,
    last_success_at INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER,
    files_seen      INTEGER NOT NULL DEFAULT 0,
    files_pending   INTEGER NOT NULL DEFAULT 0,
    indexing        INTEGER NOT NULL DEFAULT 0
);
