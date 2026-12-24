use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    claude::parser::{derive_project_label, home_dir},
    copilot::parser::{as_epoch_ms, stat_discovered, DiscoveredFile, FileScanState},
    copilot_pricing::{compute_turn_cost, PRICING_VERSION},
    db::Db,
    error::AppError,
    models::CopilotTurnInsert,
};

/// Only GitHub Copilot-hosted models are tracked. User-configured third-party
/// providers in VS Code chat (personal OpenAI/Anthropic keys, Ollama, ...)
/// are out of scope and skipped.
pub const COPILOT_MODEL_PREFIX: &str = "copilot/";

/// `(source_kind, user-data dir name)` for every VS Code-family editor that
/// is scanned. **Cursor is deliberately absent** — its chat storage is
/// excluded by product policy and must never be added here.
const FLAVORS: &[(&str, &str)] = &[
    ("vscode", "Code"),
    ("vscode-insiders", "Code - Insiders"),
    ("vscodium", "VSCodium"),
    ("vscodium-insiders", "VSCodium - Insiders"),
    ("code-oss", "Code - OSS"),
];

/// Flatpak app-id -> user-data dir name.
#[cfg(target_os = "linux")]
const FLATPAK_APPS: &[(&str, &str)] = &[
    ("com.visualstudio.code", "Code"),
    ("com.visualstudio.code.insiders", "Code - Insiders"),
    ("com.vscodium.codium", "VSCodium"),
    ("com.vscodium.codium-insiders", "VSCodium - Insiders"),
];

/// Snap package -> user-data dir name.
#[cfg(target_os = "linux")]
const SNAP_PKGS: &[(&str, &str)] = &[
    ("code", "Code"),
    ("code-insiders", "Code - Insiders"),
    ("codium", "VSCodium"),
    ("codium-insiders", "VSCodium - Insiders"),
];

#[cfg(target_os = "linux")]
fn flavor_kind_for(dir_name: &str) -> &'static str {
    FLAVORS
        .iter()
        .find(|(_, name)| *name == dir_name)
        .map(|(kind, _)| *kind)
        .unwrap_or("vscode")
}

