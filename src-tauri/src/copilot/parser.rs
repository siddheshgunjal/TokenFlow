use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};

use crate::{
    claude::parser::home_dir,
    copilot::vscode::{self, VscodeRequestView},
    db::Db,
    error::AppError,
    models::CopilotFileState,
};

pub const PER_CYCLE_BYTE_BUDGET: u64 = 16 * 1024 * 1024; // 16 MiB

/// CLI turns recorded in both `session-state/events.jsonl` and
/// `session-store.db` (or the Desktop `data.db`) are deduplicated when their
/// `created_at_ms` values fall within this window of each other for the same
/// session, so the same model response is never counted twice.
pub const CLI_DEDUP_WINDOW_MS: i64 = 20;

/// A VS Code request without authoritative `result.metadata.outputTokens` is
/// only finalized once its session file has been idle (unmodified) for this
/// many seconds, so streaming transcripts are never undercounted.
pub const VSCODE_FINALIZE_IDLE_SECS: i64 = 120;

#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    pub path: PathBuf,
    pub path_str: String,
    pub size: i64,
    pub mtime: i64,
    /// `vscode` | `vscode-insiders` | `vscodium` | `vscodium-insiders` |
    /// `code-oss` | `cli-state` | `otel`
    pub source_kind: String,
    /// VS Code workspace attribution decoded from the sibling
    /// `workspace.json` `folder` URI (`None` for CLI/OTel and empty windows).
    pub project_path: Option<String>,
}

#[derive(Debug, Default)]
#[allow(dead_code)]
pub struct CopilotScanReport {
    pub detected: bool,
    pub files_seen: usize,
    pub files_pending: usize,
    pub indexing: bool,
    pub turns_changed: usize,
    pub parse_errors: usize,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LineOutcome {
    #[default]
    Ignored,
    Changed,
    Error,
}

/// Reconstruction state for one source file, persisted as `state_json` in
/// `copilot_file_state`. Only VS Code files keep meaningful state; CLI and
/// OTel lines are self-contained and store `None`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileScanState {
    // --- VS Code chatSessions (kind 0/1/2 mutation replay) ---
    pub vscode_session_id: Option<String>,
    pub vscode_requests: Vec<VscodeRequestView>,

    // --- CLI session-state events.jsonl ---
    pub cli_model: Option<String>,
    pub cli_cwd: Option<String>,
    /// True once at least one `session.usage_record` was seen; `session.shutdown`
    /// token deltas are only used as a fallback when this is false.
    pub cli_has_usage_records: bool,
    /// True once a `session.shutdown` accounting snapshot has been emitted
    /// for this file. The snapshot is cumulative per session, so later
    /// shutdowns must not contribute again.
    #[serde(default)]
    pub cli_shutdown_emitted: bool,
}

/// Resolves the Copilot CLI/Desktop root directory.
/// Order: explicit `copilot_config_dir` setting -> `COPILOT_HOME` env -> `~/.copilot`.
pub fn resolve_copilot_root(configured_dir: &str) -> Option<PathBuf> {
    let trimmed = configured_dir.trim();
    if !trimmed.is_empty() {
        return Some(PathBuf::from(trimmed));
    }
    if let Ok(env_dir) = std::env::var("COPILOT_HOME") {
        let env_trimmed = env_dir.trim();
        if !env_trimmed.is_empty() {
            return Some(PathBuf::from(env_trimmed));
        }
    }
    home_dir().map(|h| h.join(".copilot"))
}

/// Builds a [`DiscoveredFile`] from filesystem metadata, or `None` when the
/// path is missing or unreadable.
pub fn stat_discovered(
    path: &Path,
    source_kind: &str,
    project_path: Option<String>,
) -> Option<DiscoveredFile> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let size = meta.len() as i64;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Some(DiscoveredFile {
        path_str: path.to_string_lossy().to_string(),
        path: path.to_path_buf(),
        size,
        mtime,
        source_kind: source_kind.to_string(),
        project_path,
    })
}

/// True for every VS Code-family source kind (Cursor is never one of them).
pub fn is_vscode_kind(kind: &str) -> bool {
    matches!(
        kind,
        "vscode" | "vscode-insiders" | "vscodium" | "vscodium-insiders" | "code-oss"
    )
}

