use std::{
    collections::HashSet,
    io::Write,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use chrono::{Datelike, Local, NaiveDate, TimeZone};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension, Row};

use crate::{
    claude_pricing::compute_turn_cost,
    error::AppError,
    models::{
        short_model_name, AntigravityDetailRow, AntigravityDetails, AntigravityFileState,
        AntigravityLimitWindowStored, AntigravityLimitsStored, AntigravityTurnInsert,
        AntigravityUsageRange, AntigravityUsageTotals, BalanceInfoInput, BalanceSnapshot,
        ClaudeDetailRow, ClaudeDetails, ClaudeFileState, ClaudeLimitWindowStored,
        ClaudeLimitsStored, ClaudeSync, ClaudeTurnInsert, ClaudeUsageBucket, ClaudeUsageRange,
        ClaudeUsageTotals, ClearDataResult, CodexDetailRow, CodexDetails, CodexFileState,
        CodexLimitWindowStored, CodexLimitsStored, CodexTurnInsert, CodexUsageRange,
        CodexUsageTotals, CopilotBillingSync, CopilotCreditBalanceInsert, CopilotCreditBalanceRow,
        CopilotDetailRow, CopilotDetails, CopilotFileState, CopilotLimitWindowStored,
        CopilotLimitsStored, CopilotTurnInsert, CopilotUsageRange, CopilotUsageTotals, DailyUsage,
        DashboardSummary, DayUsageDetail, DeepSeekSyncStatus, GeminiDetailRow, GeminiDetails,
        GeminiFileState, GeminiLimitWindowStored, GeminiLimitsStored, GeminiTurnInsert,
        GeminiUsageRange, GeminiUsageTotals, HourlyUsage, LocalEngine, MistralBalanceSnapshot,
        MistralDetailRow, MistralFileState, MistralLimitWindowStored, MistralLimitsState,
        MistralLimitsStored, MistralRecentSession, MistralTurnInsert, MistralUsageRange,
        MistralUsageTotals, ModelCatalogEntry, ModelHourlyUsage, ModelMutationResult,
        ModelPerformance, ModelPerformanceEntry, ModelRef, ModelUsage, OllamaLog, OllamaLogInsert,
        OpenCodeBillingSync, OpenCodeCreditBalanceInsert, OpenCodeCreditBalanceRow,
        OpenCodeDetailRow, OpenCodeDetails, OpenCodeFileState, OpenCodeLimitWindowStored,
        OpenCodeLimitsStored, OpenCodeTurnInsert, OpenCodeUsageRange, OpenCodeUsageTotals,
        OpenRouterSnapshot, OpenRouterSyncStatus, ProxyStatus, RequestCount, RequestExportResult,
        RequestFilterOptions, RequestFilters, RequestSource, SpeedSummary, TimingSource, Totals,
        SNAPSHOT_RANGE_DAYS,
    },
};

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_cached_prompt_tokens.sql"),
    include_str!("../migrations/0003_request_timings.sql"),
    include_str!("../migrations/0004_claude_usage.sql"),
    include_str!("../migrations/0005_codex_usage.sql"),
    include_str!("../migrations/0006_local_engines.sql"),
    include_str!("../migrations/0007_copilot_usage.sql"),
    include_str!("../migrations/0008_short_model_names.sql"),
    include_str!("../migrations/0009_antigravity_gemini_usage.sql"),
    include_str!("../migrations/0010_opencode_usage.sql"),
    include_str!("../migrations/0011_openrouter.sql"),
    include_str!("../migrations/0012_mistral.sql"),
    include_str!("../migrations/0013_mistral_hourly.sql"),
];

