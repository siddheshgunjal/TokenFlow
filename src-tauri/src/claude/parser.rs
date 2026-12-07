use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use chrono::DateTime;
use serde::Deserialize;

use crate::{
    claude_pricing::{compute_turn_cost, PRICING_VERSION},
    db::Db,
    error::AppError,
    models::{ClaudeFileState, ClaudeTurnInsert},
};

pub const PER_CYCLE_BYTE_BUDGET: u64 = 16 * 1024 * 1024; // 16 MiB

/// Resolves the Claude configuration root directory.
/// Order: explicit `claude_config_dir` setting -> `CLAUDE_CONFIG_DIR` env -> `~/.claude`.
pub fn resolve_claude_root(configured_dir: &str) -> Option<PathBuf> {
    let trimmed = configured_dir.trim();
    if !trimmed.is_empty() {
        return Some(PathBuf::from(trimmed));
    }
    if let Ok(env_dir) = std::env::var("CLAUDE_CONFIG_DIR") {
        let env_trimmed = env_dir.trim();
        if !env_trimmed.is_empty() {
            return Some(PathBuf::from(env_trimmed));
        }
    }
    home_dir().map(|h| h.join(".claude"))
}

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

pub fn is_claude_detected(root: &Path) -> bool {
    root.join("projects").is_dir() || root.join("transcripts").is_dir()
}

#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    pub path: PathBuf,
    pub path_str: String,
    pub project_key: String,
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

pub fn discover_transcript_files(root: &Path) -> Vec<DiscoveredFile> {
    let Ok(canonical_root) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    for (subdir, is_projects) in [("projects", true), ("transcripts", false)] {
        let base = root.join(subdir);
        if !base.is_dir() {
            continue;
        }
        walk_dir(&base, &base, &canonical_root, is_projects, &mut out);
    }

    out
}

fn walk_dir(
    dir: &Path,
    base: &Path,
    canonical_root: &Path,
    is_projects: bool,
    out: &mut Vec<DiscoveredFile>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(sym_meta) = fs::symlink_metadata(&path) else {
            continue;
        };

        if sym_meta.file_type().is_symlink() {
            // Reject symlinks whose canonical target escapes the configured root.
            let Ok(target) = fs::canonicalize(&path) else {
                continue;
            };
            if !target.starts_with(canonical_root) {
                continue;
            }
            if target.is_dir() {
                walk_dir(&path, base, canonical_root, is_projects, out);
                continue;
            }
        } else if sym_meta.is_dir() {
            walk_dir(&path, base, canonical_root, is_projects, out);
            continue;
        }

        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }

        // Skip subagents/**/journal.jsonl
        if path.file_name().and_then(|n| n.to_str()) == Some("journal.jsonl")
            && path
                .components()
                .any(|c| c.as_os_str().to_str() == Some("subagents"))
        {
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

        let project_key = if is_projects {
            path.strip_prefix(base)
                .ok()
                .and_then(|rel| rel.components().next())
                .and_then(|c| c.as_os_str().to_str())
                .unwrap_or("unknown")
                .to_string()
        } else {
            "transcripts".to_string()
        };

        out.push(DiscoveredFile {
            path_str: path.to_string_lossy().to_string(),
            path,
            project_key,
            size,
            mtime,
        });
    }
}

