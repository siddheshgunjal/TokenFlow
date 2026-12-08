use std::{fs, path::Path, path::PathBuf};

use serde_json::Value;

use crate::{
    copilot::parser::{
        as_epoch_ms, stat_discovered, DiscoveredFile, FileScanState, LineOutcome,
        CLI_DEDUP_WINDOW_MS,
    },
    copilot_pricing::{compute_turn_cost, PRICING_VERSION},
    db::Db,
    error::AppError,
    models::CopilotTurnInsert,
    settings::Settings,
};

/// Resolves the OTel export location. Order: explicit `copilot_otel_dir`
/// setting -> `$COPILOT_OTEL_FILE_EXPORTER_PATH` -> `<root>/otel`.
pub fn resolve_otel_path(settings: &Settings, root: Option<&Path>) -> Option<PathBuf> {
    let trimmed = settings.copilot_otel_dir.trim();
    if !trimmed.is_empty() {
        return Some(PathBuf::from(trimmed));
    }
    if let Ok(env_path) = std::env::var("COPILOT_OTEL_FILE_EXPORTER_PATH") {
        let env_trimmed = env_path.trim();
        if !env_trimmed.is_empty() {
            return Some(PathBuf::from(env_trimmed));
        }
    }
    root.map(|r| r.join("otel"))
}

/// Discovers OTel JSONL exports: a single file exporter path, or every
/// `*.jsonl` directly inside a directory.
pub fn discover_otel_files(path: &Path) -> Vec<DiscoveredFile> {
    if path.is_file() {
        return stat_discovered(path, "otel", None).into_iter().collect();
    }
    if !path.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(path) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
        .filter(|p| p.is_file())
        .filter_map(|p| stat_discovered(&p, "otel", None))
        .collect()
}

/// Applies one OTLP JSONL line. Handles both the `resourceSpans` wrapper and
/// flat span objects; only spans carrying `gen_ai.usage.*` attributes are
/// treated as inference turns.
pub fn apply_line(
    db: &Db,
    file: &DiscoveredFile,
    line: &str,
    _state: &mut FileScanState,
) -> Result<LineOutcome, AppError> {
    let value: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Ok(LineOutcome::Error),
    };

    let mut changed = false;
    let mut errored = false;

    if let Some(resource_spans) = value.get("resourceSpans").and_then(Value::as_array) {
        for resource in resource_spans {
            let Some(scope_spans) = resource.get("scopeSpans").and_then(Value::as_array) else {
                continue;
            };
            for scope in scope_spans {
                let Some(spans) = scope.get("spans").and_then(Value::as_array) else {
                    continue;
                };
                for span in spans {
                    match process_span(db, file, span) {
                        Ok(LineOutcome::Changed) => changed = true,
                        Ok(_) => {}
                        Err(_) => errored = true,
                    }
                }
            }
        }
    } else if value.get("attributes").is_some() || value.get("name").is_some() {
        match process_span(db, file, &value) {
            Ok(LineOutcome::Changed) => changed = true,
            Ok(_) => {}
            Err(_) => errored = true,
        }
    }

    Ok(if errored {
        LineOutcome::Error
    } else if changed {
        LineOutcome::Changed
    } else {
        LineOutcome::Ignored
    })
}

