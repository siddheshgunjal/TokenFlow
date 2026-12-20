use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    extract::State,
    http::{
        header::{HeaderName, HeaderValue, HOST, ORIGIN},
        HeaderMap, Request, StatusCode,
    },
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{any, get},
    Json, Router,
};
use futures_util::{stream, StreamExt};
use serde_json::json;
use tokio::net::TcpListener;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

use crate::{
    models::{short_model_name, EngineProxyStatus, LocalEngine, OllamaLogInsert, TimingSource},
    state::{AppState, ProxyActivityGuard},
};

const MAX_INSPECT_BUFFER_BYTES: usize = 16 * 1024 * 1024;

/// Cap for buffering Moltra request bodies in memory. Moltra's HTTP server
/// sizes request bodies from `Content-Length` and rejects chunked transfer
/// encoding, so its bodies cannot be streamed (see `upstream_request_body`);
/// chat, completion, and embedding payloads are small.
const MAX_BUFFERED_REQUEST_BYTES: usize = 64 * 1024 * 1024;

static REQUEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
struct ProxyContext {
    state: AppState,
    client: reqwest::Client,
    engine: LocalEngine,
    upstream_url: String,
}

/// Spawns one independent proxy supervisor task per supported local engine.
/// Bind failures are reported through per-engine `ProxyStatus` entries rather
/// than crashing the desktop app.
pub fn spawn(state: AppState) {
    // `no_proxy` is important: a developer's HTTP_PROXY must never route local
    // inference traffic through a remote proxy.
    let client = match reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .pool_max_idle_per_host(4)
        .pool_idle_timeout(Duration::from_secs(30))
        .user_agent(concat!("TokenFlow/", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(client) => client,
        Err(err) => {
            tracing::error!(%err, "Could not build local proxy HTTP client");
            return;
        }
    };

    for engine in LocalEngine::ALL {
        let state = state.clone();
        let client = client.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(err) = run_engine(state, client, engine).await {
                tracing::error!(%err, engine = engine.as_str(), "Local engine proxy stopped unexpectedly");
            }
        });
    }
}

async fn run_engine(
    state: AppState,
    client: reqwest::Client,
    engine: LocalEngine,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut restart_rx = state.subscribe_proxy_restart();

    loop {
        let cfg = state.settings().engine_config(engine);

        if !cfg.enabled {
            state.update_engine_proxy_status(
                engine,
                EngineProxyStatus {
                    engine: engine.as_str().to_string(),
                    enabled: false,
                    running: false,
                    bind_address: cfg.bind_addr().to_string(),
                    upstream_url: cfg.upstream_url.clone(),
                    error: None,
                },
            );
            if restart_rx.changed().await.is_err() {
                break;
            }
            continue;
        }

        let bind_address = cfg.bind_addr();
        let app = build_router(
            ProxyContext {
                state: state.clone(),
                client: client.clone(),
                engine,
                upstream_url: cfg.upstream_url.clone(),
            },
            cfg.expose_lan,
            cfg.allowed_origins.clone(),
        );

        match TcpListener::bind(bind_address).await {
            Ok(listener) => {
                state.update_engine_proxy_status(
                    engine,
                    EngineProxyStatus {
                        engine: engine.as_str().to_string(),
                        enabled: true,
                        running: true,
                        bind_address: bind_address.to_string(),
                        upstream_url: cfg.upstream_url.clone(),
                        error: None,
                    },
                );
                tracing::info!(
                    engine = engine.as_str(),
                    %bind_address,
                    upstream = %cfg.upstream_url,
                    "Local AI proxy listening"
                );

                // Selective graceful shutdown: only rebind this engine if its
                // own config changed, leaving other engines' streams untouched.
                let shutdown_state = state.clone();
                let active_cfg = cfg.clone();
                let mut rx = restart_rx.clone();
                axum::serve(listener, app)
                    .with_graceful_shutdown(async move {
                        loop {
                            if rx.changed().await.is_err() {
                                break;
                            }
                            if shutdown_state.settings().engine_config(engine) != active_cfg {
                                break;
                            }
                        }
                    })
                    .await?;

                tracing::info!(
                    engine = engine.as_str(),
                    "Local AI proxy rebinding for updated settings"
                );
            }
            Err(err) => {
                let message = format!("Could not bind {bind_address}: {err}");
                state.update_engine_proxy_status(
                    engine,
                    EngineProxyStatus {
                        engine: engine.as_str().to_string(),
                        enabled: true,
                        running: false,
                        bind_address: bind_address.to_string(),
                        upstream_url: cfg.upstream_url.clone(),
                        error: Some(message.clone()),
                    },
                );
                tracing::error!(
                    engine = engine.as_str(),
                    %message,
                    "Local AI proxy could not start"
                );

                if restart_rx.changed().await.is_err() {
                    break;
                }
            }
        }
    }

    Ok(())
}

async fn health(State(ctx): State<ProxyContext>) -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "status": "ok",
            "service": "tokenflow-proxy",
            "engine": ctx.engine.as_str(),
            "version": env!("CARGO_PKG_VERSION"),
            "upstream": ctx.upstream_url,
        })),
    )
}

/// Pure helper so route policy is directly unit-testable.
fn health_route_is_local(engine: LocalEngine) -> bool {
    !engine.passthrough_health()
}

fn build_router(ctx: ProxyContext, expose_lan: bool, allowed_origins: Vec<String>) -> Router {
    let mut app = Router::new()
        .route("/__tokenflow/health", get(health))
        .fallback(any(proxy_handler));
    if health_route_is_local(ctx.engine) {
        app = app.route("/health", get(health));
    }
    // The host/origin guard is the outermost layer (added last): DNS-rebinding
    // `Host` headers and disallowed browser `Origin`s are rejected with 403
    // before the CORS layer or the forwarding handler ever run.
    app.layer(cors_layer(allowed_origins.clone()))
        .layer(axum::middleware::from_fn_with_state(
            HostOriginGuard {
                expose_lan,
                allowed_origins,
            },
            validate_host_and_origin,
        ))
        .with_state(ctx)
}

/// Builds the request body to forward upstream. Moltra's HTTP server sizes
/// request bodies from `Content-Length` and rejects chunked transfer encoding
/// with an "empty request body" error, so Moltra bodies are buffered and sent
/// with an explicit length. Every other engine streams request bodies directly
/// so large multimodal payloads (Radiance defaults to 512 MiB) do not buffer
/// in TokenFlow's heap.
async fn upstream_request_body(
    engine: LocalEngine,
    body: Body,
) -> Result<reqwest::Body, (StatusCode, String)> {
    if engine != LocalEngine::Moltra {
        return Ok(reqwest::Body::wrap_stream(body.into_data_stream()));
    }
    match axum::body::to_bytes(body, MAX_BUFFERED_REQUEST_BYTES).await {
        Ok(bytes) => Ok(reqwest::Body::from(bytes)),
        Err(_) => Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "Request body exceeds the {} MiB buffering limit for {} requests.",
                MAX_BUFFERED_REQUEST_BYTES / (1024 * 1024),
                engine.label()
            ),
        )),
    }
}

