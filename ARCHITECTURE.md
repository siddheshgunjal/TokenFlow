# Architecture

## Overview

TokenFlow is a local-first desktop analytics application that tracks local AI usage through per-engine local proxies (Ollama, Radiance, llama.cpp, vLLM, Strata, and Magnitude) and frontier coding-agent usage from local Claude Code, Codex, GitHub Copilot, Antigravity, Gemini, and OpenCode transcripts/sessions. It optionally syncs subscription limits, quota windows, and account balances from provider APIs. Each enabled engine gets an independent proxy listener — `127.0.0.1:11435` for Ollama, `127.0.0.1:11436` for Radiance (disabled by default), `127.0.0.1:11437` for llama.cpp (disabled by default), `127.0.0.1:11438` for vLLM (disabled by default), `127.0.0.1:11439` for Strata (disabled by default), and `127.0.0.1:11440` for Magnitude (disabled by default), all-network `0.0.0.0` when the opt-in LAN setting is enabled — that captures token counts from streamed responses; background workers index local JSONL/session history and poll configured provider endpoints. Usage history is stored in a local SQLite database, and the API keys managed via the OS credential store (Keychain on macOS/Windows, Secret Service on Linux) include DeepSeek, GitHub Copilot (Device-Flow sign-in token and Fine-Grained billing PAT), the Antigravity/Gemini Google OAuth tokens, the OpenCode Go API key / Zen Console session cookie, and the OpenRouter API key. The application is built with Tauri 2, React, and TypeScript, providing a desktop tray and metrics panel for real-time monitoring.

A single always-running Rust core inside the Tauri process owns all data collection, persistence, snapshot building, and refresh coordination. The UI (dashboard and widget windows) is reduced to a renderer: it consumes one core-owned snapshot through a single Tauri event and one unified refresh command. The core keeps running when every window is closed, so the proxy stays live with no webview **renderer process** in memory. On Linux the window shells are kept hidden and their renderers are killed on close; other platforms destroy and recreate the windows. See [docs/perf/webkit-memory-research.md](docs/perf/webkit-memory-research.md) for why.

## System context

TokenFlow operates entirely on the user's desktop with no cloud dependency for core functionality. The local AI proxies bind to `127.0.0.1` by default — `127.0.0.1:11435` for Ollama (upstream default `127.0.0.1:11434`), `127.0.0.1:11436` for Radiance when enabled (upstream default `127.0.0.1:8000`), `127.0.0.1:11437` for llama.cpp when enabled (upstream default `127.0.0.1:9931`), `127.0.0.1:11438` for vLLM when enabled (upstream default `127.0.0.1:8000`, shared with Radiance — only one server can bind it at a time), and `127.0.0.1:11439` for Strata when enabled (upstream default `127.0.0.1:8080`), and `127.0.0.1:11440` for Magnitude when enabled (upstream default `127.0.0.1:10100`) — forwarding requests unchanged to each engine's configured upstream. When the opt-in LAN setting is enabled they rebind to `0.0.0.0` so other devices on the local network can use them. Claude and Codex transcript workers read local JSONL files from the configured Claude and Codex directories; the Copilot worker reads VS Code-family `chatSessions` JSONL, `~/.copilot` CLI/Desktop session state and SQLite stores, and any optional OpenTelemetry JSONL. The Antigravity and Gemini workers index their local conversation/session stores (the Antigravity config directory and `~/.gemini`/`GEMINI_CLI_HOME`); Antigravity quota resolves through local RPC → `agy` CLI → OAuth precedence, with the shared Antigravity IDE/CLI login read read-only from the OS keychain for detection, and Gemini quota polls Google's Code Assist endpoints after CLI-credential or Google sign-in. The OpenCode worker indexes session history from the local `opencode.db` SQLite store strictly read-only — it never writes to or creates WAL files for it. When the user enables exact limits, workers contact `api.anthropic.com`, the ChatGPT backend, and GitHub's Copilot endpoints (github.com or the configured enterprise host) using the CLIs' existing sign-in tokens or TokenFlow's stored GitHub sign-in, plus `opencode.ai` for OpenCode Go quota and Zen pay-as-you-go billing; DeepSeek balance polling targets `api.deepseek.com` over HTTPS, and OpenRouter credits/limits polling targets `openrouter.ai` over HTTPS. All data remains on the local machine; no usage data is transmitted to external services except those necessary provider calls.

A Mermaid diagram illustrates the system architecture:

```mermaid
graph TD
    CLIENT["Local AI clients<br/>(Ollama / Radiance / llama.cpp / vLLM / Strata / Magnitude)"] --> PROXY["Axum proxy supervisor<br/>core, per-engine listeners"]
    PROXY --> DB[("SQLite")]

    CLAUDE_FILES["~/.claude transcripts"] --> CLAUDE_PARSER["Claude parser<br/>core"]
    CODEX_FILES["~/.codex rollouts"] --> CODEX_PARSER["Codex parser<br/>core"]
    COPILOT_FILES["Copilot local state<br/>VS Code / ~/.copilot / OTel"] --> COPILOT_PARSER["Copilot parser<br/>core"]
    ANTIG_FILES["Antigravity conversation stores"] --> ANTIG_PARSER["Antigravity parser<br/>core"]
    GEMINI_FILES["~/.gemini sessions / chats"] --> GEMINI_PARSER["Gemini parser<br/>core"]
    OPENCODE_FILES["OpenCode local store<br/>opencode.db (read-only)"] --> OPENCODE_PARSER["OpenCode parser<br/>core"]
    CLAUDE_PARSER --> DB
    CODEX_PARSER --> DB
    COPILOT_PARSER --> DB
    ANTIG_PARSER --> DB
    GEMINI_PARSER --> DB
    OPENCODE_PARSER --> DB

    DSWORKER["DeepSeek balance worker<br/>core"] --> DB
    DSWORKER --> DSAPI["api.deepseek.com"]
    CLIMITS["Claude limits worker<br/>core"] --> DB
    CLIMITS --> CLAPI["api.anthropic.com"]
    CODLIMITS["Codex limits worker<br/>core"] --> DB
    CODLIMITS --> CODAPI["ChatGPT backend"]
    COPLIMITS["Copilot limits worker<br/>core"] --> DB
    COPLIMITS --> COPILOT_API["GitHub Copilot API<br/>github.com / enterprise host"]
    COPBILLING["Copilot billing worker<br/>core"] --> DB
    COPBILLING --> COPILOT_API
    AGLIMITS["Antigravity quota worker<br/>RPC / agy CLI / OAuth"] --> DB
    AGLIMITS --> AGYLOCAL["Antigravity app RPC / agy CLI<br/>localhost"]
    GMLIMITS["Gemini quota worker<br/>core"] --> DB
    GMLIMITS --> GAPI["Google Code Assist<br/>v1internal endpoints"]
    OCLIMITS["OpenCode Go limits worker<br/>core"] --> DB
    OCLIMITS --> OC_API["opencode.ai<br/>Zen usage API"]
    OCBILLING["OpenCode Zen billing worker<br/>core"] --> DB
    OCBILLING --> OC_API
    ORWORKER["OpenRouter credits worker<br/>core"] --> DB
    ORWORKER --> OR_API["openrouter.ai<br/>/key + /credits"]

    PROXY --> DIRTY
    CLAUDE_PARSER --> DIRTY
    CODEX_PARSER --> DIRTY
    COPILOT_PARSER --> DIRTY
    ANTIG_PARSER --> DIRTY
    GEMINI_PARSER --> DIRTY
    OPENCODE_PARSER --> DIRTY
    DSWORKER --> DIRTY
    ORWORKER --> DIRTY
    CLIMITS --> DIRTY
    CODLIMITS --> DIRTY
    COPLIMITS --> DIRTY
    COPBILLING --> DIRTY
    OCLIMITS --> DIRTY
    OCBILLING --> DIRTY
    MANUAL["refresh_core command"] --> REFRESH["refresh coordinator"]
    REFRESH --> DSWORKER
    REFRESH --> ORWORKER
    REFRESH --> CLIMITS
    REFRESH --> CODLIMITS
    REFRESH --> COPLIMITS
    REFRESH --> COPBILLING
    REFRESH --> AGLIMITS
    REFRESH --> GMLIMITS
    REFRESH --> OCLIMITS
    REFRESH --> OCBILLING
    REFRESH --> DIRTY

    DIRTY --> SERVICE["SnapshotService<br/>single rebuild path"]
    SERVICE --> DB
    SERVICE --> CACHE["cached snapshot<br/>revision + generatedAt"]
    CACHE --> BRIDGE["Tauri bridge"]
    BRIDGE -->|"core-snapshot"| WIDGET["widget webview<br/>renderer suspended when idle"]
    BRIDGE -->|"core-snapshot"| DASH["dashboard webview<br/>hidden + renderer killed on close"]

    TRAY["Tray<br/>always alive"] --> WIDGET
    TRAY --> DASH
```

## Ownership model

The core owns all data collection and querying; the UI is a pure renderer. The only UI-facing data path is: an initial `get_core_snapshot` call, `core-snapshot` events, and one `refresh_core` command.

| Concern | Owner | Never in UI |
|---|---|---|
| Local AI token capture | `proxy.rs` | — |
| Claude transcript indexing | `claude/parser.rs` | — |
| Codex transcript indexing | `codex/parser.rs` | — |
| Claude limit checks | `claude_limits.rs` | — |
| Codex limit checks | `codex_limits.rs` | — |
| GitHub Copilot transcript indexing | `copilot/parser.rs` | — |
| GitHub Copilot quota checks | `copilot_limits.rs` | — |
| GitHub Copilot credit billing | `copilot_billing.rs` + `copilot_pricing.rs` | — |
| Antigravity transcript indexing | `antigravity/parser.rs` | — |
| Antigravity quota checks | `antigravity_limits.rs` | — |
| Gemini transcript indexing | `gemini/parser.rs` + `gemini/session_parser.rs` | — |
| Gemini quota checks | `gemini_limits.rs` | — |
| OpenCode transcript indexing | `opencode/parser.rs` + `opencode/credentials.rs` | — |
| OpenCode Go quota checks | `opencode_limits.rs` | — |
| OpenCode Zen credit billing | `opencode_billing.rs` + `opencode_pricing.rs` | — |
| Google OAuth sign-in (Antigravity/Gemini) | `google_oauth.rs` + `google_login.rs` | — |
| DeepSeek balance polling | `deepseek.rs` | — |
| OpenRouter credits/limits polling | `openrouter.rs` | — |
| Persistence | `db.rs` | — |
| Snapshot aggregation | `snapshot.rs` | SQL/query logic |
| Rebuild scheduling | `snapshot.rs` | timers |
| Manual refresh | `commands::refresh_core` | direct provider calls |
| Model cleanup | `commands::delete_model_data`, `commands::merge_models` | direct `DELETE`/`UPDATE` SQL |
| Model catalog | `commands::get_model_catalog` | SQL/query logic |
| Window lifecycle | `windows.rs` | — |
| Rendering | `App.tsx`, `Widget.tsx` | — |

