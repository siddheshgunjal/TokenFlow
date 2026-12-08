use std::{collections::BTreeMap, fs, path::Path, time::UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    copilot::parser::{
        as_epoch_ms, stat_discovered, DiscoveredFile, FileScanState, LineOutcome,
        CLI_DEDUP_WINDOW_MS,
    },
    copilot_pricing::{compute_turn_cost, PRICING_VERSION},
    db::Db,
    error::AppError,
    models::CopilotTurnInsert,
};

/// Detects a Copilot CLI/Desktop installation under `~/.copilot`.
pub fn is_cli_detected(root: &Path) -> bool {
    root.is_dir()
        && (root.join("session-state").is_dir()
            || root.join("session-store.db").is_file()
            || root.join("data.db").is_file()
            || root.join("otel").is_dir())
}

/// Discovers `session-state/<id>/events.jsonl` files under the CLI root.
pub fn discover_cli_files(root: &Path) -> Vec<DiscoveredFile> {
    let base = root.join("session-state");
    let Ok(entries) = fs::read_dir(&base) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            if !dir.is_dir() {
                return None;
            }
            stat_discovered(&dir.join("events.jsonl"), "cli-state", None)
        })
        .collect()
}

// ============================================================================
// session-state/<id>/events.jsonl
// ============================================================================