async fn proxy_handler(State(ctx): State<ProxyContext>, request: Request<Body>) -> Response {
    // Held for the request and its streamed response; the idle re-exec checks
    // this counter before replacing the process.
    let activity = ctx.state.proxy_activity.begin();
    let started = Instant::now();
    let method = request.method().clone();
    let endpoint = request.uri().path().to_string();
    let path_and_query = request
        .uri()
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/")
        .to_string();
    let request_id = new_request_id();

    // Magnitude claude-code hybrid proxy: capture whether the request carries
    // Magnitude's placeholder credential before the request is forwarded, so
    // the parser can distinguish local ICN responses from cloud pass-throughs.
    let local_request_hint = ctx.engine == LocalEngine::Magnitude
        && endpoint.trim_end_matches('/') == "/inference/anthropic/proxies/claude-code/v1/messages"
        && magnitude_carries_placeholder_credential(request.headers());

    let target = match build_target(&ctx.upstream_url, &path_and_query) {
        Ok(target) => target,
        Err(message) => return error_response(StatusCode::BAD_GATEWAY, message),
    };

    let headers = filtered_request_headers(request.headers(), ctx.engine);
    let (_, body) = request.into_parts();

    let upstream_body = match upstream_request_body(ctx.engine, body).await {
        Ok(body) => body,
        Err((status, message)) => return error_response(status, message),
    };

    let upstream_request = ctx
        .client
        .request(method, target)
        .headers(headers)
        .body(upstream_body);

    // A second clock for stream-derived estimates. `started` remains the
    // request-wide duration; this one anchors the first-content marker.
    let upstream_started = Instant::now();

    let upstream_response = match upstream_request.send().await {
        Ok(response) => response,
        Err(err) => {
            tracing::warn!(
                %err,
                engine = ctx.engine.as_str(),
                endpoint = %endpoint,
                "Local engine upstream request failed"
            );
            return error_response(
                StatusCode::BAD_GATEWAY,
                format!(
                    "{} is not reachable at {}. Is {} running?",
                    ctx.engine.label(),
                    ctx.upstream_url,
                    ctx.engine.label()
                ),
            );
        }
    };

    let status = upstream_response.status();
    let response_headers = filtered_response_headers(upstream_response.headers());
    let inspect = response_is_inspectable(ctx.engine, &endpoint);
    let inspector = StreamInspector::new(
        ctx.state,
        ctx.engine,
        request_id,
        endpoint,
        status.as_u16(),
        started,
        upstream_started,
        activity,
        inspect,
        local_request_hint,
    );

    let body_stream = upstream_response.bytes_stream();
    let inspected_stream = stream::unfold(
        (body_stream, inspector),
        |(mut stream, mut inspector)| async move {
            match stream.next().await {
                Some(Ok(bytes)) => {
                    inspector.push(&bytes);
                    Some((Ok::<_, std::io::Error>(bytes), (stream, inspector)))
                }
                Some(Err(err)) => {
                    inspector.abort(&err.to_string());
                    Some((Err(std::io::Error::other(err)), (stream, inspector)))
                }
                None => {
                    inspector.finish();
                    None
                }
            }
        },
    );

    let mut response = Response::new(Body::from_stream(inspected_stream));
    *response.status_mut() = status;
    *response.headers_mut() = response_headers;
    response
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParsedUsage {
    prompt_tokens: i64,
    completion_tokens: i64,
    cached_tokens: i64,
}

/// Pure, testable stream/JSON protocol parser that accumulates usage and
/// native/estimated timings across NDJSON/SSE chunks and produces a single
/// `OllamaLogInsert` on commit.
struct StreamParser {
    engine: LocalEngine,
    request_id: String,
    endpoint: String,
    status: u16,
    started: Instant,
    upstream_started: Instant,
    buffer: Vec<u8>,
    model: Option<String>,
    recorded: bool,
    first_content_at: Option<Instant>,
    last_content_at: Option<Instant>,
    content_chunks: u32,
    native_timings: Option<UpstreamTimings>,
    pending_usage: Option<ParsedUsage>,
    timings_usage_fallback: Option<ParsedUsage>,
    anthropic_start_input_tokens: Option<i64>,
    /// Request-level hint captured in `proxy_handler`: the request to
    /// Magnitude's claude-code hybrid proxy carried Magnitude's placeholder
    /// credential, so Magnitude will route it to a local model.
    local_request_hint: bool,
    /// Set when a Magnitude codex hybrid response shows a local marker
    /// (`*_icn_` response ids or a `magnitude-local/` model).
    saw_local_codex_id: bool,
    /// Magnitude Effect-RPC chat channel: the response is an NDJSON `/rpc`
    /// stream (the web UI's `WatchChat` subscription), parsed frame-by-frame
    /// instead of as a single OpenAI/Anthropic response.
    rpc_chat: bool,
    /// Assistant message ids already recorded from this stream (a `snapshot`
    /// frame replays every message, and reconnects replay again; the unique
    /// `request_id` backs cross-stream dedup).
    seen_message_ids: std::collections::HashSet<String>,
    /// Chat rows parsed from the current batch, returned by `push_batch` /
    /// `finish_batch` (one `/rpc` stream can complete many responses).
    pending: Vec<OllamaLogInsert>,
}

impl StreamParser {
    fn new(
        engine: LocalEngine,
        request_id: String,
        endpoint: String,
        status: u16,
        started: Instant,
        upstream_started: Instant,
    ) -> Self {
        let rpc_chat = engine == LocalEngine::Magnitude && endpoint.trim_end_matches('/') == "/rpc";
        Self {
            engine,
            request_id,
            endpoint,
            status,
            started,
            upstream_started,
            buffer: Vec::with_capacity(8 * 1024),
            model: None,
            recorded: false,
            first_content_at: None,
            last_content_at: None,
            content_chunks: 0,
            native_timings: None,
            pending_usage: None,
            timings_usage_fallback: None,
            anthropic_start_input_tokens: None,
            local_request_hint: false,
            saw_local_codex_id: false,
            rpc_chat,
            seen_message_ids: std::collections::HashSet::new(),
            pending: Vec::new(),
        }
    }

    fn with_local_hint(mut self, local_request_hint: bool) -> Self {
        self.local_request_hint = local_request_hint;
        self
    }

    fn push(&mut self, bytes: &[u8]) -> Option<OllamaLogInsert> {
        if self.recorded || self.status >= 400 {
            return None;
        }

        self.buffer.extend_from_slice(bytes);
        let committed = self.drain_complete_lines();
        if committed.is_some() {
            return committed;
        }

        if self.buffer.len() > MAX_INSPECT_BUFFER_BYTES {
            tracing::warn!(
                engine = self.engine.as_str(),
                endpoint = %self.endpoint,
                "response inspection buffer exceeded 16 MiB; skipping metrics for this request"
            );
            self.buffer.clear();
            self.recorded = true;
        }
        None
    }

    fn drain_complete_lines(&mut self) -> Option<OllamaLogInsert> {
        while let Some(position) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=position).collect();
            if let Some(insert) = self.inspect_line(&line) {
                self.buffer.clear();
                return Some(insert);
            }
            if self.recorded {
                self.buffer.clear();
                break;
            }
        }
        None
    }

    fn finish(&mut self) -> Option<OllamaLogInsert> {
        if self.recorded {
            return None;
        }
        if !self.buffer.is_empty() {
            let tail = std::mem::take(&mut self.buffer);
            if let Some(insert) = self.inspect_line(&tail) {
                return Some(insert);
            }
        }
        self.commit()
    }

    /// Batched push used by `StreamInspector`: ordinary engines commit at most
    /// one row per request, while Magnitude's `/rpc` chat channel can complete
    /// many responses on one stream.
    fn push_batch(&mut self, bytes: &[u8]) -> Vec<OllamaLogInsert> {
        if self.rpc_chat {
            if self.status >= 400 {
                return Vec::new();
            }
            self.buffer.extend_from_slice(bytes);
            if self.buffer.len() > MAX_INSPECT_BUFFER_BYTES {
                tracing::warn!(
                    engine = self.engine.as_str(),
                    endpoint = %self.endpoint,
                    "response inspection buffer exceeded 16 MiB; skipping metrics for this request"
                );
                self.buffer.clear();
                return Vec::new();
            }
            self.drain_complete_lines();
            return std::mem::take(&mut self.pending);
        }
        self.push(bytes).into_iter().collect()
    }

    /// Batched finish used by `StreamInspector` (flushes the unterminated tail
    /// line, then any rows parsed from it).
    fn finish_batch(&mut self) -> Vec<OllamaLogInsert> {
        if self.rpc_chat {
            if !self.buffer.is_empty() {
                let tail = std::mem::take(&mut self.buffer);
                self.inspect_line(&tail);
            }
            return std::mem::take(&mut self.pending);
        }
        self.finish().into_iter().collect()
    }

    fn abort(&mut self, error: &str) {
        if !self.recorded {
            tracing::warn!(
                engine = self.engine.as_str(),
                endpoint = %self.endpoint,
                %error,
                "stream ended before usage was reported"
            );
        }
        self.buffer.clear();
        self.recorded = true;
    }

    fn inspect_line(&mut self, raw: &[u8]) -> Option<OllamaLogInsert> {
        let Ok(line) = std::str::from_utf8(raw) else {
            return None;
        };

        let line = line.trim();
        if line.is_empty()
            || line.starts_with("event:")
            || line.starts_with("id:")
            || line.starts_with("retry:")
            || line.starts_with(':')
        {
            return None;
        }

        let line = line.strip_prefix("data:").unwrap_or(line).trim();
        if line.is_empty() {
            return None;
        }
        if line == "[DONE]" {
            return self.commit();
        }

        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            return None;
        };

        if self.rpc_chat {
            self.inspect_rpc_line(&value);
            return None;
        }

        let extracted_model = value
            .get("model")
            .and_then(|v| v.as_str())
            .or_else(|| {
                value
                    .get("message")
                    .and_then(|m| m.get("model"))
                    .and_then(|v| v.as_str())
            })
            .or_else(|| {
                value
                    .get("response")
                    .and_then(|r| r.get("model"))
                    .and_then(|v| v.as_str())
            });
        if let Some(model) = extracted_model {
            if !model.is_empty() {
                self.model = Some(model.to_string());
            }
        }

        // Magnitude codex hybrid proxy: local ICN responses carry `*_icn_`
        // response ids (or a `magnitude-local/` model); cloud OpenAI/ChatGPT
        // pass-throughs carry neither.
        if self.engine == LocalEngine::Magnitude
            && self.endpoint.trim_end_matches('/') == "/inference/v1/proxies/codex/responses"
        {
            let local_id = value
                .get("id")
                .into_iter()
                .chain(value.get("response").and_then(|r| r.get("id")))
                .filter_map(|v| v.as_str())
                .any(|id| {
                    ["resp_icn_", "msg_icn_", "rs_icn_", "cmp_icn_"]
                        .iter()
                        .any(|prefix| id.starts_with(prefix))
                });
            if local_id
                || self
                    .model
                    .as_deref()
                    .is_some_and(|model| model.starts_with("magnitude-local/"))
            {
                self.saw_local_codex_id = true;
            }
        }

        if !self.endpoint.starts_with("/api/") && has_stream_content(&value) {
            let now = Instant::now();
            if self.first_content_at.is_none() {
                self.first_content_at = Some(now);
            }
            self.last_content_at = Some(now);
            self.content_chunks += 1;
        }

        // Native Ollama timings.
        let prompt_ns = json_ns(&value, "prompt_eval_duration");
        let eval_ns = json_ns(&value, "eval_duration");
        if prompt_ns.is_some() || eval_ns.is_some() {
            self.native_timings = Some(UpstreamTimings {
                prompt_eval_ns: prompt_ns,
                eval_ns,
                source: TimingSource::Native,
            });
        }

        // vLLM optional per-request metrics (`--enable-per-request-metrics`).
        // Chat/completion responses carry `metrics` at the top level; Responses
        // events carry it under `response.metrics`.
        if self.engine == LocalEngine::Vllm {
            let metrics = value.get("metrics").filter(|m| m.is_object()).or_else(|| {
                value
                    .get("response")
                    .and_then(|r| r.get("metrics"))
                    .filter(|m| m.is_object())
            });
            if let Some(metrics) = metrics {
                let ttft_ns = json_ms_to_ns(metrics, "time_to_first_token_ms");
                let queue_ns = json_ms_to_ns(metrics, "queue_time_ms");
                let prefill_ns = ttft_ns
                    .map(|ttft| ttft.saturating_sub(queue_ns.unwrap_or(0)))
                    .filter(|ns| *ns > 0);
                let eval_ns = json_ms_to_ns(metrics, "generation_time_ms");
                if prefill_ns.is_some() || eval_ns.is_some() {
                    self.native_timings = Some(UpstreamTimings {
                        prompt_eval_ns: prefill_ns,
                        eval_ns,
                        source: TimingSource::Native,
                    });
                }
            }
        }

        // llama.cpp (llama-server / llama serve), Radiance, and Strata `timings`
        // object. Moltra nests the same `prompt_ms`/`predicted_ms` schema inside
        // `usage.timings`, so that location is read for native timings too.
        let top_timings = value.get("timings").filter(|t| t.is_object());
        let usage_timings = value
            .get("usage")
            .and_then(|u| u.get("timings"))
            .filter(|t| t.is_object());
        if let Some(timings) = top_timings.or(usage_timings) {
            let prompt_ms_ns = json_ms_to_ns(timings, "prompt_ms");
            let eval_ms_ns = json_ms_to_ns(timings, "predicted_ms");
            if prompt_ms_ns.is_some() || eval_ms_ns.is_some() {
                self.native_timings = Some(UpstreamTimings {
                    prompt_eval_ns: prompt_ms_ns,
                    eval_ns: eval_ms_ns,
                    source: TimingSource::Native,
                });
            }

            // Moltra's `usage.timings.prompt_n` counts only uncached prefill
            // tokens and it never sends `cache_n`, so fallback counts are only
            // valid for top-level `timings` objects.
            if top_timings.is_some() {
                let cache_n = timings
                    .get("cache_n")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0)
                    .max(0);
                let prompt_n = timings
                    .get("prompt_n")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0)
                    .max(0);
                let predicted_n = timings
                    .get("predicted_n")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0)
                    .max(0);
                if prompt_n + cache_n > 0 || predicted_n > 0 {
                    self.timings_usage_fallback = Some(ParsedUsage {
                        prompt_tokens: prompt_n + cache_n,
                        completion_tokens: predicted_n,
                        cached_tokens: cache_n,
                    });
                }
            }
        }

        // 1. Native Ollama `/api/generate` & `/api/chat` final object.
        if value.get("done").and_then(|v| v.as_bool()).unwrap_or(false) {
            let prompt = value
                .get("prompt_eval_count")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let completion = value
                .get("eval_count")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let cached = value
                .get("prompt_eval_cached_count")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            self.pending_usage = Some(ParsedUsage {
                prompt_tokens: prompt,
                completion_tokens: completion,
                cached_tokens: cached,
            });
            return self.commit();
        }

        // 2. llama.cpp native (`/completion`, `/completions`, `/infill`).
        // Never read `tokens_cached` (that is KV slot residency, not cache hits).
        if value.get("stop").and_then(|v| v.as_bool()).unwrap_or(false)
            && (value.get("tokens_evaluated").is_some() || value.get("tokens_predicted").is_some())
        {
            let prompt = value
                .get("tokens_evaluated")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let completion = value
                .get("tokens_predicted")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let cached = value
                .get("timings")
                .and_then(|t| t.get("cache_n"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            self.pending_usage = Some(ParsedUsage {
                prompt_tokens: prompt,
                completion_tokens: completion,
                cached_tokens: cached,
            });
            return self.commit();
        }

        // 3. Anthropic Messages (`/v1/messages`).
        let event_type = value.get("type").and_then(|v| v.as_str());
        if event_type == Some("message_start") {
            self.anthropic_start_input_tokens = value
                .get("message")
                .and_then(|m| m.get("usage"))
                .and_then(|u| u.get("input_tokens"))
                .and_then(|v| v.as_i64());
        } else if matches!(event_type, Some("message") | Some("message_delta")) {
            if let Some(u) = value.get("usage").filter(|u| u.is_object()) {
                let cache_read = u
                    .get("cache_read_input_tokens")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0)
                    .max(0);
                let cache_create = u
                    .get("cache_creation_input_tokens")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0)
                    .max(0);
                let prompt = match u.get("input_tokens").and_then(|v| v.as_i64()) {
                    Some(uncached) => uncached.max(0) + cache_read + cache_create,
                    None => self
                        .anthropic_start_input_tokens
                        .unwrap_or(0)
                        .max(cache_read),
                };
                let completion = u
                    .get("output_tokens")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0)
                    .max(0);
                self.pending_usage = Some(ParsedUsage {
                    prompt_tokens: prompt,
                    completion_tokens: completion,
                    cached_tokens: cache_read,
                });
            }
            if event_type == Some("message") {
                return self.commit();
            }
        } else if event_type == Some("message_stop") {
            return self.commit();
        }

        // 4. OpenAI Responses (`/v1/responses`, `/responses`).
        let responses_obj = if value.get("object").and_then(|v| v.as_str()) == Some("response") {
            Some(&value)
        } else if matches!(
            event_type,
            Some("response.completed") | Some("response.incomplete")
        ) {
            value.get("response")
        } else {
            None
        };
        if let Some(u) = responses_obj
            .and_then(|r| r.get("usage"))
            .filter(|u| u.is_object())
        {
            let prompt = u.get("input_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
            let completion = u.get("output_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
            let cached = u
                .get("input_tokens_details")
                .and_then(|d| d.get("cached_tokens"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            self.pending_usage = Some(ParsedUsage {
                prompt_tokens: prompt,
                completion_tokens: completion,
                cached_tokens: cached,
            });
            return self.commit();
        }

        // 5. OpenAI Chat / Completions / Embeddings / Rerank / Classify.
        if let Some(u) = value
            .get("usage")
            .filter(|u| u.get("prompt_tokens").is_some())
        {
            let prompt = u.get("prompt_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
            let completion = u
                .get("completion_tokens")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let cached = u
                .get("prompt_tokens_details")
                .and_then(|d| d.get("cached_tokens"))
                .and_then(|v| v.as_i64())
                .or_else(|| u.get("prompt_cache_hit_tokens").and_then(|v| v.as_i64()))
                .or_else(|| u.get("cached_tokens").and_then(|v| v.as_i64()))
                .unwrap_or(0)
                .max(0);
            // Moltra reports cache hits in `prompt_tokens_details.cached_tokens`,
            // but older builds omit it; `usage.prefill_tokens` is the uncached
            // count, so cached = prompt - prefill when both are present.
            let cached = if self.engine == LocalEngine::Moltra && cached == 0 {
                u.get("prefill_tokens")
                    .and_then(|v| v.as_i64())
                    .filter(|prefill| *prefill < prompt)
                    .map(|prefill| (prompt - prefill).max(0))
                    .unwrap_or(cached)
            } else {
                cached
            };
            if prompt > 0 || completion > 0 {
                self.pending_usage = Some(ParsedUsage {
                    prompt_tokens: prompt,
                    completion_tokens: completion,
                    cached_tokens: cached,
                });
            }
        }

        None
    }

    fn commit(&mut self) -> Option<OllamaLogInsert> {
        if self.recorded {
            return None;
        }

        // Magnitude hybrid routes proxy both local models and cloud APIs.
        // Only record requests that show a local marker so cloud pass-throughs
        // are never tagged `engine = "magnitude"`.
        if self.engine == LocalEngine::Magnitude {
            let endpoint = self.endpoint.trim_end_matches('/');
            if endpoint == "/inference/v1/proxies/codex/responses"
                && !self.saw_local_codex_id
                && self.native_timings.is_none()
            {
                return None;
            }
            if endpoint == "/inference/anthropic/proxies/claude-code/v1/messages"
                && !self.magnitude_claude_code_is_local()
            {
                return None;
            }
        }

        self.recorded = true;

        let mut u = self.pending_usage.or(self.timings_usage_fallback)?;
        if u.cached_tokens == 0 {
            if let Some(fallback) = self.timings_usage_fallback {
                if fallback.cached_tokens > 0 {
                    if u.prompt_tokens + fallback.cached_tokens == fallback.prompt_tokens {
                        u.prompt_tokens = fallback.prompt_tokens;
                    }
                    u.cached_tokens = fallback.cached_tokens;
                }
            }
        }
        let input_tokens = u.prompt_tokens.max(0);
        let output_tokens = u.completion_tokens.max(0);
        if input_tokens == 0 && output_tokens == 0 {
            return None;
        }

        let cached_input_tokens = u.cached_tokens.max(0).min(input_tokens);
        let model = short_model_name(self.model.as_deref().unwrap_or("unknown")).to_string();
        let created_at = chrono::Utc::now().timestamp();
        let duration_ms = self.started.elapsed().as_millis().min(i64::MAX as u128) as i64;

        let (prompt_ns, eval_ns, timing_source) = match self.native_timings {
            Some(native) => (native.prompt_eval_ns, native.eval_ns, Some(native.source)),
            None if !self.endpoint.starts_with("/api/") => estimate_timings(
                self.upstream_started,
                self.first_content_at,
                self.last_content_at,
                Instant::now(),
                self.content_chunks,
                input_tokens,
                output_tokens,
            ),
            None => (None, None, None),
        };

        Some(OllamaLogInsert {
            request_id: self.request_id.clone(),
            engine: self.engine.as_str().to_string(),
            model,
            endpoint: self.endpoint.clone(),
            prompt_tokens: input_tokens,
            completion_tokens: output_tokens,
            cached_prompt_tokens: cached_input_tokens,
            created_at,
            duration_ms: Some(duration_ms),
            prompt_eval_duration_ns: prompt_ns,
            eval_duration_ns: eval_ns,
            timing_source,
        })
    }

    /// Local-marker test for Magnitude's claude-code hybrid proxy: the request
    /// carried Magnitude's placeholder credential, the model is a local
    /// `anthropic-local/` alias or a non-`claude-` model, or native timings
    /// were observed. Cloud `api.anthropic.com` models always start with
    /// `claude-`, so an unknown model without other markers is not local.
    fn magnitude_claude_code_is_local(&self) -> bool {
        self.local_request_hint
            || self
                .model
                .as_deref()
                .is_some_and(|model| model.starts_with("anthropic-local/"))
            || self.native_timings.is_some()
            || self
                .model
                .as_deref()
                .is_some_and(|model| !model.starts_with("claude-"))
    }

    /// Parses one NDJSON line of Magnitude's Effect-RPC `/rpc` response stream.
    /// Stream messages are `{"_tag": "Chunk", "values": [...]}`; each value is
    /// an ACN subscription wire item whose `payload` is a `ChatUpdate` frame.
    /// Only assistant messages with a final `end.usage` are recorded; every
    /// other RPC call (chat lists, model management, keepalives) yields none.
    fn inspect_rpc_line(&mut self, value: &serde_json::Value) {
        if value.get("_tag").and_then(|tag| tag.as_str()) != Some("Chunk") {
            return;
        }
        let Some(values) = value.get("values").and_then(|values| values.as_array()) else {
            return;
        };
        for item in values {
            if item.get("_tag").and_then(|tag| tag.as_str()) != Some("payload") {
                continue;
            }
            let Some(payload) = item.get("payload") else {
                continue;
            };
            self.inspect_chat_update(payload);
        }
    }

    fn inspect_chat_update(&mut self, update: &serde_json::Value) {
        // `ChatUpdate` frames are encoded with a `type` discriminator on the
        // wire (`{"type":"snapshot",...}`; the schema's `tagged3` helper
        // uses `type`, as do chat message variants).
        match wire_tag(update) {
            Some("snapshot") => {
                if let Some(messages) = update.get("messages").and_then(|m| m.as_array()) {
                    for message in messages {
                        self.maybe_record_assistant(message);
                    }
                }
            }
            Some("changed") => {
                if let Some(entries) = update.get("messages").and_then(|m| m.as_array()) {
                    for entry in entries {
                        if let Some(message) = entry.get("message") {
                            self.maybe_record_assistant(message);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Records one completed assistant chat message. The row's `request_id`
    /// is derived from the message id (`magnitude-ui:<id>`) so snapshot
    /// replays, `changed` re-emissions, and reconnects deduplicate against
    /// the unique request-id index instead of creating duplicate rows.
    fn maybe_record_assistant(&mut self, message: &serde_json::Value) {
        if wire_tag(message) != Some("assistant") {
            return;
        }
        let Some(id) = message.get("id").and_then(|id| id.as_str()) else {
            return;
        };
        if self.seen_message_ids.contains(id) {
            return;
        }
        let Some(end) = message.get("end") else {
            return;
        };
        let Some(usage) = end.get("usage").filter(|usage| usage.is_object()) else {
            return;
        };
        let prompt = nonneg_int(usage, "promptTokens").unwrap_or(0);
        let completion = nonneg_int(usage, "completionTokens").unwrap_or(0);
        let cached = nonneg_int(usage, "cachedTokens").unwrap_or(0);
        if prompt == 0 && completion == 0 {
            return;
        }
        self.seen_message_ids.insert(id.to_string());

        let (prompt_ns, eval_ns) = match end.get("timings").filter(|t| t.is_object()) {
            Some(timings) => (
                json_ms_to_ns(timings, "promptMs"),
                json_ms_to_ns(timings, "predictedMs"),
            ),
            None => (None, None),
        };
        let timing_source = if prompt_ns.is_some() || eval_ns.is_some() {
            Some(TimingSource::Native)
        } else {
            None
        };
        let model = message
            .get("model")
            .and_then(|model| model.as_str())
            .unwrap_or("unknown");

        self.pending.push(OllamaLogInsert {
            request_id: format!("magnitude-ui:{id}"),
            engine: self.engine.as_str().to_string(),
            model: short_model_name(model).to_string(),
            endpoint: "/rpc".to_string(),
            prompt_tokens: prompt.max(0),
            completion_tokens: completion.max(0),
            cached_prompt_tokens: cached.max(0).min(prompt.max(0)),
            created_at: chrono::Utc::now().timestamp(),
            duration_ms: None,
            prompt_eval_duration_ns: prompt_ns,
            eval_duration_ns: eval_ns,
            timing_source,
        });
    }
}

/// Reads the tagged-union discriminator from a Magnitude ACN payload value.
/// `ChatUpdate` and chat message variants are serialized with `type`
/// (`{"type":"snapshot"}`, `{"type":"assistant"}`); `_tag` is accepted as a
/// fallback so an encoding change in either direction still parses.
fn wire_tag(value: &serde_json::Value) -> Option<&str> {
    value
        .get("type")
        .and_then(|tag| tag.as_str())
        .or_else(|| value.get("_tag").and_then(|tag| tag.as_str()))
}

/// Reads a non-negative integer field (Magnitude's `NonNegativeInt` schema
/// fields arrive as JSON numbers).
fn nonneg_int(value: &serde_json::Value, key: &str) -> Option<i64> {
    value.get(key).and_then(|value| {
        value
            .as_u64()
            .map(|n| n.min(i64::MAX as u64) as i64)
            .or_else(|| value.as_i64().filter(|n| *n >= 0))
    })
}

/// Response paths whose bytes may contain usage/timings. Everything else
/// (UI assets, telemetry, status, control, model listings) is streamed
/// through without inspection.
fn should_inspect_endpoint(path: &str) -> bool {
    let path = path.trim_end_matches('/');
    if path.starts_with("/api/") {
        return !matches!(
            path,
            // `/api/requests` is Strata's request-history control endpoint;
            // its JSON carries usage-like fields but is not inference output.
            "/api/health" | "/api/version" | "/api/tags" | "/api/ps" | "/api/requests"
        );
    }
    matches!(
        path,
        "/v1/chat/completions"
            | "/v1/completions"
            | "/v1/responses"
            | "/responses"
            | "/completion"
            | "/completions"
            | "/infill"
            | "/v1/messages"
            | "/v1/v1/messages"
            | "/v1/embeddings"
            | "/v1/embedding"
            | "/embeddings"
            | "/embedding"
            | "/v1/rerank"
            | "/v1/reranking"
            | "/rerank"
            | "/reranking"
            | "/v1/classify"
            | "/v1/images/generations"
            | "/images/generations"
            | "/v1/audio/speech"
            // Magnitude inference routes (mounted under `/inference`).
            | "/inference/v1/chat/completions"
            | "/inference/v1/completions"
            | "/inference/v1/responses"
            | "/inference/anthropic/v1/messages"
            // Magnitude Hermes local-only proxy routes.
            | "/inference/v1/proxies/hermes/chat/completions"
            | "/inference/v1/proxies/hermes/completions"
            | "/inference/v1/proxies/hermes/responses"
            // Magnitude hybrid proxy routes (local + cloud pass-through);
            // cloud responses are filtered out in `StreamParser::commit`.
            | "/inference/v1/proxies/codex/responses"
            | "/inference/anthropic/proxies/claude-code/v1/messages"
    )
}

/// Whether this engine/endpoint's response bytes may contain usage/timings:
/// inference paths for every engine, plus Magnitude's Effect-RPC `/rpc`
/// stream — the web UI's `WatchChat` subscription carries chat updates there
/// (`packages/acn/src/chat/*`), not under `/inference`.
fn response_is_inspectable(engine: LocalEngine, endpoint: &str) -> bool {
    should_inspect_endpoint(endpoint)
        || (engine == LocalEngine::Magnitude && endpoint.trim_end_matches('/') == "/rpc")
}

/// Heuristic mirror of Magnitude's `carriesPlaceholderCredential`
/// (`packages/acn/src/inference-gateway.ts`) for the claude-code hybrid proxy.
/// Magnitude routes a request locally when it carries its placeholder
/// credential — an env-driven constant TokenFlow cannot know — so TokenFlow
/// treats an empty `x-api-key` (Magnitude accepts a missing `authorization`
/// with an empty key) or any credential containing the `magnitude` marker as
/// evidence of a local request.
fn magnitude_carries_placeholder_credential(headers: &HeaderMap) -> bool {
    let credential = headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
        .or_else(|| {
            headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
        });
    let Some(credential) = credential else {
        return false;
    };
    if credential.is_empty() {
        return true;
    }
    credential.to_ascii_lowercase().contains("magnitude")
}

fn parser_for_response(
    engine: LocalEngine,
    request_id: String,
    endpoint: String,
    status: u16,
    started: Instant,
    upstream_started: Instant,
) -> Option<StreamParser> {
    response_is_inspectable(engine, &endpoint).then(|| {
        StreamParser::new(
            engine,
            request_id,
            endpoint,
            status,
            started,
            upstream_started,
        )
    })
}

/// Inspects NDJSON (native Ollama), SSE/JSON (OpenAI, Anthropic, OpenAI
/// Responses, llama-server), and Magnitude Effect-RPC `/rpc` chat streams
/// without altering the bytes delivered to the client.
struct StreamInspector {
    state: AppState,
    parser: Option<StreamParser>,
    /// Released when the response stream ends or the client disconnects.
    _activity: ProxyActivityGuard,
}

/// Upstream-reported inference durations in nanoseconds, tagged with their
/// source so native and estimated values are never blended.
#[derive(Debug, Clone, Copy)]
struct UpstreamTimings {
    prompt_eval_ns: Option<i64>,
    eval_ns: Option<i64>,
    source: TimingSource,
}

impl StreamInspector {
    #[allow(clippy::too_many_arguments)]
    fn new(
        state: AppState,
        engine: LocalEngine,
        request_id: String,
        endpoint: String,
        status: u16,
        started: Instant,
        upstream_started: Instant,
        activity: ProxyActivityGuard,
        inspect: bool,
        local_request_hint: bool,
    ) -> Self {
        Self {
            state,
            parser: inspect
                .then(|| {
                    parser_for_response(
                        engine,
                        request_id,
                        endpoint,
                        status,
                        started,
                        upstream_started,
                    )
                    .map(|parser| parser.with_local_hint(local_request_hint))
                })
                .flatten(),
            _activity: activity,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        if let Some(parser) = self.parser.as_mut() {
            for insert in parser.push_batch(bytes) {
                self.persist(insert);
            }
        }
    }

    /// Non-streaming JSON responses generally have no trailing newline, so the
    /// tail must be inspected when the upstream stream ends.
    fn finish(&mut self) {
        if let Some(parser) = self.parser.as_mut() {
            for insert in parser.finish_batch() {
                self.persist(insert);
            }
        }
    }

    fn abort(&mut self, error: &str) {
        if let Some(parser) = self.parser.as_mut() {
            parser.abort(error);
        }
    }

    fn persist(&self, insert: OllamaLogInsert) {
        let state = self.state.clone();
        // SQLite is blocking; keep it off the stream's async worker thread.
        tokio::task::spawn_blocking(move || {
            let cache_hit_rate = if insert.prompt_tokens > 0 {
                insert.cached_prompt_tokens as f64 / insert.prompt_tokens as f64
            } else {
                0.0
            };

            match state.db.insert_ollama_log(&insert) {
                Ok(true) => {
                    tracing::info!(
                        engine = %insert.engine,
                        model = %insert.model,
                        input_tokens = insert.prompt_tokens,
                        output_tokens = insert.completion_tokens,
                        cached_input_tokens = insert.cached_prompt_tokens,
                        cache_hit_rate,
                        endpoint = %insert.endpoint,
                        timing_source = insert.timing_source.map(|source| source.as_str()).unwrap_or("none"),
                        "recorded local AI usage"
                    );
                    // The snapshot service coalesces this with other dirty
                    // signals into a single rebuild; no direct DB read here.
                    state.snapshots.mark_dirty();
                }
                Ok(false) => {
                    tracing::debug!(endpoint = %insert.endpoint, "duplicate usage event ignored");
                }
                Err(err) => {
                    tracing::warn!(
                        %err,
                        endpoint = %insert.endpoint,
                        "could not persist local AI usage"
                    );
                }
            }
        });
    }
}

/// Reads a nanosecond duration from a JSON object. Accepts unsigned, signed,
/// and floating point values (some clients send floats) and rejects zero or
/// negative durations so they can never produce a rate.
fn json_ns(value: &serde_json::Value, key: &str) -> Option<i64> {
    value
        .get(key)
        .and_then(|value| {
            value
                .as_u64()
                .map(|n| n.min(i64::MAX as u64) as i64)
                .or_else(|| value.as_i64())
                .or_else(|| value.as_f64().map(|n| n.round() as i64))
        })
        .filter(|n| *n > 0)
}

/// Reads a millisecond duration from a JSON object and converts it to
/// nanoseconds. Rejects non-finite, zero, or negative durations.
fn json_ms_to_ns(value: &serde_json::Value, key: &str) -> Option<i64> {
    let ms = value
        .get(key)
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_i64().map(|n| n as f64))
                .or_else(|| v.as_u64().map(|n| n as f64))
        })
        .filter(|ms| ms.is_finite() && *ms > 0.0)?;
    let ns = (ms * 1_000_000.0).round();
    if ns.is_finite() && ns > 0.0 && ns <= i64::MAX as f64 {
        Some(ns as i64)
    } else {
        None
    }
}

/// Returns `true` when a stream chunk carries real content across OpenAI
/// Chat/Completions, Anthropic Messages, or OpenAI Responses APIs.
fn has_stream_content(value: &serde_json::Value) -> bool {
    if let Some(choices) = value.get("choices").and_then(|value| value.as_array()) {
        let openai_hit = choices.iter().any(|choice| {
            if let Some(delta) = choice.get("delta") {
                for key in ["content", "reasoning_content", "reasoning"] {
                    if delta
                        .get(key)
                        .and_then(|value| value.as_str())
                        .is_some_and(|text| !text.is_empty())
                    {
                        return true;
                    }
                }
                if delta
                    .get("tool_calls")
                    .and_then(|value| value.as_array())
                    .is_some_and(|calls| !calls.is_empty())
                {
                    return true;
                }
            }
            choice
                .get("text")
                .and_then(|value| value.as_str())
                .is_some_and(|text| !text.is_empty())
        });
        if openai_hit {
            return true;
        }
    }

    let event_type = value.get("type").and_then(|v| v.as_str());
    if event_type == Some("content_block_delta") {
        if let Some(delta) = value.get("delta") {
            for key in ["text", "thinking", "partial_json"] {
                if delta
                    .get(key)
                    .and_then(|v| v.as_str())
                    .is_some_and(|text| !text.is_empty())
                {
                    return true;
                }
            }
        }
    }

    matches!(
        event_type,
        Some("response.output_text.delta")
            | Some("response.reasoning_text.delta")
            | Some("response.function_call_arguments.delta")
    ) && value
        .get("delta")
        .and_then(|v| v.as_str())
        .is_some_and(|text| !text.is_empty())
}

/// Derives approximate `/v1` durations from stream timing. `ttft` (time to
/// first content) is a lower bound for prefill because it includes queue and
/// load time; the generation span is first-to-last content chunk and includes
/// network jitter. Both are stored as `estimated`, never blended with native
/// values.
///
/// Guards keep single-token responses from producing absurd rates: prefill
/// needs a TTFT of at least 5 ms, generation needs at least two content
/// chunks and a 5 ms span.
fn estimate_timings(
    upstream_started: Instant,
    first_content_at: Option<Instant>,
    last_content_at: Option<Instant>,
    record_at: Instant,
    content_chunks: u32,
    prompt_tokens: i64,
    completion_tokens: i64,
) -> (Option<i64>, Option<i64>, Option<TimingSource>) {
    let Some(first) = first_content_at else {
        return (None, None, None);
    };

    let ttft = first.saturating_duration_since(upstream_started);
    let span = last_content_at
        .and_then(|last| last.checked_duration_since(first))
        .unwrap_or_else(|| record_at.saturating_duration_since(first));

    let prompt_ns = (prompt_tokens > 0 && ttft >= Duration::from_millis(5))
        .then(|| ttft.as_nanos().min(i64::MAX as u128) as i64);

    // Require at least two content chunks and a 5 ms span so single-token
    // responses cannot produce absurd rates.
    let eval_ns =
        (completion_tokens > 0 && content_chunks >= 2 && span >= Duration::from_millis(5))
            .then(|| span.as_nanos().min(i64::MAX as u128) as i64);

    if prompt_ns.is_none() && eval_ns.is_none() {
        (None, None, None)
    } else {
        (prompt_ns, eval_ns, Some(TimingSource::Estimated))
    }
}

fn build_target(upstream_url: &str, path_and_query: &str) -> Result<reqwest::Url, String> {
    let target = format!("{}{}", upstream_url.trim_end_matches('/'), path_and_query);
    reqwest::Url::parse(&target).map_err(|err| format!("Invalid upstream URL: {err}"))
}

fn filtered_request_headers(headers: &HeaderMap, engine: LocalEngine) -> HeaderMap {
    let preserve_host = engine.preserve_client_host();
    headers
        .iter()
        .filter(|(name, _)| {
            !is_hop_by_hop(name)
                && !matches!(name.as_str(), "content-length" | "accept-encoding")
                && (preserve_host || name.as_str() != "host")
        })
        .fold(HeaderMap::new(), |mut out, (name, value)| {
            out.append((*name).clone(), (*value).clone());
            out
        })
}

fn filtered_response_headers(headers: &HeaderMap) -> HeaderMap {
    headers
        .iter()
        .filter(|(name, _)| !is_hop_by_hop(name) && name.as_str() != "content-length")
        .fold(HeaderMap::new(), |mut out, (name, value)| {
            out.append((*name).clone(), (*value).clone());
            out
        })
}

fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

/// Captured policy for the [`validate_host_and_origin`] middleware.
#[derive(Clone)]
struct HostOriginGuard {
    expose_lan: bool,
    allowed_origins: Vec<String>,
}

/// Rejects DNS-rebinding requests (unexpected `Host` headers) and browser
/// origins that are not on the cross-origin allowlist, before the request is
/// forwarded to the upstream engine. Requests without an `Origin` header
/// (curl, SDKs, native tools) are only subject to the `Host` check.
async fn validate_host_and_origin(
    State(guard): State<HostOriginGuard>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let host = request
        .headers()
        .get(HOST)
        .and_then(|value| value.to_str().ok());
    let Some(host) = host else {
        return error_response(StatusCode::FORBIDDEN, "Host header not allowed");
    };
    if !is_allowed_host(host, guard.expose_lan, &guard.allowed_origins) {
        return error_response(StatusCode::FORBIDDEN, "Host header not allowed");
    }

    // Early 403 for browser origins that are not on the allowlist. An empty
    // allowlist means "allow all origins", so the check is skipped entirely.
    if !guard.allowed_origins.is_empty() {
        if let Some(origin) = request.headers().get(ORIGIN) {
            if !is_allowed_origin(origin, &guard.allowed_origins) {
                return error_response(StatusCode::FORBIDDEN, "Origin not allowed");
            }
        }
    }

    next.run(request).await
}

/// Builds the CORS layer for the proxy.
///
/// - Empty allowlist (default): every origin is allowed and the proxy emits
///   `Access-Control-Allow-Origin: *`.
/// - Non-empty allowlist: only origins matching a configured pattern (plus
///   Tauri's internal origins) receive a matching `Access-Control-Allow-Origin`
///   header; the [`validate_host_and_origin`] middleware separately rejects
///   non-matching `Origin`s with 403 before they reach the upstream.
fn cors_layer(allowed_origins: Vec<String>) -> CorsLayer {
    if allowed_origins.is_empty() {
        return CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(Any)
            .allow_headers(Any);
    }
    CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(move |origin, _request_parts| {
            is_allowed_origin(origin, &allowed_origins)
        }))
        .allow_methods(Any)
        .allow_headers(Any)
}

/// Strict allowlist mode: Tauri's internal origins are always available, and
/// every other origin must match at least one configured pattern.
fn is_allowed_origin(origin: &HeaderValue, allowed_origins: &[String]) -> bool {
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let origin = origin.to_ascii_lowercase();

    if matches!(
        origin.as_str(),
        "tauri://localhost" | "http://tauri.localhost" | "https://tauri.localhost"
    ) {
        return true;
    }

    allowed_origins
        .iter()
        .any(|pattern| origin_matches_pattern(&origin, pattern))
}

/// Matches an origin against a configured pattern with `*` wildcards and no
/// regex (no ReDoS surface). Segments around each `*` must appear in order;
/// the segment before the first `*` anchors at the start of the origin and
/// the segment after the last `*` anchors at its end. Handles exact origins
/// (`app://my-client`), wildcard domains (`https://*.example.com`), and
/// wildcard ports (`http://localhost:*`) uniformly.
fn origin_matches_pattern(origin: &str, pattern: &str) -> bool {
    let origin = origin.to_ascii_lowercase();
    let pattern = pattern.to_ascii_lowercase();
    let segments: Vec<&str> = pattern.split('*').collect();
    let last_index = segments.len() - 1;

    let mut cursor = 0usize;
    for (index, segment) in segments.iter().enumerate() {
        if segment.is_empty() {
            continue;
        }
        let rest = &origin[cursor..];
        if index == last_index {
            return rest.ends_with(segment);
        }
        let position = if index == 0 {
            if !rest.starts_with(segment) {
                return false;
            }
            0
        } else {
            match rest.find(segment) {
                Some(position) => position,
                None => return false,
            }
        };
        cursor += position + segment.len();
    }
    true
}

/// DNS-rebinding guard: the request's `Host` header must name a host this
/// machine actually serves. Loopback and Docker-internal hosts always pass;
/// with LAN exposure enabled, RFC 1918/link-local/`.local` hosts and the
/// hostnames of configured cross-origin patterns also pass. Anything else
/// (e.g. `evil.com:11435` in a rebinding attack) is rejected with 403.
fn is_allowed_host(host_header: &str, expose_lan: bool, allowed_origins: &[String]) -> bool {
    let host = host_header_host(host_header);
    let host = host.to_ascii_lowercase();

    if matches!(
        host.as_str(),
        "localhost" | "127.0.0.1" | "::1" | "[::1]" | "host.docker.internal"
    ) || host.ends_with(".docker.internal")
    {
        return true;
    }

    if !expose_lan {
        return false;
    }

    is_private_host(&host)
        || allowed_origins
            .iter()
            .any(|pattern| host_from_origin(pattern).is_some_and(|origin_host| origin_host == host))
}

/// Extracts the hostname from a `Host` header, stripping the optional `:port`
/// and IPv6 brackets (`[::1]:11435` → `::1`).
fn host_header_host(host: &str) -> &str {
    if let Some(inner) = host
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .map(|(host, _)| host)
    {
        return inner;
    }
    host.split(':').next().unwrap_or(host)
}

/// Extracts the lowercase hostname from an origin pattern
/// (`https://mybox.tailnet.ts.net:8443` → `mybox.tailnet.ts.net`). Returns
/// `None` for patterns without a concrete host (no `://`, or wildcard hosts).
fn host_from_origin(origin: &str) -> Option<&str> {
    let rest = origin.split("://").nth(1)?;
    let host = if let Some(inner) = rest
        .strip_prefix('[')
        .and_then(|tail| tail.split_once(']'))
        .map(|(host, _)| host)
    {
        inner
    } else {
        rest.split(':').next().unwrap_or(rest)
    };
    if host.is_empty() || host.contains('*') {
        None
    } else {
        Some(host)
    }
}

/// Returns true for loopback, RFC 1918 private IPv4, link-local, and `.local`
/// mDNS hostnames.
fn is_private_host(host: &str) -> bool {
    if host == "localhost" || host == "127.0.0.1" || host == "::1" || host == "[::1]" {
        return true;
    }
    if host.ends_with(".local") {
        return true;
    }
    // RFC 1918 + link-local IPv4 ranges.
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        let octets = ip.octets();
        return octets[0] == 10
            || (octets[0] == 172 && (16..=31).contains(&octets[1]))
            || (octets[0] == 192 && octets[1] == 168)
            || (octets[0] == 169 && octets[1] == 254);
    }
    false
}

fn new_request_id() -> String {
    let sequence = REQUEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!(
        "{}-{}-{sequence}",
        chrono::Utc::now().timestamp_millis(),
        std::process::id()
    )
}

fn error_response(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::{
        cors_layer, estimate_timings, filtered_request_headers, has_stream_content,
        host_from_origin, host_header_host, is_allowed_host, is_allowed_origin, json_ns,
        origin_matches_pattern, parser_for_response, should_inspect_endpoint,
        validate_host_and_origin, HostOriginGuard, TimingSource,
    };
    use axum::{
        body::Body,
        http::{
            header::{HOST, ORIGIN},
            HeaderMap, HeaderValue, Request, StatusCode,
        },
        routing::any,
        Router,
    };
    use serde_json::json;
    use std::time::{Duration, Instant};
    use tower::ServiceExt;

    fn origin(value: &str) -> HeaderValue {
        HeaderValue::from_str(value).expect("valid origin")
    }

    /// Minimal router mirroring `build_router`'s layer stack without the
    /// engine-specific `ProxyContext` state.
    fn guard_router(expose_lan: bool, allowed_origins: Vec<String>) -> Router {
        Router::new()
            .fallback(any(|| async { StatusCode::OK }))
            .layer(cors_layer(allowed_origins.clone()))
            .layer(axum::middleware::from_fn_with_state(
                HostOriginGuard {
                    expose_lan,
                    allowed_origins,
                },
                validate_host_and_origin,
            ))
    }

    #[test]
    fn is_allowed_origin_strict_allowlist_matches_patterns_and_tauri() {
        let allowed = vec![
            "https://*.example.com".to_string(),
            "http://localhost:*".to_string(),
            "app://my-client".to_string(),
            "vscode-webview://*".to_string(),
        ];

        // Tauri internal origins are always allowed in allowlist mode.
        assert!(is_allowed_origin(&origin("tauri://localhost"), &allowed));
        assert!(is_allowed_origin(
            &origin("http://tauri.localhost"),
            &allowed
        ));
        assert!(is_allowed_origin(
            &origin("https://tauri.localhost"),
            &allowed
        ));

        // Exact, wildcard-domain, wildcard-port, and custom-scheme patterns.
        assert!(is_allowed_origin(
            &origin("http://localhost:5173"),
            &allowed
        ));
        assert!(is_allowed_origin(
            &origin("https://app.example.com"),
            &allowed
        ));
        assert!(is_allowed_origin(&origin("app://my-client"), &allowed));
        assert!(is_allowed_origin(
            &origin("vscode-webview://anything"),
            &allowed
        ));
        // Matching is case-insensitive.
        assert!(is_allowed_origin(&origin("TAURI://LOCALHOST"), &allowed));
        assert!(is_allowed_origin(&origin("APP://MY-CLIENT"), &allowed));

        // Origins that do not match any pattern are rejected.
        assert!(!is_allowed_origin(
            &origin("https://notexample.com"),
            &allowed
        ));
        assert!(!is_allowed_origin(
            &origin("https://example.com.evil.com"),
            &allowed
        ));
        assert!(!is_allowed_origin(&origin("http://localhost"), &allowed));
        assert!(!is_allowed_origin(&origin("app://other-client"), &allowed));
        assert!(!is_allowed_origin(&origin("not-a-url"), &allowed));
    }

    #[test]
    fn origin_matches_pattern_handles_wildcards_and_anchoring() {
        // Exact origins.
        assert!(origin_matches_pattern("app://my-client", "app://my-client"));
        assert!(!origin_matches_pattern("app://other", "app://my-client"));

        // Wildcard subdomains do not over-match.
        assert!(origin_matches_pattern(
            "https://a.example.com",
            "https://*.example.com"
        ));
        assert!(!origin_matches_pattern(
            "https://example.com",
            "https://*.example.com"
        ));
        assert!(!origin_matches_pattern(
            "https://notexample.com",
            "https://*.example.com"
        ));
        assert!(!origin_matches_pattern(
            "https://a.example.com.evil.net",
            "https://*.example.com"
        ));

        // Wildcard ports and wildcard sub-IPs.
        assert!(origin_matches_pattern(
            "http://localhost:5173",
            "http://localhost:*"
        ));
        assert!(!origin_matches_pattern(
            "http://localhost",
            "http://localhost:*"
        ));
        assert!(origin_matches_pattern(
            "http://192.168.1.55:3000",
            "http://192.168.1.*:3000"
        ));
        assert!(!origin_matches_pattern(
            "http://192.168.2.55:3000",
            "http://192.168.1.*:3000"
        ));

        // Custom schemes with trailing wildcards.
        assert!(origin_matches_pattern(
            "vscode-webview://abc",
            "vscode-webview://*"
        ));
        assert!(!origin_matches_pattern(
            "vscode-ext://abc",
            "vscode-webview://*"
        ));

        // Case-insensitive comparison.
        assert!(origin_matches_pattern(
            "HTTPS://APP.EXAMPLE.COM",
            "https://*.example.com"
        ));
    }

    #[test]
    fn is_allowed_host_enforces_loopback_docker_and_lan_policy() {
        // Loopback and Docker-internal hosts pass regardless of LAN exposure.
        for host in [
            "127.0.0.1:11435",
            "localhost:11435",
            "[::1]:11435",
            "host.docker.internal:11435",
            "foo.docker.internal:11435",
        ] {
            assert!(is_allowed_host(host, false, &[]), "{host}");
            assert!(is_allowed_host(host, true, &[]), "{host}");
        }

        // DNS-rebinding attackers are rejected even with LAN exposure on.
        assert!(!is_allowed_host("evil.com:11435", true, &[]));
        assert!(!is_allowed_host("evil.com:11435", false, &[]));

        // Private LAN hosts follow the expose_lan switch.
        assert!(!is_allowed_host("192.168.1.50:11435", false, &[]));
        assert!(is_allowed_host("192.168.1.50:11435", true, &[]));
        assert!(!is_allowed_host("mydesktop.local:11435", false, &[]));
        assert!(is_allowed_host("mydesktop.local:11435", true, &[]));

        // Allowlist hostnames work with LAN exposure on, without extra flags.
        let allowed = vec!["https://mybox.tailnet.ts.net".to_string()];
        assert!(is_allowed_host(
            "mybox.tailnet.ts.net:11435",
            true,
            &allowed
        ));
        assert!(!is_allowed_host(
            "mybox.tailnet.ts.net:11435",
            false,
            &allowed
        ));
        // Wildcard patterns contribute no concrete hostname.
        let wildcard = vec!["https://*.tailnet.ts.net".to_string()];
        assert!(!is_allowed_host(
            "mybox.tailnet.ts.net:11435",
            true,
            &wildcard
        ));
    }

    #[test]
    fn host_header_parsing_strips_port_and_brackets() {
        assert_eq!(host_header_host("127.0.0.1:11435"), "127.0.0.1");
        assert_eq!(host_header_host("localhost:11435"), "localhost");
        assert_eq!(host_header_host("[::1]:11435"), "::1");
        assert_eq!(host_header_host("[::1]"), "::1");
        assert_eq!(
            host_header_host("mybox.tailnet.ts.net"),
            "mybox.tailnet.ts.net"
        );

        assert_eq!(
            host_from_origin("https://mybox.tailnet.ts.net:8443"),
            Some("mybox.tailnet.ts.net")
        );
        assert_eq!(host_from_origin("app://my-client"), Some("my-client"));
        assert_eq!(host_from_origin("https://*.example.com"), None);
        assert_eq!(host_from_origin("not-a-url"), None);
    }

    #[tokio::test]
    async fn empty_allowlist_emits_wildcard_cors_header() {
        let app = guard_router(false, vec![]);
        let request = Request::builder()
            .method("GET")
            .uri("/v1/chat/completions")
            .header(HOST, "127.0.0.1:11435")
            .header(ORIGIN, "https://example.com")
            .body(Body::empty())
            .expect("request builds");
        let response = app.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("access-control-allow-origin"),
            Some(&HeaderValue::from_static("*"))
        );
    }

    #[tokio::test]
    async fn strict_allowlist_permits_listed_and_tauri_origins_only() {
        let allowed = vec![
            "http://localhost:*".to_string(),
            "app://my-client".to_string(),
        ];
        let app = guard_router(false, allowed);

        // Allowed origin: passes the guard and receives a matching CORS header.
        let request = Request::builder()
            .method("GET")
            .uri("/api/chat")
            .header(HOST, "127.0.0.1:11435")
            .header(ORIGIN, "http://localhost:5173")
            .body(Body::empty())
            .expect("request builds");
        let response = app.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("access-control-allow-origin"),
            Some(&HeaderValue::from_static("http://localhost:5173"))
        );

        // Tauri internal origin is allowed even though it is not listed.
        let request = Request::builder()
            .method("GET")
            .uri("/api/chat")
            .header(HOST, "127.0.0.1:11435")
            .header(ORIGIN, "tauri://localhost")
            .body(Body::empty())
            .expect("request builds");
        let response = app.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("access-control-allow-origin"),
            Some(&HeaderValue::from_static("tauri://localhost"))
        );

        // Disallowed origin: rejected with 403 before forwarding.
        let request = Request::builder()
            .method("GET")
            .uri("/api/chat")
            .header(HOST, "127.0.0.1:11435")
            .header(ORIGIN, "https://evil.example")
            .body(Body::empty())
            .expect("request builds");
        let response = app.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        // Native clients without an Origin header are unaffected.
        let request = Request::builder()
            .method("GET")
            .uri("/api/chat")
            .header(HOST, "127.0.0.1:11435")
            .body(Body::empty())
            .expect("request builds");
        let response = app.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn rebinding_host_header_is_rejected_with_403() {
        let app = guard_router(false, vec![]);
        let request = Request::builder()
            .method("GET")
            .uri("/__tokenflow/health")
            .header(HOST, "evil.com:11435")
            .body(Body::empty())
            .expect("request builds");
        let response = app.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        // A missing Host header is rejected too.
        let request = Request::builder()
            .method("GET")
            .uri("/__tokenflow/health")
            .body(Body::empty())
            .expect("request builds");
        let response = app.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[test]
    fn json_ns_reads_ints_floats_and_rejects_nonpositive() {
        assert_eq!(
            json_ns(&json!({"eval_duration": 1_500_000_000}), "eval_duration"),
            Some(1_500_000_000)
        );
        assert_eq!(
            json_ns(&json!({"eval_duration": 1500.4}), "eval_duration"),
            Some(1500)
        );
        assert_eq!(json_ns(&json!({"eval_duration": 0}), "eval_duration"), None);
        assert_eq!(
            json_ns(&json!({"eval_duration": -5}), "eval_duration"),
            None
        );
        assert_eq!(json_ns(&json!({"other": 100}), "eval_duration"), None);
    }

    #[test]
    fn has_stream_content_detects_all_content_shapes() {
        let parse = |raw: &str| serde_json::from_str::<serde_json::Value>(raw).expect("valid json");

        // delta.content
        assert!(has_stream_content(&parse(
            r#"{"choices": [{"delta": {"content": "hi"}}]}"#
        )));
        // delta.reasoning_content
        assert!(has_stream_content(&parse(
            r#"{"choices": [{"delta": {"reasoning_content": "think"}}]}"#
        )));
        // non-empty tool_calls
        assert!(has_stream_content(&parse(
            r#"{"choices": [{"delta": {"tool_calls": [{"id": "1"}]}}]}"#
        )));
        // choices[].text (legacy)
        assert!(has_stream_content(&parse(
            r#"{"choices": [{"text": "hello"}]}"#
        )));

        // Empty deltas and no choices are not content.
        assert!(!has_stream_content(&parse(
            r#"{"choices": [{"delta": {"content": ""}}]}"#
        )));
        assert!(!has_stream_content(&parse(
            r#"{"choices": [{"delta": {}}]}"#
        )));
        assert!(!has_stream_content(&parse(r#"{"choices": []}"#)));
        assert!(!has_stream_content(&parse(
            r#"{"usage": {"prompt_tokens": 5}}"#
        )));
        assert!(!has_stream_content(&parse(r#"{"done": true}"#)));
    }

    #[test]
    fn estimate_timings_requires_content_and_enforces_guards() {
        let started = Instant::now();

        // No content at all -> nothing estimated.
        assert_eq!(
            estimate_timings(started, None, None, Instant::now(), 0, 100, 50),
            (None, None, None)
        );

        let first = started + Duration::from_millis(20);
        let last = first + Duration::from_millis(30);

        // Content present: both prefill (ttft) and generation (span) derived.
        let (prompt_ns, eval_ns, source) =
            estimate_timings(started, Some(first), Some(last), Instant::now(), 5, 100, 50);
        assert_eq!(source, Some(TimingSource::Estimated));
        assert!(prompt_ns.is_some());
        assert!(eval_ns.is_some());

        // Single content chunk -> generation is suppressed, prefill still set.
        let (prompt_ns, eval_ns, source) =
            estimate_timings(started, Some(first), Some(last), Instant::now(), 1, 100, 50);
        assert_eq!(source, Some(TimingSource::Estimated));
        assert!(prompt_ns.is_some());
        assert_eq!(eval_ns, None);

        // Sub-5 ms span -> generation suppressed.
        let tight_last = first + Duration::from_millis(2);
        let (_, eval_ns, _) = estimate_timings(
            started,
            Some(first),
            Some(tight_last),
            Instant::now(),
            5,
            100,
            50,
        );
        assert_eq!(eval_ns, None);

        // Sub-5 ms TTFT -> prefill suppressed.
        let early_first = started + Duration::from_millis(1);
        let (prompt_ns, _, _) = estimate_timings(
            started,
            Some(early_first),
            Some(early_first + Duration::from_millis(40)),
            Instant::now(),
            5,
            100,
            50,
        );
        assert_eq!(prompt_ns, None);

        // No prompt tokens -> no prefill even with content.
        let (prompt_ns, _, _) =
            estimate_timings(started, Some(first), Some(last), Instant::now(), 5, 0, 50);
        assert_eq!(prompt_ns, None);

        // No completion tokens -> no generation.
        let (_, eval_ns, _) =
            estimate_timings(started, Some(first), Some(last), Instant::now(), 5, 100, 0);
        assert_eq!(eval_ns, None);
    }

    #[test]
    fn stream_parser_handles_ollama_ndjson() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Ollama,
            "req-oll".into(),
            "/api/chat".into(),
            200,
            now,
            now,
        );
        assert!(parser
            .push(br#"{"model":"llama3.2:latest","message":{"content":"hi"},"done":false}"#)
            .is_none());
        assert!(parser.push(b"\n").is_none());
        let insert = parser
            .push(
                br#"{"model":"llama3.2:latest","done":true,"prompt_eval_count":120,"prompt_eval_cached_count":40,"eval_count":30,"prompt_eval_duration":10000000,"eval_duration":20000000}"#,
            )
            .or_else(|| parser.finish())
            .expect("ollama insert");
        assert_eq!(insert.engine, "ollama");
        assert_eq!(insert.model, "llama3.2:latest");
        assert_eq!(insert.prompt_tokens, 120);
        assert_eq!(insert.cached_prompt_tokens, 40);
        assert_eq!(insert.completion_tokens, 30);
        assert_eq!(insert.prompt_eval_duration_ns, Some(10_000_000));
        assert_eq!(insert.eval_duration_ns, Some(20_000_000));
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
    }

    #[test]
    fn stream_parser_handles_radiance_oai_with_timings_fallback_without_include_usage() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Radiance,
            "req-rad-oai".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        let chunk1 = b"data: {\"model\":\"qwen3.8-27b-iq8r\",\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n";
        let chunk2 = b"data: {\"model\":\"qwen3.8-27b-iq8r\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"timings\":{\"cache_n\":108544,\"prompt_n\":16303,\"prompt_ms\":4008.935683,\"predicted_n\":1776,\"predicted_ms\":12486.941368}}\n\n";
        let done = b"data: [DONE]\n\n";

        assert!(parser.push(chunk1).is_none());
        assert!(parser.push(chunk2).is_none());
        let insert = parser.push(done).expect("radiance oai fallback insert");
        assert_eq!(insert.engine, "radiance");
        assert_eq!(insert.model, "qwen3.8-27b-iq8r");
        assert_eq!(insert.prompt_tokens, 108544 + 16303);
        assert_eq!(insert.cached_prompt_tokens, 108544);
        assert_eq!(insert.completion_tokens, 1776);
        assert_eq!(insert.prompt_eval_duration_ns, Some(4_008_935_683));
        assert_eq!(insert.eval_duration_ns, Some(12_486_941_368));
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
    }

    #[test]
    fn stream_parser_handles_radiance_oai_streaming_with_include_usage() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Radiance,
            "req-rad-oai-usage".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        let payload = concat!(
            "data: {\"model\":\"qwen3:8b\",\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
            "data: {\"model\":\"qwen3:8b\",\"choices\":[],\"usage\":{\"prompt_tokens\":500,\"completion_tokens\":50,\"prompt_tokens_details\":{\"cached_tokens\":300}},\"timings\":{\"prompt_ms\":10.5,\"predicted_ms\":20.25}}\n\n",
            "data: [DONE]\n\n"
        );
        let insert = parser.push(payload.as_bytes()).expect("oai usage insert");
        assert_eq!(insert.prompt_tokens, 500);
        assert_eq!(insert.cached_prompt_tokens, 300);
        assert_eq!(insert.completion_tokens, 50);
        assert_eq!(insert.prompt_eval_duration_ns, Some(10_500_000));
        assert_eq!(insert.eval_duration_ns, Some(20_250_000));
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
    }

    #[test]
    fn stream_parser_handles_llama_server_native_and_ignores_tokens_cached() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Radiance,
            "req-llama".into(),
            "/completion".into(),
            200,
            now,
            now,
        );
        let body = br#"{"model":"qwen3:8b","stop":true,"tokens_evaluated":256,"tokens_predicted":64,"tokens_cached":9999,"timings":{"cache_n":128,"prompt_ms":12.0,"predicted_ms":40.0}}"#;
        assert!(parser.push(body).is_none());
        let insert = parser.finish().expect("llama-server insert");
        assert_eq!(insert.engine, "radiance");
        assert_eq!(insert.prompt_tokens, 256);
        assert_eq!(insert.completion_tokens, 64);
        // Must use timings.cache_n (128), never tokens_cached (9999)!
        assert_eq!(insert.cached_prompt_tokens, 128);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
    }

    #[test]
    fn stream_parser_handles_llamacpp_oai_usage_and_timings() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::LlamaCpp,
            "req-cpp-oai".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        let chunk1 = b"data: {\"model\":\"gemma-3-4b-it-Q4_K_M\",\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n";
        let chunk2 = b"data: {\"model\":\"gemma-3-4b-it-Q4_K_M\",\"choices\":[],\"usage\":{\"prompt_tokens\":237,\"completion_tokens\":35,\"total_tokens\":272,\"prompt_tokens_details\":{\"cached_tokens\":236}},\"timings\":{\"cache_n\":236,\"prompt_n\":1,\"prompt_ms\":30.958,\"predicted_n\":35,\"predicted_ms\":661.064}}\n\n";
        let done = b"data: [DONE]\n\n";

        assert!(parser.push(chunk1).is_none());
        assert!(parser.push(chunk2).is_none());
        let insert = parser.push(done).expect("llamacpp oai insert");
        assert_eq!(insert.engine, "llamacpp");
        assert_eq!(insert.model, "gemma-3-4b-it-Q4_K_M");
        assert_eq!(insert.prompt_tokens, 237);
        assert_eq!(insert.completion_tokens, 35);
        assert_eq!(insert.cached_prompt_tokens, 236);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(30_958_000));
        assert_eq!(insert.eval_duration_ns, Some(661_064_000));
    }

    #[test]
    fn stream_parser_handles_llamacpp_native_completion_and_ignores_tokens_cached() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::LlamaCpp,
            "req-cpp-native".into(),
            "/completion".into(),
            200,
            now,
            now,
        );
        let body = br#"{"model":"local-gguf","stop":true,"tokens_evaluated":256,"tokens_predicted":64,"tokens_cached":128,"timings":{"cache_n":32,"prompt_n":224,"predicted_n":64,"prompt_ms":12.5,"predicted_ms":250.0}}"#;
        assert!(parser.push(body).is_none());
        let insert = parser.finish().expect("llamacpp native insert");
        assert_eq!(insert.engine, "llamacpp");
        assert_eq!(insert.model, "local-gguf");
        assert_eq!(insert.prompt_tokens, 256);
        assert_eq!(insert.completion_tokens, 64);
        // Must use timings.cache_n (32), never tokens_cached (128)!
        assert_eq!(insert.cached_prompt_tokens, 32);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(12_500_000));
        assert_eq!(insert.eval_duration_ns, Some(250_000_000));
    }

    #[test]
    fn stream_parser_handles_llamacpp_anthropic_messages() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::LlamaCpp,
            "req-cpp-anthropic".into(),
            "/v1/messages".into(),
            200,
            now,
            now,
        );
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"model\":\"local-gguf\",\"usage\":{\"input_tokens\":5}}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":12}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let insert = parser
            .push(sse.as_bytes())
            .expect("llamacpp anthropic insert");
        assert_eq!(insert.engine, "llamacpp");
        assert_eq!(insert.model, "local-gguf");
        assert_eq!(insert.prompt_tokens, 5);
        assert_eq!(insert.completion_tokens, 12);
    }

    #[test]
    fn stream_parser_handles_vllm_oai_streaming_usage_cache_and_metrics() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Vllm,
            "req-vllm-oai".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        let payload = concat!(
            "data: {\"model\":\"Qwen/Qwen3-0.6B\",\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n",
            "data: {\"model\":\"Qwen/Qwen3-0.6B\",\"choices\":[],\"usage\":{\"prompt_tokens\":1200,\"completion_tokens\":90,\"total_tokens\":1290,\"prompt_tokens_details\":{\"cached_tokens\":1024}},\"metrics\":{\"time_to_first_token_ms\":183.2,\"queue_time_ms\":4.2,\"generation_time_ms\":940.5,\"mean_itl_ms\":10.5,\"tokens_per_second\":95.7}}\n\n",
            "data: [DONE]\n\n"
        );
        let insert = parser.push(payload.as_bytes()).expect("vllm chat insert");
        assert_eq!(insert.engine, "vllm");
        assert_eq!(insert.model, "Qwen3-0.6B");
        assert_eq!(insert.prompt_tokens, 1200);
        assert_eq!(insert.completion_tokens, 90);
        assert_eq!(insert.cached_prompt_tokens, 1024);
        assert_eq!(insert.prompt_eval_duration_ns, Some(179_000_000));
        assert_eq!(insert.eval_duration_ns, Some(940_500_000));
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
    }

    #[test]
    fn stream_parser_handles_vllm_completion_usage_and_cached_tokens() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Vllm,
            "req-vllm-completion".into(),
            "/v1/completions".into(),
            200,
            now,
            now,
        );
        let body = br#"{"model":"Qwen/Qwen3-0.6B","choices":[{"text":"Hi","finish_reason":"stop"}],"usage":{"prompt_tokens":640,"completion_tokens":16,"total_tokens":656,"prompt_tokens_details":{"cached_tokens":512}}}"#;
        assert!(parser.push(body).is_none());
        let insert = parser.finish().expect("vllm completion insert");
        assert_eq!(insert.engine, "vllm");
        assert_eq!(insert.prompt_tokens, 640);
        assert_eq!(insert.completion_tokens, 16);
        assert_eq!(insert.cached_prompt_tokens, 512);
    }

    #[test]
    fn stream_parser_handles_vllm_responses_usage_cache_and_metrics() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Vllm,
            "req-vllm-responses".into(),
            "/v1/responses".into(),
            200,
            now,
            now,
        );
        let sse = concat!(
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"model\":\"Qwen/Qwen3-0.6B\",\"usage\":{\"input_tokens\":900,\"output_tokens\":40,\"total_tokens\":940,\"input_tokens_details\":{\"cached_tokens\":768,\"cache_write_tokens\":0}},\"metrics\":{\"time_to_first_token_ms\":120.0,\"queue_time_ms\":2.0,\"generation_time_ms\":400.0}}}\n\n"
        );
        let insert = parser.push(sse.as_bytes()).expect("vllm responses insert");
        assert_eq!(insert.engine, "vllm");
        assert_eq!(insert.prompt_tokens, 900);
        assert_eq!(insert.completion_tokens, 40);
        assert_eq!(insert.cached_prompt_tokens, 768);
        assert_eq!(insert.prompt_eval_duration_ns, Some(118_000_000));
        assert_eq!(insert.eval_duration_ns, Some(400_000_000));
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
    }

    #[test]
    fn stream_parser_vllm_without_include_usage_records_nothing() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Vllm,
            "req-vllm-no-usage".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        let payload = concat!(
            "data: {\"model\":\"Qwen/Qwen3-0.6B\",\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n",
            "data: {\"model\":\"Qwen/Qwen3-0.6B\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        assert!(parser.push(payload.as_bytes()).is_none());
        assert!(parser.finish().is_none());
    }

    #[test]
    fn stream_parser_handles_anthropic_messages_streaming_and_blocking() {
        let now = Instant::now();
        // Blocking
        let mut blocking = super::StreamParser::new(
            super::LocalEngine::Radiance,
            "req-ant-1".into(),
            "/v1/messages".into(),
            200,
            now,
            now,
        );
        let body = br#"{"type":"message","model":"claude-local","usage":{"input_tokens":100,"cache_read_input_tokens":400,"cache_creation_input_tokens":50,"output_tokens":80}}"#;
        assert!(blocking.push(body).is_none());
        let insert = blocking.finish().expect("anthropic blocking");
        assert_eq!(insert.model, "claude-local");
        assert_eq!(insert.prompt_tokens, 550);
        assert_eq!(insert.cached_prompt_tokens, 400);
        assert_eq!(insert.completion_tokens, 80);

        // Streaming
        let start = Instant::now() - Duration::from_millis(20);
        let mut streaming = super::StreamParser::new(
            super::LocalEngine::Radiance,
            "req-ant-2".into(),
            "/v1/messages".into(),
            200,
            start,
            start,
        );
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-local\",\"usage\":{\"input_tokens\":500}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"!\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":25,\"cache_read_input_tokens\":200}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let insert = streaming.push(sse.as_bytes()).expect("anthropic streaming");
        assert_eq!(insert.model, "claude-local");
        assert_eq!(insert.prompt_tokens, 500);
        assert_eq!(insert.cached_prompt_tokens, 200);
        assert_eq!(insert.completion_tokens, 25);
    }

    #[test]
    fn stream_parser_handles_openai_responses_streaming_and_blocking() {
        let now = Instant::now();
        let mut streaming = super::StreamParser::new(
            super::LocalEngine::Radiance,
            "req-resp-1".into(),
            "/v1/responses".into(),
            200,
            now,
            now,
        );
        let sse = concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"model\":\"gpt-local\"}}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hello\"}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"model\":\"gpt-local\",\"usage\":{\"input_tokens\":300,\"output_tokens\":45,\"input_tokens_details\":{\"cached_tokens\":150}}}}\n\n"
        );
        let insert = streaming.push(sse.as_bytes()).expect("responses streaming");
        assert_eq!(insert.engine, "radiance");
        assert_eq!(insert.model, "gpt-local");
        assert_eq!(insert.prompt_tokens, 300);
        assert_eq!(insert.cached_prompt_tokens, 150);
        assert_eq!(insert.completion_tokens, 45);
    }

    #[test]
    fn stream_parser_reconciles_oai_usage_without_prompt_tokens_details_with_timings_cache_n() {
        let now = Instant::now();

        // Case A: `usage.prompt_tokens` is uncached `prompt_n` while `timings.cache_n` has cached tokens.
        let mut p1 = super::StreamParser::new(
            super::LocalEngine::Radiance,
            "req-oai-cache-a".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        let body_a = br#"{"model":"qwen3.8-27b-iq8r","choices":[{"message":{"content":"ok"}}],"usage":{"prompt_tokens":16303,"completion_tokens":1776,"total_tokens":18079},"timings":{"cache_n":108544,"prompt_n":16303,"prompt_ms":4008.9,"predicted_n":1776,"predicted_ms":12486.9}}"#;
        assert!(p1.push(body_a).is_none());
        let ins_a = p1.finish().expect("case A insert");
        assert_eq!(ins_a.prompt_tokens, 108544 + 16303);
        assert_eq!(ins_a.cached_prompt_tokens, 108544);
        assert_eq!(ins_a.completion_tokens, 1776);

        // Case B: `usage.prompt_tokens` already includes `cache_n`, but `prompt_tokens_details` is omitted.
        let mut p2 = super::StreamParser::new(
            super::LocalEngine::Radiance,
            "req-oai-cache-b".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        let body_b = br#"{"model":"qwen3.8-27b-iq8r","choices":[{"message":{"content":"ok"}}],"usage":{"prompt_tokens":124847,"completion_tokens":1776,"total_tokens":126623},"timings":{"cache_n":108544,"prompt_n":16303,"prompt_ms":4008.9,"predicted_n":1776,"predicted_ms":12486.9}}"#;
        assert!(p2.push(body_b).is_none());
        let ins_b = p2.finish().expect("case B insert");
        assert_eq!(ins_b.prompt_tokens, 124847);
        assert_eq!(ins_b.cached_prompt_tokens, 108544);
        assert_eq!(ins_b.completion_tokens, 1776);

        // Case C: `usage.prompt_cache_hit_tokens` fallback (DeepSeek/vLLM-style).
        let mut p3 = super::StreamParser::new(
            super::LocalEngine::Ollama,
            "req-oai-cache-c".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        let body_c = br#"{"model":"deepseek-r1:8b","choices":[{"message":{"content":"ok"}}],"usage":{"prompt_tokens":1000,"completion_tokens":50,"prompt_cache_hit_tokens":600}}"#;
        assert!(p3.push(body_c).is_none());
        let ins_c = p3.finish().expect("case C insert");
        assert_eq!(ins_c.prompt_tokens, 1000);
        assert_eq!(ins_c.cached_prompt_tokens, 600);
        assert_eq!(ins_c.completion_tokens, 50);
    }

    #[test]
    fn stream_parser_handles_strata_openai_chat_stream_usage_and_timings() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Strata,
            "req-strata-oai-stream".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        // Strata splits usage into a final `choices: []` chunk before [DONE];
        // the SSE keep-alive comment must be skipped without breaking parsing.
        let payload = concat!(
            ": keep-alive\n\n",
            "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"qwen3.8-flash-next\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"qwen3.8-flash-next\",\"choices\":[],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":12,\"total_tokens\":112,\"prompt_tokens_details\":{\"cached_tokens\":40}},\"timings\":{\"cache_n\":40,\"prompt_n\":60,\"prompt_ms\":120.5,\"predicted_n\":12,\"predicted_ms\":300.0}}\n\n",
            "data: [DONE]\n\n"
        );
        let insert = parser
            .push(payload.as_bytes())
            .expect("strata oai stream insert");
        assert_eq!(insert.engine, "strata");
        assert_eq!(insert.model, "qwen3.8-flash-next");
        assert_eq!(insert.endpoint, "/v1/chat/completions");
        assert_eq!(insert.prompt_tokens, 100);
        assert_eq!(insert.completion_tokens, 12);
        assert_eq!(insert.cached_prompt_tokens, 40);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(120_500_000));
        assert_eq!(insert.eval_duration_ns, Some(300_000_000));
    }

    #[test]
    fn stream_parser_handles_strata_openai_stream_timings_without_include_usage() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Strata,
            "req-strata-oai-fallback".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        // No `stream_options.include_usage`: the final chunk carries only
        // `timings`, so `timings_usage_fallback` must supply the counts.
        let payload = concat!(
            "data: {\"model\":\"qwen3.8-flash-next\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"}}]}\n\n",
            "data: {\"model\":\"qwen3.8-flash-next\",\"choices\":[],\"timings\":{\"cache_n\":40,\"prompt_n\":60,\"prompt_ms\":120.5,\"predicted_n\":12,\"predicted_ms\":300.0}}\n\n",
            "data: [DONE]\n\n"
        );
        let insert = parser
            .push(payload.as_bytes())
            .expect("strata fallback insert");
        assert_eq!(insert.engine, "strata");
        assert_eq!(insert.prompt_tokens, 100);
        assert_eq!(insert.completion_tokens, 12);
        assert_eq!(insert.cached_prompt_tokens, 40);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(120_500_000));
        assert_eq!(insert.eval_duration_ns, Some(300_000_000));
    }

    #[test]
    fn stream_parser_handles_strata_openai_chat_non_stream() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Strata,
            "req-strata-oai-block".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        // Strata attaches top-level `timings` to the non-stream reply too.
        let body = br#"{"id":"chatcmpl-1","object":"chat.completion","created":1,"model":"qwen3.8-flash-next","choices":[{"index":0,"message":{"role":"assistant","content":"Hi"},"finish_reason":"stop"}],"usage":{"prompt_tokens":100,"completion_tokens":12,"total_tokens":112,"prompt_tokens_details":{"cached_tokens":40}},"timings":{"cache_n":40,"prompt_n":60,"prompt_ms":120.5,"predicted_n":12,"predicted_ms":300.0}}"#;
        assert!(parser.push(body).is_none());
        let insert = parser.finish().expect("strata non-stream insert");
        assert_eq!(insert.engine, "strata");
        assert_eq!(insert.model, "qwen3.8-flash-next");
        assert_eq!(insert.prompt_tokens, 100);
        assert_eq!(insert.completion_tokens, 12);
        assert_eq!(insert.cached_prompt_tokens, 40);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(120_500_000));
        assert_eq!(insert.eval_duration_ns, Some(300_000_000));
    }

    #[test]
    fn stream_parser_handles_moltra_non_stream_with_cache_and_timings() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Moltra,
            "req-moltra-block".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        // Moltra nests timings inside `usage`; `prompt_n` counts only the
        // uncached prefill tokens and `cache_n` is absent, so the counts must
        // come from `usage` itself while timings come from `usage.timings`.
        let body = br#"{"id":"chatcmpl-1","object":"chat.completion","created":1,"model":"SmolLM2-135M-Instruct-Q8_0.gguf","choices":[{"index":0,"message":{"role":"assistant","content":"Hi"},"finish_reason":"stop"}],"usage":{"prompt_tokens":100,"completion_tokens":12,"total_tokens":112,"prompt_tokens_details":{"cached_tokens":40},"kv_used":100,"kv_cap":8192,"resume":"warm","prefill_tokens":60,"timings":{"prompt_n":60,"prompt_ms":120.5,"prompt_per_token_ms":2.008,"prompt_per_second":497.9,"predicted_n":12,"predicted_ms":300.0,"predicted_per_token_ms":25.0,"predicted_per_second":40.0}}}"#;
        assert!(parser.push(body).is_none());
        let insert = parser.finish().expect("moltra non-stream insert");
        assert_eq!(insert.engine, "moltra");
        assert_eq!(insert.model, "SmolLM2-135M-Instruct-Q8_0.gguf");
        assert_eq!(insert.prompt_tokens, 100);
        assert_eq!(insert.completion_tokens, 12);
        assert_eq!(insert.cached_prompt_tokens, 40);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(120_500_000));
        assert_eq!(insert.eval_duration_ns, Some(300_000_000));
    }

    #[test]
    fn stream_parser_handles_moltra_stream_with_include_usage() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Moltra,
            "req-moltra-stream".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        // Live probe shape: content chunks, then a terminal `choices: []` chunk
        // carrying `usage` with nested `timings` (values from the :4563 probe).
        let payload = concat!(
            "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"SmolLM2-135M-Instruct-Q8_0.gguf\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"SmolLM2-135M-Instruct-Q8_0.gguf\",\"choices\":[],\"usage\":{\"prompt_tokens\":16,\"completion_tokens\":16,\"total_tokens\":32,\"prompt_tokens_details\":{\"cached_tokens\":0},\"kv_used\":16,\"kv_cap\":8192,\"resume\":\"cold\",\"prefill_tokens\":16,\"timings\":{\"prompt_n\":16,\"prompt_ms\":277.361,\"prompt_per_token_ms\":17.335,\"prompt_per_second\":57.686,\"predicted_n\":16,\"predicted_ms\":425.737,\"predicted_per_token_ms\":26.609,\"predicted_per_second\":37.582}}}\n\n",
            "data: [DONE]\n\n"
        );
        let insert = parser
            .push(payload.as_bytes())
            .expect("moltra stream insert");
        assert_eq!(insert.engine, "moltra");
        assert_eq!(insert.model, "SmolLM2-135M-Instruct-Q8_0.gguf");
        assert_eq!(insert.prompt_tokens, 16);
        assert_eq!(insert.completion_tokens, 16);
        assert_eq!(insert.cached_prompt_tokens, 0);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(277_361_000));
        assert_eq!(insert.eval_duration_ns, Some(425_737_000));
    }

    #[test]
    fn stream_parser_moltra_without_include_usage_records_nothing() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Moltra,
            "req-moltra-no-usage".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        // Without `--stream-include-usage` (or `stream_options.include_usage`)
        // Moltra sends no terminal usage chunk, so nothing is recorded.
        let payload = concat!(
            "data: {\"model\":\"SmolLM2-135M-Instruct-Q8_0.gguf\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"}}]}\n\n",
            "data: {\"model\":\"SmolLM2-135M-Instruct-Q8_0.gguf\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        assert!(parser.push(payload.as_bytes()).is_none());
        assert!(parser.finish().is_none());
    }

    #[test]
    fn stream_parser_moltra_derives_cached_tokens_from_prefill_tokens_fallback() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Moltra,
            "req-moltra-prefill-fallback".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        // Cache-hit shape without `prompt_tokens_details`: derive
        // cached = prompt - prefill when prefill < prompt.
        let body = br#"{"model":"SmolLM2-135M-Instruct-Q8_0.gguf","choices":[{"message":{"content":"Hi"}}],"usage":{"prompt_tokens":100,"completion_tokens":12,"total_tokens":112,"resume":"warm","prefill_tokens":60,"timings":{"prompt_n":60,"prompt_ms":120.5,"predicted_n":12,"predicted_ms":300.0}}}"#;
        assert!(parser.push(body).is_none());
        let insert = parser.finish().expect("moltra prefill fallback insert");
        assert_eq!(insert.prompt_tokens, 100);
        assert_eq!(insert.completion_tokens, 12);
        assert_eq!(insert.cached_prompt_tokens, 40);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(120_500_000));
        assert_eq!(insert.eval_duration_ns, Some(300_000_000));
    }

    #[test]
    fn stream_parser_handles_strata_openai_completions_non_stream() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Strata,
            "req-strata-cmpl".into(),
            "/v1/completions".into(),
            200,
            now,
            now,
        );
        let body = br#"{"id":"cmpl-1","object":"text_completion","model":"qwen3.8-flash-next","choices":[{"text":"Hi","index":0,"finish_reason":"stop"}],"usage":{"prompt_tokens":80,"completion_tokens":5,"total_tokens":85,"prompt_tokens_details":{"cached_tokens":20}},"timings":{"cache_n":20,"prompt_n":60,"prompt_ms":50.0,"predicted_n":5,"predicted_ms":75.0}}"#;
        assert!(parser.push(body).is_none());
        let insert = parser.finish().expect("strata completions insert");
        assert_eq!(insert.engine, "strata");
        assert_eq!(insert.prompt_tokens, 80);
        assert_eq!(insert.completion_tokens, 5);
        assert_eq!(insert.cached_prompt_tokens, 20);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(50_000_000));
        assert_eq!(insert.eval_duration_ns, Some(75_000_000));
    }

    #[test]
    fn stream_parser_handles_strata_responses_stream_and_blocking() {
        let now = Instant::now();
        let mut streaming = super::StreamParser::new(
            super::LocalEngine::Strata,
            "req-strata-resp-stream".into(),
            "/v1/responses".into(),
            200,
            now,
            now,
        );
        // Strata puts `timings` at the top level of the final event.
        let sse = concat!(
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"model\":\"qwen3.8-flash-next\",\"status\":\"completed\",\"usage\":{\"input_tokens\":90,\"output_tokens\":10,\"total_tokens\":100,\"input_tokens_details\":{\"cached_tokens\":30}}},\"timings\":{\"cache_n\":30,\"prompt_n\":60,\"prompt_ms\":100.0,\"predicted_n\":10,\"predicted_ms\":200.0}}\n\n"
        );
        let insert = streaming
            .push(sse.as_bytes())
            .expect("strata responses stream");
        assert_eq!(insert.engine, "strata");
        assert_eq!(insert.model, "qwen3.8-flash-next");
        assert_eq!(insert.prompt_tokens, 90);
        assert_eq!(insert.completion_tokens, 10);
        assert_eq!(insert.cached_prompt_tokens, 30);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(100_000_000));
        assert_eq!(insert.eval_duration_ns, Some(200_000_000));

        // Non-stream: `collect()` merges top-level `timings` into the reply.
        let mut blocking = super::StreamParser::new(
            super::LocalEngine::Strata,
            "req-strata-resp-block".into(),
            "/v1/responses".into(),
            200,
            now,
            now,
        );
        let body = br#"{"id":"resp_1","object":"response","model":"qwen3.8-flash-next","status":"completed","usage":{"input_tokens":90,"output_tokens":10,"total_tokens":100,"input_tokens_details":{"cached_tokens":30}},"timings":{"cache_n":30,"prompt_n":60,"prompt_ms":100.0,"predicted_n":10,"predicted_ms":200.0}}"#;
        assert!(blocking.push(body).is_none());
        let insert = blocking.finish().expect("strata responses blocking");
        assert_eq!(insert.engine, "strata");
        assert_eq!(insert.model, "qwen3.8-flash-next");
        assert_eq!(insert.prompt_tokens, 90);
        assert_eq!(insert.completion_tokens, 10);
        assert_eq!(insert.cached_prompt_tokens, 30);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(100_000_000));
        assert_eq!(insert.eval_duration_ns, Some(200_000_000));
    }

    #[test]
    fn stream_parser_handles_strata_anthropic_messages_stream_and_blocking() {
        let now = Instant::now();
        let mut streaming = super::StreamParser::new(
            super::LocalEngine::Strata,
            "req-strata-msg-stream".into(),
            "/v1/messages".into(),
            200,
            now,
            now,
        );
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"qwen3.8-flash-next\",\"usage\":{\"input_tokens\":500,\"output_tokens\":0}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":1,\"cache_creation_input_tokens\":99,\"cache_read_input_tokens\":400,\"output_tokens\":15}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let insert = streaming
            .push(sse.as_bytes())
            .expect("strata anthropic stream");
        assert_eq!(insert.engine, "strata");
        assert_eq!(insert.endpoint, "/v1/messages");
        // Full prompt = input_tokens(1) + cache_creation(99) + cache_read(400).
        assert_eq!(insert.prompt_tokens, 500);
        assert_eq!(insert.completion_tokens, 15);
        assert_eq!(insert.cached_prompt_tokens, 400);
        // Strata Anthropic responses carry no `timings`; never Native.
        assert_ne!(insert.timing_source, Some(TimingSource::Native));

        // Alias endpoint `/v1/v1/messages` must record verbatim.
        let mut blocking = super::StreamParser::new(
            super::LocalEngine::Strata,
            "req-strata-msg-block".into(),
            "/v1/v1/messages".into(),
            200,
            now,
            now,
        );
        let body = br#"{"id":"msg_1","type":"message","role":"assistant","model":"qwen3.8-flash-next","content":[{"type":"text","text":"Hi"}],"usage":{"input_tokens":1,"cache_creation_input_tokens":99,"cache_read_input_tokens":400,"output_tokens":20}}"#;
        assert!(blocking.push(body).is_none());
        let insert = blocking.finish().expect("strata anthropic blocking");
        assert_eq!(insert.engine, "strata");
        assert_eq!(insert.endpoint, "/v1/v1/messages");
        assert_eq!(insert.prompt_tokens, 500);
        assert_eq!(insert.completion_tokens, 20);
        assert_eq!(insert.cached_prompt_tokens, 400);
    }

    #[test]
    fn stream_parser_handles_magnitude_openai_chat_stream_and_timings() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-oai-stream".into(),
            "/inference/v1/chat/completions".into(),
            200,
            now,
            now,
        );
        // Magnitude splits usage into a final `choices: []` chunk before
        // [DONE], with top-level `timings` in llama.cpp names.
        let payload = concat!(
            ": keep-alive\n\n",
            "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"qwen3-30b-a3b\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"qwen3-30b-a3b\",\"choices\":[],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":12,\"total_tokens\":112,\"prompt_tokens_details\":{\"cached_tokens\":40}},\"timings\":{\"cache_n\":40,\"prompt_n\":60,\"prompt_ms\":120.5,\"predicted_n\":12,\"predicted_ms\":300.0}}\n\n",
            "data: [DONE]\n\n"
        );
        let insert = parser
            .push(payload.as_bytes())
            .expect("magnitude oai stream insert");
        assert_eq!(insert.engine, "magnitude");
        assert_eq!(insert.model, "qwen3-30b-a3b");
        assert_eq!(insert.endpoint, "/inference/v1/chat/completions");
        assert_eq!(insert.prompt_tokens, 100);
        assert_eq!(insert.completion_tokens, 12);
        assert_eq!(insert.cached_prompt_tokens, 40);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(120_500_000));
        assert_eq!(insert.eval_duration_ns, Some(300_000_000));
    }

    #[test]
    fn stream_parser_handles_magnitude_responses_stream_and_blocking() {
        let now = Instant::now();
        let mut streaming = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-resp-stream".into(),
            "/inference/v1/responses".into(),
            200,
            now,
            now,
        );
        // Magnitude puts `timings` at the top level of the final event.
        let sse = concat!(
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_icn_1\",\"object\":\"response\",\"model\":\"qwen3-30b-a3b\",\"status\":\"completed\",\"usage\":{\"input_tokens\":90,\"output_tokens\":10,\"total_tokens\":100,\"input_tokens_details\":{\"cached_tokens\":30}}},\"timings\":{\"cache_n\":30,\"prompt_n\":60,\"prompt_ms\":100.0,\"predicted_n\":10,\"predicted_ms\":200.0}}\n\n"
        );
        let insert = streaming
            .push(sse.as_bytes())
            .expect("magnitude responses stream");
        assert_eq!(insert.engine, "magnitude");
        assert_eq!(insert.model, "qwen3-30b-a3b");
        assert_eq!(insert.prompt_tokens, 90);
        assert_eq!(insert.completion_tokens, 10);
        assert_eq!(insert.cached_prompt_tokens, 30);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
        assert_eq!(insert.prompt_eval_duration_ns, Some(100_000_000));
        assert_eq!(insert.eval_duration_ns, Some(200_000_000));

        // Non-stream reply carries top-level `timings` too.
        let mut blocking = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-resp-block".into(),
            "/inference/v1/responses".into(),
            200,
            now,
            now,
        );
        let body = br#"{"id":"resp_icn_2","object":"response","model":"qwen3-30b-a3b","status":"completed","usage":{"input_tokens":90,"output_tokens":10,"total_tokens":100,"input_tokens_details":{"cached_tokens":30}},"timings":{"cache_n":30,"prompt_n":60,"prompt_ms":100.0,"predicted_n":10,"predicted_ms":200.0}}"#;
        assert!(blocking.push(body).is_none());
        let insert = blocking.finish().expect("magnitude responses blocking");
        assert_eq!(insert.engine, "magnitude");
        assert_eq!(insert.prompt_tokens, 90);
        assert_eq!(insert.completion_tokens, 10);
        assert_eq!(insert.cached_prompt_tokens, 30);
        assert_eq!(insert.timing_source, Some(TimingSource::Native));
    }

    #[test]
    fn stream_parser_handles_magnitude_anthropic_messages_stream_and_blocking() {
        let now = Instant::now();
        let mut streaming = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-msg-stream".into(),
            "/inference/anthropic/v1/messages".into(),
            200,
            now,
            now,
        );
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_icn_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"qwen3-30b-a3b\",\"usage\":{\"input_tokens\":500,\"output_tokens\":0}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":1,\"cache_creation_input_tokens\":99,\"cache_read_input_tokens\":400,\"output_tokens\":15}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let insert = streaming
            .push(sse.as_bytes())
            .expect("magnitude anthropic stream");
        assert_eq!(insert.engine, "magnitude");
        assert_eq!(insert.endpoint, "/inference/anthropic/v1/messages");
        // Full prompt = input_tokens(1) + cache_creation(99) + cache_read(400).
        assert_eq!(insert.prompt_tokens, 500);
        assert_eq!(insert.completion_tokens, 15);
        assert_eq!(insert.cached_prompt_tokens, 400);
        // Magnitude Anthropic responses carry no `timings`; never Native.
        assert_ne!(insert.timing_source, Some(TimingSource::Native));

        let mut blocking = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-msg-block".into(),
            "/inference/anthropic/v1/messages".into(),
            200,
            now,
            now,
        );
        let body = br#"{"id":"msg_icn_2","type":"message","role":"assistant","model":"qwen3-30b-a3b","content":[{"type":"text","text":"Hi"}],"usage":{"input_tokens":1,"cache_creation_input_tokens":99,"cache_read_input_tokens":400,"output_tokens":20}}"#;
        assert!(blocking.push(body).is_none());
        let insert = blocking.finish().expect("magnitude anthropic blocking");
        assert_eq!(insert.engine, "magnitude");
        assert_eq!(insert.prompt_tokens, 500);
        assert_eq!(insert.completion_tokens, 20);
        assert_eq!(insert.cached_prompt_tokens, 400);
    }

    #[test]
    fn stream_parser_handles_magnitude_hermes_proxy() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-hermes".into(),
            "/inference/v1/proxies/hermes/chat/completions".into(),
            200,
            now,
            now,
        );
        // Hermes is a local-only proxy: standard OpenAI parsing applies and
        // no hybrid filtering is involved.
        let payload = concat!(
            "data: {\"model\":\"qwen3-30b-a3b\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"}}]}\n\n",
            "data: {\"model\":\"qwen3-30b-a3b\",\"choices\":[],\"usage\":{\"prompt_tokens\":64,\"completion_tokens\":8,\"total_tokens\":72,\"prompt_tokens_details\":{\"cached_tokens\":16}}}\n\n",
            "data: [DONE]\n\n"
        );
        let insert = parser
            .push(payload.as_bytes())
            .expect("magnitude hermes insert");
        assert_eq!(insert.engine, "magnitude");
        assert_eq!(
            insert.endpoint,
            "/inference/v1/proxies/hermes/chat/completions"
        );
        assert_eq!(insert.model, "qwen3-30b-a3b");
        assert_eq!(insert.prompt_tokens, 64);
        assert_eq!(insert.completion_tokens, 8);
        assert_eq!(insert.cached_prompt_tokens, 16);
    }

    #[test]
    fn stream_parser_filters_magnitude_codex_local_vs_cloud() {
        let now = Instant::now();
        // Local ICN response: `resp_icn_` id marks it as local and records.
        let mut local = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-codex-local".into(),
            "/inference/v1/proxies/codex/responses".into(),
            200,
            now,
            now,
        );
        let local_sse = concat!(
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_icn_9\",\"object\":\"response\",\"model\":\"magnitude-local/qwen3-30b-a3b\",\"status\":\"completed\",\"usage\":{\"input_tokens\":50,\"output_tokens\":6,\"total_tokens\":56}}}\n\n"
        );
        let insert = local
            .push(local_sse.as_bytes())
            .expect("magnitude codex local insert");
        assert_eq!(insert.engine, "magnitude");
        assert_eq!(insert.model, "qwen3-30b-a3b");
        assert_eq!(insert.prompt_tokens, 50);
        assert_eq!(insert.completion_tokens, 6);

        // Cloud OpenAI/ChatGPT pass-through: no `*_icn_` id, no local model,
        // no timings -> skipped even though usage is present.
        let mut cloud = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-codex-cloud".into(),
            "/inference/v1/proxies/codex/responses".into(),
            200,
            now,
            now,
        );
        let cloud_sse = concat!(
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_abc123\",\"object\":\"response\",\"model\":\"gpt-5.3-codex\",\"status\":\"completed\",\"usage\":{\"input_tokens\":900,\"output_tokens\":120,\"total_tokens\":1020}}}\n\n"
        );
        assert!(cloud.push(cloud_sse.as_bytes()).is_none());
        assert!(cloud.finish().is_none());

        // A local model name alone also marks the response local.
        let mut model_local = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-codex-model-local".into(),
            "/inference/v1/proxies/codex/responses".into(),
            200,
            now,
            now,
        );
        let model_local_sse = concat!(
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_cloud_1\",\"model\":\"magnitude-local/qwen3-30b-a3b\"}}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_cloud_1\",\"object\":\"response\",\"model\":\"magnitude-local/qwen3-30b-a3b\",\"status\":\"completed\",\"usage\":{\"input_tokens\":12,\"output_tokens\":3,\"total_tokens\":15}}}\n\n"
        );
        let insert = model_local
            .push(model_local_sse.as_bytes())
            .expect("magnitude codex model-local insert");
        assert_eq!(insert.prompt_tokens, 12);
        assert_eq!(insert.completion_tokens, 3);
    }

    #[test]
    fn stream_parser_filters_magnitude_claude_code_local_vs_cloud() {
        let now = Instant::now();
        // Cloud pass-through: `claude-` model, no placeholder hint, no
        // timings -> skipped.
        let mut cloud = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-cc-cloud".into(),
            "/inference/anthropic/proxies/claude-code/v1/messages".into(),
            200,
            now,
            now,
        );
        let cloud_body = br#"{"id":"msg_1","type":"message","role":"assistant","model":"claude-sonnet-4-6","content":[{"type":"text","text":"Hi"}],"usage":{"input_tokens":10,"output_tokens":4}}"#;
        assert!(cloud.push(cloud_body).is_none());
        assert!(cloud.finish().is_none());

        // Placeholder-credential hint (captured in proxy_handler) records even
        // for a cloud-shaped model name.
        let mut hinted = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-cc-hint".into(),
            "/inference/anthropic/proxies/claude-code/v1/messages".into(),
            200,
            now,
            now,
        )
        .with_local_hint(true);
        let hinted_body = br#"{"id":"msg_icn_3","type":"message","role":"assistant","model":"claude-sonnet-4-6","content":[{"type":"text","text":"Hi"}],"usage":{"input_tokens":7,"output_tokens":2}}"#;
        assert!(hinted.push(hinted_body).is_none());
        let insert = hinted.finish().expect("magnitude claude-code hint insert");
        assert_eq!(insert.engine, "magnitude");
        assert_eq!(insert.prompt_tokens, 7);
        assert_eq!(insert.completion_tokens, 2);

        // Local `anthropic-local/` model records without a hint.
        let mut local_model = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-cc-local-model".into(),
            "/inference/anthropic/proxies/claude-code/v1/messages".into(),
            200,
            now,
            now,
        );
        let local_body = br#"{"id":"msg_icn_4","type":"message","role":"assistant","model":"anthropic-local/qwen3-30b-a3b","content":[{"type":"text","text":"Hi"}],"usage":{"input_tokens":9,"output_tokens":5}}"#;
        assert!(local_model.push(local_body).is_none());
        let insert = local_model
            .finish()
            .expect("magnitude claude-code local model insert");
        assert_eq!(insert.model, "qwen3-30b-a3b");
        assert_eq!(insert.prompt_tokens, 9);
        assert_eq!(insert.completion_tokens, 5);
    }

    #[test]
    fn stream_parser_records_magnitude_ui_chat_via_rpc_watch_stream() {
        let now = Instant::now();
        let mut parser = super::StreamParser::new(
            super::LocalEngine::Magnitude,
            "req-mag-rpc".into(),
            "/rpc".into(),
            200,
            now,
            now,
        );
        assert!(parser.rpc_chat);

        // A `changed` frame carrying a completed assistant message records one
        // row with native timings and a message-id-derived request id.
        let changed = concat!(
            "{\"_tag\":\"Chunk\",\"values\":[{\"_tag\":\"payload\",\"payload\":{\"type\":\"changed\",",
            "\"messages\":[{\"index\":3,\"message\":{\"type\":\"assistant\",\"id\":\"msg-1\",",
            "\"model\":\"hf:nvidia/Nemotron-3.5-Bolt-E4B-4GB/Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf\",",
            "\"end\":{\"time\":1765800000000,\"outcome\":{\"type\":\"finished\",\"finishReason\":\"stop\"},",
            "\"usage\":{\"promptTokens\":103,\"cachedTokens\":12,\"completionTokens\":173},",
            "\"timings\":{\"promptMs\":516.5,\"predictedMs\":2100.25,\"samplerMs\":1.0,\"parserMs\":1.0,\"timeToFirstTokenMs\":120.0}}}}]}}]}",
            "\n"
        );
        let inserts = parser.push_batch(changed.as_bytes());
        assert_eq!(inserts.len(), 1);
        let insert = &inserts[0];
        assert_eq!(insert.engine, "magnitude");
        assert_eq!(insert.endpoint, "/rpc");
        assert_eq!(insert.request_id, "magnitude-ui:msg-1");
        assert_eq!(insert.model, "Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf");
        assert_eq!(insert.prompt_tokens, 103);
        assert_eq!(insert.completion_tokens, 173);
        assert_eq!(insert.cached_prompt_tokens, 12);
        assert_eq!(insert.prompt_eval_duration_ns, Some(516_500_000));
        assert_eq!(insert.eval_duration_ns, Some(2_100_250_000));
        assert_eq!(insert.timing_source, Some(super::TimingSource::Native));
        assert_eq!(insert.duration_ms, None);

        // A snapshot replay of the same message, keepalives, and a non-chat
        // RPC payload (chat list) record nothing more.
        let replay = concat!(
            "{\"_tag\":\"Chunk\",\"values\":[",
            "{\"_tag\":\"keepalive\"},",
            "{\"_tag\":\"payload\",\"payload\":{\"type\":\"snapshot\",\"messages\":[",
            "{\"type\":\"assistant\",\"id\":\"msg-1\",\"model\":\"m\",\"end\":{\"usage\":{\"promptTokens\":103,\"cachedTokens\":12,\"completionTokens\":173}}}]}}]}",
            "\n",
            "{\"_tag\":\"Chunk\",\"values\":[{\"_tag\":\"payload\",\"payload\":{\"chats\":[],\"hasMore\":false}}]}",
            "\n"
        );
        assert!(parser.push_batch(replay.as_bytes()).is_empty());

        // An in-progress assistant message (no `end`) records nothing; the
        // later frame carrying its final usage records exactly one row.
        let pending = concat!(
            "{\"_tag\":\"Chunk\",\"values\":[{\"_tag\":\"payload\",\"payload\":{\"type\":\"changed\",",
            "\"messages\":[{\"index\":4,\"message\":{\"type\":\"assistant\",\"id\":\"msg-2\",\"model\":\"m2\"}}]}}]}",
            "\n"
        );
        assert!(parser.push_batch(pending.as_bytes()).is_empty());
        let completed = concat!(
            "{\"_tag\":\"Chunk\",\"values\":[{\"_tag\":\"payload\",\"payload\":{\"type\":\"changed\",",
            "\"messages\":[{\"index\":4,\"message\":{\"type\":\"assistant\",\"id\":\"msg-2\",\"model\":\"m2\",",
            "\"end\":{\"time\":1765800100000,\"outcome\":{\"type\":\"finished\",\"finishReason\":\"stop\"},\"usage\":{\"promptTokens\":40,\"cachedTokens\":0,\"completionTokens\":344}}}}]}}]}",
            "\n"
        );
        let inserts = parser.push_batch(completed.as_bytes());
        assert_eq!(inserts.len(), 1);
        assert_eq!(inserts[0].request_id, "magnitude-ui:msg-2");
        assert_eq!(inserts[0].prompt_tokens, 40);
        assert_eq!(inserts[0].completion_tokens, 344);
        assert_eq!(inserts[0].timing_source, None);

        // finish_batch flushes an unterminated tail line as well (this one
        // uses `_tag` discriminators to cover the fallback).
        let tail = concat!(
            "{\"_tag\":\"Chunk\",\"values\":[{\"_tag\":\"payload\",\"payload\":{\"_tag\":\"changed\",",
            "\"messages\":[{\"index\":5,\"message\":{\"_tag\":\"assistant\",\"id\":\"msg-3\",\"model\":\"m3\",",
            "\"end\":{\"usage\":{\"promptTokens\":5,\"cachedTokens\":0,\"completionTokens\":7}}}}]}}]}"
        );
        parser.push_batch(tail.as_bytes());
        let inserts = parser.finish_batch();
        assert_eq!(inserts.len(), 1);
        assert_eq!(inserts[0].request_id, "magnitude-ui:msg-3");
        assert!(parser.finish_batch().is_empty());
    }

    #[test]
    fn magnitude_rpc_chat_parser_is_magnitude_only() {
        let now = Instant::now();
        // Only Magnitude gets a parser for `/rpc`; other engines pass through.
        assert!(super::parser_for_response(
            super::LocalEngine::Magnitude,
            "r".into(),
            "/rpc".into(),
            200,
            now,
            now,
        )
        .is_some());
        assert!(super::parser_for_response(
            super::LocalEngine::Strata,
            "r".into(),
            "/rpc".into(),
            200,
            now,
            now,
        )
        .is_none());
        assert!(super::parser_for_response(
            super::LocalEngine::Ollama,
            "r".into(),
            "/rpc".into(),
            200,
            now,
            now,
        )
        .is_none());
    }

    #[test]
    fn short_model_name_takes_last_path_segment() {
        use crate::models::short_model_name;
        assert_eq!(
            short_model_name(
                "hf:nvidia/NVIDIA-Nemotron-3.5-Bolt-E4B-4GB/Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf"
            ),
            "Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf"
        );
        assert_eq!(short_model_name("Qwen/Qwen3-0.6B"), "Qwen3-0.6B");
        assert_eq!(
            short_model_name("magnitude-local/qwen3-30b-a3b"),
            "qwen3-30b-a3b"
        );
        assert_eq!(short_model_name("gemma3:1b"), "gemma3:1b");
        assert_eq!(short_model_name("unknown"), "unknown");
        // A trailing slash has no last segment; the name is left unchanged.
        assert_eq!(short_model_name("org/model/"), "org/model/");
        assert_eq!(short_model_name("  Qwen/Qwen3-0.6B  "), "Qwen3-0.6B");
    }

    #[test]
    fn magnitude_placeholder_credential_heuristic() {
        let mut headers = HeaderMap::new();
        // Empty `x-api-key` (Magnitude accepts a missing authorization with an
        // empty key) is a placeholder-credential hint.
        headers.insert("x-api-key", HeaderValue::from_static(""));
        assert!(super::magnitude_carries_placeholder_credential(&headers));

        // Any credential carrying the `magnitude` marker is a hint.
        headers.insert(
            "authorization",
            HeaderValue::from_static("Bearer magnitude-claude-code-placeholder"),
        );
        assert!(super::magnitude_carries_placeholder_credential(&headers));

        // A real client credential is not a hint.
        let mut real = HeaderMap::new();
        real.insert("x-api-key", HeaderValue::from_static("sk-ant-real"));
        assert!(!super::magnitude_carries_placeholder_credential(&real));

        // No credential at all is not a hint.
        assert!(!super::magnitude_carries_placeholder_credential(
            &HeaderMap::new()
        ));
    }

    #[test]
    fn should_inspect_endpoint_matches_inference_paths_only() {
        for path in [
            "/v1/chat/completions",
            "/v1/completions",
            "/v1/responses",
            "/responses",
            "/completion",
            "/infill",
            "/v1/messages",
            "/v1/v1/messages",
            "/v1/embeddings",
            "/v1/rerank",
            "/v1/classify",
            "/v1/images/generations",
            "/api/chat",
            "/api/generate",
            "/api/embed",
            "/api/embeddings",
            "/v1/chat/completions/",
            "/inference/v1/chat/completions",
            "/inference/v1/completions",
            "/inference/v1/responses",
            "/inference/anthropic/v1/messages",
            "/inference/v1/proxies/hermes/chat/completions",
            "/inference/v1/proxies/hermes/completions",
            "/inference/v1/proxies/hermes/responses",
            "/inference/v1/proxies/codex/responses",
            "/inference/anthropic/proxies/claude-code/v1/messages",
        ] {
            assert!(should_inspect_endpoint(path), "expected inspect: {path}");
        }

        for path in [
            "/health",
            "/api/health",
            "/api/version",
            "/api/tags",
            "/api/ps",
            "/v1/messages/count_tokens",
            "/v1/v1/messages/count_tokens",
            "/v1/status",
            "/v1/telemetry",
            "/metrics",
            "/metrics/prometheus",
            "/props",
            "/slots/0",
            "/config",
            "/settings",
            "/mcp",
            "/api-monitor",
            "/api/requests",
            "/v1/models",
            "/v1/load",
            "/v1/unload",
            "/v1/vram",
            "/web/app.js",
            "/web/locales/en.json",
            "/fonts/inter.woff2",
            "/favicon.svg",
            "/",
            "/index.html",
            "/inference",
            "/inference/v1/models",
            "/inference/anthropic/v1/messages/count_tokens",
            "/rpc",
            "/auth/session",
        ] {
            assert!(
                !should_inspect_endpoint(path),
                "expected no inspect: {path}"
            );
        }
    }

    #[test]
    fn non_inference_response_with_usage_like_fields_is_ignored() {
        let now = Instant::now();
        // Even a JSON body containing usage/timings-like fields cannot reach a
        // parser on non-inference paths, so no row can be produced.
        assert!(!should_inspect_endpoint("/slots/0"));
        assert!(!should_inspect_endpoint("/metrics"));
        assert!(parser_for_response(
            super::LocalEngine::Strata,
            "req-ignore-1".into(),
            "/slots/0".into(),
            200,
            now,
            now,
        )
        .is_none());
        assert!(parser_for_response(
            super::LocalEngine::Strata,
            "req-ignore-2".into(),
            "/metrics".into(),
            200,
            now,
            now,
        )
        .is_none());
        assert!(parser_for_response(
            super::LocalEngine::Strata,
            "req-inspect-1".into(),
            "/v1/chat/completions".into(),
            200,
            now,
            now,
        )
        .is_some());
    }

    #[test]
    fn only_strata_and_magnitude_pass_health_and_host_through() {
        assert!(super::LocalEngine::Strata.passthrough_health());
        assert!(super::LocalEngine::Strata.preserve_client_host());
        assert!(super::LocalEngine::Magnitude.passthrough_health());
        assert!(super::LocalEngine::Magnitude.preserve_client_host());
        for engine in [
            super::LocalEngine::Ollama,
            super::LocalEngine::Radiance,
            super::LocalEngine::LlamaCpp,
            super::LocalEngine::Vllm,
            super::LocalEngine::Moltra,
        ] {
            assert!(!engine.passthrough_health(), "{engine:?}");
            assert!(!engine.preserve_client_host(), "{engine:?}");
        }

        // Router policy: Strata and Magnitude forward /health upstream; others
        // keep it local.
        assert!(!super::health_route_is_local(super::LocalEngine::Strata));
        assert!(!super::health_route_is_local(super::LocalEngine::Magnitude));
        assert!(super::health_route_is_local(super::LocalEngine::Ollama));
        assert!(super::health_route_is_local(super::LocalEngine::Radiance));
        assert!(super::health_route_is_local(super::LocalEngine::LlamaCpp));
        assert!(super::health_route_is_local(super::LocalEngine::Vllm));
    }

    #[test]
    fn filtered_request_headers_preserves_host_only_for_strata_and_magnitude() {
        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("127.0.0.1:11439"));
        headers.insert("origin", HeaderValue::from_static("http://127.0.0.1:11439"));
        headers.insert("authorization", HeaderValue::from_static("Bearer abc"));
        headers.insert("x-api-key", HeaderValue::from_static("secret"));
        headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        headers.insert(
            "anthropic-beta",
            HeaderValue::from_static("prompt-caching-2024-07-31"),
        );
        headers.insert("content-length", HeaderValue::from_static("12"));
        headers.insert("accept-encoding", HeaderValue::from_static("gzip"));
        headers.insert("connection", HeaderValue::from_static("keep-alive"));

        let strata = filtered_request_headers(&headers, super::LocalEngine::Strata);
        assert!(strata.contains_key("host"));
        assert!(strata.contains_key("origin"));
        assert!(strata.contains_key("authorization"));
        assert!(strata.contains_key("x-api-key"));
        assert!(strata.contains_key("anthropic-version"));
        assert!(strata.contains_key("anthropic-beta"));
        assert!(!strata.contains_key("content-length"));
        assert!(!strata.contains_key("accept-encoding"));
        assert!(!strata.contains_key("connection"));

        let magnitude = filtered_request_headers(&headers, super::LocalEngine::Magnitude);
        assert!(magnitude.contains_key("host"));
        assert!(magnitude.contains_key("origin"));
        assert!(magnitude.contains_key("authorization"));
        assert!(magnitude.contains_key("x-api-key"));
        assert!(!magnitude.contains_key("content-length"));
        assert!(!magnitude.contains_key("accept-encoding"));
        assert!(!magnitude.contains_key("connection"));

        for engine in [
            super::LocalEngine::Ollama,
            super::LocalEngine::Radiance,
            super::LocalEngine::LlamaCpp,
            super::LocalEngine::Vllm,
            super::LocalEngine::Moltra,
        ] {
            let filtered = filtered_request_headers(&headers, engine);
            assert!(!filtered.contains_key("host"), "{engine:?}");
            assert!(filtered.contains_key("origin"), "{engine:?}");
            assert!(filtered.contains_key("authorization"), "{engine:?}");
            assert!(filtered.contains_key("x-api-key"), "{engine:?}");
            assert!(filtered.contains_key("anthropic-version"), "{engine:?}");
            assert!(filtered.contains_key("anthropic-beta"), "{engine:?}");
            assert!(!filtered.contains_key("content-length"), "{engine:?}");
            assert!(!filtered.contains_key("accept-encoding"), "{engine:?}");
            assert!(!filtered.contains_key("connection"), "{engine:?}");
        }

        // A request without Host gets no synthesized Host from the filter;
        // reqwest supplies the upstream URL host instead.
        let mut no_host = HeaderMap::new();
        no_host.insert("origin", HeaderValue::from_static("http://127.0.0.1:11439"));
        for engine in super::LocalEngine::ALL {
            let filtered = filtered_request_headers(&no_host, engine);
            assert!(!filtered.contains_key("host"), "{engine:?}");
            assert!(filtered.contains_key("origin"), "{engine:?}");
        }
    }

    #[tokio::test]
    async fn reqwest_preserves_explicit_client_host_header() {
        use axum::{routing::get, Router};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().expect("local addr");
        let app = Router::new().route(
            "/capture",
            get(|headers: HeaderMap| async move {
                headers
                    .get("host")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_string()
            }),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test app");
        });

        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("test client");
        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("127.0.0.1:11439"));
        let body = client
            .get(format!("http://{addr}/capture"))
            .headers(headers)
            .send()
            .await
            .expect("send")
            .text()
            .await
            .expect("body");
        assert_eq!(body, "127.0.0.1:11439");
        server.abort();
    }

    #[tokio::test]
    async fn upstream_request_body_buffers_moltra_and_streams_other_engines() {
        use super::{upstream_request_body, LocalEngine};
        use axum::body::Body;
        use axum::routing::post;
        use axum::Router;
        use futures_util::stream;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().expect("local addr");
        // The capture route reports the `Content-Length` the server saw (or
        // "chunked" when absent), then the received body.
        let app = Router::new().route(
            "/capture",
            post(|headers: HeaderMap, body: String| async move {
                let length = headers
                    .get("content-length")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("chunked")
                    .to_string();
                format!("{length}|{body}")
            }),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test app");
        });

        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("test client");

        // A chunked axum body (what streamed requests carry) must be buffered
        // with an explicit length for Moltra, which rejects chunked bodies.
        let chunked = Body::from_stream(stream::iter(vec![Ok::<_, std::io::Error>(
            axum::body::Bytes::from("say hi"),
        )]));
        let moltra_body = upstream_request_body(LocalEngine::Moltra, chunked)
            .await
            .expect("moltra body");
        let captured = client
            .post(format!("http://{addr}/capture"))
            .body(moltra_body)
            .send()
            .await
            .expect("moltra send")
            .text()
            .await
            .expect("moltra body text");
        assert_eq!(captured, "6|say hi");

        // Other engines keep streaming: chunked transfer, no Content-Length.
        let streamed = Body::from_stream(stream::iter(vec![Ok::<_, std::io::Error>(
            axum::body::Bytes::from("say hi"),
        )]));
        let vllm_body = upstream_request_body(LocalEngine::Vllm, streamed)
            .await
            .expect("vllm body");
        let captured = client
            .post(format!("http://{addr}/capture"))
            .body(vllm_body)
            .send()
            .await
            .expect("vllm send")
            .text()
            .await
            .expect("vllm body text");
        assert_eq!(captured, "chunked|say hi");

        server.abort();
    }
}
