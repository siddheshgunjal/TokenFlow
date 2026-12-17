//! Gemini CLI session-file parsing.
//!
//! The Gemini CLI writes per-project chat history under
//! `${GEMINI_CLI_HOME:-~/.gemini}/tmp/<project>/chats/*.json` plus
//! `session-*.json` / `session-*.jsonl` turn streams. Token fields appear in
//! both camelCase and snake_case, and some payloads report a cache-inclusive
//! `input` that already contains `cached`; this module normalizes `input` so it
//! is strictly disjoint from `cache_read_tokens`.

use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde_json::Value;

/// A session file discovered on disk.
#[derive(Debug, Clone)]
pub struct DiscoveredSession {
    pub path: PathBuf,
    pub path_str: String,
    pub source_kind: String,
    pub project_key: String,
    pub size: i64,
    pub mtime: i64,
}

/// One decoded turn/message.
#[derive(Debug, Clone)]
pub struct ParsedTurn {
    pub dedup_key: String,
    pub session_id: String,
    pub model: String,
    pub created_at: i64,
    pub created_at_ms: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
}

/// Resolves the Gemini CLI home root.
pub fn resolve_gemini_root(configured_dir: &str) -> Option<PathBuf> {
    let trimmed = configured_dir.trim();
    if !trimmed.is_empty() {
        return Some(PathBuf::from(trimmed));
    }
    if let Ok(env) = std::env::var("GEMINI_CLI_HOME") {
        let t = env.trim();
        if !t.is_empty() {
            return Some(PathBuf::from(t));
        }
    }
    crate::claude::parser::home_dir().map(|h| h.join(".gemini"))
}

pub fn is_gemini_detected(root: &Path) -> bool {
    root.join("tmp").is_dir()
}

fn stat(path: &Path) -> Option<(i64, i64)> {
    let meta = fs::metadata(path).ok()?;
    let size = meta.len() as i64;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Some((size, mtime))
}

/// Scans `<root>/tmp/<project>/chats/*.json` and
/// `<root>/tmp/<project>/session-*.json[l]`.
pub fn discover_session_files(root: &Path) -> Vec<DiscoveredSession> {
    let mut out = Vec::new();
    let tmp = root.join("tmp");
    let Ok(projects) = fs::read_dir(&tmp) else {
        return out;
    };

    for project in projects.flatten() {
        let project_path = project.path();
        if !project_path.is_dir() {
            continue;
        }
        let project_key = project.file_name().to_string_lossy().to_string();

        let mut candidates: Vec<PathBuf> = Vec::new();
        // chats/*.json
        let chats = project_path.join("chats");
        if let Ok(entries) = fs::read_dir(&chats) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("json") {
                    candidates.push(p);
                }
            }
        }
        // session-*.json / session-*.jsonl
        if let Ok(entries) = fs::read_dir(&project_path) {
            for entry in entries.flatten() {
                let p = entry.path();
                let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !name.starts_with("session-") {
                    continue;
                }
                let ext = p.extension().and_then(|e| e.to_str());
                if ext == Some("json") || ext == Some("jsonl") {
                    candidates.push(p);
                }
            }
        }

        for path in candidates {
            let Some((size, mtime)) = stat(&path) else {
                continue;
            };
            let source_kind = if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                "cli-jsonl"
            } else {
                "cli-json"
            };
            out.push(DiscoveredSession {
                path_str: path.to_string_lossy().to_string(),
                path,
                source_kind: source_kind.to_string(),
                project_key: project_key.clone(),
                size,
                mtime,
            });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Token extraction
// ---------------------------------------------------------------------------

fn find_i64(container: &Value, keys: &[&str]) -> Option<i64> {
    for key in keys {
        if let Some(v) = container.get(*key) {
            if let Some(n) = v.as_i64() {
                return Some(n);
            }
            if let Some(n) = v.as_u64() {
                return Some(n as i64);
            }
            if let Some(n) = v.as_f64() {
                return Some(n as i64);
            }
        }
    }
    None
}

/// Searches the message object and common nested token containers for a field.
fn find_token(message: &Value, keys: &[&str]) -> Option<i64> {
    if let Some(v) = find_i64(message, keys) {
        return Some(v);
    }
    for nested in ["usage", "tokens", "tokenCount", "token_count", "metadata"] {
        if let Some(container) = message.get(nested) {
            if let Some(v) = find_i64(container, keys) {
                return Some(v);
            }
        }
    }
    None
}

struct RawTokens {
    input: i64,
    output: i64,
    cached: i64,
    thoughts: i64,
    tool: i64,
    total: Option<i64>,
}