/// Converts a raw epoch value (seconds, ms, µs, ns, or an RFC-3339 string)
/// into milliseconds, tolerating whichever unit the source happens to use.
pub fn as_epoch_ms(value: &serde_json::Value) -> Option<i64> {
    match value {
        serde_json::Value::Number(n) => {
            let v = n.as_f64()?;
            if v <= 0.0 {
                return None;
            }
            if v >= 1e17 {
                Some((v / 1e6) as i64) // nanoseconds
            } else if v >= 1e14 {
                Some((v / 1e3) as i64) // microseconds
            } else if v >= 1e11 {
                Some(v as i64) // milliseconds
            } else {
                Some((v * 1e3) as i64) // seconds
            }
        }
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            if let Ok(v) = trimmed.parse::<i64>() {
                return as_epoch_ms(&serde_json::Value::Number(serde_json::Number::from(v)));
            }
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
                return Some(dt.timestamp_millis());
            }
            // Bare `YYYY-MM-DD` dates (e.g. GitHub's `quota_reset_date`)
            // mean midnight UTC of that day.
            if let Ok(date) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
                return date
                    .and_hms_opt(0, 0, 0)
                    .map(|dt| dt.and_utc().timestamp_millis());
            }
            // SQLite's `datetime('now')` default (used by `session-store.db`
            // columns) writes space-separated timestamps without a zone;
            // they are always UTC.
            chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f")
                .ok()
                .map(|dt| dt.and_utc().timestamp_millis())
        }
        _ => None,
    }
}

#[derive(Debug, Default)]
pub struct StreamScanOutcome {
    pub turns_changed: usize,
    pub parse_errors: usize,
    pub files_pending: usize,
}

/// Incremental scan of every discovered stream file (VS Code chatSessions,
/// CLI `events.jsonl`, OTel JSONL) under a shared per-cycle byte budget,
/// newest-modified first. Mirrors `codex::parser::scan_codex_dir`: unchanged
/// files are skipped via the `size`/`mtime`/`offset` watermark, truncated
/// files restart from offset 0, and only newline-terminated lines commit
/// progress.
pub fn scan_stream_files(
    db: &Db,
    files: &[DiscoveredFile],
    budget: u64,
) -> Result<StreamScanOutcome, AppError> {
    let now = chrono::Utc::now().timestamp();
    let mut bytes_budget = budget;
    let mut turns_changed = 0usize;
    let mut parse_errors = 0usize;
    let mut files_pending = 0usize;

    for (idx, file) in files.iter().enumerate() {
        let existing = db.copilot_file_state(&file.path_str)?;
        let unchanged = existing.as_ref().is_some_and(|st| {
            st.size == file.size && st.mtime == file.mtime && st.offset >= file.size
        });

        let mut state: FileScanState = existing
            .as_ref()
            .and_then(|st| st.state_json.as_deref())
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default();

        // Unchanged files are skipped outright, except VS Code files that
        // still hold requests awaiting idle finalization (transcripts without
        // authoritative output tokens), which need the emit pass.
        if unchanged && !(is_vscode_kind(&file.source_kind) && !vscode_state_complete(&state)) {
            continue;
        }

        let (mut offset, truncated) = match &existing {
            Some(st) if file.size < st.offset => (0i64, true),
            Some(st) => (st.offset.max(0), false),
            None => (0i64, false),
        };
        if truncated {
            state = FileScanState::default();
        }

        if bytes_budget == 0 {
            files_pending = files.len().saturating_sub(idx);
            break;
        }

        let prev_parse_errors = existing.as_ref().map(|st| st.parse_errors).unwrap_or(0);
        let scan = scan_single_file(db, file, &mut offset, &mut state, bytes_budget, now)?;
        bytes_budget = bytes_budget.saturating_sub(scan.bytes_read);
        turns_changed += scan.turns_changed;
        parse_errors += scan.parse_errors;

        // VS Code needs the reconstructed request list across cycles; CLI
        // files need `cli_cwd`/`cli_model`/`cli_has_usage_records` so a file
        // split across byte-budget cycles keeps its session context (and so
        // a late `session.shutdown` is not mistaken for a no-usage session).
        let state_json = if is_vscode_kind(&file.source_kind) || file.source_kind == "cli-state" {
            serde_json::to_string(&state).ok()
        } else {
            None
        };

        db.copilot_upsert_file_state(&CopilotFileState {
            path: file.path_str.clone(),
            source_kind: file.source_kind.clone(),
            size: file.size,
            mtime: file.mtime,
            offset,
            state_json,
            last_scanned_at: now,
            parse_errors: prev_parse_errors + scan.parse_errors as i64,
            missing_since: None,
        })?;

        if scan.hit_budget {
            files_pending = files.len().saturating_sub(idx + 1) + usize::from(offset < file.size);
            break;
        }
    }

    Ok(StreamScanOutcome {
        turns_changed,
        parse_errors,
        files_pending,
    })
}

