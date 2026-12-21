//! Read-only Mistral Vibe session indexer.
//!
//! Scans `$VIBE_HOME/logs/session/` (default `~/.vibe/logs/session/`) for
//! Vibe 3.x unified `unified/<session>/generations/<gen>/projection-state.json`
//! snapshots, `session_*/meta.json` files, and legacy flat `*.json` session
//! exports. Vibe writes cumulative counters that grow in place, so each
//! session maps to one `mistral_turns` row keyed by `mistral:session:<session_id>`
//! and is upserted on every rescan. Only the latest unified generation is
//! indexed, so growing sessions never double-count.
//!
//! CRITICAL INVARIANT (verified against token-monitor): in Vibe 2.x,
//! `stats.session_prompt_tokens` ALREADY INCLUDES `stats.session_cached_tokens`.
//! Uncached input is always `prompt.saturating_sub(cached)`; cached tokens are
//! never added back onto prompt tokens.

use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::Deserialize;

use crate::{
    claude::parser::derive_project_label,
    db::Db,
    error::AppError,
    mistral_pricing::{compute_session_cost, PRICING_VERSION},
    models::{MistralFileState, MistralTurnInsert},
};

pub const PER_CYCLE_BYTE_BUDGET: u64 = 16 * 1024 * 1024; // 16 MiB

pub fn home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

/// Resolves `$VIBE_HOME` (default `~/.vibe`).
pub fn resolve_vibe_home() -> Option<PathBuf> {
    if let Ok(home) = std::env::var("VIBE_HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    home_dir().map(|h| h.join(".vibe"))
}

/// Resolves the Vibe session log directory.
/// Order: explicit `mistral_vibe_config_dir` setting (used as the session
/// directory itself) -> `$VIBE_HOME/logs/session` -> `~/.vibe/logs/session`.
pub fn resolve_session_root(configured_dir: &str) -> Option<PathBuf> {
    let trimmed = configured_dir.trim();
    if !trimmed.is_empty() {
        return Some(PathBuf::from(trimmed));
    }
    resolve_vibe_home().map(|h| h.join("logs").join("session"))
}

pub fn is_vibe_detected(root: &Path) -> bool {
    root.is_dir()
}

#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    pub path: PathBuf,
    pub path_str: String,
    pub size: i64,
    pub mtime: i64,
}

#[derive(Debug, Default)]
pub struct ScanReport {
    pub detected: bool,
    pub files_seen: usize,
    pub files_pending: usize,
    pub indexing: bool,
    pub turns_changed: usize,
    pub parse_errors: usize,
}

/// Discovers `session_*/meta.json` and legacy flat `*.json` session files,
/// plus the latest unified-layout generation snapshot per session.
pub fn discover_session_files(root: &Path) -> Vec<DiscoveredFile> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return out;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };

        if meta.is_dir() {
            let meta_json = path.join("meta.json");
            if let Ok(file_meta) = fs::metadata(&meta_json) {
                if file_meta.is_file() {
                    out.push(discovered(&meta_json));
                }
            }
        } else if meta.is_file() && path.extension().and_then(|e| e.to_str()) == Some("json") {
            out.push(discovered(&path));
        }
    }

    // Vibe 3.x unified layout: `unified/<session>/generations/<gen>/` snapshots.
    // Only the latest generation carries the current cumulative counters, so
    // older generations are never indexed (no double counting).
    if let Ok(sessions) = fs::read_dir(root.join("unified")) {
        for session in sessions.flatten() {
            let Some(generation) = latest_generation(&session.path()) else {
                continue;
            };
            let projection = generation.join("projection-state.json");
            if projection.is_file() {
                out.push(discovered(&projection));
            }
        }
    }

    out
}

/// The newest generation directory (zero-padded names sort lexicographically).
fn latest_generation(session_dir: &Path) -> Option<PathBuf> {
    let mut best: Option<PathBuf> = None;
    for entry in fs::read_dir(session_dir.join("generations"))
        .ok()?
        .flatten()
    {
        let path = entry.path();
        if path.is_dir() && best.as_ref().is_none_or(|best| path > *best) {
            best = Some(path);
        }
    }
    best
}

