//! OpenCode transcript scan: watermark-gated, read-only parsing of the shared
//! `opencode.db` store (OpenCode 2.x `session_v2`/`session_message` with a
//! legacy 1.x `session`/`message` fallback), Claude Code / Claude Agent turns
//! excluded at parse time.
//!
//! The scan is incremental: `(size, mtime, wal_size, wal_mtime)` detect file
//! changes, `last_seq` / `last_created_ms` skip already-ingested rows, and
//! `INSERT OR IGNORE` on the dedup key makes overlapping re-reads harmless.

use std::path::Path;

use rusqlite::Connection;
use serde_json::Value;

use crate::{
    db::Db, error::AppError, models::OpenCodeTurnInsert, opencode::credentials, opencode_pricing,
};

/// Upper bound on turns ingested per scan cycle so one huge store cannot
/// block the worker loop. The watermark makes the remainder resumable.
const MAX_TURNS_PER_CYCLE: i64 = 4_000;

#[derive(Debug, Default)]
pub struct ScanReport {
    pub indexing: bool,
    pub turns_changed: usize,
    pub source_kind: Option<String>,
}

/// True when the normalized provider/agent identity identifies Claude Code or
/// Claude Agent. Those turns are recorded by the Claude CLI under
/// `~/.claude/projects` (already tracked by the Claude tab), so indexing them
/// here would double-count. Direct `anthropic` API turns are retained.
pub fn is_claude_agent(provider_id: &str, agent: Option<&str>) -> bool {
    let matches = |value: &str| {
        let normalized = value.trim().to_ascii_lowercase();
        [
            "claude-code",
            "claude_code",
            "claude-agent",
            "claude_agent",
            "claudecode",
        ]
        .contains(&normalized.as_str())
            || normalized.starts_with("claude-code:")
            || normalized.starts_with("claude-agent:")
    };
    matches(provider_id) || agent.is_some_and(matches)
}

fn has_table(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |_| Ok(true),
    )
    .unwrap_or(false)
}

fn table_columns(conn: &Connection, table: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})")) else {
        return out;
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
        return out;
    };
    for row in rows.flatten() {
        out.push(row);
    }
    out
}

fn file_mtime(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|ts| ts.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|dur| dur.as_secs() as i64)
        .unwrap_or(0)
}