## Components

- **Desktop shell**: Tauri 2 with two-action native tray menu on Windows/macOS, icon-only StatusNotifierItem on Linux, and two windows (`main` dashboard, `widget` panel) that are created on demand and never at autostart. On Linux a window is created once and reused (hide, kill its renderer, reload on reveal); see [Window and renderer lifecycle](#window-and-renderer-lifecycle).
- **Snapshot service**: `snapshot.rs` — the single core-owned rebuild path. Owns the only `Db::snapshot()` call, a cached `Arc<DashboardSummary>`, a monotonic `revision`, and a `Notify`-driven scheduler with 400ms debounce and a 60s day-rollover heartbeat. No Tauri types inside the service; `spawn_bridge` is the only Tauri-facing code.
- **Memory hygiene**: `memory.rs` — a 15-minute idle tick that clears the WebKit resource cache and releases glibc free pages, but only while every window is hidden. `recycle.rs` — Linux-only idle re-exec that returns the core to its pre-webview footprint after `idle_recycle_secs` (default 60). `heap_stats.rs` (cargo feature `heap-stats`) — optional counting allocator that logs core heap counters every 60s.
- **Refresh coordinator**: `RefreshCoordinator` in `state.rs` — an async `Mutex` plus per-provider `last_refresh_at` atomics. The DeepSeek, OpenRouter, and Claude workers plus `refresh_core` share it, so double-clicks and two open windows produce one network call per provider, not two. Codex limit checks are independently throttled to once per 30 seconds; Copilot limits are independently throttled to once per 30 seconds and Copilot billing is independently throttled as well.
- **Proxy Supervisor**: Multi-engine Axum 0.7 proxy supervisor (`proxy::spawn`) running one independent listener per enabled local engine (`LocalEngine::Ollama` on `127.0.0.1:11435` by default; `LocalEngine::Radiance` on `127.0.0.1:11436`, disabled by default; `LocalEngine::LlamaCpp` on `127.0.0.1:11437`, disabled by default; `LocalEngine::Vllm` on `127.0.0.1:11438`, disabled by default; `LocalEngine::Strata` on `127.0.0.1:11439`, disabled by default; `LocalEngine::Magnitude` on `127.0.0.1:11440`, disabled by default), with per-engine `/health` handling (Strata's and Magnitude's `/health` are forwarded to their upstreams while the other engines answer locally, and every listener also exposes a local `/__tokenflow/health` alias), `Host`-header preservation for Strata and Magnitude only (their Origin/Host guards compare the browser `Origin` to `Host` for their UI and control endpoints), selective graceful shutdown per engine, hop-by-hop header filtering, and streaming request-body pass-through (no 64 MiB buffer cap, supporting large multimodal payloads).
- **Stream parser**: Unified accumulate-then-commit NDJSON/SSE/JSON parser (`StreamParser`) that handles native Ollama (`/api/*`), OpenAI Chat/Completions + `timings` fallback (`/v1/chat/completions`, `/v1/completions`), `llama-server` native (`/completion`, `/completions`, `/infill`), Anthropic Messages (`/v1/messages`), and OpenAI Responses (`/v1/responses`, `/responses`); for vLLM it additionally reads the optional per-request `metrics` object (`--enable-per-request-metrics`) into native timings; for Strata and Magnitude it reads top-level `timings` in llama.cpp names (`cache_n`, `prompt_n`, `prompt_ms`, `predicted_n`, `predicted_ms`) from OpenAI Chat/Completions and Responses responses and applies Anthropic cache arithmetic; for Magnitude it additionally inspects the `/inference/*` inference routes and filters cloud pass-throughs on the hybrid `codex`/`claude-code` proxy routes so only locally-served responses are recorded, and parses Magnitude's Effect-RPC `/rpc` NDJSON stream (the web UI's `WatchChat` subscription) to record completed UI chat messages from their `end.usage`/`end.timings` (keyed by a deterministic `magnitude-ui:<message id>` request id so snapshot replays and reconnects deduplicate); inspection is gated to inference endpoints plus Magnitude `/rpc`, so Strata/Magnitude UI assets, telemetry, and control responses pass through without buffering; flushes complete lines only, and deduplicates by `request_id`.
- **Storage**: `rusqlite` (bundled SQLite) in WAL mode with embedded migrations, indexed queries, and deduplication via unique keys.
- **DeepSeek worker**: `reqwest` + rustls polling every 15 minutes by default, storing one row per currency with success and error timestamps.
- **OpenRouter worker**: `reqwest` + rustls polling every 15 minutes by default, fetching `/api/v1/key` and `/api/v1/credits` concurrently and persisting one combined balance sample per poll (partial success — either endpoint answering is enough), with success and error timestamps. Balance pruning runs in the shared `run_maintenance` driven by the DeepSeek worker.
- **Claude tracker**: `claude/parser.rs` indexes `~/.claude/projects` and `~/.claude/transcripts` JSONL, merges split usage records, and prices turns from a local model-price table; `claude_limits.rs` optionally polls Anthropic's usage endpoint with Claude Code's existing sign-in token.
- **Codex tracker**: `codex/parser.rs` indexes `~/.codex/sessions` and `~/.codex/archived_sessions` rollout JSONL and normalizes cumulative token ticks; `codex_limits.rs` optionally polls the ChatGPT backend with `auth.json` credentials for limits and reset credits.
- **Copilot tracker**: `copilot/` indexes VS Code-family `chatSessions` JSONL (Code, Insiders, VSCodium; Cursor excluded), `~/.copilot` CLI/Desktop session state and SQLite stores, and optional OpenTelemetry JSONL (`otel.rs`); `copilot_limits.rs` optionally polls GitHub's Copilot quota endpoints (Device-Flow sign-in) for usage windows and reset dates; `copilot_billing.rs` + `copilot_pricing.rs` poll the enhanced-billing endpoints with a Fine-Grained PAT for credit balances (or project a quota estimate when only sign-in is configured).
- **Antigravity tracker**: `antigravity/` indexes the local Antigravity conversation stores; `antigravity_limits.rs` resolves weekly quota windows with RPC → `agy` CLI → OAuth precedence (quota traffic stays on localhost/CLI), and the shared Antigravity IDE/CLI login is read read-only from the OS keychain for detection.
- **Gemini tracker**: `gemini/` indexes `~/.gemini` (`GEMINI_CLI_HOME`) `tmp/` chat and `session-*` JSON/JSONL stores; `gemini_limits.rs` optionally polls Google's Code Assist endpoints; `google_oauth.rs` implements the PKCE loopback sign-in with the official desktop clients, storing TokenFlow-managed tokens in the OS keychain.
- **OpenCode tracker**: `opencode/` opens the local `opencode.db` SQLite store strictly read-only (never writing or creating WAL files) and indexes session history per provider, excluding Claude Code turns so they are not double-counted against the Claude tab; `opencode_limits.rs` optionally polls opencode.ai's Zen usage endpoint for OpenCode Go quota windows; `opencode_billing.rs` + `opencode_pricing.rs` poll the Zen Console billing endpoint for pay-as-you-go USD credit balances.
- **Frontend**: React 18, TypeScript, Vite, Tailwind CSS, Framer Motion. Both windows consume the core snapshot through the `useCoreSnapshot` hook and render local-model, Claude, Codex, Copilot, Antigravity, Gemini, OpenCode, and OpenRouter cards/blocks.
- **Events**: A single `core-snapshot` Tauri event carries the full `DashboardSummary`. No UI-facing polling; freshness comes from core-pushed events plus a `sync()` catch-up on window reveal.

## Snapshot contract

The core owns one fixed-range snapshot. There is no per-window range parameter; both the dashboard and the widget render the same `DashboardSummary`.

```rust
pub struct DashboardSummary {
    pub revision: u64,        // monotonic; increments on every rebuild
    pub generated_at: i64,    // Unix seconds
    pub range_days: u32,      // always SNAPSHOT_RANGE_DAYS (30)
    pub totals: Totals,
    pub streak_days: u32,
    pub models: Vec<ModelUsage>,
    pub daily: Vec<DailyUsage>,
    pub recent: Vec<OllamaLog>,
    pub latest_balance: Option<BalanceSnapshot>,
    pub deepseek_configured: bool,
    pub claude: Option<ClaudeSnapshot>,
    pub codex: Option<CodexSnapshot>,
    pub copilot: Option<CopilotSnapshot>,
    pub copilot_credits: Option<CopilotCreditSnapshot>,
    pub copilot_billing_configured: bool,
    pub copilot_billing_pat_configured: bool,
    pub antigravity: Option<AntigravitySnapshot>,
    pub gemini: Option<GeminiSnapshot>,
    pub opencode: Option<OpenCodeSnapshot>,
    pub opencode_credits: Option<OpenCodeCreditSnapshot>,
    pub opencode_billing_configured: bool,
    pub openrouter: Option<OpenRouterSnapshot>,
    pub openrouter_configured: bool,
    pub ui_font: String,
    pub proxy: ProxyStatus, // per-engine listener statuses: [ollama, radiance, llamacpp, vllm, strata, magnitude]
}
```

