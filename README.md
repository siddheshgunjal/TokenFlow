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

TokenFlow is a local-first desktop companion for local AI and frontier provider users. It runs loopback proxies in front of local AI servers — Ollama and Radiance — records the token counts reported by the stream, tracks Claude and Codex usage from local transcripts, and syncs account balances and subscription limits from supported providers.

## ✨ Features

📊 **Track Your Usage**
- Monitor token counts from local AI conversations in real-time
- Watch input, output, and cached token breakdowns
- See your 30-day usage patterns at a glance
- Monthly calendar heat-map to track your usage for every month
- Click any day to drill into a 24-hour token chart, with All / Top 5 / per-model filters and a token-weighted cache rate
- Track Actual Input/Output tokens & Cache Hit Rate for your local models
- Track Ollama and Radiance engines side by side, with independent per-engine proxies, engine badges, and per-engine model tracking
- Filter Local Models usage and speed, and the visualization plots, by Day, Week, Month, or All time
- Track Claude and Codex usage from local transcripts, including subscription limits, pacing forecasts, and Codex reset credits
- Delete or merge recorded model usage from the dashboard to keep experiments out of your metrics. This affects TokenFlow history only; it does not uninstall local models.
- Account balance tracking for supported providers, starting with DeepSeek
- Provider balance interactive trend chart (Day/Week/Month anchored to the selected day)
- Per-model and overall generation/prefill speed in tok/s for local models, with exact native timings and stream-derived `/v1` estimates
- Export request history to CSV from local AI, Claude, or Codex sources, filtered by period (all time / date / week / month), engine, model, and endpoint, saved to a **TokenFlow** folder in your Downloads folder

🔒 **Private & Local**
- Everything runs on your machine - no data leaves your desktop
- DeepSeek API key stored securely in your OS keychain (Keychain/Credential Manager/Secret Service)
- Full offline functionality - works without an internet connection (provider syncing needs one)

🖥️ **Native Desktop Experience**
- Tray-anchored metrics panel always at hand
- Dashboard with totals, today's streak, and model breakdown
- Cross-platform: Linux, Windows, and macOS support

## 🔌 Supported providers

| Source | Usage tracking | Limits / balance |
| --- | --- | --- |
| Local AI (Ollama & Radiance engines) | Per-request tokens, cache, and speed | — |
| Claude Code | Local JSONL transcripts | Opt-in exact subscription limits |
| OpenAI Codex | Local rollout JSONL | Opt-in exact limits and reset credits |
| DeepSeek | — | Account balance polling |

Local engines and provider integrations run only when they are enabled in Settings; the Radiance engine ships disabled by default. Additional frontier providers are planned.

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
3. Point your Ollama-compatible clients at `http://127.0.0.1:11435` (native) or `/v1` (OpenAI-compatible); to let other devices on your local network use it, enable **Allow local network (LAN) access** in Settings, then use your machine's LAN IP (e.g. `http://192.168.1.X:11435`)
4. To track Radiance models, enable the **Radiance** engine in Settings and set its upstream URL (default `http://127.0.0.1:8000`) and proxy port (default `11436`); TokenFlow then runs a second independent listener on `127.0.0.1:11436` with its own live status indicator
5. Optionally enable Claude Code or Codex tracking in Settings; TokenFlow detects their local transcripts automatically and can reuse their sign-in for exact limits
6. Send completion requests - token counts appear in the dashboard after each stream

## ⚙️ How it works

- A multi-engine proxy supervisor runs one independent listener per enabled engine — Ollama on `127.0.0.1:11435`, Radiance on `127.0.0.1:11436` (disabled by default) — and forwards each request unchanged to that engine's configured upstream; enabling the optional LAN setting rebinds the listeners to `0.0.0.0` for local-network clients
- Saving settings applies them immediately: per-engine port/upstream/LAN changes rebind the running engine proxies, and provider poll-interval changes reschedule the background workers
- Stream inspector records token counts from NDJSON/SSE/JSON response streams (native Ollama, OpenAI-compatible `/v1`, llama-server native, Anthropic, and OpenAI Responses shapes)
- Every request is tagged with its engine; engine badges and per-engine filters appear across Local Models, Recent Requests, Day Detail, Manage Models, and CSV exports
- SQLite stores local proxy, Claude, Codex, and provider-limit history in WAL mode with `spawn_blocking` writes
- React windows render one core-owned snapshot delivered through the `core-snapshot` Tauri event
- DeepSeek balance fetched via `reqwest` + `rustls` on a 15-minute polling cycle
- Claude and Codex transcript workers index local JSONL history; optional limit workers reuse the CLIs' existing sign-in tokens when enabled
- Records deduplicated by `request_id` or transcript dedup keys using unique SQLite indexes
- Stores per-request generation/prefill durations from native Ollama `done` objects, stream-estimates `/v1` timings, and exposes time-weighted tok/s speed (native preferred, `/v1` marked approximate)
- See [ARCHITECTURE.md](ARCHITECTURE.md) for full details

## 🛡️ Privacy

- Loopback only by default — the engine proxies listen on `127.0.0.1` only (`127.0.0.1:11435` for Ollama, `127.0.0.1:11436` for Radiance when enabled); LAN access is an explicit opt-in (binds `0.0.0.0`), and the proxies have no authentication, so enable it only on trusted networks and allow the ports in your OS firewall if needed
- No telemetry or usage data collected, stored, or transmitted beyond necessary API calls
- DeepSeek API key stored in OS credential store (Keychain on macOS, Windows Credential Manager, Linux Secret Service); environment variables take precedence and are never persisted to disk
- On startup, legacy plaintext SQLite key rows migrated to OS keychain with read-back verification, then scrubbed with `secure_delete`, WAL checkpoint, and `VACUUM`; if keychain unavailable, legacy key continues working with Settings warning and retry action
- Claude and Codex transcripts are read locally from their configured directories and never uploaded
- Only outbound calls are DeepSeek balance requests to `api.deepseek.com` over HTTPS and, only when the user opts in, Claude and Codex limit checks against their provider endpoints using the CLIs' existing sign-in tokens; no other external endpoints are contacted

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
