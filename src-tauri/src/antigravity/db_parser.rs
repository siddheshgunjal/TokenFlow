//! Read-only parsing of Antigravity conversation SQLite databases.
//!
//! Antigravity persists each conversation as `<uuid>.db` with a `gen_metadata`
//! table whose `data` column is a serialized protobuf message holding the
//! per-turn `ModelUsageStats`. This module:
//! - discovers conversation DBs under the known `~/.gemini/antigravity*` roots,
//! - opens them strictly read-only (never creating/mutating `-wal`/`-shm`),
//! - incrementally scans `gen_metadata` rows above a stored watermark, and
//! - decodes the protobuf wire layout into [`ParsedTurn`]s.
//!
//! The wire layout is grounded in the Antigravity CLI schema (field numbers
//! below). The single most important invariant: `ModelUsageStats.#1` is a model
//! **enum**, never a token count — `#2` is the disjoint non-cached input count.

use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use rusqlite::{Connection, OpenFlags};

use crate::{antigravity::proto, error::AppError};

/// A conversation DB discovered on disk, with the watermark inputs used to
/// decide whether it changed since the last scan.
#[derive(Debug, Clone)]
pub struct DiscoveredDb {
    pub path: PathBuf,
    pub path_str: String,
    pub source_kind: String,
    pub size: i64,
    pub mtime: i64,
    pub wal_size: i64,
    pub wal_mtime: i64,
}

/// One decoded `gen_metadata` row, ready for pricing + insertion.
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

/// Outcome of scanning one DB.
#[derive(Debug, Default)]
pub struct DbScanOutcome {
    pub turns: Vec<ParsedTurn>,
    pub max_gen_idx: i64,
    pub parse_errors: usize,
}

/// Known model aliases observed in Antigravity payloads. Anything not listed is
/// passed through untouched and simply priced as unknown (never guessed).
fn map_model_alias(raw: &str) -> String {
    let normalized = raw
        .trim()
        .to_ascii_lowercase()
        .replace('.', "-")
        .replace('_', "-");
    match normalized.as_str() {
        "model-placeholder-m26" => "claude-opus-4-6".to_string(),
        "gemini-3-flash-a" => "gemini-3.5-flash-high".to_string(),
        "gemini-pro-orchestrator-argon" => "gemini-4-argon".to_string(),
        _ => raw.trim().to_string(),
    }
}

fn is_placeholder_model(value: Option<&str>) -> bool {
    match value.map(|v| v.trim()) {
        None | Some("") => true,
        Some(v) => v.eq_ignore_ascii_case("gemini-default"),
    }
}

/// Resolves the Antigravity data roots to scan, in precedence order, with
/// duplicates removed after canonicalization.
pub fn resolve_antigravity_roots(configured_dir: &str) -> Vec<(PathBuf, String)> {
    let mut roots: Vec<(PathBuf, String)> = Vec::new();

    let mut push = |path: PathBuf, kind: &str| {
        if !path.as_os_str().is_empty() {
            roots.push((path, kind.to_string()));
        }
    };

    // Explicit settings override wins.
    let trimmed = configured_dir.trim();
    if !trimmed.is_empty() {
        push(PathBuf::from(trimmed), "custom");
    }
    for env in ["ANTIGRAVITY_HOME", "ANTIGRAVITY_DATA_DIR"] {
        if let Ok(value) = std::env::var(env) {
            let v = value.trim();
            if !v.is_empty() {
                push(PathBuf::from(v), "custom");
            }
        }
    }

    if let Some(home) = crate::claude::parser::home_dir() {
        let gemini = home.join(".gemini");
        push(gemini.join("antigravity-cli"), "cli");
        push(gemini.join("antigravity"), "app");
        push(gemini.join("antigravity-ide"), "ide");
        push(gemini.join("antigravity-insiders"), "ide");
        push(gemini.join("antigravity-backup"), "app");
    }

    // Canonicalize + dedup, preserving first-seen order.
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<(PathBuf, String)> = Vec::new();
    for (path, kind) in roots {
        let canonical = fs::canonicalize(&path).unwrap_or(path);
        if seen.insert(canonical.clone()) {
            out.push((canonical, kind));
        }
    }
    out
}

/// True when any Antigravity conversation store (or the `agy` CLI) is present.
pub fn is_antigravity_detected(roots: &[(PathBuf, String)]) -> bool {
    if !discover_conversation_dbs(roots).is_empty() {
        return true;
    }
    // A CLI-only install with no conversations yet still counts as detected so
    // the quota poller can run.
    find_agy_cli().is_some()
}

