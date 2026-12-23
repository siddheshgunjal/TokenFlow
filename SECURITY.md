# Security Policy

## Supported Versions

Use of older versions of TokenFlow is unsupported. Only the latest version
(released under `vX.Y.Z` tags on GitHub) receives security fixes.

## Reporting Vulnerabilities

If you believe you have found a security vulnerability in TokenFlow, do not
disclose it publicly until a fix is available.

**Preferred reporting method:** Use GitHub's private vulnerability reporting
feature. If that is unavailable, open a minimal GitHub issue asking for a private
channel; do not invent an email address.

**What to include in a report:**
- TokenFlow version (from About/Settings or `VERSION` file)
- Install format (`.deb`, `.rpm`, AppImage, Flatpak, NSIS, DMG)
- OS and version
- Steps to reproduce the issue
- Expected vs actual behavior
- Impact of the vulnerability
- Whether any secrets or API keys are involved

**Response expectations:** Maintainers will acknowledge reports within a
reasonable window. They will not promise a specific SLA but will prioritize
fixes based on severity and feasibility.

**Do not disclose** vulnerabilities publicly before a fix is available.
Maintainers will coordinate disclosure once a fix is ready.

## Scope

This policy covers:
- Proxy binding and cross-origin configuration (loopback-only by default, opt-in LAN exposure to `0.0.0.0`, wildcard or strict cross-origin allowlist, `Host`-header DNS-rebinding guard, no authentication)
- DeepSeek and OpenRouter API key handling (OS credential store, environment variable precedence) and GitHub Copilot credential handling (OS credential store, per-host namespacing, Device-Flow token, and Fine-Grained billing PAT)
- Antigravity and Gemini credential handling (OS keychain slots for TokenFlow-managed Google OAuth PKCE loopback sign-in with the official desktop clients; the shared Antigravity IDE/CLI keychain entry is read read-only and never copied, written, or refreshed)
- Mistral credential handling (OS keychain slots for the Standard and Enterprise Admin API keys and the optional Admin web cookie; Vibe-owned credentials — `$VIBE_HOME/.env`, the Vibe API-key keyring, and OIDC bundles — are discovered read-only and never written, copied, or refreshed)
- Local Claude/Codex/Copilot/Antigravity/Gemini/Mistral transcript access and opt-in provider sign-in usage
- SQLite data storage (WAL mode, deduplication, migration)
- Keychain migration (legacy SQLite to OS keychain with read-back verification)
- Release artifacts (bundle formats, signatures, checksums)

Linux release assets embed the release public key at
`/usr/share/keyrings/tokenflow-release-key.asc`, and every build asset is
covered by the `SHA256SUMS` manifest signed as `SHA256SUMS.asc`. See
[RELEASING.md](RELEASING.md#release-signing) for the verification procedure.

## Links

- Security model details: [[ARCHITECTURE.md#security-and-privacy-model]]