fn extract_raw_tokens(message: &Value) -> RawTokens {
    RawTokens {
        input: find_token(
            message,
            &[
                "input",
                "inputTokens",
                "input_tokens",
                "promptTokenCount",
                "prompt_token_count",
            ],
        )
        .unwrap_or(0),
        output: find_token(
            message,
            &[
                "output",
                "outputTokens",
                "output_tokens",
                "candidatesTokenCount",
                "candidates_token_count",
            ],
        )
        .unwrap_or(0),
        cached: find_token(
            message,
            &[
                "cached",
                "cachedTokens",
                "cached_tokens",
                "cachedContentTokenCount",
                "cached_content_token_count",
            ],
        )
        .unwrap_or(0),
        thoughts: find_token(
            message,
            &[
                "thoughts",
                "thoughtsTokens",
                "thoughts_tokens",
                "thoughtsTokenCount",
                "thoughts_token_count",
                "thought_token_count",
                "reasoning",
            ],
        )
        .unwrap_or(0),
        tool: find_token(
            message,
            &[
                "tool",
                "toolTokens",
                "tool_tokens",
                "functionTokens",
                "function_tokens",
            ],
        )
        .unwrap_or(0),
        total: find_token(
            message,
            &["total", "totalTokens", "total_tokens", "totalTokenCount"],
        ),
    }
}