fn process_span(db: &Db, file: &DiscoveredFile, span: &Value) -> Result<LineOutcome, AppError> {
    let attrs = span.get("attributes").cloned().unwrap_or(Value::Null);

    let model = attr_str(&attrs, "gen_ai.request.model")
        .or_else(|| attr_str(&attrs, "gen_ai.response.model"))
        .or_else(|| attr_str(&attrs, "model"));
    let input = attr_i64(&attrs, "gen_ai.usage.input_tokens")
        .or_else(|| attr_i64(&attrs, "gen_ai.usage.prompt_tokens"));
    let output = attr_i64(&attrs, "gen_ai.usage.output_tokens")
        .or_else(|| attr_i64(&attrs, "gen_ai.usage.completion_tokens"));
    let cache_read = attr_i64(&attrs, "gen_ai.usage.cache_read.input_tokens")
        .or_else(|| attr_i64(&attrs, "gen_ai.usage.cached_input_tokens"))
        .or_else(|| attr_i64(&attrs, "gen_ai.usage.cache_read_tokens"));

    // Only spans that actually report inference usage are turns.
    let input = input.unwrap_or(0);
    let output = output.unwrap_or(0);
    if input == 0 && output == 0 {
        return Ok(LineOutcome::Ignored);
    }
    let cache_read = cache_read.unwrap_or(0);

    let session_id = attr_str(&attrs, "gen_ai.conversation.id")
        .or_else(|| attr_str(&attrs, "gen_ai.session.id"))
        .or_else(|| attr_str(&attrs, "session.id"))
        .unwrap_or_default();

    let ts_ms = span
        .get("timestamp")
        .and_then(as_epoch_ms)
        .or_else(|| {
            span.get("startTimeUnixNano")
                .or_else(|| span.get("timeUnixNano"))
                .and_then(as_epoch_ms)
        })
        .unwrap_or_else(|| file.mtime.saturating_mul(1000));

    // Cross-source dedup against CLI session IDs when the OTel export shares
    // the conversation id space.
    if !session_id.is_empty()
        && db.copilot_turn_exists_near(&session_id, ts_ms, CLI_DEDUP_WINDOW_MS)?
    {
        return Ok(LineOutcome::Ignored);
    }

    let span_id = span
        .pointer("/context/spanId")
        .or_else(|| span.pointer("/context/span_id"))
        .or_else(|| span.get("spanId"))
        .and_then(Value::as_str);
    let model_name = model.clone().unwrap_or_else(|| "unknown".to_string());
    let dedup_key = match span_id {
        Some(id) if !id.is_empty() => format!("otel:{id}"),
        _ => format!(
            "otel:{}:{}:{}",
            ts_ms,
            model_name,
            input
                .wrapping_mul(1_000_003)
                .wrapping_add(output)
                .wrapping_add(cache_read)
        ),
    };

    let priced = compute_turn_cost(&model_name, input, cache_read, 0, output);

    let turn = CopilotTurnInsert {
        dedup_key,
        source_kind: "otel".to_string(),
        session_id: if session_id.is_empty() {
            "otel-unknown".to_string()
        } else {
            session_id
        },
        project_key: "copilot-otel".to_string(),
        project_path: None,
        project_label: None,
        model: model_name,
        created_at: (ts_ms / 1000).max(0),
        created_at_ms: ts_ms,
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: cache_read,
        cache_write_tokens: 0,
        reasoning_tokens: 0,
        duration_ms: None,
        cost_usd: priced.cost_usd,
        premium_multiplier: None,
        priced: priced.priced,
        pricing_version: PRICING_VERSION,
        source_path: Some(file.path_str.clone()),
    };

    Ok(if db.copilot_insert_or_ignore_turn(&turn)? {
        LineOutcome::Changed
    } else {
        LineOutcome::Ignored
    })
}

/// Reads one attribute from either a plain JSON object or an OTLP
/// `[{key, value}]` pair list, tolerating OTLP `AnyValue` wrappers.
fn attr_value<'a>(attrs: &'a Value, key: &str) -> Option<&'a Value> {
    match attrs {
        Value::Object(map) => map.get(key),
        Value::Array(pairs) => pairs.iter().find_map(|pair| {
            if pair.get("key").and_then(Value::as_str) == Some(key) {
                pair.get("value")
            } else {
                None
            }
        }),
        _ => None,
    }
}

fn attr_str(attrs: &Value, key: &str) -> Option<String> {
    let value = attr_value(attrs, key)?;
    value.as_str().map(str::to_string).or_else(|| {
        value
            .get("stringValue")
            .and_then(Value::as_str)
            .map(str::to_string)
    })
}

