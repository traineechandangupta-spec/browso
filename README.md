# Browso v1.0.0 — Standalone Lightweight Browser, IDM Download Manager & Media Player

A greenfield, local-first 64-bit Windows desktop application built in Rust with a native Win32 shell, Microsoft WebView2 rendering, a bounded 4-lane worker runtime, an IDM-style segmented HTTP Range download engine, and a nonce-scoped local media player.

## Workspace Layout

- `crates/browso-core` — Pure Rust domain models, Blood-style capability traits (`Clock`, `FileStore`, `HttpTransport`, `SecretStore`), EasyList adblock engine, SemVer 2.0 checks, and deterministic 3-way sync merge (`proptest` verified).
- `crates/browso-runtime` — 4-lane bounded worker runtime: Lane 1 debounced write-behind persistence, Lane 2 priority compute pool, lock-free atomic `TokenBucket`, and 512-entry ring-buffer telemetry.
- `crates/browso-download` — Lane 3 IDM-style download engine: adaptive multi-segment HTTP Range downloads, sparse `.part` offset writer, dynamic work-stealing, unencrypted HLS VOD parser, queue state machine, and Windows MOTW (`ZoneId=3`).
- `crates/browso-app` — Standalone Windows desktop executable (`browso.exe`) with single-instance profile mutex, 2-phase `DeferredUiAction` command queue, post-paint WebView2 pre-warming, adaptive timers, nonce-scoped `206`-range media player, and `browso://diagnostics`.
- `crates/browso-setup` — Per-user non-admin installer (`browso-setup.exe`) with silent `--update`, `.old` rollback, and `--uninstall`.
- `server/` — Optional BYO Cloudflare OAuth Worker + Node.js contract tests (`node server/test.mjs`).
- `docs/` — Complete 10-file greenfield engineering plan.

## Quick Start (Windows 10/11 x64)

```powershell
# Fast headless core/runtime/download unit & property tests
cargo test -p browso-core -p browso-runtime -p browso-download

# Full workspace tests
cargo test --workspace

# Optional OAuth Worker tests
node server/test.mjs

# Full release build + tests + secret-hygiene check + Browso-Portable.zip + SHA256SUMS.txt
.\build.ps1 -Test
```
