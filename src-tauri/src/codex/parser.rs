use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use chrono::DateTime;
use serde::Deserialize;

use crate::{
    claude::parser::{derive_project_label, home_dir},
    codex_pricing::{compute_turn_cost, PRICING_VERSION},
    db::Db,
    error::AppError,
    models::{CodexFileState, CodexTurnInsert},
};

pub const PER_CYCLE_BYTE_BUDGET: u64 = 16 * 1024 * 1024; // 16 MiB
const MAX_WALK_DEPTH: usize = 8;

/// Resolves the Codex configuration root directory.
/// Order: explicit `codex_config_dir` setting -> `CODEX_HOME` env -> `~/.codex`.
pub fn resolve_codex_root(configured_dir: &str) -> Option<PathBuf> {
    let trimmed = configured_dir.trim();
    if !trimmed.is_empty() {
        return Some(PathBuf::from(trimmed));
    }
    if let Ok(env_dir) = std::env::var("CODEX_HOME") {
        let env_trimmed = env_dir.trim();
        if !env_trimmed.is_empty() {
            return Some(PathBuf::from(env_trimmed));
        }
    }
    home_dir().map(|h| h.join(".codex"))
}

pub fn is_codex_detected(root: &Path) -> bool {
    root.is_dir()
        && (root.join("sessions").is_dir()
            || root.join("archived_sessions").is_dir()
            || root.join("auth.json").is_file()
            || root.join("config.toml").is_file())
}

#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    pub path: PathBuf,
    pub path_str: String,
    pub size: i64,
    pub mtime: i64,
}

#[derive(Debug, Default)]
#[allow(dead_code)]
pub struct ScanReport {
    pub detected: bool,
    pub files_seen: usize,
    pub files_pending: usize,
    pub indexing: bool,
    pub turns_changed: usize,
    pub parse_errors: usize,
}

pub fn discover_rollout_files(root: &Path) -> Vec<DiscoveredFile> {
    let Ok(canonical_root) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    for subdir in ["sessions", "archived_sessions"] {
        let base = root.join(subdir);
        if !base.is_dir() {
            continue;
        }
        walk_dir(&base, &canonical_root, 0, &mut out);
    }

    out
}

fn walk_dir(dir: &Path, canonical_root: &Path, depth: usize, out: &mut Vec<DiscoveredFile>) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(sym_meta) = fs::symlink_metadata(&path) else {
            continue;
        };

        if sym_meta.file_type().is_symlink() {
            let Ok(target) = fs::canonicalize(&path) else {
                continue;
            };
            if !target.starts_with(canonical_root) {
                continue;
            }
            if target.is_dir() {
                walk_dir(&path, canonical_root, depth + 1, out);
                continue;
            }
        } else if sym_meta.is_dir() {
            walk_dir(&path, canonical_root, depth + 1, out);
            continue;
        }

        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }

        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }

        let size = meta.len() as i64;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        out.push(DiscoveredFile {
            path_str: path.to_string_lossy().to_string(),
            path,
            size,
            mtime,
        });
    }
}