fn discovered(path: &Path) -> DiscoveredFile {
    let size = fs::metadata(path).map(|m| m.len() as i64).unwrap_or(0);
    let mtime = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    DiscoveredFile {
        path_str: path.to_string_lossy().to_string(),
        path: path.to_path_buf(),
        size,
        mtime,
    }
}

/// Scans the Vibe session root, upserting changed sessions and pruning
/// vanished file states. Read-only with respect to Vibe's own storage.
pub fn scan_session_root(db: &Db, root: &Path, now: i64) -> Result<ScanReport, AppError> {
    if !is_vibe_detected(root) {
        return Ok(ScanReport {
            detected: false,
            ..Default::default()
        });
    }

    let files = discover_session_files(root);
    let files_seen = files.len();
    let seen_paths: Vec<String> = files.iter().map(|f| f.path_str.clone()).collect();
    db.mistral_mark_missing_file_states(&seen_paths, now)?;

    // Build prioritized scan queue:
    // 0: never scanned (last_scanned_at == 0), newest mtime first
    // 1: changed (size or mtime differs), newest mtime first
    let mut queue: Vec<(u8, DiscoveredFile, Option<MistralFileState>)> = Vec::new();
    for file in files {
        let state = db.mistral_file_state(&file.path_str)?;
        match state {
            None => queue.push((0, file, None)),
            Some(ref s) if s.last_scanned_at == 0 => queue.push((0, file, state)),
            Some(ref s) if s.size != file.size || s.mtime != file.mtime => {
                queue.push((1, file, state))
            }
            Some(_) => {}
        }
    }

    queue.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.mtime.cmp(&a.1.mtime)));

    let mut bytes_budget_left = PER_CYCLE_BYTE_BUDGET;
    let mut turns_changed = 0usize;
    let mut total_parse_errors = 0usize;
    let mut processed_count = 0usize;

    for (_priority, file, stored_opt) in &queue {
        if bytes_budget_left == 0 {
            break;
        }
        processed_count += 1;

        let res = scan_single_file(db, file, stored_opt.as_ref(), now, bytes_budget_left)?;
        bytes_budget_left = bytes_budget_left.saturating_sub(res.bytes_read);
        turns_changed += res.turns_changed;
        total_parse_errors += res.parse_errors;
    }

    let files_pending = queue.len().saturating_sub(processed_count);
    let indexing = files_pending > 0;

    db.mistral_update_sync(now, files_seen, files_pending, indexing, None)?;

    Ok(ScanReport {
        detected: true,
        files_seen,
        files_pending,
        indexing,
        turns_changed,
        parse_errors: total_parse_errors,
    })
}

struct FileScanResult {
    bytes_read: u64,
    turns_changed: usize,
    parse_errors: usize,
}

