# TokenFlow

<div align="center">

![TokenFlow Logo](src/assets/banner.png)

</div>
<div align="center">

**LOCAL | SECURE | OPEN-SOURCE**

</div>
<div align="center">

Local-first desktop analytics for local AI and frontier provider usage

</div>

<div align="center">

![CI](https://img.shields.io/github/actions/workflow/status/siddheshgunjal/TokenFlow/ci.yml?style=for-the-badge&logo=checkmarx&label=CI)
![Build](https://img.shields.io/github/actions/workflow/status/siddheshgunjal/TokenFlow/release.yml?style=for-the-badge&logo=github&label=Build)
[<img alt="Website" src="https://img.shields.io/website?url=https%3A%2F%2Ftoken-flow.xyz%2F&style=for-the-badge&logo=htmx">][website]


![GitHub Release](https://img.shields.io/github/v/release/siddheshgunjal/TokenFlow?style=for-the-badge&label=Release&color=%2300A896)
[<img alt="GitHub Downloads" src="https://img.shields.io/github/downloads/siddheshgunjal/TokenFlow/total?style=for-the-badge&logo=rolldown&logoColor=%232F6BFF&color=%232F6BFF">][latest_release]


</div>

Local-first desktop companion for local AI and frontier provider users. It runs loopback proxies in front of local AI servers — Ollama, Radiance, llama.cpp, vLLM, Strata, Magnitude, and Moltra — records the token counts reported by the stream, tracks Claude, Codex, GitHub Copilot, Antigravity, Gemini, and Mistral Vibe usage from local transcripts and sessions, and syncs account balances, OpenRouter credits and key limits, Mistral budgets and wallet credits, and subscription limits from supported providers.

## ✨ Features

📊 **Track Your Usage**
- Monitor token counts from local AI conversations in real-time
- Watch input, output, and cached token breakdowns
- See your 30-day usage patterns at a glance
- Monthly calendar heat-map to track your usage for every month
- Click any day to drill into a 24-hour token chart, with All / Top 5 / per-model filters and a token-weighted cache rate
- Track Actual Input/Output tokens & Cache Hit Rate for your local models
- Track Ollama, Radiance, llama.cpp, vLLM, Strata, Magnitude, Moltra, and OpenCode engines side by side, with independent per-engine proxies, engine badges, and per-engine model tracking
- Filter Local Models usage and speed, and the visualization plots, by Day, Week, Month, or All time
- Track Claude and Codex usage from local transcripts, including subscription limits, pacing forecasts, and Codex reset credits
- Track GitHub Copilot usage from VS Code-family chat sessions, `~/.copilot` CLI/Desktop state, and optional OpenTelemetry JSONL
- Track Copilot quota windows and reset dates (Device-Flow sign-in) and credit billing (Fine-Grained billing PAT, or a quota-based estimate)
- Track Antigravity usage from local conversation stores, with weekly quota windows sourced from the running app's local RPC, the `agy` CLI, or the shared Antigravity login
- Track Gemini CLI usage from `~/.gemini` session stores, with quota polling and an optional TokenFlow-managed Google sign-in
- Track Mistral Vibe usage from local session logs, with optional Vibe quota windows and budget/billing polling via a Standard or Enterprise Admin API key and an optional Admin web cookie
- Delete or merge recorded model usage from the dashboard to keep experiments out of your metrics. This affects TokenFlow history only; it does not uninstall local models.
- Account balance tracking for supported providers: DeepSeek, GitHub Copilot credits, OpenRouter credits/key limits/spend, and Mistral included budgets and wallet credits
- Provider balance interactive trend chart, including GitHub Copilot and OpenRouter balances (Day/Week/Month anchored to the selected day)
- Per-model and overall generation/prefill speed in tok/s for local models, with exact native timings and stream-derived `/v1` estimates
- Export request history to CSV from local AI, Claude, Codex, GitHub Copilot, or OpenCode sources, filtered by period (all time / date / week / month), engine, model, and endpoint, saved to a **TokenFlow** folder in your Downloads folder
- Export recent application logs (last 10, 20, 30, 45, or 60 minutes) from About or General settings, saved to a **TokenFlow/logs** folder in your Downloads folder

🔒 **Private & Local**
- Everything runs on your machine - no data leaves your desktop
- DeepSeek, OpenRouter, GitHub Copilot, and Mistral credentials stored securely in your OS keychain (Keychain/Credential Manager/Secret Service)
- Antigravity and Gemini Google sign-ins use the official desktop OAuth clients (PKCE loopback) and are stored in the OS keychain; the shared Antigravity IDE/CLI login is read read-only and never copied or refreshed by TokenFlow
- Full offline functionality - works without an internet connection (provider syncing needs one)

🖥️ **Native Desktop Experience**
- Tray-anchored metrics panel always at hand
- Dashboard with totals, today's streak, and model breakdown
- Cross-platform: Linux, Windows, and macOS support

## 🔌 Supported providers

### Local AI Engines

| Engine | Per-request tokens | Decode Speed | Prefill Speed | Cache Hit Rate |
| --- | :---: | :---: | :---: | :---: |
| Ollama | ✅ | ✅ | ✅ | ✅ |
| Radiance | ✅ | ✅ | ✅ | ✅ |
| llama.cpp | ✅ | ✅ | ✅ | ✅ |
| vLLM | ✅ | ✅ | ✅ | ✅ |
| Strata | ✅ | ✅ | ✅ | ✅ |
| Magnitude | ✅ | ✅ | ✅ | ✅ |
| Moltra | ✅ | ✅ | ✅ | ✅ |

### Frontier Providers/Tools

| Provider/Tool | Token Usage | AI Tool Limits | Session Details | Credit/"$" Balance |
| --- | :---: | :---: | :---: | :---: |
| Claude Code | ✅ | ✅ | ✅ | — |
| OpenAI Codex | ✅ | ✅ | ✅ | — |
| GitHub Copilot | ✅ | ✅ | ✅ | ✅ |
| Antigravity | ✅ | ✅ | ✅ | — |
| Gemini CLI | ✅ | ✅ | ✅ | — |
| DeepSeek | — | — | — | ✅ |
| OpenRouter | — | — | — | ✅ |
| OpenCode | ✅ | ✅ | ✅ | ✅ |
| Mistral Vibe | ✅ | ✅ | ✅ | ✅ |

Local engines and provider integrations can be switched off under **Settings → Local AI** and **Settings → Frontier AI**; Claude, Codex, GitHub Copilot, Antigravity, Gemini, and Mistral Vibe tracking ship enabled by default, DeepSeek, OpenRouter, and Mistral balance/billing polling activates as soon as a key is configured, while the Radiance, llama.cpp, vLLM, Strata, Magnitude, and Moltra engines and exact-limit/billing tracking stay opt-in. Additional frontier providers are planned.

## 📦 Install

- [GitHub Releases][latest_release] for the latest binary

| Platform | Format | Architectures |
| --- | --- | --- |
| Linux | `.flatpak` | `x86_64`, `aarch64` |
| Linux | `.deb` | `x86_64`, `aarch64` |
| Linux | `.rpm` | `x86_64`, `aarch64` |
| Linux | AppImage | `x86_64`, `aarch64` |
| Windows | `.exe` | `x86_64`, `aarch64` |
| macOS | `.dmg` | `x86_64`, `aarch64` |

## 🚀 Getting Started

1. Ensure Ollama is running on `127.0.0.1:11434`
2. Launch TokenFlow and it will automatically proxy Ollama requests on `127.0.0.1:11435`

Point your client at the engine you want to track — each engine's getting-started guide is collapsed by default:

<details>
<summary>Ollama — default engine · port 11435</summary>

Point your Ollama-compatible clients at `http://127.0.0.1:11435` (native) or `/v1` (OpenAI-compatible); to let other devices on your local network use it, enable **Allow local network (LAN) access** under **Settings → Proxy**, then use your machine's LAN IP (e.g. `http://192.168.1.X:11435`)
</details>

<details>
<summary>Radiance · port 11436</summary>

To track Radiance models, enable the **Radiance** engine under **Settings → Local AI** and set its upstream URL (default `http://127.0.0.1:8000`) and proxy port (default `11436`); TokenFlow then runs a second independent listener on `127.0.0.1:11436` with its own live status indicator
</details>

<details>
<summary>llama.cpp · port 11437</summary>

To track llama.cpp models, enable the **llama.cpp** engine under **Settings → Local AI** and set its upstream URL (default `http://127.0.0.1:9931`; older llama.cpp builds used port `8080`, so point the upstream at `http://127.0.0.1:8080` if your build differs) and proxy port (default `11437`); TokenFlow then runs a third independent listener on `127.0.0.1:11437` with its own live status indicator
</details>

<details>
<summary>vLLM · port 11438</summary>

To track vLLM models, enable the **vLLM** engine under **Settings → Local AI** and set its upstream URL (default `http://127.0.0.1:8000`; vLLM's default port — Radiance also defaults to `8000`, so only one of the two servers can bind it at a time) and proxy port (default `11438`); start vLLM with `--enable-prompt-tokens-details --enable-force-include-usage --enable-per-request-metrics` for cache-hit attribution, streaming usage, and native timing; TokenFlow then runs a fourth independent listener on `127.0.0.1:11438` with its own live status indicator
</details>

<details>
<summary>Strata · port 11439</summary>

To track Strata models, enable the **Strata** engine under **Settings → Local AI** and set its upstream URL (default `http://127.0.0.1:8080`; Strata's default server port — note older llama.cpp builds also default to `8080`, so only one server can bind it at a time) and proxy port (default `11439`); launch Strata with `strata launch` (or `strata launch --family qwen --model q2_0 --yes --no-tui`). Use the OpenAI-compatible base `http://127.0.0.1:11439/v1`, the Anthropic-compatible `/v1/messages`, or the built-in Strata UI at `http://127.0.0.1:11439/`; Strata CLI commands can target the proxy with `--url http://127.0.0.1:11439` (for example `strata status --url http://127.0.0.1:11439`). TokenFlow forwards `Authorization` and `x-api-key` unchanged; if Strata runs with `STRATA_API_KEY`, use the same key in clients, the UI, or the CLI. TokenFlow then runs a fifth independent listener on `127.0.0.1:11439` with its own live status indicator
</details>

<details>
<summary>Magnitude · port 11440</summary>

To track Magnitude models, enable the **Magnitude** engine under **Settings → Local AI** and set its upstream URL (default `http://127.0.0.1:10100`; Magnitude's default server port) and proxy port (default `11440`); launch Magnitude with `magnitude serve`. Use the OpenAI-compatible base `http://127.0.0.1:11440/inference/v1`, the Anthropic-compatible base `http://127.0.0.1:11440/inference/anthropic`, or the built-in Magnitude UI at `http://127.0.0.1:11440/`. TokenFlow forwards `Authorization` and `x-api-key` unchanged and preserves the client `Host` for Magnitude's origin checks; hybrid proxy routes record local traffic only (cloud pass-throughs stream through without rows). TokenFlow then runs a sixth independent listener on `127.0.0.1:11440` with its own live status indicator
</details>

<details>
<summary>OpenCode · port 11442</summary>

To track OpenCode sessions from the local `opencode.db` store, enable the **OpenCode** engine under **Settings → Local AI** and set its proxy port (default `11442`); TokenFlow then runs an independent listener on `127.0.0.1:11442`. OpenCode sessions are read-only — TokenFlow never writes to or creates WAL files for the store; Claude Code turns are excluded so they are not double-counted against the Claude tab. To enable exact limits and credits, you may optionally poll `opencode.ai` for Go quota and the Zen Console for pay-as-you-go USD balances. A saved OpenCode Go API key is enough for both exact Go quota and exact Zen credits; the Console session cookie is only an optional fallback.
</details>

<details>
<summary>Moltra · port 11441</summary>

Moltra is an LLM inference engine in pure C. To track Moltra models, enable the **Moltra** engine under **Settings → Local AI** and set its upstream URL (default `http://127.0.0.1:8080`; Moltra's default serve port — shared with Strata's default, so only one of the two servers can bind it at a time) and proxy port (default `11441`); launch Moltra with `moltra serve --model models/<model>.gguf --port 8080`, and add `--stream-include-usage` (or set `PN_STREAM_INCLUDE_USAGE=1`) so streamed requests report usage — without it, streamed requests are not logged. TokenFlow then runs a seventh independent listener on `127.0.0.1:11441` with its own live status indicator
</details>

Claude Code, Codex, GitHub Copilot, Antigravity, Gemini, and Mistral Vibe tracking are enabled by default; TokenFlow detects their local transcripts/sessions automatically, and per-provider toggles, limit sign-in, and DeepSeek/OpenRouter/Mistral key and balance settings live under **Settings → Frontier AI**. Claude and Codex can reuse the CLIs' existing sign-in for exact limits; Copilot signs in via GitHub Device Flow, and optionally adds a Fine-Grained billing PAT for credit balances; Antigravity reuses the Antigravity IDE/CLI shared login (or signs in with Google); Gemini reuses `~/.gemini` CLI credentials or signs in with Google; and Mistral Vibe sessions are detected from `~/.vibe` automatically, with optional budget/billing polling added by saving a Standard or Enterprise Admin API key and an optional Admin web cookie

Send completion requests - token counts appear in the dashboard after each stream

## ⚙️ How it works

- A multi-engine proxy supervisor runs one independent listener per enabled engine — Ollama on `127.0.0.1:11435`, Radiance on `127.0.0.1:11436` (disabled by default), llama.cpp on `127.0.0.1:11437` (disabled by default), vLLM on `127.0.0.1:11438` (disabled by default), Strata on `127.0.0.1:11439` (disabled by default), Magnitude on `127.0.0.1:11440` (disabled by default), Moltra on `127.0.0.1:11441` (disabled by default), and OpenCode on `127.0.0.1:11442` (disabled by default) — and forwards each request unchanged to that engine's configured upstream; enabling the optional LAN setting rebinds the listeners to `0.0.0.0` for local-network clients
- Saving settings applies them immediately: per-engine port/upstream/LAN changes rebind the running engine proxies, and provider poll-interval changes reschedule the background workers
- Stream inspector records token counts from NDJSON/SSE/JSON response streams (native Ollama, OpenAI-compatible `/v1`, llama-server native, Anthropic, OpenAI Responses, Strata, Magnitude, and Moltra usage/`timings` shapes; non-inference responses (UI assets, telemetry, control) are passed through without inspection, Magnitude hybrid proxy rows are recorded for local traffic only, and Magnitude web UI chats are recorded from the `/rpc` watch stream)
- Strata and Magnitude built-in UIs and CLIs work through the proxy: `/health` is forwarded to the engine, the client `Host` header is preserved for their origin checks, and API keys pass through unchanged
- Every request is tagged with its engine; engine badges and per-engine filters appear across Local Models, Recent Requests, Day Detail, Manage Models, and CSV exports
- Model names are recorded as the last path segment for every engine (`hf:nvidia/.../Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf` → `Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf`, `Qwen/Qwen3-0.6B` → `Qwen3-0.6B`), including existing history after a one-time migration
- SQLite stores local proxy, Claude, Codex, Copilot, Antigravity, Gemini, Mistral, and provider-limit history in WAL mode with `spawn_blocking` writes
- React windows render one core-owned snapshot delivered through the `core-snapshot` Tauri event
- DeepSeek, OpenRouter, and Mistral balances fetched via `reqwest` + `rustls` on 15-minute polling cycles by default (OpenRouter polls `/api/v1/key` and `/api/v1/credits` per cycle; Mistral merges its Standard/Admin/Cookie billing lanes into one combined sample per cycle)
- Claude, Codex, GitHub Copilot, Antigravity, Gemini, and Mistral transcript workers index local history — Claude/Codex JSONL transcripts, and Copilot VS Code-family chat sessions, `~/.copilot` CLI/Desktop state, and optional OpenTelemetry JSONL; Antigravity and Gemini workers index their local conversation/session stores, and the Mistral worker indexes Vibe session logs read-only from `~/.vibe/logs/session/`; optional Claude/Codex limit workers reuse the CLIs' existing sign-in tokens, Copilot polls quota and billing endpoints from Device-Flow sign-in plus an optional Fine-Grained billing PAT, Antigravity quota resolves RPC → `agy` CLI → OAuth, Gemini quota polls Google's Code Assist endpoints after sign-in, and Mistral billing/limits poll `api.mistral.ai` and `admin.mistral.ai` with the saved keys and optional Admin web cookie
- Records deduplicated by `request_id` or transcript dedup keys using unique SQLite indexes
- Stores per-request generation/prefill durations from native Ollama `done` objects, stream-estimates `/v1` timings, and exposes time-weighted tok/s speed (native preferred, `/v1` marked approximate)
- See [ARCHITECTURE.md](ARCHITECTURE.md) for full details

## 🛡️ Privacy

- Loopback only by default — the engine proxies listen on `127.0.0.1` only (`127.0.0.1:11435` for Ollama, `127.0.0.1:11436` for Radiance when enabled, `127.0.0.1:11437` for llama.cpp when enabled, `127.0.0.1:11438` for vLLM when enabled, `127.0.0.1:11439` for Strata when enabled, `127.0.0.1:11440` for Magnitude when enabled, `127.0.0.1:11441` for Moltra when enabled, and `127.0.0.1:11442` for OpenCode when enabled); LAN access is an explicit opt-in (binds `0.0.0.0`), and the proxies have no authentication, so enable it only on trusted networks and allow the ports in your OS firewall if needed
- No telemetry or usage data collected, stored, or transmitted beyond necessary API calls
- Claude, Codex, Copilot, Antigravity, Gemini, and Mistral transcripts/sessions are read locally from their configured directories and never uploaded
- DeepSeek, OpenRouter, and Mistral Standard/Admin API keys and the optional Mistral Admin web cookie are stored in the OS credential store (Keychain on macOS, Windows Credential Manager, Linux Secret Service); environment variables take precedence and are never persisted to disk
- Copilot Device-Flow tokens and Fine-Grained billing PATs are stored in the OS credential store with per-host namespacing; credentials discovered from `gh`, the environment, or editor config stay in memory only
- Antigravity/Gemini Google OAuth tokens are stored in the OS credential store; the shared Antigravity CLI/IDE login entry is read read-only for detection and never copied or refreshed by TokenFlow
- On startup, legacy plaintext SQLite key rows migrated to OS keychain with read-back verification, then scrubbed with `secure_delete`, WAL checkpoint, and `VACUUM`; if keychain unavailable, legacy key continues working with Settings warning and retry action
- Only outbound calls are DeepSeek balance requests to `api.deepseek.com`, OpenRouter credits/limits polls to `openrouter.ai` over HTTPS, and, only when the user opts in, Claude/Codex limit checks, Copilot quota/billing polls, Antigravity quota (localhost RPC / `agy` CLI), Gemini quota polls against Google's Code Assist endpoints using the CLIs' sign-in, shared logins, or TokenFlow's stored sign-in (Google sign-in talks to `accounts.google.com`/`oauth2.googleapis.com`), and Mistral billing/limits polls to `api.mistral.ai` and `admin.mistral.ai` with the saved Standard/Admin keys and optional Admin web cookie; no other external endpoints are contacted

## 📚 Documentation

- [ARCHITECTURE.md](ARCHITECTURE.md) — full system design and design decisions
- [CONTRIBUTING.md](CONTRIBUTING.md) — contribution guidelines, development setup, coding standards, PR process
- [RELEASING.md](RELEASING.md) — release process, versioning, checklist, GitHub Actions workflow
- [Packaging Guide](packaging/README.md) — per-format build and install instructions
- [Flatpak Guide](flatpak/README.md) — Flatpak build, sandbox permissions, test matrix

## 🤝 Contributing

- Code follows existing Rust/TypeScript style; run `cargo fmt/clippy` and `npm run typecheck/build`
- New features and bug fixes welcome via pull requests; ensure test coverage and updated docs
- See CODE_OF_CONDUCT.md and SECURITY.md for expected behavior and security reporting
- Run `cargo test` and `npm test` locally; branch naming: feature/*, bugfix/*, docs/*

## 📄 License

GPL-3.0-only. See [LICENSE](LICENSE) for full text.

[website]: https://token-flow.xyz/
[latest_release]: https://github.com/siddheshgunjal/TokenFlow/releases/latest