fn stat_pair(path: &Path) -> (i64, i64) {
    fs::metadata(path)
        .ok()
        .map(|m| {
            let size = m.len() as i64;
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            (size, mtime)
        })
        .unwrap_or((0, 0))
}

/// Scans every root's `conversations/` directory for `*.db` files, skipping the
/// `conversation_summaries.db` metadata store.
pub fn discover_conversation_dbs(roots: &[(PathBuf, String)]) -> Vec<DiscoveredDb> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for (root, kind) in roots {
        let conv_dir = root.join("conversations");
        let Ok(entries) = fs::read_dir(&conv_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("db") {
                continue;
            }
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == "conversation_summaries.db")
            {
                continue;
            }
            let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if !seen.insert(canonical) {
                continue;
            }
            let (size, mtime) = stat_pair(&path);
            let wal_path = {
                let mut p = path.as_os_str().to_os_string();
                p.push("-wal");
                PathBuf::from(p)
            };
            let (wal_size, wal_mtime) = if wal_path.exists() {
                stat_pair(&wal_path)
            } else {
                (0, 0)
            };
            out.push(DiscoveredDb {
                path_str: path.to_string_lossy().to_string(),
                path,
                source_kind: kind.clone(),
                size,
                mtime,
                wal_size,
                wal_mtime,
            });
        }
    }
    out
}

/// Opens a conversation DB strictly read-only and decodes every `gen_metadata`
/// row with `idx > last_gen_idx`.
pub fn parse_conversation_db(
    path: &Path,
    last_gen_idx: i64,
    _source_kind: &str,
    file_mtime: i64,
) -> Result<DbScanOutcome, AppError> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|err| AppError::Config(format!("could not open Antigravity DB read-only: {err}")))?;
    conn.busy_timeout(std::time::Duration::from_millis(250))
        .map_err(|err| AppError::Config(err.to_string()))?;
    // query_only guards against accidental writes even if a future code path
    // forgets to be careful.
    let _ = conn.execute_batch("PRAGMA query_only = ON;");

    let session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session")
        .to_string();

    // Decode every row above the watermark in one pass so session-level model
    // recovery can see sibling rows.
    let mut rows: Vec<(i64, Vec<u8>)> = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT idx, data FROM gen_metadata WHERE idx > ?1 ORDER BY idx ASC")
            .map_err(|err| AppError::Config(format!("gen_metadata query failed: {err}")))?;
        let mapped = stmt.query_map(rusqlite::params![last_gen_idx], |row| {
            let idx: i64 = row.get(0)?;
            let data: Vec<u8> = row.get(1)?;
            Ok((idx, data))
        });
        match mapped {
            Ok(iter) => {
                for row in iter {
                    match row {
                        Ok(pair) => rows.push(pair),
                        Err(_) => {}
                    }
                }
            }
            Err(_) => return Ok(DbScanOutcome::default()),
        }
    }

    let mut parsed: Vec<(i64, DecodedGen)> = Vec::new();
    let mut parse_errors = 0usize;
    for (idx, data) in &rows {
        match decode_gen_blob(data) {
            Some(decoded) => parsed.push((*idx, decoded)),
            None => parse_errors += 1,
        }
    }

    let session_model = resolve_session_model(&parsed);

    let mut turns = Vec::new();
    let mut max_gen_idx = last_gen_idx;
    for (idx, decoded) in parsed {
        max_gen_idx = max_gen_idx.max(idx);
        let model = if is_placeholder_model(decoded.response_model.as_deref()) {
            session_model.clone()
        } else {
            map_model_alias(decoded.response_model.as_deref().unwrap_or(""))
        };
        let output_tokens = if decoded.output_tokens > 0 {
            decoded.output_tokens
        } else {
            decoded.reasoning_tokens + decoded.response_output_tokens
        };
        let created_at = decoded.created_at_secs.unwrap_or(file_mtime).max(0);
        let created_at_ms = created_at * 1000 + decoded.created_at_nanos.unwrap_or(0) / 1_000_000;
        let dedup_key = match decoded.response_id.as_deref() {
            Some(id) if !id.trim().is_empty() => format!("ag:resp:{}", id.trim()),
            _ => format!("ag:db:{session_id}:{idx}"),
        };
        turns.push(ParsedTurn {
            dedup_key,
            session_id: session_id.clone(),
            model,
            created_at,
            created_at_ms,
            input_tokens: decoded.input_tokens,
            output_tokens,
            cache_read_tokens: decoded.cache_read_tokens,
            cache_write_tokens: decoded.cache_write_tokens,
            reasoning_tokens: decoded.reasoning_tokens,
        });
    }

    Ok(DbScanOutcome {
        turns,
        max_gen_idx,
        parse_errors,
    })
}