fn json_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn json_f64(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn token_count(value: Option<&Value>) -> i64 {
    json_i64(value)
        .or_else(|| json_f64(value).map(|n| n as i64))
        .filter(|n| *n > 0)
        .unwrap_or(0)
}

/// A single parsed assistant turn, ready for dedup-keyed insertion.
struct ParsedTurn {
    dedup_key: String,
    session_id: String,
    provider_id: String,
    model: String,
    created_at: i64,
    created_at_ms: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    reasoning_tokens: i64,
    cost_usd: Option<f64>,
    project_key: String,
    project_path: Option<String>,
    project_label: Option<String>,
}

fn parse_v2_message(
    message_id: &str,
    session_id: &str,
    column_created: i64,
    data: &Value,
    project_worktree: Option<&str>,
    project_name: Option<&str>,
    session_directory: Option<&str>,
) -> Option<ParsedTurn> {
    // Metadata messages (model/agent/location switches) and idle markers
    // carry no usage; require a model and a tokens object so they are skipped.
    let model = data.get("model").filter(|m| m.is_object())?;
    let tokens = data.get("tokens").filter(|t| t.is_object())?;

    let provider_id = model
        .get("providerID")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let model_id = model.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let agent = data.get("agent").and_then(|v| v.as_str());
    if is_claude_agent(&provider_id, agent) {
        return None;
    }

    let created_ms = json_i64(data.get("time").and_then(|t| t.get("created")))
        .or_else(|| {
            // Column fallback: normalize seconds to milliseconds.
            if column_created > 1_000_000_000_000 {
                Some(column_created)
            } else {
                (column_created > 0).then(|| column_created * 1000)
            }
        })
        .unwrap_or(0);

    let cache = tokens.get("cache");
    Some(ParsedTurn {
        dedup_key: format!("opencode:{session_id}:{message_id}"),
        session_id: session_id.to_string(),
        provider_id: provider_id.clone(),
        model: if model_id.is_empty() {
            provider_id
        } else {
            model_id.to_string()
        },
        created_at: created_ms / 1000,
        created_at_ms: created_ms,
        input_tokens: token_count(tokens.get("input")),
        output_tokens: token_count(tokens.get("output")),
        cache_read_tokens: token_count(cache.and_then(|c| c.get("read"))),
        cache_write_tokens: token_count(cache.and_then(|c| c.get("write"))),
        reasoning_tokens: token_count(tokens.get("reasoning")),
        cost_usd: json_f64(data.get("cost")),
        project_key: project_worktree
            .or(project_name)
            .or(session_directory)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("unknown")
            .to_string(),
        project_path: project_worktree.or(session_directory).map(str::to_string),
        project_label: project_name
            .filter(|name| *name != project_worktree.unwrap_or(""))
            .map(str::to_string),
    })
}

fn parse_v1_message(
    message_id: &str,
    session_id: &str,
    column_created: i64,
    data: &Value,
    session_directory: Option<&str>,
) -> Option<ParsedTurn> {
    let role = data.get("role").and_then(|v| v.as_str()).unwrap_or("");
    if !role.eq_ignore_ascii_case("assistant") {
        return None;
    }
    let model = data.get("model").filter(|m| m.is_object());
    let tokens = data.get("tokens").filter(|t| t.is_object())?;

    let provider_id = model
        .and_then(|m| m.get("providerID"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let model_id = model
        .and_then(|m| m.get("modelID"))
        .or_else(|| model.and_then(|m| m.get("id")))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let agent = data.get("agent").and_then(|v| v.as_str());
    if is_claude_agent(&provider_id, agent) {
        return None;
    }

    let created_ms = json_i64(data.get("time").and_then(|t| t.get("created")))
        .or_else(|| {
            if column_created > 1_000_000_000_000 {
                Some(column_created)
            } else {
                (column_created > 0).then(|| column_created * 1000)
            }
        })
        .unwrap_or(0);

    let cache = tokens.get("cache");
    Some(ParsedTurn {
        dedup_key: format!("opencode:{session_id}:{message_id}"),
        session_id: session_id.to_string(),
        provider_id: provider_id.clone(),
        model: if model_id.is_empty() {
            provider_id
        } else {
            model_id.to_string()
        },
        created_at: created_ms / 1000,
        created_at_ms: created_ms,
        input_tokens: token_count(tokens.get("input")),
        output_tokens: token_count(tokens.get("output")),
        cache_read_tokens: token_count(cache.and_then(|c| c.get("read"))),
        cache_write_tokens: token_count(cache.and_then(|c| c.get("write"))),
        reasoning_tokens: token_count(tokens.get("reasoning")),
        cost_usd: json_f64(data.get("cost")),
        project_key: session_directory
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("unknown")
            .to_string(),
        project_path: session_directory.map(str::to_string),
        project_label: None,
    })
}

/// Scans the shared OpenCode store and ingests new assistant turns. Returns
/// `indexing = true` when more rows remain for the next cycle.
pub fn scan_opencode_store(db: &Db, path: &Path, now: i64) -> Result<ScanReport, AppError> {
    let path_str = path.to_string_lossy().to_string();
    let meta = std::fs::metadata(path)?;
    let size = meta.len() as i64;
    let mtime = file_mtime(path);
    let wal_path_str = format!("{path_str}-wal");
    let wal_path = Path::new(&wal_path_str);
    let (wal_size, wal_mtime) = match std::fs::metadata(wal_path) {
        Ok(wal_meta) => (wal_meta.len() as i64, file_mtime(wal_path)),
        Err(_) => (0, 0),
    };

    let stored = db.opencode_file_state(&path_str)?;
    let conn = credentials::open_read_only(path).map_err(AppError::Config)?;

    let source_kind = if has_table(&conn, "session_v2") && has_table(&conn, "session_message") {
        "v2"
    } else if has_table(&conn, "session") && has_table(&conn, "message") {
        "v1"
    } else {
        db.opencode_update_sync(now, 1, 0, false, Some("unsupported OpenCode schema"))?;
        return Ok(ScanReport::default());
    };

    // Watermark gate: an untouched file (including its WAL) needs no rescan.
    let unchanged = stored.as_ref().is_some_and(|s| {
        s.size == size && s.mtime == mtime && s.wal_size == wal_size && s.wal_mtime == wal_mtime
    });
    if unchanged {
        return Ok(ScanReport {
            indexing: false,
            turns_changed: 0,
            source_kind: Some(source_kind.to_string()),
        });
    }

    // Truncation or rewrite resets the incremental watermarks.
    let (last_seq, last_created_ms) = match stored.as_ref() {
        Some(s) if size < s.size || mtime < s.mtime => (-1, 0),
        Some(s) => (s.last_seq, s.last_created_ms),
        None => (-1, 0),
    };
    let prior_errors = stored.as_ref().map(|s| s.parse_errors).unwrap_or(0);

    let mut turns_changed = 0usize;
    let mut scanned = 0i64;
    let mut new_last_seq = last_seq;
    let mut new_last_created_ms = last_created_ms;
    let mut parse_errors = 0i64;

    if source_kind == "v2" {
        let mut stmt = conn
            .prepare(
                "SELECT m.id, m.session_id, m.seq, m.time_created, m.data,
                        s.directory, p.worktree, p.name
                 FROM session_message m
                 JOIN session_v2 s ON s.id = m.session_id
                 LEFT JOIN project p ON p.id = s.project_id
                 WHERE m.type = 'assistant'
                   AND (m.seq > ?1 OR m.time_created > ?2)
                 ORDER BY m.seq ASC, m.id ASC
                 LIMIT ?3",
            )
            .map_err(AppError::Database)?;
        // Lenient timestamp gate: the column unit is not contractual, so
        // compare against seconds; over-fetching is harmless (dedup).
        let ts_gate = last_created_ms / 1000;
        let rows = stmt
            .query_map(
                rusqlite::params![last_seq, ts_gate, MAX_TURNS_PER_CYCLE],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                    ))
                },
            )
            .map_err(AppError::Database)?;

        for row in rows {
            let (message_id, session_id, seq, column_created, data_text, directory, worktree, name) =
                match row {
                    Ok(value) => value,
                    Err(err) => {
                        parse_errors += 1;
                        tracing::debug!(%err, "OpenCode session_message read failed");
                        continue;
                    }
                };
            scanned += 1;
            new_last_seq = new_last_seq.max(seq);

            let Ok(data) = serde_json::from_str::<Value>(&data_text) else {
                parse_errors += 1;
                continue;
            };
            let Some(turn) = parse_v2_message(
                &message_id,
                &session_id,
                column_created,
                &data,
                worktree.as_deref(),
                name.as_deref(),
                directory.as_deref(),
            ) else {
                new_last_created_ms = new_last_created_ms.max(column_created.max(0));
                continue;
            };
            new_last_created_ms = new_last_created_ms.max(turn.created_at_ms);

            let insert = build_insert(&turn, source_kind, &path_str, now);
            if db.opencode_insert_or_ignore_turn(&insert)? {
                turns_changed += 1;
            }
        }
    } else {
        let session_columns = table_columns(&conn, "session");
        let directory_column = ["directory", "parent_directory", "path"]
            .into_iter()
            .find(|candidate| session_columns.contains(&candidate.to_string()));

        let mut directory_by_session: std::collections::HashMap<String, Option<String>> =
            Default::default();
        let directory_query =
            directory_column.map(|column| format!("SELECT {column} FROM session WHERE id = ?1"));

        let mut stmt = conn
            .prepare(
                "SELECT m.id, m.session_id, m.time_created, m.data
                 FROM message m
                 ORDER BY m.id ASC
                 LIMIT ?1",
            )
            .map_err(AppError::Database)?;
        let rows = stmt
            .query_map([MAX_TURNS_PER_CYCLE], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(AppError::Database)?;

        for row in rows {
            let (message_id, session_id, column_created, data_text) = match row {
                Ok(value) => value,
                Err(err) => {
                    parse_errors += 1;
                    tracing::debug!(%err, "OpenCode 1.x message read failed");
                    continue;
                }
            };
            scanned += 1;
            // Lenient watermark: skip rows clearly older than the watermark;
            // dedup makes the overlap harmless.
            if column_created > 0 && column_created <= last_created_ms / 1000 {
                continue;
            }

            let Ok(data) = serde_json::from_str::<Value>(&data_text) else {
                parse_errors += 1;
                continue;
            };
            let directory = directory_query.as_ref().and_then(|sql| {
                if let Some(cached) = directory_by_session.get(&session_id) {
                    return cached.clone();
                }
                let value = conn
                    .query_row(sql, [&session_id], |row| row.get::<_, Option<String>>(0))
                    .ok()
                    .flatten();
                directory_by_session.insert(session_id.clone(), value.clone());
                value
            });
            let Some(turn) = parse_v1_message(
                &message_id,
                &session_id,
                column_created,
                &data,
                directory.as_deref(),
            ) else {
                new_last_created_ms = new_last_created_ms.max(column_created.max(0));
                continue;
            };
            new_last_created_ms = new_last_created_ms.max(turn.created_at_ms);

            let insert = build_insert(&turn, source_kind, &path_str, now);
            if db.opencode_insert_or_ignore_turn(&insert)? {
                turns_changed += 1;
            }
        }
    }

    let indexing = scanned >= MAX_TURNS_PER_CYCLE;
    let files_pending = usize::from(indexing);

    // Mark previously-seen stores that are no longer the resolved path as
    // missing; rows missing > 7 days are pruned. Turns are never deleted.
    db.opencode_mark_missing_file_states(std::slice::from_ref(&path_str), now)?;
    db.opencode_upsert_file_state(&crate::models::OpenCodeFileState {
        path: path_str,
        source_kind: source_kind.to_string(),
        size,
        mtime,
        wal_size,
        wal_mtime,
        last_seq: new_last_seq,
        last_created_ms: new_last_created_ms,
        state_json: None,
        last_scanned_at: now,
        parse_errors: prior_errors + parse_errors,
        missing_since: None,
    })?;
    db.opencode_update_sync(now, 1, files_pending, indexing, None)?;

    Ok(ScanReport {
        indexing,
        turns_changed,
        source_kind: Some(source_kind.to_string()),
    })
}

fn build_insert(
    turn: &ParsedTurn,
    source_kind: &str,
    source_path: &str,
    _now: i64,
) -> OpenCodeTurnInsert {
    // Prefer the native OpenCode cost; fall back to static pricing only when
    // the store reported none and the model is not a free tier.
    let (cost_usd, priced) = match turn.cost_usd {
        Some(cost) => (cost, true),
        None if opencode_pricing::is_free_model(&turn.model) => (0.0, false),
        None => {
            let priced = opencode_pricing::compute_turn_cost(
                &turn.model,
                turn.input_tokens,
                turn.output_tokens,
                turn.cache_read_tokens,
                turn.cache_write_tokens,
            );
            (priced.cost_usd, priced.priced)
        }
    };

    OpenCodeTurnInsert {
        dedup_key: turn.dedup_key.clone(),
        source_kind: source_kind.to_string(),
        provider_id: turn.provider_id.clone(),
        session_id: turn.session_id.clone(),
        project_key: turn.project_key.clone(),
        project_path: turn.project_path.clone(),
        project_label: turn.project_label.clone(),
        model: turn.model.clone(),
        created_at: turn.created_at,
        created_at_ms: turn.created_at_ms,
        input_tokens: turn.input_tokens,
        output_tokens: turn.output_tokens,
        cache_read_tokens: turn.cache_read_tokens,
        cache_write_tokens: turn.cache_write_tokens,
        reasoning_tokens: turn.reasoning_tokens,
        cost_usd,
        priced,
        pricing_version: opencode_pricing::PRICING_VERSION,
        source_path: Some(source_path.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_agent_aliases_are_excluded() {
        for provider in [
            "claude-code",
            "claude_code",
            "claude-agent",
            "claude_agent",
            "claudecode",
            "Claude-Code",
            "claude-code:anthropic",
            "claude-agent:bedrock",
        ] {
            assert!(
                is_claude_agent(provider, None),
                "{provider} must be excluded"
            );
        }
        assert!(is_claude_agent("anthropic", Some("claude-agent")));
        assert!(!is_claude_agent("anthropic", None));
        assert!(!is_claude_agent("opencode", None));
        assert!(!is_claude_agent("opencode-go", Some("build")));
        assert!(!is_claude_agent("openai", None));
    }

    #[test]
    fn v2_messages_map_tokens_cost_and_skip_metadata() {
        let data = serde_json::json!({
            "time": { "created": 1_700_000_123_456i64 },
            "agent": "build",
            "model": { "id": "claude-sonnet-4-5", "providerID": "anthropic" },
            "cost": 0.0123,
            "tokens": {
                "input": 100, "output": 50, "reasoning": 10,
                "cache": { "read": 1000, "write": 200 }
            },
            "finish": "stop"
        });
        let turn = parse_v2_message(
            "msg_1",
            "ses_1",
            1_700_000_123,
            &data,
            Some("/repo"),
            Some("Repo"),
            None,
        )
        .expect("assistant turn");
        assert_eq!(turn.dedup_key, "opencode:ses_1:msg_1");
        assert_eq!(turn.provider_id, "anthropic");
        assert_eq!(turn.model, "claude-sonnet-4-5");
        assert_eq!(turn.created_at_ms, 1_700_000_123_456);
        assert_eq!(turn.created_at, 1_700_000_123);
        assert_eq!(turn.input_tokens, 100);
        assert_eq!(turn.output_tokens, 50);
        assert_eq!(turn.reasoning_tokens, 10);
        assert_eq!(turn.cache_read_tokens, 1000);
        assert_eq!(turn.cache_write_tokens, 200);
        assert_eq!(turn.cost_usd, Some(0.0123));
        assert_eq!(turn.project_key, "/repo");
        assert_eq!(turn.project_path.as_deref(), Some("/repo"));
        assert_eq!(turn.project_label.as_deref(), Some("Repo"));

        // Metadata/switch rows carry no tokens object.
        let metadata = serde_json::json!({ "agent": "plan" });
        assert!(parse_v2_message("msg_2", "ses_1", 0, &metadata, None, None, None).is_none());

        // Claude Code turns are excluded even with full usage.
        let claude = serde_json::json!({
            "time": { "created": 1_700_000_000_000i64 },
            "model": { "id": "claude-sonnet-4-5", "providerID": "claude-code" },
            "tokens": { "input": 1, "output": 1 }
        });
        assert!(parse_v2_message("msg_3", "ses_1", 0, &claude, None, None, None).is_none());
    }

    #[test]
    fn v1_messages_require_assistant_role() {
        let assistant = serde_json::json!({
            "role": "assistant",
            "time": { "created": 1_700_000_000_000i64 },
            "model": { "providerID": "opencode", "modelID": "opencode/gpt-5" },
            "tokens": { "input": 5, "output": 6 }
        });
        let turn = parse_v1_message("msg_1", "ses_1", 1_700_000_000, &assistant, Some("/repo"))
            .expect("assistant turn");
        assert_eq!(turn.model, "opencode/gpt-5");
        assert_eq!(turn.input_tokens, 5);

        let user = serde_json::json!({ "role": "user", "tokens": { "input": 1 } });
        assert!(parse_v1_message("msg_2", "ses_1", 0, &user, None).is_none());
    }
}