/// Pure platform path resolution: every candidate `User` data dir for the
/// given home (and optional `$XDG_CONFIG_HOME`), deduplicated by canonical
/// path so symlinked installs are never scanned twice. Kept free of env
/// reads (except the Windows `%APPDATA%` fallback) so tests can drive it
/// with fake home directories.
// `xdg_config_home` is only consulted by the Linux and fallback branches
// below; macOS/Windows would otherwise warn about the unused parameter.
#[cfg_attr(
    any(target_os = "macos", target_os = "windows"),
    allow(unused_variables)
)]
pub fn user_dirs_for(home: &Path, xdg_config_home: Option<&Path>) -> Vec<(&'static str, PathBuf)> {
    let mut candidates: Vec<(&'static str, PathBuf)> = Vec::new();

    #[cfg(target_os = "linux")]
    {
        // Sandboxed builds (Flatpak/Snap) point XDG_CONFIG_HOME at a private
        // app dir while host editors keep their data under ~/.config — scan
        // both so a native VS Code is still found from inside the sandbox.
        let default_config = home.join(".config");
        let mut config_bases: Vec<PathBuf> = Vec::new();
        if let Some(xdg) = xdg_config_home {
            config_bases.push(xdg.to_path_buf());
        }
        if !config_bases.contains(&default_config) {
            config_bases.push(default_config);
        }
        for base in &config_bases {
            for (kind, name) in FLAVORS {
                candidates.push((kind, base.join(name).join("User")));
            }
        }
        for (app_id, name) in FLATPAK_APPS {
            candidates.push((
                flavor_kind_for(name),
                home.join(".var/app")
                    .join(app_id)
                    .join("config")
                    .join(name)
                    .join("User"),
            ));
        }
        for (pkg, name) in SNAP_PKGS {
            candidates.push((
                flavor_kind_for(name),
                home.join("snap")
                    .join(pkg)
                    .join("current/.config")
                    .join(name)
                    .join("User"),
            ));
        }
    }
    #[cfg(target_os = "macos")]
    {
        let support = home.join("Library/Application Support");
        for (kind, name) in FLAVORS {
            candidates.push((kind, support.join(name).join("User")));
        }
    }
    #[cfg(target_os = "windows")]
    {
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        for (kind, name) in FLAVORS {
            candidates.push((kind, appdata.join(name).join("User")));
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let config_base = xdg_config_home
            .map(Path::to_path_buf)
            .unwrap_or_else(|| home.join(".config"));
        for (kind, name) in FLAVORS {
            candidates.push((kind, config_base.join(name).join("User")));
        }
    }

    // Dedup by canonical path, keeping the first (highest-priority) candidate
    // so a symlinked Flatpak/Snap install never double-scans the standard dir.
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (kind, path) in candidates {
        let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(canonical) {
            out.push((kind, path));
        }
    }
    out
}

/// The real VS Code-family `User` dirs on this machine.
pub fn vscode_user_dirs() -> Vec<(&'static str, PathBuf)> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    let xdg = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty());
    user_dirs_for(&home, xdg.as_deref())
}

/// Cheap detection: any candidate `User` dir exists on disk.
pub fn any_user_dir_exists() -> bool {
    vscode_user_dirs().iter().any(|(_, dir)| dir.is_dir())
}

/// Source kinds of VS Code-family installs actually present on disk.
pub fn found_flavors() -> Vec<String> {
    let mut out = Vec::new();
    for (kind, dir) in vscode_user_dirs() {
        if dir.is_dir() && !out.iter().any(|k| k == kind) {
            out.push(kind.to_string());
        }
    }
    out
}

/// Discovers chat-session JSONL files across every installed VS Code family
/// editor.
pub fn discover_files() -> Vec<DiscoveredFile> {
    let mut out = Vec::new();
    for (kind, dir) in vscode_user_dirs() {
        out.extend(discover_files_in_user_dir(&dir, kind));
    }
    out
}

/// Discovers `workspaceStorage/*/chatSessions/*.jsonl` (with workspace
/// attribution from the sibling `workspace.json`) and
/// `globalStorage/emptyWindowChatSessions/*.jsonl` under one `User` dir.
pub fn discover_files_in_user_dir(user_dir: &Path, kind: &str) -> Vec<DiscoveredFile> {
    let mut out = Vec::new();

    let ws_root = user_dir.join("workspaceStorage");
    if let Ok(entries) = fs::read_dir(&ws_root) {
        for entry in entries.flatten() {
            let ws_dir = entry.path();
            if !ws_dir.is_dir() {
                continue;
            }
            let project_path = read_workspace_folder(&ws_dir);
            let sessions_dir = ws_dir.join("chatSessions");
            for file in jsonl_files(&sessions_dir) {
                out.push(stat_with_project(&file, kind, project_path.clone()));
            }
        }
    }

    let empty_dir = user_dir.join("globalStorage/emptyWindowChatSessions");
    for file in jsonl_files(&empty_dir) {
        out.push(stat_with_project(&file, kind, None));
    }

    out
}

fn stat_with_project(path: &Path, kind: &str, project_path: Option<String>) -> DiscoveredFile {
    // Callers only pass paths returned by `jsonl_files`, which already
    // filtered to existing files; fall back to an empty stat on races.
    stat_discovered(path, kind, project_path.clone()).unwrap_or_else(|| DiscoveredFile {
        path: path.to_path_buf(),
        path_str: path.to_string_lossy().to_string(),
        size: 0,
        mtime: 0,
        source_kind: kind.to_string(),
        project_path,
    })
}

fn jsonl_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
        .filter(|p| p.is_file())
        .collect()
}

/// Reads the sibling `workspace.json` and decodes its `folder` (or `workspace`)
/// file URI into a filesystem path.
fn read_workspace_folder(ws_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(ws_dir.join("workspace.json")).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    let uri = value
        .get("folder")
        .or_else(|| value.get("workspace"))
        .and_then(Value::as_str)?;
    decode_file_uri(uri)
}

/// Decodes a `file:///...` URI into a local path (percent-decoded, Windows
/// drive-letter form normalized).
pub fn decode_file_uri(uri: &str) -> Option<String> {
    let rest = uri
        .strip_prefix("file://")
        .or_else(|| uri.strip_prefix("FILE://"))?;
    let decoded = percent_decode(rest)?;
    let bytes = decoded.as_bytes();
    // Windows: "/c:/foo" or "/C%3A/foo" (already decoded) -> "c:/foo"
    if bytes.len() > 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        return Some(decoded[1..].to_string());
    }
    Some(decoded)
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            let byte = u8::from_str_radix(hex, 16).ok()?;
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

// ============================================================================
// chatSessions mutation-log replay (kind 0 snapshot / kind 1 update / kind 2 append)
// ============================================================================

/// Compact per-request view kept across scan cycles (persisted as part of
/// `copilot_file_state.state_json`). Only token-relevant fields are stored.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VscodeRequestView {
    pub model_id: Option<String>,
    pub resolved_model: Option<String>,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    /// Authoritative final output count (`result.metadata.outputTokens`).
    pub output_tokens: Option<i64>,
    /// Sum of `result.metadata.toolCallRounds[*].thinking.tokens`.
    pub thinking_tokens: i64,
    pub start_time_ms: Option<i64>,
    pub duration_ms: Option<i64>,
    pub request_id: Option<String>,
    /// True once a `copilot_turns` row exists for this request and it is
    /// authoritatively final (authoritative output tokens present).
    pub emitted: bool,
    /// True once the request was emitted via idle finalization (no
    /// authoritative `outputTokens`). It may still be revised by a later
    /// mutation, so it is re-checked whenever the file changes.
    pub idle_finalized: bool,
    /// True for models outside the `copilot/*` namespace (never re-checked).
    pub skipped: bool,
}