/// A small SQLite wrapper.
///
/// A single WAL-mode connection is shared behind a mutex. Writes are serialized,
/// which is exactly what an embedded analytics workload wants, and `spawn_blocking`
/// is used by callers so the Tokio reactor is never blocked by disk I/O.
#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self, AppError> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }

        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        // Legacy API keys are removed with `delete_setting_secure`. Zeroing
        // deleted cells keeps the plaintext out of free pages.
        conn.pragma_update(None, "secure_delete", true)?;
        let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // Bound the connection's page cache (default is ~2 MiB) and cap how
        // large the WAL file may remain after a checkpoint. The connection is
        // owned by the core for the whole session, so an explicit cap keeps a
        // long-lived desktop process honest.
        conn.pragma_update(None, "cache_size", -1000)?;
        conn.pragma_update(None, "journal_size_limit", 8 * 1024 * 1024)?;
        run_migrations(&conn)?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, AppError> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), AppError> {
        let conn = self.lock();
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT INTO settings (key, value, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                updated_at = excluded.updated_at",
            params![key, value, now],
        )?;
        Ok(())
    }

    /// Deletes a setting and scrubs the SQLite file so a removed secret is not
    /// left in the WAL or in free pages. Used only for the legacy API key.
    pub fn delete_setting_secure(&self, key: &str) -> Result<(), AppError> {
        let conn = self.lock();
        let deleted = conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        if deleted == 0 {
            return Ok(());
        }

        if let Err(err) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
            tracing::debug!(%err, "could not truncate the WAL after deleting a secret");
        }

        // VACUUM rewrites the database without free pages. It runs only when a
        // legacy secret was actually removed, so normal startup pays no cost.
        conn.execute_batch("VACUUM;")?;
        Ok(())
    }

    pub fn insert_ollama_log(&self, log: &OllamaLogInsert) -> Result<bool, AppError> {
        let conn = self.lock();
        let engine = LocalEngine::normalize_db(&log.engine);
        let model = short_model_name(&log.model);
        let changed = conn.execute(
            "INSERT OR IGNORE INTO ollama_logs
                (request_id, engine, model, endpoint, prompt_tokens, completion_tokens,
                 cached_prompt_tokens, created_at, duration_ms,
                 prompt_eval_duration_ns, eval_duration_ns, timing_source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                &log.request_id,
                &engine,
                model,
                &log.endpoint,
                log.prompt_tokens,
                log.completion_tokens,
                log.cached_prompt_tokens,
                log.created_at,
                log.duration_ms,
                log.prompt_eval_duration_ns,
                log.eval_duration_ns,
                log.timing_source.map(|source| source.as_str())
            ],
        )?;
        Ok(changed > 0)
    }

    pub fn insert_deepseek_balances(
        &self,
        is_available: bool,
        balances: &[BalanceInfoInput],
        created_at: i64,
    ) -> Result<Vec<BalanceSnapshot>, AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut snapshots = Vec::with_capacity(balances.len());

        {
            let mut stmt = tx.prepare(
                "INSERT INTO deepseek_balances
                    (is_available, balance, currency, granted_balance, topped_up_balance, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;

            for balance in balances {
                stmt.execute(params![
                    is_available,
                    &balance.total_balance,
                    &balance.currency,
                    &balance.granted_balance,
                    &balance.topped_up_balance,
                    created_at
                ])?;

                snapshots.push(BalanceSnapshot {
                    is_available,
                    total_balance: balance.total_balance.clone(),
                    currency: balance.currency.clone(),
                    granted_balance: balance.granted_balance.clone(),
                    topped_up_balance: balance.topped_up_balance.clone(),
                    peak_balance: None,
                    created_at,
                });
            }
        }

        tx.commit()?;
        Ok(snapshots)
    }

    pub fn record_deepseek_success(&self, at: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO deepseek_sync (id, last_success_at, last_error, last_error_at)
             VALUES (1, ?1, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET
                last_success_at = excluded.last_success_at,
                last_error = NULL,
                last_error_at = NULL",
            params![at],
        )?;
        Ok(())
    }

    pub fn record_deepseek_error(&self, message: &str, at: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO deepseek_sync (id, last_success_at, last_error, last_error_at)
             VALUES (1, NULL, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, at],
        )?;
        Ok(())
    }

    pub fn deepseek_sync_status(&self) -> Result<DeepSeekSyncStatus, AppError> {
        let conn = self.lock();
        let status = conn
            .query_row(
                "SELECT last_success_at, last_error, last_error_at
                 FROM deepseek_sync WHERE id = 1",
                [],
                |row| {
                    Ok(DeepSeekSyncStatus {
                        last_success_at: row.get(0)?,
                        last_error: row.get(1)?,
                        last_error_at: row.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(status.unwrap_or_default())
    }

    /// Returns balance samples for one currency in the interval
    /// `[since, until)`, oldest first. The timestamps are Unix seconds in UTC;
    /// callers project them to local calendar ranges.
    pub fn balance_history(
        &self,
        currency: &str,
        since: i64,
        until: i64,
    ) -> Result<Vec<BalanceSnapshot>, AppError> {
        let conn = self.lock();
        Ok(balance_history(&conn, currency, since, until)?)
    }

    pub fn latest_balances(&self) -> Result<Vec<BalanceSnapshot>, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT is_available, balance, currency, granted_balance, topped_up_balance, created_at
             FROM deepseek_balances
             WHERE id IN (SELECT MAX(id) FROM deepseek_balances GROUP BY currency)
             ORDER BY currency ASC",
        )?;
        let rows = stmt.query_map([], map_balance_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn clear_usage_data(&self) -> Result<ClearDataResult, AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let ollama_logs = tx.execute("DELETE FROM ollama_logs", [])?;
        let deepseek_balances = tx.execute("DELETE FROM deepseek_balances", [])?;
        tx.execute("DELETE FROM deepseek_sync", [])?;
        let claude_turns = tx.execute("DELETE FROM claude_turns", [])?;
        let claude_limit_samples = tx.execute("DELETE FROM claude_limits_samples", [])?;
        tx.execute("DELETE FROM claude_limit_windows", [])?;
        tx.execute("DELETE FROM claude_limits_state", [])?;
        tx.execute("DELETE FROM claude_sync", [])?;
        tx.execute("DELETE FROM claude_file_state", [])?;
        let codex_turns = tx.execute("DELETE FROM codex_turns", [])?;
        let codex_limit_samples = tx.execute("DELETE FROM codex_limits_samples", [])?;
        tx.execute("DELETE FROM codex_limit_windows", [])?;
        tx.execute("DELETE FROM codex_limits_state", [])?;
        tx.execute("DELETE FROM codex_sync", [])?;
        tx.execute("DELETE FROM codex_file_state", [])?;
        let copilot_turns = tx.execute("DELETE FROM copilot_turns", [])?;
        let copilot_limit_samples = tx.execute("DELETE FROM copilot_limits_samples", [])?;
        let copilot_credit_balances = tx.execute("DELETE FROM copilot_credit_balances", [])?;
        tx.execute("DELETE FROM copilot_limit_windows", [])?;
        tx.execute("DELETE FROM copilot_limits_state", [])?;
        tx.execute("DELETE FROM copilot_sync", [])?;
        tx.execute("DELETE FROM copilot_file_state", [])?;
        tx.execute("DELETE FROM copilot_billing_sync", [])?;
        let opencode_turns = tx.execute("DELETE FROM opencode_turns", [])?;
        let opencode_limit_samples = tx.execute("DELETE FROM opencode_limits_samples", [])?;
        let opencode_credit_balances = tx.execute("DELETE FROM opencode_credit_balances", [])?;
        tx.execute("DELETE FROM opencode_limit_windows", [])?;
        tx.execute("DELETE FROM opencode_limits_state", [])?;
        tx.execute("DELETE FROM opencode_sync", [])?;
        tx.execute("DELETE FROM opencode_file_state", [])?;
        tx.execute("DELETE FROM opencode_billing_sync", [])?;
        let openrouter_balances = tx.execute("DELETE FROM openrouter_balances", [])?;
        tx.execute("DELETE FROM openrouter_sync", [])?;
        let mistral_turns = tx.execute("DELETE FROM mistral_turns", [])?;
        let mistral_limit_samples = tx.execute("DELETE FROM mistral_limits_samples", [])?;
        let mistral_balances = tx.execute("DELETE FROM mistral_balances", [])?;
        tx.execute("DELETE FROM mistral_limit_windows", [])?;
        tx.execute("DELETE FROM mistral_limits_state", [])?;
        tx.execute("DELETE FROM mistral_sync", [])?;
        tx.execute("DELETE FROM mistral_file_state", [])?;
        tx.execute("DELETE FROM mistral_billing_sync", [])?;
        tx.execute("DELETE FROM mistral_hourly_usage", [])?;
        tx.commit()?;

        // A bulk delete leaves the WAL holding every removed page; truncate it
        // immediately instead of waiting for the next maintenance tick.
        if let Err(err) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
            tracing::debug!(%err, "WAL checkpoint after clearing usage data failed");
        }

        Ok(ClearDataResult {
            ollama_logs,
            deepseek_balances,
            claude_turns,
            claude_limit_samples,
            codex_turns,
            codex_limit_samples,
            copilot_turns,
            copilot_limit_samples,
            copilot_credit_balances,
            opencode_turns,
            opencode_limit_samples,
            opencode_credit_balances,
            openrouter_balances,
            mistral_turns,
            mistral_limit_samples,
            mistral_balances,
        })
    }

    /// Periodic storage maintenance run by the DeepSeek poll worker.
    ///
    /// Best-effort WAL flush before the idle re-exec replaces the process.
    ///
    /// `exec` skips destructors, so this is the last chance to fold the WAL
    /// back into the main database cleanly.
    #[cfg(target_os = "linux")]
    pub fn checkpoint(&self) {
        let conn = self.lock();
        if let Err(err) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
            tracing::debug!(%err, "WAL checkpoint before idle recycle failed");
        }
    }

    /// Truncates the WAL during periodic maintenance. All historical usage,
    /// balance samples, and limit samples are retained indefinitely unless
    /// explicitly cleared by the user — with the exception of OpenCode Zen
    /// credit-balance and Go limit samples, OpenRouter balance samples, and
    /// Mistral balance and limit samples, which are pruned after 90 days.
    pub fn run_maintenance(&self, now: i64) -> Result<usize, AppError> {
        let conn = self.lock();
        if let Err(err) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
            tracing::debug!(%err, "WAL checkpoint skipped");
        }

        let cutoff = now - 90 * 86_400;
        let pruned_balances = conn.execute(
            "DELETE FROM opencode_credit_balances WHERE sample_at < ?1",
            params![cutoff],
        )?;
        let pruned_limits = conn.execute(
            "DELETE FROM opencode_limits_samples WHERE sampled_at < ?1",
            params![cutoff],
        )?;
        let pruned_openrouter = conn.execute(
            "DELETE FROM openrouter_balances WHERE sample_at < ?1",
            params![cutoff],
        )?;
        let pruned_mistral_balances = conn.execute(
            "DELETE FROM mistral_balances WHERE sample_at < ?1",
            params![cutoff],
        )?;
        let pruned_mistral_limits = conn.execute(
            "DELETE FROM mistral_limits_samples WHERE sampled_at < ?1",
            params![cutoff],
        )?;

        Ok(pruned_balances
            + pruned_limits
            + pruned_openrouter
            + pruned_mistral_balances
            + pruned_mistral_limits)
    }

    /// Builds a dashboard aggregate for the core-owned fixed range.
    ///
    /// The range is always [`SNAPSHOT_RANGE_DAYS`]; there is no per-call
    /// parameter so every window renders the same data. `revision`,
    /// `generated_at`, and `proxy` are left at their zero values and filled in
    /// by [`crate::snapshot::SnapshotService`].
    pub fn snapshot(&self) -> Result<DashboardSummary, AppError> {
        self.dashboard(crate::models::SNAPSHOT_RANGE_DAYS)
    }

    /// Legacy per-range dashboard builder. Kept so the deprecated
    /// `get_dashboard` alias and the test suite keep working; the snapshot
    /// service always goes through [`Db::snapshot`].
    pub fn dashboard(&self, range_days: u32) -> Result<DashboardSummary, AppError> {
        let conn = self.lock();
        let range_days = range_days.clamp(1, 3650);
        let today = Local::now().date_naive();
        let today_start = local_midnight(today);
        let range_start = local_midnight(today - chrono::Duration::days(i64::from(range_days) - 1));
        let heatmap_start = local_midnight(today - chrono::Duration::days(364));

        let range_usage = totals_since(&conn, range_start)?;
        let today_usage = totals_since(&conn, today_start)?;

        let models = models_since(&conn, range_start)?;
        let daily = daily_since(&conn, heatmap_start)?;
        let recent = recent_logs(&conn, 15)?;
        let latest_balance = latest_balance(&conn)?;
        let streak_days = compute_streak(&daily, today);

        Ok(DashboardSummary {
            // Filled in by the snapshot service; the raw DB build uses 0.
            revision: 0,
            generated_at: chrono::Utc::now().timestamp(),
            range_days,
            totals: Totals {
                new_input_tokens: range_usage.new_input_tokens,
                output_tokens: range_usage.output_tokens,
                total_tokens: range_usage.new_input_tokens + range_usage.output_tokens,
                requests: range_usage.requests,
                today_peak_context_tokens: today_usage.peak_context_tokens,
                latest_context_tokens: today_usage.latest_context_tokens,
                latest_cached_input_tokens: today_usage.latest_cached_input_tokens,
                today_new_input_tokens: today_usage.new_input_tokens,
                today_output_tokens: today_usage.output_tokens,
                today_tokens: today_usage.new_input_tokens + today_usage.output_tokens,
                today_requests: today_usage.requests,
                cache_hit_rate: cache_hit_rate(
                    range_usage.cached_prompt_tokens,
                    range_usage.prompt_tokens,
                ),
                today_cache_hit_rate: cache_hit_rate(
                    today_usage.cached_prompt_tokens,
                    today_usage.prompt_tokens,
                ),
                generation_tokens_per_sec: tokens_per_sec(
                    Some(range_usage.native_eval_tokens),
                    Some(range_usage.native_eval_ns),
                ),
                prefill_tokens_per_sec: tokens_per_sec(
                    Some(range_usage.native_prefill_tokens),
                    Some(range_usage.native_prefill_ns),
                ),
                estimated_generation_tokens_per_sec: tokens_per_sec(
                    Some(range_usage.estimated_eval_tokens),
                    Some(range_usage.estimated_eval_ns),
                ),
                estimated_prefill_tokens_per_sec: tokens_per_sec(
                    Some(range_usage.estimated_prefill_tokens),
                    Some(range_usage.estimated_prefill_ns),
                ),
                timed_requests: range_usage.native_requests,
                estimated_requests: range_usage.estimated_requests,
                today_generation_tokens_per_sec: tokens_per_sec(
                    Some(today_usage.native_eval_tokens),
                    Some(today_usage.native_eval_ns),
                ),
                today_prefill_tokens_per_sec: tokens_per_sec(
                    Some(today_usage.native_prefill_tokens),
                    Some(today_usage.native_prefill_ns),
                ),
                today_estimated_generation_tokens_per_sec: tokens_per_sec(
                    Some(today_usage.estimated_eval_tokens),
                    Some(today_usage.estimated_eval_ns),
                ),
                today_estimated_prefill_tokens_per_sec: tokens_per_sec(
                    Some(today_usage.estimated_prefill_tokens),
                    Some(today_usage.estimated_prefill_ns),
                ),
                today_timed_requests: today_usage.native_requests,
                today_estimated_requests: today_usage.estimated_requests,
            },
            streak_days,
            models,
            daily,
            recent,
            latest_balance,
            deepseek_configured: false,
            claude: None,
            codex: None,
            // Filled in by the snapshot service from the Copilot parser and
            // billing workers; the raw DB build reports nothing configured.
            copilot: None,
            copilot_credits: None,
            copilot_billing_configured: false,
            copilot_billing_pat_configured: false,
            // Filled in by the snapshot service from the Antigravity and
            // Gemini parser workers; the raw DB build reports nothing.
            antigravity: None,
            gemini: None,
            // Filled in by the snapshot service from the OpenCode parser and
            // billing workers; the raw DB build reports nothing.
            opencode: None,
            opencode_credits: None,
            opencode_billing_configured: false,
            // Filled in by the snapshot service from the OpenRouter worker;
            // the raw DB build reports nothing.
            openrouter: None,
            openrouter_configured: false,
            // Filled in by the snapshot service from the Mistral Vibe parser
            // and billing workers; the raw DB build reports nothing.
            mistral: None,
            mistral_balance: None,
            mistral_billing_configured: false,
            ui_font: "inter".to_string(),
            // Filled in by the command layer from the live proxy state.
            proxy: ProxyStatus::default(),
        })
    }

    /// Builds a read-only, per-hour breakdown for a single local calendar day.
    ///
    /// This is a lazy, on-demand query; it is deliberately kept out of
    /// [`Db::snapshot`] so the dashboard and widget payloads stay unchanged.
    /// The range is one local day: `local_midnight(date)` through
    /// `local_midnight(date + 1)`, so DST edges resolve against local clock
    /// time and hour buckets are always 0–23.
    pub fn day_usage_detail(&self, date: NaiveDate) -> Result<DayUsageDetail, AppError> {
        let conn = self.lock();
        Ok(day_usage_detail(&conn, date)?)
    }

    pub fn model_catalog(&self) -> Result<Vec<ModelCatalogEntry>, AppError> {
        let conn = self.lock();
        let today = Local::now().date_naive();
        let recent_start =
            local_midnight(today - chrono::Duration::days(i64::from(SNAPSHOT_RANGE_DAYS) - 1));

        let mut stmt = conn.prepare(
            "WITH per_row AS (
                SELECT model,
                       engine,
                       created_at,
                       CASE
                           WHEN prompt_tokens > cached_prompt_tokens
                           THEN prompt_tokens - cached_prompt_tokens
                           ELSE 0
                       END AS new_input_tokens,
                       completion_tokens
                FROM ollama_logs
             )
             SELECT model,
                    engine,
                    COUNT(*) AS requests_total,
                    COALESCE(SUM(new_input_tokens + completion_tokens), 0) AS tokens_total,
                    COALESCE(SUM(CASE WHEN created_at >= ?1 THEN 1 ELSE 0 END), 0) AS requests_recent,
                    COALESCE(SUM(CASE
                        WHEN created_at >= ?1
                        THEN new_input_tokens + completion_tokens
                        ELSE 0
                    END), 0) AS tokens_recent,
                    MIN(created_at) AS first_seen_at,
                    MAX(created_at) AS last_seen_at
             FROM per_row
             GROUP BY model, engine
             ORDER BY tokens_total DESC, model ASC, engine ASC",
        )?;

        let rows = stmt.query_map(params![recent_start], |row| {
            let engine_raw: String = row.get(1)?;
            Ok(ModelCatalogEntry {
                model: row.get(0)?,
                engine: LocalEngine::normalize_db(&engine_raw),
                requests_total: row.get(2)?,
                tokens_total: row.get(3)?,
                requests_recent: row.get(4)?,
                tokens_recent: row.get(5)?,
                first_seen_at: row.get(6)?,
                last_seen_at: row.get(7)?,
            })
        })?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Builds the lazy, all-model performance payload for the core-owned
    /// fixed range. Unlike [`Db::snapshot`]'s `models` list (top-12), this
    /// returns every distinct model ever recorded; inactive models carry
    /// `requests == 0`, zero tokens, `None` speeds, and their all-time
    /// `last_seen_at`. The ordering is deterministic so the UI's own sort is
    /// stable; the UI sorts by speed before display.
    pub fn model_performance(&self) -> Result<ModelPerformance, AppError> {
        let conn = self.lock();
        let range_days = SNAPSHOT_RANGE_DAYS;
        let today = Local::now().date_naive();
        let range_start = local_midnight(today - chrono::Duration::days(i64::from(range_days) - 1));

        let query = format!(
            r#"WITH all_models AS ( SELECT model, engine, MAX(created_at) AS last_seen_at FROM ollama_logs GROUP BY model, engine ), range_rows AS ( SELECT model, engine, prompt_tokens, cached_prompt_tokens, completion_tokens, prompt_eval_duration_ns, eval_duration_ns, timing_source FROM ollama_logs WHERE created_at >= ?1 ) SELECT m.model, m.engine, m.last_seen_at, COUNT(r.model) AS requests, COALESCE(SUM(CASE WHEN r.prompt_tokens > r.cached_prompt_tokens THEN r.prompt_tokens - r.cached_prompt_tokens ELSE 0 END), 0) AS new_input_tokens, COALESCE(SUM(r.completion_tokens), 0) AS output_tokens, COALESCE(SUM(CASE WHEN r.prompt_tokens > r.cached_prompt_tokens THEN r.prompt_tokens - r.cached_prompt_tokens ELSE 0 END), 0) + COALESCE(SUM(r.completion_tokens), 0) AS total_tokens, COALESCE(SUM(r.prompt_tokens), 0) AS prompt_uses, COALESCE(SUM(r.cached_prompt_tokens), 0) AS cached_uses, {aggregates} FROM all_models m LEFT JOIN range_rows r ON r.model = m.model AND r.engine = m.engine GROUP BY m.model, m.engine, m.last_seen_at ORDER BY requests DESC, total_tokens DESC, m.model ASC, m.engine ASC"#,
            aggregates = throughput_aggregate_columns("r."),
        );

        let mut stmt = conn.prepare(&query)?;
        let rows = stmt.query_map(params![range_start], |row| {
            let engine_raw: String = row.get(1)?;
            let requests: i64 = row.get(3)?;
            let new_input_tokens: i64 = row.get(4)?;
            let output_tokens: i64 = row.get(5)?;
            let total_tokens: i64 = row.get(6)?;
            let prompt_uses: i64 = row.get(7)?;
            let cached_uses: i64 = row.get(8)?;
            Ok(ModelPerformanceEntry {
                model: row.get(0)?,
                engine: LocalEngine::normalize_db(&engine_raw),
                requests,
                new_input_tokens,
                output_tokens,
                total_tokens,
                cache_hit_rate: cache_hit_rate(cached_uses, prompt_uses),
                generation_tokens_per_sec: tokens_per_sec(Some(row.get(9)?), Some(row.get(10)?)),
                prefill_tokens_per_sec: tokens_per_sec(Some(row.get(11)?), Some(row.get(12)?)),
                estimated_generation_tokens_per_sec: tokens_per_sec(
                    Some(row.get(14)?),
                    Some(row.get(15)?),
                ),
                estimated_prefill_tokens_per_sec: tokens_per_sec(
                    Some(row.get(16)?),
                    Some(row.get(17)?),
                ),
                timed_requests: row.get(13)?,
                estimated_requests: row.get(18)?,
                last_seen_at: row.get(2)?,
            })
        })?;

        let mut models = Vec::new();
        for row in rows {
            models.push(row?);
        }

        Ok(ModelPerformance { range_days, models })
    }

    /// Per-model usage for an arbitrary half-open `[since, until)` window.
    pub fn models_between(&self, since: i64, until: i64) -> Result<Vec<ModelUsage>, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "WITH ranked AS (
                SELECT model,
                       engine,
                       prompt_tokens,
                       cached_prompt_tokens,
                       completion_tokens,
                       ROW_NUMBER() OVER (
                           PARTITION BY model, engine
                           ORDER BY prompt_tokens DESC, created_at DESC, id DESC
                       ) AS rn
                FROM ollama_logs
                WHERE created_at >= ?1 AND created_at < ?2
             )
             SELECT model,
                    engine,
                    COALESCE(SUM(CASE
                        WHEN prompt_tokens > cached_prompt_tokens
                        THEN prompt_tokens - cached_prompt_tokens
                        ELSE 0
                    END), 0) AS new_input_tokens,
                    COALESCE(SUM(completion_tokens), 0) AS output_tokens,
                    MAX(CASE WHEN rn = 1 THEN prompt_tokens END) AS context_tokens,
                    MAX(CASE WHEN rn = 1 THEN cached_prompt_tokens END) AS cached_input_tokens,
                    COALESCE(SUM(CASE
                        WHEN prompt_tokens > cached_prompt_tokens
                        THEN prompt_tokens - cached_prompt_tokens
                        ELSE 0
                    END) + SUM(completion_tokens), 0) AS total_tokens,
                    COALESCE(SUM(prompt_tokens), 0) AS prompt_uses,
                    COALESCE(SUM(cached_prompt_tokens), 0) AS cached_uses,
                    COUNT(*) AS requests
             FROM ranked
             GROUP BY model, engine
             ORDER BY total_tokens DESC, model ASC, engine ASC",
        )?;

        let rows = stmt.query_map(params![since, until], |row| {
            let engine_raw: String = row.get(1)?;
            let new_input_tokens: i64 = row.get(2)?;
            let output_tokens: i64 = row.get(3)?;
            let context_tokens: i64 = row.get(4)?;
            let cached_input_tokens = row.get::<_, i64>(5)?.clamp(0, context_tokens);
            let total_tokens: i64 = row.get(6)?;
            let prompt_uses: i64 = row.get(7)?;
            let cached_uses: i64 = row.get(8)?;
            Ok(ModelUsage {
                model: row.get(0)?,
                engine: LocalEngine::normalize_db(&engine_raw),
                new_input_tokens,
                output_tokens,
                context_tokens,
                cached_input_tokens,
                total_tokens,
                requests: row.get(9)?,
                cache_hit_rate: cache_hit_rate(cached_uses, prompt_uses),
            })
        })?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Per-model performance for an arbitrary half-open `[since, until)` window.
    /// Returns only models that have at least one request in `[since, until)`.
    pub fn model_performance_between(
        &self,
        since: i64,
        until: i64,
    ) -> Result<ModelPerformance, AppError> {
        let conn = self.lock();
        let query = format!(
            r#"SELECT model, engine, MAX(created_at) AS last_seen_at, COUNT(*) AS requests, COALESCE(SUM(CASE WHEN prompt_tokens > cached_prompt_tokens THEN prompt_tokens - cached_prompt_tokens ELSE 0 END), 0) AS new_input_tokens, COALESCE(SUM(completion_tokens), 0) AS output_tokens, COALESCE(SUM(CASE WHEN prompt_tokens > cached_prompt_tokens THEN prompt_tokens - cached_prompt_tokens ELSE 0 END), 0) + COALESCE(SUM(completion_tokens), 0) AS total_tokens, COALESCE(SUM(prompt_tokens), 0) AS prompt_uses, COALESCE(SUM(cached_prompt_tokens), 0) AS cached_uses, {aggregates} FROM ollama_logs WHERE created_at >= ?1 AND created_at < ?2 GROUP BY model, engine ORDER BY requests DESC, total_tokens DESC, model ASC, engine ASC"#,
            aggregates = throughput_aggregate_columns(""),
        );

        let mut stmt = conn.prepare(&query)?;
        let rows = stmt.query_map(params![since, until], |row| {
            let engine_raw: String = row.get(1)?;
            let requests: i64 = row.get(3)?;
            let new_input_tokens: i64 = row.get(4)?;
            let output_tokens: i64 = row.get(5)?;
            let total_tokens: i64 = row.get(6)?;
            let prompt_uses: i64 = row.get(7)?;
            let cached_uses: i64 = row.get(8)?;
            Ok(ModelPerformanceEntry {
                model: row.get(0)?,
                engine: LocalEngine::normalize_db(&engine_raw),
                requests,
                new_input_tokens,
                output_tokens,
                total_tokens,
                cache_hit_rate: cache_hit_rate(cached_uses, prompt_uses),
                generation_tokens_per_sec: tokens_per_sec(Some(row.get(9)?), Some(row.get(10)?)),
                prefill_tokens_per_sec: tokens_per_sec(Some(row.get(11)?), Some(row.get(12)?)),
                estimated_generation_tokens_per_sec: tokens_per_sec(
                    Some(row.get(14)?),
                    Some(row.get(15)?),
                ),
                estimated_prefill_tokens_per_sec: tokens_per_sec(
                    Some(row.get(16)?),
                    Some(row.get(17)?),
                ),
                timed_requests: row.get(13)?,
                estimated_requests: row.get(18)?,
                last_seen_at: row.get(2)?,
            })
        })?;

        let mut models = Vec::new();
        for row in rows {
            models.push(row?);
        }

        let days = ((until - since).max(86_400) / 86_400) as u32;
        Ok(ModelPerformance {
            range_days: days.max(1),
            models,
        })
    }

    /// Time-weighted overall throughput for an arbitrary `[since, until)`
    /// window, used by the Model speed card's Day/Week/Month selector. Native
    /// and estimated aggregates are computed separately and never blended.
    pub fn speed_summary(&self, since: i64, until: i64) -> Result<SpeedSummary, AppError> {
        let conn = self.lock();
        let query = format!(
            r"SELECT COUNT(*), {aggregates} FROM ollama_logs WHERE created_at >= ?1 AND created_at < ?2",
            aggregates = throughput_aggregate_columns(""),
        );

        let summary = conn.query_row(&query, params![since, until], |row| {
            Ok(SpeedSummary {
                since,
                until,
                requests: row.get(0)?,
                generation_tokens_per_sec: tokens_per_sec(Some(row.get(1)?), Some(row.get(2)?)),
                prefill_tokens_per_sec: tokens_per_sec(Some(row.get(3)?), Some(row.get(4)?)),
                estimated_generation_tokens_per_sec: tokens_per_sec(
                    Some(row.get(6)?),
                    Some(row.get(7)?),
                ),
                estimated_prefill_tokens_per_sec: tokens_per_sec(
                    Some(row.get(8)?),
                    Some(row.get(9)?),
                ),
                timed_requests: row.get(5)?,
                estimated_requests: row.get(10)?,
            })
        })?;

        Ok(summary)
    }

    /// Distinct, alphabetized model and endpoint names for the export
    /// filter dropdowns. Empty names are excluded so the dropdowns only
    /// offer values that exist in the table.
    #[cfg(test)]
    pub fn request_filter_options(&self) -> Result<RequestFilterOptions, AppError> {
        self.request_filter_options_for(RequestSource::Ollama)
    }

    pub fn request_filter_options_for(
        &self,
        source: RequestSource,
    ) -> Result<RequestFilterOptions, AppError> {
        let conn = self.lock();
        match source {
            RequestSource::Ollama => {
                let engines = query_distinct_names(&conn, "engine")?;
                let models = query_distinct_names(&conn, "model")?;
                let endpoints = query_distinct_names(&conn, "endpoint")?;
                Ok(RequestFilterOptions {
                    engines,
                    models,
                    endpoints,
                })
            }
            RequestSource::Claude => {
                let mut stmt = conn.prepare(
                    "SELECT DISTINCT model FROM claude_turns WHERE TRIM(model) != '' ORDER BY model ASC",
                )?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
                let mut models = Vec::new();
                for row in rows {
                    models.push(row?);
                }
                Ok(RequestFilterOptions {
                    engines: Vec::new(),
                    models,
                    endpoints: Vec::new(),
                })
            }
            RequestSource::Codex => {
                let mut stmt = conn.prepare(
                    "SELECT DISTINCT model FROM codex_turns WHERE TRIM(model) != '' ORDER BY model ASC",
                )?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
                let mut models = Vec::new();
                for row in rows {
                    models.push(row?);
                }
                Ok(RequestFilterOptions {
                    engines: Vec::new(),
                    models,
                    endpoints: Vec::new(),
                })
            }
            RequestSource::Copilot => {
                let mut stmt = conn.prepare(
                    "SELECT DISTINCT model FROM copilot_turns WHERE TRIM(model) != '' ORDER BY model ASC",
                )?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
                let mut models = Vec::new();
                for row in rows {
                    models.push(row?);
                }
                Ok(RequestFilterOptions {
                    engines: Vec::new(),
                    models,
                    endpoints: Vec::new(),
                })
            }
            RequestSource::OpenCode => {
                let mut stmt = conn.prepare(
                    "SELECT DISTINCT model FROM opencode_turns WHERE TRIM(model) != '' ORDER BY model ASC",
                )?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
                let mut models = Vec::new();
                for row in rows {
                    models.push(row?);
                }
                Ok(RequestFilterOptions {
                    engines: Vec::new(),
                    models,
                    endpoints: Vec::new(),
                })
            }
        }
    }

    /// Count of rows matching the filters, plus the resolved
    /// half-open `[since, until)` window so the UI can show the range.
    pub fn count_requests(&self, filters: &RequestFilters) -> Result<RequestCount, AppError> {
        let resolved = resolve_request_filters(filters)?;
        let conn = self.lock();
        let (clause, params) = match filters.source {
            RequestSource::Ollama => request_where(&resolved),
            RequestSource::Claude
            | RequestSource::Codex
            | RequestSource::Copilot
            | RequestSource::OpenCode => claude_request_where(&resolved),
        };
        let table = match filters.source {
            RequestSource::Ollama => "ollama_logs",
            RequestSource::Claude => "claude_turns",
            RequestSource::Codex => "codex_turns",
            RequestSource::Copilot => "copilot_turns",
            RequestSource::OpenCode => "opencode_turns",
        };
        let sql = format!("SELECT COUNT(*) FROM {table} WHERE {clause}");
        let count: i64 = conn.query_row(&sql, params_from_iter(params), |row| row.get(0))?;
        Ok(RequestCount {
            count,
            since: resolved.since,
            until: resolved.until,
        })
    }

    /// Writes every matching row to `writer` as RFC-4180 CSV, newest first,
    /// returning the row count and resolved window.
    pub fn write_requests_csv(
        &self,
        filters: &RequestFilters,
        writer: &mut dyn Write,
    ) -> Result<RequestExportResult, AppError> {
        if filters.source == RequestSource::Claude {
            return self.write_claude_requests_csv(filters, writer);
        }
        if filters.source == RequestSource::Codex {
            return self.write_codex_requests_csv(filters, writer);
        }
        if filters.source == RequestSource::Copilot {
            return self.write_copilot_requests_csv(filters, writer);
        }
        if filters.source == RequestSource::OpenCode {
            return self.write_opencode_requests_csv(filters, writer);
        }
        let resolved = resolve_request_filters(filters)?;
        let conn = self.lock();
        let (clause, params) = request_where(&resolved);

        let sql = format!(
            "SELECT id, request_id, engine, model, endpoint, prompt_tokens, \
             completion_tokens, cached_prompt_tokens, created_at, \
             duration_ms, prompt_eval_duration_ns, eval_duration_ns, timing_source \
             FROM ollama_logs WHERE {clause} \
             ORDER BY created_at DESC, id DESC"
        );

        let mut csv = csv::Writer::from_writer(writer);
        csv.write_record([
            "created_at_local",
            "created_at_unix",
            "request_id",
            "engine",
            "model",
            "endpoint",
            "input_tokens",
            "cached_input_tokens",
            "new_input_tokens",
            "output_tokens",
            "total_tokens",
            "cache_hit_rate",
            "duration_ms",
            "prompt_eval_duration_ms",
            "eval_duration_ms",
            "generation_tokens_per_sec",
            "prefill_tokens_per_sec",
            "timing_source",
        ])?;

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |row| {
            let engine_raw: String = row.get(2)?;
            Ok(RequestCsvRow {
                created_at: row.get(8)?,
                request_id: row.get(1)?,
                engine: LocalEngine::normalize_db(&engine_raw),
                model: row.get(3)?,
                endpoint: row.get(4)?,
                input_tokens: row.get(5)?,
                output_tokens: row.get(6)?,
                cached: row.get::<_, i64>(7)?.clamp(0, row.get::<_, i64>(5)?),
                duration_ms: row.get(9)?,
                prompt_ns: row.get(10)?,
                eval_ns: row.get(11)?,
                timing_source: row.get(12)?,
            })
        })?;

        let mut rows_written: i64 = 0;
        for row in rows {
            let row = row?;
            let new_input = (row.input_tokens - row.cached).max(0);
            let local = chrono::DateTime::from_timestamp(row.created_at, 0)
                .map(|dt| dt.with_timezone(&Local).to_rfc3339())
                .unwrap_or_default();

            csv.write_record([
                local,
                row.created_at.to_string(),
                row.request_id,
                row.engine,
                row.model,
                row.endpoint,
                row.input_tokens.to_string(),
                row.cached.to_string(),
                new_input.to_string(),
                row.output_tokens.to_string(),
                (row.input_tokens + row.output_tokens).to_string(),
                format!("{:.4}", cache_hit_rate(row.cached, row.input_tokens)),
                row.duration_ms.map(|v| v.to_string()).unwrap_or_default(),
                row.prompt_ns
                    .map(|ns| (ns / 1_000_000).to_string())
                    .unwrap_or_default(),
                row.eval_ns
                    .map(|ns| (ns / 1_000_000).to_string())
                    .unwrap_or_default(),
                format_rate(tokens_per_sec(Some(row.output_tokens), row.eval_ns)),
                format_rate(tokens_per_sec(Some(new_input), row.prompt_ns)),
                row.timing_source
                    .as_deref()
                    .and_then(TimingSource::from_db)
                    .map(|t| t.as_str().to_string())
                    .unwrap_or_default(),
            ])?;
            rows_written += 1;
        }
        csv.flush()?;

        Ok(RequestExportResult {
            path: String::new(),
            file_name: String::new(),
            rows: rows_written,
            since: resolved.since,
            until: resolved.until,
        })
    }

    pub fn delete_model_data(&self, targets: &[ModelRef]) -> Result<ModelMutationResult, AppError> {
        let models = normalize_model_refs(targets, "Select at least one model to delete.")?;

        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut rows_affected = 0usize;

        for target in &models {
            rows_affected += tx.execute(
                "DELETE FROM ollama_logs WHERE engine = ?1 AND model = ?2",
                params![&target.engine, &target.model],
            )?;
        }

        tx.commit()?;
        if rows_affected > 0 {
            checkpoint_after_model_mutation(&conn);
        }

        Ok(ModelMutationResult {
            rows_affected,
            models,
            target: None,
        })
    }

    pub fn merge_models(
        &self,
        sources: &[ModelRef],
        target: &ModelRef,
    ) -> Result<ModelMutationResult, AppError> {
        let target_model = target.model.trim();
        if target_model.is_empty() {
            return Err(AppError::InvalidInput(
                "A target model name is required.".to_string(),
            ));
        }
        let target = ModelRef {
            engine: LocalEngine::normalize_db(&target.engine),
            model: short_model_name(target_model).to_string(),
        };

        let sources = normalize_model_refs(sources, "Select at least one model to merge.")?;
        let sources: Vec<ModelRef> = sources
            .into_iter()
            .filter(|source| source != &target)
            .collect();

        if sources.is_empty() {
            return Err(AppError::InvalidInput(
                "Select at least one model other than the target.".to_string(),
            ));
        }

        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut rows_affected = 0usize;

        for source in &sources {
            rows_affected += tx.execute(
                "UPDATE ollama_logs SET model = ?1, engine = ?2 WHERE model = ?3 AND engine = ?4",
                params![&target.model, &target.engine, &source.model, &source.engine],
            )?;
        }

        tx.commit()?;
        if rows_affected > 0 {
            checkpoint_after_model_mutation(&conn);
        }

        Ok(ModelMutationResult {
            rows_affected,
            models: sources,
            target: Some(target),
        })
    }

    // ========================================================================
    // Claude
    // ========================================================================

    pub fn claude_insert_or_merge_turn(&self, turn: &ClaudeTurnInsert) -> Result<bool, AppError> {
        struct ExistingTurn {
            id: i64,
            created_at: i64,
            input_tokens: i64,
            output_tokens: i64,
            cache_read_tokens: i64,
            cache_creation_tokens: i64,
            cache_creation_1h_tokens: i64,
            model: String,
            project_path: Option<String>,
            project_label: Option<String>,
            agent_type: Option<String>,
        }

        let conn = self.lock();
        let now = chrono::Utc::now().timestamp();

        let existing = conn
            .query_row(
                "SELECT id, created_at, input_tokens, output_tokens, cache_read_tokens,
                        cache_creation_tokens, cache_creation_1h_tokens, model,
                        project_path, project_label, agent_type
                 FROM claude_turns WHERE dedup_key = ?1",
                params![turn.dedup_key],
                |row| {
                    Ok(ExistingTurn {
                        id: row.get(0)?,
                        created_at: row.get(1)?,
                        input_tokens: row.get(2)?,
                        output_tokens: row.get(3)?,
                        cache_read_tokens: row.get(4)?,
                        cache_creation_tokens: row.get(5)?,
                        cache_creation_1h_tokens: row.get(6)?,
                        model: row.get(7)?,
                        project_path: row.get(8)?,
                        project_label: row.get(9)?,
                        agent_type: row.get(10)?,
                    })
                },
            )
            .optional()?;

        if let Some(ex) = existing {
            let in_has_split = (turn.cache_read_tokens + turn.cache_creation_tokens) > 0;
            let ex_has_split = (ex.cache_read_tokens + ex.cache_creation_tokens) > 0;
            let merged_in = if in_has_split && !ex_has_split {
                turn.input_tokens
            } else if ex_has_split && !in_has_split {
                ex.input_tokens
            } else {
                ex.input_tokens.max(turn.input_tokens)
            };

            let merged_out = ex.output_tokens.max(turn.output_tokens);
            let merged_read = ex.cache_read_tokens.max(turn.cache_read_tokens);
            let merged_create = ex.cache_creation_tokens.max(turn.cache_creation_tokens);
            let merged_1h = ex
                .cache_creation_1h_tokens
                .max(turn.cache_creation_1h_tokens)
                .clamp(0, merged_create);
            let merged_created_at = if ex.created_at > 0 && turn.created_at > 0 {
                ex.created_at.min(turn.created_at)
            } else {
                ex.created_at.max(turn.created_at)
            };
            let merged_model = if ex.model.trim().is_empty() {
                turn.model.clone()
            } else {
                ex.model.clone()
            };
            let merged_proj_path = ex
                .project_path
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| turn.project_path.clone());
            let merged_proj_label = ex
                .project_label
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| turn.project_label.clone());
            let merged_agent_type = ex
                .agent_type
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| turn.agent_type.clone());

            let changed = merged_in != ex.input_tokens
                || merged_out != ex.output_tokens
                || merged_read != ex.cache_read_tokens
                || merged_create != ex.cache_creation_tokens
                || merged_1h != ex.cache_creation_1h_tokens
                || merged_created_at != ex.created_at
                || merged_model != ex.model
                || merged_proj_path != ex.project_path
                || merged_proj_label != ex.project_label
                || merged_agent_type != ex.agent_type;

            if !changed {
                return Ok(false);
            }

            let priced = compute_turn_cost(
                &merged_model,
                merged_in,
                merged_out,
                merged_read,
                merged_create,
                merged_1h,
            );

            conn.execute(
                "UPDATE claude_turns
                 SET created_at = ?1,
                     input_tokens = ?2,
                     output_tokens = ?3,
                     cache_read_tokens = ?4,
                     cache_creation_tokens = ?5,
                     cache_creation_1h_tokens = ?6,
                     model = ?7,
                     project_path = ?8,
                     project_label = ?9,
                     is_sidechain = MAX(is_sidechain, ?10),
                     agent_type = ?11,
                     cost_usd = ?12,
                     priced = ?13
                 WHERE id = ?14",
                params![
                    merged_created_at,
                    merged_in,
                    merged_out,
                    merged_read,
                    merged_create,
                    merged_1h,
                    merged_model,
                    merged_proj_path,
                    merged_proj_label,
                    i64::from(turn.is_sidechain),
                    merged_agent_type,
                    priced.cost_usd,
                    i64::from(priced.priced),
                    ex.id,
                ],
            )?;
            return Ok(true);
        }

        let clamped_1h = turn
            .cache_creation_1h_tokens
            .clamp(0, turn.cache_creation_tokens.max(0));
        conn.execute(
            "INSERT INTO claude_turns (
                dedup_key, message_id, request_id, session_id, project_key,
                project_path, project_label, model, created_at,
                input_tokens, output_tokens, cache_read_tokens,
                cache_creation_tokens, cache_creation_1h_tokens,
                is_sidechain, agent_type, cost_usd, priced, pricing_version,
                source_path, inserted_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9,
                ?10, ?11, ?12,
                ?13, ?14,
                ?15, ?16, ?17, ?18, ?19,
                ?20, ?21
            )",
            params![
                turn.dedup_key,
                turn.message_id,
                turn.request_id,
                turn.session_id,
                turn.project_key,
                turn.project_path,
                turn.project_label,
                turn.model,
                turn.created_at,
                turn.input_tokens.max(0),
                turn.output_tokens.max(0),
                turn.cache_read_tokens.max(0),
                turn.cache_creation_tokens.max(0),
                clamped_1h,
                i64::from(turn.is_sidechain),
                turn.agent_type,
                turn.cost_usd,
                i64::from(turn.priced),
                turn.pricing_version,
                turn.source_path,
                now,
            ],
        )?;
        Ok(true)
    }

    pub fn claude_file_state(&self, path: &str) -> Result<Option<ClaudeFileState>, AppError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT path, size, mtime, offset, last_scanned_at, parse_errors, missing_since
             FROM claude_file_state WHERE path = ?1",
            params![path],
            |row| {
                Ok(ClaudeFileState {
                    path: row.get(0)?,
                    size: row.get(1)?,
                    mtime: row.get(2)?,
                    offset: row.get(3)?,
                    last_scanned_at: row.get(4)?,
                    parse_errors: row.get(5)?,
                    missing_since: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn claude_upsert_file_state(&self, state: &ClaudeFileState) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO claude_file_state (path, size, mtime, offset, last_scanned_at, parse_errors, missing_since)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(path) DO UPDATE SET
                size = excluded.size,
                mtime = excluded.mtime,
                offset = excluded.offset,
                last_scanned_at = excluded.last_scanned_at,
                parse_errors = excluded.parse_errors,
                missing_since = excluded.missing_since",
            params![
                state.path,
                state.size,
                state.mtime,
                state.offset,
                state.last_scanned_at,
                state.parse_errors,
                state.missing_since,
            ],
        )?;
        Ok(())
    }

    pub fn claude_mark_missing_file_states(
        &self,
        seen_paths: &[String],
        now: i64,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        let seen_set: HashSet<&str> = seen_paths.iter().map(String::as_str).collect();
        let mut stmt = conn.prepare("SELECT path, missing_since FROM claude_file_state")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
        })?;
        let mut to_mark = Vec::new();
        for row in rows {
            let (p, missing) = row?;
            if !seen_set.contains(p.as_str()) && missing.is_none() {
                to_mark.push(p);
            }
        }
        drop(stmt);
        for p in to_mark {
            conn.execute(
                "UPDATE claude_file_state SET missing_since = ?1 WHERE path = ?2",
                params![now, p],
            )?;
        }
        Ok(())
    }

    pub fn claude_update_sync(
        &self,
        now: i64,
        success: bool,
        files_seen: i64,
        files_pending: i64,
        indexing: bool,
        error: Option<&str>,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO claude_sync (id, last_scan_at, last_success_at, last_error, last_error_at, files_seen, files_pending, indexing)
             VALUES (1, ?1, CASE WHEN ?2 THEN ?1 ELSE NULL END, ?6, CASE WHEN ?6 IS NOT NULL THEN ?1 ELSE NULL END, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
                last_scan_at = excluded.last_scan_at,
                last_success_at = CASE WHEN ?2 THEN excluded.last_scan_at ELSE claude_sync.last_success_at END,
                last_error = excluded.last_error,
                last_error_at = CASE WHEN ?6 IS NOT NULL THEN excluded.last_scan_at ELSE claude_sync.last_error_at END,
                files_seen = excluded.files_seen,
                files_pending = excluded.files_pending,
                indexing = excluded.indexing",
            params![now, success, files_seen, files_pending, i64::from(indexing), error],
        )?;
        Ok(())
    }

    pub fn claude_sync_status(&self) -> Result<ClaudeSync, AppError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT last_scan_at, indexing, files_pending FROM claude_sync WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let parse_errors: i64 = conn.query_row(
            "SELECT COALESCE(SUM(parse_errors), 0) FROM claude_file_state",
            [],
            |row| row.get(0),
        )?;
        Ok(match row {
            Some((last_scan_at, indexing, files_pending)) => ClaudeSync {
                last_scan_at,
                indexing,
                files_pending,
                parse_errors,
            },
            None => ClaudeSync {
                parse_errors,
                ..Default::default()
            },
        })
    }

    pub fn claude_today(&self, now: i64) -> Result<ClaudeUsageTotals, AppError> {
        let local_date = chrono::DateTime::from_timestamp(now, 0)
            .map(|dt| dt.with_timezone(&Local).date_naive())
            .unwrap_or_else(|| Local::now().date_naive());
        let since = local_midnight(local_date);
        let until = local_midnight(local_date + chrono::Duration::days(1));
        let conn = self.lock();
        query_claude_totals(&conn, since, until)
    }

    pub fn claude_usage_range(
        &self,
        since: i64,
        until: i64,
        bucket: &str,
    ) -> Result<ClaudeUsageRange, AppError> {
        let conn = self.lock();
        let totals = query_claude_totals(&conn, since, until)?;

        let mut stmt = conn.prepare(
            "SELECT created_at,
                    input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens
             FROM claude_turns
             WHERE created_at >= ?1 AND created_at < ?2
             ORDER BY created_at ASC",
        )?;
        let turns: Vec<(i64, i64)> = stmt
            .query_map(params![since, until], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;

        let mut buckets = Vec::new();
        if bucket == "hour" {
            let mut cur = since;
            while cur < until {
                let next = (cur + 3600).min(until);
                let total_tokens: i64 = turns
                    .iter()
                    .filter(|&&(ts, _)| ts >= cur && ts < next)
                    .map(|&(_, t)| t)
                    .sum();
                let label = chrono::DateTime::from_timestamp(cur, 0)
                    .map(|dt| dt.with_timezone(&Local).format("%-I%P").to_string())
                    .unwrap_or_default();
                buckets.push(ClaudeUsageBucket {
                    start: cur,
                    label,
                    total_tokens,
                });
                cur += 3600;
            }
        } else {
            let start_date = chrono::DateTime::from_timestamp(since, 0)
                .map(|dt| dt.with_timezone(&Local).date_naive())
                .unwrap_or_else(|| Local::now().date_naive());
            let mut date = start_date;
            loop {
                let day_start = local_midnight(date);
                if day_start >= until {
                    break;
                }
                let day_end = local_midnight(date + chrono::Duration::days(1)).min(until);
                let total_tokens: i64 = turns
                    .iter()
                    .filter(|&&(ts, _)| ts >= day_start && ts < day_end)
                    .map(|&(_, t)| t)
                    .sum();
                let label = date.format("%-d %b").to_string();
                buckets.push(ClaudeUsageBucket {
                    start: day_start,
                    label,
                    total_tokens,
                });
                date += chrono::Duration::days(1);
            }
        }

        Ok(ClaudeUsageRange {
            since,
            until,
            bucket: bucket.to_string(),
            totals,
            buckets,
        })
    }

    pub fn claude_details(
        &self,
        since: i64,
        until: i64,
        tab: &str,
    ) -> Result<ClaudeDetails, AppError> {
        let conn = self.lock();
        let totals = query_claude_totals(&conn, since, until)?;

        let sql = match tab {
            "projects" => {
                "SELECT project_key,
                        COALESCE(NULLIF(MAX(project_label), ''), project_key) AS label,
                        MAX(project_path) AS sublabel,
                        COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens), 0) AS total_tokens,
                        COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                        COALESCE(SUM(input_tokens + cache_read_tokens + cache_creation_tokens), 0) AS processed_input,
                        COALESCE(SUM(cost_usd), 0.0) AS api_value,
                        COUNT(*) AS turns,
                        COUNT(DISTINCT session_id) AS sessions
                 FROM claude_turns
                 WHERE created_at >= ?1 AND created_at < ?2
                 GROUP BY project_key
                 ORDER BY total_tokens DESC, label ASC"
            }
            "sessions" => {
                "SELECT session_id,
                        substr(session_id, 1, 12) AS label,
                        COALESCE(NULLIF(MAX(project_label), ''), MAX(project_key)) AS sublabel,
                        COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens), 0) AS total_tokens,
                        COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                        COALESCE(SUM(input_tokens + cache_read_tokens + cache_creation_tokens), 0) AS processed_input,
                        COALESCE(SUM(cost_usd), 0.0) AS api_value,
                        COUNT(*) AS turns,
                        1 AS sessions
                 FROM claude_turns
                 WHERE created_at >= ?1 AND created_at < ?2
                 GROUP BY session_id
                 ORDER BY total_tokens DESC, session_id ASC"
            }
            _ => {
                "SELECT model,
                        model AS label,
                        NULL AS sublabel,
                        COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens), 0) AS total_tokens,
                        COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                        COALESCE(SUM(input_tokens + cache_read_tokens + cache_creation_tokens), 0) AS processed_input,
                        COALESCE(SUM(cost_usd), 0.0) AS api_value,
                        COUNT(*) AS turns,
                        COUNT(DISTINCT session_id) AS sessions
                 FROM claude_turns
                 WHERE created_at >= ?1 AND created_at < ?2
                 GROUP BY model
                 ORDER BY total_tokens DESC, model ASC"
            }
        };

        let mut stmt = conn.prepare(sql)?;
        let rows = stmt
            .query_map(params![since, until], |row| {
                let cache_read: i64 = row.get(4)?;
                let processed_input: i64 = row.get(5)?;
                Ok(ClaudeDetailRow {
                    key: row.get(0)?,
                    label: row.get(1)?,
                    sublabel: row.get(2)?,
                    total_tokens: row.get(3)?,
                    cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                    api_value_usd: row.get(6)?,
                    turns: row.get(7)?,
                    sessions: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(ClaudeDetails {
            rows,
            session_count: totals.sessions,
            turns: totals.turns,
            tab: tab.to_string(),
            since,
            until,
        })
    }

    pub fn claude_write_details_csv(
        &self,
        since: i64,
        until: i64,
        tab: &str,
        writer: &mut dyn Write,
    ) -> Result<i64, AppError> {
        let details = self.claude_details(since, until, tab)?;
        let mut csv = csv::Writer::from_writer(writer);
        csv.write_record([
            "tab",
            "label",
            "sublabel",
            "total_tokens",
            "cache_hit_rate",
            "api_value_usd",
            "turns",
            "sessions",
        ])?;
        for row in &details.rows {
            csv.write_record([
                tab.to_string(),
                row.label.clone(),
                row.sublabel.clone().unwrap_or_default(),
                row.total_tokens.to_string(),
                format!("{:.4}", row.cache_hit_rate),
                format!("{:.6}", row.api_value_usd),
                row.turns.to_string(),
                row.sessions.to_string(),
            ])?;
        }
        csv.flush()?;
        Ok(details.rows.len() as i64)
    }

    pub fn write_claude_requests_csv(
        &self,
        filters: &RequestFilters,
        writer: &mut dyn Write,
    ) -> Result<RequestExportResult, AppError> {
        let resolved = resolve_request_filters(filters)?;
        let conn = self.lock();
        let (clause, params) = claude_request_where(&resolved);

        let sql = format!(
            "SELECT created_at,
                    COALESCE(NULLIF(project_label, ''), project_key) AS project,
                    session_id, model, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, cache_creation_1h_tokens,
                    cost_usd, is_sidechain, agent_type
             FROM claude_turns
             WHERE {clause}
             ORDER BY created_at DESC, id DESC"
        );

        let mut csv = csv::Writer::from_writer(writer);
        csv.write_record([
            "created_at",
            "project",
            "session_id",
            "model",
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_creation_tokens",
            "cache_creation_1h_tokens",
            "total_tokens",
            "cache_hit_rate",
            "api_value_usd",
            "is_sidechain",
            "agent_type",
        ])?;

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, f64>(9)?,
                row.get::<_, i64>(10)? != 0,
                row.get::<_, Option<String>>(11)?,
            ))
        })?;

        let mut rows_written = 0i64;
        for r in rows {
            let (
                created_at,
                project,
                session_id,
                model,
                input_t,
                output_t,
                cache_read,
                cache_create,
                cache_1h,
                cost_usd,
                is_sidechain,
                agent_type,
            ) = r?;
            let processed = input_t + cache_read + cache_create;
            let total = processed + output_t;
            let local = chrono::DateTime::from_timestamp(created_at, 0)
                .map(|dt| dt.with_timezone(&Local).to_rfc3339())
                .unwrap_or_default();
            csv.write_record([
                local,
                project,
                session_id,
                model,
                input_t.to_string(),
                output_t.to_string(),
                cache_read.to_string(),
                cache_create.to_string(),
                cache_1h.to_string(),
                total.to_string(),
                format!("{:.4}", cache_hit_rate(cache_read, processed)),
                format!("{cost_usd:.6}"),
                is_sidechain.to_string(),
                agent_type.unwrap_or_default(),
            ])?;
            rows_written += 1;
        }
        csv.flush()?;

        Ok(RequestExportResult {
            path: String::new(),
            file_name: String::new(),
            rows: rows_written,
            since: resolved.since,
            until: resolved.until,
        })
    }

    pub fn claude_recent_turns_for_estimate(
        &self,
        since: i64,
    ) -> Result<Vec<(i64, i64)>, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT created_at,
                    input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens
             FROM claude_turns
             WHERE created_at >= ?1
             ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map(params![since], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn claude_latest_limits(&self) -> Result<ClaudeLimitsStored, AppError> {
        let conn = self.lock();
        let mut five_hour = None;
        let mut seven_day = None;
        let mut stmt = conn.prepare(
            "SELECT window_kind, used_percent, resets_at, source, status, plan_label, sampled_at
             FROM claude_limit_windows",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ClaudeLimitWindowStored {
                window_kind: row.get(0)?,
                used_percent: row.get(1)?,
                resets_at: row.get(2)?,
                source: row.get(3)?,
                status: row.get(4)?,
                plan_label: row.get(5)?,
                sampled_at: row.get(6)?,
            })
        })?;
        for r in rows {
            let w = r?;
            if w.window_kind == "five_hour" {
                five_hour = Some(w);
            } else if w.window_kind == "seven_day" {
                seven_day = Some(w);
            }
        }
        drop(stmt);

        let state_row = conn
            .query_row(
                "SELECT plan_label, credential_source, last_success_at, last_error, last_error_at
                 FROM claude_limits_state WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                    ))
                },
            )
            .optional()?;

        let (plan_label, credential_source, last_success_at, last_error, last_error_at) =
            state_row.unwrap_or((None, None, None, None, None));

        Ok(ClaudeLimitsStored {
            five_hour,
            seven_day,
            plan_label,
            credential_source,
            last_success_at,
            last_error,
            last_error_at,
        })
    }

    pub fn claude_upsert_limit_window(
        &self,
        window: &ClaudeLimitWindowStored,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO claude_limit_windows (window_kind, used_percent, resets_at, source, status, plan_label, sampled_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(window_kind) DO UPDATE SET
                used_percent = excluded.used_percent,
                resets_at = excluded.resets_at,
                source = excluded.source,
                status = excluded.status,
                plan_label = excluded.plan_label,
                sampled_at = excluded.sampled_at",
            params![
                window.window_kind,
                window.used_percent,
                window.resets_at,
                window.source,
                window.status,
                window.plan_label,
                window.sampled_at,
            ],
        )?;
        Ok(())
    }

    pub fn claude_insert_limit_sample(
        &self,
        sample: &ClaudeLimitWindowStored,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO claude_limits_samples (window_kind, used_percent, resets_at, source, status, sampled_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                sample.window_kind,
                sample.used_percent,
                sample.resets_at,
                sample.source,
                sample.status,
                sample.sampled_at,
            ],
        )?;
        Ok(())
    }

    pub fn claude_record_limits_success(
        &self,
        now: i64,
        plan: Option<&str>,
        source: &str,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO claude_limits_state (id, plan_label, credential_source, last_success_at, last_error, last_error_at)
             VALUES (1, ?1, ?2, ?3, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET
                plan_label = COALESCE(excluded.plan_label, claude_limits_state.plan_label),
                credential_source = excluded.credential_source,
                last_success_at = excluded.last_success_at,
                last_error = NULL",
            params![plan, source, now],
        )?;
        Ok(())
    }

    pub fn claude_record_limits_error(
        &self,
        message: &str,
        now: i64,
        status: &str,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO claude_limits_state (id, last_error, last_error_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, now],
        )?;
        conn.execute(
            "UPDATE claude_limit_windows SET status = ?1",
            params![status],
        )?;
        Ok(())
    }

    // ========================================================================
    // Codex usage, file state, limits, and export
    // ========================================================================

    pub fn codex_insert_or_ignore_turn(&self, turn: &CodexTurnInsert) -> Result<bool, AppError> {
        let conn = self.lock();
        let now = chrono::Utc::now().timestamp();
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO codex_turns (
                dedup_key, session_id, project_key, project_path, project_label,
                model, reasoning_effort, created_at, input_tokens, output_tokens,
                cache_read_tokens, reasoning_tokens, is_subagent,
                cost_usd, priced, pricing_version, source_path, inserted_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            params![
                turn.dedup_key,
                turn.session_id,
                turn.project_key,
                turn.project_path,
                turn.project_label,
                turn.model,
                turn.reasoning_effort,
                turn.created_at,
                turn.input_tokens,
                turn.output_tokens,
                turn.cache_read_tokens,
                turn.reasoning_tokens,
                if turn.is_subagent { 1 } else { 0 },
                turn.cost_usd,
                if turn.priced { 1 } else { 0 },
                turn.pricing_version,
                turn.source_path,
                now,
            ],
        )?;
        Ok(inserted > 0)
    }

    pub fn codex_file_state(&self, path: &str) -> Result<Option<CodexFileState>, AppError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT path, size, mtime, offset, session_id, current_model, current_cwd,
                    current_effort, last_cum_input, last_cum_cached, last_cum_output,
                    last_cum_reasoning, last_cum_total, last_scanned_at, parse_errors, missing_since
             FROM codex_file_state WHERE path = ?1",
            params![path],
            |row| {
                Ok(CodexFileState {
                    path: row.get(0)?,
                    size: row.get(1)?,
                    mtime: row.get(2)?,
                    offset: row.get(3)?,
                    session_id: row.get(4)?,
                    current_model: row.get(5)?,
                    current_cwd: row.get(6)?,
                    current_effort: row.get(7)?,
                    last_cum_input: row.get(8)?,
                    last_cum_cached: row.get(9)?,
                    last_cum_output: row.get(10)?,
                    last_cum_reasoning: row.get(11)?,
                    last_cum_total: row.get(12)?,
                    last_scanned_at: row.get(13)?,
                    parse_errors: row.get(14)?,
                    missing_since: row.get(15)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn codex_upsert_file_state(&self, state: &CodexFileState) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO codex_file_state (
                path, size, mtime, offset, session_id, current_model, current_cwd,
                current_effort, last_cum_input, last_cum_cached, last_cum_output,
                last_cum_reasoning, last_cum_total, last_scanned_at, parse_errors, missing_since
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT(path) DO UPDATE SET
                size = excluded.size,
                mtime = excluded.mtime,
                offset = excluded.offset,
                session_id = excluded.session_id,
                current_model = excluded.current_model,
                current_cwd = excluded.current_cwd,
                current_effort = excluded.current_effort,
                last_cum_input = excluded.last_cum_input,
                last_cum_cached = excluded.last_cum_cached,
                last_cum_output = excluded.last_cum_output,
                last_cum_reasoning = excluded.last_cum_reasoning,
                last_cum_total = excluded.last_cum_total,
                last_scanned_at = excluded.last_scanned_at,
                parse_errors = excluded.parse_errors,
                missing_since = excluded.missing_since",
            params![
                state.path,
                state.size,
                state.mtime,
                state.offset,
                state.session_id,
                state.current_model,
                state.current_cwd,
                state.current_effort,
                state.last_cum_input,
                state.last_cum_cached,
                state.last_cum_output,
                state.last_cum_reasoning,
                state.last_cum_total,
                state.last_scanned_at,
                state.parse_errors,
                state.missing_since,
            ],
        )?;
        Ok(())
    }

    /// Marks missing `codex_file_state` rows and prunes file-state rows missing > 7 days.
    /// Never deletes `codex_turns` rows so archived/compressed/pruned rollout history is retained.
    pub fn codex_mark_missing_file_states(
        &self,
        seen_paths: &[String],
        now: i64,
    ) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let seen: HashSet<&str> = seen_paths.iter().map(|s| s.as_str()).collect();
        let mut all_paths = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT path FROM codex_file_state")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for r in rows {
                all_paths.push(r?);
            }
        }
        for path in all_paths {
            if !seen.contains(path.as_str()) {
                tx.execute(
                    "UPDATE codex_file_state SET missing_since = COALESCE(missing_since, ?1) WHERE path = ?2",
                    params![now, path],
                )?;
            }
        }
        let cutoff = now - 7 * 86_400;
        tx.execute(
            "DELETE FROM codex_file_state WHERE missing_since IS NOT NULL AND missing_since < ?1",
            params![cutoff],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn codex_update_sync(
        &self,
        now: i64,
        files_seen: usize,
        files_pending: usize,
        indexing: bool,
        last_error: Option<&str>,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO codex_sync (id, last_scan_at, last_success_at, last_error, last_error_at, files_seen, files_pending, indexing)
             VALUES (1, ?1, CASE WHEN ?5 IS NULL THEN ?1 ELSE NULL END, ?5, CASE WHEN ?5 IS NOT NULL THEN ?1 ELSE NULL END, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                last_scan_at = excluded.last_scan_at,
                last_success_at = CASE WHEN excluded.last_error IS NULL THEN excluded.last_scan_at ELSE codex_sync.last_success_at END,
                last_error = excluded.last_error,
                last_error_at = CASE WHEN excluded.last_error IS NOT NULL THEN excluded.last_scan_at ELSE codex_sync.last_error_at END,
                files_seen = excluded.files_seen,
                files_pending = excluded.files_pending,
                indexing = excluded.indexing",
            params![
                now,
                files_seen as i64,
                files_pending as i64,
                if indexing { 1i64 } else { 0i64 },
                last_error,
            ],
        )?;
        Ok(())
    }

    pub fn codex_sync_status(&self) -> Result<ClaudeSync, AppError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT last_scan_at, indexing, files_pending FROM codex_sync WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let parse_errors: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(parse_errors), 0) FROM codex_file_state",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        Ok(match row {
            Some((last_scan_at, indexing, files_pending)) => ClaudeSync {
                last_scan_at,
                indexing,
                files_pending,
                parse_errors,
            },
            None => ClaudeSync {
                parse_errors,
                ..Default::default()
            },
        })
    }

    pub fn codex_today(&self, now: i64) -> Result<CodexUsageTotals, AppError> {
        let local_date = chrono::DateTime::from_timestamp(now, 0)
            .map(|dt| dt.with_timezone(&Local).date_naive())
            .unwrap_or_else(|| Local::now().date_naive());
        let since = local_midnight(local_date);
        let until = local_midnight(local_date + chrono::Duration::days(1));
        let conn = self.lock();
        query_codex_totals(&conn, since, until)
    }

    pub fn codex_usage_range(
        &self,
        since: i64,
        until: i64,
        bucket: &str,
    ) -> Result<CodexUsageRange, AppError> {
        let conn = self.lock();
        let totals = query_codex_totals(&conn, since, until)?;

        let mut stmt = conn.prepare(
            "SELECT created_at,
                    input_tokens + output_tokens + cache_read_tokens
             FROM codex_turns
             WHERE created_at >= ?1 AND created_at < ?2
             ORDER BY created_at ASC",
        )?;
        let turns: Vec<(i64, i64)> = stmt
            .query_map(params![since, until], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;

        let mut buckets = Vec::new();
        if bucket == "hour" {
            let mut cur = since;
            while cur < until {
                let next = (cur + 3600).min(until);
                let total_tokens: i64 = turns
                    .iter()
                    .filter(|&&(ts, _)| ts >= cur && ts < next)
                    .map(|&(_, t)| t)
                    .sum();
                let label = chrono::DateTime::from_timestamp(cur, 0)
                    .map(|dt| dt.with_timezone(&Local).format("%-I%P").to_string())
                    .unwrap_or_default();
                buckets.push(ClaudeUsageBucket {
                    start: cur,
                    label,
                    total_tokens,
                });
                cur += 3600;
            }
        } else {
            let start_date = chrono::DateTime::from_timestamp(since, 0)
                .map(|dt| dt.with_timezone(&Local).date_naive())
                .unwrap_or_else(|| Local::now().date_naive());
            let mut date = start_date;
            loop {
                let day_start = local_midnight(date);
                if day_start >= until {
                    break;
                }
                let day_end = local_midnight(date + chrono::Duration::days(1)).min(until);
                let total_tokens: i64 = turns
                    .iter()
                    .filter(|&&(ts, _)| ts >= day_start && ts < day_end)
                    .map(|&(_, t)| t)
                    .sum();
                let label = date.format("%-d %b").to_string();
                buckets.push(ClaudeUsageBucket {
                    start: day_start,
                    label,
                    total_tokens,
                });
                date += chrono::Duration::days(1);
            }
        }

        Ok(CodexUsageRange {
            since,
            until,
            bucket: bucket.to_string(),
            totals,
            buckets,
        })
    }

    pub fn codex_details(
        &self,
        since: i64,
        until: i64,
        tab: &str,
    ) -> Result<CodexDetails, AppError> {
        let conn = self.lock();
        let totals = query_codex_totals(&conn, since, until)?;

        let sql = match tab {
            "projects" => {
                "SELECT project_key,
                        COALESCE(NULLIF(MAX(project_label), ''), project_key) AS label,
                        MAX(project_path) AS sublabel,
                        COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens), 0) AS total_tokens,
                        COALESCE(SUM(reasoning_tokens), 0) AS reasoning_tokens,
                        COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                        COALESCE(SUM(input_tokens + cache_read_tokens), 0) AS processed_input,
                        COALESCE(SUM(cost_usd), 0.0) AS api_value,
                        COUNT(*) AS turns,
                        COUNT(DISTINCT session_id) AS sessions
                 FROM codex_turns
                 WHERE created_at >= ?1 AND created_at < ?2
                 GROUP BY project_key
                 ORDER BY total_tokens DESC, label ASC"
            }
            "sessions" => {
                "SELECT session_id,
                        substr(session_id, 1, 12) AS label,
                        COALESCE(NULLIF(MAX(project_label), ''), MAX(project_key)) AS sublabel,
                        COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens), 0) AS total_tokens,
                        COALESCE(SUM(reasoning_tokens), 0) AS reasoning_tokens,
                        COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                        COALESCE(SUM(input_tokens + cache_read_tokens), 0) AS processed_input,
                        COALESCE(SUM(cost_usd), 0.0) AS api_value,
                        COUNT(*) AS turns,
                        1 AS sessions
                 FROM codex_turns
                 WHERE created_at >= ?1 AND created_at < ?2
                 GROUP BY session_id
                 ORDER BY total_tokens DESC, session_id ASC"
            }
            _ => {
                "SELECT model,
                        model AS label,
                        NULL AS sublabel,
                        COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens), 0) AS total_tokens,
                        COALESCE(SUM(reasoning_tokens), 0) AS reasoning_tokens,
                        COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                        COALESCE(SUM(input_tokens + cache_read_tokens), 0) AS processed_input,
                        COALESCE(SUM(cost_usd), 0.0) AS api_value,
                        COUNT(*) AS turns,
                        COUNT(DISTINCT session_id) AS sessions
                 FROM codex_turns
                 WHERE created_at >= ?1 AND created_at < ?2
                 GROUP BY model
                 ORDER BY total_tokens DESC, model ASC"
            }
        };

        let mut stmt = conn.prepare(sql)?;
        let rows = stmt
            .query_map(params![since, until], |row| {
                let cache_read: i64 = row.get(5)?;
                let processed_input: i64 = row.get(6)?;
                Ok(CodexDetailRow {
                    key: row.get(0)?,
                    label: row.get(1)?,
                    sublabel: row.get(2)?,
                    total_tokens: row.get(3)?,
                    reasoning_tokens: row.get(4)?,
                    cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                    api_value_usd: row.get(7)?,
                    turns: row.get(8)?,
                    sessions: row.get(9)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(CodexDetails {
            rows,
            session_count: totals.sessions,
            turns: totals.turns,
            tab: tab.to_string(),
            since,
            until,
        })
    }

    pub fn codex_write_details_csv(
        &self,
        since: i64,
        until: i64,
        tab: &str,
        writer: &mut dyn Write,
    ) -> Result<i64, AppError> {
        let details = self.codex_details(since, until, tab)?;
        let mut csv = csv::Writer::from_writer(writer);
        csv.write_record([
            "tab",
            "label",
            "sublabel",
            "total_tokens",
            "reasoning_tokens",
            "cache_hit_rate",
            "api_value_usd",
            "turns",
            "sessions",
        ])?;
        for row in &details.rows {
            csv.write_record([
                tab.to_string(),
                row.label.clone(),
                row.sublabel.clone().unwrap_or_default(),
                row.total_tokens.to_string(),
                row.reasoning_tokens.to_string(),
                format!("{:.4}", row.cache_hit_rate),
                format!("{:.6}", row.api_value_usd),
                row.turns.to_string(),
                row.sessions.to_string(),
            ])?;
        }
        csv.flush()?;
        Ok(details.rows.len() as i64)
    }

    pub fn write_codex_requests_csv(
        &self,
        filters: &RequestFilters,
        writer: &mut dyn Write,
    ) -> Result<RequestExportResult, AppError> {
        let resolved = resolve_request_filters(filters)?;
        let conn = self.lock();
        let (clause, params) = claude_request_where(&resolved);

        let sql = format!(
            "SELECT created_at,
                    COALESCE(NULLIF(project_label, ''), project_key) AS project,
                    session_id, model, reasoning_effort,
                    input_tokens, output_tokens, cache_read_tokens, reasoning_tokens,
                    cost_usd, is_subagent
             FROM codex_turns
             WHERE {clause}
             ORDER BY created_at DESC, id DESC"
        );

        let mut csv = csv::Writer::from_writer(writer);
        csv.write_record([
            "created_at",
            "project",
            "session_id",
            "model",
            "reasoning_effort",
            "new_input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "reasoning_tokens",
            "total_tokens",
            "cache_hit_rate",
            "api_value_usd",
            "is_subagent",
        ])?;

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, f64>(9)?,
                row.get::<_, i64>(10)? != 0,
            ))
        })?;

        let mut rows_written = 0i64;
        for r in rows {
            let (
                created_at,
                project,
                session_id,
                model,
                reasoning_effort,
                input_t,
                output_t,
                cache_read,
                reasoning_t,
                cost_usd,
                is_subagent,
            ) = r?;
            let processed = input_t + cache_read;
            let total = processed + output_t;
            let local = chrono::DateTime::from_timestamp(created_at, 0)
                .map(|dt| dt.with_timezone(&Local).to_rfc3339())
                .unwrap_or_default();
            csv.write_record([
                local,
                project,
                session_id,
                model,
                reasoning_effort.unwrap_or_default(),
                input_t.to_string(),
                output_t.to_string(),
                cache_read.to_string(),
                reasoning_t.to_string(),
                total.to_string(),
                format!("{:.4}", cache_hit_rate(cache_read, processed)),
                format!("{cost_usd:.6}"),
                is_subagent.to_string(),
            ])?;
            rows_written += 1;
        }
        csv.flush()?;

        Ok(RequestExportResult {
            path: String::new(),
            file_name: String::new(),
            rows: rows_written,
            since: resolved.since,
            until: resolved.until,
        })
    }

    pub fn codex_recent_turns_for_estimate(&self, since: i64) -> Result<Vec<(i64, i64)>, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT created_at,
                    input_tokens + output_tokens + cache_read_tokens
             FROM codex_turns
             WHERE created_at >= ?1
             ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map(params![since], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn codex_latest_limits(&self) -> Result<CodexLimitsStored, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT window_id, window_kind, label, limit_id, is_additional, sort_order,
                    window_secs, used_percent, resets_at, source, status, sampled_at
             FROM codex_limit_windows
             ORDER BY is_additional ASC, sort_order ASC, window_id ASC",
        )?;
        let windows = stmt
            .query_map([], |row| {
                Ok(CodexLimitWindowStored {
                    window_id: row.get(0)?,
                    window_kind: row.get(1)?,
                    label: row.get(2)?,
                    limit_id: row.get(3)?,
                    is_additional: row.get::<_, i64>(4)? != 0,
                    sort_order: row.get(5)?,
                    window_secs: row.get(6)?,
                    used_percent: row.get(7)?,
                    resets_at: row.get(8)?,
                    source: row.get(9)?,
                    status: row.get(10)?,
                    sampled_at: row.get(11)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let state_row = conn
            .query_row(
                "SELECT plan_label, credential_source, reset_credits_count, reset_credits_expires_at,
                        last_success_at, last_error, last_error_at
                 FROM codex_limits_state WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                    ))
                },
            )
            .optional()?;

        let (
            plan_label,
            credential_source,
            reset_credits_count,
            reset_credits_expires_at,
            last_success_at,
            last_error,
            last_error_at,
        ) = state_row.unwrap_or((None, None, None, None, None, None, None));

        Ok(CodexLimitsStored {
            windows,
            plan_label,
            credential_source,
            reset_credits_count,
            reset_credits_expires_at,
            last_success_at,
            last_error,
            last_error_at,
        })
    }

    pub fn codex_replace_limit_windows(
        &self,
        windows: &[CodexLimitWindowStored],
    ) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM codex_limit_windows", [])?;
        for window in windows {
            tx.execute(
                "INSERT INTO codex_limit_windows (
                    window_id, window_kind, label, limit_id, is_additional, sort_order,
                    window_secs, used_percent, resets_at, source, status, sampled_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    window.window_id,
                    window.window_kind,
                    window.label,
                    window.limit_id,
                    if window.is_additional { 1 } else { 0 },
                    window.sort_order,
                    window.window_secs,
                    window.used_percent,
                    window.resets_at,
                    window.source,
                    window.status,
                    window.sampled_at,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn codex_insert_limit_sample(
        &self,
        sample: &CodexLimitWindowStored,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO codex_limits_samples (
                window_id, window_kind, window_secs, used_percent, resets_at, source, status, sampled_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                sample.window_id,
                sample.window_kind,
                sample.window_secs,
                sample.used_percent,
                sample.resets_at,
                sample.source,
                sample.status,
                sample.sampled_at,
            ],
        )?;
        Ok(())
    }

    pub fn codex_record_limits_success(
        &self,
        now: i64,
        plan: Option<&str>,
        source: &str,
        reset_credits_count: Option<i64>,
        reset_credits_expires_at: Option<i64>,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO codex_limits_state (
                id, plan_label, credential_source, reset_credits_count, reset_credits_expires_at,
                last_success_at, last_error, last_error_at
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET
                plan_label = COALESCE(excluded.plan_label, codex_limits_state.plan_label),
                credential_source = excluded.credential_source,
                reset_credits_count = excluded.reset_credits_count,
                reset_credits_expires_at = excluded.reset_credits_expires_at,
                last_success_at = excluded.last_success_at,
                last_error = NULL",
            params![
                plan,
                source,
                reset_credits_count,
                reset_credits_expires_at,
                now
            ],
        )?;
        Ok(())
    }

    pub fn codex_record_limits_error(
        &self,
        message: &str,
        now: i64,
        status: &str,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO codex_limits_state (id, last_error, last_error_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, now],
        )?;
        conn.execute(
            "UPDATE codex_limit_windows SET status = ?1",
            params![status],
        )?;
        Ok(())
    }

    // ========================================================================
    // GitHub Copilot usage, file state, limits, and export
    // ========================================================================

    pub fn copilot_insert_or_ignore_turn(
        &self,
        turn: &CopilotTurnInsert,
    ) -> Result<bool, AppError> {
        let conn = self.lock();
        let now = chrono::Utc::now().timestamp();
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO copilot_turns (
                dedup_key, source_kind, session_id, project_key, project_path, project_label,
                model, created_at, created_at_ms, input_tokens, output_tokens,
                cache_read_tokens, cache_write_tokens, reasoning_tokens, duration_ms,
                cost_usd, premium_multiplier, priced, pricing_version, source_path, inserted_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
            params![
                turn.dedup_key,
                turn.source_kind,
                turn.session_id,
                turn.project_key,
                turn.project_path,
                turn.project_label,
                turn.model,
                turn.created_at,
                turn.created_at_ms,
                turn.input_tokens,
                turn.output_tokens,
                turn.cache_read_tokens,
                turn.cache_write_tokens,
                turn.reasoning_tokens,
                turn.duration_ms,
                turn.cost_usd,
                turn.premium_multiplier,
                if turn.priced { 1 } else { 0 },
                turn.pricing_version,
                turn.source_path,
                now,
            ],
        )?;
        Ok(inserted > 0)
    }

    /// VS Code turns are re-emitted as the chatSessions mutation log grows,
    /// so they are UPSERTed under a stable dedup key instead of being ignored
    /// on conflict. The `WHERE` guard keeps unchanged re-emissions from
    /// writing (and from marking the snapshot dirty); `changes()` reports
    /// whether anything actually moved.
    pub fn copilot_upsert_vscode_turn(&self, turn: &CopilotTurnInsert) -> Result<bool, AppError> {
        let conn = self.lock();
        let now = chrono::Utc::now().timestamp();
        let changed = conn.execute(
            "INSERT INTO copilot_turns (
                dedup_key, source_kind, session_id, project_key, project_path, project_label,
                model, created_at, created_at_ms, input_tokens, output_tokens,
                cache_read_tokens, cache_write_tokens, reasoning_tokens, duration_ms,
                cost_usd, premium_multiplier, priced, pricing_version, source_path, inserted_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
             ON CONFLICT(dedup_key) DO UPDATE SET
                source_kind = excluded.source_kind,
                project_key = excluded.project_key,
                project_path = excluded.project_path,
                project_label = excluded.project_label,
                model = excluded.model,
                created_at = excluded.created_at,
                created_at_ms = excluded.created_at_ms,
                input_tokens = excluded.input_tokens,
                output_tokens = excluded.output_tokens,
                cache_read_tokens = excluded.cache_read_tokens,
                cache_write_tokens = excluded.cache_write_tokens,
                reasoning_tokens = excluded.reasoning_tokens,
                duration_ms = excluded.duration_ms,
                cost_usd = excluded.cost_usd,
                premium_multiplier = excluded.premium_multiplier,
                priced = excluded.priced,
                pricing_version = excluded.pricing_version,
                source_path = excluded.source_path,
                inserted_at = excluded.inserted_at
             WHERE copilot_turns.input_tokens != excluded.input_tokens
                OR copilot_turns.output_tokens != excluded.output_tokens
                OR copilot_turns.cache_read_tokens != excluded.cache_read_tokens
                OR copilot_turns.cache_write_tokens != excluded.cache_write_tokens
                OR copilot_turns.reasoning_tokens != excluded.reasoning_tokens
                OR copilot_turns.duration_ms IS NOT excluded.duration_ms
                OR copilot_turns.cost_usd != excluded.cost_usd
                OR copilot_turns.premium_multiplier IS NOT excluded.premium_multiplier
                OR copilot_turns.priced != excluded.priced
                OR copilot_turns.project_key != excluded.project_key
                OR copilot_turns.source_kind != excluded.source_kind",
            params![
                turn.dedup_key,
                turn.source_kind,
                turn.session_id,
                turn.project_key,
                turn.project_path,
                turn.project_label,
                turn.model,
                turn.created_at,
                turn.created_at_ms,
                turn.input_tokens,
                turn.output_tokens,
                turn.cache_read_tokens,
                turn.cache_write_tokens,
                turn.reasoning_tokens,
                turn.duration_ms,
                turn.cost_usd,
                turn.premium_multiplier,
                if turn.priced { 1 } else { 0 },
                turn.pricing_version,
                turn.source_path,
                now,
            ],
        )?;
        Ok(changed > 0)
    }

    /// True when a turn for the same session already exists within
    /// `±window_ms` of `created_at_ms`. Used to dedupe the same response
    /// recorded in both CLI `events.jsonl` and `session-store.db`/`data.db`.
    pub fn copilot_turn_exists_near(
        &self,
        session_id: &str,
        created_at_ms: i64,
        window_ms: i64,
    ) -> Result<bool, AppError> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT 1 FROM copilot_turns
                 WHERE session_id = ?1 AND created_at_ms BETWEEN ?2 AND ?3
                 LIMIT 1",
                params![
                    session_id,
                    created_at_ms - window_ms,
                    created_at_ms + window_ms
                ],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn copilot_file_state(&self, path: &str) -> Result<Option<CopilotFileState>, AppError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT path, source_kind, size, mtime, offset, state_json,
                    last_scanned_at, parse_errors, missing_since
             FROM copilot_file_state WHERE path = ?1",
            params![path],
            |row| {
                Ok(CopilotFileState {
                    path: row.get(0)?,
                    source_kind: row.get(1)?,
                    size: row.get(2)?,
                    mtime: row.get(3)?,
                    offset: row.get(4)?,
                    state_json: row.get(5)?,
                    last_scanned_at: row.get(6)?,
                    parse_errors: row.get(7)?,
                    missing_since: row.get(8)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn copilot_upsert_file_state(&self, state: &CopilotFileState) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO copilot_file_state (
                path, source_kind, size, mtime, offset, state_json,
                last_scanned_at, parse_errors, missing_since
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(path) DO UPDATE SET
                source_kind = excluded.source_kind,
                size = excluded.size,
                mtime = excluded.mtime,
                offset = excluded.offset,
                state_json = excluded.state_json,
                last_scanned_at = excluded.last_scanned_at,
                parse_errors = excluded.parse_errors,
                missing_since = excluded.missing_since",
            params![
                state.path,
                state.source_kind,
                state.size,
                state.mtime,
                state.offset,
                state.state_json,
                state.last_scanned_at,
                state.parse_errors,
                state.missing_since,
            ],
        )?;
        Ok(())
    }

    /// Marks missing `copilot_file_state` rows and prunes file-state rows
    /// missing > 7 days. Never deletes `copilot_turns` rows so archived or
    /// pruned source history is retained.
    pub fn copilot_mark_missing_file_states(
        &self,
        seen_paths: &[String],
        now: i64,
    ) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let seen: HashSet<&str> = seen_paths.iter().map(|s| s.as_str()).collect();
        let mut all_paths = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT path FROM copilot_file_state")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for r in rows {
                all_paths.push(r?);
            }
        }
        for path in all_paths {
            if !seen.contains(path.as_str()) {
                tx.execute(
                    "UPDATE copilot_file_state SET missing_since = COALESCE(missing_since, ?1) WHERE path = ?2",
                    params![now, path],
                )?;
            }
        }
        let cutoff = now - 7 * 86_400;
        tx.execute(
            "DELETE FROM copilot_file_state WHERE missing_since IS NOT NULL AND missing_since < ?1",
            params![cutoff],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn copilot_update_sync(
        &self,
        now: i64,
        files_seen: usize,
        files_pending: usize,
        indexing: bool,
        last_error: Option<&str>,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO copilot_sync (id, last_scan_at, last_success_at, last_error, last_error_at, files_seen, files_pending, indexing)
             VALUES (1, ?1, CASE WHEN ?5 IS NULL THEN ?1 ELSE NULL END, ?5, CASE WHEN ?5 IS NOT NULL THEN ?1 ELSE NULL END, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                last_scan_at = excluded.last_scan_at,
                last_success_at = CASE WHEN excluded.last_error IS NULL THEN excluded.last_scan_at ELSE copilot_sync.last_success_at END,
                last_error = excluded.last_error,
                last_error_at = CASE WHEN excluded.last_error IS NOT NULL THEN excluded.last_scan_at ELSE copilot_sync.last_error_at END,
                files_seen = excluded.files_seen,
                files_pending = excluded.files_pending,
                indexing = excluded.indexing",
            params![
                now,
                files_seen as i64,
                files_pending as i64,
                if indexing { 1i64 } else { 0i64 },
                last_error,
            ],
        )?;
        Ok(())
    }

    pub fn copilot_sync_status(&self) -> Result<ClaudeSync, AppError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT last_scan_at, indexing, files_pending FROM copilot_sync WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let parse_errors: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(parse_errors), 0) FROM copilot_file_state",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        Ok(match row {
            Some((last_scan_at, indexing, files_pending)) => ClaudeSync {
                last_scan_at,
                indexing,
                files_pending,
                parse_errors,
            },
            None => ClaudeSync {
                parse_errors,
                ..Default::default()
            },
        })
    }

    pub fn copilot_today(&self, now: i64) -> Result<CopilotUsageTotals, AppError> {
        let local_date = chrono::DateTime::from_timestamp(now, 0)
            .map(|dt| dt.with_timezone(&Local).date_naive())
            .unwrap_or_else(|| Local::now().date_naive());
        let since = local_midnight(local_date);
        let until = local_midnight(local_date + chrono::Duration::days(1));
        let conn = self.lock();
        query_copilot_totals(&conn, since, until)
    }

    pub fn copilot_usage_range(
        &self,
        since: i64,
        until: i64,
        bucket: &str,
    ) -> Result<CopilotUsageRange, AppError> {
        let conn = self.lock();
        let totals = query_copilot_totals(&conn, since, until)?;

        let mut stmt = conn.prepare(
            "SELECT created_at,
                    input_tokens + output_tokens + cache_read_tokens + cache_write_tokens
             FROM copilot_turns
             WHERE created_at >= ?1 AND created_at < ?2
             ORDER BY created_at ASC",
        )?;
        let turns: Vec<(i64, i64)> = stmt
            .query_map(params![since, until], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;

        let mut buckets = Vec::new();
        if bucket == "hour" {
            let mut cur = since;
            while cur < until {
                let next = (cur + 3600).min(until);
                let total_tokens: i64 = turns
                    .iter()
                    .filter(|&&(ts, _)| ts >= cur && ts < next)
                    .map(|&(_, t)| t)
                    .sum();
                let label = chrono::DateTime::from_timestamp(cur, 0)
                    .map(|dt| dt.with_timezone(&Local).format("%-I%P").to_string())
                    .unwrap_or_default();
                buckets.push(ClaudeUsageBucket {
                    start: cur,
                    label,
                    total_tokens,
                });
                cur += 3600;
            }
        } else {
            let start_date = chrono::DateTime::from_timestamp(since, 0)
                .map(|dt| dt.with_timezone(&Local).date_naive())
                .unwrap_or_else(|| Local::now().date_naive());
            let mut date = start_date;
            loop {
                let day_start = local_midnight(date);
                if day_start >= until {
                    break;
                }
                let day_end = local_midnight(date + chrono::Duration::days(1)).min(until);
                let total_tokens: i64 = turns
                    .iter()
                    .filter(|&&(ts, _)| ts >= day_start && ts < day_end)
                    .map(|&(_, t)| t)
                    .sum();
                let label = date.format("%-d %b").to_string();
                buckets.push(ClaudeUsageBucket {
                    start: day_start,
                    label,
                    total_tokens,
                });
                date += chrono::Duration::days(1);
            }
        }

        Ok(CopilotUsageRange {
            since,
            until,
            bucket: bucket.to_string(),
            totals,
            buckets,
        })
    }

    pub fn copilot_details(
        &self,
        since: i64,
        until: i64,
        tab: &str,
    ) -> Result<CopilotDetails, AppError> {
        let conn = self.lock();
        let totals = query_copilot_totals(&conn, since, until)?;

        let sql = match tab {
            "projects" => {
                "SELECT project_key,
                        COALESCE(NULLIF(MAX(project_label), ''), project_key) AS label,
                        MAX(project_path) AS sublabel,
                        GROUP_CONCAT(DISTINCT source_kind) AS source_kinds,
                        COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0) AS total_tokens,
                        COALESCE(SUM(reasoning_tokens), 0) AS reasoning_tokens,
                        COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                        COALESCE(SUM(input_tokens + cache_read_tokens + cache_write_tokens), 0) AS processed_input,
                        COALESCE(SUM(cost_usd), 0.0) AS api_value,
                        COUNT(*) AS turns,
                        COUNT(DISTINCT session_id) AS sessions
                 FROM copilot_turns
                 WHERE created_at >= ?1 AND created_at < ?2
                 GROUP BY project_key
                 ORDER BY total_tokens DESC, label ASC"
            }
            "sessions" => {
                "SELECT session_id,
                        substr(session_id, 1, 12) AS label,
                        COALESCE(NULLIF(MAX(project_label), ''), MAX(project_key)) AS sublabel,
                        GROUP_CONCAT(DISTINCT source_kind) AS source_kinds,
                        COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0) AS total_tokens,
                        COALESCE(SUM(reasoning_tokens), 0) AS reasoning_tokens,
                        COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                        COALESCE(SUM(input_tokens + cache_read_tokens + cache_write_tokens), 0) AS processed_input,
                        COALESCE(SUM(cost_usd), 0.0) AS api_value,
                        COUNT(*) AS turns,
                        1 AS sessions
                 FROM copilot_turns
                 WHERE created_at >= ?1 AND created_at < ?2
                 GROUP BY session_id
                 ORDER BY total_tokens DESC, session_id ASC"
            }
            _ => {
                "SELECT model,
                        model AS label,
                        NULL AS sublabel,
                        GROUP_CONCAT(DISTINCT source_kind) AS source_kinds,
                        COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0) AS total_tokens,
                        COALESCE(SUM(reasoning_tokens), 0) AS reasoning_tokens,
                        COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                        COALESCE(SUM(input_tokens + cache_read_tokens + cache_write_tokens), 0) AS processed_input,
                        COALESCE(SUM(cost_usd), 0.0) AS api_value,
                        COUNT(*) AS turns,
                        COUNT(DISTINCT session_id) AS sessions
                 FROM copilot_turns
                 WHERE created_at >= ?1 AND created_at < ?2
                 GROUP BY model
                 ORDER BY total_tokens DESC, model ASC"
            }
        };

        let mut stmt = conn.prepare(sql)?;
        let rows = stmt
            .query_map(params![since, until], |row| {
                let cache_read: i64 = row.get(6)?;
                let processed_input: i64 = row.get(7)?;
                Ok(CopilotDetailRow {
                    key: row.get(0)?,
                    label: row.get(1)?,
                    sublabel: row.get(2)?,
                    source_kind: row.get(3)?,
                    total_tokens: row.get(4)?,
                    reasoning_tokens: row.get(5)?,
                    cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                    api_value_usd: row.get(8)?,
                    turns: row.get(9)?,
                    sessions: row.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(CopilotDetails {
            rows,
            session_count: totals.sessions,
            turns: totals.turns,
            tab: tab.to_string(),
            since,
            until,
        })
    }

    pub fn copilot_write_details_csv(
        &self,
        since: i64,
        until: i64,
        tab: &str,
        writer: &mut dyn Write,
    ) -> Result<i64, AppError> {
        let details = self.copilot_details(since, until, tab)?;
        let mut csv = csv::Writer::from_writer(writer);
        csv.write_record([
            "tab",
            "label",
            "sublabel",
            "source_kinds",
            "total_tokens",
            "reasoning_tokens",
            "cache_hit_rate",
            "api_value_usd",
            "turns",
            "sessions",
        ])?;
        for row in &details.rows {
            csv.write_record([
                tab.to_string(),
                row.label.clone(),
                row.sublabel.clone().unwrap_or_default(),
                row.source_kind.clone().unwrap_or_default(),
                row.total_tokens.to_string(),
                row.reasoning_tokens.to_string(),
                format!("{:.4}", row.cache_hit_rate),
                format!("{:.6}", row.api_value_usd),
                row.turns.to_string(),
                row.sessions.to_string(),
            ])?;
        }
        csv.flush()?;
        Ok(details.rows.len() as i64)
    }

    pub fn write_copilot_requests_csv(
        &self,
        filters: &RequestFilters,
        writer: &mut dyn Write,
    ) -> Result<RequestExportResult, AppError> {
        let resolved = resolve_request_filters(filters)?;
        let conn = self.lock();
        let (clause, params) = claude_request_where(&resolved);

        let sql = format!(
            "SELECT created_at,
                    source_kind,
                    COALESCE(NULLIF(project_label, ''), project_key) AS project,
                    session_id, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                    reasoning_tokens, cost_usd, premium_multiplier, priced
             FROM copilot_turns
             WHERE {clause}
             ORDER BY created_at DESC, id DESC"
        );

        let mut csv = csv::Writer::from_writer(writer);
        csv.write_record([
            "created_at",
            "source_kind",
            "project",
            "session_id",
            "model",
            "new_input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "reasoning_tokens",
            "total_tokens",
            "cache_hit_rate",
            "api_value_usd",
            "premium_multiplier",
            "priced",
        ])?;

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, f64>(10)?,
                row.get::<_, Option<f64>>(11)?,
                row.get::<_, i64>(12)? != 0,
            ))
        })?;

        let mut rows_written = 0i64;
        for r in rows {
            let (
                created_at,
                source_kind,
                project,
                session_id,
                model,
                input_t,
                output_t,
                cache_read,
                cache_write,
                reasoning_t,
                cost_usd,
                premium_multiplier,
                priced,
            ) = r?;
            let processed = input_t + cache_read + cache_write;
            let total = processed + output_t;
            let local = chrono::DateTime::from_timestamp(created_at, 0)
                .map(|dt| dt.with_timezone(&Local).to_rfc3339())
                .unwrap_or_default();
            csv.write_record([
                local,
                source_kind,
                project,
                session_id,
                model,
                input_t.to_string(),
                output_t.to_string(),
                cache_read.to_string(),
                cache_write.to_string(),
                reasoning_t.to_string(),
                total.to_string(),
                format!("{:.4}", cache_hit_rate(cache_read, processed)),
                format!("{cost_usd:.6}"),
                premium_multiplier
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_default(),
                priced.to_string(),
            ])?;
            rows_written += 1;
        }
        csv.flush()?;

        Ok(RequestExportResult {
            path: String::new(),
            file_name: String::new(),
            rows: rows_written,
            since: resolved.since,
            until: resolved.until,
        })
    }

    pub fn copilot_latest_limits(&self) -> Result<CopilotLimitsStored, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT window_id, window_kind, label, sort_order, window_secs,
                    used_percent, entitlement, remaining, unlimited, resets_at,
                    source, status, sampled_at
             FROM copilot_limit_windows
             ORDER BY sort_order ASC, window_id ASC",
        )?;
        let windows = stmt
            .query_map([], |row| {
                Ok(CopilotLimitWindowStored {
                    window_id: row.get(0)?,
                    window_kind: row.get(1)?,
                    label: row.get(2)?,
                    sort_order: row.get(3)?,
                    window_secs: row.get(4)?,
                    used_percent: row.get(5)?,
                    entitlement: row.get(6)?,
                    remaining: row.get(7)?,
                    unlimited: row.get::<_, i64>(8)? != 0,
                    resets_at: row.get(9)?,
                    source: row.get(10)?,
                    status: row.get(11)?,
                    sampled_at: row.get(12)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let state_row = conn
            .query_row(
                "SELECT plan_label, account_login, enterprise_host, token_based_billing,
                        credential_source, reset_date, last_success_at, last_error, last_error_at
                 FROM copilot_limits_state WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, i64>(3)? != 0,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<i64>>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<i64>>(8)?,
                    ))
                },
            )
            .optional()?;

        let (
            plan_label,
            account_login,
            enterprise_host,
            token_based_billing,
            credential_source,
            reset_date,
            last_success_at,
            last_error,
            last_error_at,
        ) = state_row.unwrap_or((None, None, None, false, None, None, None, None, None));

        Ok(CopilotLimitsStored {
            windows,
            plan_label,
            account_login,
            enterprise_host,
            token_based_billing,
            credential_source,
            reset_date,
            last_success_at,
            last_error,
            last_error_at,
        })
    }

    /// Replaces the quota window set atomically. Copilot windows are dynamic
    /// (paid `quota_snapshots`, free-tier `monthly_quotas`, arbitrary dynamic
    /// keys), so a full replace mirrors `codex_replace_limit_windows`.
    pub fn copilot_replace_limit_windows(
        &self,
        windows: &[CopilotLimitWindowStored],
    ) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM copilot_limit_windows", [])?;
        for window in windows {
            tx.execute(
                "INSERT INTO copilot_limit_windows (
                    window_id, window_kind, label, sort_order, window_secs,
                    used_percent, entitlement, remaining, unlimited, resets_at,
                    source, status, sampled_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    window.window_id,
                    window.window_kind,
                    window.label,
                    window.sort_order,
                    window.window_secs,
                    window.used_percent,
                    window.entitlement,
                    window.remaining,
                    if window.unlimited { 1 } else { 0 },
                    window.resets_at,
                    window.source,
                    window.status,
                    window.sampled_at,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn copilot_insert_limit_sample(
        &self,
        sample: &CopilotLimitWindowStored,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO copilot_limits_samples (
                window_id, window_kind, window_secs, used_percent, resets_at, source, status, sampled_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                sample.window_id,
                sample.window_kind,
                sample.window_secs,
                sample.used_percent,
                sample.resets_at,
                sample.source,
                sample.status,
                sample.sampled_at,
            ],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn copilot_record_limits_success(
        &self,
        plan_label: Option<&str>,
        account_login: Option<&str>,
        enterprise_host: Option<&str>,
        token_based_billing: bool,
        credential_source: &str,
        reset_date: Option<i64>,
        now: i64,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO copilot_limits_state (
                id, plan_label, account_login, enterprise_host, token_based_billing,
                credential_source, reset_date, last_success_at, last_error, last_error_at
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET
                plan_label = COALESCE(excluded.plan_label, copilot_limits_state.plan_label),
                account_login = COALESCE(excluded.account_login, copilot_limits_state.account_login),
                enterprise_host = excluded.enterprise_host,
                token_based_billing = excluded.token_based_billing,
                credential_source = excluded.credential_source,
                reset_date = excluded.reset_date,
                last_success_at = excluded.last_success_at,
                last_error = NULL,
                last_error_at = NULL",
            params![
                plan_label,
                account_login,
                enterprise_host,
                if token_based_billing { 1 } else { 0 },
                credential_source,
                reset_date,
                now,
            ],
        )?;
        Ok(())
    }

    pub fn copilot_record_limits_error(&self, message: &str, now: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO copilot_limits_state (id, last_error, last_error_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, now],
        )?;
        Ok(())
    }

    // ========================================================================
    // Antigravity usage, file state, and limits
    // ========================================================================

    pub fn antigravity_insert_or_ignore_turn(
        &self,
        turn: &AntigravityTurnInsert,
    ) -> Result<bool, AppError> {
        let conn = self.lock();
        let now = chrono::Utc::now().timestamp();
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO antigravity_turns (
                dedup_key, source_kind, session_id, project_key, project_path, project_label,
                model, created_at, created_at_ms, input_tokens, output_tokens,
                cache_read_tokens, cache_write_tokens, reasoning_tokens,
                cost_usd, priced, pricing_version, source_path, inserted_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                turn.dedup_key,
                turn.source_kind,
                turn.session_id,
                turn.project_key,
                turn.project_path,
                turn.project_label,
                turn.model,
                turn.created_at,
                turn.created_at_ms,
                turn.input_tokens,
                turn.output_tokens,
                turn.cache_read_tokens,
                turn.cache_write_tokens,
                turn.reasoning_tokens,
                turn.cost_usd,
                if turn.priced { 1 } else { 0 },
                turn.pricing_version,
                turn.source_path,
                now,
            ],
        )?;
        Ok(inserted > 0)
    }

    pub fn antigravity_file_state(
        &self,
        path: &str,
    ) -> Result<Option<AntigravityFileState>, AppError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT path, source_kind, size, mtime, wal_size, wal_mtime, last_gen_idx,
                    state_json, last_scanned_at, parse_errors, missing_since
             FROM antigravity_file_state WHERE path = ?1",
            params![path],
            |row| {
                Ok(AntigravityFileState {
                    path: row.get(0)?,
                    source_kind: row.get(1)?,
                    size: row.get(2)?,
                    mtime: row.get(3)?,
                    wal_size: row.get(4)?,
                    wal_mtime: row.get(5)?,
                    last_gen_idx: row.get(6)?,
                    state_json: row.get(7)?,
                    last_scanned_at: row.get(8)?,
                    parse_errors: row.get(9)?,
                    missing_since: row.get(10)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn antigravity_upsert_file_state(
        &self,
        state: &AntigravityFileState,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO antigravity_file_state (
                path, source_kind, size, mtime, wal_size, wal_mtime, last_gen_idx,
                state_json, last_scanned_at, parse_errors, missing_since
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(path) DO UPDATE SET
                source_kind = excluded.source_kind,
                size = excluded.size,
                mtime = excluded.mtime,
                wal_size = excluded.wal_size,
                wal_mtime = excluded.wal_mtime,
                last_gen_idx = excluded.last_gen_idx,
                state_json = excluded.state_json,
                last_scanned_at = excluded.last_scanned_at,
                parse_errors = excluded.parse_errors,
                missing_since = excluded.missing_since",
            params![
                state.path,
                state.source_kind,
                state.size,
                state.mtime,
                state.wal_size,
                state.wal_mtime,
                state.last_gen_idx,
                state.state_json,
                state.last_scanned_at,
                state.parse_errors,
                state.missing_since,
            ],
        )?;
        Ok(())
    }

    /// Marks missing `antigravity_file_state` rows and prunes file-state rows
    /// missing > 7 days. Never deletes `antigravity_turns` rows so archived or
    /// pruned source history is retained.
    pub fn antigravity_mark_missing_file_states(
        &self,
        seen_paths: &[String],
        now: i64,
    ) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let seen: HashSet<&str> = seen_paths.iter().map(|s| s.as_str()).collect();
        let mut all_paths = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT path FROM antigravity_file_state")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for r in rows {
                all_paths.push(r?);
            }
        }
        for path in all_paths {
            if !seen.contains(path.as_str()) {
                tx.execute(
                    "UPDATE antigravity_file_state SET missing_since = COALESCE(missing_since, ?1) WHERE path = ?2",
                    params![now, path],
                )?;
            }
        }
        let cutoff = now - 7 * 86_400;
        tx.execute(
            "DELETE FROM antigravity_file_state WHERE missing_since IS NOT NULL AND missing_since < ?1",
            params![cutoff],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn antigravity_update_sync(
        &self,
        now: i64,
        files_seen: usize,
        files_pending: usize,
        indexing: bool,
        last_error: Option<&str>,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO antigravity_sync (id, last_scan_at, last_success_at, last_error, last_error_at, files_seen, files_pending, indexing)
             VALUES (1, ?1, CASE WHEN ?5 IS NULL THEN ?1 ELSE NULL END, ?5, CASE WHEN ?5 IS NOT NULL THEN ?1 ELSE NULL END, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                last_scan_at = excluded.last_scan_at,
                last_success_at = CASE WHEN excluded.last_error IS NULL THEN excluded.last_scan_at ELSE antigravity_sync.last_success_at END,
                last_error = excluded.last_error,
                last_error_at = CASE WHEN excluded.last_error IS NOT NULL THEN excluded.last_scan_at ELSE antigravity_sync.last_error_at END,
                files_seen = excluded.files_seen,
                files_pending = excluded.files_pending,
                indexing = excluded.indexing",
            params![
                now,
                files_seen as i64,
                files_pending as i64,
                if indexing { 1i64 } else { 0i64 },
                last_error,
            ],
        )?;
        Ok(())
    }

    pub fn antigravity_sync_status(&self) -> Result<ClaudeSync, AppError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT last_scan_at, indexing, files_pending FROM antigravity_sync WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let parse_errors: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(parse_errors), 0) FROM antigravity_file_state",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        Ok(match row {
            Some((last_scan_at, indexing, files_pending)) => ClaudeSync {
                last_scan_at,
                indexing,
                files_pending,
                parse_errors,
            },
            None => ClaudeSync {
                parse_errors,
                ..Default::default()
            },
        })
    }

    pub fn antigravity_today(&self, now: i64) -> Result<AntigravityUsageTotals, AppError> {
        let local_date = chrono::DateTime::from_timestamp(now, 0)
            .map(|dt| dt.with_timezone(&Local).date_naive())
            .unwrap_or_else(|| Local::now().date_naive());
        let since = local_midnight(local_date);
        let until = local_midnight(local_date + chrono::Duration::days(1));
        let conn = self.lock();
        query_antigravity_totals(&conn, since, until)
    }

    pub fn antigravity_usage_range(
        &self,
        since: i64,
        until: i64,
        bucket: &str,
    ) -> Result<AntigravityUsageRange, AppError> {
        let conn = self.lock();
        let totals = query_antigravity_totals(&conn, since, until)?;
        let buckets = usage_range_buckets(&conn, "antigravity_turns", since, until, bucket)?;
        Ok(AntigravityUsageRange {
            since,
            until,
            bucket: bucket.to_string(),
            totals,
            buckets,
        })
    }

    pub fn antigravity_details(
        &self,
        since: i64,
        until: i64,
        tab: &str,
    ) -> Result<AntigravityDetails, AppError> {
        let conn = self.lock();
        let totals = query_antigravity_totals(&conn, since, until)?;

        let sql = provider_details_sql("antigravity_turns", tab);
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![since, until], |row| {
                let cache_read: i64 = row.get(6)?;
                let processed_input: i64 = row.get(7)?;
                Ok(AntigravityDetailRow {
                    key: row.get(0)?,
                    label: row.get(1)?,
                    sublabel: row.get(2)?,
                    source_kind: row.get(3)?,
                    total_tokens: row.get(4)?,
                    reasoning_tokens: row.get(5)?,
                    cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                    api_value_usd: row.get(8)?,
                    turns: row.get(9)?,
                    sessions: row.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(AntigravityDetails {
            rows,
            session_count: totals.sessions,
            turns: totals.turns,
            tab: tab.to_string(),
            since,
            until,
        })
    }

    pub fn antigravity_write_details_csv(
        &self,
        since: i64,
        until: i64,
        tab: &str,
        writer: &mut dyn Write,
    ) -> Result<i64, AppError> {
        let details = self.antigravity_details(since, until, tab)?;
        let mut csv = csv::Writer::from_writer(writer);
        csv.write_record([
            "tab",
            "label",
            "sublabel",
            "source_kinds",
            "total_tokens",
            "reasoning_tokens",
            "cache_hit_rate",
            "api_value_usd",
            "turns",
            "sessions",
        ])?;
        for row in &details.rows {
            csv.write_record([
                tab.to_string(),
                row.label.clone(),
                row.sublabel.clone().unwrap_or_default(),
                row.source_kind.clone().unwrap_or_default(),
                row.total_tokens.to_string(),
                row.reasoning_tokens.to_string(),
                format!("{:.4}", row.cache_hit_rate),
                format!("{:.6}", row.api_value_usd),
                row.turns.to_string(),
                row.sessions.to_string(),
            ])?;
        }
        csv.flush()?;
        Ok(details.rows.len() as i64)
    }

    pub fn antigravity_latest_limits(&self) -> Result<AntigravityLimitsStored, AppError> {
        let conn = self.lock();
        let windows = query_provider_limit_windows(&conn, "antigravity_limit_windows", |row| {
            Ok(AntigravityLimitWindowStored {
                window_id: row.get(0)?,
                window_kind: row.get(1)?,
                group_name: row.get(2)?,
                label: row.get(3)?,
                sort_order: row.get(4)?,
                window_secs: row.get(5)?,
                used_percent: row.get(6)?,
                resets_at: row.get(7)?,
                reset_description: row.get(8)?,
                show_meter: row.get::<_, i64>(9)? != 0,
                source: row.get(10)?,
                status: row.get(11)?,
                sampled_at: row.get(12)?,
            })
        })?;

        let state_row = conn
            .query_row(
                "SELECT plan_label, account_email, credential_source,
                        last_success_at, last_error, last_error_at
                 FROM antigravity_limits_state WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<i64>>(5)?,
                    ))
                },
            )
            .optional()?;
        let (
            plan_label,
            account_email,
            credential_source,
            last_success_at,
            last_error,
            last_error_at,
        ) = state_row.unwrap_or((None, None, None, None, None, None));

        Ok(AntigravityLimitsStored {
            windows,
            plan_label,
            account_email,
            credential_source,
            last_success_at,
            last_error,
            last_error_at,
        })
    }

    pub fn antigravity_replace_limit_windows(
        &self,
        windows: &[AntigravityLimitWindowStored],
    ) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM antigravity_limit_windows", [])?;
        for window in windows {
            tx.execute(
                "INSERT INTO antigravity_limit_windows (
                    window_id, window_kind, group_name, label, sort_order, window_secs,
                    used_percent, resets_at, reset_description, show_meter,
                    source, status, sampled_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    window.window_id,
                    window.window_kind,
                    window.group_name,
                    window.label,
                    window.sort_order,
                    window.window_secs,
                    window.used_percent,
                    window.resets_at,
                    window.reset_description,
                    if window.show_meter { 1 } else { 0 },
                    window.source,
                    window.status,
                    window.sampled_at,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn antigravity_insert_limit_sample(
        &self,
        sample: &AntigravityLimitWindowStored,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO antigravity_limits_samples (
                window_id, window_kind, window_secs, used_percent, resets_at, source, status, sampled_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                sample.window_id,
                sample.window_kind,
                sample.window_secs,
                sample.used_percent,
                sample.resets_at,
                sample.source,
                sample.status,
                sample.sampled_at,
            ],
        )?;
        Ok(())
    }

    pub fn antigravity_record_limits_success(
        &self,
        plan_label: Option<&str>,
        account_email: Option<&str>,
        credential_source: &str,
        source_detail: Option<&str>,
        now: i64,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO antigravity_limits_state (
                id, plan_label, account_email, credential_source, source_detail,
                last_success_at, last_error, last_error_at
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET
                plan_label = COALESCE(excluded.plan_label, antigravity_limits_state.plan_label),
                account_email = COALESCE(excluded.account_email, antigravity_limits_state.account_email),
                credential_source = excluded.credential_source,
                source_detail = excluded.source_detail,
                last_success_at = excluded.last_success_at,
                last_error = NULL,
                last_error_at = NULL",
            params![plan_label, account_email, credential_source, source_detail, now],
        )?;
        Ok(())
    }

    pub fn antigravity_record_limits_error(&self, message: &str, now: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO antigravity_limits_state (id, last_error, last_error_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, now],
        )?;
        Ok(())
    }

    // ========================================================================
    // Gemini CLI usage, file state, and limits
    // ========================================================================

    pub fn gemini_insert_or_ignore_turn(&self, turn: &GeminiTurnInsert) -> Result<bool, AppError> {
        let conn = self.lock();
        let now = chrono::Utc::now().timestamp();
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO gemini_turns (
                dedup_key, source_kind, session_id, project_key, project_path, project_label,
                model, created_at, created_at_ms, input_tokens, output_tokens,
                cache_read_tokens, cache_write_tokens, reasoning_tokens,
                cost_usd, priced, pricing_version, source_path, inserted_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                turn.dedup_key,
                turn.source_kind,
                turn.session_id,
                turn.project_key,
                turn.project_path,
                turn.project_label,
                turn.model,
                turn.created_at,
                turn.created_at_ms,
                turn.input_tokens,
                turn.output_tokens,
                turn.cache_read_tokens,
                turn.cache_write_tokens,
                turn.reasoning_tokens,
                turn.cost_usd,
                if turn.priced { 1 } else { 0 },
                turn.pricing_version,
                turn.source_path,
                now,
            ],
        )?;
        Ok(inserted > 0)
    }

    pub fn gemini_file_state(&self, path: &str) -> Result<Option<GeminiFileState>, AppError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT path, source_kind, size, mtime, offset, state_json,
                    last_scanned_at, parse_errors, missing_since
             FROM gemini_file_state WHERE path = ?1",
            params![path],
            |row| {
                Ok(GeminiFileState {
                    path: row.get(0)?,
                    source_kind: row.get(1)?,
                    size: row.get(2)?,
                    mtime: row.get(3)?,
                    offset: row.get(4)?,
                    state_json: row.get(5)?,
                    last_scanned_at: row.get(6)?,
                    parse_errors: row.get(7)?,
                    missing_since: row.get(8)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn gemini_upsert_file_state(&self, state: &GeminiFileState) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO gemini_file_state (
                path, source_kind, size, mtime, offset, state_json,
                last_scanned_at, parse_errors, missing_since
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(path) DO UPDATE SET
                source_kind = excluded.source_kind,
                size = excluded.size,
                mtime = excluded.mtime,
                offset = excluded.offset,
                state_json = excluded.state_json,
                last_scanned_at = excluded.last_scanned_at,
                parse_errors = excluded.parse_errors,
                missing_since = excluded.missing_since",
            params![
                state.path,
                state.source_kind,
                state.size,
                state.mtime,
                state.offset,
                state.state_json,
                state.last_scanned_at,
                state.parse_errors,
                state.missing_since,
            ],
        )?;
        Ok(())
    }

    /// Marks missing `gemini_file_state` rows and prunes file-state rows
    /// missing > 7 days. Never deletes `gemini_turns` rows so archived or
    /// pruned source history is retained.
    pub fn gemini_mark_missing_file_states(
        &self,
        seen_paths: &[String],
        now: i64,
    ) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let seen: HashSet<&str> = seen_paths.iter().map(|s| s.as_str()).collect();
        let mut all_paths = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT path FROM gemini_file_state")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for r in rows {
                all_paths.push(r?);
            }
        }
        for path in all_paths {
            if !seen.contains(path.as_str()) {
                tx.execute(
                    "UPDATE gemini_file_state SET missing_since = COALESCE(missing_since, ?1) WHERE path = ?2",
                    params![now, path],
                )?;
            }
        }
        let cutoff = now - 7 * 86_400;
        tx.execute(
            "DELETE FROM gemini_file_state WHERE missing_since IS NOT NULL AND missing_since < ?1",
            params![cutoff],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn gemini_update_sync(
        &self,
        now: i64,
        files_seen: usize,
        files_pending: usize,
        indexing: bool,
        last_error: Option<&str>,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO gemini_sync (id, last_scan_at, last_success_at, last_error, last_error_at, files_seen, files_pending, indexing)
             VALUES (1, ?1, CASE WHEN ?5 IS NULL THEN ?1 ELSE NULL END, ?5, CASE WHEN ?5 IS NOT NULL THEN ?1 ELSE NULL END, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                last_scan_at = excluded.last_scan_at,
                last_success_at = CASE WHEN excluded.last_error IS NULL THEN excluded.last_scan_at ELSE gemini_sync.last_success_at END,
                last_error = excluded.last_error,
                last_error_at = CASE WHEN excluded.last_error IS NOT NULL THEN excluded.last_scan_at ELSE gemini_sync.last_error_at END,
                files_seen = excluded.files_seen,
                files_pending = excluded.files_pending,
                indexing = excluded.indexing",
            params![
                now,
                files_seen as i64,
                files_pending as i64,
                if indexing { 1i64 } else { 0i64 },
                last_error,
            ],
        )?;
        Ok(())
    }

    pub fn gemini_sync_status(&self) -> Result<ClaudeSync, AppError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT last_scan_at, indexing, files_pending FROM gemini_sync WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let parse_errors: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(parse_errors), 0) FROM gemini_file_state",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        Ok(match row {
            Some((last_scan_at, indexing, files_pending)) => ClaudeSync {
                last_scan_at,
                indexing,
                files_pending,
                parse_errors,
            },
            None => ClaudeSync {
                parse_errors,
                ..Default::default()
            },
        })
    }

    pub fn gemini_today(&self, now: i64) -> Result<GeminiUsageTotals, AppError> {
        let local_date = chrono::DateTime::from_timestamp(now, 0)
            .map(|dt| dt.with_timezone(&Local).date_naive())
            .unwrap_or_else(|| Local::now().date_naive());
        let since = local_midnight(local_date);
        let until = local_midnight(local_date + chrono::Duration::days(1));
        let conn = self.lock();
        query_gemini_totals(&conn, since, until)
    }

    pub fn gemini_usage_range(
        &self,
        since: i64,
        until: i64,
        bucket: &str,
    ) -> Result<GeminiUsageRange, AppError> {
        let conn = self.lock();
        let totals = query_gemini_totals(&conn, since, until)?;
        let buckets = usage_range_buckets(&conn, "gemini_turns", since, until, bucket)?;
        Ok(GeminiUsageRange {
            since,
            until,
            bucket: bucket.to_string(),
            totals,
            buckets,
        })
    }

    pub fn gemini_details(
        &self,
        since: i64,
        until: i64,
        tab: &str,
    ) -> Result<GeminiDetails, AppError> {
        let conn = self.lock();
        let totals = query_gemini_totals(&conn, since, until)?;

        let sql = provider_details_sql("gemini_turns", tab);
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![since, until], |row| {
                let cache_read: i64 = row.get(6)?;
                let processed_input: i64 = row.get(7)?;
                Ok(GeminiDetailRow {
                    key: row.get(0)?,
                    label: row.get(1)?,
                    sublabel: row.get(2)?,
                    source_kind: row.get(3)?,
                    total_tokens: row.get(4)?,
                    reasoning_tokens: row.get(5)?,
                    cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                    api_value_usd: row.get(8)?,
                    turns: row.get(9)?,
                    sessions: row.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(GeminiDetails {
            rows,
            session_count: totals.sessions,
            turns: totals.turns,
            tab: tab.to_string(),
            since,
            until,
        })
    }

    pub fn gemini_write_details_csv(
        &self,
        since: i64,
        until: i64,
        tab: &str,
        writer: &mut dyn Write,
    ) -> Result<i64, AppError> {
        let details = self.gemini_details(since, until, tab)?;
        let mut csv = csv::Writer::from_writer(writer);
        csv.write_record([
            "tab",
            "label",
            "sublabel",
            "source_kinds",
            "total_tokens",
            "reasoning_tokens",
            "cache_hit_rate",
            "api_value_usd",
            "turns",
            "sessions",
        ])?;
        for row in &details.rows {
            csv.write_record([
                tab.to_string(),
                row.label.clone(),
                row.sublabel.clone().unwrap_or_default(),
                row.source_kind.clone().unwrap_or_default(),
                row.total_tokens.to_string(),
                row.reasoning_tokens.to_string(),
                format!("{:.4}", row.cache_hit_rate),
                format!("{:.6}", row.api_value_usd),
                row.turns.to_string(),
                row.sessions.to_string(),
            ])?;
        }
        csv.flush()?;
        Ok(details.rows.len() as i64)
    }

    /// Removes every stored Gemini quota row so removing the Gemini sign-in
    /// leaves no account data behind. Never touches Antigravity rows.
    pub fn gemini_clear_limits(&self) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM gemini_limit_windows", [])?;
        tx.execute("DELETE FROM gemini_limits_samples", [])?;
        tx.execute("DELETE FROM gemini_limits_state", [])?;
        tx.commit()?;
        Ok(())
    }

    pub fn gemini_latest_limits(&self) -> Result<GeminiLimitsStored, AppError> {
        let conn = self.lock();
        let windows = query_provider_limit_windows(&conn, "gemini_limit_windows", |row| {
            Ok(GeminiLimitWindowStored {
                window_id: row.get(0)?,
                window_kind: row.get(1)?,
                group_name: row.get(2)?,
                label: row.get(3)?,
                sort_order: row.get(4)?,
                window_secs: row.get(5)?,
                used_percent: row.get(6)?,
                resets_at: row.get(7)?,
                reset_description: row.get(8)?,
                show_meter: row.get::<_, i64>(9)? != 0,
                source: row.get(10)?,
                status: row.get(11)?,
                sampled_at: row.get(12)?,
            })
        })?;

        let state_row = conn
            .query_row(
                "SELECT plan_label, account_email, credential_source,
                        last_success_at, last_error, last_error_at
                 FROM gemini_limits_state WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<i64>>(5)?,
                    ))
                },
            )
            .optional()?;
        let (
            plan_label,
            account_email,
            credential_source,
            last_success_at,
            last_error,
            last_error_at,
        ) = state_row.unwrap_or((None, None, None, None, None, None));

        Ok(GeminiLimitsStored {
            windows,
            plan_label,
            account_email,
            credential_source,
            last_success_at,
            last_error,
            last_error_at,
        })
    }

    pub fn gemini_replace_limit_windows(
        &self,
        windows: &[GeminiLimitWindowStored],
    ) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM gemini_limit_windows", [])?;
        for window in windows {
            tx.execute(
                "INSERT INTO gemini_limit_windows (
                    window_id, window_kind, group_name, label, sort_order, window_secs,
                    used_percent, resets_at, reset_description, show_meter,
                    source, status, sampled_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    window.window_id,
                    window.window_kind,
                    window.group_name,
                    window.label,
                    window.sort_order,
                    window.window_secs,
                    window.used_percent,
                    window.resets_at,
                    window.reset_description,
                    if window.show_meter { 1 } else { 0 },
                    window.source,
                    window.status,
                    window.sampled_at,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn gemini_insert_limit_sample(
        &self,
        sample: &GeminiLimitWindowStored,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO gemini_limits_samples (
                window_id, window_kind, window_secs, used_percent, resets_at, source, status, sampled_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                sample.window_id,
                sample.window_kind,
                sample.window_secs,
                sample.used_percent,
                sample.resets_at,
                sample.source,
                sample.status,
                sample.sampled_at,
            ],
        )?;
        Ok(())
    }

    pub fn gemini_record_limits_success(
        &self,
        plan_label: Option<&str>,
        account_email: Option<&str>,
        credential_source: &str,
        source_detail: Option<&str>,
        now: i64,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO gemini_limits_state (
                id, plan_label, account_email, credential_source, source_detail,
                last_success_at, last_error, last_error_at
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET
                plan_label = COALESCE(excluded.plan_label, gemini_limits_state.plan_label),
                account_email = COALESCE(excluded.account_email, gemini_limits_state.account_email),
                credential_source = excluded.credential_source,
                source_detail = excluded.source_detail,
                last_success_at = excluded.last_success_at,
                last_error = NULL,
                last_error_at = NULL",
            params![
                plan_label,
                account_email,
                credential_source,
                source_detail,
                now
            ],
        )?;
        Ok(())
    }

    pub fn gemini_record_limits_error(&self, message: &str, now: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO gemini_limits_state (id, last_error, last_error_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, now],
        )?;
        Ok(())
    }

    // ==========================================================================
    // Copilot billing (Fine-Grained PAT credit balance)
    // ==========================================================================

    pub fn copilot_insert_credit_balance(
        &self,
        sample: &CopilotCreditBalanceInsert,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO copilot_credit_balances (
                is_available, source, scope, currency, remaining_balance,
                gross_used_usd, included_discount_usd, net_overage_usd,
                gross_ai_credits, monthly_budget_usd, period_key, sample_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                if sample.is_available { 1 } else { 0 },
                sample.source,
                sample.scope,
                sample.currency,
                sample.remaining_balance,
                sample.gross_used_usd,
                sample.included_discount_usd,
                sample.net_overage_usd,
                sample.gross_ai_credits,
                sample.monthly_budget_usd,
                sample.period_key,
                sample.sample_at,
            ],
        )?;
        Ok(())
    }

    pub fn copilot_latest_credit_balance(
        &self,
    ) -> Result<Option<CopilotCreditBalanceRow>, AppError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT is_available, source, scope, currency, remaining_balance,
                        gross_used_usd, included_discount_usd, net_overage_usd,
                        gross_ai_credits, monthly_budget_usd, period_key, sample_at
                 FROM copilot_credit_balances
                 ORDER BY sample_at DESC, id DESC
                 LIMIT 1",
                [],
                map_copilot_credit_balance_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Returns credit-balance samples for the shared `BalanceChart` in the
    /// interval `[since, until)`, oldest first. Mirrors [`Db::balance_history`]
    /// so the frontend chart component can render either provider unchanged.
    pub fn copilot_credit_balance_history(
        &self,
        since: i64,
        until: i64,
    ) -> Result<Vec<BalanceSnapshot>, AppError> {
        let conn = self.lock();
        let (since, until) = if since <= until {
            (since, until)
        } else {
            (until, since)
        };
        let mut stmt = conn.prepare(
            "SELECT is_available, remaining_balance, currency, included_discount_usd,
                    monthly_budget_usd, gross_used_usd, sample_at
             FROM copilot_credit_balances
             WHERE sample_at >= ?1 AND sample_at < ?2
             ORDER BY sample_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![since, until], |row| {
            let remaining: String = row.get(1)?;
            let gross: String = row.get(5)?;
            // The "peak" for a Copilot sample is the pool at sample time:
            // remaining balance plus everything already spent this period.
            let peak = parse_usd(&remaining) + parse_usd(&gross);
            Ok(BalanceSnapshot {
                is_available: row.get::<_, i64>(0)? != 0,
                total_balance: remaining,
                currency: row.get(2)?,
                granted_balance: row.get(3)?,
                topped_up_balance: row.get(4)?,
                peak_balance: Some(format!("{:.2}", peak.max(0.0))),
                created_at: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Recent premium-window quota samples (oldest first, bounded by `limit`)
    /// used to backfill the quota-estimate credit chart on its first run.
    /// Returns `(sampled_at, used_percent)` pairs.
    pub fn copilot_premium_limit_samples_since(
        &self,
        since: i64,
        limit: i64,
    ) -> Result<Vec<(i64, f64)>, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT sampled_at, used_percent FROM copilot_limits_samples
             WHERE (window_id = 'premium_interactions'
                    OR window_kind = 'premium_interactions')
               AND sampled_at >= ?1
             ORDER BY sampled_at DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![since, limit], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        out.reverse();
        Ok(out)
    }

    /// UTC day numbers (`sample_at / 86400`) that already have a credit-balance
    /// sample for the given `YYYY-MM` period, used by the daily backfill.
    pub fn copilot_credit_balance_days(&self, period_key: &str) -> Result<Vec<i64>, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT sample_at / 86400 AS day
             FROM copilot_credit_balances
             WHERE period_key = ?1
             ORDER BY day ASC",
        )?;
        let rows = stmt.query_map(params![period_key], |row| row.get::<_, i64>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn copilot_record_billing_success(
        &self,
        now: i64,
        detected_sku: Option<&str>,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO copilot_billing_sync (id, last_success_at, last_error, last_error_at, detected_sku)
             VALUES (1, ?1, NULL, NULL, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_success_at = excluded.last_success_at,
                last_error = NULL,
                last_error_at = NULL,
                detected_sku = COALESCE(excluded.detected_sku, copilot_billing_sync.detected_sku)",
            params![now, detected_sku],
        )?;
        Ok(())
    }

    pub fn copilot_record_billing_error(&self, message: &str, now: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO copilot_billing_sync (id, last_error, last_error_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, now],
        )?;
        Ok(())
    }

    pub fn copilot_billing_sync_status(&self) -> Result<CopilotBillingSync, AppError> {
        let conn = self.lock();
        let status = conn
            .query_row(
                "SELECT last_success_at, last_error, last_error_at, detected_sku
                 FROM copilot_billing_sync
                 WHERE id = 1",
                [],
                |row| {
                    Ok(CopilotBillingSync {
                        last_success_at: row.get(0)?,
                        last_error: row.get(1)?,
                        last_error_at: row.get(2)?,
                        detected_sku: row.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(status.unwrap_or_default())
    }

    // ========================================================================
    // OpenCode usage, file state, and limits
    // ========================================================================

    pub fn opencode_insert_or_ignore_turn(
        &self,
        turn: &OpenCodeTurnInsert,
    ) -> Result<bool, AppError> {
        let conn = self.lock();
        let now = chrono::Utc::now().timestamp();
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO opencode_turns (
                dedup_key, source_kind, provider_id, session_id, project_key, project_path, project_label,
                model, created_at, created_at_ms, input_tokens, output_tokens,
                cache_read_tokens, cache_write_tokens, reasoning_tokens,
                cost_usd, priced, pricing_version, source_path, inserted_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            params![
                turn.dedup_key,
                turn.source_kind,
                turn.provider_id,
                turn.session_id,
                turn.project_key,
                turn.project_path,
                turn.project_label,
                turn.model,
                turn.created_at,
                turn.created_at_ms,
                turn.input_tokens,
                turn.output_tokens,
                turn.cache_read_tokens,
                turn.cache_write_tokens,
                turn.reasoning_tokens,
                turn.cost_usd,
                if turn.priced { 1 } else { 0 },
                turn.pricing_version,
                turn.source_path,
                now,
            ],
        )?;
        Ok(inserted > 0)
    }

    pub fn opencode_file_state(&self, path: &str) -> Result<Option<OpenCodeFileState>, AppError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT path, source_kind, size, mtime, wal_size, wal_mtime, last_seq,
                    last_created_ms, state_json, last_scanned_at, parse_errors, missing_since
             FROM opencode_file_state WHERE path = ?1",
            params![path],
            |row| {
                Ok(OpenCodeFileState {
                    path: row.get(0)?,
                    source_kind: row.get(1)?,
                    size: row.get(2)?,
                    mtime: row.get(3)?,
                    wal_size: row.get(4)?,
                    wal_mtime: row.get(5)?,
                    last_seq: row.get(6)?,
                    last_created_ms: row.get(7)?,
                    state_json: row.get(8)?,
                    last_scanned_at: row.get(9)?,
                    parse_errors: row.get(10)?,
                    missing_since: row.get(11)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn opencode_upsert_file_state(&self, state: &OpenCodeFileState) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO opencode_file_state (
                path, source_kind, size, mtime, wal_size, wal_mtime, last_seq,
                last_created_ms, state_json, last_scanned_at, parse_errors, missing_since
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(path) DO UPDATE SET
                source_kind = excluded.source_kind,
                size = excluded.size,
                mtime = excluded.mtime,
                wal_size = excluded.wal_size,
                wal_mtime = excluded.wal_mtime,
                last_seq = excluded.last_seq,
                last_created_ms = excluded.last_created_ms,
                state_json = excluded.state_json,
                last_scanned_at = excluded.last_scanned_at,
                parse_errors = excluded.parse_errors,
                missing_since = excluded.missing_since",
            params![
                state.path,
                state.source_kind,
                state.size,
                state.mtime,
                state.wal_size,
                state.wal_mtime,
                state.last_seq,
                state.last_created_ms,
                state.state_json,
                state.last_scanned_at,
                state.parse_errors,
                state.missing_since,
            ],
        )?;
        Ok(())
    }

    /// Marks missing `opencode_file_state` rows and prunes file-state rows
    /// missing > 7 days. Never deletes `opencode_turns` rows so archived or
    /// pruned source history is retained.
    pub fn opencode_mark_missing_file_states(
        &self,
        seen_paths: &[String],
        now: i64,
    ) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let seen: HashSet<&str> = seen_paths.iter().map(|s| s.as_str()).collect();
        let mut all_paths = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT path FROM opencode_file_state")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for r in rows {
                all_paths.push(r?);
            }
        }
        for path in all_paths {
            if !seen.contains(path.as_str()) {
                tx.execute(
                    "UPDATE opencode_file_state SET missing_since = COALESCE(missing_since, ?1) WHERE path = ?2",
                    params![now, path],
                )?;
            }
        }
        let cutoff = now - 7 * 86_400;
        tx.execute(
            "DELETE FROM opencode_file_state WHERE missing_since IS NOT NULL AND missing_since < ?1",
            params![cutoff],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn opencode_update_sync(
        &self,
        now: i64,
        files_seen: usize,
        files_pending: usize,
        indexing: bool,
        last_error: Option<&str>,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO opencode_sync (id, last_scan_at, last_success_at, last_error, last_error_at, files_seen, files_pending, indexing)
             VALUES (1, ?1, CASE WHEN ?5 IS NULL THEN ?1 ELSE NULL END, ?5, CASE WHEN ?5 IS NOT NULL THEN ?1 ELSE NULL END, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                last_scan_at = excluded.last_scan_at,
                last_success_at = CASE WHEN excluded.last_error IS NULL THEN excluded.last_scan_at ELSE opencode_sync.last_success_at END,
                last_error = excluded.last_error,
                last_error_at = CASE WHEN excluded.last_error IS NOT NULL THEN excluded.last_scan_at ELSE opencode_sync.last_error_at END,
                files_seen = excluded.files_seen,
                files_pending = excluded.files_pending,
                indexing = excluded.indexing",
            params![
                now,
                files_seen as i64,
                files_pending as i64,
                if indexing { 1i64 } else { 0i64 },
                last_error,
            ],
        )?;
        Ok(())
    }

    pub fn opencode_sync_status(&self) -> Result<ClaudeSync, AppError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT last_scan_at, indexing, files_pending FROM opencode_sync WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let parse_errors: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(parse_errors), 0) FROM opencode_file_state",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        Ok(match row {
            Some((last_scan_at, indexing, files_pending)) => ClaudeSync {
                last_scan_at,
                indexing,
                files_pending,
                parse_errors,
            },
            None => ClaudeSync {
                parse_errors,
                ..Default::default()
            },
        })
    }

    pub fn opencode_today(&self, now: i64) -> Result<OpenCodeUsageTotals, AppError> {
        let local_date = chrono::DateTime::from_timestamp(now, 0)
            .map(|dt| dt.with_timezone(&Local).date_naive())
            .unwrap_or_else(|| Local::now().date_naive());
        let since = local_midnight(local_date);
        let until = local_midnight(local_date + chrono::Duration::days(1));
        let conn = self.lock();
        query_opencode_totals(&conn, since, until)
    }

    pub fn opencode_usage_range(
        &self,
        since: i64,
        until: i64,
        bucket: &str,
    ) -> Result<OpenCodeUsageRange, AppError> {
        let conn = self.lock();
        let totals = query_opencode_totals(&conn, since, until)?;
        let buckets = usage_range_buckets(&conn, "opencode_turns", since, until, bucket)?;
        Ok(OpenCodeUsageRange {
            since,
            until,
            bucket: bucket.to_string(),
            totals,
            buckets,
        })
    }

    pub fn opencode_details(
        &self,
        since: i64,
        until: i64,
        tab: &str,
    ) -> Result<OpenCodeDetails, AppError> {
        let conn = self.lock();
        let totals = query_opencode_totals(&conn, since, until)?;

        let sql = provider_details_sql("opencode_turns", tab);
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![since, until], |row| {
                let cache_read: i64 = row.get(6)?;
                let processed_input: i64 = row.get(7)?;
                Ok(OpenCodeDetailRow {
                    key: row.get(0)?,
                    label: row.get(1)?,
                    sublabel: row.get(2)?,
                    source_kind: row.get(3)?,
                    total_tokens: row.get(4)?,
                    reasoning_tokens: row.get(5)?,
                    cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                    api_value_usd: row.get(8)?,
                    turns: row.get(9)?,
                    sessions: row.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(OpenCodeDetails {
            rows,
            session_count: totals.sessions,
            turns: totals.turns,
            tab: tab.to_string(),
            since,
            until,
        })
    }

    pub fn opencode_write_details_csv(
        &self,
        since: i64,
        until: i64,
        tab: &str,
        writer: &mut dyn Write,
    ) -> Result<i64, AppError> {
        let details = self.opencode_details(since, until, tab)?;
        let mut csv = csv::Writer::from_writer(writer);
        csv.write_record([
            "tab",
            "label",
            "sublabel",
            "source_kinds",
            "total_tokens",
            "reasoning_tokens",
            "cache_hit_rate",
            "api_value_usd",
            "turns",
            "sessions",
        ])?;
        for row in &details.rows {
            csv.write_record([
                tab.to_string(),
                row.label.clone(),
                row.sublabel.clone().unwrap_or_default(),
                row.source_kind.clone().unwrap_or_default(),
                row.total_tokens.to_string(),
                row.reasoning_tokens.to_string(),
                format!("{:.4}", row.cache_hit_rate),
                format!("{:.6}", row.api_value_usd),
                row.turns.to_string(),
                row.sessions.to_string(),
            ])?;
        }
        csv.flush()?;
        Ok(details.rows.len() as i64)
    }

    pub fn opencode_latest_limits(&self) -> Result<OpenCodeLimitsStored, AppError> {
        let conn = self.lock();
        let windows = query_opencode_limit_windows(&conn, |row| {
            Ok(OpenCodeLimitWindowStored {
                window_id: row.get(0)?,
                window_kind: row.get(1)?,
                label: row.get(2)?,
                sort_order: row.get(3)?,
                window_secs: row.get(4)?,
                used_percent: row.get(5)?,
                resets_at: row.get(6)?,
                reset_description: row.get(7)?,
                show_meter: row.get::<_, i64>(8)? != 0,
                source: row.get(9)?,
                status: row.get(10)?,
                sampled_at: row.get(11)?,
            })
        })?;

        let state_row = conn
            .query_row(
                "SELECT has_go_plan, plan_label, account_email, org_id, org_name,
                        credential_source, last_success_at, last_error, last_error_at
                 FROM opencode_limits_state WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)? != 0,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<i64>>(8)?,
                    ))
                },
            )
            .optional()?;
        let (
            has_go_plan,
            plan_label,
            account_email,
            org_id,
            org_name,
            credential_source,
            last_success_at,
            last_error,
            last_error_at,
        ) = state_row.unwrap_or((false, None, None, None, None, None, None, None, None));

        Ok(OpenCodeLimitsStored {
            windows,
            has_go_plan,
            plan_label,
            account_email,
            org_id,
            org_name,
            credential_source,
            last_success_at,
            last_error,
            last_error_at,
        })
    }

    pub fn opencode_replace_limit_windows(
        &self,
        windows: &[OpenCodeLimitWindowStored],
    ) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM opencode_limit_windows", [])?;
        for window in windows {
            tx.execute(
                "INSERT INTO opencode_limit_windows (
                    window_id, window_kind, label, sort_order, window_secs,
                    used_percent, resets_at, reset_description, show_meter,
                    source, status, sampled_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    window.window_id,
                    window.window_kind,
                    window.label,
                    window.sort_order,
                    window.window_secs,
                    window.used_percent,
                    window.resets_at,
                    window.reset_description,
                    if window.show_meter { 1 } else { 0 },
                    window.source,
                    window.status,
                    window.sampled_at,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn opencode_insert_limit_sample(
        &self,
        sample: &OpenCodeLimitWindowStored,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO opencode_limits_samples (
                window_id, window_kind, window_secs, used_percent, resets_at, source, status, sampled_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                sample.window_id,
                sample.window_kind,
                sample.window_secs,
                sample.used_percent,
                sample.resets_at,
                sample.source,
                sample.status,
                sample.sampled_at,
            ],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn opencode_record_limits_success(
        &self,
        has_go_plan: bool,
        plan_label: Option<&str>,
        account_email: Option<&str>,
        org_id: Option<&str>,
        org_name: Option<&str>,
        credential_source: &str,
        now: i64,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO opencode_limits_state (
                id, has_go_plan, plan_label, account_email, org_id, org_name,
                credential_source, last_success_at, last_error, last_error_at
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET
                has_go_plan = excluded.has_go_plan,
                plan_label = excluded.plan_label,
                account_email = COALESCE(excluded.account_email, opencode_limits_state.account_email),
                org_id = COALESCE(excluded.org_id, opencode_limits_state.org_id),
                org_name = COALESCE(excluded.org_name, opencode_limits_state.org_name),
                credential_source = excluded.credential_source,
                last_success_at = excluded.last_success_at,
                last_error = NULL,
                last_error_at = NULL",
            params![
                if has_go_plan { 1 } else { 0 },
                plan_label,
                account_email,
                org_id,
                org_name,
                credential_source,
                now
            ],
        )?;
        Ok(())
    }

    pub fn opencode_record_limits_error(&self, message: &str, now: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO opencode_limits_state (id, last_error, last_error_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, now],
        )?;
        Ok(())
    }

    // ==========================================================================
    // OpenCode billing (Zen pay-as-you-go credit balance)
    // ==========================================================================

    pub fn opencode_insert_credit_balance(
        &self,
        sample: &OpenCodeCreditBalanceInsert,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO opencode_credit_balances (
                is_available, source, billing_mode, mode, org_id, org_name,
                currency, balance_usd, credit_limit_usd, available_usd, sample_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                if sample.is_available { 1 } else { 0 },
                sample.source,
                sample.billing_mode,
                sample.mode,
                sample.org_id,
                sample.org_name,
                sample.currency,
                sample.balance_usd,
                sample.credit_limit_usd,
                sample.available_usd,
                sample.sample_at,
            ],
        )?;
        Ok(())
    }

    pub fn opencode_latest_credit_balance(
        &self,
    ) -> Result<Option<OpenCodeCreditBalanceRow>, AppError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT is_available, source, billing_mode, mode, org_id, org_name,
                        currency, balance_usd, credit_limit_usd, available_usd, sample_at
                 FROM opencode_credit_balances
                 ORDER BY sample_at DESC, id DESC
                 LIMIT 1",
                [],
                map_opencode_credit_balance_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Highest Zen balance since the most recent top-up, detected from
    /// balance jumps between samples (Zen has no `topped_up_balance` column).
    /// `None` when the balance is zero or unknown.
    pub fn opencode_last_topup_peak(
        &self,
        current_balance_str: &str,
    ) -> Result<Option<String>, AppError> {
        let conn = self.lock();
        Ok(compute_opencode_last_topup_peak(
            &conn,
            current_balance_str,
        )?)
    }

    /// Returns credit-balance samples for the shared `BalanceChart` in the
    /// interval `[since, until)`, oldest first. Mirrors
    /// [`Db::copilot_credit_balance_history`] so the frontend chart component
    /// can render either provider unchanged.
    pub fn opencode_credit_balance_history(
        &self,
        since: i64,
        until: i64,
    ) -> Result<Vec<BalanceSnapshot>, AppError> {
        let conn = self.lock();
        let (since, until) = if since <= until {
            (since, until)
        } else {
            (until, since)
        };
        let mut stmt = conn.prepare(
            "SELECT is_available, balance_usd, currency, sample_at
             FROM opencode_credit_balances
             WHERE sample_at >= ?1 AND sample_at < ?2
             ORDER BY sample_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![since, until], |row| {
            let balance: String = row.get(1)?;
            Ok(BalanceSnapshot {
                is_available: row.get::<_, i64>(0)? != 0,
                // Zen has no monthly pool semantics: the sampled balance is
                // both the current and the peak value for the sample.
                total_balance: balance.clone(),
                currency: row.get(2)?,
                granted_balance: None,
                topped_up_balance: None,
                peak_balance: Some(balance),
                created_at: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn opencode_record_billing_success(&self, now: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO opencode_billing_sync (id, last_success_at, last_error, last_error_at)
             VALUES (1, ?1, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET
                last_success_at = excluded.last_success_at,
                last_error = NULL,
                last_error_at = NULL",
            params![now],
        )?;
        Ok(())
    }

    pub fn opencode_record_billing_error(&self, message: &str, now: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO opencode_billing_sync (id, last_error, last_error_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, now],
        )?;
        Ok(())
    }

    pub fn opencode_billing_sync_status(&self) -> Result<OpenCodeBillingSync, AppError> {
        let conn = self.lock();
        let status = conn
            .query_row(
                "SELECT last_success_at, last_error, last_error_at
                 FROM opencode_billing_sync
                 WHERE id = 1",
                [],
                |row| {
                    Ok(OpenCodeBillingSync {
                        last_success_at: row.get(0)?,
                        last_error: row.get(1)?,
                        last_error_at: row.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(status.unwrap_or_default())
    }

    // ==========================================================================
    // OpenRouter (pay-as-you-go credits, key limits, and spend)
    // ==========================================================================

    pub fn insert_openrouter_balance(&self, snapshot: &OpenRouterSnapshot) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO openrouter_balances (
                is_available, currency, key_type, plan_label, has_credits_access,
                remaining_credits_usd, total_credits_usd, total_usage_usd,
                key_limit_usd, key_limit_used_usd, key_limit_remaining_usd,
                key_limit_reset, include_byok_in_limit,
                usage_daily_usd, usage_weekly_usd, usage_monthly_usd, usage_all_time_usd,
                byok_usage_daily_usd, byok_usage_weekly_usd, byok_usage_monthly_usd,
                byok_usage_all_time_usd, sample_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
            params![
                if snapshot.is_available { 1 } else { 0 },
                snapshot.currency,
                snapshot.key_type,
                snapshot.plan_label,
                if snapshot.has_credits_access { 1 } else { 0 },
                snapshot.remaining_credits_usd,
                snapshot.total_credits_usd,
                snapshot.total_usage_usd,
                snapshot.key_limit_usd,
                snapshot.key_limit_used_usd,
                snapshot.key_limit_remaining_usd,
                snapshot.key_limit_reset,
                snapshot.include_byok_in_limit.map(|included| if included { 1 } else { 0 }),
                snapshot.usage_daily_usd,
                snapshot.usage_weekly_usd,
                snapshot.usage_monthly_usd,
                snapshot.usage_all_time_usd,
                snapshot.byok_usage_daily_usd,
                snapshot.byok_usage_weekly_usd,
                snapshot.byok_usage_monthly_usd,
                snapshot.byok_usage_all_time_usd,
                snapshot.sampled_at,
            ],
        )?;
        Ok(())
    }

    pub fn latest_openrouter_balance(&self) -> Result<Option<OpenRouterSnapshot>, AppError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT is_available, currency, key_type, plan_label, has_credits_access,
                        remaining_credits_usd, total_credits_usd, total_usage_usd,
                        key_limit_usd, key_limit_used_usd, key_limit_remaining_usd,
                        key_limit_reset, include_byok_in_limit,
                        usage_daily_usd, usage_weekly_usd, usage_monthly_usd, usage_all_time_usd,
                        byok_usage_daily_usd, byok_usage_weekly_usd, byok_usage_monthly_usd,
                        byok_usage_all_time_usd, sample_at
                 FROM openrouter_balances
                 ORDER BY sample_at DESC, id DESC
                 LIMIT 1",
                [],
                map_openrouter_balance_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Returns OpenRouter balance samples for the shared `BalanceChart` in
    /// the interval `[since, until)`, oldest first. Mirrors
    /// [`Db::opencode_credit_balance_history`]: `total_balance` carries the
    /// mode-appropriate value (remaining credits → key-limit remaining →
    /// monthly spend → all-time spend) so the chart renders every key type.
    pub fn openrouter_balance_history(
        &self,
        since: i64,
        until: i64,
    ) -> Result<Vec<BalanceSnapshot>, AppError> {
        let conn = self.lock();
        let (since, until) = if since <= until {
            (since, until)
        } else {
            (until, since)
        };
        let mut stmt = conn.prepare(
            "SELECT is_available, currency, remaining_credits_usd, key_limit_remaining_usd,
                    usage_monthly_usd, usage_all_time_usd, sample_at
             FROM openrouter_balances
             WHERE sample_at >= ?1 AND sample_at < ?2
             ORDER BY sample_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![since, until], |row| {
            let currency: String = row.get(1)?;
            // Mode-appropriate trend value: remaining credits (Management
            // keys) → key-limit remaining → monthly spend → all-time spend.
            let total = row
                .get::<_, Option<f64>>(2)?
                .or(row.get::<_, Option<f64>>(3)?)
                .or(row.get::<_, Option<f64>>(4)?)
                .or(row.get::<_, Option<f64>>(5)?);
            let total_balance = match total {
                Some(value) => format!("{value:.4}"),
                None => "0".to_string(),
            };
            Ok(BalanceSnapshot {
                is_available: row.get::<_, i64>(0)? != 0,
                total_balance,
                currency,
                granted_balance: None,
                topped_up_balance: None,
                peak_balance: None,
                created_at: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn record_openrouter_success(&self, at: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO openrouter_sync (id, last_success_at, last_error, last_error_at)
             VALUES (1, ?1, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET
                last_success_at = excluded.last_success_at,
                last_error = NULL,
                last_error_at = NULL",
            params![at],
        )?;
        Ok(())
    }

    pub fn record_openrouter_error(&self, message: &str, at: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO openrouter_sync (id, last_error, last_error_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, at],
        )?;
        Ok(())
    }

    pub fn openrouter_sync_status(&self) -> Result<OpenRouterSyncStatus, AppError> {
        let conn = self.lock();
        let status = conn
            .query_row(
                "SELECT last_success_at, last_error, last_error_at
                 FROM openrouter_sync
                 WHERE id = 1",
                [],
                |row| {
                    Ok(OpenRouterSyncStatus {
                        last_success_at: row.get(0)?,
                        last_error: row.get(1)?,
                        last_error_at: row.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(status.unwrap_or_default())
    }

    // ==========================================================================
    // Mistral (Vibe local sessions, quota windows, API/Admin/Cookie billing)
    // ==========================================================================

    /// Upserts one Vibe session row. Vibe writes cumulative counters that grow
    /// in place, so re-indexing a live session updates the existing row keyed
    /// by `dedup_key` (`mistral:session:<session_id>`) instead of duplicating
    /// tokens. `inserted_at` keeps the original insert time.
    pub fn mistral_upsert_turn(&self, turn: &MistralTurnInsert) -> Result<(), AppError> {
        let conn = self.lock();
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT INTO mistral_turns (
                dedup_key, source_kind, session_id, session_title, project_key, project_path, project_label,
                model, created_at, updated_at, input_tokens, output_tokens,
                cache_read_tokens, cache_write_tokens, cost_usd, priced, pricing_version, source_path, inserted_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
             ON CONFLICT(dedup_key) DO UPDATE SET
                source_kind = excluded.source_kind,
                session_title = excluded.session_title,
                project_key = excluded.project_key,
                project_path = excluded.project_path,
                project_label = excluded.project_label,
                model = excluded.model,
                created_at = excluded.created_at,
                updated_at = excluded.updated_at,
                input_tokens = excluded.input_tokens,
                output_tokens = excluded.output_tokens,
                cache_read_tokens = excluded.cache_read_tokens,
                cache_write_tokens = excluded.cache_write_tokens,
                cost_usd = excluded.cost_usd,
                priced = excluded.priced,
                pricing_version = excluded.pricing_version,
                source_path = excluded.source_path",
            params![
                turn.dedup_key,
                turn.source_kind,
                turn.session_id,
                turn.session_title,
                turn.project_key,
                turn.project_path,
                turn.project_label,
                turn.model,
                turn.created_at,
                turn.updated_at,
                turn.input_tokens,
                turn.output_tokens,
                turn.cache_read_tokens,
                turn.cache_write_tokens,
                turn.cost_usd,
                if turn.priced { 1 } else { 0 },
                turn.pricing_version,
                turn.source_path,
                now,
            ],
        )?;
        Ok(())
    }

    pub fn mistral_file_state(&self, path: &str) -> Result<Option<MistralFileState>, AppError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT path, source_kind, size, mtime, last_scanned_at, parse_errors, missing_since
             FROM mistral_file_state WHERE path = ?1",
            params![path],
            |row| {
                Ok(MistralFileState {
                    path: row.get(0)?,
                    source_kind: row.get(1)?,
                    size: row.get(2)?,
                    mtime: row.get(3)?,
                    last_scanned_at: row.get(4)?,
                    parse_errors: row.get(5)?,
                    missing_since: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn mistral_upsert_file_state(&self, state: &MistralFileState) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO mistral_file_state (
                path, source_kind, size, mtime, last_scanned_at, parse_errors, missing_since
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(path) DO UPDATE SET
                source_kind = excluded.source_kind,
                size = excluded.size,
                mtime = excluded.mtime,
                last_scanned_at = excluded.last_scanned_at,
                parse_errors = excluded.parse_errors,
                missing_since = excluded.missing_since",
            params![
                state.path,
                state.source_kind,
                state.size,
                state.mtime,
                state.last_scanned_at,
                state.parse_errors,
                state.missing_since,
            ],
        )?;
        Ok(())
    }

    /// Marks missing `mistral_file_state` rows and prunes file-state rows
    /// missing > 7 days. Never deletes `mistral_turns` rows so archived or
    /// pruned source history is retained.
    pub fn mistral_mark_missing_file_states(
        &self,
        seen_paths: &[String],
        now: i64,
    ) -> Result<(), AppError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let seen: HashSet<&str> = seen_paths.iter().map(|s| s.as_str()).collect();
        let mut all_paths = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT path FROM mistral_file_state")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for r in rows {
                all_paths.push(r?);
            }
        }
        for path in all_paths {
            if !seen.contains(path.as_str()) {
                tx.execute(
                    "UPDATE mistral_file_state SET missing_since = COALESCE(missing_since, ?1) WHERE path = ?2",
                    params![now, path],
                )?;
            }
        }
        let cutoff = now - 7 * 86_400;
        tx.execute(
            "DELETE FROM mistral_file_state WHERE missing_since IS NOT NULL AND missing_since < ?1",
            params![cutoff],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn mistral_update_sync(
        &self,
        now: i64,
        files_seen: usize,
        files_pending: usize,
        indexing: bool,
        last_error: Option<&str>,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO mistral_sync (id, last_scan_at, last_success_at, last_error, last_error_at, files_seen, files_pending, indexing)
             VALUES (1, ?1, CASE WHEN ?5 IS NULL THEN ?1 ELSE NULL END, ?5, CASE WHEN ?5 IS NOT NULL THEN ?1 ELSE NULL END, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                last_scan_at = excluded.last_scan_at,
                last_success_at = CASE WHEN excluded.last_error IS NULL THEN excluded.last_scan_at ELSE mistral_sync.last_success_at END,
                last_error = excluded.last_error,
                last_error_at = CASE WHEN excluded.last_error IS NOT NULL THEN excluded.last_scan_at ELSE mistral_sync.last_error_at END,
                files_seen = excluded.files_seen,
                files_pending = excluded.files_pending,
                indexing = excluded.indexing",
            params![
                now,
                files_seen as i64,
                files_pending as i64,
                if indexing { 1i64 } else { 0i64 },
                last_error,
            ],
        )?;
        Ok(())
    }

    pub fn mistral_sync_status(&self) -> Result<ClaudeSync, AppError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT last_scan_at, indexing, files_pending FROM mistral_sync WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let parse_errors: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(parse_errors), 0) FROM mistral_file_state",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        Ok(match row {
            Some((last_scan_at, indexing, files_pending)) => ClaudeSync {
                last_scan_at,
                indexing,
                files_pending,
                parse_errors,
            },
            None => ClaudeSync {
                parse_errors,
                ..Default::default()
            },
        })
    }

    /// Upserts one Vibe/API quota window keyed by `window_id`.
    pub fn mistral_upsert_limit_window(
        &self,
        window: &MistralLimitWindowStored,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO mistral_limit_windows (
                window_id, window_kind, scope, label, sort_order, window_secs,
                used_percent, used_amount, limit_amount, currency, counts_for,
                resets_at, reset_description, show_meter, source, status, sampled_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT(window_id) DO UPDATE SET
                window_kind = excluded.window_kind,
                scope = excluded.scope,
                label = excluded.label,
                sort_order = excluded.sort_order,
                window_secs = excluded.window_secs,
                used_percent = excluded.used_percent,
                used_amount = excluded.used_amount,
                limit_amount = excluded.limit_amount,
                currency = excluded.currency,
                counts_for = excluded.counts_for,
                resets_at = excluded.resets_at,
                reset_description = excluded.reset_description,
                show_meter = excluded.show_meter,
                source = excluded.source,
                status = excluded.status,
                sampled_at = excluded.sampled_at",
            params![
                window.window_id,
                window.window_kind,
                window.scope,
                window.label,
                window.sort_order,
                window.window_secs,
                window.used_percent,
                window.used_amount,
                window.limit_amount,
                window.currency,
                window.counts_for,
                window.resets_at,
                window.reset_description,
                if window.show_meter { 1 } else { 0 },
                window.source,
                window.status,
                window.sampled_at,
            ],
        )?;
        Ok(())
    }

    pub fn mistral_clear_limit_windows(&self) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute("DELETE FROM mistral_limit_windows", [])?;
        Ok(())
    }

    pub fn mistral_insert_limit_sample(
        &self,
        sample: &MistralLimitWindowStored,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO mistral_limits_samples (
                window_id, window_kind, window_secs, used_percent, resets_at, source, status, sampled_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                sample.window_id,
                sample.window_kind,
                sample.window_secs,
                sample.used_percent,
                sample.resets_at,
                sample.source,
                sample.status,
                sample.sampled_at,
            ],
        )?;
        Ok(())
    }

    /// Reads the stored Vibe/API quota windows plus the single limits-state
    /// row. Older samples are pruned by [`Db::run_maintenance`] (90 days).
    pub fn mistral_latest_limits(&self) -> Result<MistralLimitsStored, AppError> {
        let conn = self.lock();
        let windows = query_mistral_limit_windows(&conn, |row| {
            Ok(MistralLimitWindowStored {
                window_id: row.get(0)?,
                window_kind: row.get(1)?,
                scope: row.get(2)?,
                label: row.get(3)?,
                sort_order: row.get(4)?,
                window_secs: row.get(5)?,
                used_percent: row.get(6)?,
                used_amount: row.get(7)?,
                limit_amount: row.get(8)?,
                currency: row.get(9)?,
                counts_for: row.get(10)?,
                resets_at: row.get(11)?,
                reset_description: row.get(12)?,
                show_meter: row.get::<_, i64>(13)? != 0,
                source: row.get(14)?,
                status: row.get(15)?,
                sampled_at: row.get(16)?,
            })
        })?;

        let state_row = conn
            .query_row(
                "SELECT plan_name, enterprise, payg_enabled, vibe_payg_enabled,
                        account_email, org_id, org_name, workspace_name,
                        api_blocked_reason, api_blocked_message,
                        vibe_blocked_reason, vibe_blocked_message,
                        credential_source, last_success_at, last_error, last_error_at
                 FROM mistral_limits_state WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, i64>(2)? != 0,
                        row.get::<_, i64>(3)? != 0,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, Option<String>>(9)?,
                        row.get::<_, Option<String>>(10)?,
                        row.get::<_, Option<String>>(11)?,
                        row.get::<_, Option<String>>(12)?,
                        row.get::<_, Option<i64>>(13)?,
                        row.get::<_, Option<String>>(14)?,
                        row.get::<_, Option<i64>>(15)?,
                    ))
                },
            )
            .optional()?;

        Ok(match state_row {
            Some((
                plan_name,
                enterprise,
                payg_enabled,
                vibe_payg_enabled,
                account_email,
                org_id,
                org_name,
                workspace_name,
                api_blocked_reason,
                api_blocked_message,
                vibe_blocked_reason,
                vibe_blocked_message,
                credential_source,
                last_success_at,
                last_error,
                last_error_at,
            )) => MistralLimitsStored {
                windows,
                state: MistralLimitsState {
                    plan_name,
                    enterprise,
                    payg_enabled,
                    vibe_payg_enabled,
                    account_email,
                    org_id,
                    org_name,
                    workspace_name,
                    api_blocked_reason,
                    api_blocked_message,
                    vibe_blocked_reason,
                    vibe_blocked_message,
                    credential_source,
                },
                last_success_at,
                last_error,
                last_error_at,
            },
            None => MistralLimitsStored {
                windows,
                ..Default::default()
            },
        })
    }

    pub fn mistral_record_limits_success(
        &self,
        state: &MistralLimitsState,
        now: i64,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO mistral_limits_state (
                id, plan_name, enterprise, payg_enabled, vibe_payg_enabled,
                account_email, org_id, org_name, workspace_name,
                api_blocked_reason, api_blocked_message,
                vibe_blocked_reason, vibe_blocked_message,
                credential_source, last_success_at, last_error, last_error_at
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET
                plan_name = excluded.plan_name,
                enterprise = excluded.enterprise,
                payg_enabled = excluded.payg_enabled,
                vibe_payg_enabled = excluded.vibe_payg_enabled,
                account_email = COALESCE(excluded.account_email, mistral_limits_state.account_email),
                org_id = COALESCE(excluded.org_id, mistral_limits_state.org_id),
                org_name = COALESCE(excluded.org_name, mistral_limits_state.org_name),
                workspace_name = COALESCE(excluded.workspace_name, mistral_limits_state.workspace_name),
                api_blocked_reason = excluded.api_blocked_reason,
                api_blocked_message = excluded.api_blocked_message,
                vibe_blocked_reason = excluded.vibe_blocked_reason,
                vibe_blocked_message = excluded.vibe_blocked_message,
                credential_source = excluded.credential_source,
                last_success_at = excluded.last_success_at,
                last_error = NULL,
                last_error_at = NULL",
            params![
                state.plan_name,
                if state.enterprise { 1 } else { 0 },
                if state.payg_enabled { 1 } else { 0 },
                if state.vibe_payg_enabled { 1 } else { 0 },
                state.account_email,
                state.org_id,
                state.org_name,
                state.workspace_name,
                state.api_blocked_reason,
                state.api_blocked_message,
                state.vibe_blocked_reason,
                state.vibe_blocked_message,
                state.credential_source,
                now,
            ],
        )?;
        Ok(())
    }

    pub fn mistral_record_limits_error(&self, message: &str, now: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO mistral_limits_state (id, last_error, last_error_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, now],
        )?;
        Ok(())
    }

    pub fn insert_mistral_balance(
        &self,
        snapshot: &MistralBalanceSnapshot,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO mistral_balances (
                is_available, currency, plan_name, enterprise, payg_enabled, vibe_payg_enabled,
                has_standard_access, has_admin_access, has_cookie_access,
                api_budget_initial, api_budget_used, api_budget_remaining,
                api_budget_used_pct, api_budget_resets_at,
                vibe_budget_initial, vibe_budget_used, vibe_budget_remaining,
                vibe_budget_used_pct, vibe_budget_resets_at,
                wallet_credits_remaining, wallet_currency,
                admin_cap_limit, admin_cap_used, admin_cap_no_limit, admin_cap_reached,
                admin_cap_currency, admin_payment_failure, admin_rps,
                admin_rate_limits_json, admin_seat_summary_json,
                spending_limits_json,
                api_blocked_reason, api_blocked_message, vibe_blocked_reason, vibe_blocked_message,
                sample_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36)",
            params![
                if snapshot.is_available { 1 } else { 0 },
                snapshot.currency,
                snapshot.plan_name,
                if snapshot.enterprise { 1 } else { 0 },
                if snapshot.payg_enabled { 1 } else { 0 },
                if snapshot.vibe_payg_enabled { 1 } else { 0 },
                if snapshot.has_standard_access { 1 } else { 0 },
                if snapshot.has_admin_access { 1 } else { 0 },
                if snapshot.has_cookie_access { 1 } else { 0 },
                snapshot.api_budget_initial,
                snapshot.api_budget_used,
                snapshot.api_budget_remaining,
                snapshot.api_budget_used_pct,
                snapshot.api_budget_resets_at,
                snapshot.vibe_budget_initial,
                snapshot.vibe_budget_used,
                snapshot.vibe_budget_remaining,
                snapshot.vibe_budget_used_pct,
                snapshot.vibe_budget_resets_at,
                snapshot.wallet_credits_remaining,
                snapshot.wallet_currency,
                snapshot.admin_cap_limit,
                snapshot.admin_cap_used,
                snapshot.admin_cap_no_limit.map(|no_limit| if no_limit { 1 } else { 0 }),
                snapshot.admin_cap_reached.map(|reached| if reached { 1 } else { 0 }),
                snapshot.admin_cap_currency,
                snapshot.admin_payment_failure.map(|failed| if failed { 1 } else { 0 }),
                snapshot.admin_rps,
                snapshot.admin_rate_limits_json,
                snapshot.admin_seat_summary_json,
                snapshot.spending_limits_json,
                snapshot.api_blocked_reason,
                snapshot.api_blocked_message,
                snapshot.vibe_blocked_reason,
                snapshot.vibe_blocked_message,
                snapshot.sample_at,
            ],
        )?;
        Ok(())
    }

    pub fn latest_mistral_balance(&self) -> Result<Option<MistralBalanceSnapshot>, AppError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT is_available, currency, plan_name, enterprise, payg_enabled, vibe_payg_enabled,
                        has_standard_access, has_admin_access, has_cookie_access,
                        api_budget_initial, api_budget_used, api_budget_remaining,
                        api_budget_used_pct, api_budget_resets_at,
                        vibe_budget_initial, vibe_budget_used, vibe_budget_remaining,
                        vibe_budget_used_pct, vibe_budget_resets_at,
                        wallet_credits_remaining, wallet_currency,
                        admin_cap_limit, admin_cap_used, admin_cap_no_limit, admin_cap_reached,
                        admin_cap_currency, admin_payment_failure, admin_rps,
                        admin_rate_limits_json, admin_seat_summary_json,
                        spending_limits_json,
                        api_blocked_reason, api_blocked_message, vibe_blocked_reason, vibe_blocked_message,
                        sample_at
                 FROM mistral_balances
                 ORDER BY sample_at DESC, id DESC
                 LIMIT 1",
                [],
                map_mistral_balance_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Returns Mistral balance samples for the shared `BalanceChart` in the
    /// interval `[since, until)`, oldest first. Mirrors
    /// [`Db::openrouter_balance_history`]: `total_balance` carries the
    /// priority-appropriate REMAINING value (included API budget when its
    /// pool is positive → Vibe budget → wallet credits → Admin cap remaining,
    /// falling back to Admin spend when no cap is set) so the trend declines
    /// with usage like every other provider's balance chart.
    pub fn mistral_balance_history(
        &self,
        since: i64,
        until: i64,
    ) -> Result<Vec<BalanceSnapshot>, AppError> {
        let conn = self.lock();
        let (since, until) = if since <= until {
            (since, until)
        } else {
            (until, since)
        };
        let mut stmt = conn.prepare(
            "SELECT is_available, currency, api_budget_initial,
                    api_budget_remaining, vibe_budget_remaining,
                    wallet_credits_remaining, admin_cap_limit,
                    admin_cap_used, sample_at
             FROM mistral_balances
             WHERE sample_at >= ?1 AND sample_at < ?2
             ORDER BY sample_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![since, until], |row| {
            let currency: String = row.get(1)?;
            // Remaining-pool priority: included API budget (only when its
            // pool is positive — a $0 Free-plan API budget must not outrank
            // the Vibe budget) → Vibe budget → wallet credits → Admin cap
            // remaining (spend when no cap).
            let api_remaining = match (row.get::<_, Option<f64>>(2)?, row.get::<_, Option<f64>>(3)?)
            {
                (Some(initial), Some(remaining)) if initial > 0.0 => Some(remaining),
                _ => None,
            };
            let admin_remaining =
                match (row.get::<_, Option<f64>>(6)?, row.get::<_, Option<f64>>(7)?) {
                    (Some(limit), used) => Some((limit - used.unwrap_or(0.0)).max(0.0)),
                    (None, used) => used,
                };
            let total = api_remaining
                .or(row.get::<_, Option<f64>>(4)?)
                .or(row.get::<_, Option<f64>>(5)?)
                .or(admin_remaining);
            let total_balance = match total {
                Some(value) => format!("{value:.4}"),
                None => "0".to_string(),
            };
            Ok(BalanceSnapshot {
                is_available: row.get::<_, i64>(0)? != 0,
                total_balance,
                currency,
                granted_balance: None,
                topped_up_balance: None,
                peak_balance: None,
                created_at: row.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn mistral_record_billing_success(&self, now: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO mistral_billing_sync (id, last_success_at, last_error, last_error_at)
             VALUES (1, ?1, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET
                last_success_at = excluded.last_success_at,
                last_error = NULL,
                last_error_at = NULL",
            params![now],
        )?;
        Ok(())
    }

    pub fn mistral_record_billing_error(&self, message: &str, now: i64) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO mistral_billing_sync (id, last_error, last_error_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                last_error = excluded.last_error,
                last_error_at = excluded.last_error_at",
            params![message, now],
        )?;
        Ok(())
    }

    /// Mistral Vibe session aggregations (one row per session in `mistral_turns`).
    pub fn mistral_today(&self, now: i64) -> Result<MistralUsageTotals, AppError> {
        let local_date = chrono::DateTime::from_timestamp(now, 0)
            .map(|dt| dt.with_timezone(&Local).date_naive())
            .unwrap_or_else(|| Local::now().date_naive());
        let since = local_midnight(local_date);
        let until = local_midnight(local_date + chrono::Duration::days(1));
        let conn = self.lock();
        query_mistral_totals(&conn, since, until)
    }

    pub fn mistral_model_usage(&self, since: i64, until: i64) -> Result<Vec<ModelUsage>, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT model,
                    COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(MAX(input_tokens + cache_read_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0),
                    COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0),
                    COUNT(*),
                    COALESCE(SUM(input_tokens + cache_read_tokens), 0)
             FROM mistral_turns
             WHERE created_at >= ?1 AND created_at < ?2
             GROUP BY model
             ORDER BY COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0) DESC",
        )?;
        let rows = stmt
            .query_map(params![since, until], |row| {
                let model: String = row.get(0)?;
                let new_input: i64 = row.get(1)?;
                let output: i64 = row.get(2)?;
                let context_tokens: i64 = row.get(3)?;
                let cached: i64 = row.get(4)?;
                let total: i64 = row.get(5)?;
                let requests: i64 = row.get(6)?;
                let processed: i64 = row.get(7)?;
                Ok(ModelUsage {
                    engine: "mistral".to_string(),
                    cache_hit_rate: cache_hit_rate(cached, processed),
                    model,
                    new_input_tokens: new_input,
                    output_tokens: output,
                    context_tokens,
                    cached_input_tokens: cached,
                    total_tokens: total,
                    requests,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn mistral_daily_usage(&self, since: i64, until: i64) -> Result<Vec<DailyUsage>, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT date(created_at, 'unixepoch', 'localtime') AS day,
                    COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(MAX(input_tokens + cache_read_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0),
                    COALESCE(SUM(input_tokens + cache_read_tokens), 0),
                    COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0),
                    COUNT(*),
                    COALESCE(SUM(cache_read_tokens), 0)
             FROM mistral_turns
             WHERE created_at >= ?1 AND created_at < ?2
             GROUP BY day
             ORDER BY day ASC",
        )?;
        let rows = stmt
            .query_map(params![since, until], |row| {
                let date: String = row.get(0)?;
                let new_input: i64 = row.get(1)?;
                let output: i64 = row.get(2)?;
                let context_tokens: i64 = row.get(3)?;
                let cached: i64 = row.get(4)?;
                let processed: i64 = row.get(5)?;
                let total: i64 = row.get(6)?;
                let requests: i64 = row.get(7)?;
                let cached_processed: i64 = row.get(8)?;
                Ok(DailyUsage {
                    date,
                    new_input_tokens: new_input,
                    output_tokens: output,
                    context_tokens,
                    cached_input_tokens: cached,
                    context_processed_tokens: processed,
                    cached_processed_tokens: cached_processed,
                    total_tokens: total,
                    requests,
                    cache_hit_rate: cache_hit_rate(cached_processed, processed),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Stored cumulative counters for a session, used to compute the hourly
    /// delta on each parser scan.
    pub fn mistral_turn_counters(
        &self,
        dedup_key: &str,
    ) -> Result<Option<(i64, i64, i64, i64)>, AppError> {
        let conn = self.lock();
        let row = conn.query_row(
            "SELECT input_tokens, output_tokens, cache_read_tokens, cache_write_tokens
             FROM mistral_turns WHERE dedup_key = ?1",
            params![dedup_key],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        );
        match row {
            Ok(value) => Ok(Some(value)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Accumulates one parser-observed token delta into its hour bucket.
    pub fn mistral_record_hourly_delta(
        &self,
        session_id: &str,
        hour: i64,
        input_tokens: i64,
        output_tokens: i64,
        cache_read_tokens: i64,
        cache_write_tokens: i64,
    ) -> Result<(), AppError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO mistral_hourly_usage (
                session_id, hour, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(session_id, hour) DO UPDATE SET
                input_tokens = input_tokens + excluded.input_tokens,
                output_tokens = output_tokens + excluded.output_tokens,
                cache_read_tokens = cache_read_tokens + excluded.cache_read_tokens,
                cache_write_tokens = cache_write_tokens + excluded.cache_write_tokens",
            params![
                session_id,
                hour,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens
            ],
        )?;
        Ok(())
    }

    /// Zero-filled hour/day token buckets for the Mistral usage card chart,
    /// sourced from the hourly delta table so resumed sessions spread their
    /// growth across the hours it actually happened.
    pub fn mistral_usage_range(
        &self,
        since: i64,
        until: i64,
        bucket: &str,
    ) -> Result<MistralUsageRange, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT hour,
                    input_tokens + output_tokens + cache_read_tokens + cache_write_tokens
             FROM mistral_hourly_usage
             WHERE hour >= ?1 AND hour < ?2
             ORDER BY hour ASC",
        )?;
        let pairs: Vec<(i64, i64)> = stmt
            .query_map(params![since, until], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MistralUsageRange {
            since,
            until,
            bucket: bucket.to_string(),
            buckets: usage_bucket_pairs(since, until, bucket, &pairs),
        })
    }

    pub fn mistral_recent_sessions(
        &self,
        limit: i64,
    ) -> Result<Vec<MistralRecentSession>, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT session_id, session_title, model, project_label,
                    input_tokens + output_tokens + cache_read_tokens + cache_write_tokens,
                    cost_usd, updated_at
             FROM mistral_turns
             ORDER BY updated_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit], |row| {
                Ok(MistralRecentSession {
                    session_id: row.get(0)?,
                    title: row.get(1)?,
                    model: row.get(2)?,
                    project_label: row.get(3)?,
                    total_tokens: row.get(4)?,
                    cost_usd: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Sessions in the selected range, newest first, for details exports.
    pub fn mistral_sessions_for_range(
        &self,
        since: i64,
        until: i64,
    ) -> Result<Vec<MistralRecentSession>, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT session_id, session_title, model, project_label,
                    input_tokens + output_tokens + cache_read_tokens + cache_write_tokens,
                    cost_usd, updated_at
             FROM mistral_turns
             WHERE created_at >= ?1 AND created_at < ?2
             ORDER BY updated_at DESC",
        )?;
        let rows = stmt
            .query_map(params![since, until], |row| {
                Ok(MistralRecentSession {
                    session_id: row.get(0)?,
                    title: row.get(1)?,
                    model: row.get(2)?,
                    project_label: row.get(3)?,
                    total_tokens: row.get(4)?,
                    cost_usd: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn mistral_projects(
        &self,
        since: i64,
        until: i64,
    ) -> Result<Vec<MistralDetailRow>, AppError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT project_key,
                    MAX(project_label),
                    MAX(project_path),
                    MAX(source_kind),
                    COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0),
                    COALESCE(SUM(input_tokens + cache_read_tokens), 0),
                    COALESCE(SUM(cost_usd), 0),
                    COUNT(*),
                    COUNT(DISTINCT session_id)
             FROM mistral_turns
             WHERE created_at >= ?1 AND created_at < ?2
             GROUP BY project_key
             ORDER BY COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0) DESC",
        )?;
        let rows = stmt
            .query_map(params![since, until], |row| {
                let key: String = row.get(0)?;
                let label: Option<String> = row.get(1)?;
                let path: Option<String> = row.get(2)?;
                let source_kind: Option<String> = row.get(3)?;
                let total: i64 = row.get(4)?;
                let cached: i64 = row.get(5)?;
                let processed: i64 = row.get(6)?;
                let api_value_usd: f64 = row.get(7)?;
                let turns: i64 = row.get(8)?;
                let sessions: i64 = row.get(9)?;
                Ok(MistralDetailRow {
                    label: label.unwrap_or_else(|| key.clone()),
                    key,
                    sublabel: path,
                    source_kind,
                    total_tokens: total,
                    cache_hit_rate: cache_hit_rate(cached, processed),
                    api_value_usd,
                    turns,
                    sessions,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn mistral_write_details_csv(
        &self,
        since: i64,
        until: i64,
        tab: &str,
        writer: &mut dyn Write,
    ) -> Result<i64, AppError> {
        let mut csv = csv::Writer::from_writer(writer);
        let rows = match tab {
            "sessions" => {
                csv.write_record([
                    "tab",
                    "session_id",
                    "title",
                    "model",
                    "project",
                    "total_tokens",
                    "cost_usd",
                    "updated_at",
                ])?;
                let sessions = self.mistral_sessions_for_range(since, until)?;
                for session in &sessions {
                    csv.write_record([
                        tab.to_string(),
                        session.session_id.clone(),
                        session.title.clone().unwrap_or_default(),
                        session.model.clone(),
                        session.project_label.clone().unwrap_or_default(),
                        session.total_tokens.to_string(),
                        format!("{:.6}", session.cost_usd),
                        session.updated_at.to_string(),
                    ])?;
                }
                sessions.len() as i64
            }
            "projects" => {
                csv.write_record([
                    "tab",
                    "label",
                    "sublabel",
                    "source_kinds",
                    "total_tokens",
                    "cache_hit_rate",
                    "api_value_usd",
                    "turns",
                    "sessions",
                ])?;
                let projects = self.mistral_projects(since, until)?;
                for row in &projects {
                    csv.write_record([
                        tab.to_string(),
                        row.label.clone(),
                        row.sublabel.clone().unwrap_or_default(),
                        row.source_kind.clone().unwrap_or_default(),
                        row.total_tokens.to_string(),
                        format!("{:.4}", row.cache_hit_rate),
                        format!("{:.6}", row.api_value_usd),
                        row.turns.to_string(),
                        row.sessions.to_string(),
                    ])?;
                }
                projects.len() as i64
            }
            _ => {
                csv.write_record([
                    "tab",
                    "model",
                    "engine",
                    "new_input_tokens",
                    "output_tokens",
                    "context_tokens",
                    "cached_input_tokens",
                    "total_tokens",
                    "requests",
                    "cache_hit_rate",
                ])?;
                let models = self.mistral_model_usage(since, until)?;
                for row in &models {
                    csv.write_record([
                        tab.to_string(),
                        row.model.clone(),
                        row.engine.clone(),
                        row.new_input_tokens.to_string(),
                        row.output_tokens.to_string(),
                        row.context_tokens.to_string(),
                        row.cached_input_tokens.to_string(),
                        row.total_tokens.to_string(),
                        row.requests.to_string(),
                        format!("{:.4}", row.cache_hit_rate),
                    ])?;
                }
                models.len() as i64
            }
        };
        csv.flush()?;
        Ok(rows)
    }

    pub fn write_opencode_requests_csv(
        &self,
        filters: &RequestFilters,
        writer: &mut dyn Write,
    ) -> Result<RequestExportResult, AppError> {
        let resolved = resolve_request_filters(filters)?;
        let conn = self.lock();
        let (clause, params) = claude_request_where(&resolved);

        let sql = format!(
            "SELECT created_at,
                    source_kind,
                    provider_id,
                    COALESCE(NULLIF(project_label, ''), project_key) AS project,
                    session_id, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                    reasoning_tokens, cost_usd, priced
             FROM opencode_turns
             WHERE {clause}
             ORDER BY created_at DESC, id DESC"
        );

        let mut csv = csv::Writer::from_writer(writer);
        csv.write_record([
            "created_at",
            "source_kind",
            "provider_id",
            "project",
            "session_id",
            "model",
            "new_input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "reasoning_tokens",
            "total_tokens",
            "cache_hit_rate",
            "api_value_usd",
            "priced",
        ])?;

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, f64>(11)?,
                row.get::<_, i64>(12)? != 0,
            ))
        })?;

        let mut rows_written = 0i64;
        for r in rows {
            let (
                created_at,
                source_kind,
                provider_id,
                project,
                session_id,
                model,
                input_t,
                output_t,
                cache_read,
                cache_write,
                reasoning_t,
                cost_usd,
                priced,
            ) = r?;
            let processed = input_t + cache_read + cache_write;
            let total = processed + output_t;
            let local = chrono::DateTime::from_timestamp(created_at, 0)
                .map(|dt| dt.with_timezone(&Local).to_rfc3339())
                .unwrap_or_default();
            csv.write_record([
                local,
                source_kind,
                provider_id,
                project,
                session_id,
                model,
                input_t.to_string(),
                output_t.to_string(),
                cache_read.to_string(),
                cache_write.to_string(),
                reasoning_t.to_string(),
                total.to_string(),
                format!("{:.4}", cache_hit_rate(cache_read, processed)),
                format!("{cost_usd:.6}"),
                priced.to_string(),
            ])?;
            rows_written += 1;
        }
        csv.flush()?;

        Ok(RequestExportResult {
            path: String::new(),
            file_name: String::new(),
            rows: rows_written,
            since: resolved.since,
            until: resolved.until,
        })
    }
}

fn query_codex_totals(
    conn: &Connection,
    since: i64,
    until: i64,
) -> Result<CodexUsageTotals, AppError> {
    conn.query_row(
        "SELECT
            COALESCE(SUM(input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(cache_read_tokens), 0),
            COALESCE(SUM(reasoning_tokens), 0),
            COALESCE(SUM(cost_usd), 0.0),
            COALESCE(SUM(CASE WHEN priced = 0 THEN input_tokens + output_tokens + cache_read_tokens ELSE 0 END), 0),
            COUNT(*),
            COUNT(DISTINCT session_id)
         FROM codex_turns
         WHERE created_at >= ?1 AND created_at < ?2",
        params![since, until],
        |row| {
            let new_input: i64 = row.get(0)?;
            let output: i64 = row.get(1)?;
            let cache_read: i64 = row.get(2)?;
            let reasoning: i64 = row.get(3)?;
            let processed_input = new_input + cache_read;
            let total_tokens = processed_input + output;
            Ok(CodexUsageTotals {
                total_tokens,
                new_input_tokens: new_input,
                output_tokens: output,
                cache_read_tokens: cache_read,
                reasoning_tokens: reasoning,
                cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                api_value_usd: row.get(4)?,
                unpriced_tokens: row.get(5)?,
                turns: row.get(6)?,
                sessions: row.get(7)?,
            })
        },
    )
    .map_err(Into::into)
}

fn query_claude_totals(
    conn: &Connection,
    since: i64,
    until: i64,
) -> Result<ClaudeUsageTotals, AppError> {
    conn.query_row(
        "SELECT
            COALESCE(SUM(input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(cache_read_tokens), 0),
            COALESCE(SUM(cache_creation_tokens), 0),
            COALESCE(SUM(cost_usd), 0.0),
            COALESCE(SUM(CASE WHEN priced = 0 THEN input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens ELSE 0 END), 0),
            COUNT(*),
            COUNT(DISTINCT session_id)
         FROM claude_turns
         WHERE created_at >= ?1 AND created_at < ?2",
        params![since, until],
        |row| {
            let new_input: i64 = row.get(0)?;
            let output: i64 = row.get(1)?;
            let cache_read: i64 = row.get(2)?;
            let cache_create: i64 = row.get(3)?;
            let processed_input = new_input + cache_read + cache_create;
            let total_tokens = processed_input + output;
            Ok(ClaudeUsageTotals {
                total_tokens,
                new_input_tokens: new_input,
                output_tokens: output,
                cache_read_tokens: cache_read,
                cache_creation_tokens: cache_create,
                cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                api_value_usd: row.get(4)?,
                unpriced_tokens: row.get(5)?,
                turns: row.get(6)?,
                sessions: row.get(7)?,
            })
        },
    )
    .map_err(Into::into)
}

fn query_mistral_totals(
    conn: &Connection,
    since: i64,
    until: i64,
) -> Result<MistralUsageTotals, AppError> {
    conn.query_row(
        "SELECT
            COALESCE(SUM(input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(cache_read_tokens), 0),
            COALESCE(SUM(cache_write_tokens), 0),
            COALESCE(SUM(cost_usd), 0.0),
            COALESCE(SUM(CASE WHEN priced = 0 THEN input_tokens + output_tokens + cache_read_tokens + cache_write_tokens ELSE 0 END), 0),
            COUNT(*),
            COUNT(DISTINCT session_id)
         FROM mistral_turns
         WHERE created_at >= ?1 AND created_at < ?2",
        params![since, until],
        |row| {
            let new_input: i64 = row.get(0)?;
            let output: i64 = row.get(1)?;
            let cache_read: i64 = row.get(2)?;
            let cache_write: i64 = row.get(3)?;
            let processed_input = new_input + cache_read + cache_write;
            let total_tokens = processed_input + output;
            Ok(MistralUsageTotals {
                total_tokens,
                new_input_tokens: new_input,
                output_tokens: output,
                cache_read_tokens: cache_read,
                cache_write_tokens: cache_write,
                cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                api_value_usd: row.get(4)?,
                unpriced_tokens: row.get(5)?,
                turns: row.get(6)?,
                sessions: row.get(7)?,
            })
        },
    )
    .map_err(Into::into)
}

fn query_copilot_totals(
    conn: &Connection,
    since: i64,
    until: i64,
) -> Result<CopilotUsageTotals, AppError> {
    conn.query_row(
        "SELECT
            COALESCE(SUM(input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(cache_read_tokens), 0),
            COALESCE(SUM(cache_write_tokens), 0),
            COALESCE(SUM(reasoning_tokens), 0),
            COALESCE(SUM(cost_usd), 0.0),
            COALESCE(SUM(CASE WHEN priced = 0 THEN input_tokens + output_tokens + cache_read_tokens + cache_write_tokens ELSE 0 END), 0),
            COUNT(*),
            COUNT(DISTINCT session_id)
         FROM copilot_turns
         WHERE created_at >= ?1 AND created_at < ?2",
        params![since, until],
        |row| {
            let new_input: i64 = row.get(0)?;
            let output: i64 = row.get(1)?;
            let cache_read: i64 = row.get(2)?;
            let cache_write: i64 = row.get(3)?;
            let reasoning: i64 = row.get(4)?;
            let processed_input = new_input + cache_read + cache_write;
            let total_tokens = processed_input + output;
            Ok(CopilotUsageTotals {
                total_tokens,
                new_input_tokens: new_input,
                output_tokens: output,
                cache_read_tokens: cache_read,
                cache_write_tokens: cache_write,
                reasoning_tokens: reasoning,
                cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                api_value_usd: row.get(5)?,
                unpriced_tokens: row.get(6)?,
                turns: row.get(7)?,
                sessions: row.get(8)?,
            })
        },
    )
    .map_err(Into::into)
}

fn query_antigravity_totals(
    conn: &Connection,
    since: i64,
    until: i64,
) -> Result<AntigravityUsageTotals, AppError> {
    conn.query_row(
        "SELECT
            COALESCE(SUM(input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(cache_read_tokens), 0),
            COALESCE(SUM(cache_write_tokens), 0),
            COALESCE(SUM(reasoning_tokens), 0),
            COALESCE(SUM(cost_usd), 0.0),
            COALESCE(SUM(CASE WHEN priced = 0 THEN input_tokens + output_tokens + cache_read_tokens + cache_write_tokens ELSE 0 END), 0),
            COUNT(*),
            COUNT(DISTINCT session_id)
         FROM antigravity_turns
         WHERE created_at >= ?1 AND created_at < ?2",
        params![since, until],
        |row| {
            let new_input: i64 = row.get(0)?;
            let output: i64 = row.get(1)?;
            let cache_read: i64 = row.get(2)?;
            let cache_write: i64 = row.get(3)?;
            let reasoning: i64 = row.get(4)?;
            let processed_input = new_input + cache_read + cache_write;
            let total_tokens = processed_input + output;
            Ok(AntigravityUsageTotals {
                total_tokens,
                new_input_tokens: new_input,
                output_tokens: output,
                cache_read_tokens: cache_read,
                cache_write_tokens: cache_write,
                reasoning_tokens: reasoning,
                cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                api_value_usd: row.get(5)?,
                unpriced_tokens: row.get(6)?,
                turns: row.get(7)?,
                sessions: row.get(8)?,
            })
        },
    )
    .map_err(Into::into)
}

fn query_gemini_totals(
    conn: &Connection,
    since: i64,
    until: i64,
) -> Result<GeminiUsageTotals, AppError> {
    conn.query_row(
        "SELECT
            COALESCE(SUM(input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(cache_read_tokens), 0),
            COALESCE(SUM(cache_write_tokens), 0),
            COALESCE(SUM(reasoning_tokens), 0),
            COALESCE(SUM(cost_usd), 0.0),
            COALESCE(SUM(CASE WHEN priced = 0 THEN input_tokens + output_tokens + cache_read_tokens + cache_write_tokens ELSE 0 END), 0),
            COUNT(*),
            COUNT(DISTINCT session_id)
         FROM gemini_turns
         WHERE created_at >= ?1 AND created_at < ?2",
        params![since, until],
        |row| {
            let new_input: i64 = row.get(0)?;
            let output: i64 = row.get(1)?;
            let cache_read: i64 = row.get(2)?;
            let cache_write: i64 = row.get(3)?;
            let reasoning: i64 = row.get(4)?;
            let processed_input = new_input + cache_read + cache_write;
            let total_tokens = processed_input + output;
            Ok(GeminiUsageTotals {
                total_tokens,
                new_input_tokens: new_input,
                output_tokens: output,
                cache_read_tokens: cache_read,
                cache_write_tokens: cache_write,
                reasoning_tokens: reasoning,
                cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                api_value_usd: row.get(5)?,
                unpriced_tokens: row.get(6)?,
                turns: row.get(7)?,
                sessions: row.get(8)?,
            })
        },
    )
    .map_err(Into::into)
}

/// Hour/day usage buckets for an Antigravity-, Gemini-, or OpenCode-shaped
/// turns table. Mirrors the bucketing in `copilot_usage_range`; `table` is
/// always an internal literal (`antigravity_turns` / `gemini_turns` /
/// `opencode_turns`).
fn usage_range_buckets(
    conn: &Connection,
    table: &str,
    since: i64,
    until: i64,
    bucket: &str,
) -> Result<Vec<ClaudeUsageBucket>, AppError> {
    let sql = format!(
        "SELECT created_at,
                input_tokens + output_tokens + cache_read_tokens + cache_write_tokens
         FROM {table}
         WHERE created_at >= ?1 AND created_at < ?2
         ORDER BY created_at ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let turns: Vec<(i64, i64)> = stmt
        .query_map(params![since, until], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(usage_bucket_pairs(since, until, bucket, &turns))
}

/// Buckets `(timestamp, total_tokens)` pairs into zero-filled hour/day spans
/// across `[since, until)`.
fn usage_bucket_pairs(
    since: i64,
    until: i64,
    bucket: &str,
    turns: &[(i64, i64)],
) -> Vec<ClaudeUsageBucket> {
    let mut buckets = Vec::new();
    if bucket == "hour" {
        let mut cur = since;
        while cur < until {
            let next = (cur + 3600).min(until);
            let total_tokens: i64 = turns
                .iter()
                .filter(|&&(ts, _)| ts >= cur && ts < next)
                .map(|&(_, t)| t)
                .sum();
            let label = chrono::DateTime::from_timestamp(cur, 0)
                .map(|dt| dt.with_timezone(&Local).format("%-I%P").to_string())
                .unwrap_or_default();
            buckets.push(ClaudeUsageBucket {
                start: cur,
                label,
                total_tokens,
            });
            cur += 3600;
        }
    } else {
        let start_date = chrono::DateTime::from_timestamp(since, 0)
            .map(|dt| dt.with_timezone(&Local).date_naive())
            .unwrap_or_else(|| Local::now().date_naive());
        let mut date = start_date;
        loop {
            let day_start = local_midnight(date);
            if day_start >= until {
                break;
            }
            let day_end = local_midnight(date + chrono::Duration::days(1)).min(until);
            let total_tokens: i64 = turns
                .iter()
                .filter(|&&(ts, _)| ts >= day_start && ts < day_end)
                .map(|&(_, t)| t)
                .sum();
            let label = date.format("%-d %b").to_string();
            buckets.push(ClaudeUsageBucket {
                start: day_start,
                label,
                total_tokens,
            });
            date += chrono::Duration::days(1);
        }
    }
    buckets
}

/// Projects/sessions/models aggregation SQL for an Antigravity-, Gemini-,
/// or OpenCode-shaped turns table. Column order is identical for every tab:
/// key, label, sublabel, source_kinds, total_tokens, reasoning_tokens,
/// cache_read, processed_input, api_value, turns, sessions.
fn provider_details_sql(table: &str, tab: &str) -> String {
    match tab {
        "projects" => format!(
            "SELECT project_key,
                    COALESCE(NULLIF(MAX(project_label), ''), project_key) AS label,
                    MAX(project_path) AS sublabel,
                    GROUP_CONCAT(DISTINCT source_kind) AS source_kinds,
                    COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0) AS total_tokens,
                    COALESCE(SUM(reasoning_tokens), 0) AS reasoning_tokens,
                    COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                    COALESCE(SUM(input_tokens + cache_read_tokens + cache_write_tokens), 0) AS processed_input,
                    COALESCE(SUM(cost_usd), 0.0) AS api_value,
                    COUNT(*) AS turns,
                    COUNT(DISTINCT session_id) AS sessions
             FROM {table}
             WHERE created_at >= ?1 AND created_at < ?2
             GROUP BY project_key
             ORDER BY total_tokens DESC, label ASC"
        ),
        "sessions" => format!(
            "SELECT session_id,
                    substr(session_id, 1, 12) AS label,
                    COALESCE(NULLIF(MAX(project_label), ''), MAX(project_key)) AS sublabel,
                    GROUP_CONCAT(DISTINCT source_kind) AS source_kinds,
                    COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0) AS total_tokens,
                    COALESCE(SUM(reasoning_tokens), 0) AS reasoning_tokens,
                    COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                    COALESCE(SUM(input_tokens + cache_read_tokens + cache_write_tokens), 0) AS processed_input,
                    COALESCE(SUM(cost_usd), 0.0) AS api_value,
                    COUNT(*) AS turns,
                    1 AS sessions
             FROM {table}
             WHERE created_at >= ?1 AND created_at < ?2
             GROUP BY session_id
             ORDER BY total_tokens DESC, session_id ASC"
        ),
        _ => format!(
            "SELECT model,
                    model AS label,
                    NULL AS sublabel,
                    GROUP_CONCAT(DISTINCT source_kind) AS source_kinds,
                    COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0) AS total_tokens,
                    COALESCE(SUM(reasoning_tokens), 0) AS reasoning_tokens,
                    COALESCE(SUM(cache_read_tokens), 0) AS cache_read,
                    COALESCE(SUM(input_tokens + cache_read_tokens + cache_write_tokens), 0) AS processed_input,
                    COALESCE(SUM(cost_usd), 0.0) AS api_value,
                    COUNT(*) AS turns,
                    COUNT(DISTINCT session_id) AS sessions
             FROM {table}
             WHERE created_at >= ?1 AND created_at < ?2
             GROUP BY model
             ORDER BY total_tokens DESC, model ASC"
        ),
    }
}

/// Reads a provider limit-window table (Antigravity/Gemini share the schema)
/// into `T` via the supplied row mapper.
fn query_provider_limit_windows<T>(
    conn: &Connection,
    table: &str,
    mut mapper: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>, AppError> {
    let sql = format!(
        "SELECT window_id, window_kind, group_name, label, sort_order, window_secs,
                used_percent, resets_at, reset_description, show_meter,
                source, status, sampled_at
         FROM {table}
         ORDER BY sort_order ASC, window_id ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| mapper(row))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn query_opencode_totals(
    conn: &Connection,
    since: i64,
    until: i64,
) -> Result<OpenCodeUsageTotals, AppError> {
    conn.query_row(
        "SELECT
            COALESCE(SUM(input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(cache_read_tokens), 0),
            COALESCE(SUM(cache_write_tokens), 0),
            COALESCE(SUM(reasoning_tokens), 0),
            COALESCE(SUM(cost_usd), 0.0),
            COALESCE(SUM(CASE WHEN priced = 0 THEN input_tokens + output_tokens + cache_read_tokens + cache_write_tokens ELSE 0 END), 0),
            COUNT(*),
            COUNT(DISTINCT session_id)
         FROM opencode_turns
         WHERE created_at >= ?1 AND created_at < ?2",
        params![since, until],
        |row| {
            let new_input: i64 = row.get(0)?;
            let output: i64 = row.get(1)?;
            let cache_read: i64 = row.get(2)?;
            let cache_write: i64 = row.get(3)?;
            let reasoning: i64 = row.get(4)?;
            let processed_input = new_input + cache_read + cache_write;
            let total_tokens = processed_input + output;
            Ok(OpenCodeUsageTotals {
                total_tokens,
                new_input_tokens: new_input,
                output_tokens: output,
                cache_read_tokens: cache_read,
                cache_write_tokens: cache_write,
                reasoning_tokens: reasoning,
                cache_hit_rate: cache_hit_rate(cache_read, processed_input),
                api_value_usd: row.get(5)?,
                unpriced_tokens: row.get(6)?,
                turns: row.get(7)?,
                sessions: row.get(8)?,
            })
        },
    )
    .map_err(Into::into)
}

/// Reads the OpenCode Go limit-window table into `T` via the supplied row
/// mapper. OpenCode windows have no `group_name` column, so this is a
/// dedicated query rather than [`query_provider_limit_windows`].
fn query_opencode_limit_windows<T>(
    conn: &Connection,
    mut mapper: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT window_id, window_kind, label, sort_order, window_secs,
                used_percent, resets_at, reset_description, show_meter,
                source, status, sampled_at
         FROM opencode_limit_windows
         ORDER BY sort_order ASC, window_id ASC",
    )?;
    let rows = stmt.query_map([], |row| mapper(row))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn map_opencode_credit_balance_row(row: &Row<'_>) -> rusqlite::Result<OpenCodeCreditBalanceRow> {
    Ok(OpenCodeCreditBalanceRow {
        is_available: row.get::<_, i64>(0)? != 0,
        source: row.get(1)?,
        billing_mode: row.get(2)?,
        mode: row.get(3)?,
        org_id: row.get(4)?,
        org_name: row.get(5)?,
        currency: row.get(6)?,
        balance_usd: row.get(7)?,
        credit_limit_usd: row.get(8)?,
        available_usd: row.get(9)?,
        sample_at: row.get(10)?,
    })
}

fn claude_request_where(filters: &ResolvedRequestFilters) -> (String, Vec<Value>) {
    let mut clauses = Vec::new();
    let mut params = Vec::new();

    if let Some(since) = filters.since {
        clauses.push("created_at >= ?".to_string());
        params.push(Value::Integer(since));
    }
    if let Some(until) = filters.until {
        clauses.push("created_at < ?".to_string());
        params.push(Value::Integer(until));
    }
    if !filters.models.is_empty() {
        let placeholders = std::iter::repeat_n("?", filters.models.len())
            .collect::<Vec<_>>()
            .join(", ");
        clauses.push(format!("model IN ({placeholders})"));
        params.extend(filters.models.iter().cloned().map(Value::Text));
    }

    if clauses.is_empty() {
        ("1 = 1".to_string(), params)
    } else {
        (clauses.join(" AND "), params)
    }
}

fn run_migrations(conn: &Connection) -> Result<(), rusqlite::Error> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;

    for (index, sql) in MIGRATIONS.iter().enumerate() {
        let version = index as i64 + 1;
        if current >= version {
            continue;
        }

        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let result = (|| -> Result<(), rusqlite::Error> {
            conn.execute_batch(sql)?;
            conn.execute_batch(&format!("PRAGMA user_version = {version};"))?;
            Ok(())
        })();

        match result {
            Ok(()) => conn.execute_batch("COMMIT;")?,
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK;");
                return Err(err);
            }
        }
    }

    Ok(())
}

struct UsageTotals {
    new_input_tokens: i64,
    output_tokens: i64,
    prompt_tokens: i64,
    cached_prompt_tokens: i64,
    requests: i64,
    peak_context_tokens: i64,
    latest_context_tokens: i64,
    latest_cached_input_tokens: i64,
    native_eval_tokens: i64,
    native_eval_ns: i64,
    native_prefill_tokens: i64,
    native_prefill_ns: i64,
    native_requests: i64,
    estimated_eval_tokens: i64,
    estimated_eval_ns: i64,
    estimated_prefill_tokens: i64,
    estimated_prefill_ns: i64,
    estimated_requests: i64,
}

fn totals_since(conn: &Connection, since: i64) -> rusqlite::Result<UsageTotals> {
    let query = format!(
        r"SELECT COALESCE(SUM(CASE WHEN prompt_tokens > cached_prompt_tokens THEN prompt_tokens - cached_prompt_tokens ELSE 0 END), 0), COALESCE(SUM(completion_tokens), 0), COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(cached_prompt_tokens), 0), COUNT(*), COALESCE(MAX(prompt_tokens), 0), COALESCE((SELECT prompt_tokens FROM ollama_logs WHERE created_at >= ?1 ORDER BY created_at DESC, id DESC LIMIT 1), 0), COALESCE((SELECT cached_prompt_tokens FROM ollama_logs WHERE created_at >= ?1 ORDER BY created_at DESC, id DESC LIMIT 1), 0), {aggregates} FROM ollama_logs WHERE created_at >= ?1",
        aggregates = throughput_aggregate_columns(""),
    );

    conn.query_row(&query, params![since], |row| {
        Ok(UsageTotals {
            new_input_tokens: row.get(0)?,
            output_tokens: row.get(1)?,
            prompt_tokens: row.get(2)?,
            cached_prompt_tokens: row.get(3)?,
            requests: row.get(4)?,
            peak_context_tokens: row.get(5)?,
            latest_context_tokens: row.get(6)?,
            latest_cached_input_tokens: row.get(7)?,
            native_eval_tokens: row.get(8)?,
            native_eval_ns: row.get(9)?,
            native_prefill_tokens: row.get(10)?,
            native_prefill_ns: row.get(11)?,
            native_requests: row.get(12)?,
            estimated_eval_tokens: row.get(13)?,
            estimated_eval_ns: row.get(14)?,
            estimated_prefill_tokens: row.get(15)?,
            estimated_prefill_ns: row.get(16)?,
            estimated_requests: row.get(17)?,
        })
    })
}

fn models_since(conn: &Connection, since: i64) -> rusqlite::Result<Vec<ModelUsage>> {
    let mut stmt = conn.prepare(
        "WITH ranked AS (
            SELECT model,
                   engine,
                   prompt_tokens,
                   cached_prompt_tokens,
                   completion_tokens,
                   ROW_NUMBER() OVER (
                       PARTITION BY model, engine
                       ORDER BY prompt_tokens DESC, created_at DESC, id DESC
                   ) AS rn
            FROM ollama_logs
            WHERE created_at >= ?1
         )
         SELECT model,
                engine,
                COALESCE(SUM(CASE
                    WHEN prompt_tokens > cached_prompt_tokens
                    THEN prompt_tokens - cached_prompt_tokens
                    ELSE 0
                END), 0) AS new_input_tokens,
                COALESCE(SUM(completion_tokens), 0) AS output_tokens,
                MAX(CASE WHEN rn = 1 THEN prompt_tokens END) AS context_tokens,
                MAX(CASE WHEN rn = 1 THEN cached_prompt_tokens END) AS cached_input_tokens,
                COALESCE(SUM(CASE
                    WHEN prompt_tokens > cached_prompt_tokens
                    THEN prompt_tokens - cached_prompt_tokens
                    ELSE 0
                END) + SUM(completion_tokens), 0) AS total_tokens,
                COALESCE(SUM(prompt_tokens), 0) AS prompt_uses,
                COALESCE(SUM(cached_prompt_tokens), 0) AS cached_uses,
                COUNT(*) AS requests
         FROM ranked
         GROUP BY model, engine
         ORDER BY total_tokens DESC, model ASC, engine ASC
         LIMIT 12",
    )?;

    let rows = stmt.query_map(params![since], |row| {
        let engine_raw: String = row.get(1)?;
        let new_input_tokens: i64 = row.get(2)?;
        let output_tokens: i64 = row.get(3)?;
        let context_tokens: i64 = row.get(4)?;
        let cached_input_tokens = row.get::<_, i64>(5)?.clamp(0, context_tokens);
        let total_tokens: i64 = row.get(6)?;
        let prompt_uses: i64 = row.get(7)?;
        let cached_uses: i64 = row.get(8)?;
        Ok(ModelUsage {
            model: row.get(0)?,
            engine: LocalEngine::normalize_db(&engine_raw),
            new_input_tokens,
            output_tokens,
            context_tokens,
            cached_input_tokens,
            total_tokens,
            requests: row.get(9)?,
            cache_hit_rate: cache_hit_rate(cached_uses, prompt_uses),
        })
    })?;

    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn daily_since(conn: &Connection, since: i64) -> rusqlite::Result<Vec<DailyUsage>> {
    let mut stmt = conn.prepare(
        "WITH ranked AS (
            SELECT date(created_at, 'unixepoch', 'localtime') AS day,
                   prompt_tokens,
                   cached_prompt_tokens,
                   completion_tokens,
                   ROW_NUMBER() OVER (
                       PARTITION BY date(created_at, 'unixepoch', 'localtime')
                       ORDER BY prompt_tokens DESC, created_at DESC, id DESC
                   ) AS rn
            FROM ollama_logs
            WHERE created_at >= ?1
         )
         SELECT day,
                COALESCE(SUM(CASE
                    WHEN prompt_tokens > cached_prompt_tokens
                    THEN prompt_tokens - cached_prompt_tokens
                    ELSE 0
                END), 0) AS new_input_tokens,
                COALESCE(SUM(completion_tokens), 0) AS output_tokens,
                MAX(CASE WHEN rn = 1 THEN prompt_tokens END) AS context_tokens,
                MAX(CASE WHEN rn = 1 THEN cached_prompt_tokens END) AS cached_input_tokens,
                COALESCE(SUM(CASE
                    WHEN prompt_tokens > cached_prompt_tokens
                    THEN prompt_tokens - cached_prompt_tokens
                    ELSE 0
                END) + SUM(completion_tokens), 0) AS total_tokens,
                COALESCE(SUM(prompt_tokens), 0) AS prompt_uses,
                COALESCE(SUM(cached_prompt_tokens), 0) AS cached_uses,
                COUNT(*) AS requests
         FROM ranked
         GROUP BY day
         ORDER BY day ASC",
    )?;

    let rows = stmt.query_map(params![since], |row| {
        let new_input_tokens: i64 = row.get(1)?;
        let output_tokens: i64 = row.get(2)?;
        let context_tokens: i64 = row.get(3)?;
        let cached_input_tokens = row.get::<_, i64>(4)?.clamp(0, context_tokens);
        let total_tokens: i64 = row.get(5)?;
        let prompt_uses: i64 = row.get(6)?;
        let cached_uses: i64 = row.get(7)?;
        Ok(DailyUsage {
            date: row.get(0)?,
            new_input_tokens,
            output_tokens,
            context_tokens,
            cached_input_tokens,
            context_processed_tokens: prompt_uses,
            cached_processed_tokens: cached_uses,
            total_tokens,
            requests: row.get(8)?,
            cache_hit_rate: cache_hit_rate(cached_uses, prompt_uses),
        })
    })?;

    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn recent_logs(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<OllamaLog>> {
    let mut stmt = conn.prepare(
        "SELECT id,
                engine,
                model,
                endpoint,
                prompt_tokens,
                completion_tokens,
                cached_prompt_tokens,
                prompt_tokens + completion_tokens AS total_tokens,
                created_at,
                duration_ms,
                prompt_eval_duration_ns,
                eval_duration_ns,
                timing_source
         FROM ollama_logs
         ORDER BY created_at DESC, id DESC
         LIMIT ?1",
    )?;

    let rows = stmt.query_map(params![limit], |row| {
        let engine_raw: String = row.get(1)?;
        let input_tokens: i64 = row.get(4)?;
        let output_tokens: i64 = row.get(5)?;
        let cached_input_tokens = row.get::<_, i64>(6)?.clamp(0, input_tokens);
        let prompt_ns: Option<i64> = row.get(10)?;
        let eval_ns: Option<i64> = row.get(11)?;
        let timing_source_text: Option<String> = row.get(12)?;
        Ok(OllamaLog {
            id: row.get(0)?,
            engine: LocalEngine::normalize_db(&engine_raw),
            model: row.get(2)?,
            endpoint: row.get(3)?,
            input_tokens,
            output_tokens,
            cached_input_tokens,
            total_tokens: row.get(7)?,
            cache_hit_rate: cache_hit_rate(cached_input_tokens, input_tokens),
            created_at: row.get(8)?,
            duration_ms: row.get(9)?,
            generation_tokens_per_sec: tokens_per_sec(Some(output_tokens), eval_ns),
            prefill_tokens_per_sec: tokens_per_sec(
                Some((input_tokens - cached_input_tokens).max(0)),
                prompt_ns,
            ),
            prompt_eval_duration_ms: prompt_ns.map(|ns| ns / 1_000_000),
            eval_duration_ms: eval_ns.map(|ns| ns / 1_000_000),
            timing_source: timing_source_text
                .as_deref()
                .and_then(TimingSource::from_db),
        })
    })?;

    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn balance_history(
    conn: &Connection,
    currency: &str,
    since: i64,
    until: i64,
) -> rusqlite::Result<Vec<BalanceSnapshot>> {
    let (since, until) = if since <= until {
        (since, until)
    } else {
        (until, since)
    };

    let mut stmt = conn.prepare(
        "SELECT is_available, balance, currency, granted_balance, topped_up_balance, created_at
         FROM deepseek_balances
         WHERE currency = ?1 AND created_at >= ?2 AND created_at < ?3
         ORDER BY created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map(params![currency, since, until], map_balance_row)?;

    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn latest_balance(conn: &Connection) -> rusqlite::Result<Option<BalanceSnapshot>> {
    let mut latest = conn
        .query_row(
            "SELECT is_available, balance, currency, granted_balance, topped_up_balance, created_at
             FROM deepseek_balances
             ORDER BY created_at DESC, id DESC
             LIMIT 1",
            [],
            map_balance_row,
        )
        .optional()?;

    if let Some(ref mut snap) = latest {
        snap.peak_balance = compute_last_topup_peak(conn, &snap.currency, &snap.total_balance)?;
    }

    Ok(latest)
}

fn compute_last_topup_peak(
    conn: &Connection,
    currency: &str,
    current_total_str: &str,
) -> rusqlite::Result<Option<String>> {
    let current_total = current_total_str.parse::<f64>().unwrap_or(0.0).max(0.0);
    let mut stmt = conn.prepare(
        "SELECT balance, topped_up_balance
         FROM deepseek_balances
         WHERE currency = ?1 AND is_available = 1
         ORDER BY created_at DESC, id DESC",
    )?;
    let rows = stmt.query_map(params![currency], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?;

    let mut peak = current_total;
    let mut prev_total: Option<f64> = None;
    let mut prev_topped: Option<f64> = None;

    for row in rows {
        let (bal_str, topped_str) = row?;
        let total = bal_str.parse::<f64>().unwrap_or(0.0).max(0.0);
        let topped = topped_str
            .as_deref()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0)
            .max(0.0);

        if let (Some(pt), Some(ptop)) = (prev_total, prev_topped) {
            // Walking newest -> oldest: if the older sample is significantly lower,
            // a top-up occurred between that sample and the newer one.
            if ptop - topped > 0.01 || pt - total > 0.01 {
                break;
            }
        }

        if total > peak {
            peak = total;
        }
        prev_total = Some(total);
        prev_topped = Some(topped);
    }

    if peak > 0.0 {
        Ok(Some(format!("{peak:.2}")))
    } else {
        Ok(None)
    }
}

/// OpenCode Zen variant of [`compute_last_topup_peak`]: Zen balances have no
/// `topped_up_balance` column, so the last top-up boundary is detected purely
/// from balance jumps (a newer sample significantly higher than the older one
/// means a top-up happened between them).
fn compute_opencode_last_topup_peak(
    conn: &Connection,
    current_balance_str: &str,
) -> rusqlite::Result<Option<String>> {
    let current_total = current_balance_str
        .trim()
        .parse::<f64>()
        .unwrap_or(0.0)
        .max(0.0);
    let mut stmt = conn.prepare(
        "SELECT balance_usd
         FROM opencode_credit_balances
         WHERE is_available = 1
         ORDER BY sample_at DESC, id DESC",
    )?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;

    let mut peak = current_total;
    let mut prev_total: Option<f64> = None;

    for row in rows {
        let total = row?.trim().parse::<f64>().unwrap_or(0.0).max(0.0);

        if let Some(pt) = prev_total {
            // Walking newest -> oldest: if the older sample is significantly
            // lower, a top-up occurred between that sample and the newer one.
            if pt - total > 0.01 {
                break;
            }
        }

        if total > peak {
            peak = total;
        }
        prev_total = Some(total);
    }

    if peak > 0.0 {
        Ok(Some(format!("{peak:.2}")))
    } else {
        Ok(None)
    }
}

fn map_balance_row(row: &Row<'_>) -> rusqlite::Result<BalanceSnapshot> {
    Ok(BalanceSnapshot {
        is_available: row.get::<_, i64>(0)? != 0,
        total_balance: row.get(1)?,
        currency: row.get(2)?,
        granted_balance: row.get(3)?,
        topped_up_balance: row.get(4)?,
        peak_balance: None,
        created_at: row.get(5)?,
    })
}

fn map_copilot_credit_balance_row(row: &Row<'_>) -> rusqlite::Result<CopilotCreditBalanceRow> {
    Ok(CopilotCreditBalanceRow {
        is_available: row.get::<_, i64>(0)? != 0,
        source: row.get(1)?,
        scope: row.get(2)?,
        currency: row.get(3)?,
        remaining_balance: row.get(4)?,
        gross_used_usd: row.get(5)?,
        included_discount_usd: row.get(6)?,
        net_overage_usd: row.get(7)?,
        gross_ai_credits: row.get(8)?,
        monthly_budget_usd: row.get(9)?,
        period_key: row.get(10)?,
        sample_at: row.get(11)?,
    })
}

/// Reads the Mistral Vibe/API limit-window table into `T` via the supplied
/// row mapper. Mistral windows carry `scope`/amount/currency columns that the
/// other providers do not, so this is a dedicated query.
fn query_mistral_limit_windows<T>(
    conn: &Connection,
    mut mapper: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT window_id, window_kind, scope, label, sort_order, window_secs,
                used_percent, used_amount, limit_amount, currency, counts_for,
                resets_at, reset_description, show_meter,
                source, status, sampled_at
         FROM mistral_limit_windows
         ORDER BY sort_order ASC, window_id ASC",
    )?;
    let rows = stmt.query_map([], |row| mapper(row))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn map_openrouter_balance_row(row: &Row<'_>) -> rusqlite::Result<OpenRouterSnapshot> {
    Ok(OpenRouterSnapshot {
        is_available: row.get::<_, i64>(0)? != 0,
        currency: row.get(1)?,
        key_type: row.get(2)?,
        plan_label: row.get(3)?,
        has_credits_access: row.get::<_, i64>(4)? != 0,
        remaining_credits_usd: row.get(5)?,
        total_credits_usd: row.get(6)?,
        total_usage_usd: row.get(7)?,
        key_limit_usd: row.get(8)?,
        key_limit_used_usd: row.get(9)?,
        key_limit_remaining_usd: row.get(10)?,
        key_limit_reset: row.get(11)?,
        include_byok_in_limit: row.get::<_, Option<i64>>(12)?.map(|value| value != 0),
        usage_daily_usd: row.get(13)?,
        usage_weekly_usd: row.get(14)?,
        usage_monthly_usd: row.get(15)?,
        usage_all_time_usd: row.get(16)?,
        byok_usage_daily_usd: row.get(17)?,
        byok_usage_weekly_usd: row.get(18)?,
        byok_usage_monthly_usd: row.get(19)?,
        byok_usage_all_time_usd: row.get(20)?,
        sampled_at: row.get(21)?,
    })
}

fn map_mistral_balance_row(row: &Row<'_>) -> rusqlite::Result<MistralBalanceSnapshot> {
    Ok(MistralBalanceSnapshot {
        is_available: row.get::<_, i64>(0)? != 0,
        currency: row.get(1)?,
        plan_name: row.get(2)?,
        enterprise: row.get::<_, i64>(3)? != 0,
        payg_enabled: row.get::<_, i64>(4)? != 0,
        vibe_payg_enabled: row.get::<_, i64>(5)? != 0,
        has_standard_access: row.get::<_, i64>(6)? != 0,
        has_admin_access: row.get::<_, i64>(7)? != 0,
        has_cookie_access: row.get::<_, i64>(8)? != 0,
        api_budget_initial: row.get(9)?,
        api_budget_used: row.get(10)?,
        api_budget_remaining: row.get(11)?,
        api_budget_used_pct: row.get(12)?,
        api_budget_resets_at: row.get(13)?,
        vibe_budget_initial: row.get(14)?,
        vibe_budget_used: row.get(15)?,
        vibe_budget_remaining: row.get(16)?,
        vibe_budget_used_pct: row.get(17)?,
        vibe_budget_resets_at: row.get(18)?,
        wallet_credits_remaining: row.get(19)?,
        wallet_currency: row.get(20)?,
        admin_cap_limit: row.get(21)?,
        admin_cap_used: row.get(22)?,
        admin_cap_no_limit: row.get::<_, Option<i64>>(23)?.map(|value| value != 0),
        admin_cap_reached: row.get::<_, Option<i64>>(24)?.map(|value| value != 0),
        admin_cap_currency: row.get(25)?,
        admin_payment_failure: row.get::<_, Option<i64>>(26)?.map(|value| value != 0),
        admin_rps: row.get(27)?,
        admin_rate_limits_json: row.get(28)?,
        admin_seat_summary_json: row.get(29)?,
        spending_limits_json: row.get(30)?,
        api_blocked_reason: row.get(31)?,
        api_blocked_message: row.get(32)?,
        vibe_blocked_reason: row.get(33)?,
        vibe_blocked_message: row.get(34)?,
        sample_at: row.get(35)?,
    })
}

fn parse_usd(text: &str) -> f64 {
    text.trim().parse::<f64>().unwrap_or(0.0)
}

fn cache_hit_rate(cached_input_tokens: i64, input_tokens: i64) -> f64 {
    if input_tokens <= 0 {
        return 0.0;
    }
    cached_input_tokens.clamp(0, input_tokens) as f64 / input_tokens as f64
}

/// Time-weighted tokens-per-second. Returns `None` when there are no tokens
/// or no positive duration so a single zero row can never produce a rate.
/// Accepts `Option` because per-request rows store nullable durations.
fn tokens_per_sec(tokens: Option<i64>, duration_ns: Option<i64>) -> Option<f64> {
    let tokens = tokens.filter(|value| *value > 0)?;
    let duration_ns = duration_ns.filter(|value| *value > 0)?;
    Some(tokens as f64 * 1_000_000_000.0 / duration_ns as f64)
}

/// Shared throughput aggregate columns. The per-model query prefixes every
/// column with `r.`; `totals_since` uses an empty prefix. Keeping both calls
/// on this one builder means the native/estimated split cannot drift between
/// the two queries.
fn throughput_aggregate_columns(prefix: &str) -> String {
    let column = |name: &str| format!("{prefix}{name}");
    let timing_source = column("timing_source");
    let eval_ns = column("eval_duration_ns");
    let completion = column("completion_tokens");
    let prompt_ns = column("prompt_eval_duration_ns");
    let prompt_tokens = column("prompt_tokens");
    let cached = column("cached_prompt_tokens");

    format!(
        r#"COALESCE(SUM(CASE WHEN {timing_source} = 'native' AND {eval_ns} > 0 AND {completion} > 0 THEN {completion} ELSE 0 END), 0) AS native_eval_tokens, COALESCE(SUM(CASE WHEN {timing_source} = 'native' AND {eval_ns} > 0 AND {completion} > 0 THEN {eval_ns} ELSE 0 END), 0) AS native_eval_ns, COALESCE(SUM(CASE WHEN {timing_source} = 'native' AND {prompt_ns} > 0 AND {prompt_tokens} > {cached} THEN {prompt_tokens} - {cached} ELSE 0 END), 0) AS native_prefill_tokens, COALESCE(SUM(CASE WHEN {timing_source} = 'native' AND {prompt_ns} > 0 AND {prompt_tokens} > {cached} THEN {prompt_ns} ELSE 0 END), 0) AS native_prefill_ns, COALESCE(SUM(CASE WHEN {timing_source} = 'native' AND ({eval_ns} > 0 OR {prompt_ns} > 0) THEN 1 ELSE 0 END), 0) AS native_requests, COALESCE(SUM(CASE WHEN {timing_source} = 'estimated' AND {eval_ns} > 0 AND {completion} > 0 THEN {completion} ELSE 0 END), 0) AS estimated_eval_tokens, COALESCE(SUM(CASE WHEN {timing_source} = 'estimated' AND {eval_ns} > 0 AND {completion} > 0 THEN {eval_ns} ELSE 0 END), 0) AS estimated_eval_ns, COALESCE(SUM(CASE WHEN {timing_source} = 'estimated' AND {prompt_ns} > 0 AND {prompt_tokens} > {cached} THEN {prompt_tokens} - {cached} ELSE 0 END), 0) AS estimated_prefill_tokens, COALESCE(SUM(CASE WHEN {timing_source} = 'estimated' AND {prompt_ns} > 0 AND {prompt_tokens} > {cached} THEN {prompt_ns} ELSE 0 END), 0) AS estimated_prefill_ns, COALESCE(SUM(CASE WHEN {timing_source} = 'estimated' AND ({eval_ns} > 0 OR {prompt_ns} > 0) THEN 1 ELSE 0 END), 0) AS estimated_requests"#
    )
}

fn compute_streak(daily: &[DailyUsage], today: NaiveDate) -> u32 {
    let active: HashSet<NaiveDate> = daily
        .iter()
        .filter(|day| day.total_tokens > 0)
        .filter_map(|day| NaiveDate::parse_from_str(&day.date, "%Y-%m-%d").ok())
        .collect();

    if active.is_empty() {
        return 0;
    }

    // A streak remains alive until the end of the current day, so if today has
    // no usage yet we start counting from yesterday.
    let mut cursor = if active.contains(&today) {
        today
    } else {
        today - chrono::Duration::days(1)
    };

    if !active.contains(&cursor) {
        return 0;
    }

    let mut streak = 0u32;
    while active.contains(&cursor) {
        streak += 1;
        cursor -= chrono::Duration::days(1);
    }
    streak
}

fn local_midnight(date: NaiveDate) -> i64 {
    let naive = date.and_hms_opt(0, 0, 0).expect("midnight is a valid time");
    match Local.from_local_datetime(&naive) {
        chrono::LocalResult::Single(dt) => dt.timestamp(),
        chrono::LocalResult::Ambiguous(earlier, _) => earlier.timestamp(),
        chrono::LocalResult::None => naive.and_utc().timestamp(),
    }
}

/// A `RequestFilters` payload resolved to concrete SQL predicates: a half-open
/// `[since, until)` window (both `None` for All time) and the deduplicated,
/// trimmed model/endpoint lists (empty = all). Shared by
/// [`Db::count_requests`] and [`Db::write_requests_csv`] so the two cannot
/// diverge.
struct ResolvedRequestFilters {
    since: Option<i64>,
    until: Option<i64>,
    engines: Vec<String>,
    models: Vec<String>,
    endpoints: Vec<String>,
}

/// One `ollama_logs` row as read for the CSV export. Raw column values are
/// carried so the record can be written outside the row-mapping closure, where
/// `csv::Error` cannot be converted into a `rusqlite` error.
struct RequestCsvRow {
    created_at: i64,
    request_id: String,
    engine: String,
    model: String,
    endpoint: String,
    input_tokens: i64,
    output_tokens: i64,
    cached: i64,
    duration_ms: Option<i64>,
    prompt_ns: Option<i64>,
    eval_ns: Option<i64>,
    timing_source: Option<String>,
}

/// Validates and normalizes `filters` into a [`ResolvedRequestFilters`].
///
/// For `Date`/`Week`/`Month` the `YYYY-MM-DD` anchor is required and parsed
/// with [`NaiveDate::parse_from_str`]; a missing or malformed date is
/// `AppError::InvalidInput`. `Week` is Sunday-start and `Month` is a calendar
/// month; both are projected to local midnight so DST edges resolve against
/// local clock time. `All` yields no bounds.
fn resolve_request_filters(filters: &RequestFilters) -> Result<ResolvedRequestFilters, AppError> {
    let (since, until) = match filters.period {
        crate::models::RequestPeriod::All => (None, None),
        _ => {
            let Some(date_text) = filters.date.as_deref() else {
                return Err(AppError::InvalidInput(
                    "A date is required for this period.".to_string(),
                ));
            };
            let anchor = NaiveDate::parse_from_str(date_text, "%Y-%m-%d").map_err(|_| {
                AppError::InvalidInput("Invalid date; expected YYYY-MM-DD".to_string())
            })?;

            match filters.period {
                crate::models::RequestPeriod::Date => (
                    Some(local_midnight(anchor)),
                    Some(local_midnight(anchor + chrono::Duration::days(1))),
                ),
                crate::models::RequestPeriod::Week => {
                    let start = anchor
                        - chrono::Duration::days(i64::from(
                            anchor.weekday().num_days_from_sunday(),
                        ));
                    (
                        Some(local_midnight(start)),
                        Some(local_midnight(start + chrono::Duration::days(7))),
                    )
                }
                crate::models::RequestPeriod::Month => {
                    let first = NaiveDate::from_ymd_opt(anchor.year(), anchor.month(), 1)
                        .expect("the first of any month is valid");
                    let next = first + chrono::Months::new(1);
                    (Some(local_midnight(first)), Some(local_midnight(next)))
                }
                crate::models::RequestPeriod::All => unreachable!("handled above"),
            }
        }
    };

    Ok(ResolvedRequestFilters {
        since,
        until,
        engines: normalize_filter_values(&filters.engines)
            .into_iter()
            .map(|e| e.to_ascii_lowercase())
            .collect(),
        models: normalize_filter_values(&filters.models),
        endpoints: normalize_filter_values(&filters.endpoints),
    })
}

/// Trims, drops empty, and deduplicates filter values while preserving first
/// occurrence. An empty result means "all".
fn normalize_filter_values(values: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(values.len());
    for value in values {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Builds the shared `WHERE` clause and bound parameters for a set of
/// resolved filters. Time bounds are appended only when `Some`; `IN` lists
/// only when non-empty. Values are never interpolated into SQL — only the
/// placeholder count is.
fn request_where(filters: &ResolvedRequestFilters) -> (String, Vec<Value>) {
    let mut conditions: Vec<String> = Vec::new();
    let mut params: Vec<Value> = Vec::new();

    if let Some(since) = filters.since {
        conditions.push("created_at >= ?".to_string());
        params.push(Value::from(since));
    }
    if let Some(until) = filters.until {
        conditions.push("created_at < ?".to_string());
        params.push(Value::from(until));
    }
    if !filters.engines.is_empty() {
        let placeholders: Vec<String> = filters.engines.iter().map(|_| "?".to_string()).collect();
        conditions.push(format!("engine IN ({})", placeholders.join(", ")));
        for engine in &filters.engines {
            params.push(Value::from(engine.clone()));
        }
    }
    if !filters.models.is_empty() {
        let placeholders: Vec<String> = filters.models.iter().map(|_| "?".to_string()).collect();
        conditions.push(format!("model IN ({})", placeholders.join(", ")));
        for model in &filters.models {
            params.push(Value::from(model.clone()));
        }
    }
    if !filters.endpoints.is_empty() {
        let placeholders: Vec<String> = filters.endpoints.iter().map(|_| "?".to_string()).collect();
        conditions.push(format!("endpoint IN ({})", placeholders.join(", ")));
        for endpoint in &filters.endpoints {
            params.push(Value::from(endpoint.clone()));
        }
    }

    let clause = if conditions.is_empty() {
        "1 = 1".to_string()
    } else {
        conditions.join(" AND ")
    };
    (clause, params)
}

/// Distinct, non-empty, alphabetized values for one column.
fn query_distinct_names(conn: &Connection, column: &str) -> rusqlite::Result<Vec<String>> {
    let sql = format!(
        "SELECT DISTINCT {column} FROM ollama_logs WHERE {column} <> '' ORDER BY {column} COLLATE NOCASE"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Formats a tokens-per-second rate with four decimals, or `""` when `None`.
fn format_rate(rate: Option<f64>) -> String {
    rate.map(|value| format!("{value:.4}")).unwrap_or_default()
}

fn normalize_model_refs(
    targets: &[ModelRef],
    empty_message: &str,
) -> Result<Vec<ModelRef>, AppError> {
    let mut out: Vec<ModelRef> = Vec::with_capacity(targets.len());

    for target in targets {
        let model = target.model.trim();
        if model.is_empty() {
            return Err(AppError::InvalidInput(
                "Model names cannot be empty.".to_string(),
            ));
        }
        let normalized = ModelRef {
            engine: LocalEngine::normalize_db(&target.engine),
            model: short_model_name(model).to_string(),
        };
        if !out.iter().any(|existing| existing == &normalized) {
            out.push(normalized);
        }
    }

    if out.is_empty() {
        return Err(AppError::InvalidInput(empty_message.to_string()));
    }

    Ok(out)
}

fn checkpoint_after_model_mutation(conn: &Connection) {
    if let Err(err) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
        tracing::debug!(%err, "WAL checkpoint after model mutation failed");
    }
}

/// Per-hour accumulator. Built per model and summed into the all-model row,
/// so the panel totals always equal the calendar day.
#[derive(Clone, Default)]
struct HourBucket {
    new_input_tokens: i64,
    output_tokens: i64,
    requests: i64,
    context_processed_tokens: i64,
    cached_processed_tokens: i64,
}

impl HourBucket {
    fn add(
        &mut self,
        new_input_tokens: i64,
        output_tokens: i64,
        requests: i64,
        prompt: i64,
        cached: i64,
    ) {
        self.new_input_tokens += new_input_tokens;
        self.output_tokens += output_tokens;
        self.requests += requests;
        self.context_processed_tokens += prompt;
        self.cached_processed_tokens += cached;
    }

    fn into_hourly(self, hour: u32) -> HourlyUsage {
        let total_tokens = self.new_input_tokens + self.output_tokens;
        HourlyUsage {
            hour,
            new_input_tokens: self.new_input_tokens,
            output_tokens: self.output_tokens,
            total_tokens,
            requests: self.requests,
            context_processed_tokens: self.context_processed_tokens,
            cached_processed_tokens: self.cached_processed_tokens,
            cache_hit_rate: cache_hit_rate(
                self.cached_processed_tokens,
                self.context_processed_tokens,
            ),
        }
    }

    fn total_tokens(&self) -> i64 {
        self.new_input_tokens + self.output_tokens
    }
}

fn day_usage_detail(conn: &Connection, date: NaiveDate) -> rusqlite::Result<DayUsageDetail> {
    let start = local_midnight(date);
    let end = local_midnight(date + chrono::Duration::days(1));

    let mut stmt = conn.prepare(
        "SELECT CAST(strftime('%H', created_at, 'unixepoch', 'localtime') AS INTEGER) AS hour,
               model,
               engine,
               COALESCE(SUM(CASE
                   WHEN prompt_tokens > cached_prompt_tokens
                   THEN prompt_tokens - cached_prompt_tokens
                   ELSE 0
               END), 0) AS new_input_tokens,
               COALESCE(SUM(completion_tokens), 0) AS output_tokens,
               COALESCE(SUM(cached_prompt_tokens), 0) AS cached_processed_tokens,
               COALESCE(SUM(prompt_tokens), 0) AS context_processed_tokens,
               COUNT(*) AS requests
         FROM ollama_logs
         WHERE created_at >= ?1 AND created_at < ?2
         GROUP BY hour, model, engine
         ORDER BY model ASC, engine ASC, hour ASC",
    )?;

    let rows = stmt.query_map(params![start, end], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, i64>(6)?,
            row.get::<_, i64>(7)?,
        ))
    })?;

    // (Model, Engine) -> 24-bucket array. A `Vec` keeps insertion order
    // stable for the sort that follows.
    let mut models: Vec<((String, String), Vec<HourBucket>)> = Vec::new();
    let mut all_hours: Vec<HourBucket> = vec![HourBucket::default(); 24];

    for row in rows {
        let (hour, model, engine_raw, new_input, output, cached, prompt, requests) = row?;
        let engine = LocalEngine::normalize_db(&engine_raw);

        // Defensively skip any SQL hour outside 0..=23 (should never happen).
        let hour = if (0..=23).contains(&hour) {
            hour as u32
        } else {
            continue;
        };

        let index = models
            .iter()
            .position(|((name, eng), _)| name == &model && eng == &engine)
            .unwrap_or_else(|| {
                models.push((
                    (model.clone(), engine.clone()),
                    vec![HourBucket::default(); 24],
                ));
                models.len() - 1
            });

        let bucket = &mut models[index].1[hour as usize];
        bucket.add(new_input, output, requests, prompt, cached);
        all_hours[hour as usize].add(new_input, output, requests, prompt, cached);
    }

    // Sort models by the day's total tokens descending, then (model, engine) ascending.
    models.sort_by(|a, b| {
        let total_a: i64 = a.1.iter().map(HourBucket::total_tokens).sum();
        let total_b: i64 = b.1.iter().map(HourBucket::total_tokens).sum();
        total_b.cmp(&total_a).then_with(|| a.0.cmp(&b.0))
    });

    let model_hours: Vec<ModelHourlyUsage> = models
        .into_iter()
        .map(|((model, engine), buckets)| ModelHourlyUsage {
            model,
            engine,
            hours: buckets
                .into_iter()
                .enumerate()
                .map(|(index, bucket)| bucket.into_hourly(index as u32))
                .collect(),
        })
        .collect();

    let hours = all_hours
        .into_iter()
        .enumerate()
        .map(|(index, bucket)| bucket.into_hourly(index as u32))
        .collect();

    Ok(DayUsageDetail {
        date: date.format("%Y-%m-%d").to_string(),
        hours,
        models: model_hours,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        balance_history, cache_hit_rate, daily_since, day_usage_detail, local_midnight,
        models_since, normalize_filter_values, recent_logs, request_where, resolve_request_filters,
        run_migrations, tokens_per_sec, totals_since, Db,
    };
    use crate::error::AppError;
    use crate::models::{
        BalanceInfoInput, ModelRef, OllamaLogInsert, OpenCodeCreditBalanceInsert,
        OpenCodeLimitWindowStored, RequestFilters, RequestPeriod, TimingSource,
    };
    use chrono::{Datelike, Local, NaiveDate, TimeZone};
    use rusqlite::{params, Connection};

    fn insert_usage(
        db: &Db,
        request_id: &str,
        model: &str,
        prompt: i64,
        completion: i64,
        cached: i64,
        created_at: i64,
    ) {
        db.insert_ollama_log(&OllamaLogInsert {
            request_id: request_id.to_string(),
            engine: "ollama".to_string(),
            model: model.to_string(),
            endpoint: "/api/chat".to_string(),
            prompt_tokens: prompt,
            completion_tokens: completion,
            cached_prompt_tokens: cached,
            created_at,
            duration_ms: Some(1),
            prompt_eval_duration_ns: None,
            eval_duration_ns: None,
            timing_source: None,
        })
        .expect("insert usage");
    }

    #[test]
    fn cache_rate_is_zero_safe_and_clamped() {
        assert_eq!(cache_hit_rate(50, 100), 0.5);
        assert_eq!(cache_hit_rate(120, 100), 1.0);
        assert_eq!(cache_hit_rate(-10, 100), 0.0);
        assert_eq!(cache_hit_rate(0, 0), 0.0);
    }

    #[test]
    fn aggregates_peak_context_and_sum_only_flow_tokens() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        run_migrations(&conn).expect("migrations");

        let base = local_midnight(Local::now().date_naive());
        for (request_id, model, prompt, completion, cached, offset) in [
            ("r1", "llama3.2", 1_000_i64, 100_i64, 0_i64, 10_i64),
            ("r2", "llama3.2", 2_000, 100, 1_500, 20),
            ("r3", "qwen2.5", 4_000, 200, 3_000, 30),
        ] {
            conn.execute(
                "INSERT INTO ollama_logs
                    (request_id, model, endpoint, prompt_tokens, completion_tokens,
                     cached_prompt_tokens, created_at, duration_ms)
                 VALUES (?1, ?2, '/api/chat', ?3, ?4, ?5, ?6, 1000)",
                params![request_id, model, prompt, completion, cached, base + offset],
            )
            .expect("insert usage row");
        }

        let totals = totals_since(&conn, 0).expect("totals");
        assert_eq!(totals.new_input_tokens, 2_500);
        assert_eq!(totals.output_tokens, 400);
        assert_eq!(totals.prompt_tokens, 7_000);
        assert_eq!(totals.cached_prompt_tokens, 4_500);
        assert_eq!(totals.requests, 3);
        assert_eq!(totals.peak_context_tokens, 4_000);
        assert_eq!(totals.latest_context_tokens, 4_000);
        assert_eq!(totals.latest_cached_input_tokens, 3_000);

        let models = models_since(&conn, 0).expect("models");
        assert_eq!(models.len(), 2);
        let llama = &models[0];
        assert_eq!(llama.model, "llama3.2");
        assert_eq!(llama.new_input_tokens, 1_500);
        assert_eq!(llama.output_tokens, 200);
        assert_eq!(llama.context_tokens, 2_000);
        assert_eq!(llama.cached_input_tokens, 1_500);
        assert_eq!(llama.total_tokens, 1_700);
        assert!((llama.cache_hit_rate - 0.5).abs() < 1e-9);

        let qwen = &models[1];
        assert_eq!(qwen.model, "qwen2.5");
        assert_eq!(qwen.new_input_tokens, 1_000);
        assert_eq!(qwen.context_tokens, 4_000);
        assert_eq!(qwen.cached_input_tokens, 3_000);
        assert_eq!(qwen.total_tokens, 1_200);
        assert!((qwen.cache_hit_rate - 0.75).abs() < 1e-9);

        let daily = daily_since(&conn, 0).expect("daily");
        assert_eq!(daily.len(), 1);
        let day = &daily[0];
        assert_eq!(day.new_input_tokens, 2_500);
        assert_eq!(day.output_tokens, 400);
        assert_eq!(day.context_tokens, 4_000);
        assert_eq!(day.cached_input_tokens, 3_000);
        assert_eq!(day.context_processed_tokens, 7_000);
        assert_eq!(day.cached_processed_tokens, 4_500);
        assert_eq!(day.total_tokens, 2_900);
        assert_eq!(day.requests, 3);
        assert!((day.cache_hit_rate - 4_500.0 / 7_000.0).abs() < 1e-9);
    }

    #[test]
    fn peak_balance_uses_most_recent_topup_not_oldest() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("test.db")).expect("db");
        let samples = [
            (100, "50.00", "50.00"), // oldest top-up
            (200, "10.00", "10.00"), // spent down
            (300, "30.00", "30.00"), // most recent top-up
            (400, "27.00", "27.00"), // current (10% used of 30.00)
        ];
        for (ts, total, topped) in samples {
            db.insert_deepseek_balances(
                true,
                &[BalanceInfoInput {
                    currency: "USD".into(),
                    total_balance: total.into(),
                    granted_balance: Some("0.00".into()),
                    topped_up_balance: Some(topped.into()),
                }],
                ts,
            )
            .expect("insert");
        }
        let snap = db
            .snapshot()
            .expect("snapshot")
            .latest_balance
            .expect("latest");
        assert_eq!(snap.total_balance, "27.00");
        assert_eq!(snap.peak_balance.as_deref(), Some("30.00"));
    }

    #[test]
    fn balance_history_filters_by_currency_and_time() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        run_migrations(&conn).expect("migrations");

        for (currency, balance, at) in [
            ("USD", "10.00", 100_i64),
            ("USD", "9.00", 200),
            ("CNY", "70.00", 250),
            ("USD", "8.00", 300),
        ] {
            conn.execute(
                "INSERT INTO deepseek_balances
                    (is_available, balance, currency, granted_balance, topped_up_balance, created_at)
                 VALUES (1, ?1, ?2, NULL, NULL, ?3)",
                params![balance, currency, at],
            )
            .expect("insert balance");
        }

        let rows = balance_history(&conn, "USD", 100, 300).expect("balance history");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].total_balance, "10.00");
        assert_eq!(rows[1].total_balance, "9.00");
    }

    #[test]
    fn maintenance_preserves_all_historical_samples() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let now = chrono::Utc::now().timestamp();
        let over_two_years_old = now - 2 * 365 * 24 * 60 * 60 - 60;

        let sample = |balance: &str| {
            vec![BalanceInfoInput {
                currency: "CNY".to_string(),
                total_balance: balance.to_string(),
                granted_balance: None,
                topped_up_balance: None,
            }]
        };

        db.insert_deepseek_balances(true, &sample("1.00"), over_two_years_old)
            .expect("old balance");
        db.insert_deepseek_balances(true, &sample("2.00"), now)
            .expect("fresh balance");
        db.claude_insert_limit_sample(&crate::models::ClaudeLimitWindowStored {
            window_kind: "five_hour".to_string(),
            used_percent: 25.0,
            resets_at: Some(over_two_years_old + 18_000),
            source: "exact".to_string(),
            status: "ok".to_string(),
            plan_label: None,
            sampled_at: over_two_years_old,
        })
        .expect("old claude limit sample");

        let pruned = db.run_maintenance(now).expect("maintenance");
        assert_eq!(pruned, 0, "no historical samples should be pruned");

        let history = db
            .balance_history("CNY", over_two_years_old - 10, now + 10)
            .expect("balance history");
        assert_eq!(history.len(), 2);

        let cleared = db.clear_usage_data().expect("clear");
        assert_eq!(cleared.deepseek_balances, 2);
        assert_eq!(cleared.claude_limit_samples, 1);
    }

    #[test]
    fn deleting_a_legacy_secret_scrubs_the_database_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("tokenflow.db");
        const SECRET: &str = "sk-test-plaintext-secret";

        {
            let db = Db::open(&path).expect("database");
            db.set_setting("deepseek_api_key", SECRET)
                .expect("set legacy key");
            db.delete_setting_secure("deepseek_api_key")
                .expect("secure delete");
            assert!(db
                .get_setting("deepseek_api_key")
                .expect("read legacy key")
                .is_none());
        }

        for candidate in [path.clone(), path.with_extension("db-wal")] {
            if let Ok(bytes) = std::fs::read(&candidate) {
                assert!(
                    !contains_bytes(&bytes, SECRET.as_bytes()),
                    "secret remained in {}",
                    candidate.display()
                );
            }
        }
    }

    fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[test]
    fn migrations_add_cached_prompt_column() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        run_migrations(&conn).expect("migrations");

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        // One migration per SQL file in `MIGRATIONS`; 0013 added the Mistral
        // hourly usage table for the usage card chart.
        assert_eq!(version, 13);

        let mut stmt = conn
            .prepare("PRAGMA table_info(ollama_logs)")
            .expect("table info");
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .expect("columns")
            .map(Result::unwrap)
            .collect();

        assert!(columns.iter().any(|column| column == "engine"));

        assert!(columns
            .iter()
            .any(|column| column == "cached_prompt_tokens"));
        assert!(columns
            .iter()
            .any(|column| column == "prompt_eval_duration_ns"));
        assert!(columns.iter().any(|column| column == "eval_duration_ns"));
        assert!(columns.iter().any(|column| column == "timing_source"));

        let mut index_stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND name = ?1")
            .expect("index info");
        let has_index: bool = index_stmt
            .query_row(params!["idx_ollama_logs_model_created_at"], |row| {
                Ok(row.get::<_, String>(0)? == "idx_ollama_logs_model_created_at")
            })
            .unwrap_or(false);
        assert!(has_index, "model/created_at index exists");
    }

    #[test]
    fn insert_ollama_log_shortens_model_names_for_all_engines() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let now = Local::now().timestamp();

        for (request_id, engine, model) in [
            (
                "r1",
                "magnitude",
                "hf:nvidia/NVIDIA-Nemotron-3.5-Bolt-E4B-4GB/Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf",
            ),
            ("r2", "vllm", "Qwen/Qwen3-0.6B"),
            ("r3", "ollama", "gemma3:1b"),
        ] {
            assert!(db
                .insert_ollama_log(&OllamaLogInsert {
                    request_id: request_id.to_string(),
                    engine: engine.to_string(),
                    model: model.to_string(),
                    endpoint: "/v1/chat/completions".to_string(),
                    prompt_tokens: 10,
                    completion_tokens: 5,
                    cached_prompt_tokens: 0,
                    created_at: now,
                    duration_ms: Some(1),
                    prompt_eval_duration_ns: None,
                    eval_duration_ns: None,
                    timing_source: None,
                })
                .expect("insert"));
        }

        let conn = Connection::open(dir.path().join("tokenflow.db")).expect("reopen");
        let mut stmt = conn
            .prepare("SELECT request_id, model FROM ollama_logs ORDER BY request_id")
            .expect("select models");
        let models: Vec<(String, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("models")
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            models,
            vec![
                (
                    "r1".to_string(),
                    "Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf".to_string()
                ),
                ("r2".to_string(), "Qwen3-0.6B".to_string()),
                ("r3".to_string(), "gemma3:1b".to_string()),
            ]
        );
    }

    #[test]
    fn migration_shortens_existing_model_names() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        // Apply migrations 1..=7 only, leaving the schema at the version that
        // predates the model-name normalization.
        for (index, sql) in super::MIGRATIONS.iter().take(7).enumerate() {
            conn.execute_batch(sql).expect("partial migration");
            conn.execute_batch(&format!("PRAGMA user_version = {};", index + 1))
                .expect("user_version");
        }
        for (request_id, engine, model) in [
            (
                "r1",
                "magnitude",
                "hf:nvidia/NVIDIA-Nemotron-3.5-Bolt-E4B-4GB/Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf",
            ),
            ("r2", "vllm", "Qwen/Qwen3-0.6B"),
            ("r3", "ollama", "gemma3:1b"),
            ("r4", "ollama", "org/trailing/"),
        ] {
            conn.execute(
                "INSERT INTO ollama_logs (request_id, engine, model, endpoint, prompt_tokens, completion_tokens, created_at)
                 VALUES (?1, ?2, ?3, '/v1/chat/completions', 10, 5, 100)",
                params![request_id, engine, model],
            )
            .expect("legacy row");
        }

        run_migrations(&conn).expect("migration 0008");

        let mut stmt = conn
            .prepare("SELECT request_id, model FROM ollama_logs ORDER BY request_id")
            .expect("select models");
        let models: Vec<(String, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("models")
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            models,
            vec![
                (
                    "r1".to_string(),
                    "Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf".to_string()
                ),
                ("r2".to_string(), "Qwen3-0.6B".to_string()),
                ("r3".to_string(), "gemma3:1b".to_string()),
                // A trailing slash has no last segment; the row is unchanged.
                ("r4".to_string(), "org/trailing/".to_string()),
            ]
        );
    }

    #[test]
    fn copilot_migration_creates_usage_limits_and_billing_tables() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        run_migrations(&conn).expect("migrations");

        for table in [
            "copilot_turns",
            "copilot_file_state",
            "copilot_limit_windows",
            "copilot_limits_samples",
            "copilot_limits_state",
            "copilot_sync",
            "copilot_credit_balances",
            "copilot_billing_sync",
        ] {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    params![table],
                    |row| row.get(0),
                )
                .expect("table lookup");
            assert_eq!(count, 1, "table {table} exists after migration 0007");
        }

        // The dedup key must be unique so turns recorded in multiple sources
        // (events.jsonl + session-store.db) never double-count.
        conn.execute(
            "INSERT INTO copilot_turns (dedup_key, source_kind, session_id, project_key, model, created_at, inserted_at)
             VALUES ('turn-1', 'vscode', 'sess', 'proj', 'gpt-4o', 1, 1)",
            [],
        )
        .expect("first insert");
        let duplicate = conn.execute(
            "INSERT INTO copilot_turns (dedup_key, source_kind, session_id, project_key, model, created_at, inserted_at)
             VALUES ('turn-1', 'cli-state', 'sess', 'proj', 'gpt-4o', 1, 1)",
            [],
        );
        assert!(duplicate.is_err(), "dedup_key must be unique");
    }

    #[test]
    fn antigravity_gemini_migration_creates_usage_and_limits_tables() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        run_migrations(&conn).expect("migrations");

        for table in [
            "antigravity_turns",
            "antigravity_file_state",
            "antigravity_limit_windows",
            "antigravity_limits_samples",
            "antigravity_limits_state",
            "antigravity_sync",
            "gemini_turns",
            "gemini_file_state",
            "gemini_limit_windows",
            "gemini_limits_samples",
            "gemini_limits_state",
            "gemini_sync",
        ] {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    params![table],
                    |row| row.get(0),
                )
                .expect("table lookup");
            assert_eq!(count, 1, "table {table} exists after migration 0009");
        }

        // The dedup key must be unique so overlapping discovery roots never
        // double-count the same response.
        conn.execute(
            "INSERT INTO antigravity_turns (dedup_key, source_kind, session_id, project_key, model, created_at, inserted_at)
             VALUES ('ag:resp:x', 'app', 'sess', 'proj', 'gemini-3', 1, 1)",
            [],
        )
        .expect("first insert");
        let duplicate = conn.execute(
            "INSERT INTO gemini_turns (dedup_key, source_kind, session_id, project_key, model, created_at, inserted_at)
             VALUES ('gm:s:1', 'cli-json', 'sess', 'proj', 'gemini-2.5-pro', 1, 1)",
            [],
        );
        assert!(duplicate.is_ok(), "gemini insert works");
        let duplicate_ag = conn.execute(
            "INSERT INTO antigravity_turns (dedup_key, source_kind, session_id, project_key, model, created_at, inserted_at)
             VALUES ('ag:resp:x', 'cli', 'sess', 'proj', 'gemini-3', 1, 1)",
            [],
        );
        assert!(
            duplicate_ag.is_err(),
            "antigravity dedup_key must be unique"
        );

        // The file-state watermark must default last_gen_idx to -1.
        conn.execute(
            "INSERT INTO antigravity_file_state (path, source_kind) VALUES ('/x/y.db', 'app')",
            [],
        )
        .expect("file state");
        let last_gen_idx: i64 = conn
            .query_row(
                "SELECT last_gen_idx FROM antigravity_file_state WHERE path = '/x/y.db'",
                [],
                |row| row.get(0),
            )
            .expect("last_gen_idx");
        assert_eq!(last_gen_idx, -1);
    }

    #[test]
    fn opencode_migration_creates_usage_limits_and_billing_tables() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        run_migrations(&conn).expect("migrations");

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        assert_eq!(version, 13, "all migrations must set user_version");

        for table in [
            "opencode_turns",
            "opencode_file_state",
            "opencode_limit_windows",
            "opencode_limits_samples",
            "opencode_limits_state",
            "opencode_sync",
            "opencode_credit_balances",
            "opencode_billing_sync",
        ] {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    params![table],
                    |row| row.get(0),
                )
                .expect("table lookup");
            assert_eq!(count, 1, "table {table} exists after migration 0010");
        }

        // The dedup key must be unique so re-scans of the same opencode.db
        // never double-count a turn.
        conn.execute(
            "INSERT INTO opencode_turns (dedup_key, source_kind, session_id, project_key, model, created_at, inserted_at)
             VALUES ('opencode:sess:msg', 'v2', 'sess', 'proj', 'grok-code', 1, 1)",
            [],
        )
        .expect("first insert");
        let duplicate = conn.execute(
            "INSERT INTO opencode_turns (dedup_key, source_kind, session_id, project_key, model, created_at, inserted_at)
             VALUES ('opencode:sess:msg', 'v1', 'sess', 'proj', 'grok-code', 1, 1)",
            [],
        );
        assert!(duplicate.is_err(), "opencode dedup_key must be unique");

        // The file-state watermark must default last_seq to -1.
        conn.execute(
            "INSERT INTO opencode_file_state (path, source_kind) VALUES ('/x/opencode.db', 'v2')",
            [],
        )
        .expect("file state");
        let last_seq: i64 = conn
            .query_row(
                "SELECT last_seq FROM opencode_file_state WHERE path = '/x/opencode.db'",
                [],
                |row| row.get(0),
            )
            .expect("last_seq");
        assert_eq!(last_seq, -1);
    }

    #[test]
    fn opencode_maintenance_prunes_only_opencode_samples_after_90_days() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let now = chrono::Utc::now().timestamp();
        let over_90_days_old = now - 91 * 86_400;

        db.opencode_insert_credit_balance(&OpenCodeCreditBalanceInsert {
            is_available: true,
            source: "oauth".to_string(),
            billing_mode: "prepaid".to_string(),
            mode: "pay-as-you-go".to_string(),
            org_id: None,
            org_name: None,
            currency: "USD".to_string(),
            balance_usd: "1.25".to_string(),
            credit_limit_usd: None,
            available_usd: None,
            sample_at: over_90_days_old,
        })
        .expect("old balance");
        db.opencode_insert_credit_balance(&OpenCodeCreditBalanceInsert {
            is_available: true,
            source: "oauth".to_string(),
            billing_mode: "prepaid".to_string(),
            mode: "pay-as-you-go".to_string(),
            org_id: None,
            org_name: None,
            currency: "USD".to_string(),
            balance_usd: "0.00".to_string(),
            credit_limit_usd: None,
            available_usd: None,
            sample_at: now,
        })
        .expect("fresh balance");
        let window = OpenCodeLimitWindowStored {
            window_id: "five_hour".to_string(),
            window_kind: "five_hour".to_string(),
            label: "5 hours".to_string(),
            sort_order: 0,
            window_secs: 18_000,
            used_percent: 12.5,
            resets_at: Some(over_90_days_old + 18_000),
            reset_description: None,
            show_meter: true,
            source: "zen_api".to_string(),
            status: "ok".to_string(),
            sampled_at: over_90_days_old,
        };
        db.opencode_insert_limit_sample(&window)
            .expect("old limit sample");

        let pruned = db.run_maintenance(now).expect("maintenance");
        assert_eq!(pruned, 2, "one credit + one limit sample pruned");

        let latest = db
            .opencode_latest_credit_balance()
            .expect("latest balance")
            .expect("a balance row remains");
        assert_eq!(latest.balance_usd, "0.00");

        let history = db
            .opencode_credit_balance_history(over_90_days_old - 10, now + 10)
            .expect("balance history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].total_balance, "0.00");
    }

    #[test]
    fn mistral_migration_creates_usage_limits_and_billing_tables() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        run_migrations(&conn).expect("migrations");

        for table in [
            "mistral_turns",
            "mistral_file_state",
            "mistral_limit_windows",
            "mistral_limits_samples",
            "mistral_limits_state",
            "mistral_sync",
            "mistral_balances",
            "mistral_billing_sync",
            "mistral_hourly_usage",
        ] {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    params![table],
                    |row| row.get(0),
                )
                .expect("table lookup");
            assert_eq!(count, 1, "table {table} exists after migration 0012");
        }

        // The dedup key must be unique so a re-scan of the same Vibe session
        // never double-counts a turn.
        conn.execute(
            "INSERT INTO mistral_turns (dedup_key, source_kind, session_id, project_key, model, created_at, updated_at, inserted_at)
             VALUES ('mistral:session:sess', 'vibe_v3', 'sess', 'proj', 'mistral-large', 1, 1, 1)",
            [],
        )
        .expect("first insert");
        let duplicate = conn.execute(
            "INSERT INTO mistral_turns (dedup_key, source_kind, session_id, project_key, model, created_at, updated_at, inserted_at)
             VALUES ('mistral:session:sess', 'vibe_v2', 'sess', 'proj', 'mistral-large', 1, 1, 1)",
            [],
        );
        assert!(duplicate.is_err(), "mistral dedup_key must be unique");

        // File-state scan counters must default to zero with no missing marker.
        conn.execute(
            "INSERT INTO mistral_file_state (path, source_kind) VALUES ('/x/vibe.db', 'vibe_v3')",
            [],
        )
        .expect("file state");
        let (size, mtime, last_scanned_at, parse_errors, missing_since): (
            i64,
            i64,
            i64,
            i64,
            Option<i64>,
        ) = conn
            .query_row(
                "SELECT size, mtime, last_scanned_at, parse_errors, missing_since
                 FROM mistral_file_state WHERE path = '/x/vibe.db'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .expect("file state row");
        assert_eq!((size, mtime, last_scanned_at, parse_errors), (0, 0, 0, 0));
        assert_eq!(missing_since, None);
    }

    #[test]
    fn mistral_maintenance_prunes_only_mistral_samples_after_90_days() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let now = chrono::Utc::now().timestamp();
        let over_90_days_old = now - 91 * 86_400;

        let balance = |sample_at: i64| crate::models::MistralBalanceSnapshot {
            is_available: true,
            currency: "EUR".to_string(),
            has_standard_access: true,
            sample_at,
            ..Default::default()
        };
        db.insert_mistral_balance(&balance(over_90_days_old))
            .expect("old balance");
        db.insert_mistral_balance(&balance(now))
            .expect("fresh balance");

        let window = crate::models::MistralLimitWindowStored {
            window_id: "vibe_5h".to_string(),
            window_kind: "five_hour".to_string(),
            scope: "vibe".to_string(),
            label: "5 hours".to_string(),
            sort_order: 0,
            window_secs: 18_000,
            used_percent: 12.5,
            used_amount: None,
            limit_amount: None,
            currency: None,
            counts_for: None,
            resets_at: Some(over_90_days_old + 18_000),
            reset_description: None,
            show_meter: true,
            source: "standard_api".to_string(),
            status: "ok".to_string(),
            sampled_at: over_90_days_old,
        };
        db.mistral_insert_limit_sample(&window)
            .expect("old limit sample");
        db.mistral_insert_limit_sample(&crate::models::MistralLimitWindowStored {
            sampled_at: now,
            ..window.clone()
        })
        .expect("fresh limit sample");

        // Usage turns are historical and must never be pruned.
        db.mistral_upsert_turn(&crate::models::MistralTurnInsert {
            dedup_key: "mistral:session:old".to_string(),
            source_kind: "vibe_v3".to_string(),
            session_id: "old".to_string(),
            session_title: None,
            project_key: "proj".to_string(),
            project_path: None,
            project_label: None,
            model: "mistral-large".to_string(),
            created_at: over_90_days_old,
            updated_at: over_90_days_old,
            input_tokens: 10,
            output_tokens: 5,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: 0.0,
            priced: true,
            pricing_version: 1,
            source_path: None,
        })
        .expect("old turn");

        let pruned = db.run_maintenance(now).expect("maintenance");
        assert_eq!(pruned, 2, "one balance + one limit sample pruned");

        let latest = db
            .latest_mistral_balance()
            .expect("latest balance")
            .expect("a balance row remains");
        assert_eq!(latest.sample_at, now);

        let cleared = db.clear_usage_data().expect("clear");
        assert_eq!(cleared.mistral_turns, 1, "turn survived maintenance");
        assert_eq!(cleared.mistral_limit_samples, 1, "fresh sample survived");
        assert_eq!(cleared.mistral_balances, 1);
    }

    #[test]
    fn mistral_usage_range_zero_fills_hour_and_day_buckets() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");

        let yesterday =
            local_midnight(chrono::Local::now().date_naive() + chrono::Duration::days(-1));
        let today = local_midnight(chrono::Local::now().date_naive());

        // Two deltas accumulate into the same hour; a third lands the next day.
        db.mistral_record_hourly_delta("s1", yesterday + 3600, 10, 5, 1, 2)
            .expect("first delta");
        db.mistral_record_hourly_delta("s1", yesterday + 3600, 7, 3, 0, 0)
            .expect("second delta");
        db.mistral_record_hourly_delta("s2", today + 7200, 1, 1, 0, 0)
            .expect("next-day delta");

        let until = today + 86_400;
        let hours = db
            .mistral_usage_range(yesterday, until, "hour")
            .expect("hour range");
        assert_eq!(hours.bucket, "hour");
        assert_eq!(hours.buckets.len(), 48);
        assert_eq!(
            hours.buckets[1].total_tokens, 28,
            "deltas accumulate per hour"
        );
        assert_eq!(hours.buckets[26].total_tokens, 2);
        assert_eq!(hours.buckets[0].total_tokens, 0, "zero-filled");

        let days = db
            .mistral_usage_range(yesterday, until, "day")
            .expect("day range");
        assert_eq!(days.buckets.len(), 2);
        assert_eq!(days.buckets[0].total_tokens, 28);
        assert_eq!(days.buckets[1].total_tokens, 2);
    }

    #[test]
    fn mistral_balance_history_uses_credential_priority() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let now = chrono::Utc::now().timestamp();

        fn insert_balance_sample(
            db: &Db,
            sample_at: i64,
            build: impl FnOnce(&mut crate::models::MistralBalanceSnapshot),
        ) {
            let mut snapshot = crate::models::MistralBalanceSnapshot {
                currency: "EUR".to_string(),
                sample_at,
                ..Default::default()
            };
            build(&mut snapshot);
            db.insert_mistral_balance(&snapshot)
                .expect("balance sample");
        }

        // Admin-only sample: only the spending-cap spend is present.
        insert_balance_sample(&db, now - 300, |snapshot| {
            snapshot.has_admin_access = true;
            snapshot.admin_cap_used = Some(7.5);
        });
        // Admin cap set: the trend is the remaining pool, not the spend.
        insert_balance_sample(&db, now - 250, |snapshot| {
            snapshot.has_admin_access = true;
            snapshot.admin_cap_limit = Some(20.0);
            snapshot.admin_cap_used = Some(7.5);
        });
        // Budget beats admin cap.
        insert_balance_sample(&db, now - 200, |snapshot| {
            snapshot.has_standard_access = true;
            snapshot.api_budget_initial = Some(20.0);
            snapshot.api_budget_remaining = Some(12.5);
            snapshot.admin_cap_used = Some(3.0);
        });
        // Vibe budget beats wallet/admin but loses to the API budget.
        insert_balance_sample(&db, now - 150, |snapshot| {
            snapshot.has_standard_access = true;
            snapshot.vibe_budget_remaining = Some(8.0);
            snapshot.wallet_credits_remaining = Some(40.0);
            snapshot.admin_cap_used = Some(1.0);
        });
        insert_balance_sample(&db, now - 140, |snapshot| {
            snapshot.has_standard_access = true;
            snapshot.api_budget_initial = Some(20.0);
            snapshot.api_budget_remaining = Some(12.5);
            snapshot.vibe_budget_remaining = Some(8.0);
        });
        // A $0 API budget (Free plan) never outranks the Vibe budget.
        insert_balance_sample(&db, now - 130, |snapshot| {
            snapshot.has_standard_access = true;
            snapshot.api_budget_initial = Some(0.0);
            snapshot.api_budget_remaining = Some(0.0);
            snapshot.vibe_budget_remaining = Some(8.0);
        });
        // Wallet credits beat admin when no budget pool exists.
        insert_balance_sample(&db, now - 100, |snapshot| {
            snapshot.has_cookie_access = true;
            snapshot.wallet_credits_remaining = Some(40.0);
            snapshot.admin_cap_used = Some(1.0);
        });
        // Nothing available: renders as zero.
        insert_balance_sample(&db, now - 50, |_snapshot| {});

        let history = db
            .mistral_balance_history(now - 400, now + 10)
            .expect("balance history");
        assert_eq!(history.len(), 8);
        assert_eq!(history[0].total_balance, "7.5000"); // admin spend (no cap)
        assert_eq!(history[1].total_balance, "12.5000"); // admin remaining
        assert_eq!(history[2].total_balance, "12.5000"); // API beats admin
        assert_eq!(history[3].total_balance, "8.0000"); // vibe beats wallet
        assert_eq!(history[4].total_balance, "12.5000"); // API beats vibe
        assert_eq!(history[5].total_balance, "8.0000"); // $0 API → vibe
        assert_eq!(history[6].total_balance, "40.0000"); // wallet beats admin
        assert_eq!(history[7].total_balance, "0");
    }

    #[test]
    fn opencode_zero_and_negative_balances_round_trip() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let now = chrono::Utc::now().timestamp();

        let sample = |balance: &str, at: i64| OpenCodeCreditBalanceInsert {
            is_available: true,
            source: "oauth".to_string(),
            billing_mode: "prepaid".to_string(),
            mode: "pay-as-you-go".to_string(),
            org_id: Some("org_1".to_string()),
            org_name: Some("Example Org".to_string()),
            currency: "USD".to_string(),
            balance_usd: balance.to_string(),
            credit_limit_usd: None,
            available_usd: None,
            sample_at: at,
        };
        db.opencode_insert_credit_balance(&sample("0.00", now - 3600))
            .expect("zero balance");
        db.opencode_insert_credit_balance(&sample("-12.34", now))
            .expect("negative balance");

        let latest = db
            .opencode_latest_credit_balance()
            .expect("latest balance")
            .expect("a balance row exists");
        assert_eq!(latest.balance_usd, "-12.34");
        assert_eq!(latest.org_name.as_deref(), Some("Example Org"));

        let history = db
            .opencode_credit_balance_history(now - 7200, now + 10)
            .expect("balance history");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].total_balance, "0.00");
        assert_eq!(history[1].total_balance, "-12.34");
    }

    #[test]
    fn opencode_last_topup_peak_detects_balance_jump() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let now = chrono::Utc::now().timestamp();

        let sample = |balance: &str, at: i64| OpenCodeCreditBalanceInsert {
            is_available: true,
            source: "oauth".to_string(),
            billing_mode: "prepaid".to_string(),
            mode: "pay-as-you-go".to_string(),
            org_id: None,
            org_name: None,
            currency: "USD".to_string(),
            balance_usd: balance.to_string(),
            credit_limit_usd: None,
            available_usd: None,
            sample_at: at,
        };
        // Pre-top-up balance, a top-up to 25.00, then partial consumption.
        db.opencode_insert_credit_balance(&sample("10.00", now - 7200))
            .expect("pre top-up");
        db.opencode_insert_credit_balance(&sample("25.00", now - 3600))
            .expect("post top-up");
        db.opencode_insert_credit_balance(&sample("18.00", now))
            .expect("current");

        // The jump from 10.00 to 25.00 bounds the current cycle: the peak is
        // 25.00, not the pre-top-up balance.
        assert_eq!(
            db.opencode_last_topup_peak("18.00").expect("peak"),
            Some("25.00".to_string())
        );

        // Without any jump the peak is the max of the cycle; a zero balance
        // with no positive history reports no peak.
        let dir2 = tempfile::tempdir().expect("temp dir 2");
        let db2 = Db::open(&dir2.path().join("tokenflow.db")).expect("database");
        assert_eq!(db2.opencode_last_topup_peak("0.00").expect("peak"), None);
        db2.opencode_insert_credit_balance(&sample("18.00", now - 3600))
            .expect("older sample");
        db2.opencode_insert_credit_balance(&sample("12.00", now))
            .expect("newer sample");
        assert_eq!(
            db2.opencode_last_topup_peak("12.00").expect("peak"),
            Some("18.00".to_string())
        );
    }

    #[test]
    fn tokens_per_sec_guard_requires_positive_tokens_and_duration() {
        assert_eq!(tokens_per_sec(Some(100), Some(1_000_000_000)), Some(100.0));
        assert_eq!(tokens_per_sec(Some(0), Some(1_000_000_000)), None);
        assert_eq!(tokens_per_sec(Some(100), Some(0)), None);
        assert_eq!(tokens_per_sec(Some(-5), Some(1_000_000_000)), None);
        assert_eq!(tokens_per_sec(Some(100), None), None);
        assert_eq!(tokens_per_sec(None, Some(1_000_000_000)), None);
        // 200 tokens over 2 s is 100 tok/s; a naive per-row mean would differ.
        assert_eq!(tokens_per_sec(Some(200), Some(2_000_000_000)), Some(100.0));
    }

    struct TimedRow {
        prompt: i64,
        completion: i64,
        cached: i64,
        prompt_ns: Option<i64>,
        eval_ns: Option<i64>,
        source: &'static str,
    }

    fn insert_timed_usage(
        conn: &Connection,
        request_id: &str,
        model: &str,
        created_at: i64,
        row: TimedRow,
    ) {
        conn.execute(
            "INSERT INTO ollama_logs
                (request_id, model, endpoint, prompt_tokens, completion_tokens,
                 cached_prompt_tokens, created_at, duration_ms,
                 prompt_eval_duration_ns, eval_duration_ns, timing_source)
             VALUES (?1, ?2, '/api/chat', ?3, ?4, ?5, ?6, 1000, ?7, ?8, ?9)",
            params![
                request_id,
                model,
                row.prompt,
                row.completion,
                row.cached,
                created_at,
                row.prompt_ns,
                row.eval_ns,
                row.source
            ],
        )
        .expect("insert timed usage row");
    }

    #[test]
    fn totals_since_aggregates_native_and_estimated_separately() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        run_migrations(&conn).expect("migrations");
        let base = local_midnight(Local::now().date_naive());

        // Native row: 100 completion tokens in 1 s -> 100 tok/s gen.
        // Prefill: 1000 prompt, 500 cached -> 500 uncached tokens in 2 s -> 250 tok/s.
        insert_timed_usage(
            &conn,
            "n1",
            "llama",
            base + 10,
            TimedRow {
                prompt: 1000,
                completion: 100,
                cached: 500,
                prompt_ns: Some(2_000_000_000),
                eval_ns: Some(1_000_000_000),
                source: "native",
            },
        );
        // Native row: 200 completion tokens in 2 s (unequal, so a naive mean
        // of the per-row rates would not equal the time-weighted aggregate).
        insert_timed_usage(
            &conn,
            "n2",
            "llama",
            base + 20,
            TimedRow {
                prompt: 1000,
                completion: 200,
                cached: 0,
                prompt_ns: Some(4_000_000_000),
                eval_ns: Some(2_000_000_000),
                source: "native",
            },
        );
        // Estimated row: 50 completion tokens in 1 s.
        insert_timed_usage(
            &conn,
            "e1",
            "llama",
            base + 30,
            TimedRow {
                prompt: 1000,
                completion: 50,
                cached: 100,
                prompt_ns: Some(2_000_000_000),
                eval_ns: Some(1_000_000_000),
                source: "estimated",
            },
        );
        // Untimed row: counted in requests but excluded from speed.
        insert_timed_usage(
            &conn,
            "u1",
            "llama",
            base + 40,
            TimedRow {
                prompt: 1000,
                completion: 100,
                cached: 0,
                prompt_ns: None,
                eval_ns: None,
                source: "",
            },
        );

        let totals = totals_since(&conn, 0).expect("totals");
        assert_eq!(totals.requests, 4);

        // Native generation: (100 + 200) tokens / (1 s + 2 s) = 100 tok/s.
        assert!((totals.native_eval_tokens, totals.native_eval_ns) == (300, 3_000_000_000));
        // Native prefill: (500 + 1000) tokens / (2 s + 4 s) = 250 tok/s.
        assert!((totals.native_prefill_tokens, totals.native_prefill_ns) == (1_500, 6_000_000_000));
        assert_eq!(totals.native_requests, 2);

        // Estimated generation: 50 / 1 s = 50 tok/s. Never blended with native.
        assert!((totals.estimated_eval_tokens, totals.estimated_eval_ns) == (50, 1_000_000_000));
        // Estimated prefill: 900 / 2 s.
        assert!(
            (totals.estimated_prefill_tokens, totals.estimated_prefill_ns) == (900, 2_000_000_000)
        );
        assert_eq!(totals.estimated_requests, 1);

        // The mapped Totals speeds use the same time-weighted math.
        let gen = tokens_per_sec(Some(totals.native_eval_tokens), Some(totals.native_eval_ns));
        assert_eq!(gen, Some(100.0));
        let prefill = tokens_per_sec(
            Some(totals.native_prefill_tokens),
            Some(totals.native_prefill_ns),
        );
        assert_eq!(prefill, Some(250.0));
    }

    #[test]
    fn speed_summary_uses_half_open_window_and_keeps_sources_separate() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let since = 1_000_000;
        let until = 2_000_000;

        {
            let conn = db.lock();
            // Native: 100 tokens / 1 s.
            insert_timed_usage(
                &conn,
                "n1",
                "llama",
                since + 10,
                TimedRow {
                    prompt: 1000,
                    completion: 100,
                    cached: 500,
                    prompt_ns: Some(2_000_000_000),
                    eval_ns: Some(1_000_000_000),
                    source: "native",
                },
            );
            // Native: 200 tokens / 2 s (unequal, so weighting must hold).
            insert_timed_usage(
                &conn,
                "n2",
                "llama",
                since + 20,
                TimedRow {
                    prompt: 1000,
                    completion: 200,
                    cached: 0,
                    prompt_ns: Some(4_000_000_000),
                    eval_ns: Some(2_000_000_000),
                    source: "native",
                },
            );
            // Estimated: 50 tokens / 1 s, never blended with native.
            insert_timed_usage(
                &conn,
                "e1",
                "llama",
                since + 30,
                TimedRow {
                    prompt: 1000,
                    completion: 50,
                    cached: 100,
                    prompt_ns: Some(2_000_000_000),
                    eval_ns: Some(1_000_000_000),
                    source: "estimated",
                },
            );
            // Untimed: counted in requests but excluded from speed.
            insert_timed_usage(
                &conn,
                "u1",
                "llama",
                since + 40,
                TimedRow {
                    prompt: 1000,
                    completion: 100,
                    cached: 0,
                    prompt_ns: None,
                    eval_ns: None,
                    source: "",
                },
            );
            // At `until` and before `since`: both excluded (half-open window).
            insert_timed_usage(
                &conn,
                "out",
                "llama",
                until,
                TimedRow {
                    prompt: 1000,
                    completion: 999,
                    cached: 0,
                    prompt_ns: Some(1_000_000_000),
                    eval_ns: Some(1_000_000_000),
                    source: "native",
                },
            );
            insert_timed_usage(
                &conn,
                "before",
                "llama",
                since - 1,
                TimedRow {
                    prompt: 1000,
                    completion: 999,
                    cached: 0,
                    prompt_ns: Some(1_000_000_000),
                    eval_ns: Some(1_000_000_000),
                    source: "native",
                },
            );
        }

        let summary = db.speed_summary(since, until).expect("speed summary");
        assert_eq!(summary.since, since);
        assert_eq!(summary.until, until);
        // Only the four in-window rows count; the untimed one is included.
        assert_eq!(summary.requests, 4);
        // Native gen: (100 + 200) / (1 s + 2 s) = 100 tok/s.
        assert_eq!(summary.generation_tokens_per_sec, Some(100.0));
        // Native prefill: (500 + 1000) / (2 s + 4 s) = 250 tok/s.
        assert_eq!(summary.prefill_tokens_per_sec, Some(250.0));
        // Estimated stays separate: 50 / 1 s, 900 / 2 s.
        assert_eq!(summary.estimated_generation_tokens_per_sec, Some(50.0));
        assert_eq!(summary.estimated_prefill_tokens_per_sec, Some(450.0));
        assert_eq!(summary.timed_requests, 2);
        assert_eq!(summary.estimated_requests, 1);
    }

    #[test]
    fn model_performance_returns_every_model_with_speed_and_last_seen() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let now = Local::now().timestamp();
        let old = now - (40 * 24 * 60 * 60); // outside the 30-day range

        {
            let conn = db.lock();
            // Active native model.
            insert_timed_usage(
                &conn,
                "a1",
                "llama3.2",
                now - 3600,
                TimedRow {
                    prompt: 1000,
                    completion: 100,
                    cached: 0,
                    prompt_ns: Some(2_000_000_000),
                    eval_ns: Some(1_000_000_000),
                    source: "native",
                },
            );
            // Estimated-only model (native speeds null, estimated set).
            insert_timed_usage(
                &conn,
                "b1",
                "qwen2.5",
                now - 7200,
                TimedRow {
                    prompt: 1000,
                    completion: 50,
                    cached: 100,
                    prompt_ns: Some(2_000_000_000),
                    eval_ns: Some(1_000_000_000),
                    source: "estimated",
                },
            );
            // Inactive model: only old usage, no timings.
            insert_timed_usage(
                &conn,
                "c1",
                "old-model",
                old,
                TimedRow {
                    prompt: 100,
                    completion: 10,
                    cached: 0,
                    prompt_ns: None,
                    eval_ns: None,
                    source: "",
                },
            );
        }

        let performance = db.model_performance().expect("performance");
        assert_eq!(performance.range_days, 30);
        assert_eq!(performance.models.len(), 3);

        let by_model: std::collections::HashMap<&str, &crate::models::ModelPerformanceEntry> =
            performance
                .models
                .iter()
                .map(|entry| (entry.model.as_str(), entry))
                .collect();

        let llama = by_model["llama3.2"];
        assert_eq!(llama.requests, 1);
        assert_eq!(llama.output_tokens, 100);
        assert_eq!(llama.new_input_tokens, 1000);
        assert_eq!(llama.total_tokens, 1100);
        assert_eq!(llama.timed_requests, 1);
        assert_eq!(llama.estimated_requests, 0);
        assert_eq!(llama.generation_tokens_per_sec, Some(100.0));
        assert_eq!(llama.prefill_tokens_per_sec, Some(500.0));
        assert!(llama.estimated_generation_tokens_per_sec.is_none());
        assert!(llama.last_seen_at > old);

        let qwen = by_model["qwen2.5"];
        assert_eq!(qwen.requests, 1);
        assert_eq!(qwen.timed_requests, 0);
        assert_eq!(qwen.estimated_requests, 1);
        assert!(qwen.generation_tokens_per_sec.is_none());
        assert_eq!(qwen.estimated_generation_tokens_per_sec, Some(50.0));

        let old_model = by_model["old-model"];
        assert_eq!(old_model.requests, 0, "no usage in the range");
        assert_eq!(old_model.total_tokens, 0);
        assert!(old_model.generation_tokens_per_sec.is_none());
        assert!(old_model.estimated_generation_tokens_per_sec.is_none());
        assert_eq!(old_model.last_seen_at, old, "all-time last seen");
    }

    #[test]
    fn recent_logs_expose_per_row_speed_and_timing_source() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        run_migrations(&conn).expect("migrations");
        let now = Local::now().timestamp();

        insert_timed_usage(
            &conn,
            "r1",
            "llama",
            now,
            TimedRow {
                prompt: 1000,
                completion: 100,
                cached: 250,
                prompt_ns: Some(2_000_000_000),
                eval_ns: Some(1_000_000_000),
                source: "native",
            },
        );
        // No timing data.
        insert_timed_usage(
            &conn,
            "r2",
            "llama",
            now - 5,
            TimedRow {
                prompt: 1000,
                completion: 100,
                cached: 0,
                prompt_ns: None,
                eval_ns: None,
                source: "",
            },
        );

        let logs = recent_logs(&conn, 10).expect("recent");
        assert_eq!(logs.len(), 2);

        let timed = &logs[0];
        assert_eq!(timed.timing_source, Some(TimingSource::Native));
        assert_eq!(timed.generation_tokens_per_sec, Some(100.0));
        // Prefill numerator is uncached: 1000 - 250 = 750 / 2 s = 375 tok/s.
        assert_eq!(timed.prefill_tokens_per_sec, Some(375.0));
        assert_eq!(timed.prompt_eval_duration_ms, Some(2000));
        assert_eq!(timed.eval_duration_ms, Some(1000));

        let untimed = &logs[1];
        assert_eq!(untimed.timing_source, None);
        assert_eq!(untimed.generation_tokens_per_sec, None);
        assert_eq!(untimed.prefill_tokens_per_sec, None);
        assert_eq!(untimed.prompt_eval_duration_ms, None);
        assert_eq!(untimed.eval_duration_ms, None);
    }

    #[test]
    fn day_detail_buckets_by_local_hour_and_weights_cache_rate() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        run_migrations(&conn).expect("migrations");

        // A fixed, non-DST-sensitive date so local wall-clock hours are stable.
        let day = chrono::NaiveDate::from_ymd_opt(2024, 1, 15).expect("valid date");
        let at = |hour: u32, minute: u32| {
            Local
                .with_ymd_and_hms(2024, 1, 15, hour, minute, 0)
                .single()
                .expect("unambiguous local time")
                .timestamp()
        };

        let insert =
            |request_id: &str, model: &str, prompt: i64, completion: i64, cached: i64, at: i64| {
                conn.execute(
                    "INSERT INTO ollama_logs
                    (request_id, model, endpoint, prompt_tokens, completion_tokens,
                     cached_prompt_tokens, created_at, duration_ms)
                 VALUES (?1, ?2, '/api/chat', ?3, ?4, ?5, ?6, 1000)",
                    params![request_id, model, prompt, completion, cached, at],
                )
                .expect("insert usage row");
            };

        // Two models across multiple hours; hour 9 holds two llama rows so the
        // per-hour grouping is exercised, and one model is absent from hour 9.
        insert("r1", "llama3.2", 1_000, 100, 0, at(9, 5));
        insert("r2", "llama3.2", 2_000, 100, 1_500, at(9, 40));
        insert("r3", "qwen2.5", 4_000, 200, 3_000, at(21, 10));
        insert("r4", "llama3.2", 500, 50, 250, at(14, 30));

        let detail = day_usage_detail(&conn, day).expect("day detail");
        assert_eq!(detail.date, "2024-01-15");
        assert_eq!(detail.hours.len(), 24);
        assert_eq!(detail.models.len(), 2);
        for model in &detail.models {
            assert_eq!(model.hours.len(), 24);
        }

        // Models are sorted by the day's total tokens descending.
        assert_eq!(detail.models[0].model, "llama3.2");
        assert_eq!(detail.models[1].model, "qwen2.5");

        let llama = &detail.models[0];
        // Hour 9 aggregates only the two local-hour-9 llama rows.
        let llama_h9 = &llama.hours[9];
        assert_eq!(llama_h9.new_input_tokens, 1_500);
        assert_eq!(llama_h9.output_tokens, 200);
        assert_eq!(llama_h9.total_tokens, 1_700);
        assert_eq!(llama_h9.requests, 2);
        // Every other hour is zero-filled except hour 14.
        for (index, bucket) in llama.hours.iter().enumerate() {
            if index != 9 && index != 14 {
                assert_eq!(bucket.total_tokens, 0);
                assert_eq!(bucket.requests, 0);
            }
        }
        assert_eq!(llama.hours[14].new_input_tokens, 250);
        assert_eq!(llama.hours[14].requests, 1);

        // Cache rate is token-weighted across the hour, not an average of the
        // per-request rates (r1 = 0.0, r2 = 0.75; the weighted value is 0.5).
        assert!((llama_h9.cache_hit_rate - 1_500.0 / 3_000.0).abs() < 1e-9);

        // All-model hours are the sum of the per-model buckets.
        let all_h9 = &detail.hours[9];
        assert_eq!(all_h9.new_input_tokens, llama_h9.new_input_tokens);
        assert_eq!(all_h9.requests, 2);
        let all_total: i64 = detail.hours.iter().map(|h| h.total_tokens).sum();
        let model_total: i64 = detail
            .models
            .iter()
            .map(|model| model.hours.iter().map(|h| h.total_tokens).sum::<i64>())
            .sum();
        assert_eq!(all_total, model_total);
        // llama3.2: 1_100 + 600 + 300 = 2_000; qwen2.5: 1_200. Total 3_200.
        assert_eq!(all_total, 2_000 + 1_200);
    }

    #[test]
    fn model_catalog_splits_all_time_and_recent_usage() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");

        let now = Local::now().timestamp();
        let forty_days_ago = now - (40 * 24 * 60 * 60);

        insert_usage(&db, "r1", "llama3.2", 1000, 100, 0, now);
        insert_usage(&db, "r2", "llama3.2", 2000, 200, 1000, forty_days_ago);

        let catalog = db.model_catalog().expect("catalog");
        assert_eq!(catalog.len(), 1);
        let entry = &catalog[0];
        assert_eq!(entry.model, "llama3.2");
        assert_eq!(entry.requests_total, 2);
        assert_eq!(entry.requests_recent, 1);
        // r1 (recent): new_input 1000 + completion 100 = 1100.
        // r2 (40 days old): new_input (2000-1000) + completion 200 = 1200.
        assert_eq!(entry.tokens_total, 2300);
        assert_eq!(entry.tokens_recent, 1100);
        assert!(entry.first_seen_at < entry.last_seen_at);
    }

    #[test]
    fn deleting_models_removes_only_their_rows() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");

        let ollama = |name: &str| ModelRef {
            engine: "ollama".to_string(),
            model: name.to_string(),
        };

        let now = Local::now().timestamp();
        insert_usage(&db, "r1", "llama3.2", 100, 10, 0, now);
        insert_usage(&db, "r2", "qwen2.5", 100, 10, 0, now);

        let result = db.delete_model_data(&[ollama("llama3.2")]).expect("delete");
        assert_eq!(result.rows_affected, 1);
        assert_eq!(result.models, vec![ollama("llama3.2")]);

        let catalog = db.model_catalog().expect("catalog");
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].model, "qwen2.5");
    }

    #[test]
    fn deleting_a_missing_model_is_a_no_op() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");

        let result = db
            .delete_model_data(&[ModelRef {
                engine: "ollama".to_string(),
                model: "nonexistent".to_string(),
            }])
            .expect("delete");
        assert_eq!(result.rows_affected, 0);
    }

    #[test]
    fn merging_models_relabels_and_preserves_totals() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let ollama = |name: &str| ModelRef {
            engine: "ollama".to_string(),
            model: name.to_string(),
        };

        let now = Local::now().timestamp();
        insert_usage(&db, "r1", "llama3.2", 1000, 100, 0, now);
        insert_usage(&db, "r2", "llama3.2", 500, 50, 0, now);

        let before = db.snapshot().expect("snapshot before");

        let result = db
            .merge_models(&[ollama("llama3.2")], &ollama("llama3.2:latest"))
            .expect("merge");
        assert_eq!(result.rows_affected, 2);
        assert_eq!(result.target, Some(ollama("llama3.2:latest")));

        let after = db.snapshot().expect("snapshot after");
        assert_eq!(after.totals.requests, before.totals.requests);
        assert_eq!(after.totals.total_tokens, before.totals.total_tokens);

        let catalog = db.model_catalog().expect("catalog");
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].model, "llama3.2:latest");
        assert_eq!(catalog[0].requests_total, 2);
    }

    #[test]
    fn merging_into_an_existing_model_combines_stats() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let ollama = |name: &str| ModelRef {
            engine: "ollama".to_string(),
            model: name.to_string(),
        };

        let now = Local::now().timestamp();
        insert_usage(&db, "r1", "a", 100, 10, 0, now);
        insert_usage(&db, "r2", "b", 200, 20, 0, now);

        let result = db
            .merge_models(&[ollama("a")], &ollama("b"))
            .expect("merge");
        assert_eq!(result.rows_affected, 1);

        let catalog = db.model_catalog().expect("catalog");
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].model, "b");
        assert_eq!(catalog[0].requests_total, 2);
        assert_eq!(catalog[0].tokens_total, 330); // (100+10) + (200+20) = 330
    }

    #[test]
    fn merging_allows_the_target_to_be_one_of_the_sources() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let ollama = |name: &str| ModelRef {
            engine: "ollama".to_string(),
            model: name.to_string(),
        };

        let now = Local::now().timestamp();
        insert_usage(&db, "r1", "a", 100, 10, 0, now);
        insert_usage(&db, "r2", "b", 200, 20, 0, now);

        let result = db
            .merge_models(&[ollama("a"), ollama("b")], &ollama("b"))
            .expect("merge");
        assert_eq!(result.rows_affected, 1);

        let catalog = db.model_catalog().expect("catalog");
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].model, "b");
        assert_eq!(catalog[0].requests_total, 2);
    }

    #[test]
    fn model_mutations_validate_input() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let ollama = |name: &str| ModelRef {
            engine: "ollama".to_string(),
            model: name.to_string(),
        };

        assert!(db.delete_model_data(&[]).is_err());
        assert!(db.merge_models(&[], &ollama("x")).is_err());
        assert!(db.merge_models(&[ollama("x")], &ollama("   ")).is_err());
        assert!(db.merge_models(&[ollama("x")], &ollama("x")).is_err());

        // Duplicate sources
        let result = db
            .merge_models(&[ollama("x"), ollama("x")], &ollama("y"))
            .expect("merge");
        assert_eq!(result.models.len(), 1);
    }

    #[test]
    fn model_mutations_do_not_touch_balance_history() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");

        let now = Local::now().timestamp();
        db.insert_deepseek_balances(
            true,
            &[BalanceInfoInput {
                currency: "USD".to_string(),
                total_balance: "10.00".to_string(),
                granted_balance: None,
                topped_up_balance: None,
            }],
            now,
        )
        .expect("insert balance");

        let before = db
            .balance_history("USD", 0, now + 1)
            .expect("history before");
        assert_eq!(before.len(), 1);

        insert_usage(&db, "r1", "llama3.2", 100, 10, 0, now);
        db.delete_model_data(&[ModelRef {
            engine: "ollama".to_string(),
            model: "llama3.2".to_string(),
        }])
        .expect("delete");

        let after = db
            .balance_history("USD", 0, now + 1)
            .expect("history after");
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].total_balance, "10.00");
    }

    fn filters(
        period: RequestPeriod,
        date: Option<&str>,
        models: &[&str],
        endpoints: &[&str],
    ) -> RequestFilters {
        RequestFilters {
            source: crate::models::RequestSource::Ollama,
            period,
            date: date.map(str::to_string),
            engines: vec![],
            models: models.iter().map(|s| s.to_string()).collect(),
            endpoints: endpoints.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn resolve_all_period_has_no_bounds() {
        let resolved =
            resolve_request_filters(&filters(RequestPeriod::All, None, &[], &[])).expect("resolve");
        assert_eq!(resolved.since, None);
        assert_eq!(resolved.until, None);
    }

    #[test]
    fn resolve_date_is_one_local_day() {
        // 2026-11-27 is a Friday.
        let resolved =
            resolve_request_filters(&filters(RequestPeriod::Date, Some("2026-11-27"), &[], &[]))
                .expect("resolve");
        assert_eq!(
            resolved.since,
            Some(local_midnight(
                NaiveDate::from_ymd_opt(2026, 11, 27).expect("valid")
            ))
        );
        assert_eq!(
            resolved.until,
            Some(local_midnight(
                NaiveDate::from_ymd_opt(2026, 11, 28).expect("valid")
            ))
        );
    }

    #[test]
    fn resolve_week_is_sunday_start() {
        // 2026-11-22 is a Sunday; the week is that Sunday through the next Saturday.
        let sunday = NaiveDate::from_ymd_opt(2026, 11, 22).expect("valid");
        let sunday_resolved =
            resolve_request_filters(&filters(RequestPeriod::Week, Some("2026-11-22"), &[], &[]))
                .expect("resolve");
        assert_eq!(sunday_resolved.since, Some(local_midnight(sunday)));
        assert_eq!(
            sunday_resolved.until,
            Some(local_midnight(sunday + chrono::Duration::days(7)))
        );

        // 2026-11-25 is a Wednesday; the week still starts on the preceding Sunday.
        let wednesday = NaiveDate::from_ymd_opt(2026, 11, 25).expect("valid");
        assert_eq!(wednesday.weekday(), chrono::Weekday::Wed);
        let wed_resolved =
            resolve_request_filters(&filters(RequestPeriod::Week, Some("2026-11-25"), &[], &[]))
                .expect("resolve");
        assert_eq!(wed_resolved.since, Some(local_midnight(sunday)));

        // 2026-11-28 is a Saturday; the week starts on the preceding Sunday.
        let saturday = NaiveDate::from_ymd_opt(2026, 11, 28).expect("valid");
        assert_eq!(saturday.weekday(), chrono::Weekday::Sat);
        let sat_resolved =
            resolve_request_filters(&filters(RequestPeriod::Week, Some("2026-11-28"), &[], &[]))
                .expect("resolve");
        assert_eq!(sat_resolved.since, Some(local_midnight(sunday)));
        assert_eq!(
            sat_resolved.until,
            Some(local_midnight(sunday + chrono::Duration::days(7)))
        );
    }

    #[test]
    fn resolve_week_spanning_year_boundary() {
        // 2026-12-28 is a Monday; its week starts Sunday 2026-12-27 and the
        // exclusive end is the following Sunday 2027-01-03, crossing the year.
        let start = NaiveDate::from_ymd_opt(2026, 12, 27).expect("valid");
        let end = NaiveDate::from_ymd_opt(2027, 1, 3).expect("valid");
        let resolved =
            resolve_request_filters(&filters(RequestPeriod::Week, Some("2026-12-28"), &[], &[]))
                .expect("resolve");
        assert_eq!(resolved.since, Some(local_midnight(start)));
        assert_eq!(resolved.until, Some(local_midnight(end)));
    }

    #[test]
    fn resolve_month_rolls_over_and_handles_leap_february() {
        // December -> January.
        let dec =
            resolve_request_filters(&filters(RequestPeriod::Month, Some("2026-12-15"), &[], &[]))
                .expect("resolve");
        assert_eq!(
            dec.since,
            Some(local_midnight(
                NaiveDate::from_ymd_opt(2026, 12, 1).expect("valid")
            ))
        );
        assert_eq!(
            dec.until,
            Some(local_midnight(
                NaiveDate::from_ymd_opt(2027, 1, 1).expect("valid")
            ))
        );

        // Leap February: 2028-02-29 is valid; the month ends 2028-03-01.
        let feb =
            resolve_request_filters(&filters(RequestPeriod::Month, Some("2028-02-29"), &[], &[]))
                .expect("resolve");
        assert_eq!(
            feb.since,
            Some(local_midnight(
                NaiveDate::from_ymd_opt(2028, 2, 1).expect("valid")
            ))
        );
        assert_eq!(
            feb.until,
            Some(local_midnight(
                NaiveDate::from_ymd_opt(2028, 3, 1).expect("valid")
            ))
        );

        // 30-day month: April ends May 1.
        let apr =
            resolve_request_filters(&filters(RequestPeriod::Month, Some("2026-04-10"), &[], &[]))
                .expect("resolve");
        assert_eq!(
            apr.until,
            Some(local_midnight(
                NaiveDate::from_ymd_opt(2026, 5, 1).expect("valid")
            ))
        );

        // 31-day month: March ends April 1.
        let mar =
            resolve_request_filters(&filters(RequestPeriod::Month, Some("2026-03-05"), &[], &[]))
                .expect("resolve");
        assert_eq!(
            mar.until,
            Some(local_midnight(
                NaiveDate::from_ymd_opt(2026, 4, 1).expect("valid")
            ))
        );
    }

    #[test]
    fn resolve_rejects_missing_or_invalid_date() {
        assert!(matches!(
            resolve_request_filters(&filters(RequestPeriod::Date, None, &[], &[])),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            resolve_request_filters(&filters(RequestPeriod::Week, Some("27/11/2026"), &[], &[])),
            Err(AppError::InvalidInput(_))
        ));
        // All ignores a supplied date entirely.
        let resolved =
            resolve_request_filters(&filters(RequestPeriod::All, Some("not-a-date"), &[], &[]))
                .expect("resolve");
        assert_eq!(resolved.since, None);
    }

    #[test]
    fn normalize_filter_values_trims_dedupes_and_drops_empty() {
        assert_eq!(normalize_filter_values(&[]), Vec::<String>::new());
        assert_eq!(
            normalize_filter_values(&[
                " a ".to_string(),
                "a".to_string(),
                "".to_string(),
                "  ".to_string(),
                "b".to_string()
            ]),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn request_where_builds_only_relevant_clauses() {
        use super::ResolvedRequestFilters;

        // No conditions -> a valid no-op clause so the `WHERE` is well-formed.
        let (clause, params) = request_where(&ResolvedRequestFilters {
            since: None,
            until: None,
            engines: vec![],
            models: vec![],
            endpoints: vec![],
        });
        assert_eq!(clause, "1 = 1");
        assert!(params.is_empty());

        // Time + models + endpoints.
        let (clause, params) = request_where(&ResolvedRequestFilters {
            since: Some(100),
            until: Some(200),
            engines: vec![],
            models: vec!["a".into(), "b".into()],
            endpoints: vec!["/x".into()],
        });
        assert_eq!(
            clause,
            "created_at >= ? AND created_at < ? AND model IN (?, ?) AND endpoint IN (?)"
        );
        assert_eq!(params.len(), 5);
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_usage_at(
        db: &Db,
        request_id: &str,
        model: &str,
        endpoint: &str,
        prompt: i64,
        completion: i64,
        cached: i64,
        created_at: i64,
    ) {
        db.insert_ollama_log(&OllamaLogInsert {
            request_id: request_id.to_string(),
            engine: "ollama".to_string(),
            model: model.to_string(),
            endpoint: endpoint.to_string(),
            prompt_tokens: prompt,
            completion_tokens: completion,
            cached_prompt_tokens: cached,
            created_at,
            duration_ms: Some(1),
            prompt_eval_duration_ns: None,
            eval_duration_ns: None,
            timing_source: None,
        })
        .expect("insert usage");
    }

    #[test]
    fn filter_options_exclude_empty_and_are_alphabetized() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");

        insert_usage_at(&db, "r1", "Zeta", "", 1, 1, 0, 100);
        insert_usage_at(&db, "r2", "alpha", "/api/chat", 1, 1, 0, 101);
        insert_usage_at(&db, "r3", "Beta", "/v1/chat/completions", 1, 1, 0, 102);
        insert_usage_at(&db, "r4", "alpha", "/api/chat", 1, 1, 0, 103);

        let options = db.request_filter_options().expect("options");
        assert_eq!(
            options.models,
            vec!["alpha".to_string(), "Beta".to_string(), "Zeta".to_string()]
        );
        assert_eq!(
            options.endpoints,
            vec!["/api/chat".to_string(), "/v1/chat/completions".to_string()]
        );
    }

    #[test]
    fn count_and_csv_respect_combined_filters() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let day = local_midnight(NaiveDate::from_ymd_opt(2026, 11, 27).expect("valid"));

        insert_usage_at(&db, "a", "llama", "/api/chat", 10, 5, 0, day + 10);
        insert_usage_at(
            &db,
            "b",
            "llama",
            "/v1/chat/completions",
            20,
            5,
            0,
            day + 20,
        );
        insert_usage_at(&db, "c", "qwen", "/api/chat", 30, 5, 0, day + 30);
        // Outside the date window.
        insert_usage_at(&db, "d", "llama", "/api/chat", 40, 5, 0, day - 5);

        let day_filter = filters(RequestPeriod::Date, Some("2026-11-27"), &[], &[]);
        let count = db.count_requests(&day_filter).expect("count");
        assert_eq!(count.count, 3);
        assert_eq!(count.since, Some(day));

        // Multiple models + a single endpoint.
        let combo = filters(
            RequestPeriod::Date,
            Some("2026-11-27"),
            &["llama", "qwen"],
            &["/api/chat"],
        );
        let combo_count = db.count_requests(&combo).expect("count");
        assert_eq!(combo_count.count, 2);

        // Empty model/endpoint lists behave as All.
        let all_models = filters(RequestPeriod::Date, Some("2026-11-27"), &[], &[]);
        assert_eq!(db.count_requests(&all_models).expect("count").count, 3);

        // A range with no rows yields count 0.
        let empty = filters(RequestPeriod::Date, Some("2020-01-01"), &[], &[]);
        assert_eq!(db.count_requests(&empty).expect("count").count, 0);

        // All time with no filters matches every row.
        let all_time = filters(RequestPeriod::All, None, &[], &[]);
        let all = db.count_requests(&all_time).expect("count");
        assert_eq!(all.count, 4);
        assert_eq!(all.since, None);
        assert_eq!(all.until, None);
    }

    #[test]
    fn csv_is_newest_first_with_header_and_escaping() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let day = local_midnight(NaiveDate::from_ymd_opt(2026, 11, 27).expect("valid"));

        // A model name with a comma and a quote exercises CSV escaping.
        insert_usage_at(
            &db,
            "older",
            "model, \"quoted\"",
            "/api/chat",
            10,
            5,
            0,
            day + 10,
        );
        insert_usage_at(
            &db,
            "newer",
            "model, \"quoted\"",
            "/api/chat",
            20,
            5,
            0,
            day + 20,
        );

        let filter = filters(RequestPeriod::Date, Some("2026-11-27"), &[], &[]);
        let mut buffer: Vec<u8> = Vec::new();
        let result = db.write_requests_csv(&filter, &mut buffer).expect("csv");
        assert_eq!(result.rows, 2);
        assert_eq!(result.since, Some(day));

        let text = String::from_utf8(buffer).expect("utf-8");
        let lines: Vec<&str> = text.lines().collect();
        // Header + 2 rows.
        assert_eq!(lines.len(), 3);
        assert!(
            lines[0]
                .starts_with("created_at_local,created_at_unix,request_id,engine,model,endpoint,"),
            "header: {}",
            lines[0]
        );
        // Newest-first: "newer" comes before "older".
        assert!(lines[1].contains("newer"), "row1: {}", lines[1]);
        assert!(lines[2].contains("older"), "row2: {}", lines[2]);
        // The escaped model name is present with doubled quotes.
        assert!(
            lines[1].contains("\"model, \"\"quoted\"\""),
            "escaping: {}",
            lines[1]
        );
    }

    #[test]
    fn csv_with_no_rows_is_header_only() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");

        let filter = filters(RequestPeriod::Date, Some("2020-01-01"), &[], &[]);
        let mut buffer: Vec<u8> = Vec::new();
        let result = db.write_requests_csv(&filter, &mut buffer).expect("csv");
        assert_eq!(result.rows, 0);

        let text = String::from_utf8(buffer).expect("utf-8");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1, "header only: {text:?}");
        assert!(lines[0].starts_with("created_at_local,"));
    }

    #[test]
    fn mistral_details_csv_uses_active_tab_and_selected_range() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let day = local_midnight(NaiveDate::from_ymd_opt(2026, 11, 27).expect("valid"));

        {
            let conn = db.lock();
            for (session_id, created_at, model, title) in [
                ("in-range", day + 10, "mistral-large", "In range"),
                ("outside", day - 10, "mistral-small", "Outside"),
            ] {
                conn.execute(
                    "INSERT INTO mistral_turns (
                        dedup_key, source_kind, session_id, session_title, project_key,
                        project_path, project_label, model, created_at, updated_at,
                        input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        cost_usd, inserted_at
                     ) VALUES (?1, 'vibe_v3', ?2, ?3, 'project', '/project', 'Project',
                        ?4, ?5, ?5, 10, 5, 2, 1, 0.25, ?5)",
                    params![session_id, session_id, title, model, created_at],
                )
                .expect("insert Mistral session");
            }
        }

        let mut sessions_csv = Vec::new();
        let rows = db
            .mistral_write_details_csv(day, day + 86_400, "sessions", &mut sessions_csv)
            .expect("sessions CSV");
        assert_eq!(rows, 1);
        let sessions_text = String::from_utf8(sessions_csv).expect("UTF-8");
        assert!(sessions_text.contains("in-range"));
        assert!(!sessions_text.contains("outside"));
        assert!(sessions_text.starts_with("tab,session_id,title,model,project,"));

        let mut projects_csv = Vec::new();
        let rows = db
            .mistral_write_details_csv(day, day + 86_400, "projects", &mut projects_csv)
            .expect("projects CSV");
        assert_eq!(rows, 1);
        assert!(String::from_utf8(projects_csv)
            .expect("UTF-8")
            .contains("Project"));

        let mut models_csv = Vec::new();
        let rows = db
            .mistral_write_details_csv(day, day + 86_400, "models", &mut models_csv)
            .expect("models CSV");
        assert_eq!(rows, 1);
        let models_text = String::from_utf8(models_csv).expect("UTF-8");
        assert!(models_text.contains("mistral-large"));
        assert!(!models_text.contains("mistral-small"));
    }

    #[test]
    fn multi_engine_aggregates_overview_and_separates_per_engine_models() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Db::open(&dir.path().join("tokenflow.db")).expect("database");
        let now = Local::now().timestamp();

        db.insert_ollama_log(&OllamaLogInsert {
            request_id: "oll-1".to_string(),
            engine: "ollama".to_string(),
            model: "qwen3:8b".to_string(),
            endpoint: "/api/chat".to_string(),
            prompt_tokens: 1000,
            completion_tokens: 100,
            cached_prompt_tokens: 200,
            created_at: now,
            duration_ms: Some(500),
            prompt_eval_duration_ns: Some(50_000_000),
            eval_duration_ns: Some(100_000_000),
            timing_source: Some(TimingSource::Native),
        })
        .expect("insert ollama");

        db.insert_ollama_log(&OllamaLogInsert {
            request_id: "rad-1".to_string(),
            engine: "radiance".to_string(),
            model: "qwen3:8b".to_string(),
            endpoint: "/v1/chat/completions".to_string(),
            prompt_tokens: 2000,
            completion_tokens: 300,
            cached_prompt_tokens: 1000,
            created_at: now,
            duration_ms: Some(400),
            prompt_eval_duration_ns: Some(40_000_000),
            eval_duration_ns: Some(80_000_000),
            timing_source: Some(TimingSource::Native),
        })
        .expect("insert radiance");

        db.insert_ollama_log(&OllamaLogInsert {
            request_id: "cpp-1".to_string(),
            engine: "llamacpp".to_string(),
            model: "gemma-3-4b-it-Q4_K_M".to_string(),
            endpoint: "/v1/chat/completions".to_string(),
            prompt_tokens: 3000,
            completion_tokens: 150,
            cached_prompt_tokens: 500,
            created_at: now,
            duration_ms: Some(600),
            prompt_eval_duration_ns: Some(30_000_000),
            eval_duration_ns: Some(90_000_000),
            timing_source: Some(TimingSource::Native),
        })
        .expect("insert llamacpp");

        // Overview totals sum across all local engines.
        let snap = db.snapshot().expect("snapshot");
        assert_eq!(snap.totals.requests, 3);
        // (1000 - 200) + (2000 - 1000) + (3000 - 500) = 800 + 1000 + 2500 = 4300
        assert_eq!(snap.totals.new_input_tokens, 4300);
        assert_eq!(snap.totals.output_tokens, 550);

        // Per-model breakdown keeps (model, engine) pairs separate, ordered by
        // total tokens: llamacpp (2650), radiance (1300), ollama (900).
        assert_eq!(snap.models.len(), 3);
        assert_eq!(snap.models[0].engine, "llamacpp");
        assert_eq!(snap.models[0].model, "gemma-3-4b-it-Q4_K_M");
        assert_eq!(snap.models[1].engine, "radiance");
        assert_eq!(snap.models[2].engine, "ollama");

        // Scoped delete removes only the targeted engine's rows.
        let del = db
            .delete_model_data(&[ModelRef {
                engine: "ollama".to_string(),
                model: "qwen3:8b".to_string(),
            }])
            .expect("scoped delete");
        assert_eq!(del.rows_affected, 1);

        // Engine identity survives deletion: the llamacpp and radiance entries
        // remain, ordered by tokens_total DESC (2650 > 1300).
        let catalog = db.model_catalog().expect("catalog");
        assert_eq!(catalog.len(), 2);
        assert_eq!(catalog[0].engine, "llamacpp");
        assert_eq!(catalog[0].model, "gemma-3-4b-it-Q4_K_M");
        assert_eq!(catalog[1].engine, "radiance");
    }
}
