//! Antigravity scan orchestration: watermark-gated DB scanning, pricing, and
//! batch insertion into `antigravity_turns` / `antigravity_file_state`.

use std::path::PathBuf;

use crate::{
    antigravity::db_parser::{self, DiscoveredDb},
    antigravity_pricing::{compute_turn_cost, PRICING_VERSION},
    db::Db,
    error::AppError,
    models::AntigravityTurnInsert,
};

/// Per-cycle cap on how many conversation DBs to (re)scan, newest first.
const MAX_DBS_PER_CYCLE: usize = 64;

#[derive(Debug, Default)]
pub struct ScanReport {
    pub indexing: bool,
    pub turns_changed: usize,
}

/// Scans every Antigravity conversation DB whose watermark changed, inserting
/// new turns and updating per-file state. Mirrors `claude::parser::scan_claude_root`.
pub fn scan_antigravity_roots(
    db: &Db,
    roots: &[(PathBuf, String)],
    now: i64,
) -> Result<ScanReport, AppError> {
    let files = db_parser::discover_conversation_dbs(roots);
    let files_seen = files.len();
    let detected = !files.is_empty();

    if detected {
        let seen_paths: Vec<String> = files.iter().map(|f| f.path_str.clone()).collect();
        db.antigravity_mark_missing_file_states(&seen_paths, now)?;
    }

    // Prioritize: never-scanned and changed DBs first, newest mtime first.
    let mut queue: Vec<(u8, DiscoveredDb)> = Vec::new();
    for file in files {
        let state = db.antigravity_file_state(&file.path_str)?;
        match state {
            None => queue.push((0, file)),
            Some(ref s) if s.last_scanned_at == 0 => queue.push((0, file)),
            Some(ref s)
                if s.size != file.size
                    || s.mtime != file.mtime
                    || s.wal_size != file.wal_size
                    || s.wal_mtime != file.wal_mtime =>
            {
                queue.push((1, file))
            }
            Some(_) => {}
        }
    }
    queue.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.mtime.cmp(&a.1.mtime)));

    let mut turns_changed = 0usize;
    let mut processed = 0usize;

    for (_priority, file) in &queue {
        if processed >= MAX_DBS_PER_CYCLE {
            break;
        }
        processed += 1;
        let stored = db.antigravity_file_state(&file.path_str)?;
        let last_gen_idx = stored.as_ref().map(|s| s.last_gen_idx).unwrap_or(-1);
        let prior_errors = stored.as_ref().map(|s| s.parse_errors).unwrap_or(0);

        let outcome = db_parser::parse_conversation_db(
            &file.path,
            last_gen_idx,
            &file.source_kind,
            file.mtime,
        )?;

        let mut changed = 0usize;
        for turn in &outcome.turns {
            let priced = compute_turn_cost(
                &turn.model,
                turn.input_tokens,
                turn.output_tokens,
                turn.cache_read_tokens,
                turn.cache_write_tokens,
            );
            let insert = AntigravityTurnInsert {
                dedup_key: turn.dedup_key.clone(),
                source_kind: file.source_kind.clone(),
                session_id: turn.session_id.clone(),
                project_key: turn.session_id.clone(),
                project_path: None,
                project_label: Some(file.source_kind.clone()),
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
            if db.antigravity_insert_or_ignore_turn(&insert)? {
                changed += 1;
            }
        }

        db.antigravity_upsert_file_state(&crate::models::AntigravityFileState {
            path: file.path_str.clone(),
            source_kind: file.source_kind.clone(),
            size: file.size,
            mtime: file.mtime,
            wal_size: file.wal_size,
            wal_mtime: file.wal_mtime,
            last_gen_idx: outcome.max_gen_idx,
            state_json: None,
            last_scanned_at: now,
            parse_errors: prior_errors + outcome.parse_errors as i64,
            missing_since: None,
        })?;

        turns_changed += changed;
    }

    let files_pending = queue.len().saturating_sub(processed);
    let indexing = files_pending > 0;

    db.antigravity_update_sync(now, files_seen, files_pending, indexing, None)?;

    Ok(ScanReport {
        indexing,
        turns_changed,
    })
}
