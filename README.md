# TokenFlow

<div align="center">

![TokenFlow Logo](src/assets/banner.png)

</div>
<div align="center">

**LOCAL | SECURE | OPEN-SOURCE**

</div>
<div align="center">

Local-first desktop analytics for Ollama and DeepSeek usage

</div>

<div align="center">

![CI](https://img.shields.io/github/actions/workflow/status/siddheshgunjal/TokenFlow/ci.yml?style=for-the-badge&logo=checkmarx&label=CI)
![Build](https://img.shields.io/github/actions/workflow/status/siddheshgunjal/TokenFlow/release.yml?style=for-the-badge&logo=github&label=Build)
[<img alt="Website" src="https://img.shields.io/website?url=https%3A%2F%2Ftoken-flow.xyz%2F&style=for-the-badge&logo=htmx">][website]


![GitHub Release](https://img.shields.io/github/v/release/siddheshgunjal/TokenFlow?style=for-the-badge&label=Stable%20Build&color=%2300A896)
[<img alt="GitHub Downloads" src="https://img.shields.io/github/downloads/siddheshgunjal/TokenFlow/total?style=for-the-badge&logo=rolldown&logoColor=%232F6BFF&color=%232F6BFF">][latest_release]


</div>

TokenFlow is a local-first desktop companion for Ollama and DeepSeek users. It runs a loopback proxy in front of Ollama, records the token counts reported by the stream, and polls the DeepSeek balance API.

## ✨ Features

📊 **Track Your Usage**
- Monitor token counts from Ollama conversations in real-time
- Watch input, output, and cached token breakdowns
- See your 30-day usage patterns at a glance
- Monthly calendar heat-map to track you usage for every month
- Click any day to drill into a 24-hour token chart, with All / Top 5 / per-model filters and a token-weighted cache rate
- Track Actual Input/Output tokens & Cache Hit Rate for your local models
- Delete or merge recorded model usage from the dashboard to keep experiments out of your metrics. This affects TokenFlow history only; it does not uninstall Ollama models.
- Your Deepseek account balance tracking
- Deepseek balance interactive trend chart (Day/Week/Month anchored to the selected day)
- Per-model and overall generation/prefill speed in tok/s, with exact native Ollama timings and stream-derived `/v1` estimates
- Export your full request history to CSV, filtered by period (all time / date / week / month) and by model and endpoint, saved to a **TokenFlow** folder in your Downloads folder

🔒 **Private & Local**
- Everything runs on your machine - no data leaves your desktop
- API keys stored securely in your OS keychain (Keychain/Credential Manager/Secret Service)
- Full offline functionality - works without internet connection (Deepseek balance tracking will need internet connection)

🖥️ **Native Desktop Experience**
- Tray-anchored metrics panel always at hand
- Dashboard with totals, today's streak, and model breakdown
- Cross-platform: Linux, Windows, and macOS support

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
2. Launch TokenFlow and it will automatically proxy requests on `127.0.0.1:11435`
3. Point your Ollama clients at `http://127.0.0.1:11435` (native) or `/v1` (OpenAI-compatible)
4. Send completion requests - token counts appear in the dashboard after each stream

## ⚙️ How it works

- Proxy forwards unchanged requests to Ollama on `127.0.0.1:11435`
- Stream inspector records token counts from NDJSON/SSE response streams
- SQLite stores usage history in WAL mode with `spawn_blocking` writes
- React dashboard reads from shared SQLite via Tauri broadcast events (`ollama-usage`, `deepseek-balance`, `proxy-status`)
- DeepSeek balance fetched via `reqwest` + `rustls` on 15-minute polling cycle
- Records deduplicated by `request_id` via unique SQLite index using `INSERT OR IGNORE`
- Stores per-request generation/prefill durations from native Ollama `done` objects and stream-estimates `/v1` timings, and exposes time-weighted tok/s speed (native preferred, `/v1` marked approximate)
- See [ARCHITECTURE.md](ARCHITECTURE.md#how-it-works) for full details

## 🛡️ Privacy

- Loopback only — proxy listens on `127.0.0.1:11435` only; no network exposure or public accessibility
- No telemetry or usage data collected, stored, or transmitted beyond necessary API calls
- DeepSeek API key stored in OS credential store (Keychain on macOS, Windows Credential Manager, Linux Secret Service); environment variables take precedence and are never persisted to disk
- On startup, legacy plaintext SQLite key rows migrated to OS keychain with read-back verification, then scrubbed with `secure_delete`, WAL checkpoint, and `VACUUM`; if keychain unavailable, legacy key continues working with Settings warning and retry action
- Only outbound calls are DeepSeek balance requests to `api.deepseek.com` over HTTPS and, only when the user opts in, Anthropic usage requests to `api.anthropic.com` using Claude Code's own sign-in token; no other external endpoints are contacted

## 📚 Documentation

- [ARCHITECTURE.md](ARCHITECTURE.md) — full system design with all 16 design decisions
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