pub fn scan_codex_dir(db: &Db, root: &Path) -> Result<ScanReport, AppError> {
    let now = chrono::Utc::now().timestamp();
    if !is_codex_detected(root) {
        let _ = db.codex_update_sync(now, 0, 0, false, None);
        return Ok(ScanReport {
            detected: false,
            ..Default::default()
        });
    }

    let mut files = discover_rollout_files(root);
    // Process newest-modified files first so recent turns appear immediately.
    files.sort_by_key(|a| std::cmp::Reverse(a.mtime));

    let seen_paths: Vec<String> = files.iter().map(|f| f.path_str.clone()).collect();
    db.codex_mark_missing_file_states(&seen_paths, now)?;

    let mut bytes_budget = PER_CYCLE_BYTE_BUDGET;
    let mut files_pending = 0usize;
    let mut turns_changed = 0usize;
    let mut parse_errors = 0usize;

    for (idx, file) in files.iter().enumerate() {
        let existing = db.codex_file_state(&file.path_str)?;
        let (mut offset, truncated) = match &existing {
            Some(st)
                if st.size == file.size && st.mtime == file.mtime && st.offset >= file.size =>
            {
                continue;
            }
            Some(st) if file.size < st.offset => (0i64, true),
            Some(st) => (st.offset.max(0), false),
            None => (0i64, false),
        };

        if bytes_budget == 0 {
            files_pending = files.len().saturating_sub(idx);
            break;
        }

        let mut state = if truncated {
            CodexFileState {
                path: file.path_str.clone(),
                size: file.size,
                mtime: file.mtime,
                offset: 0,
                session_id: None,
                current_model: None,
                current_cwd: None,
                current_effort: None,
                last_cum_input: 0,
                last_cum_cached: 0,
                last_cum_output: 0,
                last_cum_reasoning: 0,
                last_cum_total: 0,
                last_scanned_at: now,
                parse_errors: 0,
                missing_since: None,
            }
        } else {
            existing.unwrap_or_else(|| CodexFileState {
                path: file.path_str.clone(),
                size: file.size,
                mtime: file.mtime,
                offset: 0,
                session_id: None,
                current_model: None,
                current_cwd: None,
                current_effort: None,
                last_cum_input: 0,
                last_cum_cached: 0,
                last_cum_output: 0,
                last_cum_reasoning: 0,
                last_cum_total: 0,
                last_scanned_at: now,
                parse_errors: 0,
                missing_since: None,
            })
        };

        let scan_res = scan_single_file(db, file, &mut offset, &mut state, bytes_budget)?;
        bytes_budget = bytes_budget.saturating_sub(scan_res.bytes_read);
        turns_changed += scan_res.turns_changed;
        parse_errors += scan_res.parse_errors;

        state.size = file.size;
        state.mtime = file.mtime;
        state.offset = offset;
        state.last_scanned_at = now;
        state.parse_errors += scan_res.parse_errors as i64;
        state.missing_since = None;

        db.codex_upsert_file_state(&state)?;

        if scan_res.hit_budget {
            files_pending = files.len().saturating_sub(idx + 1) + usize::from(offset < file.size);
            break;
        }
    }

    let indexing = files_pending > 0;
    db.codex_update_sync(now, files.len(), files_pending, indexing, None)?;

    Ok(ScanReport {
        detected: true,
        files_seen: files.len(),
        files_pending,
        indexing,
        turns_changed,
        parse_errors,
    })
}

struct SingleFileScan {
    bytes_read: u64,
    turns_changed: usize,
    parse_errors: usize,
    hit_budget: bool,
}

fn scan_single_file(
    db: &Db,
    file: &DiscoveredFile,
    offset: &mut i64,
    state: &mut CodexFileState,
    budget: u64,
) -> Result<SingleFileScan, AppError> {
    let mut f = match File::open(&file.path) {
        Ok(f) => f,
        Err(_) => {
            return Ok(SingleFileScan {
                bytes_read: 0,
                turns_changed: 0,
                parse_errors: 0,
                hit_budget: false,
            });
        }
    };

    f.seek(SeekFrom::Start((*offset).max(0) as u64))?;
    let mut reader = BufReader::new(f);
    let mut bytes_read = 0u64;
    let mut turns_changed = 0usize;
    let mut parse_errors = 0usize;
    let mut hit_budget = false;
    let mut line_no = 0usize;
    let mut buf = String::new();
    let mut is_subagent = false;

    loop {
        if bytes_read >= budget {
            hit_budget = true;
            break;
        }
        buf.clear();
        let n = reader.read_line(&mut buf)?;
        if n == 0 {
            break;
        }
        // Only commit offset for complete newline-terminated lines so a partial
        // line being written by Codex CLI is re-read cleanly on the next cycle.
        if !buf.ends_with('\n') {
            break;
        }
        *offset += n as i64;
        bytes_read += n as u64;
        line_no += 1;

        let trimmed = buf.trim();
        if trimmed.is_empty() {
            continue;
        }

        match parse_rollout_line(
            trimmed,
            &file.path,
            &file.path_str,
            line_no,
            state,
            &mut is_subagent,
        ) {
            Ok(Some(turn)) => {
                if db.codex_insert_or_ignore_turn(&turn)? {
                    turns_changed += 1;
                }
            }
            Ok(None) => {}
            Err(_) => {
                parse_errors += 1;
            }
        }
    }

    Ok(SingleFileScan {
        bytes_read,
        turns_changed,
        parse_errors,
        hit_budget,
    })
}