/// True when every reconstructed VS Code request is settled: emitted,
/// explicitly skipped, carrying authoritative output tokens, or superseded by
/// a later request in the same session.
fn vscode_state_complete(state: &FileScanState) -> bool {
    let count = state.vscode_requests.len();
    state.vscode_requests.iter().enumerate().all(|(idx, req)| {
        req.emitted
            || req.skipped
            || req.output_tokens.is_some()
            || req.idle_finalized
            || idx + 1 < count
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
    state: &mut FileScanState,
    budget: u64,
    now: i64,
) -> Result<SingleFileScan, AppError> {
    let mut bytes_read = 0u64;
    let mut turns_changed = 0usize;
    let mut parse_errors = 0usize;
    let mut hit_budget = false;

    let mut f = match File::open(&file.path) {
        Ok(f) => f,
        // The file vanished between discovery and scan; treat as a no-op.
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
    let mut buf = String::new();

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
        // line being written by the editor/CLI is re-read cleanly next cycle.
        if !buf.ends_with('\n') {
            break;
        }
        *offset += n as i64;
        bytes_read += n as u64;

        let trimmed = buf.trim();
        if trimmed.is_empty() {
            continue;
        }

        let outcome = if is_vscode_kind(&file.source_kind) {
            match vscode::apply_mutation_line(state, trimmed) {
                Ok(()) => LineOutcome::Ignored,
                Err(_) => LineOutcome::Error,
            }
        } else {
            match file.source_kind.as_str() {
                "cli-state" => crate::copilot::cli::apply_event_line(db, file, trimmed, state)?,
                "otel" => crate::copilot::otel::apply_line(db, file, trimmed, state)?,
                _ => LineOutcome::Ignored,
            }
        };

        match outcome {
            LineOutcome::Changed => turns_changed += 1,
            LineOutcome::Ignored => {}
            LineOutcome::Error => parse_errors += 1,
        }
    }

    // VS Code turns are emitted after the whole file pass so mutations that
    // finalize a request are visible in the same cycle.
    if is_vscode_kind(&file.source_kind) {
        let idle = now >= file.mtime + VSCODE_FINALIZE_IDLE_SECS;
        turns_changed += vscode::emit_vscode_turns(db, file, state, idle)?;
    }

    Ok(SingleFileScan {
        bytes_read,
        turns_changed,
        parse_errors,
        hit_budget,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn test_db() -> (TempDir, Db) {
        let dir = TempDir::new().expect("tempdir");
        let db = Db::open(&dir.path().join("test.db")).expect("db open");
        (dir, db)
    }

    #[test]
    fn epoch_conversion_handles_seconds_ms_and_rfc3339() {
        let s = serde_json::json!(1_764_000_000i64);
        assert_eq!(as_epoch_ms(&s), Some(1_764_000_000_000));
        let ms = serde_json::json!(1_764_000_000_000i64);
        assert_eq!(as_epoch_ms(&ms), Some(1_764_000_000_000));
        let iso = serde_json::json!("2025-11-24T16:00:00Z");
        assert_eq!(as_epoch_ms(&iso), Some(1_764_000_000_000));
        assert_eq!(as_epoch_ms(&serde_json::json!("not-a-time")), None);
    }

    #[test]
    fn incremental_resume_appends_only_new_lines() {
        let (_dir, db) = test_db();
        let tmp = TempDir::new().expect("tmp");
        let file_path = tmp.path().join("session.jsonl");

        let line = |i: i64| {
            serde_json::json!({
                "kind": 2,
                "k": ["requests"],
                "v": [{
                    "modelId": "copilot/gpt-4o",
                    "promptTokens": 100 * i,
                    "completionTokens": 50 * i,
                    "result": { "metadata": { "outputTokens": 50 * i } }
                }]
            })
            .to_string()
        };

        // First cycle: one complete request.
        fs::write(&file_path, format!("{}\n", line(1))).expect("write");
        let files = vec![stat_discovered(&file_path, "vscode", None).expect("stat")];
        let r1 = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan 1");
        assert_eq!(r1.turns_changed, 1);

        // Second cycle: file grew by one request; only the new line is read.
        let mut combined = fs::read_to_string(&file_path).expect("read");
        combined.push_str(&format!("{}\n", line(2)));
        fs::write(&file_path, &combined).expect("rewrite");
        let files = vec![stat_discovered(&file_path, "vscode", None).expect("stat")];
        let r2 = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan 2");
        assert_eq!(r2.turns_changed, 1);

        // Third cycle: unchanged file, everything settled -> no work.
        let r3 = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan 3");
        assert_eq!(r3.turns_changed, 0);

        let now = chrono::Utc::now().timestamp();
        let range = db
            .copilot_usage_range(now - 86_400, now + 86_400, "day")
            .expect("range");
        assert_eq!(range.totals.turns, 2);
    }
}