fn find_str(message: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(v) = message.get(*key).and_then(|v| v.as_str()) {
            if !v.trim().is_empty() {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

fn parse_timestamp(message: &Value, fallback: i64) -> (i64, i64) {
    for key in ["timestamp", "createdAt", "created_at", "time", "ts"] {
        if let Some(v) = message.get(key) {
            if let Some(n) = v.as_i64() {
                return split_epoch(n);
            }
            if let Some(n) = v.as_u64() {
                return split_epoch(n as i64);
            }
            if let Some(s) = v.as_str() {
                if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
                    return (dt.timestamp(), 0);
                }
            }
        }
    }
    (fallback, 0)
}

fn split_epoch(n: i64) -> (i64, i64) {
    if n > 1_000_000_000_000 {
        (n / 1000, (n % 1000) * 1_000_000)
    } else {
        (n, 0)
    }
}

/// Builds a [`ParsedTurn`] from one decoded message, or `None` when the message
/// carries no token usage at all (e.g. a plain user prompt).
fn build_turn(
    message: &Value,
    session_id: &str,
    default_model: Option<&str>,
    index: usize,
    fallback_ts: i64,
) -> Option<ParsedTurn> {
    let raw = extract_raw_tokens(message);
    if raw.input == 0 && raw.output == 0 && raw.cached == 0 && raw.thoughts == 0 && raw.tool == 0 {
        return None;
    }

    // Cache-inclusive input normalization: when `total` equals the sum of the
    // component fields and `cached > 0`, `input` already includes `cached`;
    // subtract it so input is disjoint from cache_read.
    let mut input = raw.input;
    if raw.cached > 0 {
        if let Some(total) = raw.total {
            if total == raw.input + raw.output + raw.thoughts + raw.tool {
                input = (raw.input - raw.cached).max(0);
            }
        }
    }

    let output = raw.output + raw.thoughts + raw.tool;
    let reasoning = raw.thoughts;

    let message_id = find_str(message, &["id", "messageId", "message_id", "uuid"])
        .unwrap_or_else(|| format!("{index}_{}", parse_timestamp(message, fallback_ts).0));
    let session = find_str(message, &["sessionId", "session_id", "conversationId"])
        .unwrap_or_else(|| session_id.to_string());
    let (created_at, ts_nanos) = parse_timestamp(message, fallback_ts);

    Some(ParsedTurn {
        dedup_key: format!("gm:{session}:{message_id}"),
        session_id: session,
        model: find_str(message, &["model", "modelId", "model_id"])
            .or_else(|| default_model.map(str::to_string))
            .unwrap_or_default(),
        created_at,
        created_at_ms: created_at * 1000 + ts_nanos / 1_000_000,
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: raw.cached,
        cache_write_tokens: 0,
        reasoning_tokens: reasoning,
    })
}

/// Parses a whole-file JSON chat array/object. Returns turns and the new offset
/// (the full file size, since JSON arrays are re-read wholesale when changed).
pub fn parse_json_file(
    path: &Path,
    source_kind: &str,
    file_mtime: i64,
    default_model: Option<&str>,
) -> Result<(Vec<ParsedTurn>, i64, usize), std::io::Error> {
    let raw = fs::read(path)?;
    let size = raw.len() as i64;
    let value: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    let session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session")
        .to_string();

    let mut turns = Vec::new();
    let mut errors = 0usize;
    let messages: Vec<&Value> = match &value {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(_) => vec![&value],
        _ => vec![],
    };
    if messages.is_empty() && !value.is_null() {
        errors += 1;
    }

    for (index, message) in messages.iter().enumerate() {
        if let Some(turn) = build_turn(message, &session_id, default_model, index, file_mtime) {
            turns.push(turn);
        }
    }
    let _ = source_kind;
    Ok((turns, size, errors))
}

/// Parses a JSONL turn stream incrementally from `offset`, returning turns, the
/// new byte offset, and the number of new parse errors.
pub fn parse_jsonl_file(
    path: &Path,
    offset: u64,
    file_size: i64,
    file_mtime: i64,
    default_model: Option<&str>,
) -> Result<(Vec<ParsedTurn>, u64, usize), std::io::Error> {
    let mut turns = Vec::new();
    let mut errors = 0usize;

    let mut f = File::open(path)?;
    if f.seek(SeekFrom::Start(offset)).is_err() {
        return Ok((turns, offset, errors));
    }
    let mut reader = BufReader::new(f);
    let mut pos = offset;
    let mut line_buf = Vec::with_capacity(4096);
    let session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session")
        .to_string();

    let mut index = 0usize;
    loop {
        line_buf.clear();
        let read_len = match reader.read_until(b'\n', &mut line_buf) {
            Ok(n) => n,
            Err(_) => break,
        };
        if read_len == 0 {
            break;
        }
        if !line_buf.ends_with(b"\n") {
            // Incomplete trailing line; wait for the next scan.
            break;
        }
        pos += read_len as u64;

        let trimmed = trim_ascii(&line_buf);
        if trimmed.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_slice(trimmed) {
            Ok(v) => v,
            Err(_) => {
                errors += 1;
                index += 1;
                continue;
            }
        };
        if let Some(turn) = build_turn(&message, &session_id, default_model, index, file_mtime) {
            turns.push(turn);
        }
        index += 1;
    }

    let _ = file_size;
    Ok((turns, pos, errors))
}

fn trim_ascii(mut bytes: &[u8]) -> &[u8] {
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

/// Reads `~/.gemini/oauth_creds.json` (read-only) and returns the access/refresh
/// tokens. Never copies the file into the TokenFlow keychain.
pub fn read_local_oauth_creds(root: &Path) -> Option<(String, Option<String>, Option<String>)> {
    let path = root.join("oauth_creds.json");
    let raw = fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    let access = value.get("access_token")?.as_str()?.to_string();
    let refresh = value
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let email = value
        .get("email")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Some((access, refresh, email))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_inclusive_normalization_subtracts_cached() {
        // input 1000 includes cached 300; total = 1000+200+50+0 = 1250.
        let message = serde_json::json!({
            "input": 1000, "output": 200, "cached": 300,
            "thoughts": 50, "tool": 0, "total": 1250
        });
        let turn = build_turn(&message, "sess", None, 0, 0).expect("turn");
        assert_eq!(turn.input_tokens, 700); // 1000 - 300
        assert_eq!(turn.cache_read_tokens, 300);
        assert_eq!(turn.output_tokens, 250); // 200 + 50 + 0
        assert_eq!(turn.reasoning_tokens, 50);
        assert_eq!(turn.dedup_key, "gm:sess:0_0");
    }

    #[test]
    fn snake_case_and_nested_usage_aliases() {
        let message = serde_json::json!({
            "usage": { "prompt_token_count": 500, "candidates_token_count": 100,
                        "cached_content_token_count": 50, "thoughts_token_count": 10 }
        });
        let turn =
            build_turn(&message, "s", Some("gemini-2.5-flash"), 3, 1700000000).expect("turn");
        assert_eq!(turn.input_tokens, 500);
        assert_eq!(turn.output_tokens, 110); // 100 + 10
        assert_eq!(turn.cache_read_tokens, 50);
        assert_eq!(turn.model, "gemini-2.5-flash");
    }

    #[test]
    fn messages_without_usage_are_skipped() {
        let message = serde_json::json!({ "role": "user", "content": "hi" });
        assert!(build_turn(&message, "s", None, 0, 0).is_none());
    }

    #[test]
    fn jsonl_incremental_offset_resumes_after_partial_line() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("session-x.jsonl");
        fs::write(
            &path,
            "{\"input\":10,\"output\":5}\n{\"input\":20,\"output\":6}\n",
        )
        .expect("write");

        let (first, off1, _) = parse_jsonl_file(&path, 0, 100, 0, None).expect("parse1");
        assert_eq!(first.len(), 2);
        assert!(off1 > 0);

        // Re-scan from the stored offset yields nothing new.
        let (second, off2, _) = parse_jsonl_file(&path, off1, 100, 0, None).expect("parse2");
        assert!(second.is_empty());
        assert_eq!(off2, off1);
    }
}
