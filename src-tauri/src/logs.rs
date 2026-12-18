//! Log export: reads the rotating application log maintained by `logging.rs`,
//! filters it to a recent time window, and assembles the exported text.

use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

/// Active log file maintained by `logging.rs`.
pub const ACTIVE_LOG_FILE: &str = "tokenflow.log";
/// Rotated backup produced when the active file exceeds `MAX_LOG_BYTES`.
pub const BACKUP_LOG_FILE: &str = "tokenflow.log.1";

/// One retry when a file briefly vanishes during rotation, then treat the
/// file as empty.
const RETRY_SLEEP: std::time::Duration = std::time::Duration::from_millis(150);

/// Result of a successful log export.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogExportResult {
    pub path: String,
    pub file_name: String,
    pub lines: usize,
    pub bytes: u64,
    pub since: Option<i64>,
}

/// Assembled export text plus its summary metrics.
#[derive(Debug, Clone, Default)]
pub struct FilteredLogs {
    /// Filtered lines; each keeps its raw trailing newline.
    pub text: String,
    pub lines: usize,
    /// Unix seconds of the earliest included event; `None` when empty.
    pub since: Option<i64>,
}

/// Parses the leading token of a log line as an RFC3339 timestamp. A line
/// whose first token is not a timestamp is a continuation of an earlier event.
fn event_timestamp(line: &str) -> Option<i64> {
    let token = line.split_whitespace().next()?;
    DateTime::parse_from_rfc3339(token)
        .map(|event| event.timestamp())
        .ok()
}

/// Keeps events (a header line whose leading token parses as RFC3339, plus all
/// continuation lines beneath it) whose timestamp is at or after
/// `cutoff_unix`. Continuation lines with no kept preceding event are dropped.
pub fn filter_log_lines(text: &str, cutoff_unix: i64) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    let mut include_event = false;
    for line in text.split_inclusive('\n') {
        if let Some(ts) = event_timestamp(line) {
            include_event = ts >= cutoff_unix;
        }
        if include_event {
            kept.push(line.to_owned());
        }
    }
    kept
}

/// Reads one log file. The file can briefly disappear while `RotatingFile`
/// renames the active file to the backup name, so a `NotFound` is retried once
/// with a short sleep; a still-missing file counts as empty.
fn read_log_text(path: &Path) -> Result<String, AppError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            std::thread::sleep(RETRY_SLEEP);
            match std::fs::read_to_string(path) {
                Ok(text) => Ok(text),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
                Err(err) => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

/// Reads the rotated backup first (older events) then the active file,
/// filters both to events started within `minutes` of now, and concatenates
/// them in chronological order.
pub fn collect_logs(log_dir: &Path, minutes: u64) -> Result<FilteredLogs, AppError> {
    let cutoff = Utc::now().timestamp().saturating_sub(minutes as i64 * 60);

    let mut combined = String::new();
    for name in [BACKUP_LOG_FILE, ACTIVE_LOG_FILE] {
        combined.push_str(&read_log_text(&log_dir.join(name))?);
    }

    let kept = filter_log_lines(&combined, cutoff);
    let since = kept.first().and_then(|line| event_timestamp(line));
    let lines = kept.len();
    let text = kept.concat();

    Ok(FilteredLogs { text, lines, since })
}

/// `tokenflow-logs_<yyyymmdd-hhmmss>_<N>min.txt`, e.g.
/// `tokenflow-logs_20261218-134709_30min.txt`.
pub fn log_export_file_name(minutes: u64) -> String {
    let stamp = Utc::now().format("%Y%m%d-%H%M%S").to_string();
    format!("tokenflow-logs_{stamp}_{minutes}min.txt")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event_line(ts: i64, message: &str) -> String {
        let dt = DateTime::<Utc>::from(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(ts as u64),
        );
        format!("{} tokenflow {message}\n", dt.format("%Y-%m-%dT%H:%M:%SZ"))
    }

    #[test]
    fn old_events_and_their_continuations_are_dropped() {
        let now = Utc::now().timestamp();
        let cutoff = now - 30 * 60;
        let text = format!(
            "{}{}{}{}",
            event_line(now - 60 * 60, "old event"),
            "old continuation\n",
            event_line(now - 60, "kept event"),
            "kept continuation\n",
        );

        let kept = filter_log_lines(&text, cutoff);
        assert_eq!(
            kept,
            vec![
                event_line(now - 60, "kept event"),
                "kept continuation\n".to_string(),
            ]
        );
    }

    #[test]
    fn orphan_continuations_without_a_preceding_event_are_dropped() {
        let now = Utc::now().timestamp();
        let text = format!(
            "{}{}",
            "orphan header-less line\n",
            event_line(now, "real event")
        );

        let kept = filter_log_lines(&text, now - 60 * 60);
        assert_eq!(kept, vec![event_line(now, "real event")]);
    }

    #[test]
    fn empty_input_yields_no_lines() {
        assert!(filter_log_lines("", 0).is_empty());
    }

    #[test]
    fn cutoff_is_inclusive_at_the_boundary() {
        let cutoff = 1_000_000;
        let text = format!(
            "{}{}",
            event_line(cutoff, "at cutoff"),
            event_line(cutoff - 1, "just before"),
        );

        let kept = filter_log_lines(&text, cutoff);
        assert_eq!(kept, vec![event_line(cutoff, "at cutoff")]);
    }

    #[test]
    fn raw_lines_are_preserved_verbatim() {
        let now = Utc::now().timestamp();
        let text = format!(
            "{}message with [brackets] and µnon-ascii\n",
            event_line(now, "message"),
        );

        let kept = filter_log_lines(&text, now - 60);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[1], "message with [brackets] and µnon-ascii\n");
    }

    #[test]
    fn collect_reads_backup_before_active_in_chronological_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let now = Utc::now().timestamp();

        std::fs::write(
            dir.path().join(BACKUP_LOG_FILE),
            format!(
                "{}{}{}",
                event_line(now - 60 * 60, "stale event"),
                "stale detail\n",
                event_line(now - 600, "backup recent"),
            ),
        )
        .expect("write backup");
        std::fs::write(
            dir.path().join(ACTIVE_LOG_FILE),
            format!(
                "{}{}",
                event_line(now - 60, "active recent"),
                "active detail\n",
            ),
        )
        .expect("write active");

        let result = collect_logs(dir.path(), 30).expect("collect");

        assert_eq!(result.lines, 3);
        assert_eq!(result.since, Some(now - 600));
        assert_eq!(
            result.text,
            format!(
                "{}{}{}",
                event_line(now - 600, "backup recent"),
                event_line(now - 60, "active recent"),
                "active detail\n",
            )
        );
        assert!(
            result.text.find("backup recent").unwrap() < result.text.find("active recent").unwrap()
        );
    }

    #[test]
    fn missing_log_files_are_treated_as_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let result = collect_logs(dir.path(), 30).expect("collect");

        assert_eq!(result.lines, 0);
        assert!(result.text.is_empty());
        assert_eq!(result.since, None);
    }

    #[test]
    fn file_name_matches_the_expected_pattern() {
        let name = log_export_file_name(30);
        assert!(name.starts_with("tokenflow-logs_"));
        assert!(name.ends_with("_30min.txt"));

        let body = &name["tokenflow-logs_".len()..name.len() - "_30min.txt".len()];
        assert_eq!(body.len(), 15);
        assert_eq!(&body[8..9], "-");
        assert_eq!(body.chars().filter(|c| c.is_ascii_digit()).count(), 14);
    }
}