fn scan_single_file(
    db: &Db,
    file: &DiscoveredFile,
    stored: Option<&MistralFileState>,
    now: i64,
    _bytes_budget: u64,
) -> Result<FileScanResult, AppError> {
    let stored_errors = stored.map(|s| s.parse_errors).unwrap_or(0);

    let raw = match fs::read_to_string(&file.path) {
        Ok(text) => text,
        Err(_) => {
            // Vanished or unreadable between discovery and read: keep the
            // watermark so the next scan retries, and count the error.
            db.mistral_upsert_file_state(&MistralFileState {
                path: file.path_str.clone(),
                source_kind: String::new(),
                size: file.size,
                mtime: file.mtime,
                last_scanned_at: now,
                parse_errors: stored_errors + 1,
                missing_since: stored.and_then(|s| s.missing_since),
            })?;
            return Ok(FileScanResult {
                bytes_read: 0,
                turns_changed: 0,
                parse_errors: 1,
            });
        }
    };
    let bytes_read = raw.len() as u64;

    let parsed = parse_session_file(&raw, &file.path_str, file.mtime);

    let Some(turn) = parsed else {
        // Valid JSON without usage data (or malformed): record the watermark,
        // never fail the whole scan over one file.
        let parse_errors = if parsed.is_none() && !raw.trim().is_empty() {
            // Distinguish "no usage" (valid) from malformed JSON (error).
            if serde_json::from_str::<serde_json::Value>(&raw).is_err() {
                stored_errors + 1
            } else {
                stored_errors
            }
        } else {
            stored_errors
        };
        db.mistral_upsert_file_state(&MistralFileState {
            path: file.path_str.clone(),
            source_kind: String::new(),
            size: file.size,
            mtime: file.mtime,
            last_scanned_at: now,
            parse_errors,
            missing_since: stored.and_then(|s| s.missing_since),
        })?;
        let parse_errors = if parse_errors > stored_errors { 1 } else { 0 };
        return Ok(FileScanResult {
            bytes_read,
            turns_changed: 0,
            parse_errors,
        });
    };

    // Attribute the growth since the previous scan to the current hour so
    // long-lived sessions spread their usage across the hours it happened.
    let (prev_input, prev_output, prev_cache_read, prev_cache_write) = db
        .mistral_turn_counters(&turn.dedup_key)?
        .unwrap_or((0, 0, 0, 0));
    let delta_input = turn.input_tokens.saturating_sub(prev_input);
    let delta_output = turn.output_tokens.saturating_sub(prev_output);
    let delta_cache_read = turn.cache_read_tokens.saturating_sub(prev_cache_read);
    let delta_cache_write = turn.cache_write_tokens.saturating_sub(prev_cache_write);
    if delta_input + delta_output + delta_cache_read + delta_cache_write > 0 {
        db.mistral_record_hourly_delta(
            &turn.session_id,
            (now / 3600) * 3600,
            delta_input,
            delta_output,
            delta_cache_read,
            delta_cache_write,
        )?;
    }

    db.mistral_upsert_turn(&turn)?;
    db.mistral_upsert_file_state(&MistralFileState {
        path: file.path_str.clone(),
        source_kind: turn.source_kind.clone(),
        size: file.size,
        mtime: file.mtime,
        last_scanned_at: now,
        parse_errors: stored_errors,
        missing_since: stored.and_then(|s| s.missing_since),
    })?;

    Ok(FileScanResult {
        bytes_read,
        turns_changed: 1,
        parse_errors: 0,
    })
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Lenient epoch deserializer: accepts unix seconds (or millis if >= 1e12),
/// a numeric string, or an RFC 3339 timestamp.
fn deserialize_opt_epoch<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(None);
    }
    Ok(Some(parse_time_value(&value)))
}

fn parse_time_value(value: &serde_json::Value) -> i64 {
    match value {
        serde_json::Value::Number(n) => {
            let raw = n.as_i64().unwrap_or(0);
            normalize_epoch(raw)
        }
        serde_json::Value::String(s) => {
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
                return dt.timestamp();
            }
            if let Ok(raw) = s.trim().parse::<i64>() {
                return normalize_epoch(raw);
            }
            0
        }
        _ => 0,
    }
}