/// Extracts the token-relevant subset of a raw chat request object.
fn extract_request(raw: &Value) -> VscodeRequestView {
    VscodeRequestView {
        model_id: raw
            .get("modelId")
            .and_then(Value::as_str)
            .map(str::to_string),
        resolved_model: raw
            .get("resolvedModel")
            .and_then(Value::as_str)
            .map(str::to_string),
        prompt_tokens: raw.get("promptTokens").and_then(Value::as_i64).unwrap_or(0),
        completion_tokens: raw
            .get("completionTokens")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        output_tokens: raw
            .pointer("/result/metadata/outputTokens")
            .and_then(Value::as_i64),
        thinking_tokens: sum_thinking_tokens(raw.pointer("/result/metadata/toolCallRounds")),
        start_time_ms: raw
            .pointer("/result/timings/startTime")
            .and_then(as_epoch_ms)
            .or_else(|| raw.get("timestamp").and_then(as_epoch_ms))
            .or_else(|| raw.get("createdAt").and_then(as_epoch_ms)),
        duration_ms: raw.get("duration").and_then(Value::as_i64).or_else(|| {
            raw.pointer("/result/timings/totalElapsed")
                .and_then(Value::as_i64)
        }),
        request_id: raw
            .get("requestId")
            .and_then(Value::as_str)
            .or_else(|| raw.get("id").and_then(Value::as_str))
            .map(str::to_string),
        emitted: false,
        idle_finalized: false,
        skipped: false,
    }
}

fn sum_thinking_tokens(rounds: Option<&Value>) -> i64 {
    rounds
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|r| r.pointer("/thinking/tokens").and_then(Value::as_i64))
                .sum()
        })
        .unwrap_or(0)
}

