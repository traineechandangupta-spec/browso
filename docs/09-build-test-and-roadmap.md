# 09 — Greenfield Build, Verification, Diagnostics & Roadmap

---

## 1. Repository Bootstrap & Build Pipeline

### Prerequisites
- 64-bit Windows 10 (1903+) or Windows 11
- Rust stable (`1.82+`, `x86_64-pc-windows-msvc`)
- PowerShell 7+ (or Windows PowerShell 5.1) & Git
- Microsoft WebView2 Evergreen Runtime
- Node.js 20+ (only if building/testing optional `server/`)

### Standard Commands
```powershell
# Fast Blood-style headless unit & property tests (< 3s incremental)
cargo test -p browso-core -p browso-runtime -p browso-download

# Full workspace test suite (including browso-setup & browso-app)
cargo test --workspace

# Lint & formatting gate
cargo fmt --check
cargo clippy --workspace -- -D warnings

# Optional OAuth worker tests
node server/test.mjs

# Full release build + tests + secret scan + SHA-256 manifest + portable ZIP
.\build.ps1 -Test
```

### Build Outputs (`dist\`)
- `Browso.exe` — Standalone native browser, IDM download manager, and media player (`assets/browso.ico`, Browso metadata).
- `Browso-Setup.exe` — Per-user non-admin installer/updater embedding `Browso.exe` (`--silent`, `--update`, `--uninstall`).
- `Browso-Portable.zip` — `Browso.exe`, empty `data/` folder (enables portable mode), `LICENSE`, and `SHA256SUMS.txt`.

### CI/CD Workflow (`.github/workflows/build.yml`)
1. Runs on PRs to `main` and `v*` release tags on `windows-latest`.
2. Executes `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`, and `.\build.ps1 -Test`.
3. Fails if any secret files (`google.json`, `.env`, tokens) appear in `dist\`.
4. Attests `Browso.exe`, `Browso-Setup.exe`, and `Browso-Portable.zip` via `actions/attest-build-provenance@v2`.

---

## 2. Zero-Telemetry Local Diagnostics (`browso://diagnostics`)

- **In-Memory Ring Buffer (`browso-runtime::telemetry`):** Captures the last 512 structured events (`timestamp_ms`, `lane`, `level`, `module`, `message`) plus atomic latency counters (`startup_to_shell_paint_ms`, `webview2_env_ready_ms`, `ui_event_drain_us`, `worker_queue_wait_ms`).
- **Built-In Diagnostics Page:** `browso://diagnostics` displays live latency stats, worker queue depths, Fire Meter memory breakdown, WebView2 runtime version, and a "Copy Sanitized Diagnostics" button (auto-redacts URLs, file paths, and tokens).
- **Trace Mode:** `BROWSO_TRACE=1 Browso.exe` writes startup and drain timings to `%LOCALAPPDATA%\Browso\logs\trace.log` (max 2 MB, single rotation).

---

## 3. Verification Matrix

| Layer | Coverage | Command / Harness |
|---|---|---|
| **Fast Pure-Logic & Property Tests** | Models, `Clock`/`FileStore`/`HttpTransport` fakes, SemVer, adblock trie, 3-way sync merge (`proptest`), token bucket, range segmenter | `cargo test -p browso-core -p browso-runtime -p browso-download` |
| **Local Mock HTTP Integration** | Pause/resume across restart, 8-segment SHA-256 merge, non-range fallback, disk-full handling, redirect/path rejection | `browso-download` local `127.0.0.1` mock server suite |
| **Setup & Localization Tests** | Installer path/rollback logic, `assets/lang.txt` key completeness, optional `server/test.mjs` | `cargo test -p browso-setup`, `node server/test.mjs` |
| **Windows 10/11 Smoke Checklist** | (1) Cold start `< 150 ms`; (2) WebView2 render + adblock; (3) `Ctrl+O` >1 GB local MP4 seek + fullscreen; (4) Pause/resume/cancel-all + restart-resume download; (5) Private/Ember zero-disk trace; (6) `Browso-Setup.exe` install/update/rollback | PowerShell smoke harness + manual pre-release pass |

---

## 4. Troubleshooting Quick Reference

| Symptom | Likely Cause | First Check / Fix |
|---|---|---|
| Profile directory fails to create | `BROWSO_DATA` or `%LOCALAPPDATA%\Browso` ACLs | Verify write permissions or use portable `data/` beside `Browso.exe`. |
| WebView2 blank / crashes | Missing/corrupt Evergreen WebView2 Runtime | Check `browso://diagnostics`; reinstall Microsoft WebView2 Evergreen Runtime. |
| Settings reset after power loss | Corrupt JSON quarantined by Lane 1 | Inspect `*.corrupt.<ts>` in profile folder; restore valid backup. |
| Download won't segment | Server omits `Accept-Ranges: bytes` or requires session auth | Expected fallback to single stream or WebView2 native download. |
| Update rejected | SHA-256 mismatch or unconfigured `BROWSO_UPDATE_REPO` | Verify release `SHA256SUMS.txt` and `gh attestation verify`. |

---

## 5. Greenfield Build Roadmap (M0 -> M5 to v1.0.0)

| Milestone | Duration | Deliverables | Exit Gate |
|---|---|---|---|
| **M0: Repo, Workspace & Telemetry** | Week 1 | Init Git repo, 5-crate Cargo workspace, Blood-style `effects.rs` traits, `browso-runtime::telemetry`, `build.ps1`, and Windows GitHub Actions CI. | `cargo test --workspace` & CI green in `< 3 s` for core crates. |
| **M1: Native Win32 Shell & Pre-Warmed WebView2** | Weeks 2–3 | Single-instance mutex, Win32 window chrome, dirty-rect backbuffer, 2-phase `DeferredUiAction` queue, post-paint WebView2 pre-warming, tabs/groups/Ember tabs, adaptive timers. | Cold shell paint `< 150 ms`; idle CPU `< 0.5%`; zero `RefCell` panics. |
| **M2: 4-Lane Runtime, Async Store & Core Browser** | Weeks 4–5 | Lane 1 debounced JSON store + DPAPI, Lane 2 bounded compute pool, EasyList adblocker, encrypted DNS, profiles, Living Crater off-thread wallpaper, bundled `rusqlite` browser importer. | Zero disk/network I/O on Lane 0; atomic crash-recovery & adblock tests green. |
| **M3: IDM-Style Download Manager (Lane 3)** | Weeks 6–8 | `DownloadQueue`, `downloads_queue.json` restart recovery, sparse `.part` `RangeEngine` with dynamic work-stealing, atomic `TokenBucket` caps, batch import, category folders, WebView2 fallback + MOTW `ZoneId=3`. | Local mock HTTP Range & restart-recovery suite 100% green. |
| **M4: Standalone Media Player** | Weeks 9–10 | `Ctrl+O` multi-select picker, drag-and-drop, nonce-scoped `206`-range virtual host (`media.browso.local`), dedicated player tab + session playlist, Lane 2 `.srt`->`.vtt` converter, embedded `hls.js`. | >2 GB local MP4 instant seek, subtitle load, and fullscreen pass on Win10/11. |
| **M5: Installer, Extensions, Opt-In Sync & v1.0.0** | Weeks 11–12 | `Browso-Setup.exe` (install/silent `--update`/rollback), CRX/folder extension loader, `semver` SHA-256 updater, optional PKCE/Drive 3-way sync (`proptest`), `browso://diagnostics`, full Windows smoke pass. | Tag `v1.0.0`, verify attestations, publish `Browso-Setup.exe` & `Browso-Portable.zip`. |