/// Values >= 1e12 are treated as milliseconds; otherwise as unix seconds.
fn normalize_epoch(raw: i64) -> i64 {
    if raw >= 1_000_000_000_000 {
        raw / 1000
    } else {
        raw
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
struct VibeEnvironment {
    working_directory: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct VibeConfig {
    active_model: Option<String>,
    model_name: Option<String>,
}

/// Vibe 3.x `token_usage` block.
#[derive(Debug, Clone, Deserialize, Default)]
struct VibeTokenUsage {
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    total_tokens: Option<i64>,
    cached_input_tokens: Option<i64>,
}

/// Vibe 2.x cumulative `stats` block.
#[derive(Debug, Clone, Deserialize, Default)]
struct VibeStats {
    session_prompt_tokens: Option<i64>,
    session_completion_tokens: Option<i64>,
    session_cached_tokens: Option<i64>,
}

/// Legacy flat export: the session object wrapped in a top-level `metadata`.
#[derive(Debug, Clone, Deserialize, Default)]
struct VibeLegacyMeta {
    session_id: Option<String>,
    title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_epoch")]
    start_time: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_opt_epoch")]
    end_time: Option<i64>,
    environment: Option<VibeEnvironment>,
    origin_directory: Option<String>,
    config: Option<VibeConfig>,
    token_usage: Option<VibeTokenUsage>,
    stats: Option<VibeStats>,
    model: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct VibeMeta {
    session_id: Option<String>,
    title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_epoch")]
    start_time: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_opt_epoch")]
    end_time: Option<i64>,
    environment: Option<VibeEnvironment>,
    origin_directory: Option<String>,
    config: Option<VibeConfig>,
    token_usage: Option<VibeTokenUsage>,
    stats: Option<VibeStats>,
    model: Option<String>,
    metadata: Option<VibeLegacyMeta>,
}

/// Parses one session file into a [`MistralTurnInsert`], or `None` when the
/// JSON is malformed or carries no usage data. The source kind (unified /
/// v3 / v2 / legacy) is derived from the JSON content; `path_str` anchors
/// missing timestamps and project keys.
pub fn parse_session_file(raw: &str, path_str: &str, mtime_secs: i64) -> Option<MistralTurnInsert> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;

    // Vibe 3.x unified layout: projection-state snapshots carry the session
    // cumulative counters in camelCase under `snapshot.session`.
    if value
        .get("snapshot")
        .and_then(|snapshot| snapshot.get("session"))
        .is_some()
    {
        return parse_unified_session(&value, path_str, mtime_secs);
    }

    let meta: VibeMeta = serde_json::from_value(value).ok()?;

    // Legacy flat exports unwrap their top-level `metadata` object.
    let (legacy, source_kind) = if let Some(inner) = meta.metadata {
        (Some(inner), "vibe_legacy")
    } else if meta.stats.is_some() {
        (None, "vibe_v2")
    } else if meta.token_usage.is_some() {
        (None, "vibe_v3")
    } else {
        return None; // Valid JSON without usage data.
    };

    let stats = legacy
        .as_ref()
        .and_then(|l| l.stats.clone())
        .or(meta.stats.clone());
    let token_usage = legacy
        .as_ref()
        .and_then(|l| l.token_usage.clone())
        .or(meta.token_usage.clone());
    let session_id = legacy
        .as_ref()
        .and_then(|l| l.session_id.clone())
        .or(meta.session_id)
        .unwrap_or_else(|| fallback_id(path_str).to_string());
    let title = legacy.as_ref().and_then(|l| l.title.clone()).or(meta.title);
    let start_time = legacy
        .as_ref()
        .and_then(|l| l.start_time)
        .or(meta.start_time);
    let end_time = legacy.as_ref().and_then(|l| l.end_time).or(meta.end_time);
    let environment = legacy
        .as_ref()
        .and_then(|l| l.environment.clone())
        .or(meta.environment);
    let origin_directory = legacy
        .as_ref()
        .and_then(|l| l.origin_directory.clone())
        .or(meta.origin_directory);
    let config = legacy
        .as_ref()
        .and_then(|l| l.config.clone())
        .or(meta.config);
    let model_field = legacy.as_ref().and_then(|l| l.model.clone()).or(meta.model);

    let (input_tokens, output_tokens, cache_read_tokens) = match (&stats, &token_usage) {
        // Vibe 2.x / legacy: prompt tokens ALREADY include cached tokens.
        (Some(s), None) => {
            let prompt = s.session_prompt_tokens.unwrap_or(0).max(0);
            let cached = s.session_cached_tokens.unwrap_or(0).max(0);
            (
                prompt.saturating_sub(cached),
                s.session_completion_tokens.unwrap_or(0).max(0),
                cached,
            )
        }
        (Some(_s), Some(t)) => {
            // Both blocks present (hybrid export): prefer the v3 token_usage
            // accounting, which is already disjoint.
            let input = t.input_tokens.unwrap_or(0).max(0);
            let cached = t.cached_input_tokens.unwrap_or(0).max(0);
            let output = t.output_tokens.unwrap_or(0).max(0);
            let total = t.total_tokens.unwrap_or(0);
            if input >= cached && input + output == total {
                (input - cached, output, cached)
            } else {
                (input, output, cached)
            }
        }
        (None, Some(t)) => {
            // Vibe 3.x: disjoint input/cached with a consistency check.
            let input = t.input_tokens.unwrap_or(0).max(0);
            let cached = t.cached_input_tokens.unwrap_or(0).max(0);
            let output = t.output_tokens.unwrap_or(0).max(0);
            let total = t.total_tokens.unwrap_or(0);
            if input >= cached && input + output == total {
                (input - cached, output, cached)
            } else {
                (input, output, cached)
            }
        }
        (None, None) => return None,
    };

    let model = config
        .as_ref()
        .and_then(|c| c.model_name.as_deref())
        .or_else(|| config.as_ref().and_then(|c| c.active_model.as_deref()))
        .or(model_field.as_deref())
        .unwrap_or("unknown")
        .to_string();

    let project_path = environment
        .as_ref()
        .and_then(|e| e.working_directory.as_deref())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            origin_directory
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string());

    Some(finalize_turn(
        source_kind,
        session_id,
        title,
        project_path,
        model,
        start_time,
        end_time,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        path_str,
        mtime_secs,
    ))
}

/// Vibe 3.x unified projection-state: session cumulative counters live in
/// `snapshot.session.tokenUsage` (camelCase). Prompt tokens already include
/// cached tokens (same accounting as the v3 meta `token_usage` block), and
/// the consistency contract matches: when `input >= cached` and
/// `input + output == total`, the cached portion is split out as disjoint.
fn parse_unified_session(
    value: &serde_json::Value,
    path_str: &str,
    mtime_secs: i64,
) -> Option<MistralTurnInsert> {
    let session = value.get("snapshot")?.get("session")?;
    let usage = session.get("tokenUsage")?;

    let counter = |key: &str| {
        usage
            .get(key)
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0)
            .max(0)
    };
    let input = counter("inputTokens");
    let output = counter("outputTokens");
    let total = counter("totalTokens");
    let cached = counter("cachedInputTokens");
    if input == 0 && output == 0 && cached == 0 && total == 0 {
        return None; // Session exists but carries no usage yet.
    }

    let (input_tokens, cache_read_tokens) = if input >= cached && input + output == total {
        (input - cached, cached)
    } else {
        (input, cached)
    };

    let session_id = value
        .get("session_id")
        .and_then(serde_json::Value::as_str)
        .or_else(|| session.get("id").and_then(serde_json::Value::as_str))
        .map(str::to_string)
        .unwrap_or_else(|| fallback_id(path_str).to_string());
    let title = session
        .get("title")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            session
                .get("preview")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        });
    let start_time = session
        .get("createdAt")
        .map(parse_time_value)
        .filter(|t| *t > 0);
    let end_time = session
        .get("updatedAt")
        .map(parse_time_value)
        .filter(|t| *t > 0);

    let agent_config = value
        .get("session_api")
        .and_then(|api| api.get("agent_config"));
    let model = agent_config
        .and_then(|config| config.get("completion"))
        .and_then(|completion| completion.get("model"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| "unknown".to_string());
    let project_path = agent_config
        .and_then(|config| config.get("workdir"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "unknown".to_string());

    Some(finalize_turn(
        "vibe_unified",
        session_id,
        title,
        project_path,
        model,
        start_time,
        end_time,
        input_tokens,
        output,
        cache_read_tokens,
        path_str,
        mtime_secs,
    ))
}

/// Shared tail of both parse paths: project labelling, timestamp fallbacks,
/// pricing, and the dedup-keyed turn insert.
#[allow(clippy::too_many_arguments)]
fn finalize_turn(
    source_kind: &str,
    session_id: String,
    title: Option<String>,
    project_path: String,
    model: String,
    start_time: Option<i64>,
    end_time: Option<i64>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    path_str: &str,
    mtime_secs: i64,
) -> MistralTurnInsert {
    let project_label = derive_project_label(Some(&project_path), &project_path);
    let created_at = start_time.filter(|t| *t > 0).unwrap_or(mtime_secs);
    let updated_at = end_time
        .filter(|t| *t > 0)
        .unwrap_or_else(|| mtime_secs.max(created_at));
    let priced = compute_session_cost(&model, input_tokens, output_tokens, cache_read_tokens);

    MistralTurnInsert {
        dedup_key: format!("mistral:session:{session_id}"),
        source_kind: source_kind.to_string(),
        session_id,
        session_title: title.filter(|t| !t.trim().is_empty()),
        project_key: project_path.clone(),
        project_path: Some(project_path),
        project_label: Some(project_label),
        model,
        created_at,
        updated_at,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens: 0,
        cost_usd: priced.cost_usd,
        priced: priced.priced,
        pricing_version: PRICING_VERSION,
        source_path: Some(path_str.to_string()),
    }
}

fn fallback_id(path_str: &str) -> &str {
    let path = Path::new(path_str);
    if let Some(parent) = path.parent() {
        if let Some(dir) = parent.file_name().and_then(|n| n.to_str()) {
            if dir.starts_with("session_") {
                return dir;
            }
        }
    }
    path.file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    const VIBE_V2_META: &str = r#"{
        "session_id": "sess-v2",
        "title": "Refactor parser",
        "start_time": 1766300000,
        "end_time": 1766303600,
        "model": "codestral-latest",
        "environment": { "working_directory": "/home/user/tokenflow" },
        "stats": {
            "session_prompt_tokens": 1000,
            "session_completion_tokens": 200,
            "session_cached_tokens": 400,
            "session_total_tokens": 1200
        }
    }"#;

    const VIBE_V3_META: &str = r#"{
        "session_id": "sess-v3",
        "title": "Plan rollout",
        "start_time": "2026-12-21T10:00:00Z",
        "end_time": "2026-12-21T11:00:00Z",
        "environment": { "working_directory": "/home/user/tokenflow" },
        "config": { "active_model": "devstral-small-2505", "model_name": "devstral-small" },
        "token_usage": {
            "input_tokens": 1000,
            "output_tokens": 200,
            "total_tokens": 1200,
            "cached_input_tokens": 400
        }
    }"#;

    const LEGACY_FLAT: &str = r#"{
        "metadata": {
            "session_id": "sess-legacy",
            "model": "mistral-small-latest",
            "origin_directory": "/srv/app",
            "stats": {
                "session_prompt_tokens": 800,
                "session_completion_tokens": 100,
                "session_cached_tokens": 300,
                "session_total_tokens": 900
            }
        }
    }"#;

    #[test]
    fn vibe_v2_subtracts_cached_from_prompt_without_double_counting() {
        let turn = parse_session_file(VIBE_V2_META, "/x/session_a/meta.json", 1766303600)
            .expect("v2 turn");
        assert_eq!(turn.source_kind, "vibe_v2");
        // prompt (1000) already includes cached (400): uncached = 600, never 1400.
        assert_eq!(turn.input_tokens, 600);
        assert_eq!(turn.cache_read_tokens, 400);
        assert_eq!(turn.output_tokens, 200);
        assert_eq!(turn.session_title.as_deref(), Some("Refactor parser"));
        assert_eq!(turn.project_key, "/home/user/tokenflow");
        assert_eq!(turn.project_label.as_deref(), Some("tokenflow"));
        assert!(turn.priced);
        assert_eq!(turn.dedup_key, "mistral:session:sess-v2");
    }

    #[test]
    fn vibe_v3_parses_token_usage_title_model_and_directory() {
        let turn = parse_session_file(VIBE_V3_META, "/x/session_b/meta.json", 0).expect("v3 turn");
        assert_eq!(turn.source_kind, "vibe_v3");
        assert_eq!(turn.input_tokens, 600);
        assert_eq!(turn.cache_read_tokens, 400);
        assert_eq!(turn.output_tokens, 200);
        assert_eq!(turn.model, "devstral-small");
        assert_eq!(turn.project_key, "/home/user/tokenflow");
        // RFC 3339 start/end times are parsed.
        assert!(turn.created_at > 1766000000);
        assert!(turn.updated_at > turn.created_at);
    }

    #[test]
    fn vibe_v3_inconsistent_counters_keep_input_uncached() {
        let raw = r#"{
            "session_id": "s",
            "token_usage": { "input_tokens": 1000, "output_tokens": 200, "total_tokens": 99999, "cached_input_tokens": 400 }
        }"#;
        let turn = parse_session_file(raw, "/x/session_c/meta.json", 0).expect("turn");
        assert_eq!(turn.input_tokens, 1000);
        assert_eq!(turn.cache_read_tokens, 400);
    }

    #[test]
    fn legacy_flat_json_unwraps_metadata() {
        let turn = parse_session_file(LEGACY_FLAT, "/x/sess-legacy.json", 1766300000)
            .expect("legacy turn");
        assert_eq!(turn.source_kind, "vibe_legacy");
        assert_eq!(turn.session_id, "sess-legacy");
        assert_eq!(turn.input_tokens, 500);
        assert_eq!(turn.cache_read_tokens, 300);
        assert_eq!(turn.output_tokens, 100);
        assert_eq!(turn.project_key, "/srv/app");
    }

    #[test]
    fn malformed_and_usage_less_json_yield_no_turn() {
        assert!(parse_session_file("{not json", "/x/a/meta.json", 0).is_none());
        assert!(parse_session_file(r#"{"session_id": "s"}"#, "/x/b/meta.json", 0).is_none());
    }

    #[test]
    fn cumulative_session_growth_upserts_in_place() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&tmp.path().join("test.db")).expect("db");
        let root = tmp.path().join("session_live");
        fs::create_dir_all(&root).expect("session dir");
        let meta_path = root.join("meta.json");

        let v1 = VIBE_V2_META
            .replace("sess-v2", "sess-grow")
            .replace(
                "\"session_prompt_tokens\": 1000",
                "\"session_prompt_tokens\": 500",
            )
            .replace(
                "\"session_cached_tokens\": 400",
                "\"session_cached_tokens\": 200",
            )
            .replace(
                "\"session_completion_tokens\": 200",
                "\"session_completion_tokens\": 100",
            );
        fs::write(&meta_path, &v1).expect("write v1");
        let now1 = 1_766_300_000;
        let report = scan_session_root(&db, tmp.path(), now1).expect("scan v1");
        assert_eq!(report.turns_changed, 1);

        // Vibe grows the same session in place: higher counters and a larger
        // file (the size watermark change forces the rescan).
        let v2 = v1
            .replace(
                "\"session_prompt_tokens\": 500",
                "\"session_prompt_tokens\": 900",
            )
            .replace(
                "\"session_cached_tokens\": 200",
                "\"session_cached_tokens\": 300",
            )
            .replace(
                "\"session_completion_tokens\": 100",
                "\"session_completion_tokens\": 250",
            )
            .replace("\"title\":", "\"grown\": true, \"title\":");
        fs::write(&meta_path, v2).expect("write v2");
        let now2 = now1 + 60;
        let report = scan_session_root(&db, tmp.path(), now2).expect("scan v2");
        assert_eq!(report.turns_changed, 1);

        // Exactly one row, updated counters, no duplication.
        let sessions = db.mistral_recent_sessions(10).expect("recent sessions");
        assert_eq!(
            sessions.len(),
            1,
            "cumulative growth must not duplicate rows"
        );
        let row = &sessions[0];
        assert_eq!(row.session_id, "sess-grow");
        // 600 uncached + 250 output + 300 cache_read + 0 cache_write
        assert_eq!(row.total_tokens, 1150);
    }

    // -- unified (Vibe 3.x projection-state) ---------------------------------

    const UNIFIED_PROJECTION: &str = r#"{
      "session_id": "sess-uni",
      "snapshot_sequence": 207,
      "session_api": {
        "agent_config": {
          "completion": { "model": "mistral-5-0-nano" },
          "workdir": "/home/user/Containers"
        }
      },
      "snapshot": {
        "session": {
          "id": "sess-uni",
          "title": "Containers folder contents",
          "createdAt": 1797838096376,
          "updatedAt": 1797848821339,
          "tokenUsage": {
            "inputTokens": 419908,
            "outputTokens": 11305,
            "totalTokens": 431213,
            "cachedInputTokens": 357120
          }
        }
      }
    }"#;

    #[test]
    fn unified_projection_state_parses_session_counters() {
        let turn = parse_session_file(
            UNIFIED_PROJECTION,
            "/x/unified/sess-uni/generations/0000000000000207/projection-state.json",
            1_797_848_900,
        )
        .expect("unified turn");
        assert_eq!(turn.source_kind, "vibe_unified");
        assert_eq!(turn.session_id, "sess-uni");
        // Prompt tokens include cached: 419908 - 357120 = 62788 uncached.
        assert_eq!(turn.input_tokens, 62_788);
        assert_eq!(turn.output_tokens, 11_305);
        assert_eq!(turn.cache_read_tokens, 357_120);
        assert_eq!(turn.model, "mistral-5-0-nano");
        assert_eq!(turn.project_path.as_deref(), Some("/home/user/Containers"));
        assert_eq!(
            turn.session_title.as_deref(),
            Some("Containers folder contents")
        );
        // Millis timestamps normalize to seconds.
        assert_eq!(turn.created_at, 1_797_838_096);
        assert_eq!(turn.updated_at, 1_797_848_821);
    }

    #[test]
    fn unified_inconsistent_counters_keep_input_uncached() {
        let raw = serde_json::json!({
            "session_id": "s",
            "snapshot": { "session": { "tokenUsage": {
                "inputTokens": 100, "outputTokens": 50,
                "totalTokens": 999, "cachedInputTokens": 0
            } } }
        });
        let turn = parse_session_file(&raw.to_string(), "/x/p.json", 100).expect("turn");
        assert_eq!(turn.input_tokens, 100);
        assert_eq!(turn.output_tokens, 50);
    }

    #[test]
    fn unified_zero_usage_session_yields_no_turn() {
        let raw = serde_json::json!({
            "session_id": "s",
            "snapshot": { "session": { "tokenUsage": {
                "inputTokens": 0, "outputTokens": 0,
                "totalTokens": 0, "cachedInputTokens": 0
            } } }
        });
        assert!(parse_session_file(&raw.to_string(), "/x/p.json", 100).is_none());
    }

    #[test]
    fn discovery_indexes_only_latest_unified_generation() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let generations = tmp
            .path()
            .join("unified")
            .join("sess-1")
            .join("generations");
        fs::create_dir_all(generations.join("0000000000000198")).expect("mkdir 198");
        fs::create_dir_all(generations.join("0000000000000207")).expect("mkdir 207");
        fs::write(
            generations
                .join("0000000000000198")
                .join("projection-state.json"),
            b"{}",
        )
        .expect("write 198");
        fs::write(
            generations
                .join("0000000000000207")
                .join("projection-state.json"),
            b"{}",
        )
        .expect("write 207");
        // Sibling directories without a projection snapshot are ignored.
        fs::create_dir_all(generations.join("0000000000000207").join("journal"))
            .expect("mkdir journal");

        let files = discover_session_files(tmp.path());
        assert_eq!(files.len(), 1, "only the latest generation is indexed");
        assert!(files[0]
            .path_str
            .ends_with("0000000000000207/projection-state.json"));
    }
}