#[derive(Deserialize)]
struct RawRolloutLine {
    timestamp: Option<String>,
    #[serde(rename = "type")]
    line_type: Option<String>,
    payload: Option<serde_json::Value>,
}

#[derive(Default, Deserialize)]
struct RawTokenUsage {
    #[serde(default, alias = "inputTokens")]
    input_tokens: Option<i64>,
    #[serde(default, alias = "cachedInputTokens")]
    cached_input_tokens: Option<i64>,
    #[serde(default, alias = "outputTokens")]
    output_tokens: Option<i64>,
    #[serde(default, alias = "reasoningOutputTokens")]
    reasoning_output_tokens: Option<i64>,
    #[serde(default, alias = "totalTokens")]
    total_tokens: Option<i64>,
}

impl RawTokenUsage {
    fn raw_input(&self) -> i64 {
        self.input_tokens.unwrap_or(0).max(0)
    }
    fn raw_cached(&self) -> i64 {
        self.cached_input_tokens.unwrap_or(0).max(0)
    }
    fn raw_output(&self) -> i64 {
        self.output_tokens.unwrap_or(0).max(0)
    }
    fn raw_reasoning(&self) -> i64 {
        self.reasoning_output_tokens.unwrap_or(0).max(0)
    }
    fn raw_total(&self) -> i64 {
        let t = self.total_tokens.unwrap_or(0).max(0);
        if t > 0 {
            t
        } else {
            self.raw_input() + self.raw_output()
        }
    }
}