/// Applies one `events.jsonl` line. Emits a turn for `session.usage_record`
/// events; `session.shutdown` token payloads are only used as a delta
/// fallback when no usage records were seen for the session.
pub fn apply_event_line(
    db: &Db,
    file: &DiscoveredFile,
    line: &str,
    state: &mut FileScanState,
) -> Result<LineOutcome, AppError> {
    let value: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Ok(LineOutcome::Error),
    };

    let event_type = value
        .get("type")
        .or_else(|| value.get("kind"))
        .or_else(|| value.get("event"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();

    if event_type.contains("usage_record") {
        state.cli_has_usage_records = true;
        return emit_cli_turn(db, file, &value, state);
    }
    if event_type.contains("shutdown") {
        if state.cli_has_usage_records {
            // Per-request records win; shutdown snapshots would double-count.
            return Ok(LineOutcome::Ignored);
        }
        if state.cli_shutdown_emitted {
            // The accounting snapshot is cumulative per session, so only the
            // first shutdown of a session may contribute a turn.
            return Ok(LineOutcome::Ignored);
        }
        let outcome = emit_cli_turn(db, file, &value, state)?;
        if matches!(outcome, LineOutcome::Changed) {
            state.cli_shutdown_emitted = true;
        }
        return Ok(outcome);
    }
    if event_type.contains("model_change") {
        // CLI 1.0 nests the payload under `data`; legacy events are flat.
        let model = value
            .pointer("/data/newModel")
            .or_else(|| value.pointer("/data/model"))
            .or_else(|| value.pointer("/data/modelId"))
            .or_else(|| value.pointer("/data/modelName"))
            .or_else(|| value.get("model"))
            .or_else(|| value.get("modelId"))
            .or_else(|| value.get("modelName"))
            .and_then(Value::as_str);
        if let Some(model) = model {
            state.cli_model = Some(model.to_string());
        }
        return Ok(LineOutcome::Ignored);
    }
    // Only the session lifecycle events carry cwd/model context. Loose
    // `contains("start")` matching would also catch `hook.start`,
    // `tool.execution_start`, `assistant.turn_start`, `subagent.started`
    // and `session.compaction_start`.
    if event_type.contains("session.start") || event_type.contains("session.resume") {
        let cwd = value
            .pointer("/data/context/cwd")
            .or_else(|| value.pointer("/data/cwd"))
            .or_else(|| value.get("cwd"))
            .or_else(|| value.get("workingDirectory"))
            .or_else(|| value.get("workspaceFolder"))
            .and_then(Value::as_str);
        if let Some(cwd) = cwd {
            state.cli_cwd = Some(cwd.to_string());
        }
        if state.cli_model.is_none() {
            let model = value
                .pointer("/data/selectedModel")
                .or_else(|| value.pointer("/data/model"))
                .or_else(|| value.get("model"))
                .or_else(|| value.get("modelId"))
                .and_then(Value::as_str);
            if let Some(model) = model {
                state.cli_model = Some(model.to_string());
            }
        }
        return Ok(LineOutcome::Ignored);
    }

    Ok(LineOutcome::Ignored)
}

fn emit_cli_turn(
    db: &Db,
    file: &DiscoveredFile,
    value: &Value,
    state: &FileScanState,
) -> Result<LineOutcome, AppError> {
    let session_id = file
        .path
        .parent()
        .and_then(|p| p.file_stem())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "unknown".to_string());

    let ts_ms = value
        .get("timestamp")
        .or_else(|| value.get("ts"))
        .or_else(|| value.get("time"))
        .and_then(as_epoch_ms)
        .unwrap_or_else(|| file.mtime.saturating_mul(1000));

    // CLI 1.0 nests the response payload under `data.usage` (usage records)
    // or `data` (shutdown snapshots); legacy events keep fields at the top
    // level. Prefer the nested payload, falling back to the raw event.
    let payload = value
        .pointer("/data/usage")
        .or_else(|| value.pointer("/data"))
        .unwrap_or(value);

    let mut raw_input = pick_i64(payload, &["inputTokens", "input_tokens", "promptTokens"]).max(
        pick_i64(value, &["inputTokens", "input_tokens", "promptTokens"]),
    );
    let mut cache_read = pick_i64(payload, &["cacheReadTokens", "cache_read_tokens"])
        .max(pick_i64(value, &["cacheReadTokens", "cache_read_tokens"]));
    let mut cache_write = pick_i64(payload, &["cacheWriteTokens", "cache_write_tokens"])
        .max(pick_i64(value, &["cacheWriteTokens", "cache_write_tokens"]));
    let mut output = pick_i64(
        payload,
        &["outputTokens", "output_tokens", "completionTokens"],
    )
    .max(pick_i64(
        value,
        &["outputTokens", "output_tokens", "completionTokens"],
    ));
    let reasoning = pick_i64(payload, &["reasoningTokens", "reasoning_tokens"])
        .max(pick_i64(value, &["reasoningTokens", "reasoning_tokens"]));

    let mut nano_aiu = payload
        .pointer("/copilotUsage/totalNanoAiu")
        .or_else(|| payload.pointer("/copilot_usage/totalNanoAiu"))
        .or_else(|| value.pointer("/copilotUsage/totalNanoAiu"))
        .or_else(|| value.pointer("/copilot_usage/totalNanoAiu"))
        .and_then(flex_i64);

    if raw_input == 0 && cache_read == 0 && cache_write == 0 && output == 0 {
        // `session.shutdown` carries a cumulative per-session accounting
        // snapshot; it is only a fallback for sessions that never emitted
        // usage records (guarded by `cli_has_usage_records` at the call
        // site). Its counters may be stored as JSON floats.
        let Some(snapshot) = value.pointer("/data/accountingSnapshot") else {
            return Ok(LineOutcome::Ignored);
        };
        let Some(details) = snapshot.pointer("/tokenDetails") else {
            return Ok(LineOutcome::Ignored);
        };
        raw_input = details
            .pointer("/input/tokenCount")
            .and_then(flex_i64)
            .unwrap_or(0);
        cache_read = details
            .pointer("/cache_read/tokenCount")
            .and_then(flex_i64)
            .unwrap_or(0);
        cache_write = details
            .pointer("/cache_write/tokenCount")
            .and_then(flex_i64)
            .unwrap_or(0);
        output = details
            .pointer("/output/tokenCount")
            .and_then(flex_i64)
            .unwrap_or(0);
        if nano_aiu.is_none() {
            nano_aiu = snapshot.pointer("/totalNanoAiu").and_then(flex_i64);
        }
    }

    let duration_ms = pick_i64_opt(payload, &["duration", "durationMs", "duration_ms"])
        .or_else(|| pick_i64_opt(value, &["duration", "durationMs", "duration_ms"]));
    let multiplier = pick_f64_opt(payload, &["cost"]).or_else(|| pick_f64_opt(value, &["cost"]));

    // Disjoint uncached input: cache read/write tokens are subsets of the raw
    // input count and must never be double-counted.
    let input = raw_input.saturating_sub(cache_read + cache_write);

    if input == 0 && output == 0 && cache_read == 0 && cache_write == 0 {
        return Ok(LineOutcome::Ignored);
    }

    // ±20 ms cross-source dedup: the same response may also live in
    // session-store.db or the Desktop store.
    if db.copilot_turn_exists_near(&session_id, ts_ms, CLI_DEDUP_WINDOW_MS)? {
        return Ok(LineOutcome::Ignored);
    }

    // The per-record model wins over the session-level one: sessions switch
    // models mid-stream and each usage record carries the model it used.
    let model = pick_str(payload, &["model", "modelId", "modelName"])
        .or_else(|| pick_str(value, &["model", "modelId", "modelName"]))
        .or_else(|| state.cli_model.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let (cost_usd, priced) = match nano_aiu {
        Some(nano) if nano > 0 => (nano as f64 / 1e11, true),
        _ => {
            let p = compute_turn_cost(&model, input, cache_read, cache_write, output);
            (p.cost_usd, p.priced)
        }
    };

    let project_key = state
        .cli_cwd
        .clone()
        .unwrap_or_else(|| "copilot-cli".to_string());
    let project_path = state.cli_cwd.clone();

    let turn = CopilotTurnInsert {
        dedup_key: format!("cli-event:{session_id}:{ts_ms}"),
        source_kind: "cli-state".to_string(),
        session_id,
        project_key,
        project_path,
        project_label: None,
        model,
        created_at: (ts_ms / 1000).max(0),
        created_at_ms: ts_ms,
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        reasoning_tokens: reasoning,
        duration_ms,
        cost_usd,
        premium_multiplier: multiplier,
        priced,
        pricing_version: PRICING_VERSION,
        source_path: Some(file.path_str.clone()),
    };

    Ok(if db.copilot_insert_or_ignore_turn(&turn)? {
        LineOutcome::Changed
    } else {
        LineOutcome::Ignored
    })
}

/// Integer read tolerant of JSON floats: the CLI writes some cumulative
/// counters (e.g. `totalNanoAiu` inside shutdown snapshots) as floats.
fn flex_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        _ => None,
    }
}

fn pick_i64(value: &Value, keys: &[&str]) -> i64 {
    keys.iter()
        .filter_map(|k| value.get(*k))
        .find_map(flex_i64)
        .unwrap_or(0)
}

fn pick_i64_opt(value: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter().filter_map(|k| value.get(*k)).find_map(flex_i64)
}