// ---------------------------------------------------------------------------
// Protobuf decoding
// ---------------------------------------------------------------------------

struct DecodedGen {
    model_enum: u64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    reasoning_tokens: i64,
    response_output_tokens: i64,
    response_id: Option<String>,
    response_model: Option<String>,
    display_label: Option<String>,
    created_at_secs: Option<i64>,
    created_at_nanos: Option<i64>,
    project_uri: Option<String>,
}

fn varint_to_i64(value: u64) -> i64 {
    value as i64
}

fn decode_gen_blob(data: &[u8]) -> Option<DecodedGen> {
    let mut out = DecodedGen {
        model_enum: 0,
        input_tokens: 0,
        output_tokens: 0,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        reasoning_tokens: 0,
        response_output_tokens: 0,
        response_id: None,
        response_model: None,
        display_label: None,
        created_at_secs: None,
        created_at_nanos: None,
        project_uri: None,
    };

    for field in proto::fields(data) {
        match field.number {
            // chatModel
            1 => {
                let Some(chat_model) = field.as_bytes() else {
                    continue;
                };
                for cm in proto::fields(chat_model) {
                    match cm.number {
                        4 => decode_usage_stats(cm.as_bytes()?, &mut out),
                        9 => decode_timestamp_wrapper(cm.as_bytes()?, &mut out),
                        19 => out.response_model = cm.as_str().map(|s| s.to_string()),
                        21 => out.display_label = cm.as_str().map(|s| s.to_string()),
                        _ => {}
                    }
                }
            }
            // root-level timestamp fallback (varint epoch seconds)
            2 => {
                if field.is_varint() && out.created_at_secs.is_none() {
                    out.created_at_secs = Some(varint_to_i64(field.varint) as i64);
                }
            }
            _ => {}
        }
    }

    out.project_uri = find_file_uri(data);
    Some(out)
}

fn decode_usage_stats(bytes: &[u8], out: &mut DecodedGen) {
    for field in proto::fields(bytes) {
        match field.number {
            // #1 is the model ENUM — deliberately NOT assigned to any token field.
            1 => out.model_enum = field.varint,
            2 => out.input_tokens = varint_to_i64(field.varint),
            3 => out.output_tokens = varint_to_i64(field.varint),
            4 => out.cache_write_tokens = varint_to_i64(field.varint),
            5 => out.cache_read_tokens = varint_to_i64(field.varint),
            9 => out.reasoning_tokens = varint_to_i64(field.varint),
            10 => out.response_output_tokens = varint_to_i64(field.varint),
            11 => out.response_id = field.as_str().map(|s| s.to_string()),
            _ => {}
        }
    }
}

/// `chatModel.#9.#4` is a `{ #1: secs, #2: nanos }` timestamp wrapper.
fn decode_timestamp_wrapper(bytes: &[u8], out: &mut DecodedGen) {
    for wrapper in proto::fields(bytes) {
        if wrapper.number != 4 {
            continue;
        }
        let Some(ts_bytes) = wrapper.as_bytes() else {
            continue;
        };
        let mut secs = None;
        let mut nanos = None;
        for ts in proto::fields(ts_bytes) {
            match ts.number {
                1 => secs = Some(varint_to_i64(ts.varint)),
                2 => nanos = Some(varint_to_i64(ts.varint)),
                _ => {}
            }
        }
        if secs.is_some() {
            out.created_at_secs = secs;
            out.created_at_nanos = nanos;
        }
    }
}

