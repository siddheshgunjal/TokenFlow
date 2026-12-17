//! Gemini scan orchestration: watermark-gated session-file scanning, pricing,
//! and batch insertion into `gemini_turns` / `gemini_file_state`.

use std::path::PathBuf;

use crate::{
    db::Db,
    error::AppError,
    gemini::session_parser::{self, DiscoveredSession},
    gemini_pricing::{compute_turn_cost, PRICING_VERSION},
    models::GeminiTurnInsert,
};

const MAX_FILES_PER_CYCLE: usize = 128;

#[derive(Debug, Default)]
pub struct ScanReport {
    pub indexing: bool,
    pub turns_changed: usize,
}

pub fn scan_gemini_root(db: &Db, root: &PathBuf, now: i64) -> Result<ScanReport, AppError> {
    let files = session_parser::discover_session_files(root);
    let files_seen = files.len();
    let detected = !files.is_empty();

    if detected {
        let seen_paths: Vec<String> = files.iter().map(|f| f.path_str.clone()).collect();
        db.gemini_mark_missing_file_states(&seen_paths, now)?;
    }

    let mut queue: Vec<(u8, DiscoveredSession)> = Vec::new();
    for file in files {
        let state = db.gemini_file_state(&file.path_str)?;
        match state {
            None => queue.push((0, file)),
            Some(ref s) if s.last_scanned_at == 0 => queue.push((0, file)),
            Some(ref s) if s.size != file.size || s.mtime != file.mtime => queue.push((1, file)),
            Some(_) => {}
        }
    }
    queue.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.mtime.cmp(&a.1.mtime)));

    let mut turns_changed = 0usize;
    let mut processed = 0usize;

    for (_priority, file) in &queue {
        if processed >= MAX_FILES_PER_CYCLE {
            break;
        }
        processed += 1;
        let stored = db.gemini_file_state(&file.path_str)?;
        let prior_errors = stored.as_ref().map(|s| s.parse_errors).unwrap_or(0);
        let mut offset = stored.as_ref().map(|s| s.offset).unwrap_or(0).max(0) as u64;

        // Truncation or rewrite resets the JSONL offset.
        if let Some(s) = stored.as_ref() {
            if (file.size as u64) < offset || file.mtime < s.mtime {
                offset = 0;
            }
        }

        let (turns, new_offset, new_errors) = if file.source_kind == "cli-jsonl" {
            session_parser::parse_jsonl_file(&file.path, offset, file.size, file.mtime, None)?
        } else {
            let (t, _, e) =
                session_parser::parse_json_file(&file.path, &file.source_kind, file.mtime, None)?;
            (t, file.size as u64, e)
        };

        let mut changed = 0usize;
        for turn in &turns {
            let priced = compute_turn_cost(
                &turn.model,
                turn.input_tokens,
                turn.output_tokens,
                turn.cache_read_tokens,
                turn.cache_write_tokens,
            );
            let insert = GeminiTurnInsert {
                dedup_key: turn.dedup_key.clone(),
                source_kind: file.source_kind.clone(),
                session_id: turn.session_id.clone(),
                project_key: file.project_key.clone(),
                project_path: None,
                project_label: Some(file.project_key.clone()),
                model: turn.model.clone(),
                created_at: turn.created_at,
                created_at_ms: turn.created_at_ms,
                input_tokens: turn.input_tokens,
                output_tokens: turn.output_tokens,
                cache_read_tokens: turn.cache_read_tokens,
                cache_write_tokens: turn.cache_write_tokens,
                reasoning_tokens: turn.reasoning_tokens,
                cost_usd: priced.cost_usd,
                priced: priced.priced,
                pricing_version: PRICING_VERSION,
                source_path: Some(file.path_str.clone()),
            };
            if db.gemini_insert_or_ignore_turn(&insert)? {
                changed += 1;
            }
        }

        db.gemini_upsert_file_state(&crate::models::GeminiFileState {
            path: file.path_str.clone(),
            source_kind: file.source_kind.clone(),
            size: file.size,
            mtime: file.mtime,
            offset: new_offset as i64,
            state_json: None,
            last_scanned_at: now,
            parse_errors: prior_errors + new_errors as i64,
            missing_since: None,
        })?;

        turns_changed += changed;
    }

    let files_pending = queue.len().saturating_sub(processed);
    let indexing = files_pending > 0;

    db.gemini_update_sync(now, files_seen, files_pending, indexing, None)?;

    Ok(ScanReport {
        indexing,
        turns_changed,
    })
}