fn pick_f64_opt(value: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .filter_map(|k| value.get(*k))
        .find_map(Value::as_f64)
}

fn pick_str(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|k| value.get(*k))
        .find_map(Value::as_str)
        .map(str::to_string)
}

// ============================================================================
// session-store.db (read-only) — `assistant_usage_events`
// ============================================================================

/// Scans the CLI/Desktop SQLite stores (never written to by TokenFlow).
/// Returns the number of turns inserted or changed.
pub fn scan_cli_stores(db: &Db, root: &Path) -> Result<usize, AppError> {
    let mut changed = 0;
    changed += scan_session_store(db, &root.join("session-store.db"))?;
    changed += scan_desktop_store(db, &root.join("data.db"))?;
    Ok(changed)
}

/// Opens a SQLite database strictly read-only (never read-write). Shared
/// with `copilot_auth.rs` for the Copilot editor `auth.db`. Deliberately
/// plain `SQLITE_OPEN_READ_ONLY` — not `immutable`: the stores may be
/// actively written by their owning editor, and an immutable open would
/// read a stale snapshot (or fail outright on a WAL sidecar).
pub(crate) fn open_read_only(path: &Path) -> Option<Connection> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
}

fn table_columns(conn: &Connection, table: &str) -> Vec<String> {
    // Table names are hard-coded literals, never user input.
    let sql = format!("PRAGMA table_info({table})");
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return Vec::new();
    };
    stmt.query_map([], |row| row.get::<_, String>(1))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

fn pick_column<'a>(columns: &'a [String], candidates: &[&str]) -> Option<&'a str> {
    candidates.iter().find_map(|cand| {
        columns
            .iter()
            .find(|col| col.eq_ignore_ascii_case(cand))
            .map(|s| s.as_str())
    })
}

fn file_mtime_secs(path: &Path) -> i64 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn scan_session_store(db: &Db, path: &Path) -> Result<usize, AppError> {
    if !path.is_file() {
        return Ok(0);
    }
    let Some(conn) = open_read_only(path) else {
        return Ok(0);
    };
    let columns = table_columns(&conn, "assistant_usage_events");
    if columns.is_empty() {
        return Ok(0);
    }

    // Without a session column the rows cannot be attributed or deduplicated.
    let Some(session_col) = pick_column(&columns, &["session_id", "session"]) else {
        return Ok(0);
    };
    let ts_col = pick_column(
        &columns,
        &["created_at", "timestamp", "ts", "time", "created_at_ms"],
    );
    let input_col = pick_column(&columns, &["input_tokens", "inputTokens", "prompt_tokens"]);
    let output_col = pick_column(
        &columns,
        &["output_tokens", "outputTokens", "completion_tokens"],
    );
    let cache_read_col = pick_column(&columns, &["cache_read_tokens", "cacheReadTokens"]);
    let cache_write_col = pick_column(&columns, &["cache_write_tokens", "cacheWriteTokens"]);
    let reasoning_col = pick_column(&columns, &["reasoning_tokens", "reasoningTokens"]);
    let model_col = pick_column(&columns, &["model", "model_id", "modelId"]);
    let nano_col = pick_column(&columns, &["total_nano_aiu", "totalNanoAiu"]);
    let multiplier_col = pick_column(&columns, &["request_multiplier", "requestMultiplier"]);
    let duration_col = pick_column(&columns, &["duration_ms", "durationMs"]);

    let mut select = String::from("SELECT rowid");
    for col in [
        Some(session_col),
        ts_col,
        input_col,
        output_col,
        cache_read_col,
        cache_write_col,
        reasoning_col,
        model_col,
        nano_col,
        multiplier_col,
        duration_col,
    ] {
        select.push_str(", ");
        select.push_str(col.unwrap_or("NULL"));
    }
    select.push_str(" FROM assistant_usage_events ORDER BY rowid");

    let cwd_map = session_cwd_map(&conn);
    let fallback_ts_ms = file_mtime_secs(path) * 1000;
    let mut stmt = conn.prepare(&select)?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            column_json(row, 1)?,
            column_json(row, 2)?,
            column_json(row, 3)?,
            column_json(row, 4)?,
            column_json(row, 5)?,
            column_json(row, 6)?,
            column_json(row, 7)?,
            column_json(row, 8)?,
            column_json(row, 9)?,
            column_json(row, 10)?,
            column_json(row, 11)?,
        ))
    })?;

    let mut changed = 0usize;
    for row in rows {
        let (
            rowid,
            session_v,
            ts_v,
            input_v,
            output_v,
            cache_read_v,
            cache_write_v,
            reasoning_v,
            model_v,
            nano_v,
            multiplier_v,
            duration_v,
        ) = row?;
        let Some(session_id) = session_v.as_str() else {
            continue;
        };
        // The real store writes `created_at` as TEXT RFC-3339 while test
        // fixtures use integer epochs; `as_epoch_ms` tolerates both.
        let ts_ms = as_epoch_ms(&ts_v).unwrap_or(fallback_ts_ms);
        let raw_input = input_v.as_i64().unwrap_or(0);
        let output = output_v.as_i64().unwrap_or(0);
        let cache_read = cache_read_v.as_i64().unwrap_or(0);
        let cache_write = cache_write_v.as_i64().unwrap_or(0);
        let reasoning = reasoning_v.as_i64().unwrap_or(0);

        if db.copilot_turn_exists_near(session_id, ts_ms, CLI_DEDUP_WINDOW_MS)? {
            continue;
        }

        let input = raw_input.saturating_sub(cache_read + cache_write);
        if input == 0 && output == 0 && cache_read == 0 && cache_write == 0 {
            continue;
        }

        let model_name = model_v.as_str().unwrap_or("unknown").to_string();
        let (cost_usd, priced) = match flex_i64(&nano_v) {
            Some(nano) if nano > 0 => (nano as f64 / 1e11, true),
            _ => {
                let p = compute_turn_cost(&model_name, input, cache_read, cache_write, output);
                (p.cost_usd, p.priced)
            }
        };

        let project_path = cwd_map.get(session_id).cloned();
        let project_key = project_path
            .clone()
            .unwrap_or_else(|| "copilot-cli".to_string());

        let turn = CopilotTurnInsert {
            dedup_key: format!("cli-db:{rowid}"),
            source_kind: "cli-store".to_string(),
            session_id: session_id.to_string(),
            project_key,
            project_path,
            project_label: None,
            model: model_name,
            created_at: (ts_ms / 1000).max(0),
            created_at_ms: ts_ms,
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: cache_read,
            cache_write_tokens: cache_write,
            reasoning_tokens: reasoning,
            duration_ms: flex_i64(&duration_v),
            cost_usd,
            premium_multiplier: multiplier_v.as_f64(),
            priced,
            pricing_version: PRICING_VERSION,
            source_path: Some(path.to_string_lossy().to_string()),
        };

        if db.copilot_insert_or_ignore_turn(&turn)? {
            changed += 1;
        }
    }

    Ok(changed)
}