/// Applies one mutation-log line to the reconstructed session view.
///
/// - `kind: 0` — initial snapshot: `v` replaces the whole session.
/// - `kind: 1` — path update: `k` addresses a field inside the session
///   (typically `["requests", idx, "result", "metadata", "outputTokens"]`).
/// - `kind: 2` — append: `k` is `["requests"]` and `v` (object or array) is
///   appended to the request list.
pub fn apply_mutation_line(state: &mut FileScanState, line: &str) -> Result<(), String> {
    let value: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    let kind = value.get("kind").and_then(Value::as_i64).unwrap_or(-1);

    match kind {
        0 => {
            let Some(v) = value.get("v") else {
                return Ok(());
            };
            state.vscode_session_id = v
                .get("sessionId")
                .or_else(|| v.get("session_id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            state.vscode_requests = v
                .get("requests")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().map(extract_request).collect())
                .unwrap_or_default();
            Ok(())
        }
        1 => {
            let Some(k) = value.get("k").and_then(Value::as_array) else {
                return Ok(());
            };
            let Some(v) = value.get("v") else {
                return Ok(());
            };
            apply_path_update(state, k, v);
            Ok(())
        }
        2 => {
            let Some(k) = value.get("k").and_then(Value::as_array) else {
                return Ok(());
            };
            let Some(v) = value.get("v") else {
                return Ok(());
            };
            // Appends only ever address the requests array itself.
            if k.len() != 1 || k.first().and_then(Value::as_str) != Some("requests") {
                return Ok(());
            }
            match v {
                Value::Array(items) => state
                    .vscode_requests
                    .extend(items.iter().map(extract_request)),
                single => state.vscode_requests.push(extract_request(single)),
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn apply_path_update(state: &mut FileScanState, k: &[Value], v: &Value) {
    if k.first().and_then(Value::as_str) != Some("requests") {
        return;
    }
    if k.len() == 1 {
        // Whole-array replacement.
        if let Some(arr) = v.as_array() {
            state.vscode_requests = arr.iter().map(extract_request).collect();
        }
        return;
    }

    let idx = match k.get(1) {
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) => s.parse().ok(),
        _ => None,
    };
    let Some(idx) = idx else { return };
    let Some(req) = state.vscode_requests.get_mut(idx as usize) else {
        return;
    };

    let tail: Vec<&str> = k
        .get(2..)
        .unwrap_or(&[])
        .iter()
        .map(|v| v.as_str().unwrap_or(""))
        .collect();

    // Emission marks token-less superseded requests `skipped` (and non-Copilot
    // models likewise), but a later mutation can still land tokens or a
    // resolved model on them — e.g. when kind-1 updates arrive in a later
    // byte-budget cycle than the kind-2 append. Revive the request whenever a
    // token/model field lands so the turn is not lost forever.
    match tail.as_slice() {
        [] => {
            // Full request replacement; re-evaluate emission.
            *req = extract_request(v);
        }
        ["result"] => {
            req.skipped = false;
            if let Some(out) = v.pointer("/metadata/outputTokens").and_then(Value::as_i64) {
                req.output_tokens = Some(out);
            }
            if v.pointer("/metadata/toolCallRounds").is_some() {
                req.thinking_tokens = sum_thinking_tokens(v.pointer("/metadata/toolCallRounds"));
            }
            if let Some(st) = v.pointer("/timings/startTime").and_then(as_epoch_ms) {
                req.start_time_ms = Some(st);
            }
        }
        ["result", "metadata"] => {
            req.skipped = false;
            if let Some(out) = v.get("outputTokens").and_then(Value::as_i64) {
                req.output_tokens = Some(out);
            }
            if let Some(rounds) = v.get("toolCallRounds") {
                req.thinking_tokens = sum_thinking_tokens(Some(rounds));
            }
        }
        ["result", "metadata", "outputTokens"] => {
            req.skipped = false;
            req.output_tokens = v.as_i64();
        }
        ["result", "metadata", "toolCallRounds"] => {
            req.thinking_tokens = sum_thinking_tokens(Some(v));
        }
        ["result", "timings", "startTime"] => {
            req.start_time_ms = as_epoch_ms(v);
        }
        ["promptTokens"] => {
            req.skipped = false;
            req.prompt_tokens = v.as_i64().unwrap_or(req.prompt_tokens);
        }
        ["completionTokens"] => {
            req.skipped = false;
            req.completion_tokens = v.as_i64().unwrap_or(req.completion_tokens);
        }
        ["modelId"] => {
            req.skipped = false;
            req.model_id = v.as_str().map(str::to_string);
        }
        ["resolvedModel"] => {
            req.skipped = false;
            req.resolved_model = v.as_str().map(str::to_string);
        }
        ["duration"] => {
            req.duration_ms = v.as_i64();
        }
        _ => {}
    }
}

// ============================================================================
// Turn emission
// ============================================================================

/// Emits `copilot_turns` rows for reconstructed VS Code requests. A request
/// is emitted once it carries tokens and is settled: it has authoritative
/// `outputTokens`, or its session file has been idle for
/// [`crate::copilot::parser::VSCODE_FINALIZE_IDLE_SECS`]. A request
/// superseded by a later one is NOT finalized early: its provisional
/// `completionTokens` can diverge wildly from the authoritative count (e.g.
/// 100 vs 900 when reasoning tokens are involved), so it waits for idle
/// finalization. Rows are UPSERTed under a stable dedup key so late token
/// updates fix the stored counts instead of double-counting.
///
/// Returns the number of rows actually inserted or changed.
pub fn emit_vscode_turns(
    db: &Db,
    file: &DiscoveredFile,
    state: &mut FileScanState,
    idle_finalized: bool,
) -> Result<usize, AppError> {
    let mut changed = 0usize;
    let count = state.vscode_requests.len();
    let session_id = state
        .vscode_session_id
        .clone()
        .or_else(|| {
            file.path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| "unknown".to_string());

    let project_key = file
        .project_path
        .clone()
        .unwrap_or_else(|| "unassigned".to_string());
    let project_label = derive_project_label(file.project_path.as_deref(), &project_key);

    for (idx, req) in state.vscode_requests.iter_mut().enumerate() {
        if req.emitted || req.skipped {
            continue;
        }

        let Some(model_raw) = req.resolved_model.clone().or_else(|| req.model_id.clone()) else {
            continue; // Model not resolved yet.
        };
        if model_raw.is_empty() {
            continue;
        }
        if !model_raw.starts_with(COPILOT_MODEL_PREFIX) {
            req.skipped = true;
            continue;
        }
        let model = model_raw
            .strip_prefix(COPILOT_MODEL_PREFIX)
            .unwrap_or(&model_raw)
            .to_string();

        let has_tokens =
            req.prompt_tokens > 0 || req.completion_tokens > 0 || req.output_tokens.is_some();
        if !has_tokens {
            // A request superseded by a later one will never receive tokens.
            if idx + 1 < count {
                req.skipped = true;
            }
            continue;
        }

        let output = req.output_tokens.unwrap_or(req.completion_tokens);
        // Only authoritative `outputTokens` finalizes a request; a superseded
        // request keeps waiting for idle finalization (see function docs).
        let authoritative = req.output_tokens.is_some();
        let settled = authoritative || idle_finalized || req.idle_finalized;
        if !settled {
            continue; // Still streaming; wait for authoritative tokens.
        }

        let created_at_ms = req
            .start_time_ms
            .unwrap_or_else(|| file.mtime.saturating_mul(1000));
        let created_at = (created_at_ms / 1000).max(0);
        let priced = compute_turn_cost(&model, req.prompt_tokens, 0, 0, output);

        let dedup_key = format!(
            "vscode:{}:{}",
            session_id,
            req.request_id.clone().unwrap_or_else(|| idx.to_string())
        );

        let turn = CopilotTurnInsert {
            dedup_key,
            source_kind: file.source_kind.clone(),
            session_id: session_id.clone(),
            project_key: project_key.clone(),
            project_path: file.project_path.clone(),
            project_label: Some(project_label.clone()),
            model,
            created_at,
            created_at_ms,
            input_tokens: req.prompt_tokens,
            output_tokens: output,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: req.thinking_tokens,
            duration_ms: req.duration_ms,
            cost_usd: priced.cost_usd,
            premium_multiplier: None,
            priced: priced.priced,
            pricing_version: PRICING_VERSION,
            source_path: Some(file.path_str.clone()),
        };

        if db.copilot_upsert_vscode_turn(&turn)? {
            changed += 1;
        }
        if authoritative {
            req.emitted = true;
        } else {
            req.idle_finalized = true;
        }
    }

    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copilot::parser::{scan_stream_files, PER_CYCLE_BYTE_BUDGET};
    use tempfile::TempDir;

    fn test_db() -> (TempDir, Db) {
        let dir = TempDir::new().expect("tempdir");
        let db = Db::open(&dir.path().join("test.db")).expect("db open");
        (dir, db)
    }

    /// Builds a `User` dir with one workspace session containing the given
    /// mutation-log lines.
    fn write_session(user_dir: &Path, ws_hash: &str, session: &str, lines: &[&str]) {
        let ws_dir = user_dir.join("workspaceStorage").join(ws_hash);
        fs::create_dir_all(ws_dir.join("chatSessions")).expect("mkdir chatSessions");
        fs::write(
            ws_dir.join("workspace.json"),
            r#"{"folder":"file:///home/dev/projects/my-app","workspace":null}"#,
        )
        .expect("write workspace.json");
        let body = lines.iter().map(|l| format!("{l}\n")).collect::<String>();
        fs::write(
            ws_dir.join("chatSessions").join(format!("{session}.jsonl")),
            body,
        )
        .expect("write session");
    }

    #[test]
    fn replays_kind_0_1_2_mutations_and_emits_copilot_turns() {
        let (_dir, db) = test_db();
        let tmp = TempDir::new().expect("tmp");
        let user_dir = tmp.path().join("User");
        // startTime must be relative to now: the usage-range assertions below
        // query ±1 day around the current time.
        let start_ms = chrono::Utc::now().timestamp_millis();
        let lines: Vec<String> = vec![
            r#"{"kind":0,"v":{"sessionId":"sess-1","requests":[]}}"#.to_string(),
            serde_json::json!({
                "kind": 2,
                "k": ["requests"],
                "v": [{
                    "modelId": "copilot/gpt-4o",
                    "promptTokens": 1200,
                    "completionTokens": 0,
                    "result": { "timings": { "startTime": start_ms } }
                }]
            })
            .to_string(),
            r#"{"kind":1,"k":["requests",0,"completionTokens"],"v":340}"#.to_string(),
            r#"{"kind":1,"k":["requests",0,"result","metadata","outputTokens"],"v":340}"#.to_string(),
            r#"{"kind":1,"k":["requests",0,"result","metadata","toolCallRounds"],"v":[{"thinking":{"tokens":80}},{"thinking":{"tokens":20}}]}"#.to_string(),
            r#"{"kind":2,"k":["requests"],"v":[{"modelId":"copilot/claude-sonnet-4","promptTokens":900,"completionTokens":210,"result":{"metadata":{"outputTokens":210}}}]}"#.to_string(),
        ];
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_session(&user_dir, "abc123", "sess-1", &refs);

        let files = discover_files_in_user_dir(&user_dir, "vscode");
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].project_path.as_deref(),
            Some("/home/dev/projects/my-app")
        );

        let outcome = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan");
        assert_eq!(outcome.turns_changed, 2);

        let now = chrono::Utc::now().timestamp();
        let range = db
            .copilot_usage_range(now - 86_400, now + 86_400, "day")
            .expect("range");
        assert_eq!(range.totals.turns, 2);
        // gpt-4o: input 1200, output 340 (authoritative), reasoning 100.
        // claude: input 900, output 210.
        assert_eq!(range.totals.new_input_tokens, 2100);
        assert_eq!(range.totals.output_tokens, 550);
        assert_eq!(range.totals.reasoning_tokens, 100);
        assert_eq!(range.totals.sessions, 1);

        let details = db
            .copilot_details(now - 86_400, now + 86_400, "projects")
            .expect("details");
        assert_eq!(details.rows.len(), 1);
        assert_eq!(details.rows[0].key, "/home/dev/projects/my-app");
        assert_eq!(details.rows[0].label, "my-app");
    }

    #[test]
    fn late_output_tokens_update_the_existing_turn_instead_of_duplicating() {
        let (_dir, db) = test_db();
        let tmp = TempDir::new().expect("tmp");
        let file_path = tmp.path().join("chat-sess-2.jsonl");

        // Cycle 1: request appended with only completionTokens. The
        // discovered mtime is backdated (the scanner trusts the supplied
        // mtime and never re-stats) so idle finalization applies: the turn
        // is emitted with the provisional count and marked idle-finalized
        // (revisable).
        fs::write(
            &file_path,
            format!(
                "{}\n",
                r#"{"kind":2,"k":["requests"],"v":[{"modelId":"copilot/gpt-4.1","promptTokens":500,"completionTokens":100}]}"#
            ),
        )
        .expect("write");

        let mut stale = stat_discovered(&file_path, "vscode", None).expect("stat");
        stale.mtime = chrono::Utc::now().timestamp() - 600;
        let files = vec![stale];
        let r1 = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan 1");
        assert_eq!(r1.turns_changed, 1);

        // Cycle 2: authoritative outputTokens mutation lands (900 total).
        fs::write(
            &file_path,
            format!(
                "{}\n{}\n",
                r#"{"kind":2,"k":["requests"],"v":[{"modelId":"copilot/gpt-4.1","promptTokens":500,"completionTokens":100}]}"#,
                r#"{"kind":1,"k":["requests",0,"result","metadata","outputTokens"],"v":900}"#
            ),
        )
        .expect("rewrite");
        let files = vec![stat_discovered(&file_path, "vscode", None).expect("stat")];
        let r2 = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan 2");
        assert_eq!(r2.turns_changed, 1); // updated, not duplicated

        let now = chrono::Utc::now().timestamp();
        let range = db
            .copilot_usage_range(now - 86_400, now + 86_400, "day")
            .expect("range");
        assert_eq!(range.totals.turns, 1);
        assert_eq!(range.totals.output_tokens, 900);
        assert_eq!(range.totals.new_input_tokens, 500);
    }

    /// A request superseded while still token-less is marked `skipped`, but a
    /// later kind-1 token update must revive it instead of losing the turn
    /// (e.g. when the updates land in a later byte-budget cycle).
    #[test]
    fn late_token_updates_unskip_a_tokenless_request() {
        let (_dir, db) = test_db();
        let tmp = TempDir::new().expect("tmp");
        let file_path = tmp.path().join("chat-sess-3.jsonl");
        let append_line = r#"{"kind":2,"k":["requests"],"v":[{"modelId":"copilot/gpt-4.1"},{"modelId":"copilot/gpt-4.1"}]}"#;

        // Cycle 1: two token-less requests appended together. The first is
        // superseded by the second, so emission marks it `skipped` while it
        // still has no tokens. The mtime is backdated so idle finalization
        // applies to whatever does carry tokens.
        fs::write(&file_path, format!("{append_line}\n")).expect("write");
        let mut stale = stat_discovered(&file_path, "vscode", None).expect("stat");
        stale.mtime = chrono::Utc::now().timestamp() - 600;
        let files = vec![stale];
        let r1 = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan 1");
        assert_eq!(r1.turns_changed, 0);

        // Cycle 2: kind-1 token updates arrive for the superseded request.
        fs::write(
            &file_path,
            format!(
                "{append_line}\n{}\n{}\n",
                r#"{"kind":1,"k":["requests",0,"promptTokens"],"v":700}"#,
                r#"{"kind":1,"k":["requests",0,"completionTokens"],"v":250}"#
            ),
        )
        .expect("rewrite");
        let mut stale = stat_discovered(&file_path, "vscode", None).expect("stat");
        stale.mtime = chrono::Utc::now().timestamp() - 600;
        let files = vec![stale];
        let r2 = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan 2");
        assert_eq!(r2.turns_changed, 1);

        // created_at falls back to the backdated file mtime, inside ±1 day.
        let now = chrono::Utc::now().timestamp();
        let range = db
            .copilot_usage_range(now - 86_400, now + 86_400, "day")
            .expect("range");
        assert_eq!(range.totals.turns, 1);
        assert_eq!(range.totals.new_input_tokens, 700);
        assert_eq!(range.totals.output_tokens, 250);
    }

    #[test]
    fn streaming_requests_wait_for_authoritative_output_tokens() {
        let (_dir, db) = test_db();
        let tmp = TempDir::new().expect("tmp");
        let file_path = tmp.path().join("live-session.jsonl");

        // Fresh file (mtime = now): a request with only completionTokens must
        // NOT be emitted yet — it may still be streaming.
        fs::write(
            &file_path,
            format!(
                "{}\n",
                r#"{"kind":2,"k":["requests"],"v":[{"modelId":"copilot/gpt-4o","promptTokens":100,"completionTokens":50}]}"#
            ),
        )
        .expect("write");

        let files = vec![stat_discovered(&file_path, "vscode", None).expect("stat")];
        let r1 = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan 1");
        assert_eq!(r1.turns_changed, 0);

        // Non-Copilot models are skipped without emitting.
        fs::write(
            &file_path,
            format!(
                "{}\n{}\n",
                r#"{"kind":2,"k":["requests"],"v":[{"modelId":"copilot/gpt-4o","promptTokens":100,"completionTokens":50}]}"#,
                r#"{"kind":2,"k":["requests"],"v":[{"modelId":"openai/gpt-4o","promptTokens":10,"completionTokens":5,"result":{"metadata":{"outputTokens":5}}}]}"#
            ),
        )
        .expect("rewrite");
        let files = vec![stat_discovered(&file_path, "vscode", None).expect("stat")];
        let r2 = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan 2");
        assert_eq!(r2.turns_changed, 0);

        let state_row = db
            .copilot_file_state(&file_path.to_string_lossy())
            .expect("state");
        let state: FileScanState =
            serde_json::from_str(state_row.unwrap().state_json.as_deref().unwrap()).expect("state");
        assert!(state.vscode_requests[1].skipped);
        assert!(!state.vscode_requests[0].emitted);
    }

    #[test]
    fn user_dir_resolution_includes_vscodium_insiders_and_excludes_cursor() {
        let home = Path::new("/fake/home");
        let dirs = user_dirs_for(home, None);

        // Every flavor is represented on Linux (standard + Flatpak + Snap).
        let kinds: HashSet<&str> = dirs.iter().map(|(k, _)| *k).collect();
        for expected in [
            "vscode",
            "vscode-insiders",
            "vscodium",
            "vscodium-insiders",
            "code-oss",
        ] {
            assert!(kinds.contains(expected), "missing kind {expected}");
        }

        // Cursor must never appear in any candidate path.
        for (_, path) in &dirs {
            let lower = path.to_string_lossy().to_lowercase();
            assert!(!lower.contains("cursor"), "Cursor path leaked: {path:?}");
        }

        #[cfg(target_os = "linux")]
        {
            let paths: Vec<String> = dirs
                .iter()
                .map(|(_, p)| p.to_string_lossy().to_string())
                .collect();
            assert!(paths.contains(&"/fake/home/.config/VSCodium/User".to_string()));
            assert!(paths.contains(&"/fake/home/.config/Code - Insiders/User".to_string()));
            assert!(paths.contains(
                &"/fake/home/.var/app/com.vscodium.codium/config/VSCodium/User".to_string()
            ));
            assert!(
                paths.contains(&"/fake/home/snap/codium/current/.config/VSCodium/User".to_string())
            );
            // A non-default XDG_CONFIG_HOME (e.g. inside a Flatpak/Snap
            // sandbox) is scanned alongside ~/.config, not instead of it.
            let xdg_dirs = user_dirs_for(home, Some(Path::new("/xdg")));
            assert!(xdg_dirs
                .iter()
                .any(|(_, p)| p == &PathBuf::from("/xdg/Code/User")));
            assert!(xdg_dirs
                .iter()
                .any(|(_, p)| p == &PathBuf::from("/fake/home/.config/Code/User")));
            // An XDG value equal to ~/.config collapses to one candidate.
            let same_dirs = user_dirs_for(home, Some(Path::new("/fake/home/.config")));
            let code_std: Vec<_> = same_dirs
                .iter()
                .filter(|(_, p)| p == &PathBuf::from("/fake/home/.config/Code/User"))
                .collect();
            assert_eq!(code_std.len(), 1);
        }
    }

    #[test]
    fn decodes_file_uris_including_windows_drives_and_percent_encoding() {
        assert_eq!(
            decode_file_uri("file:///home/dev/my%20app"),
            Some("/home/dev/my app".to_string())
        );
        assert_eq!(
            decode_file_uri("file:///c%3A/Users/dev/proj"),
            Some("c:/Users/dev/proj".to_string())
        );
        assert_eq!(decode_file_uri("http://example.com/x"), None);
    }
}
