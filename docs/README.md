# Browso Standalone App — Greenfield Engineering Plan

**Target Release:** Browso v1.0.0 (Greenfield Standalone Windows Desktop App)  
**Build Mode:** Clean-room build from scratch (zero legacy codebase or upstream repo dependencies)  
**Stack:** Rust (2021) + Win32 / Direct2D-GDI+ + Microsoft WebView2 + Bounded 4-Lane Worker Runtime + Blood-Style Effect/DI Testing  
**Date:** 2026-12-30

---

## 1. Documentation Index (Consolidated from 34 Reference Docs -> 10 Clean Blueprints)

All 34 legacy/reference docs have been stripped of redundant boilerplate, `[UNKNOWN]` filler, and legacy Madify coupling, and reorganized into **10 greenfield build specifications** ready to drop into a brand-new `docs/` directory:

| # | Document | Purpose |
|---|---|---|
| 00 | **[README.md](README.md)** | Master index, 34-to-10 consolidation map, and greenfield 5-crate Rust workspace layout |
| 01 | **[01-product-and-requirements.md](01-product-and-requirements.md)** | Product charter, PRD, SRS (FR/NFR), user flows, glossary, and full module traceability |
| 02 | **[02-architecture-and-modules.md](02-architecture-and-modules.md)** | Clean-room runtime topology, crate boundaries, dependency policy, and ADRs 0001-0005 |
| 03 | **[03-latency-and-workerization.md](03-latency-and-workerization.md)** | Latency budgets, startup pipeline, adaptive timers, and 4-Lane Bounded Worker Architecture |
| 04 | **[04-storage-and-data-model.md](04-storage-and-data-model.md)** | Clean English JSON schemas, Lane 1 async write-behind store, DPAPI, `BROWSO_*` env vars, privacy |
| 05 | **[05-download-manager-spec.md](05-download-manager-spec.md)** | IDM-style download engine: resumable sparse `.part` writes, segmentation, queue, token-bucket cap |
| 06 | **[06-media-player-spec.md](06-media-player-spec.md)** | Standalone media player: picker, `206`-range virtual host, dedicated UI, session playlist, `.srt`->`.vtt` |
| 07 | **[07-invariants-and-pitfall-prevention.md](07-invariants-and-pitfall-prevention.md)** | Day-1 architectural invariants & pitfall prevention (preventing all 12 tech-debt traps from the reference docs) |
| 08 | **[08-security-and-integrations.md](08-security-and-integrations.md)** | Trust boundaries, configurable self-update & optional OAuth contracts, threat/risk register |
| 09 | **[09-build-test-and-roadmap.md](09-build-test-and-roadmap.md)** | Clean-room repo bootstrap, CI/installer (`Browso.exe`), local diagnostics, test matrix, M0-M5 roadmap |

---

## 2. Reference-Doc Consolidation Manifest (34 -> 10 Files)

| Legacy Group (Removed) | Consolidated Into | Key Greenfield Change |
|---|---|---|
| `README.md` | `README.md` | Removed all Madify branch/backup references; defined greenfield 5-crate workspace. |
| `project-charter.md`, `prd.md`, `srs.md`, `user-flows.md`, `glossary.md`, `traceability.md`, `open-questions.md` | `01-product-and-requirements.md` | Resolved all `[UNKNOWN]` questions into concrete v1.0.0 standalone defaults; zero orphaned modules. |
| `architecture.md`, `system-map.md`, `change-impact.md`, `dependencies.md`, `ADR-0001`, `ADR-0002` | `02-architecture-and-modules.md` | Designed modular crates from Day 1 (no monoliths to split later); added ADRs 0003-0005. |
| `background-jobs-and-integrations.md` | `03-latency-and-workerization.md` | Replaced ad-hoc threads with 4-Lane Bounded Worker Runtime, startup pre-warm, and adaptive timers. |
| `data-model.md`, `config-and-env.md`, `data-privacy-and-compliance.md` | `04-storage-and-data-model.md` | Eliminated all legacy Indonesian/Turkish/Madify filenames (`pengaturan.json`, `*.rusak`, `MADIFY_*`). |
| `product/idm-download-manager-plan.md` | `05-download-manager-spec.md` | Locked concrete defaults, sparse `.part` offset writes, work-stealing, and atomic token bucket. |
| `product/media-player-plan.md` | `06-media-player-spec.md` | Replaced raw `file:///` with nonce-scoped `206`-range virtual host, session playlist, and Lane 2 `.srt` parsing. |
| `tech-debt.md`, `invariants-and-gotchas.md` | `07-invariants-and-pitfall-prevention.md` | Converted post-hoc tech debt into Day-1 design rules (`DeferredUiAction`, bundled `rusqlite`, `semver`). |
| `security.md`, `api-contracts.md`, `risk-register.md`, `ownership.md` | `08-security-and-integrations.md` | Removed hardcoded `madriztra/Madify` URLs; made updates & cloud sync cleanly configurable/opt-in. |
| `dev-setup.md`, `deployment.md`, `release-process.md`, `testing.md`, `observability.md`, `runbook.md`, `troubleshooting.md`, `product/roadmap.md` | `09-build-test-and-roadmap.md` | Unified into a clean-room M0-M5 build, CI, local diagnostics, and release playbook. |