/// Reads one column as a lossless JSON value so the scan tolerates
/// heterogeneous storage types: the real `session-store.db` writes
/// `created_at` as TEXT RFC-3339 while test fixtures use INTEGER epochs.
fn column_json(row: &rusqlite::Row<'_>, idx: usize) -> Result<Value, rusqlite::Error> {
    let value = row.get::<_, rusqlite::types::Value>(idx)?;
    Ok(match value {
        rusqlite::types::Value::Null => Value::Null,
        rusqlite::types::Value::Integer(i) => Value::Number(i.into()),
        rusqlite::types::Value::Real(r) => serde_json::Number::from_f64(r)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        rusqlite::types::Value::Text(t) => Value::String(t),
        rusqlite::types::Value::Blob(b) => Value::String(String::from_utf8_lossy(&b).to_string()),
    })
}

/// Maps CLI session ids to their workspace `cwd` for project attribution.
/// Degrades to an empty map when the `sessions` table or its columns are
/// absent, so store scanning never fails on schema drift.
fn session_cwd_map(conn: &Connection) -> BTreeMap<String, String> {
    let columns = table_columns(conn, "sessions");
    let (Some(id_col), Some(cwd_col)) = (
        pick_column(&columns, &["id", "session_id"]),
        pick_column(&columns, &["cwd", "working_directory"]),
    ) else {
        return BTreeMap::new();
    };
    // Table and column names are hard-coded literals, never user input.
    let sql = format!("SELECT {id_col}, {cwd_col} FROM sessions");
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return BTreeMap::new();
    };
    stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })
    .map(|rows| {
        rows.filter_map(Result::ok)
            .filter_map(|(id, cwd)| cwd.map(|cwd| (id, cwd)))
            .collect()
    })
    .unwrap_or_default()
}

// ============================================================================
// data.db (Desktop) — cumulative `sessions` counters reconciled via watermarks
// ============================================================================

/// Per-session cumulative watermarks persisted in the `data.db` file-state
/// row's `state_json`. Deltas between scans are attributed to the previous
/// sample time (or the file mtime on the first scan) so they land on the day
/// the activity actually happened.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct DesktopWatermark {
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    reasoning: i64,
    ts: Option<i64>,
    seq: i64,
}