pub fn scan_claude_root(db: &Db, root: &Path, now: i64) -> Result<ScanReport, AppError> {
    if !is_claude_detected(root) {
        return Ok(ScanReport {
            detected: false,
            ..Default::default()
        });
    }

    let files = discover_transcript_files(root);
    let files_seen = files.len();
    let seen_paths: Vec<String> = files.iter().map(|f| f.path_str.clone()).collect();
    db.claude_mark_missing_file_states(&seen_paths, now)?;

    // Build prioritized scan queue:
    // 0: never scanned (last_scanned_at == 0), newest mtime first
    // 1: changed (size or mtime differs), newest mtime first
    let mut queue: Vec<(u8, DiscoveredFile, Option<ClaudeFileState>)> = Vec::new();
    for file in files {
        let state = db.claude_file_state(&file.path_str)?;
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

    db.claude_update_sync(
        now,
        turns_changed > 0 || files_seen > 0,
        files_seen as i64,
        files_pending as i64,
        indexing,
        None,
    )?;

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
    stored: Option<&ClaudeFileState>,
    now: i64,
    budget: u64,
) -> Result<FileScanResult, AppError> {
    let mut offset = stored.map(|s| s.offset).unwrap_or(0).max(0) as u64;
    let mut parse_errors = stored.map(|s| s.parse_errors).unwrap_or(0).max(0);

    // Truncation or rewrite resets offset to 0.
    if let Some(s) = stored {
        if (file.size as u64) < offset || file.mtime < s.mtime {
            offset = 0;
        }
    }

    let mut f = match File::open(&file.path) {
        Ok(f) => f,
        Err(_) => {
            return Ok(FileScanResult {
                bytes_read: 0,
                turns_changed: 0,
                parse_errors: 0,
            })
        }
    };

    if f.seek(SeekFrom::Start(offset)).is_err() {
        return Ok(FileScanResult {
            bytes_read: 0,
            turns_changed: 0,
            parse_errors: 0,
        });
    }

    let sidecar_agent_type = read_sidecar_agent_type(&file.path);
    let path_is_subagent = file
        .path
        .components()
        .any(|c| c.as_os_str().to_str() == Some("subagents"));
    let file_stem = file
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session")
        .to_string();

    let mut reader = BufReader::new(f);
    let mut bytes_read = 0u64;
    let mut turns_changed = 0usize;
    let mut new_errors = 0usize;
    let mut line_buf = Vec::with_capacity(4096);
    let mut observed_cwd: Option<String> = None;

    loop {
        if bytes_read >= budget {
            break;
        }
        line_buf.clear();
        let read_len = match reader.read_until(b'\n', &mut line_buf) {
            Ok(n) => n,
            Err(_) => break,
        };
        if read_len == 0 {
            break;
        }
        // Only consume complete newline-terminated lines.
        if !line_buf.ends_with(b"\n") {
            break;
        }

        let line_offset = offset;
        offset += read_len as u64;
        bytes_read += read_len as u64;

        let trimmed = trim_ascii_whitespace(&line_buf);
        if trimmed.is_empty() {
            continue;
        }

        let entry: ClaudeEntry = match serde_json::from_slice(trimmed) {
            Ok(e) => e,
            Err(_) => {
                parse_errors += 1;
                new_errors += 1;
                continue;
            }
        };

        if observed_cwd.is_none() {
            if let Some(ref cwd) = entry.cwd {
                let c = cwd.trim();
                if !c.is_empty() {
                    observed_cwd = Some(c.to_string());
                }
            }
        }

        let turns = extract_turns_from_entry(
            &entry,
            file,
            line_offset,
            &file_stem,
            observed_cwd.as_deref(),
            path_is_subagent,
            sidecar_agent_type.as_deref(),
        );

        for turn in turns {
            if db.claude_insert_or_merge_turn(&turn)? {
                turns_changed += 1;
            }
        }
    }

    let next_state = ClaudeFileState {
        path: file.path_str.clone(),
        size: file.size,
        mtime: file.mtime,
        offset: offset as i64,
        last_scanned_at: now,
        parse_errors,
        missing_since: None,
    };
    db.claude_upsert_file_state(&next_state)?;

    Ok(FileScanResult {
        bytes_read,
        turns_changed,
        parse_errors: new_errors,
    })
}

fn trim_ascii_whitespace(mut bytes: &[u8]) -> &[u8] {
    while let Some((first, rest)) = bytes.split_first() {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((last, rest)) = bytes.split_last() {
        if last.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn read_sidecar_agent_type(jsonl_path: &Path) -> Option<String> {
    let stem = jsonl_path.file_stem()?.to_str()?;
    let meta_path = jsonl_path.with_file_name(format!("{stem}.meta.json"));
    let raw = fs::read(meta_path).ok()?;
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SidecarMeta {
        agent_type: Option<String>,
    }
    let meta: SidecarMeta = serde_json::from_slice(&raw).ok()?;
    meta.agent_type
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn derive_project_label(project_path: Option<&str>, project_key: &str) -> String {
    if let Some(path) = project_path {
        let trimmed = path.trim().trim_end_matches(['/', '\\']);
        if let Some(seg) = trimmed.rsplit(['/', '\\']).next() {
            if !seg.is_empty() {
                return seg.to_string();
            }
        }
    }

    // Best-effort decode of encoded project key (e.g. `-home-user-tokenflow`).
    let decoded = project_key.replace('-', "/");
    decoded
        .trim_end_matches('/')
        .rsplit('/')
        .find(|s| !s.is_empty())
        .unwrap_or(project_key)
        .to_string()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeEntry {
    #[serde(rename = "type")]
    entry_type: Option<String>,
    timestamp: Option<String>,
    request_id: Option<String>,
    session_id: Option<String>,
    cwd: Option<String>,
    is_sidechain: Option<bool>,
    is_api_error_message: Option<bool>,
    agent_type: Option<String>,
    message: Option<ClaudeMessage>,
}

#[derive(Debug, Deserialize)]
struct ClaudeMessage {
    id: Option<String>,
    model: Option<String>,
    usage: Option<ClaudeUsage>,
}

#[derive(Debug, Deserialize)]
struct ClaudeUsage {
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cache_read_input_tokens: Option<i64>,
    cache_creation_input_tokens: Option<i64>,
    cache_creation: Option<ClaudeCacheCreation>,
    #[serde(default)]
    iterations: Vec<ClaudeIteration>,
}

#[derive(Debug, Deserialize)]
struct ClaudeCacheCreation {
    ephemeral_1h_input_tokens: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ClaudeIteration {
    #[serde(rename = "type")]
    iter_type: Option<String>,
    model: Option<String>,
    usage: Option<Box<ClaudeUsage>>,
}

fn extract_turns_from_entry(
    entry: &ClaudeEntry,
    file: &DiscoveredFile,
    line_offset: u64,
    file_stem: &str,
    fallback_cwd: Option<&str>,
    path_is_subagent: bool,
    sidecar_agent_type: Option<&str>,
) -> Vec<ClaudeTurnInsert> {
    if entry.entry_type.as_deref() != Some("assistant") {
        return Vec::new();
    }
    if entry.is_api_error_message == Some(true) {
        return Vec::new();
    }

    let Some(ref msg) = entry.message else {
        return Vec::new();
    };
    let Some(ref model_raw) = msg.model else {
        return Vec::new();
    };
    let model = model_raw.trim();
    if model.is_empty() || model == "<synthetic>" {
        return Vec::new();
    }
    let Some(ref usage) = msg.usage else {
        return Vec::new();
    };

    let created_at = entry
        .timestamp
        .as_deref()
        .and_then(|ts| DateTime::parse_from_rfc3339(ts).ok())
        .map(|dt| dt.timestamp())
        .unwrap_or(file.mtime);

    let msg_id = msg
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let req_id = entry
        .request_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let base_key = match (&msg_id, &req_id) {
        (Some(m), Some(r)) => format!("{m}:{r}"),
        (Some(m), None) => format!("message:{m}"),
        (None, _) => format!("anon:{}:{line_offset}", file.path_str),
    };

    let session_id = entry
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(file_stem)
        .to_string();

    let project_path = entry
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(fallback_cwd)
        .map(str::to_string);
    let project_label = Some(derive_project_label(
        project_path.as_deref(),
        &file.project_key,
    ));

    let is_sidechain = entry.is_sidechain.unwrap_or(false) || path_is_subagent;
    let agent_type = entry
        .agent_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(sidecar_agent_type)
        .map(str::to_string);

    let mut out = Vec::new();
    out.push(build_turn_insert(
        base_key.clone(),
        msg_id.clone(),
        req_id.clone(),
        session_id.clone(),
        file.project_key.clone(),
        project_path.clone(),
        project_label.clone(),
        model.to_string(),
        created_at,
        usage,
        is_sidechain,
        agent_type.clone(),
        file.path_str.clone(),
    ));

    for (idx, iter) in usage.iterations.iter().enumerate() {
        if iter.iter_type.as_deref() != Some("advisor_message") {
            continue;
        }
        let Some(ref iter_usage) = iter.usage else {
            continue;
        };
        let iter_model = iter
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "<synthetic>")
            .unwrap_or(model)
            .to_string();
        out.push(build_turn_insert(
            format!("{base_key}:advisor:{idx}"),
            msg_id.clone(),
            req_id.clone(),
            session_id.clone(),
            file.project_key.clone(),
            project_path.clone(),
            project_label.clone(),
            iter_model,
            created_at,
            iter_usage,
            is_sidechain,
            agent_type.clone(),
            file.path_str.clone(),
        ));
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn build_turn_insert(
    dedup_key: String,
    message_id: Option<String>,
    request_id: Option<String>,
    session_id: String,
    project_key: String,
    project_path: Option<String>,
    project_label: Option<String>,
    model: String,
    created_at: i64,
    usage: &ClaudeUsage,
    is_sidechain: bool,
    agent_type: Option<String>,
    source_path: String,
) -> ClaudeTurnInsert {
    let input_tokens = usage.input_tokens.unwrap_or(0).max(0);
    let output_tokens = usage.output_tokens.unwrap_or(0).max(0);
    let cache_read_tokens = usage.cache_read_input_tokens.unwrap_or(0).max(0);
    let cache_creation_tokens = usage.cache_creation_input_tokens.unwrap_or(0).max(0);
    let cache_creation_1h_tokens = usage
        .cache_creation
        .as_ref()
        .and_then(|c| c.ephemeral_1h_input_tokens)
        .unwrap_or(0)
        .max(0);

    let priced = compute_turn_cost(
        &model,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_creation_tokens,
        cache_creation_1h_tokens,
    );

    ClaudeTurnInsert {
        dedup_key,
        message_id,
        request_id,
        session_id,
        project_key,
        project_path,
        project_label,
        model,
        created_at,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_creation_tokens,
        cache_creation_1h_tokens,
        is_sidechain,
        agent_type,
        cost_usd: priced.cost_usd,
        priced: priced.priced,
        pricing_version: PRICING_VERSION,
        source_path: Some(source_path),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct EstimatedWindow {
    pub used_percent: f64,
    pub resets_at: i64,
}

/// Computes an estimated 5-hour session window and 7-day weekly window from local turns
/// when exact OAuth limits are unavailable and the user has configured token caps.
pub fn estimate_limits_from_turns(
    turns: &[(i64, i64)], // (created_at, total_tokens) sorted asc by created_at
    now: i64,
    session_cap: Option<u64>,
    weekly_cap: Option<u64>,
) -> (Option<EstimatedWindow>, Option<EstimatedWindow>) {
    let five_hour = session_cap.and_then(|cap| {
        if cap == 0 {
            return None;
        }
        // Find most recent gap >= 5 hours between consecutive turns.
        let mut window_start = None;
        let mut prev_ts: Option<i64> = None;
        for &(ts, _) in turns {
            if ts > now {
                continue;
            }
            if let Some(p) = prev_ts {
                if ts - p >= 5 * 3600 {
                    window_start = Some(ts);
                }
            } else {
                window_start = Some(ts);
            }
            prev_ts = Some(ts);
        }
        let start = window_start.unwrap_or(now);
        let resets_at = start + 5 * 3600;
        if resets_at <= now {
            // The previous 5-hour session window has already reset.
            return Some(EstimatedWindow {
                used_percent: 0.0,
                resets_at: now + 5 * 3600,
            });
        }
        let window_tokens: i64 = turns
            .iter()
            .filter(|&&(ts, _)| ts >= start && ts <= now)
            .map(|&(_, tok)| tok)
            .sum();
        let used_percent = ((window_tokens as f64 / cap as f64) * 100.0).clamp(0.0, 100.0);
        Some(EstimatedWindow {
            used_percent,
            resets_at,
        })
    });

    let seven_day = weekly_cap.map(|cap| {
        let week_start = now - 7 * 86_400;
        let week_tokens: i64 = turns
            .iter()
            .filter(|&&(ts, _)| ts >= week_start && ts <= now)
            .map(|&(_, tok)| tok)
            .sum();
        let used_percent = ((week_tokens as f64 / cap as f64) * 100.0).clamp(0.0, 100.0);
        // Rolling 7d window resets 7d after the earliest turn in the window (or now + 7d).
        let anchor = turns
            .iter()
            .find(|&&(ts, _)| ts >= week_start)
            .map(|&(ts, _)| ts)
            .unwrap_or(now);
        let resets_at = anchor + 7 * 86_400;
        EstimatedWindow {
            used_percent,
            resets_at,
        }
    });

    (five_hour, seven_day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{RequestFilters, RequestPeriod, RequestSource};

    #[test]
    fn appendix_c_fixture_merges_split_input_and_skips_synthetic() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let proj = root.join("projects").join("-home-user-tokenflow");
        fs::create_dir_all(&proj).expect("mkdir");

        let jsonl = proj.join("sess_1.jsonl");
        let content = concat!(
            r#"{"type":"assistant","timestamp":"2026-11-22T10:00:00Z","requestId":"req_1","sessionId":"sess_1","cwd":"/home/user/tokenflow","message":{"id":"msg_1","model":"claude-sonnet-4-5-20250929","usage":{"input_tokens":41,"output_tokens":12,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}"#,
            "\n",
            r#"{"type":"assistant","timestamp":"2026-11-22T10:00:01Z","requestId":"req_1","sessionId":"sess_1","message":{"id":"msg_1","model":"claude-sonnet-4-5-20250929","usage":{"input_tokens":5,"output_tokens":12,"cache_read_input_tokens":36,"cache_creation_input_tokens":0}}}"#,
            "\n",
            r#"{"type":"assistant","timestamp":"2026-11-22T10:01:00Z","requestId":"req_2","sessionId":"sess_1","message":{"id":"msg_2","model":"<synthetic>","usage":{"input_tokens":999,"output_tokens":999}}}"#,
            "\n",
            r#"{"type":"assistant","timestamp":"2026-11-22T10:02:00Z","requestId":"req_3","sessionId":"sess_1","isApiErrorMessage":true,"message":{"id":"msg_3","model":"claude-sonnet-4-5-20250929","usage":{"input_tokens":100,"output_tokens":10}}}"#,
            "\n",
        );
        fs::write(&jsonl, content).expect("write jsonl");

        let db = Db::open(&dir.path().join("test.db")).expect("db");
        let report = scan_claude_root(&db, root, 1_800_000_000).expect("scan");
        assert!(report.detected);
        assert_eq!(report.turns_changed, 2); // insert + merge of msg_1

        let details = db
            .claude_details(0, 2_000_000_000, "projects")
            .expect("details");
        assert_eq!(details.turns, 1);
        assert_eq!(details.rows.len(), 1);
        assert_eq!(details.rows[0].label, "tokenflow");
        assert_eq!(details.rows[0].total_tokens, 53);
        assert!((details.rows[0].cache_hit_rate - (36.0 / 41.0)).abs() < 1e-6);
    }

    #[test]
    fn advisor_iterations_subagents_and_partial_lines() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let sess_dir = root.join("projects").join("proj_a").join("sess_1");
        let sub_dir = sess_dir.join("subagents");
        fs::create_dir_all(&sub_dir).expect("mkdir");

        // Excluded journal.jsonl
        fs::write(
            sub_dir.join("journal.jsonl"),
            r#"{"type":"assistant","timestamp":"2026-11-22T10:00:00Z","requestId":"req_j","sessionId":"sess_1","message":{"id":"msg_j","model":"claude-sonnet-4-5","usage":{"input_tokens":100,"output_tokens":50}}}"#.to_string() + "\n",
        )
        .expect("write journal");

        // Included subagent file with advisor iteration + partial trailing line
        let agent_path = sub_dir.join("agent-1.jsonl");
        let line1 = r#"{"type":"assistant","timestamp":"2026-11-22T10:00:00Z","requestId":"req_a","sessionId":"sess_1","isSidechain":true,"message":{"id":"msg_a","model":"claude-sonnet-4-5","usage":{"input_tokens":10,"output_tokens":5,"iterations":[{"type":"advisor_message","model":"claude-opus-4-5","usage":{"input_tokens":20,"output_tokens":10}}]}}}"#;
        let partial = r#"{"type":"assistant","timestamp":"2026-11-22T10:01:00Z""#;
        fs::write(&agent_path, format!("{line1}\n{partial}")).expect("write agent");

        let db = Db::open(&dir.path().join("test.db")).expect("db");
        let report = scan_claude_root(&db, root, 1_800_000_000).expect("scan 1");
        assert_eq!(report.turns_changed, 2); // main + advisor

        let details = db
            .claude_details(0, 2_000_000_000, "models")
            .expect("details");
        assert_eq!(details.turns, 2);
        assert_eq!(details.rows.len(), 2);

        // Clear usage data removes Claude rows only
        let cleared = db.clear_usage_data().expect("clear");
        assert_eq!(cleared.claude_turns, 2);

        let count = db
            .count_requests(&RequestFilters {
                source: RequestSource::Claude,
                period: RequestPeriod::All,
                date: None,
                engines: vec![],
                models: vec![],
                endpoints: vec![],
            })
            .expect("count");
        assert_eq!(count.count, 0);
    }

    #[test]
    fn malformed_json_increments_parse_errors_and_continues() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let proj = root.join("projects").join("p1");
        fs::create_dir_all(&proj).expect("mkdir");
        let file = proj.join("s1.jsonl");
        let content = concat!(
            "not valid json\n",
            r#"{"type":"assistant","timestamp":"2026-11-22T10:00:00Z","requestId":"r1","sessionId":"s1","message":{"id":"m1","model":"claude-sonnet-4-5","usage":{"input_tokens":10,"output_tokens":5}}}"#,
            "\n"
        );
        fs::write(&file, content).expect("write");

        let db = Db::open(&dir.path().join("test.db")).expect("db");
        let report = scan_claude_root(&db, root, 1_800_000_000).expect("scan");
        assert_eq!(report.parse_errors, 1);
        assert_eq!(report.turns_changed, 1);
        let sync = db.claude_sync_status().expect("sync");
        assert_eq!(sync.parse_errors, 1);
    }
}