---

## 3. Greenfield Cargo Workspace Layout (Build From Day 1)

```text
browso/
├── Cargo.toml                     # Workspace root: members = ["crates/*"]
├── build.ps1                      # Build, test, secret-scan, SHA-256 manifest, and portable ZIP
├── .github/
│   └── workflows/build.yml        # Windows CI: fmt, clippy, workspace tests, attestations
├── docs/                          # THIS 10-FILE GREENFIELD PLAN
├── assets/
│   ├── browso.ico / browso.png    # Native Browso application icons
│   ├── lang.txt                   # Localization strings (key-completeness tested)
│   └── filters/                   # Bundled baseline EasyList/EasyPrivacy snapshot
├── crates/
│   ├── browso-core/               # Pure Rust, OS-agnostic domain logic (<2s headless cargo test)
│   │   └── src/
│   │       ├── effects.rs         # Blood-style capability traits (Clock, FileStore, HttpTransport, SecretStore)
│   │       ├── model/             # Settings, Bookmark, Visit, Session, DownloadJob, MediaItem
│   │       ├── adblock/           # EasyList/EasyPrivacy trie & URL matcher
│   │       ├── semver_check.rs    # Standard SemVer 2.0 release comparison
│   │       └── sync_merge.rs      # Deterministic 3-way conflict-free merge (proptest verified)
│   ├── browso-runtime/            # Bounded 4-Lane Worker Runtime & Local Telemetry
│   │   └── src/
│   │       ├── pool.rs            # Lane 2 bounded compute pool + priority + CancellationToken
│   │       ├── persist.rs         # Lane 1 debounced write-behind JSON + atomic rename + DPAPI
│   │       ├── telemetry.rs       # Zero-alloc ring-buffer trace & atomic latency counters
│   │       └── throttle.rs        # Lock-free atomic TokenBucket (global + per-job)
│   ├── browso-download/           # Lane 3 IDM-Style Download & Media Transfer Engine
│   │   └── src/
│   │       ├── queue.rs           # Persistent queue state machine, bulk ops, scheduler
│   │       ├── range.rs           # HTTP Range probe, sparse .part offset writer, work-stealing
│   │       ├── hls.rs             # Direct-media & unencrypted HLS fetcher/muxer
│   │       └── bridge.rs          # WebView2 fallback adapter & MOTW ZoneId=3 writer
│   ├── browso-app/                # Standalone Windows Executable (Browso.exe)
│   │   └── src/
│   │       ├── main.rs            # Single-instance mutex, Win32 pump, startup orchestration
│   │       ├── state/             # tabs.rs, events.rs, commands.rs (DeferredUiAction), profiles.rs
│   │       ├── engine/            # webview.rs, prewarm.rs, scripts.rs, media_bridge.rs, download_hook.rs
│   │       ├── ui/                # chrome.rs, menus.rs, settings.rs, downloads.rs, player.rs, scene.rs, gfx.rs
│   │       ├── integrations/      # update.rs, translate.rs, crx.rs, ext.rs, note.rs, google.rs, sync.rs
│   │       └── import/            # browser_import.rs (bundled rusqlite over temp DB copies), csv_passwords.rs
│   └── browso-setup/              # Standalone Per-User Installer / Updater (Browso-Setup.exe)
│       └── src/
│           ├── main.rs
│           └── work.rs            # Non-admin install, silent --update, rollback, uninstall
└── server/                        # Optional BYO Cloudflare OAuth Worker (not required for core app)
    ├── src/index.js
    ├── wrangler.jsonc
    └── test.mjs
```