fn parse_rollout_line(
    line: &str,
    path: &Path,
    path_str: &str,
    line_no: usize,
    state: &mut CodexFileState,
    is_subagent: &mut bool,
) -> Result<Option<CodexTurnInsert>, ()> {
    let raw: RawRolloutLine = serde_json::from_str(line).map_err(|_| ())?;
    let line_type = raw.line_type.as_deref().unwrap_or("");
    let Some(payload) = raw.payload else {
        return Ok(None);
    };

    match line_type {
        "session_meta" => {
            if let Some(id) = payload.get("id").and_then(|v| v.as_str()) {
                let trimmed = id.trim();
                if !trimmed.is_empty() && trimmed.len() <= 128 {
                    state.session_id = Some(trimmed.to_string());
                }
            }
            if let Some(cwd) = payload.get("cwd").and_then(|v| v.as_str()) {
                let trimmed = cwd.trim();
                if !trimmed.is_empty() {
                    state.current_cwd = Some(trimmed.to_string());
                }
            }
            if let Some(src) = payload.get("source") {
                if src.as_str() == Some("subagent")
                    || src.as_object().is_some_and(|o| o.contains_key("subagent"))
                {
                    *is_subagent = true;
                }
            }
            Ok(None)
        }
        "turn_context" => {
            if let Some(cwd) = payload.get("cwd").and_then(|v| v.as_str()) {
                let trimmed = cwd.trim();
                if !trimmed.is_empty() {
                    state.current_cwd = Some(trimmed.to_string());
                }
            }
            if let Some(model) = payload.get("model").and_then(|v| v.as_str()) {
                let trimmed = model.trim();
                if !trimmed.is_empty() {
                    state.current_model = Some(trimmed.to_string());
                }
            }
            if let Some(effort) = payload
                .get("effort")
                .or_else(|| payload.get("reasoning_effort"))
                .and_then(|v| v.as_str())
            {
                let trimmed = effort.trim();
                if !trimmed.is_empty() {
                    state.current_effort = Some(trimmed.to_string());
                }
            }
            Ok(None)
        }
        "event_msg" => {
            if payload.get("type").and_then(|v| v.as_str()) != Some("token_count") {
                return Ok(None);
            }
            let Some(info) = payload.get("info") else {
                return Ok(None);
            };
            if info.is_null() {
                return Ok(None);
            }

            let last_usage: Option<RawTokenUsage> = info
                .get("last_token_usage")
                .filter(|v| !v.is_null())
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let total_usage: Option<RawTokenUsage> = info
                .get("total_token_usage")
                .filter(|v| !v.is_null())
                .and_then(|v| serde_json::from_value(v.clone()).ok());

            let session_id = state.session_id.clone().unwrap_or_else(|| {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("unknown")
                    .to_string()
            });

            let (raw_input, raw_cached, raw_output, raw_reasoning, dedup_key) = if let Some(tot) =
                total_usage
            {
                let cum_total = tot.raw_total();
                if cum_total <= state.last_cum_total {
                    return Ok(None);
                }
                let delta_total = cum_total - state.last_cum_total;
                let (ri, rc, ro, rr) = match last_usage {
                    Some(last)
                        if last.raw_total() > 0
                            && (state.last_cum_total == 0 || delta_total >= last.raw_total()) =>
                    {
                        (
                            last.raw_input(),
                            last.raw_cached(),
                            last.raw_output(),
                            last.raw_reasoning(),
                        )
                    }
                    _ => (
                        (tot.raw_input() - state.last_cum_input).max(0),
                        (tot.raw_cached() - state.last_cum_cached).max(0),
                        (tot.raw_output() - state.last_cum_output).max(0),
                        (tot.raw_reasoning() - state.last_cum_reasoning).max(0),
                    ),
                };
                state.last_cum_input = tot.raw_input();
                state.last_cum_cached = tot.raw_cached();
                state.last_cum_output = tot.raw_output();
                state.last_cum_reasoning = tot.raw_reasoning();
                state.last_cum_total = cum_total;

                let key = format!("codex:{session_id}:cum:{cum_total}");
                (ri, rc, ro, rr, key)
            } else if let Some(last) = last_usage {
                let lt = last.raw_total();
                if lt == 0 {
                    return Ok(None);
                }
                let ts_raw = raw.timestamp.as_deref().unwrap_or("");
                let key = format!("codex:{session_id}:ts:{ts_raw}:{line_no}");
                (
                    last.raw_input(),
                    last.raw_cached(),
                    last.raw_output(),
                    last.raw_reasoning(),
                    key,
                )
            } else {
                return Ok(None);
            };

            // Normalize OpenAI inclusive counters into disjoint buckets.
            let cache_read_tokens = raw_cached.clamp(0, raw_input);
            let new_input_tokens = (raw_input - cache_read_tokens).max(0);
            let output_tokens = raw_output.max(0);
            let reasoning_tokens = raw_reasoning.clamp(0, output_tokens);

            if new_input_tokens + cache_read_tokens + output_tokens == 0 {
                return Ok(None);
            }

            let created_at = raw
                .timestamp
                .as_deref()
                .and_then(parse_iso_timestamp)
                .unwrap_or_else(|| chrono::Utc::now().timestamp());

            let model = state
                .current_model
                .clone()
                .unwrap_or_else(|| "unknown".to_string());
            let priced_cost =
                compute_turn_cost(&model, new_input_tokens, cache_read_tokens, output_tokens);

            let project_path = state.current_cwd.clone();
            let project_key = project_path
                .clone()
                .unwrap_or_else(|| "unknown".to_string());
            let project_label = Some(derive_project_label(project_path.as_deref(), &project_key));

            Ok(Some(CodexTurnInsert {
                dedup_key,
                session_id,
                project_key,
                project_path,
                project_label,
                model,
                reasoning_effort: state.current_effort.clone(),
                created_at,
                input_tokens: new_input_tokens,
                output_tokens,
                cache_read_tokens,
                reasoning_tokens,
                is_subagent: *is_subagent,
                cost_usd: priced_cost.cost_usd,
                priced: priced_cost.priced,
                pricing_version: PRICING_VERSION,
                source_path: Some(path_str.to_string()),
            }))
        }
        _ => Ok(None),
    }
}