fn scan_desktop_store(db: &Db, path: &Path) -> Result<usize, AppError> {
    if !path.is_file() {
        return Ok(0);
    }
    let Some(conn) = open_read_only(path) else {
        return Ok(0);
    };
    let columns = table_columns(&conn, "sessions");
    if columns.is_empty() {
        return Ok(0);
    }
    let Some(id_col) = pick_column(&columns, &["id", "session_id", "sessionId"]) else {
        return Ok(0);
    };
    let input_col = pick_column(
        &columns,
        &[
            "input_tokens",
            "inputTokens",
            "prompt_tokens",
            "total_input_tokens",
        ],
    );
    let output_col = pick_column(
        &columns,
        &[
            "output_tokens",
            "outputTokens",
            "completion_tokens",
            "total_output_tokens",
        ],
    );
    let cache_read_col = pick_column(&columns, &["cache_read_tokens", "cacheReadTokens"]);
    let cache_write_col = pick_column(&columns, &["cache_write_tokens", "cacheWriteTokens"]);
    let reasoning_col = pick_column(&columns, &["reasoning_tokens", "reasoningTokens"]);

    if input_col.is_none() && output_col.is_none() {
        return Ok(0);
    }

    let path_str = path.to_string_lossy().to_string();
    let existing_state = db.copilot_file_state(&path_str)?;
    let mut watermarks: BTreeMap<String, DesktopWatermark> = existing_state
        .as_ref()
        .and_then(|st| st.state_json.as_deref())
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_default();

    let mut select = format!("SELECT {id_col}");
    for col in [
        input_col,
        output_col,
        cache_read_col,
        cache_write_col,
        reasoning_col,
    ] {
        select.push_str(", ");
        select.push_str(col.unwrap_or("NULL"));
    }
    select.push_str(" FROM sessions");

    let mtime = file_mtime_secs(path);
    let mut stmt = conn.prepare(&select)?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<i64>>(1)?.unwrap_or(0),
            row.get::<_, Option<i64>>(2)?.unwrap_or(0),
            row.get::<_, Option<i64>>(3)?.unwrap_or(0),
            row.get::<_, Option<i64>>(4)?.unwrap_or(0),
            row.get::<_, Option<i64>>(5)?.unwrap_or(0),
        ))
    })?;

    let mut changed = 0usize;
    for row in rows {
        let (session_id, cur_input, cur_output, cur_cache_read, cur_cache_write, cur_reasoning) =
            row?;

        let wm = watermarks.entry(session_id.clone()).or_default();
        let delta_input = cur_input.saturating_sub(wm.input);
        let delta_output = cur_output.saturating_sub(wm.output);
        let delta_cache_read = cur_cache_read.saturating_sub(wm.cache_read);
        let delta_cache_write = cur_cache_write.saturating_sub(wm.cache_write);
        let delta_reasoning = cur_reasoning.saturating_sub(wm.reasoning);

        if delta_input > 0 || delta_output > 0 || delta_cache_read > 0 || delta_cache_write > 0 {
            let created_at = wm.ts.unwrap_or(mtime).max(0);
            let disjoint_input = delta_input.saturating_sub(delta_cache_read + delta_cache_write);
            let priced = compute_turn_cost(
                "unknown",
                disjoint_input,
                delta_cache_read,
                delta_cache_write,
                delta_output,
            );

            let turn = CopilotTurnInsert {
                dedup_key: format!("desktop:{session_id}:{}", wm.seq),
                source_kind: "desktop".to_string(),
                session_id: session_id.clone(),
                project_key: "copilot-desktop".to_string(),
                project_path: None,
                project_label: None,
                model: "unknown".to_string(),
                created_at,
                created_at_ms: created_at.saturating_mul(1000),
                input_tokens: disjoint_input,
                output_tokens: delta_output,
                cache_read_tokens: delta_cache_read,
                cache_write_tokens: delta_cache_write,
                reasoning_tokens: delta_reasoning,
                duration_ms: None,
                cost_usd: priced.cost_usd,
                premium_multiplier: None,
                priced: priced.priced,
                pricing_version: PRICING_VERSION,
                source_path: Some(path_str.clone()),
            };

            if db.copilot_insert_or_ignore_turn(&turn)? {
                changed += 1;
            }
            wm.seq += 1;
        }

        // Advance the watermark to the freshly observed cumulative counters.
        wm.input = cur_input;
        wm.output = cur_output;
        wm.cache_read = cur_cache_read;
        wm.cache_write = cur_cache_write;
        wm.reasoning = cur_reasoning;
        wm.ts = Some(mtime);
    }

    let state_json = serde_json::to_string(&watermarks).ok();
    db.copilot_upsert_file_state(&crate::models::CopilotFileState {
        path: path_str,
        source_kind: "desktop".to_string(),
        size: fs::metadata(path).map(|m| m.len() as i64).unwrap_or(0),
        mtime,
        offset: 0,
        state_json,
        last_scanned_at: chrono::Utc::now().timestamp(),
        parse_errors: existing_state.map(|st| st.parse_errors).unwrap_or(0),
        missing_since: None,
    })?;

    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copilot::parser::{scan_stream_files, PER_CYCLE_BYTE_BUDGET};
    use tempfile::TempDir;

    fn test_db() -> (TempDir, Db) {
        let dir = TempDir::new().expect("tempdir");
        let db = Db::open(&dir.path().join("test.db")).expect("db open");
        (dir, db)
    }

    fn write_events(root: &Path, session_id: &str, lines: &[&str]) {
        let dir = root.join("session-state").join(session_id);
        fs::create_dir_all(&dir).expect("mkdir session-state");
        let body = lines.iter().map(|l| format!("{l}\n")).collect::<String>();
        fs::write(dir.join("events.jsonl"), body).expect("write events");
    }

    #[test]
    fn subtracts_cache_tokens_and_prices_nano_aiu_exactly() {
        let (_dir, db) = test_db();
        let root = TempDir::new().expect("root");
        let ts_ms = chrono::Utc::now().timestamp_millis();

        write_events(
            root.path(),
            "sess-cli-1",
            &[
                r#"{"type":"session.start","cwd":"/work/app"}"#,
                r#"{"type":"session.model_change","model":"gpt-4o"}"#,
                &format!(
                    r#"{{"type":"session.usage_record","timestamp":{ts},"inputTokens":1000,"cacheReadTokens":300,"cacheWriteTokens":100,"outputTokens":200,"reasoningTokens":40,"duration":1500,"cost":1.0,"copilotUsage":{{"totalNanoAiu":5000000000}}}}"#,
                    ts = ts_ms
                ),
            ],
        );

        let files = discover_cli_files(root.path());
        assert_eq!(files.len(), 1);
        let outcome = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan");
        assert_eq!(outcome.turns_changed, 1);

        let now = chrono::Utc::now().timestamp();
        let range = db
            .copilot_usage_range(now - 86_400, now + 86_400, "day")
            .expect("range");
        assert_eq!(range.totals.turns, 1);
        // Disjoint input: 1000 - (300 + 100) = 600.
        assert_eq!(range.totals.new_input_tokens, 600);
        assert_eq!(range.totals.cache_read_tokens, 300);
        assert_eq!(range.totals.cache_write_tokens, 100);
        assert_eq!(range.totals.output_tokens, 200);
        assert_eq!(range.totals.reasoning_tokens, 40);

        // totalNanoAiu 5e9 / 1e11 = $0.05 exactly (not the pricing fallback).
        let details = db
            .copilot_details(now - 86_400, now + 86_400, "models")
            .expect("details");
        assert_eq!(details.rows.len(), 1);
        assert!((details.rows[0].api_value_usd - 0.05).abs() < 1e-9);
    }

    #[test]
    fn falls_back_to_pricing_without_nano_aiu_and_keeps_multiplier() {
        let (_dir, db) = test_db();
        let root = TempDir::new().expect("root");
        let ts_ms = chrono::Utc::now().timestamp_millis();

        write_events(
            root.path(),
            "sess-cli-2",
            &[
                r#"{"type":"session.model_change","model":"claude-sonnet-4"}"#,
                &format!(
                    r#"{{"type":"session.usage_record","timestamp":{ts},"inputTokens":100,"outputTokens":50,"cost":0.33}}"#,
                    ts = ts_ms
                ),
            ],
        );

        let files = discover_cli_files(root.path());
        let outcome = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan");
        assert_eq!(outcome.turns_changed, 1);

        let now = chrono::Utc::now().timestamp();
        let range = db
            .copilot_usage_range(now - 86_400, now + 86_400, "day")
            .expect("range");
        // claude-sonnet-4: 100 * 3.0 + 50 * 15.0 per M = 0.0003 + 0.00075 = 0.00105
        assert!((range.totals.api_value_usd - 0.00105).abs() < 1e-9);
    }

    #[test]
    fn shutdown_delta_is_ignored_when_usage_records_exist() {
        let (_dir, db) = test_db();
        let root = TempDir::new().expect("root");
        let ts_ms = chrono::Utc::now().timestamp_millis();

        write_events(
            root.path(),
            "sess-cli-3",
            &[
                r#"{"type":"session.model_change","model":"gpt-4o"}"#,
                &format!(
                    r#"{{"type":"session.usage_record","timestamp":{ts},"inputTokens":100,"outputTokens":20}}"#,
                    ts = ts_ms
                ),
                &format!(
                    r#"{{"type":"session.shutdown","timestamp":{ts2},"inputTokens":100,"outputTokens":20}}"#,
                    ts2 = ts_ms + 5000
                ),
            ],
        );

        let files = discover_cli_files(root.path());
        let outcome = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan");
        assert_eq!(outcome.turns_changed, 1);
    }

    /// Creates a fake `session-store.db` with the documented candidate schema.
    fn create_session_store(path: &Path) {
        let conn = Connection::open(path).expect("create store");
        conn.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, model TEXT);
             CREATE TABLE assistant_usage_events (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 session_id TEXT NOT NULL,
                 created_at INTEGER NOT NULL,
                 input_tokens INTEGER NOT NULL DEFAULT 0,
                 output_tokens INTEGER NOT NULL DEFAULT 0,
                 cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                 cache_write_tokens INTEGER NOT NULL DEFAULT 0
             );
             INSERT INTO sessions (id, model) VALUES ('sess-db-1', 'gpt-4o');",
        )
        .expect("create schema");
    }

    fn insert_store_event(path: &Path, ts_ms: i64, input: i64, output: i64) {
        let conn = Connection::open(path).expect("open store");
        conn.execute(
            "INSERT INTO assistant_usage_events (session_id, created_at, input_tokens, output_tokens)
             VALUES ('sess-db-1', ?1, ?2, ?3)",
            rusqlite::params![ts_ms, input, output],
        )
        .expect("insert event");
    }

    #[test]
    fn session_store_dedupes_against_events_within_20ms() {
        let (_dir, db) = test_db();
        let root = TempDir::new().expect("root");
        let ts_ms = chrono::Utc::now().timestamp_millis();

        // events.jsonl turn at T.
        write_events(
            root.path(),
            "sess-db-1",
            &[&format!(
                r#"{{"type":"session.usage_record","timestamp":{ts_ms},"inputTokens":800,"outputTokens":100}}"#
            )],
        );
        let files = discover_cli_files(root.path());
        let r1 = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan events");
        assert_eq!(r1.turns_changed, 1);

        // session-store.db row 10 ms later — same response, must be skipped.
        let store = root.path().join("session-store.db");
        create_session_store(&store);
        insert_store_event(&store, ts_ms + 10, 800, 100);
        let changed = scan_cli_stores(&db, root.path()).expect("scan stores");
        assert_eq!(changed, 0);

        // A row 500 ms away is a genuine separate response and must land.
        insert_store_event(&store, ts_ms + 500, 400, 50);
        let changed2 = scan_cli_stores(&db, root.path()).expect("scan stores 2");
        assert_eq!(changed2, 1);

        let now = chrono::Utc::now().timestamp();
        let range = db
            .copilot_usage_range(now - 86_400, now + 86_400, "day")
            .expect("range");
        assert_eq!(range.totals.turns, 2);
    }

    #[test]
    fn desktop_watermarks_emit_only_new_cumulative_deltas() {
        let (_dir, db) = test_db();
        let root = TempDir::new().expect("root");
        let data_db = root.path().join("data.db");

        {
            let conn = Connection::open(&data_db).expect("create data.db");
            conn.execute_batch(
                "CREATE TABLE sessions (
                    id TEXT PRIMARY KEY,
                    input_tokens INTEGER NOT NULL DEFAULT 0,
                    output_tokens INTEGER NOT NULL DEFAULT 0,
                    cache_read_tokens INTEGER NOT NULL DEFAULT 0
                );
                INSERT INTO sessions (id, input_tokens, output_tokens, cache_read_tokens)
                VALUES ('desk-1', 500, 100, 50);",
            )
            .expect("create + seed");
        }

        // First scan: cumulative counters become the baseline watermark; the
        // first delta (500/100/50 over a zero baseline) is emitted.
        let c1 = scan_cli_stores(&db, root.path()).expect("scan 1");
        assert_eq!(c1, 1);

        // No change since -> no new turns.
        let c2 = scan_cli_stores(&db, root.path()).expect("scan 2");
        assert_eq!(c2, 0);

        // Counters grow -> only the delta is emitted.
        {
            let conn = Connection::open(&data_db).expect("reopen");
            conn.execute(
                "UPDATE sessions SET input_tokens = 800, output_tokens = 250, cache_read_tokens = 50
                 WHERE id = 'desk-1'",
                [],
            )
            .expect("bump counters");
        }
        let c3 = scan_cli_stores(&db, root.path()).expect("scan 3");
        assert_eq!(c3, 1);

        let now = chrono::Utc::now().timestamp();
        let range = db
            .copilot_usage_range(now - 86_400, now + 86_400, "day")
            .expect("range");
        assert_eq!(range.totals.turns, 2);
        // Delta 2: input 800-500=300 raw, minus cache delta 0 -> 300 disjoint;
        // output 150; plus baseline turn 450/100/50.
        assert_eq!(range.totals.output_tokens, 250);
    }

    /// Real CLI 1.0 shapes: payloads nested under `data` / `data.usage`,
    /// RFC-3339 string timestamps, and a fixed historical date.
    #[test]
    fn nested_data_usage_format_emits_turn_with_record_model() {
        let (_dir, db) = test_db();
        let root = TempDir::new().expect("root");

        write_events(
            root.path(),
            "sess-nested-1",
            &[
                r#"{"type":"session.start","data":{"sessionId":"sess-nested-1","context":{"cwd":"/work/app"}},"timestamp":"2026-11-26T10:20:00.000Z"}"#,
                r#"{"type":"session.model_change","data":{"newModel":"auto","previousReasoningEffort":"medium"},"timestamp":"2026-11-26T10:21:00.000Z"}"#,
                r#"{"type":"session.usage_record","data":{"usage":{"model":"gemini-4-hydrogen","inputTokens":85043,"outputTokens":487,"cacheReadTokens":0,"cacheWriteTokens":0,"reasoningTokens":331,"cost":1.0,"duration":6876,"copilotUsage":{"totalNanoAiu":13121700000}}},"id":"evt-1","timestamp":"2026-11-26T10:24:04.259Z"}"#,
            ],
        );

        let files = discover_cli_files(root.path());
        assert_eq!(files.len(), 1);
        let outcome = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan");
        assert_eq!(outcome.turns_changed, 1);

        // Fixed historical date: anchor the query window on it so the test
        // does not depend on when it runs.
        let ts = chrono::DateTime::parse_from_rfc3339("2026-11-26T10:24:04Z")
            .expect("fixed ts")
            .timestamp();
        let range = db
            .copilot_usage_range(ts - 86_400, ts + 86_400, "day")
            .expect("range");
        assert_eq!(range.totals.turns, 1);
        assert_eq!(range.totals.new_input_tokens, 85043);
        assert_eq!(range.totals.output_tokens, 487);
        assert_eq!(range.totals.reasoning_tokens, 331);

        let details = db
            .copilot_details(ts - 86_400, ts + 86_400, "models")
            .expect("details");
        assert_eq!(details.rows.len(), 1);
        // The per-record model wins over the session-level `auto`.
        assert_eq!(details.rows[0].key, "gemini-4-hydrogen");
        // totalNanoAiu 13121700000 / 1e11 = $0.131217 (not the pricing fallback).
        assert!((details.rows[0].api_value_usd - 0.131217).abs() < 1e-9);

        // Nested `data.context.cwd` attributes the turn to its project.
        let projects = db
            .copilot_details(ts - 86_400, ts + 86_400, "projects")
            .expect("projects");
        assert_eq!(projects.rows.len(), 1);
        assert_eq!(projects.rows[0].key, "/work/app");
    }

    /// A `session.shutdown` without prior usage records contributes its
    /// cumulative `accountingSnapshot` exactly once.
    #[test]
    fn nested_shutdown_accounting_snapshot_emits_fallback_turn() {
        let (_dir, db) = test_db();
        let root = TempDir::new().expect("root");

        write_events(
            root.path(),
            "sess-nested-2",
            &[
                r#"{"type":"session.model_change","data":{"newModel":"gpt-4o"},"timestamp":1767225540000}"#,
                r#"{"type":"session.shutdown","data":{"accountingSnapshot":{"totalNanoAiu":20000000000.0,"tokenDetails":{"input":{"tokenCount":1000},"cache_read":{"tokenCount":300},"cache_write":{"tokenCount":100},"output":{"tokenCount":200}}}},"timestamp":1767225600000}"#,
            ],
        );

        let files = discover_cli_files(root.path());
        let outcome = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan");
        assert_eq!(outcome.turns_changed, 1);

        let ts = 1_767_225_600i64; // 2026-01-01T00:00:00Z
        let range = db
            .copilot_usage_range(ts - 86_400, ts + 86_400, "day")
            .expect("range");
        assert_eq!(range.totals.turns, 1);
        // Disjoint input: 1000 - (300 + 100) = 600.
        assert_eq!(range.totals.new_input_tokens, 600);
        assert_eq!(range.totals.cache_read_tokens, 300);
        assert_eq!(range.totals.cache_write_tokens, 100);
        assert_eq!(range.totals.output_tokens, 200);

        let details = db
            .copilot_details(ts - 86_400, ts + 86_400, "models")
            .expect("details");
        assert_eq!(details.rows.len(), 1);
        assert_eq!(details.rows[0].key, "gpt-4o");
        // totalNanoAiu (float) 2e10 / 1e11 = $0.20.
        assert!((details.rows[0].api_value_usd - 0.2).abs() < 1e-9);

        // A second shutdown snapshot for the same session must not count
        // again — the snapshot is cumulative.
        let mut combined = fs::read_to_string(
            root.path()
                .join("session-state")
                .join("sess-nested-2")
                .join("events.jsonl"),
        )
        .expect("read events");
        combined.push_str(
            r#"{"type":"session.shutdown","data":{"accountingSnapshot":{"totalNanoAiu":25000000000.0,"tokenDetails":{"input":{"tokenCount":1200},"cache_read":{"tokenCount":300},"cache_write":{"tokenCount":100},"output":{"tokenCount":240}}}},"timestamp":1767229200000}"#,
        );
        combined.push('\n');
        fs::write(
            root.path()
                .join("session-state")
                .join("sess-nested-2")
                .join("events.jsonl"),
            combined,
        )
        .expect("rewrite events");
        let files = discover_cli_files(root.path());
        let outcome2 = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan 2");
        assert_eq!(outcome2.turns_changed, 0);
        let range2 = db
            .copilot_usage_range(ts - 86_400, ts + 86_400, "day")
            .expect("range 2");
        assert_eq!(range2.totals.turns, 1);
    }

    /// The real `session-store.db` schema: TEXT RFC-3339 `created_at`,
    /// `total_nano_aiu` pricing column, and a `sessions.cwd` for attribution.
    #[test]
    fn session_store_reads_rfc3339_text_timestamps_and_nano_aiu() {
        let (_dir, db) = test_db();
        let root = TempDir::new().expect("root");
        let store = root.path().join("session-store.db");

        let conn = Connection::open(&store).expect("create store");
        conn.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, cwd TEXT, created_at TEXT, updated_at TEXT);
             CREATE TABLE assistant_usage_events (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 session_id TEXT NOT NULL,
                 model TEXT NOT NULL,
                 input_tokens INTEGER,
                 output_tokens INTEGER,
                 cache_read_tokens INTEGER,
                 cache_write_tokens INTEGER,
                 reasoning_tokens INTEGER,
                 total_nano_aiu INTEGER,
                 request_multiplier REAL,
                 duration_ms INTEGER,
                 created_at TEXT DEFAULT (datetime('now'))
             );
             INSERT INTO sessions (id, cwd) VALUES ('sess-rfc-1', '/work/app');
             INSERT INTO assistant_usage_events
                 (session_id, model, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                  reasoning_tokens, total_nano_aiu, request_multiplier, duration_ms, created_at)
             VALUES
                 ('sess-rfc-1', 'gemini-4-hydrogen', 65332, 657, 0, 0, 314, 10292550000, 1.0, 7706,
                  '2026-11-25T15:03:59.931Z');",
        )
        .expect("create schema");

        let changed = scan_cli_stores(&db, root.path()).expect("scan");
        assert_eq!(changed, 1);

        let ts = chrono::DateTime::parse_from_rfc3339("2026-11-25T15:03:59Z")
            .expect("fixed ts")
            .timestamp();
        let range = db
            .copilot_usage_range(ts - 86_400, ts + 86_400, "day")
            .expect("range");
        assert_eq!(range.totals.turns, 1);
        assert_eq!(range.totals.new_input_tokens, 65332);
        assert_eq!(range.totals.output_tokens, 657);
        assert_eq!(range.totals.reasoning_tokens, 314);

        let details = db
            .copilot_details(ts - 86_400, ts + 86_400, "models")
            .expect("details");
        assert_eq!(details.rows.len(), 1);
        assert_eq!(details.rows[0].key, "gemini-4-hydrogen");
        // total_nano_aiu 10292550000 / 1e11 = $0.1029255 (exact store pricing).
        assert!((details.rows[0].api_value_usd - 0.1029255).abs() < 1e-9);

        let projects = db
            .copilot_details(ts - 86_400, ts + 86_400, "projects")
            .expect("projects");
        assert_eq!(projects.rows.len(), 1);
        assert_eq!(projects.rows[0].key, "/work/app");
    }
}