fn attr_i64(attrs: &Value, key: &str) -> Option<i64> {
    let value = attr_value(attrs, key)?;
    value.as_i64().or_else(|| {
        // OTLP JSON encodes int64 as a string (JS cannot safely hold 64-bit
        // numbers), so `intValue`/`doubleValue` may arrive quoted.
        value
            .get("intValue")
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .or_else(|| {
                value
                    .get("doubleValue")
                    .and_then(|v| {
                        v.as_f64()
                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                    })
                    .map(|f| f as i64)
            })
    })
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

    #[test]
    fn extracts_usage_from_flat_and_wrapped_otlp_spans() {
        let (_dir, db) = test_db();
        let tmp = TempDir::new().expect("tmp");
        let file_path = tmp.path().join("otel.jsonl");
        let ts_ms = chrono::Utc::now().timestamp_millis();

        let flat = serde_json::json!({
            "name": "chat gpt-4o",
            "context": { "spanId": "span-abc" },
            "timestamp": ts_ms,
            "attributes": {
                "gen_ai.request.model": "gpt-4o",
                "gen_ai.usage.input_tokens": 200,
                "gen_ai.usage.output_tokens": 80,
                "gen_ai.conversation.id": "conv-1"
            }
        })
        .to_string();
        let wrapped = serde_json::json!({
            "resourceSpans": [{
                "scopeSpans": [{
                    "spans": [{
                        "name": "copilot.chat",
                        "startTimeUnixNano": ts_ms * 1_000_000,
                        "attributes": [
                            { "key": "gen_ai.request.model", "value": { "stringValue": "claude-sonnet-4" } },
                            { "key": "gen_ai.usage.input_tokens", "value": { "intValue": "300" } },
                            { "key": "gen_ai.usage.output_tokens", "value": { "intValue": "120" } }
                        ]
                    }]
                }]
            }]
        })
        .to_string();
        let non_inference = r#"{"name":"http.server","attributes":{"http.method":"GET"}}"#;

        fs::write(&file_path, format!("{flat}\n{wrapped}\n{non_inference}\n")).expect("write");

        let files = vec![stat_discovered(&file_path, "otel", None).expect("stat")];
        let outcome = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan");
        assert_eq!(outcome.turns_changed, 2);

        let now = chrono::Utc::now().timestamp();
        let range = db
            .copilot_usage_range(now - 86_400, now + 86_400, "day")
            .expect("range");
        assert_eq!(range.totals.turns, 2);
        assert_eq!(range.totals.new_input_tokens, 500);
        assert_eq!(range.totals.output_tokens, 200);
    }

    #[test]
    fn dedupes_against_cli_session_within_window() {
        let (_dir, db) = test_db();
        let tmp = TempDir::new().expect("tmp");
        let file_path = tmp.path().join("otel2.jsonl");
        let ts_ms = chrono::Utc::now().timestamp_millis();

        // Pre-existing CLI turn for the same conversation 5 ms earlier.
        db.copilot_insert_or_ignore_turn(&CopilotTurnInsert {
            dedup_key: "cli-event:conv-9:{ts}".replace("{ts}", &ts_ms.to_string()),
            source_kind: "cli-state".to_string(),
            session_id: "conv-9".to_string(),
            project_key: "copilot-cli".to_string(),
            project_path: None,
            project_label: None,
            model: "gpt-4o".to_string(),
            created_at: ts_ms / 1000,
            created_at_ms: ts_ms,
            input_tokens: 100,
            output_tokens: 40,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            duration_ms: None,
            cost_usd: 0.0,
            premium_multiplier: None,
            priced: false,
            pricing_version: PRICING_VERSION,
            source_path: None,
        })
        .expect("insert cli turn");

        let span = format!(
            r#"{{"name":"chat","context":{{"spanId":"span-zz"}},"timestamp":{},"attributes":{{"gen_ai.request.model":"gpt-4o","gen_ai.usage.input_tokens":100,"gen_ai.usage.output_tokens":40,"gen_ai.conversation.id":"conv-9"}}}}"#,
            ts_ms + 5
        );
        fs::write(&file_path, format!("{span}\n")).expect("write");

        let files = vec![stat_discovered(&file_path, "otel", None).expect("stat")];
        let outcome = scan_stream_files(&db, &files, PER_CYCLE_BYTE_BUDGET).expect("scan");
        assert_eq!(outcome.turns_changed, 0);
    }
}