The `useCoreSnapshot` hook registers the `core-snapshot` listener before the initial fetch, applies only snapshots whose `revision` is strictly newer than the current one (discarding stale out-of-order events and the duplicate that arrives when a manual refresh's invoke response and event carry the same revision), and buffers updates while the window is hidden so a reveal is instant and current. Before handing a snapshot to React it reconciles unchanged slices (`totals`, `models`, `daily`, `recent`, `latest_balance`, `openrouter`, `claude`, `antigravity`, `gemini`, `proxy`) to their previous references, so `React.memo` on the dashboard cards skips work when only one slice changed. There are no `setInterval` calls anywhere in the UI; a `sync()` catch-up runs on reveal and on window focus (a minimized window is skipped by the core bridge and catches up when restored).

`totals` carries overall throughput (`Totals`): range- and today-time-weighted generation and prefill `tok/s`, split by source (`generation_tokens_per_sec`/`prefill_tokens_per_sec` for native, `estimated_generation_tokens_per_sec`/`estimated_prefill_tokens_per_sec` for `/v1` stream estimates), plus the timed and estimated request counts used to compute coverage. Native and estimated values are aggregated separately and never blended. The dashboard's Model speed card does **not** read these fixed fields; it follows the selected day via the lazy `get_speed_summary(since, until)` command (see design decision #25).

## Window and renderer lifecycle

Windows are created on demand off the main thread (`windows.rs::ensure_window_locked`
via `tokio::task::spawn_blocking`, serialized by `tokio::sync::Mutex`
`window_lock`) and never at autostart. On Windows and macOS, `window.destroy()`
is deferred onto a post-IPC async task that holds `window_lock` until teardown
completes on the main thread, preventing WebView2/WKWebView re-entrancy and
close/reopen races. After creation the lifecycle differs by platform because
WebKitGTK's webview teardown is unreliable; see the
[research note](docs/perf/webkit-memory-research.md).

Diagnostic logs tee to stderr and `<app_data_dir>/logs/tokenflow.log` (2 MiB
active cap + 1 rotated backup `tokenflow.log.1`), including a panic hook so
Windows release builds (`windows_subsystem = "windows"`) preserve crash and
lifecycle diagnostics on disk.

| Action | Linux (WebKitGTK) | Windows / macOS |
|---|---|---|
| Close dashboard (`close_to_tray`) | hide, `terminate_web_process`, mark suspended; window and webview kept | destroy the window |
| Reopen dashboard | `load_uri(last_uri)` (fallback `reload()`), then show/focus | create a new window |
| Hide widget | hide, `terminate_web_process` immediately; window and webview kept | hide, destroy the window |
| Reopen suspended widget | reload while hidden, show when the page reports `widget_ready`, emit `widget-shown` | create a new window, show when the page reports `widget_ready`, emit `widget-shown` |
| Every window hidden | snapshot bridge skips `core-snapshot` emissions | same |
| Window minimized | snapshot bridge skips that window; it re-syncs on focus | same |
| Every window hidden and proxy quiet past `idle_recycle_secs` (default 60 s) | re-exec headless (`--recycled`), releasing the UI-process library working set | no-op (windows are destroyed on close) |

`idle_recycle_secs = 0` disables the Linux idle core recycle; hidden widget
renderers are still torn down immediately. This is an internal/advanced setting
(default 60); it is deliberately not exposed in the Settings UI because it only
tunes renderer/core memory, not product behavior.

**Widget reveal is readiness-gated.** A reopened widget is never mapped while its fresh renderer is still blank. The page reloads (Linux) or is recreated (Windows/macOS) while the window is hidden, the widget calls the `widget_ready` command after its first snapshot is rendered, and only then does the core show, position, and focus the window. A 2000 ms fallback reveals the loading/error state if the page never reports. This removes the close/reopen flash without keeping a renderer warm; `idle_recycle_secs` still releases the core's UI-process library working set after the window has been hidden.

**Why Linux never destroys webviews.** wry 0.57 attaches its IPC handler with a
closure that captures the `WebView` strongly while the handler is stored on the
webview's own `UserContentManager` — a permanent reference cycle. The GObject is
never finalized, so its `WebKitWebProcess` (and its page proxy/backing store)
outlives the window; every destroy/recreate cycle leaked another process and,
after the process was killed explicitly, still leaked ~1 MB of UI-process
memory. Creating one webview per role and only terminating its renderer avoids
both leaks.

`WebKitNetworkProcess` (~57 MB on the GNOME 51 runtime) remains resident after
the first window opens. Tauri deliberately keeps the WebKit `WebContext` alive
on Linux because WebKit does not close the network process on its own, and
Tauri exposes no API to drop it. It is the steady-state floor, not a leak; do
not force-kill it.

**Why an idle re-exec is needed.** Opening the first webview permanently loads
roughly 90 MB of GTK, WebKitGTK, JavaScriptCore, and Mesa (`libgallium` +
`libLLVM`) library pages into the *core* process, which is also the UI process
on Linux. Closing a window releases only its renderer; those library pages
cannot be unloaded from a live process, and `WEBKIT_DISABLE_COMPOSITING_MODE`,
`GDK_GL=disable`, DMABUF switches, native Wayland, and allocator tuning were
all measured and none removed them. `recycle.rs` therefore waits until every
window has been hidden **and** no proxied request is in flight for
`idle_recycle_secs` (default 60; `0` disables). Widget renderers are already torn
down immediately on hide, so this window is purely the core's UI-process
working set. It then flushes the WAL, releases the single-instance D-Bus name,
and `exec`s the same binary with `--recycled`. The
replacement starts headless (no window, no `WebKitNetworkProcess`), re-binds
the proxy and tray, and returns to the pre-webview footprint. The status
notifier always registers under the D-Bus unique connection name (the Flatpak
path): `exec` keeps the PID, and `ksni`'s default well-known item name is
PID-derived, so reusing that name leaves GNOME's AppIndicator extension with
the old connection's cached item and the icon does not return. Measured on the
GNOME 51 runtime: **167 MB while a warm UI process exists vs 75 MB after the
re-exec**, with a 5 ms proxy rebind. Windows and macOS destroy webviews per
close, so the re-exec is Linux-only.

## Request and data flow

### Local AI proxy path

Local AI clients (`Cursor`, `Continue`, `Cline`, `Claude Code`, `cURL`, etc.) send requests to TokenFlow's per-engine Axum listeners (`127.0.0.1:11435` for Ollama, `127.0.0.1:11436` for Radiance when enabled, `127.0.0.1:11437` for llama.cpp when enabled, `127.0.0.1:11438` for vLLM when enabled, `127.0.0.1:11439` for Strata when enabled, `127.0.0.1:11440` for Magnitude when enabled; or `0.0.0.0` when LAN access is enabled). Each listener streams request bodies unchanged to its configured upstream server (`127.0.0.1:11434` for Ollama, `127.0.0.1:8000` for Radiance by default, `127.0.0.1:9931` for llama.cpp by default, `127.0.0.1:8000` for vLLM by default, `127.0.0.1:8080` for Strata by default, `127.0.0.1:10100` for Magnitude by default). The `StreamInspector` accumulates model, usage, native `timings` (`prompt_ms`/`predicted_ms`/`cache_n`; Strata uses llama.cpp names `cache_n`, `prompt_n`, `prompt_ms`, `predicted_n`, `predicted_ms`), vLLM per-request `metrics`, or stream-estimated timing markers across NDJSON/SSE/JSON responses, commits once per request, tags the row with `engine` (`"ollama"` | `"radiance"` | `"llamacpp"` | `"vllm"` | `"strata"` | `"magnitude"`), deduplicates by `request_id`, and stores it in SQLite. Magnitude's hybrid proxy routes the same endpoint to local models or cloud providers, so only local traffic is recorded: codex hybrid rows require a local marker (`*_icn_` response ids, `magnitude-local/` models, or native timings) and claude-code hybrid rows require Magnitude's placeholder-credential request hint, an `anthropic-local/` model, native timings, or a non-`claude-` model; cloud pass-throughs stream through without a row. Magnitude's web UI chats arrive through the Effect-RPC `/rpc` endpoint (the UI's `WatchChat` NDJSON subscription frames carry `ChatUpdate` messages whose completed assistant messages hold `end.usage`/`end.timings`), so TokenFlow inspects Magnitude `/rpc` responses and records each completed UI chat message once.

### Claude, Codex, Copilot, Antigravity, Gemini, and OpenCode transcript path

Six independent parser workers index local history every 60 seconds (30 seconds while indexing is in progress). The Claude worker scans `projects/` and `transcripts/` under the configured Claude directory (`~/.claude` or `CLAUDE_CONFIG_DIR`), merges split assistant usage records for the same message, excludes synthetic/error records, and prices turns with the bundled Claude price table. The Codex worker scans `sessions/` and `archived_sessions/` under the configured Codex directory (`~/.codex` or `CODEX_HOME`), derives per-turn input/output/cached/reasoning tokens from cumulative rollout counters, and keeps per-file state so resumed or archived sessions are not double-counted. The Copilot worker discovers VS Code-family `chatSessions` files (Code, Insiders, VSCodium; Cursor excluded), `~/.copilot` CLI/Desktop session state and SQLite stores, and any optional OpenTelemetry JSONL, applies mutation lines to a running file-scan state, emits one `copilot_turns` row per turn (input/output/cache-read/cache-write/reasoning tokens, USD cost, premium multiplier, project and session keys), and stores per-file state so resumed, rotated, or archived sessions are not double-counted. The Antigravity worker indexes the Antigravity conversation stores, and the Gemini worker scans `~/.gemini` (`GEMINI_CLI_HOME`) `tmp/` chat and `session-*` JSON/JSONL files; both call `mark_dirty()` when history changes. The OpenCode worker opens the local `opencode.db` SQLite store strictly read-only, indexes per-provider session history (v2/v1 source kinds), excludes Claude Code turns so they are not double-counted against the Claude tab, and calls `mark_dirty()` when history changes.

When exact limits are enabled, the Claude worker reuses Claude Code's existing sign-in token to read the Anthropic usage endpoint, and the Codex worker reuses `auth.json` to read ChatGPT backend usage windows and reset credits. The Copilot limits worker optionally polls GitHub's `/copilot_internal/user` (and related) endpoints using a Device-Flow sign-in token stored in the OS keychain (auto-enabled on sign-in), recording named quota windows, reset dates, and plan/login state; it throttles to once per 30 seconds on manual refresh. The Copilot billing worker optionally polls the enhanced-billing usage endpoints (`ai_credit` and `premium_request`) with a Fine-Grained billing PAT — also stored in the OS keychain with per-host namespacing — persisting one credit-balance sample per poll plus bounded daily backfill samples; when only sign-in is configured, a quota-derived estimate is persisted instead. The Antigravity quota worker resolves weekly windows with RPC → `agy` CLI → OAuth precedence (quota traffic stays on localhost/CLI), and the Gemini quota worker polls Google's Code Assist `v1internal` endpoints using CLI credentials or TokenFlow's stored Google sign-in. The OpenCode Go limits worker polls opencode.ai's Zen usage endpoint (with a browser User-Agent, because Cloudflare rejects non-browser client signatures with Error 1010), treating `403 EntitlementError` and a null Go-status response as the valid "no Go plan" states rather than failures; the OpenCode Zen billing worker polls the Console billing endpoint with the saved Console session cookie, persisting one prepaid pay-as-you-go balance sample per poll — a `$0.00` balance is a valid, always-visible sample. TokenFlow's Google sign-in uses the official desktop OAuth clients over a PKCE loopback redirect against `accounts.google.com`; TokenFlow-managed tokens live in the OS keychain, while the shared Antigravity login entry is read read-only and never copied or refreshed. All of these calls are opt-in, respect the configured poll interval, and store normalized samples/state in SQLite.

### DeepSeek balance path

A background worker polls `api.deepseek.com` at configured intervals (default 15 minutes) only when the `deepseek_enabled` setting is on and a DeepSeek API key is configured; turning the setting off retains the saved key but stops all balance requests, and `DashboardSummary.deepseek_configured` follows the same gate. One row per currency is stored in the `deepseek_sync` table with success and error timestamps. HTTPS is enforced unless the base URL is loopback. The last error is surfaced in Settings.

### OpenRouter balance path

A background worker polls OpenRouter's `/api/v1/key` and `/api/v1/credits` endpoints concurrently at configured intervals (default 15 minutes) only when the `openrouter_enabled` setting is on and an OpenRouter API key is configured; turning the setting off retains the saved key but stops all balance requests, and `DashboardSummary.openrouter_configured` follows the same gate. One combined sample per poll — credits, key limits, BYOK-included spend, and per-window usage — is stored in the `openrouter_balances` table with success and error timestamps in `openrouter_sync`. Either endpoint answering is enough for the poll to succeed; only when both fail is the failure recorded and returned, with auth rejections and rate limits classified from the pair's statuses. HTTPS is enforced unless the base URL is loopback. Balance samples older than 90 days are pruned by the shared maintenance. The last error is surfaced in Settings.

### UI and event path

The core owns all data. Both windows consume the single `core-snapshot` event and the `refresh_core` command through the `useCoreSnapshot` hook. The dashboard displays local-proxy totals, today's streak, model breakdown, 365-day series, recent requests, provider cards (DeepSeek and OpenRouter balances plus Claude, Codex, Copilot, Antigravity, Gemini, and OpenCode usage and limits), and proxy status. The tray-anchored metrics panel shows live local input/output/cache numbers plus DeepSeek, OpenRouter, and coding-agent blocks (Claude, Codex, Copilot, Antigravity, Gemini, and OpenCode), and Open/Quit actions. There is no UI polling: the core pushes snapshots on change, and a hidden window buffers the latest value so a reveal is instant. Mock mode is available for `npm run dev` without Tauri.

The Models card exposes a **Manage** dialog. It loads the full recorded-model catalog lazzy through `get_model_catalog`, and delete/merge actions run through core commands in single SQLite transactions. Both actions mark the snapshot dirty and rebuild immediately; the UI only renders the resulting `core-snapshot`. Day-detail invalidation uses an explicit mutation key because the previous `todayRequests` key does not change when older history is edited.

The dashboard's activity calendar supports a **day drill-down**. The selected day is owned by the `Dashboard` page (it defaults to today and is always present — never nullable). Clicking a non-future day, navigating months, or pressing "Today" updates the selection; month navigation re-anchors the selection to the same day-of-month in the new month, clamped to the month length and to today for the current month. The selected day drives a lazy `get_day_usage_detail` command (through the `useDayUsageDetail` hook) that returns a 24-bucket, per-model hourly breakdown for that day; this payload is computed on demand and is deliberately **not** part of `DashboardSummary`, so the snapshot and widget payloads are unchanged. The detail panel and the Models card share a single model-color map built once per snapshot so a model's color is identical in both. The DeepSeek balance chart re-anchors its Day/Week/Month ranges to the selected day rather than "now".

## Storage model

TokenFlow uses a single shared SQLite connection in WAL mode behind a `Mutex`. Writes occur via `spawn_blocking` to avoid blocking the stream reactor. The connection has `busy_timeout` set, `synchronous = NORMAL`, and embedded migrations manage schema evolution. Local proxy rows live in `ollama_logs`, where a unique index on `request_id` ensures deduplication via `INSERT OR IGNORE`. Claude and Codex history live in `claude_turns` and `codex_turns`, with per-file indexing state (`claude_file_state`, `codex_file_state`), limit samples, latest limit windows, and sync state; GitHub Copilot history lives in `copilot_turns` and `copilot_file_state`, with limit samples (`copilot_limits_samples`), latest limit windows (`copilot_limit_windows`), limits state (`copilot_limits_state`), sync state (`copilot_sync`), credit balances (`copilot_credit_balances`), and billing sync state (`copilot_billing_sync`); Antigravity and Gemini history live in `antigravity_turns` and `gemini_turns` with per-file state (`antigravity_file_state`, `gemini_file_state`), limit samples (`*_limits_samples`), latest limit windows (`*_limit_windows`), limits state (`*_limits_state`), and sync state (`*_sync`); OpenCode history lives in `opencode_turns` with per-file state (`opencode_file_state`), limit samples (`opencode_limits_samples`), latest limit windows (`opencode_limit_windows`), limits state (`opencode_limits_state`), sync state (`opencode_sync`), credit balances (`opencode_credit_balances`), and billing sync state (`opencode_billing_sync`); OpenRouter balance samples live in `openrouter_balances` with sync state (`openrouter_sync`); transcript rows use provider-specific dedup keys. Local-day grouping uses `date(created_at, 'unixepoch', 'localtime')` with DST-safe boundaries. Cached-input token modeling tracks `prompt_eval_cached_count` and computes `uncached_input = prompt_eval_count - prompt_eval_cached_count`, with `cache_hit_rate = cached / total` clamped to prevent rates above 100%.

Model cleanup mutates `ollama_logs` scoped by `(engine, model)`; `request_id` and its unique index are never changed. A bulk mutation runs a best-effort `PRAGMA wal_checkpoint(TRUNCATE)`; no `VACUUM` is performed.

## Security and privacy model

- **Loopback-restricted CORS (LAN origins opt-in)**: The proxy allows missing `Origin` (native clients), `tauri://` origins, and loopback HTTP/HTTPS origins by default. RFC 1918 private-LAN and link-local origins are allowed only when the user enables LAN exposure. The proxy binds to `127.0.0.1` by default and to `0.0.0.0` only when LAN exposure is on. It has no authentication, so LAN exposure should only be used on trusted networks.
- **OS keychain with legacy migration**: The DeepSeek and OpenRouter API keys are stored via `keyring` 3 (macOS Keychain, Windows Credential Manager, Linux Secret Service). Environment variables take precedence and are never persisted. On startup, legacy plaintext SQLite rows are migrated to the keychain with read-back verification, then scrubbed with `secure_delete`, WAL checkpoint, and `VACUUM`. If the keychain is unavailable, the legacy key continues working with a Settings warning and retry action. Saving fails closed — no SQLite fallback is created.
- **Local transcript access**: Claude, Codex, Copilot, Antigravity, Gemini, and OpenCode parsers read only the configured transcript/session directories (OpenCode's local `opencode.db` strictly read-only). Transcripts and sessions stay on disk and are never uploaded.
- **Opt-in provider limit checks**: Claude, Codex, Copilot, Antigravity, Gemini, and OpenCode limit workers run only when enabled and detected, and reuse the CLIs' existing sign-in tokens or TokenFlow's own stored sign-in. TokenFlow does not write or copy those credentials; the shared Antigravity IDE/CLI keychain entry is read read-only for detection and never modified. The Copilot billing worker stores only a Fine-Grained PAT in the OS keychain (per-host namespacing) and is read fresh for every poll; raw responses are truncated and never logged with the token. The OpenCode billing worker stores only a Go API key and a Zen Console session cookie in the OS keychain; the cookie is read fresh for every poll and is never logged with the token. The OpenRouter worker stores only the API key in the OS keychain and reads it fresh for every poll.
- **No telemetry**: Usage data is not collected beyond what is necessary for local display.
- **Streamed request bodies**: Request bodies are streamed straight to the upstream engine instead of being buffered, so large multimodal payloads (Radiance servers default to a 512 MiB cap) never consume TokenFlow heap memory.
- **Hop-by-hop header filtering**: Both request and response headers strip `Content-Length`, `Accept-Encoding`, `Connection`, and other hop-by-hop headers, except `Host`, which is preserved for Strata and Magnitude — Strata's Origin/Host guards compare the browser `Origin` to `Host` for its UI and control endpoints (stripping it caused 403s from the proxied UI), and Magnitude's `admitsRequestHost`/`isSameOrigin` guards do the same; other engines keep `Host` stripped. `Origin`, `Authorization`, `x-api-key`, and Anthropic headers (`anthropic-version`, `anthropic-beta`) are forwarded unchanged, and request bodies remain streamed. The response body is re-streamed without `Content-Length`. Strata's and Magnitude's `/health` are forwarded to their upstreams instead of being answered by TokenFlow's local health route, and every listener also exposes a local `/__tokenflow/health` alias.

## Design decisions

1. **Tauri owns the async runtime** — `src-tauri/src/main.rs` is a thin entry point. `run()` in `src-tauri/src/lib.rs` uses Tauri's builder, and background work is started with `tauri::async_runtime::spawn` / `tokio::task::spawn_blocking`. No outer `#[tokio::main]`.

2. **Buffered NDJSON and SSE parsing** — `StreamInspector` keeps a byte buffer, drains only complete lines, inspects `data:`-prefixed SSE lines and NDJSON, and flushes the tail when the upstream stream ends. Handles `usage.prompt_tokens` / `usage.completion_tokens` from OpenAI-compatible responses.

3. **Request-ID deduplication** — Every proxied request gets a unique `request_id`. SQLite has a unique index and uses `INSERT OR IGNORE`. The in-memory inspector records only once.

4. **Shared SQLite connection with WAL** — One `Db` behind a `Mutex`; WAL mode; `busy_timeout`; `synchronous = NORMAL`; explicit `cache_size` (~1 MiB) and `journal_size_limit` (8 MiB) bounds; `spawn_blocking` for writes; embedded migrations configured at startup. Every DeepSeek poll cycle also runs storage maintenance (`Db::run_maintenance`): DeepSeek and OpenRouter balance samples older than 90 days are pruned and the WAL is truncated. `clear_usage_data` truncates the WAL immediately after its bulk delete.

5. **Hop-by-hop header filtering and streamed bodies** — Strip hop-by-hop headers both directions; remove `Content-Length`, `Accept-Encoding` from requests; keep `Host` stripped for every engine except Strata and Magnitude, whose Origin/Host guards compare the browser `Origin` to `Host` for their UI and control endpoints (preserved for Strata and Magnitude only); forward `Origin`, `Authorization`, `x-api-key`, and Anthropic headers (`anthropic-version`, `anthropic-beta`) unchanged; remove `Content-Length` from responses (body re-streamed); re-stream response; stream request bodies to the upstream without buffering (no fixed cap); structured 502 on upstream failure.

6. **Live per-engine proxy rebind with status** — The proxy supervisor owns one listener per enabled engine and rebuilds each router on every rebind. Saving a changed port, upstream URL, or LAN exposure signals the supervisor; it drains only the affected engine's listener gracefully (never cutting an in-flight stream) and rebinds it with the new settings, leaving other engines untouched. Bind errors are captured per engine in `ProxyStatus.engines` and surfaced in the sidebar and Settings.

7. **Loopback-restricted CORS (LAN origins opt-in)** — Allow missing `Origin`, `tauri://`, and loopback HTTP/HTTPS origins; RFC 1918 / link-local origins only when LAN exposure is enabled. Not a substitute for auth; the proxy has no authentication.

8. **Multi-currency DeepSeek and OpenRouter polling with sync status** — One row per currency in `deepseek_sync`; success/error timestamps; last error in Settings; HTTPS required except loopback; polling and `deepseek_configured` are gated by the `deepseek_enabled` toggle (the saved key is retained when it is off). OpenRouter mirrors the pattern: one combined credits/limits/spend sample per poll in `openrouter_balances`, success/error timestamps in `openrouter_sync`, HTTPS required except loopback, and the same `openrouter_enabled` gate retains the saved key when it is off.

9. **OS keychain with legacy-key migration** — `keyring` 3: macOS Keychain, Windows Credential Manager, Linux Secret Service. Env var precedence; legacy SQLite migration with read-back verification; `secure_delete` + WAL checkpoint + `VACUUM`; fail closed; retry action in Settings.

10. **Explicit Tauri capabilities** — Minimal capability set: show, hide, close, focus, drag, always-on-top, positioning, monitor size, shell-open, core events. Tray built in Rust, so no tray permission exposed to webview.

11. **Platform-specific tray and widget lifecycle** — Windows/macOS native two-action menu (Show Widget, Quit). Linux `ksni` SNI with `Activate`, `SecondaryActivate`, DBusMenu, registered under the D-Bus unique connection name so every process image (including the PID-preserving idle recycle) is a fresh item. Double-click opens widget; single-click opens menu. Widget stores `(x, y)` activation hint and opens on the monitor owning the tray icon; does not use stale XWayland cursor position.

12. **Save-applies semantics** — A settings save takes effect immediately: the proxy rebinds in place when its configuration changed, provider refreshes run with the new settings, and every background worker subscribes to a settings-generation watch channel so poll-interval changes reschedule the current sleep and config-directory changes rescan immediately. The editor tracks a dirty baseline, shows a pinned unsaved-changes bar with Save/Discard, and warns before navigating away with pending changes; unsaved edits persist while moving between the Settings sections (General / Local AI / Frontier AI share one form), so the prompt only fires when leaving Settings entirely. `SettingsView.restart_required` remains a fallback for a listener that has not finished draining.

13. **Typed dashboard contract and browser mock mode** — One typed dashboard command/DTO with totals, today, streak, model breakdown, 365-day series, recent requests, balance, provider snapshots, and proxy status. Deterministic mock for `npm run dev` without Tauri.

14. **Local-day timezone handling** — Store UTC epoch seconds; group with `date(created_at, 'unixepoch', 'localtime')`; local midnight boundaries; DST-safe streak calculation.

15. **Cached-input token modeling** — Migration `0002_cached_prompt_tokens.sql` adds `cached_prompt_tokens`. `uncached_input = prompt_eval_count - prompt_eval_cached_count`; `cache_hit_rate = cached / total`; clamp malformed data; surfaces in dashboard, tray, model rows, recent-request table.

16. **Core-owned snapshot with a single rebuild path** — `snapshot.rs` is the only place that builds a `DashboardSummary`. Producers (proxy, Claude/Codex/Copilot/Antigravity/Gemini/OpenCode parsers, provider workers, refresh coordinator, settings, clear-data) call `mark_dirty()` and never read the database for display. A `Notify`-driven scheduler coalesces bursts with a 400ms debounce, and a 60s heartbeat rebuilds only on a local date or UTC-offset change so the "today" bucket stays correct across midnight and DST. `mark_dirty()` also bumps a dirty sequence, and a rebuild records the sequence it observed before reading the database; the scheduler skips its trailing rebuild when an explicit rebuild (for example the one behind a manual refresh) already covered every pending signal. This makes a manual refresh exactly one `db.snapshot()` scan and one broadcast instead of two. The rebuild runs `db.snapshot()` on `spawn_blocking`, assigns a monotonic `revision`, fills `proxy`, stores an `Arc<DashboardSummary>`, and broadcasts it. The UI discards any event whose `revision` is not newer than its current one.

17. **Single-flight provider refresh coordinator** — `RefreshCoordinator` (async `Mutex` + per-provider timestamps) is acquired by the DeepSeek worker, the OpenRouter worker, the Claude limits worker, and `refresh_core`. A manual refresh performs at most one network call per provider and skips if that provider refreshed within the last 2s, so double-clicks and two open windows do not duplicate requests. Codex limit refreshes are independently throttled to once per 30 seconds. `refresh_core` always returns a valid `RefreshResult` with any DeepSeek or OpenRouter failure surfaced as a non-fatal error (`deepseekError` / `openrouterError`).

18. **Lazy windows: Linux suspends renderers; other platforms destroy windows** — Both windows are declared with `"create": false` in `tauri.conf.json`. `windows.rs::ensure_window` creates a window on demand from its config (serialized by `window_lock`), so no webview exists until a window is first opened. On Linux, once created, a window and its webview are kept for the app's lifetime: closing the dashboard hides it and calls `WebViewExt::terminate_web_process` to release its ~100 MB renderer, and the next open reloads the page. Hiding the widget suspends its renderer immediately (the hidden window and webview shell are kept for a leak-free reload). Keeping the windows avoids wry 0.57's IPC-handler reference cycle (a closure capturing the `WebView` strongly that is stored on the webview's own `UserContentManager`), which otherwise prevents the `WebView` GObject from finalizing and leaks UI-side memory on every open/close cycle. Windows and macOS still destroy the windows on close and recreate them on demand. The snapshot bridge skips emissions while every window is hidden and skips an individual window that is minimized (it cannot paint; the hook re-syncs on focus), so refresh traffic never parses and buffers snapshots into a renderer that is not on screen. On macOS, `ExitRequested { code: None }` is prevented so the core and tray survive the last window; `Reopen` recreates the dashboard. An explicit quit (`exit(0)` → `code: Some`) is allowed through. Full investigation: [docs/perf/webkit-memory-research.md](docs/perf/webkit-memory-research.md).

19. **Autostart creates zero webviews** — A login launch (`--autostart`) starts the core, tray, proxy, and provider workers with no windows. A manual launch creates and shows the dashboard unless `startMinimized`, and shows the widget only if `showWidgetOnStart` (the one intentional background webview). The tray and proxy stay alive in both cases.

20. **Single data event and command** — The only UI-facing data path is `get_core_snapshot` (initial), the `core-snapshot` event, and `refresh_core`. The legacy `get_dashboard` and `refresh_deepseek_balance` commands are deprecated aliases kept for one release. UI subscriptions to `ollama-usage`, `deepseek-balance`, and `proxy-status` are removed; `emit_metric` and `MetricEvent` are deleted.

21. **Lazy day drill-down, not a snapshot field** — The per-hour day detail is served by a dedicated `get_day_usage_detail` command (`Db::day_usage_detail`) that runs a single grouped query over one local day and builds 24 zero-filled buckets per model in memory. It is kept out of `DashboardSummary` on purpose: the dashboard and widget keep their fixed snapshot payloads, and the detail is fetched on demand by the `useDayUsageDetail` hook, which cancels stale requests and refetches silently when today's request count changes (the refresh key is `totals.todayRequests`, not the snapshot revision, so a DeepSeek-only poll does not re-query the day detail). Day boundaries use `local_midnight`, so hour buckets are always 0–23 and DST edges resolve against local clock time. A single model-color map (built once per snapshot) is shared by the Models card and the detail chart so colors always agree.

22. **Idle memory hygiene** — `memory.rs` runs a 15-minute idle tick that only acts when every window is hidden (the same gate the snapshot bridge uses). It clears the WebKit `WebContext` resource cache (`WebContextExt::clear_cache`) and, on glibc Linux, calls `malloc_trim(0)` to return freed allocator pages to the OS. Linux keeps the window shells and webviews alive for the app's lifetime, so the UI process's resource caches have no natural teardown point; the tick bounds them without ever disturbing a visible window. `malloc_trim` removes glibc's RSS high-water mark left behind by transient IPC/JSON spikes. The WebKit part is a no-op on Windows/macOS, where windows and their caches are destroyed on close.

23. **Optional heap accounting** — the `heap-stats` cargo feature installs a counting global allocator (`heap_stats.rs`) that tracks live bytes, peak bytes, and allocation calls, and logs them every 60s at debug level. It separates "the core's own heap grew" from "GTK/WebKit retained something" during long captures. It is off by default because it adds two atomic operations to every allocation; enable with `cargo run --features heap-stats` and `RUST_LOG=tokenflow=debug`.

24. **Idle core recycle on Linux** — `recycle.rs` re-execs the process when every window has been hidden and the proxy has been quiet for `idle_recycle_secs` (default 60; `0` disables). Widget renderers are torn down immediately on hide, so this window only covers the core's UI-process library working set. This is the only supported way to release the GTK/WebKit/Mesa library working set that the first webview loads into the core process. The decision is gated on `webview_created`, `visible_windows == 0`, `proxy_activity.in_flight() == 0`, and the quiet window; `ProxyActivityGuard` is held for the whole streamed response, so a long Ollama generation can never be cut. The replacement is started with `--recycled` so it skips window creation, and `reap_inherited_children()` clears the pre-exec `WebKitNetworkProcess` before the new image starts WebKit children. `exec` (rather than spawn-and-exit) preserves the Flatpak sandbox and PID, and the proxy rebinds immediately. The WAL is checkpointed before the exec. The tray always registers under the D-Bus unique connection name instead of `ksni`'s PID-derived well-known name: `exec` preserves the PID, and a host that still has the old item cached under that name (GNOME's AppIndicator extension resets it without rebinding the proxy) would drop the icon after the old connection closes; Flatpak also requires the unique name. The teardown and exec run on a plain OS thread, not the Tokio worker: `tauri_plugin_single_instance::destroy` releases the D-Bus name through a blocking zbus connection, which panics with "Cannot start a runtime from within a runtime" when invoked from a Tokio worker.
25. **Native-first throughput with `/v1` stream estimates** — Throughput (`tok/s`) is a time-weighted aggregate of generation decode rate and prefill prompt-processing rate, not a count of rows. The generation rate is `eval_count / (eval_duration / 1e9)`; the prefill numerator is the *uncached* prompt tokens (`prompt_tokens - cached_prompt_tokens`, clamped to zero), divided by `prompt_eval_duration / 1e9`. Native durations come from Ollama's `done` object (`prompt_eval_duration` / `eval_duration`) and are preferred; the OpenAI-compatible `/v1` endpoints do not report per-request prefill or eval timings, so for `/v1` *streaming* responses the rate is *estimated* from stream timing (time-to-first-content as a prefill lower bound, first-to-last content chunk as the generation span) and marked approximate. Native and estimated values are stored (`timing_source = 'native' | 'estimated'`) and aggregated **separately** and are never blended into one weighted average. `/v1` non-streaming requests and any request without a `usage` chunk record no timing. The per-model Speed tab uses a lazy `get_model_performance` command that returns *every* distinct recorded model (not just the snapshot's top-12). The overall Model speed card uses a separate lazy `get_speed_summary(since, until)` command driven by a Day/Week/Month selector anchored to the activity calendar's selected day (mirroring the DeepSeek balance chart), so its window is dynamic rather than a fixed snapshot range. Existing history has no timings, so coverage (the fraction of requests that reported a duration) is surfaced alongside the rate; the estimate is intentionally approximate and requires streaming plus a usage chunk.

26. **Request-history CSV export** — The Recent Requests card offers an Export affordance that returns *all* matching `ollama_logs` rows (not just the visible 15) as one CSV. Three lazy commands back it: `get_request_filter_options` (distinct models/endpoints), `count_requests` (live match count plus the resolved `[since, until)` window), and `export_requests` (writes the CSV). All three resolve the same `RequestFilters` through a single shared `resolve_request_filters` + `request_where` pair in `db.rs`, so the count and the exported rows can never diverge. Periods are local calendar windows (date, Sunday-start week, calendar month) built from `local_midnight`, so DST edges resolve against local clock time; `All` is `None`/`None` (never `i64::MAX`, which would lose precision in JS). Models/endpoints are exact `IN` matches where an empty list means "all"; a fully-selected list is normalized to empty in the UI. The same export dialog can also export Claude, Codex, Copilot, Antigravity, Gemini, and OpenCode turn history from their transcript tables, with source-specific columns. The CSV is generated in Rust (`csv` crate, RFC-4180, UTF-8 BOM, newest-first) and saved to the user's Downloads directory (inside a `TokenFlow` subfolder) with a timestamped, filter-aware name — no file-dialog or fs plugin is involved. In a plain browser (and the website demo) the same CSV string is built in memory and downloaded via a Blob, returning a synthetic result so the success UI renders identically. The export holds the single DB mutex for the whole stream; at expected volumes that is sub-second.

27. **Claude and Codex transcript tracking** — Two independent parser workers index local JSONL history on a 60s cadence (30s while indexing). The Claude parser scans `~/.claude/projects` and `~/.claude/transcripts`, merges split usage records for the same message, skips synthetic/error records, handles advisor iterations and subagent files, and prices turns against a bundled Claude price table. The Codex parser scans `~/.codex/sessions` and `archived_sessions`, normalizes cumulative token ticks per rollout, and keeps per-file state so resumed or archived sessions are not double-counted. Both store turns in SQLite and call `mark_dirty()` when history changes. Exact subscription limits are opt-in: the Claude limits worker reuses Claude Code's existing sign-in token to read Anthropic's usage endpoint, while the Codex limits worker reuses `auth.json` to read ChatGPT backend usage and reset credits. Transcripts are never uploaded, and limit requests only run when the integration is enabled and detected.

28. **Multi-engine local proxy (Ollama + Radiance + llama.cpp + vLLM + Strata + Magnitude)** — Each local engine (`LocalEngine::Ollama`, `LocalEngine::Radiance`, `LocalEngine::LlamaCpp`, `LocalEngine::Vllm`, `LocalEngine::Strata`, `LocalEngine::Magnitude`) gets an independent Axum listener with its own upstream URL, proxy port, and enable toggle; Ollama is enabled by default (`http://127.0.0.1:11434` upstream, port `11435`), while Radiance, llama.cpp, vLLM, Strata, and Magnitude ship disabled by default (Radiance: `http://127.0.0.1:8000` upstream, port `11436`; llama.cpp: `http://127.0.0.1:9931` upstream, port `11437`; vLLM: `http://127.0.0.1:8000` upstream, port `11438` — sharing Radiance's default upstream port `8000`, so only one of the two servers can bind it at a time; Strata: `http://127.0.0.1:8080` upstream, port `11439`; Magnitude: `http://127.0.0.1:10100` upstream, port `11440`). The `llama-server` and `llama serve` launchers run the same HTTP server with identical endpoints and response schemas, so both are covered by the single llama.cpp engine identity. Settings validation checks every engine pair and rejects identical proxy ports across engines and any proxy port that matches a loopback upstream port; Strata's and Magnitude's loopback upstream ports `8080` and `10100` are reserved only while the respective engine is enabled (`strata_enabled` / `magnitude_enabled`), so existing configurations are unaffected while either engine is off. Request rows are tagged with `engine` (`"ollama"` | `"radiance"` | `"llamacpp"` | `"vllm"` | `"strata"` | `"magnitude"`), the snapshot carries ordered per-engine statuses (`ProxyStatus.engines`, ordered `[ollama, radiance, llamacpp, vllm, strata, magnitude]`), and the UI shows engine badges plus per-engine filters in Local Models, Recent Requests, Day Detail, Manage Models, and the CSV export dialog. Saving a settings change rebinds only the affected engine.

29. **Date-range model usage and performance** — The Models card and the model plot card share one Day / Week / Month / All time selector (windows anchored to the activity calendar's selected day via `src/lib/chartRange.ts`). All time renders the fixed-range snapshot list; scoped ranges fetch on demand through the lazy `get_model_usage_range(since, until)` and `get_model_performance(since, until)` commands (driven by the `useModelUsageRange` / `useModelPerformance` hooks, which cancel stale requests), and speed rows reflect models active in the selected window. The selector is deliberately not part of `DashboardSummary`, so the snapshot and widget payloads are unchanged.

30. **GitHub Copilot tracking** — GitHub Copilot is a third coding agent alongside Claude and Codex. The parser (`copilot/parser.rs` + `vscode.rs` / `cli.rs` / `otel.rs`) indexes VS Code-family `chatSessions` JSONL (Code, Insiders, VSCodium; Cursor excluded), `~/.copilot` CLI/Desktop session state and SQLite stores, and optional OpenTelemetry JSONL, emitting one `copilot_turns` row per turn (input/output/cache-read/cache-write/reasoning tokens, USD cost, premium multiplier, project/session keys) with cross-source dedup (±20 ms per session) and per-file state so resumed or archived files are not double-counted. Exact quota limits are opt-in: a Device-Flow sign-in (auto-enabled on sign-in, validated against a strict https+host+path scheme before opening the browser) is stored in the OS keychain per host and polled against `/copilot_internal/user` for usage windows, reset dates, and plan/login state on the configured interval (default 5 minutes). An optional Fine-Grained billing PAT drives the enhanced-billing poller (`copilot_billing.rs` + `copilot_pricing.rs`), which queries `ai_credit` and `premium_request` SKUs and persists one credit-balance sample per poll plus bounded daily backfill samples; when only sign-in is configured, a quota-derived estimate is persisted instead. Transcripts and sessions never leave the machine, and the PAT is never persisted — read fresh from the keychain for every poll.

31. **llama.cpp engine support** — llama.cpp is a third local engine with the same listener model as Ollama and Radiance: an independent loopback proxy listener (default `127.0.0.1:11437`, disabled by default) that forwards requests unchanged to a configurable upstream (default `http://127.0.0.1:9931`; both the `llama-server` and `llama serve` launchers default to this port and share one engine identity). Token accounting follows the documented llama.cpp semantics through the existing parser: prompt context volume is `usage.prompt_tokens`, falling back to `prompt_n + cache_n` when `usage` is absent; cache hits are `usage.prompt_tokens_details.cached_tokens` or `timings.cache_n`; and the native `/completion` `tokens_cached` field — KV slot residency, not a prompt-cache hit — is never recorded as cache hits. Captured rows carry `engine = "llamacpp"`.

32. **vLLM engine support** — vLLM is a fourth local engine with an independent loopback proxy (default `127.0.0.1:11438`, disabled by default) forwarding to a configurable upstream (default `http://127.0.0.1:8000`, vLLM's default; Radiance shares this default upstream port, so only one server can bind it at a time). Token accounting follows vLLM's OpenAI-compatible schema: `usage.prompt_tokens` includes cached tokens; `usage.prompt_tokens_details.cached_tokens` is the prefix-cache hit subset and is only emitted when vLLM runs with `--enable-prompt-tokens-details`. Streaming usage is only emitted when the client sends `stream_options.include_usage=true` or the server runs `--enable-force-include-usage`. The Responses API reports `usage.input_tokens_details.cached_tokens`. Optional per-request `metrics` (server flag `--enable-per-request-metrics`) provide native timings: `time_to_first_token_ms - queue_time_ms` maps to prompt-eval time and `generation_time_ms` maps to decode time. Rows carry `engine = "vllm"`.

33. **Strata engine support** — Strata is a fifth local engine with an independent loopback proxy (default `127.0.0.1:11439`, disabled by default) forwarding to a configurable upstream (default `http://127.0.0.1:8080`, Strata's default server port). Rows carry `engine = "strata"`. Unlike the other engines, Strata serves its own web UI from `/` and exposes CLI/telemetry/control endpoints alongside its APIs, so TokenFlow adds three compatibility rules: (a) `/health` is forwarded to Strata instead of being answered by TokenFlow's local health route (other engines keep local `/health`; every listener also exposes local `/__tokenflow/health`); (b) the client `Host` header is preserved for Strata requests because Strata's `_own_page`/`_foreign_origin` guards require `Origin` host:port to equal `Host` (or an entry in Strata's `trusted_origins`) for `/settings`, `/config`, `/load`, `/unload`, and `/slots/*` — stripping `Host` caused 403s from the proxied UI; `Origin` is never rewritten and no `X-Forwarded-*` headers are added; (c) `StreamParser` inspects only inference endpoints (`/v1/chat/completions`, `/v1/completions`, `/v1/responses`, `/v1/messages`, `/v1/v1/messages`, `completion`/`infill`, embeddings/rerank/classify/images, `/api/*` inference paths), so UI assets, telemetry, status, and control responses stream without buffering or false rows. Strata's OpenAI Chat/Completions and Responses responses carry top-level `timings` in llama.cpp names (`cache_n`, `prompt_n`, `prompt_ms`, `predicted_n`, `predicted_ms`; streamed Responses `response.completed`/`response.incomplete` events carry top-level `timings`), mapped to `TimingSource::Native`; Anthropic responses carry no `timings` and use stream estimates. Usage accounting: OpenAI `usage.prompt_tokens` / `completion_tokens` / `prompt_tokens_details.cached_tokens` (streaming usage emitted only with `stream_options.include_usage`, split into a final `choices: []` chunk before `[DONE]`; `timings` fallback supplies counts when usage is absent); Responses `usage.input_tokens` / `output_tokens` / `input_tokens_details.cached_tokens`; Anthropic `message_start`/`message_delta`/non-stream usage where full prompt = `input_tokens + cache_read_input_tokens + cache_creation_input_tokens`. Request bodies remain streamed (Strata supports chunked bodies), and SSE `: keep-alive` comments / `event:` lines pass through with parser handling unchanged. The built-in web UI at `http://127.0.0.1:11439/` (Chat / Monitor / Settings, including Load/Unload controls), Strata CLI (`strata status --url http://127.0.0.1:11439`), and the desktop app's external inference backend API work through the proxy; the desktop app's separate host bridge `/api/native/*` is not proxied. Strata API keys are pass-through only (`Authorization` / `x-api-key` unchanged; never stored or injected); if Strata runs with `STRATA_API_KEY` / `--api-key` / `--new-key`, users enter the same key in the Strata UI and send it from clients/CLI. `localhost` and IP hosts work directly, while custom hostnames need Strata's `allowed_hosts`/`trusted_origins` (or an API key for `/v1/*`). Settings validation reserves Strata's loopback upstream port `8080` only while `strata_enabled` is true, so existing configurations are unaffected while Strata is off. Cross-origin access remains governed by both TokenFlow's CORS policy and Strata's own origin/host rules: external browser origins must be added to Strata's `trusted_origins` for control endpoints (and `allowed_hosts` for custom hostnames); Strata's `cors_origins` does not cover control endpoints. A future TokenFlow-wide allowed-origins feature must account for this (engine-aware policy or explicit user guidance) rather than assuming TokenFlow CORS unlocks Strata controls.
34. **Magnitude engine support** — Magnitude is the sixth local engine with an independent loopback proxy (default `127.0.0.1:11440`, disabled by default) forwarding to a configurable upstream (default `http://127.0.0.1:10100`, Magnitude's default server port). Rows carry `engine = "magnitude"`. Like Strata, Magnitude serves its own web UI and control plane from the same server, so TokenFlow applies Strata's two compatibility rules: `/health` is forwarded to upstream instead of being answered by TokenFlow's local health route, and the client `Host` header is preserved because Magnitude's `admitsRequestHost`/`isSameOrigin` guards compare `Origin` to `Host`. The stream parser inspects only the `/inference/*` API surface (OpenAI `/inference/v1/chat/completions`, `/inference/v1/completions`, `/inference/v1/responses`; Anthropic `/inference/anthropic/v1/messages`; Hermes local-only proxies; and the codex/claude-code hybrid proxies), while the root UI, `/inference` model listing, `/rpc`, `/auth/*`, `/health`, and `count_tokens` pass through without inspection. Magnitude's hybrid proxies can route the same endpoint to a local model or to a cloud provider, so `StreamParser::commit` records only local traffic: codex hybrid rows require a local marker (`*_icn_` response ids, `magnitude-local/` models, or native timings), and claude-code hybrid rows require Magnitude's placeholder-credential request hint (empty or `magnitude`-containing `x-api-key`/`authorization`), an `anthropic-local/` model alias, native timings, or a non-`claude-` model — cloud Anthropic models always start with `claude-`, so an unknown model without other markers is not local. Magnitude's OpenAI/Responses responses carry llama.cpp-named `timings` mapped to `TimingSource::Native`; Anthropic usage is disjoint (`input_tokens` / `output_tokens` / `cache_read_input_tokens` / `cache_creation_input_tokens`, full prompt = sum of the three input fields). Launch with `magnitude serve`; settings validation reserves the loopback upstream port `10100` only while `magnitude_enabled` is true, so existing configurations are unaffected while Magnitude is off. Magnitude's web UI chats are recorded too: the UI streams chat updates through the Effect-RPC `/rpc` endpoint (NDJSON `WatchChat` subscription frames; `ChatUpdate` — wire discriminator `type`, not `_tag` — → assistant message `end.usage`/`end.timings` + `model`), so TokenFlow inspects Magnitude `/rpc` responses and records each completed assistant message once, keyed by a deterministic `magnitude-ui:<message id>` request id so snapshot replays, `changed` re-emissions, and reconnects deduplicate against the unique request-id index; non-chat RPC calls (chat lists, model management, keepalives) yield no rows, and only Magnitude gets a parser for `/rpc`. UI chats must go through TokenFlow's listener (`http://127.0.0.1:11440/`) to be recorded; requests sent directly to Magnitude (`10100`) bypass the proxy.

35. **Model name standardization** — Engine-reported model identifiers are recorded as their last path segment (the part after the final `/`) for every local engine: Magnitude's `hf:nvidia/NVIDIA-Nemotron-3.5-Bolt-E4B-4GB/Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf` becomes `Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf`, vLLM's `Qwen/Qwen3-0.6B` becomes `Qwen3-0.6B`, Magnitude's `magnitude-local/…` / `anthropic-local/…` aliases lose their prefix, and names without `/` (Ollama tags, Radiance names) are unchanged; a name whose last segment is empty (trailing `/`) keeps the original. `short_model_name` (`models.rs`) normalizes at row construction in the proxy (`StreamParser::commit` for the HTTP proxy engines and Magnitude's `/rpc` chat channel) and again in `Db::insert_ollama_log` as the single DB choke point; `merge_models` targets and `normalize_model_refs` names are normalized the same way, so merge/delete lookups stay consistent. Hybrid local-only filtering still sees the raw model id (`magnitude-local/` etc.) before normalization. Migration `0008_short_model_names.sql` rewrites existing `ollama_logs.model` rows with `substr(model, length(rtrim(model, replace(model, '/', ''))) + 1)`, skipping rows whose suffix would be empty.

36. **Antigravity and Gemini frontier providers** — Antigravity and Gemini join Claude, Codex, and Copilot as coding agents with the same local-transcript + opt-in-limit model. `antigravity/` and `gemini/` index their local stores (Antigravity conversation stores; Gemini `~/.gemini`/`GEMINI_CLI_HOME` `tmp/` chats and `session-*` JSON/JSONL) into `antigravity_turns`/`gemini_turns`. Quota: Antigravity resolves RPC → `agy` CLI → OAuth precedence (localhost/CLI only); Gemini polls Google Code Assist `v1internal` endpoints. Sign-in: a shared Google OAuth PKCE loopback flow (`google_oauth.rs`) uses the official desktop clients bundled with the Antigravity app and the open-source Gemini CLI; TokenFlow-managed tokens are stored in the OS keychain, and the Antigravity CLI/IDE/App shared login entry is read read-only and never copied, written, or refreshed. Disabling a provider clears its stored errors and forces `not_configured`; Gemini sign-out wipes only Gemini rows and never touches Antigravity.

37. **OpenCode frontier provider** — OpenCode joins Claude, Codex, Copilot, Antigravity, and Gemini as a coding agent with a local-transcript + opt-in-limit model, and additionally a pay-as-you-go balance scope. The parser (`opencode/parser.rs` + `opencode/credentials.rs`) opens the local `opencode.db` SQLite store strictly read-only (`SQLITE_OPEN_READ_ONLY` + `busy_timeout` + `query_only`, with an immutable fallback) — it never writes to or creates WAL files for it, because OpenCode owns writes and a concurrent writer could corrupt or lock their DB. It indexes per-provider session history across both v2 and v1 source kinds and excludes Claude Code turns so they are not double-counted against the Claude tab. Go quota: the limits worker polls opencode.ai's Zen usage endpoint with a browser User-Agent (Cloudflare rejects non-browser client signatures with Error 1010), and treats `403 EntitlementError` and a null Go-status response as the valid "no Go plan" state rather than errors. Zen balance: the billing worker polls the Console billing endpoint with the saved Console session cookie, persisting one prepaid pay-as-you-go USD sample per poll — a `$0.00` balance is a valid, always-visible sample. Credentials: a Go API key and a Zen Console session cookie are stored in the OS keychain, read fresh for every poll, and never logged with the token; transcripts and sessions never leave the machine.

38. **Diagnostic log export** — The rotating log maintained by `logging.rs` (`<app_data_dir>/logs/tokenflow.log`, 2 MiB active cap + one `tokenflow.log.1` backup, lines prefixed with RFC3339 UTC timestamps) doubles as the source for the Export Logs UI: the `export_logs` command (backed by `logs.rs`) validates `minutes` against the fixed set {10, 20, 30, 45, 60}, reads the backup first (older events) then the active file — retrying once on `NotFound` to survive a rotation rename — keeps whole events whose header timestamp is at or after `now - N minutes`, folds timestamp-less continuation lines into their preceding event, and writes raw UTF-8 text to `<Downloads>/TokenFlow/logs/tokenflow-logs_<yyyymmdd-hhmmss>_<N>min.txt` through the same `resolve_export_dir` + `unique_export_path` helpers as the CSV export (no file-dialog plugin involved). The result carries `since`, the unix second of the earliest included event, so the UI reports the range actually covered rather than the requested window; a quiet app or a short-running one still exports successfully with a smaller range. The reusable `LogExportSection` component (dropdown + export + copy-path result) renders on the About page and in General settings; in the browser demo there is no client-side log file, so the export fails with a clear desktop-only error instead of mocking success, and the sibling website demo `api.ts` needs a matching `exportLogs` mock added (via `npm run demo:sync`).

## Technology stack

- **Framework**: Tauri 2, React 18, TypeScript, Vite, Tailwind CSS, Framer Motion
- **Backend**: Rust with `rusqlite` (bundled SQLite), `axum` (multi-engine local proxy), `reqwest` + `rustls` (DeepSeek/OpenRouter/Claude/Codex/Copilot/Antigravity/Gemini/OpenCode workers), `keyring` 3 (OS credential store for DeepSeek, OpenRouter, GitHub Copilot, Antigravity/Gemini Google tokens, OpenCode Go key / Console cookie, and legacy-key migration)
- **Stream parsing**: Custom buffered NDJSON + SSE parser in `proxy.rs`
- **Events**: A single `core-snapshot` Tauri event carries the core-owned `DashboardSummary`; `widget-shown` / `widget-hidden` tell a hidden window to sync. No UI-facing polling.
- **Icons**: Generated via `npm run icons` (`python3 scripts/generate_icons.py`)

## Repository map

The repository structure has been reorganized per the documentation standardization plan:

- `src/` — Frontend React components and pages
- `src-tauri/` — Rust backend, proxy, storage, Tauri configuration (including `src-tauri/src/copilot/` for Copilot session ingestion, `src-tauri/src/antigravity/` and `src-tauri/src/gemini/` for Antigravity/Gemini session ingestion, `src-tauri/src/opencode/` for OpenCode session ingestion, and the `*_limits.rs`, `*_pricing.rs`, `copilot_billing.rs`, `copilot_auth.rs`, `opencode_billing.rs`, `openrouter.rs`, `google_oauth.rs`, and `google_login.rs` workers)
- `src-tauri/src/memory_stress.rs` — Offline refresh-cycle RSS probe (weekly regression gate, see [`.github/workflows/memory-regression.yml`](.github/workflows/memory-regression.yml))
- `docs/` — Documentation
- `docs/perf/` — Runtime notes and the WebKit process/memory investigation
- `flatpak/` — Flatpak build configuration and metadata
- `release/` — Released bundles and installers
- `scripts/` — Build and release helper scripts

## Known limitations and follow-ups

- **Single process: the core is not crash-resilient.** The proxy, SQLite, provider workers, snapshot service, and tray all run in one Tauri process. The proxy survives every window being closed, but it does **not** survive a core process crash. The command/event boundary (`get_core_snapshot`, `core-snapshot`, `refresh_core`) is the extraction seam for a future daemon split: a later phase can move `snapshot.rs`, `db.rs`, `proxy.rs`, `deepseek.rs`, `claude/`, `codex/`, `claude_limits.rs`, `codex_limits.rs`, `secrets.rs`, and `settings.rs` behind the same contract and replace direct calls with a local transport. The UI contract is designed so that becomes a transport change, not a rewrite.
- Native Ollama responses report `prompt_eval_count`, `prompt_eval_cached_count`, `eval_count`; OpenAI-compatible responses only report `usage` when upstream includes a `usage` object.
- Claude, Codex, Copilot, Antigravity, Gemini, and OpenCode usage comes from local transcripts and sessions, so sessions recorded on another machine, deleted, or not yet indexed are not reflected.
- Exact Claude, Codex, Copilot, Antigravity, Gemini, and OpenCode limits depend on provider sign-in state and endpoints; values can be stale or unavailable. DeepSeek, OpenRouter, GitHub Copilot (via the Fine-Grained billing PAT), and OpenCode (via the Zen Console billing cookie) are the providers with balance tracking.
- Generation/prefill speed (`tok/s`) is a time-weighted aggregate using native Ollama `prompt_eval_duration`/`eval_duration` when present. The `/v1` endpoints do not expose these timings, so `/v1` *streaming* requests carry an estimated rate derived from stream timing (marked approximate), while non-streaming `/v1` requests and requests without a `usage` chunk record no timing. Native and estimated values are stored and aggregated separately and are never blended. Existing history predates the `timing_source` column and has no timings until new requests are recorded.
- TokenFlow does not estimate tokens.
- Errored requests and interrupted streams are not counted.
- Duplicate suppression uses `request_id` for proxy rows and provider-specific dedup keys for Claude/Codex/Copilot/Antigravity/Gemini/OpenCode transcripts.
- Hidden widgets are torn down immediately: Linux kills the renderer and keeps the hidden window/webview shell for a leak-free reload, while Windows/macOS destroy the window. The core recycle releases the UI-process library working set after `idle_recycle_secs` (default 60). Keeping the shell on Linux avoids wry's GObject-cycle leak; the shell disappears when the core re-execs.
- On Linux, the dashboard and widget windows are created once and kept hidden between uses; only their renderer processes are released. This sidesteps wry's IPC reference cycle, so idle RSS stays flat instead of growing per open/close. The trade-off is a small fixed UI-side shell per window and a page reload on reopen.
- `WebKitNetworkProcess` is a deliberate resident while a webview exists. Tauri keeps the WebKit `WebContext` alive for the app's lifetime on Linux because WebKit does not close the network process when no webviews are running; the alternative (dropping the context) is not exposed by Tauri's API. Its cost (~57 MB on the GNOME 51 runtime) plus the UI process's ~90 MB of WebKit/Mesa library pages means a process that has opened a window sits at ~160 MB, not the cold-core ~60–75 MB. The idle re-exec in `recycle.rs` returns to the cold-core footprint after `idle_recycle_secs` (default 60) with no window and no proxy traffic; the ≤120 MB gate applies to that post-recycle state, not to a process that still has a warm UI. Do not force-kill the network process: WebKit would only respawn it on the next window and treats external termination as a crash.
- Strata cross-origin behavior is split: TokenFlow's CORS policy governs what a browser may read from the proxy, but Strata independently enforces its own Origin/Host rules — control endpoints (`/settings`, `/config`, `/load`, `/unload`, `/slots/*`) require same-origin or Strata's `trusted_origins` (`cors_origins` alone is insufficient), and custom hostnames need Strata's `allowed_hosts`. A deferred TokenFlow-wide allowed-origins feature must be engine-aware (or guide users to mirror origins in Strata's settings) rather than assuming TokenFlow CORS unlocks Strata controls; it is deliberately not implemented in this change. Strata's desktop app host bridge (`/api/native/*`) is out of scope for proxying — only the inference server base URL is proxied.
- Deferred items: single-click GNOME tray activation, DeepSeek balance overlay, token estimation, proxy auth token, auto-updater/signing, retention/export, recorded-stream integration tests, cost estimation, additional frontier provider integrations.
- Follow-ups: parser fixtures, cross-platform tray verification, keychain verification on macOS/Windows/GNOME/KDE, transparent-panel verification, export/backup path.

## Further reading

- [docs/perf/webkit-memory-research.md](docs/perf/webkit-memory-research.md) — WebKit process/memory investigation, root causes, and techniques
- [docs/perf/runtime-after.md](docs/perf/runtime-after.md) — Runtime measurements, expected floors, and the validation matrix
- [CONTRIBUTING.md](CONTRIBUTING.md) — Contribution guidelines
- [RELEASING.md](RELEASING.md) — Release process
- [packaging/README.md](packaging/README.md) — Packaging and distribution
- [flatpak/README.md](flatpak/README.md) — Flatpak packaging
- [BRANDING.md](BRANDING.md) — Brand guidelines
