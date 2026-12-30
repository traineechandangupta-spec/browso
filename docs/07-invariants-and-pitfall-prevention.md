# 07 — Architectural Invariants & Pitfall Prevention

**Purpose:** Prevent every structural defect, latency trap, and COM/Win32 footgun identified in the reference docs from ever entering the greenfield codebase.

---

## 1. Day-1 Pitfall Prevention Table (12 Solved Up Front)

| # | Pitfall Seen in Reference Docs | Greenfield Prevention Rule (Built From Line 1) | Enforced In |
|---|---|---|---|
| **P-01** | **Hardcoded Upstream Repo URLs** | Parameterize update repo via build-time `BROWSO_UPDATE_REPO` (default disabled until configured); never hardcode third-party repos. | `browso-app::integrations::update` |
| **P-02** | **Monolithic `app.rs` / `ui.rs` / `engine.rs`** | Start with the 5-crate workspace (`browso-core`, `browso-runtime`, `browso-download`, `browso-app`, `browso-setup`) and focused submodules (`state/*`, `ui/*`, `engine/*`). Cap files at ~400–600 LOC. | Workspace layout |
| **P-03** | **`RefCell<App>` Modal Reentrancy Panics** | Use a strict 2-phase **Command Queue**: `events::drain()` mutates `AppState` and returns `Vec<DeferredUiAction>` (menus, `IFileOpenDialog`, dialogs), executed *after* the mutable borrow drops. | `browso-app::state::{events,commands}` |
| **P-04** | **Ad-Hoc `std::thread::spawn` & UI Disk I/O** | Route all persistence through Lane 1 and all background work through Lanes 2–3. Ban direct `std::thread::spawn` in feature modules; add debug-build UI-thread I/O assertions. | `browso-runtime` |
| **P-05** | **Always-On 15ms/33ms/5s Polling Timers** | Use demand-driven animation timers (`KillTimer` on settle/minimize/unfocus), 60s coarse idle tick, and max 4 Hz coalesced worker snapshots. | `browso-app::ui`, `main.rs` |
| **P-06** | **Fragile Dynamic `winsqlite3.dll` Loading** | Use statically bundled `rusqlite` over a temporary copy of Chrome/Firefox SQLite files so locked browser DBs or missing Windows DLLs never fail imports. | `browso-app::import` |
| **P-07** | **Zero Local Observability / Latency Metrics** | Ship `browso-runtime::telemetry` (512-entry lock-free ring buffer + atomic latency histograms) and `browso://diagnostics` from Milestone 0. | `browso-runtime::telemetry` |
| **P-08** | **Naive 3-Part SemVer Comparison** | Use the standard `semver` crate in `browso-core::semver_check` (stable channel skips prerelease tags unless opted in). | `browso-core::semver_check` |
| **P-09** | **Lossy Sync Merge Heuristics** | Implement deterministic 3-way merge with tombstone tracking in `browso-core::sync_merge`, verified by 1,000-case `proptest` randomized suites. | `browso-core::sync_merge` |
| **P-10** | **Untested Installer & COM Lifecycle** | Write `cargo test -p browso-setup` for path/rollback logic and include a PowerShell Windows smoke harness in CI from Milestone 1. | `browso-setup`, `.github/workflows` |
| **P-11** | **Mixed-Language Filenames & Env Vars** | Standardize 100% on English filenames (`settings.json`, `bookmarks.json`, `history.json`, `session.json`, `window.json`, `downloads_queue.json`, `*.corrupt.<ts>`) and `BROWSO_*` env vars. | `browso-core::model` |
| **P-12** | **Mandatory Cloud Worker SPOF** | Keep Google Drive sync and its optional Cloudflare Worker completely decoupled; core app has zero external server requirements. | `browso-app::integrations`, `server/` |

---

## 2. Hard System Invariants (Never Violate)

1. **Single-Instance Profile Mutex:** Every normal profile owns a deterministic Windows mutex derived from its canonical data directory; `--private` bypasses mutex acquisition.
2. **Strict COM / Win32 STA Affinity:** `HWND`, GDI+/D2D handles, and `ICoreWebView2*` pointers MUST NEVER leave Lane 0 (main thread).
3. **Zero Reentrant State Borrows:** Modal menus, file dialogs, and OS prompts execute strictly via `DeferredUiAction` outside `AppState` mutable borrows.
4. **Atomic & Non-Destructive Writes:** Every JSON save writes `<file>.tmp`, flushes critical files, and atomically swaps via `MoveFileExW`; corrupt JSON is quarantined to `*.corrupt.<ts>`, never silently overwritten.
5. **Private / Ember Boundary:** Private windows and Ember tabs never touch `account.token`, `sync.json`, `history.json`, `session.json`, `downloads_queue.json`, or `media_resume_local`.
6. **Secret Hygiene:** Zero OAuth secrets, refresh tokens, or `google.json` files in Git, build outputs, logs, or download checkpoints.
7. **Verified Updates Only:** Update installers must come from the configured HTTPS GitHub Releases prefix and pass SHA-256 verification *before* execution.
8. **Download File Safety:** Final files are never overwritten; `.part` files are removed on cancel; completed downloads receive Windows `Zone.Identifier` (`ZoneId=3`).
9. **Toast XML Sanitization:** All untrusted strings passed to Windows notifications escape XML entities and strip ASCII control characters.
10. **Zip-Slip & Reload Idempotency:** CRX extraction validates every archive entry against path traversal (`../`) and keeps manifest adaptation idempotent across reloads.