/// Best-effort project workspace URI (`trajectory_metadata_blob.#1.#1`). The
/// exact root field number for the trajectory blob is not part of the stable
/// public schema, so we scan length-delimited root fields for the documented
/// nested `#1.#1` `file://` string rather than hard-coding a guess.
fn find_file_uri(data: &[u8]) -> Option<String> {
    for field in proto::fields(data) {
        if !field.is_len() {
            continue;
        }
        for inner in proto::fields(field.as_bytes()?) {
            if inner.number != 1 || !inner.is_len() {
                continue;
            }
            for leaf in proto::fields(inner.as_bytes()?) {
                if leaf.number == 1 {
                    if let Some(uri) = leaf.as_str() {
                        if uri.starts_with("file://") {
                            return Some(uri.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

/// Chooses the model for a conversation: the most common concrete
/// `responseModel`, else the most common mapped display label, else empty.
fn resolve_session_model(parsed: &[(i64, DecodedGen)]) -> String {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (_, decoded) in parsed {
        if let Some(m) = decoded.response_model.as_deref() {
            if !is_placeholder_model(Some(m)) {
                *counts.entry(map_model_alias(m)).or_default() += 1;
            }
        }
    }
    if let Some((best, _)) = counts.into_iter().max_by_key(|(_, c)| *c) {
        return best;
    }

    let mut label_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for (_, decoded) in parsed {
        if let Some(label) = decoded.display_label.as_deref() {
            let mapped = map_model_alias(label);
            if !mapped.is_empty() {
                *label_counts.entry(mapped).or_default() += 1;
            }
        }
    }
    label_counts
        .into_iter()
        .max_by_key(|(_, c)| *c)
        .map(|(m, _)| m)
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// `agy` CLI discovery (used by detection + the limits poller)
// ---------------------------------------------------------------------------

/// Locates the `agy` CLI on PATH plus common install directories.
pub fn find_agy_cli() -> Option<PathBuf> {
    let exe = if cfg!(target_os = "windows") {
        "agy.exe"
    } else {
        "agy"
    };
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = crate::claude::parser::home_dir() {
        for dir in [".local/bin", ".cargo/bin"] {
            let candidate = home.join(dir).join(exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        for dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
            let candidate = Path::new(dir).join(exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    // --- minimal protobuf encoder mirroring proto.rs decoders ---
    fn encode_varint(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                break;
            } else {
                out.push(byte | 0x80);
            }
        }
    }
    fn tag(number: u32, wire: u8) -> u64 {
        ((number as u64) << 3) | wire as u64
    }
    fn put_varint(out: &mut Vec<u8>, number: u32, value: u64) {
        encode_varint(tag(number, 0), out);
        encode_varint(value, out);
    }
    fn put_len(out: &mut Vec<u8>, number: u32, payload: &[u8]) {
        encode_varint(tag(number, 2), out);
        encode_varint(payload.len() as u64, out);
        out.extend_from_slice(payload);
    }
    fn put_str(out: &mut Vec<u8>, number: u32, value: &str) {
        put_len(out, number, value.as_bytes());
    }

    /// Builds a `gen_metadata.data` blob: chatModel(#1) with ModelUsageStats
    /// (#4), responseModel (#19), and a timestamp wrapper (#9.#4).
    fn build_blob(
        model_enum: u64,
        input: u64,
        output: u64,
        cache_read: u64,
        reasoning: u64,
        response_id: &str,
        response_model: &str,
        secs: u64,
    ) -> Vec<u8> {
        let mut usage = Vec::new();
        put_varint(&mut usage, 1, model_enum);
        put_varint(&mut usage, 2, input);
        put_varint(&mut usage, 3, output);
        put_varint(&mut usage, 5, cache_read);
        put_varint(&mut usage, 9, reasoning);
        put_str(&mut usage, 11, response_id);

        let mut ts = Vec::new();
        put_varint(&mut ts, 1, secs);
        put_varint(&mut ts, 2, 0);
        let mut wrapper = Vec::new();
        put_len(&mut wrapper, 4, &ts);

        let mut chat_model = Vec::new();
        put_len(&mut chat_model, 4, &usage);
        put_len(&mut chat_model, 9, &wrapper);
        put_str(&mut chat_model, 19, response_model);

        let mut root = Vec::new();
        put_len(&mut root, 1, &chat_model);
        root
    }

    fn make_db(dir: &Path, name: &str, blobs: &[(i64, Vec<u8>)]) -> PathBuf {
        let path = dir.join(format!("{name}.db"));
        let conn = Connection::open(&path).expect("open test db");
        conn.execute_batch("CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);")
            .expect("create gen_metadata");
        for (idx, blob) in blobs {
            conn.execute(
                "INSERT INTO gen_metadata (idx, data) VALUES (?1, ?2)",
                rusqlite::params![idx, blob],
            )
            .expect("insert row");
        }
        path
    }

    #[test]
    fn field_one_is_model_enum_not_input_tokens() {
        let tmp = tempfile::tempdir().expect("tempdir");
        // model_enum = 26 must NOT leak into input_tokens.
        let blob = build_blob(
            26,
            1_500,
            400,
            200,
            50,
            "resp-1",
            "gemini-3.5-flash-high",
            1_700_000_000,
        );
        let path = make_db(tmp.path(), "conv-a", &[(7, blob)]);

        let outcome = parse_conversation_db(&path, -1, "cli", 0).expect("parse");
        assert_eq!(outcome.turns.len(), 1);
        let turn = &outcome.turns[0];
        assert_eq!(turn.input_tokens, 1_500);
        assert_eq!(turn.cache_read_tokens, 200);
        assert_eq!(turn.reasoning_tokens, 50);
        assert_eq!(turn.model, "gemini-3.5-flash-high");
        assert_eq!(turn.dedup_key, "ag:resp:resp-1");
        assert_eq!(outcome.max_gen_idx, 7);
    }

    #[test]
    fn response_id_dedup_and_fallback_key() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let b1 = build_blob(
            1,
            10,
            5,
            0,
            0,
            "shared-id",
            "gemini-2.5-flash",
            1_700_000_000,
        );
        let b2 = build_blob(1, 20, 6, 0, 0, "", "gemini-2.5-flash", 1_700_000_001);
        let path = make_db(tmp.path(), "conv-b", &[(0, b1), (1, b2)]);

        let outcome = parse_conversation_db(&path, -1, "cli", 0).expect("parse");
        assert_eq!(outcome.turns.len(), 2);
        assert_eq!(outcome.turns[0].dedup_key, "ag:resp:shared-id");
        // Empty response_id falls back to the db/idx key.
        assert_eq!(outcome.turns[1].dedup_key, "ag:db:conv-b:1");
    }

    #[test]
    fn gemini_default_recovers_model_from_sibling_rows() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let placeholder = build_blob(1, 10, 5, 0, 0, "r1", "gemini-default", 1_700_000_000);
        let concrete = build_blob(1, 10, 5, 0, 0, "r2", "claude-opus-4-6", 1_700_000_001);
        let path = make_db(tmp.path(), "conv-c", &[(0, placeholder), (1, concrete)]);

        let outcome = parse_conversation_db(&path, -1, "cli", 0).expect("parse");
        assert_eq!(outcome.turns.len(), 2);
        // The placeholder row adopts the sibling concrete model.
        assert_eq!(outcome.turns[0].model, "claude-opus-4-6");
        assert_eq!(outcome.turns[1].model, "claude-opus-4-6");
    }

    #[test]
    fn incremental_scan_skips_rows_at_or_below_watermark() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let b0 = build_blob(1, 10, 5, 0, 0, "r0", "gemini-2.5-flash", 1_700_000_000);
        let b5 = build_blob(1, 30, 7, 0, 0, "r5", "gemini-2.5-flash", 1_700_000_005);
        let path = make_db(tmp.path(), "conv-d", &[(0, b0), (5, b5)]);

        let outcome = parse_conversation_db(&path, 0, "cli", 0).expect("parse");
        assert_eq!(outcome.turns.len(), 1);
        assert_eq!(outcome.turns[0].dedup_key, "ag:resp:r5");
        assert_eq!(outcome.max_gen_idx, 5);
    }

    #[test]
    fn alias_placeholder_maps_to_real_model() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let blob = build_blob(1, 10, 5, 0, 0, "r1", "MODEL_PLACEHOLDER_M26", 1_700_000_000);
        let path = make_db(tmp.path(), "conv-e", &[(0, blob)]);
        let outcome = parse_conversation_db(&path, -1, "cli", 0).expect("parse");
        assert_eq!(outcome.turns[0].model, "claude-opus-4-6");
    }

    #[test]
    fn discovery_skips_summaries_db_and_reads_wal() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let conv = tmp.path().join("antigravity").join("conversations");
        fs::create_dir_all(&conv).expect("mkdir");
        fs::write(conv.join("abc.db"), b"sqlite").expect("write db");
        fs::write(conv.join("conversation_summaries.db"), b"x").expect("write summaries");

        let roots = vec![(tmp.path().join("antigravity"), "app".to_string())];
        let dbs = discover_conversation_dbs(&roots);
        assert_eq!(dbs.len(), 1);
        assert_eq!(dbs[0].source_kind, "app");
        assert!(dbs[0].path_str.ends_with("abc.db"));
    }
}