fn parse_iso_timestamp(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.timestamp())
}

#[derive(Debug, Clone)]
pub struct EstimatedWindow {
    pub used_percent: f64,
    pub resets_at: i64,
}

/// Estimates 5h and 7d quota windows from local `codex_turns` when exact
/// limits are disabled or unavailable.
pub fn estimate_limits_from_turns(
    turns: &[(i64, i64)],
    now: i64,
    session_cap: Option<u64>,
    weekly_cap: Option<u64>,
) -> (Option<EstimatedWindow>, Option<EstimatedWindow>) {
    let five_h_start = now - 5 * 3600;
    let seven_d_start = now - 7 * 86_400;

    let five_h = session_cap.filter(|&c| c > 0).map(|cap| {
        let sum: i64 = turns
            .iter()
            .filter(|&&(ts, _)| ts >= five_h_start && ts <= now)
            .map(|&(_, t)| t)
            .sum();
        let oldest = turns
            .iter()
            .filter(|&&(ts, _)| ts >= five_h_start && ts <= now)
            .map(|&(ts, _)| ts)
            .min();
        let resets_at = oldest.map(|t| t + 5 * 3600).unwrap_or(now + 5 * 3600);
        EstimatedWindow {
            used_percent: ((sum as f64 / cap as f64) * 100.0).clamp(0.0, 100.0),
            resets_at,
        }
    });

    let seven_d = weekly_cap.filter(|&c| c > 0).map(|cap| {
        let sum: i64 = turns
            .iter()
            .filter(|&&(ts, _)| ts >= seven_d_start && ts <= now)
            .map(|&(_, t)| t)
            .sum();
        let oldest = turns
            .iter()
            .filter(|&&(ts, _)| ts >= seven_d_start && ts <= now)
            .map(|&(ts, _)| ts)
            .min();
        let resets_at = oldest.map(|t| t + 7 * 86_400).unwrap_or(now + 7 * 86_400);
        EstimatedWindow {
            used_percent: ((sum as f64 / cap as f64) * 100.0).clamp(0.0, 100.0),
            resets_at,
        }
    });

    (five_h, seven_d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{RequestFilters, RequestPeriod, RequestSource};
    use tempfile::TempDir;

    fn test_db() -> (TempDir, Db) {
        let dir = TempDir::new().expect("tempdir");
        let db = Db::open(&dir.path().join("test.db")).expect("db open");
        (dir, db)
    }

    #[test]
    fn normalizes_inclusive_tokens_and_deduplicates_ticks() {
        let (_dir, db) = test_db();
        let codex = TempDir::new().expect("codex root");
        let session_dir = codex.path().join("sessions/2026/11/30");
        fs::create_dir_all(&session_dir).expect("mkdir");
        let rollout = session_dir.join("rollout-2026-11-30T10-00-00-abc.jsonl");

        let lines = [
            r#"{"timestamp":"2026-11-30T10:00:00Z","type":"session_meta","payload":{"id":"sess-1","cwd":"/work/TokenFlow"}}"#,
            r#"{"timestamp":"2026-11-30T10:00:01Z","type":"turn_context","payload":{"cwd":"/work/TokenFlow","model":"gpt-5.3-codex","effort":"high"}}"#,
            r#"{"timestamp":"2026-11-30T10:00:02Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":null,"total_token_usage":{"input_tokens":0,"cached_input_tokens":0,"output_tokens":0,"reasoning_output_tokens":0,"total_tokens":0}}}}"#,
            r#"{"timestamp":"2026-11-30T10:00:10Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":500,"reasoning_output_tokens":200,"total_tokens":1500},"total_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":500,"reasoning_output_tokens":200,"total_tokens":1500}}}}"#,
            r#"{"timestamp":"2026-11-30T10:00:11Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":500,"reasoning_output_tokens":200,"total_tokens":1500},"total_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":500,"reasoning_output_tokens":200,"total_tokens":1500}}}}"#,
            r#"{"timestamp":"2026-11-30T10:00:20Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":null,"total_token_usage":{"input_tokens":1500,"cached_input_tokens":1100,"output_tokens":700,"reasoning_output_tokens":250,"total_tokens":2200}}}}"#,
        ];
        fs::write(&rollout, format!("{}\n", lines.join("\n"))).expect("write");

        let report = scan_codex_dir(&db, codex.path()).expect("scan");
        assert!(report.detected);
        assert_eq!(report.turns_changed, 2);

        let since = parse_iso_timestamp("2026-11-30T00:00:00Z").unwrap();
        let until = parse_iso_timestamp("2026-12-01T00:00:00Z").unwrap();
        let range = db.codex_usage_range(since, until, "day").expect("range");
        assert_eq!(range.totals.turns, 2);
        assert_eq!(range.totals.sessions, 1);
        assert_eq!(range.totals.new_input_tokens, 400);
        assert_eq!(range.totals.cache_read_tokens, 1100);
        assert_eq!(range.totals.output_tokens, 700);
        assert_eq!(range.totals.reasoning_tokens, 250);
        assert_eq!(range.totals.total_tokens, 2200);
    }

    #[test]
    fn incremental_resume_and_archival_move_preserve_history_without_duplicates() {
        let (_dir, db) = test_db();
        let codex = TempDir::new().expect("codex root");
        let session_dir = codex.path().join("sessions/2026/11/30");
        let archive_dir = codex.path().join("archived_sessions");
        fs::create_dir_all(&session_dir).expect("mkdir");
        fs::create_dir_all(&archive_dir).expect("mkdir");
        let rollout = session_dir.join("rollout-X.jsonl");

        let part1 = concat!(
            r#"{"timestamp":"2026-11-30T10:00:00Z","type":"session_meta","payload":{"id":"sess-move","cwd":"/work/App"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-30T10:00:01Z","type":"turn_context","payload":{"model":"gpt-5.3-codex"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-30T10:00:02Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":500,"cached_input_tokens":100,"output_tokens":100,"reasoning_output_tokens":20,"total_tokens":600},"total_token_usage":{"input_tokens":500,"cached_input_tokens":100,"output_tokens":100,"reasoning_output_tokens":20,"total_tokens":600}}}}"#,
            "\n",
        );
        fs::write(&rollout, part1).expect("write part1");
        let r1 = scan_codex_dir(&db, codex.path()).expect("scan 1");
        assert_eq!(r1.turns_changed, 1);

        let part2 = concat!(
            r#"{"timestamp":"2026-11-30T10:01:00Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":400,"cached_input_tokens":200,"output_tokens":100,"reasoning_output_tokens":30,"total_tokens":500},"total_token_usage":{"input_tokens":900,"cached_input_tokens":300,"output_tokens":200,"reasoning_output_tokens":50,"total_tokens":1100}}}}"#,
            "\n",
        );
        let mut combined = part1.to_string();
        combined.push_str(part2);
        fs::write(&rollout, &combined).expect("write part2");
        let r2 = scan_codex_dir(&db, codex.path()).expect("scan 2");
        assert_eq!(r2.turns_changed, 1);

        let archived = archive_dir.join("rollout-X.jsonl");
        fs::rename(&rollout, &archived).expect("rename");
        let r3 = scan_codex_dir(&db, codex.path()).expect("scan 3");
        assert_eq!(r3.turns_changed, 0);

        fs::remove_file(&archived).expect("remove");
        let _ = scan_codex_dir(&db, codex.path()).expect("scan 4");

        let count = db
            .count_requests(&RequestFilters {
                source: RequestSource::Codex,
                period: RequestPeriod::All,
                date: None,
                engines: vec![],
                models: vec![],
                endpoints: vec![],
            })
            .expect("count");
        assert_eq!(count.count, 2);
    }
}
