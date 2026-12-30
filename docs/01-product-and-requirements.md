# 01 — Product Charter, Requirements & Traceability

**Scope:** Greenfield standalone v1.0.0 build of Browso (zero legacy code dependencies)

---

## 1. Product Charter & Vision

**Browso** is a lightweight, local-first, MIT-licensed 64-bit Windows desktop application uniting three tools in a single fast native shell:
1. **Native Lightweight Browser:** Rust/Win32 chrome with Microsoft WebView2 rendering, built-in ad/tracker blocking, encrypted DNS, isolated profiles, tab groups, and self-destructing Ember tabs.
2. **IDM-Style Download Manager:** Resumable, multi-segment HTTP Range downloads, persistent queue, scheduling, global/per-job bandwidth caps, and direct-media/unencrypted-HLS capture.
3. **Standalone Media Player:** Instant local audio/video playback (`Ctrl+O` or drag-and-drop), dedicated player tab with session playlists, keyboard transport, and local `.srt`/`.vtt` subtitles.

### Core Standalone Principles
- **100% Functional Offline / Zero Mandatory Cloud:** Browsing, ad-blocking, downloads, media playback, and profiles require zero external servers or accounts. Self-update and Google Drive sync are strictly opt-in.
- **Zero Telemetry & Zero Ads:** No first-party analytics, no sponsored start-page tiles, no account walls.
- **Minimal Footprint:** Cold startup to interactive native shell `< 150 ms`; shell idle RAM `< 45 MB` (before WebView2 tab spawn); unfocused idle CPU `< 0.5%`.
- **Single-File Portability:** Distributed as a portable archive (`Browso-Portable.zip`) or a per-user non-admin installer (`Browso-Setup.exe`).

### Locked v1.0.0 Decisions
| Decision Area | Locked Greenfield Standard |
|---|---|
| Target OS & Toolchain | Windows 10 (1903+) / Windows 11 (64-bit), Rust MSRV `1.82+` (`x86_64-pc-windows-msvc`), WebView2 Evergreen Runtime. |
| Primary Personas | (1) Speed/privacy Windows browser user, (2) Heavy downloader wanting native IDM controls, (3) Local media user wanting instant playback without heavy media suites. |
| License & Distribution | MIT license; zero monetization hooks; releases distributed via user-configured GitHub Releases repo (`[YOUR_ORG/browso]`). |
| Release Quality Gate | `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace` green, plus Windows 10/11 smoke checklist. |

---

## 2. Functional Requirements (SRS) & Module Traceability

Every module in the greenfield workspace maps directly to a requirement (zero orphaned modules):

| ID | Requirement | Implementing Crate / Module | Verification |
|---|---|---|---|
| **FR-001** | Single normal window per profile mutex; unlimited isolated `--private` windows | `browso-app::main` | Mutex & CLI handoff unit/smoke tests |
| **FR-002** | Create, switch, and isolate named profiles (`profiles/<clean-name>`) | `browso-core::model`, `browso-app::state::profiles` | Sanitization & isolation tests |
| **FR-003** | Async write-behind JSON persistence for settings, bookmarks, history (cap 5,000), and session | `browso-runtime::persist`, `browso-core::model` | Atomic rename & corruption recovery tests |
| **FR-004** | WebView2 page rendering with post-paint background environment pre-warming & Fire Meter memory limits | `browso-app::engine::{webview,prewarm}` | Windows WebView2 smoke + startup trace |
| **FR-005** | EasyList/EasyPrivacy ad/tracker & scam/popup blocking compiled off UI thread | `browso-core::adblock`, `browso-runtime::pool` | Matcher unit & benchmark tests |
| **FR-006** | Import bookmarks/history/passwords from Chrome/Firefox/CSV via safe temp-copy SQLite | `browso-app::import` | Fixture SQLite & CSV unit tests |
| **FR-007** | Optional Google Drive sync (bookmarks, history, non-local settings) via PKCE + DPAPI | `browso-core::sync_merge`, `browso-app::integrations::{google,sync}` | `proptest` 3-way merge + OAuth loopback tests |
| **FR-008** | Discover and SHA-256-verify updates from configured GitHub Releases feed | `browso-app::integrations::update`, `browso-core::semver_check` | Mock release JSON + digest mismatch tests |
| **FR-009** | Install, adapt, reload, and remove CRX/folder Chrome extensions off UI thread | `browso-app::integrations::{crx,ext}` | Zip-slip + manifest idempotency tests |
| **FR-010** | Per-user non-admin install, silent `--update`, rollback, and clean uninstall | `browso-setup` | `cargo test -p browso-setup` + Windows smoke |
| **FR-011** | Local & direct-URL media player (`Ctrl+O`, drag-and-drop, `206`-range virtual host, session playlist, `.srt`->`.vtt`) | `browso-app::ui::player`, `browso-app::engine::media_bridge` | Subtitle conversion unit + Windows >1 GB seek smoke |
| **FR-012** | IDM-style download manager: pause/resume/cancel all, crash recovery, HTTP Range segmentation, queue, token-bucket cap | `browso-download`, `browso-app::ui::downloads` | Local mock HTTP Range & restart-recovery suite |
| **FR-013** | Page/selection translation via Lane 2 bounded compute pool | `browso-app::integrations::translate`, `browso-runtime::pool` | Cancellation & timeout tests |
| **FR-014** | Windows toast notifications with XML sanitization and click-to-focus | `browso-app::integrations::note` | XML escaping unit + Windows toast smoke |
| **FR-015** | Living Crater / custom wallpaper decoded off UI thread with pause-on-idle | `browso-app::ui::scene`, `browso-runtime::pool` | Generation-ID cancel & idle CPU test |
| **FR-016** | Zero-telemetry local diagnostics view (`browso://diagnostics`) & latency trace | `browso-runtime::telemetry`, `browso-app::ui` | Ring-buffer counter & redaction tests |

---

## 3. Non-Functional Requirements (NFR)

| ID | Category | Target | Verification |
|---|---|---|---|
| **NFR-001** | Cold Startup | `< 150 ms` to first painted native shell window (`WM_PAINT`) | Local startup trace counter |
| **NFR-002** | UI Responsiveness | `< 16 ms` (p95) input-to-paint; zero disk/network calls on Lane 0 | Debug-build UI-thread I/O assertion |
| **NFR-003** | Idle Efficiency | `< 0.5%` CPU unfocused; `0.0%` minimized (zero active poll timers) | 30s Windows idle CPU check |
| **NFR-004** | Credential Safety | Refresh tokens DPAPI-encrypted; zero secrets in binaries, logs, or download metadata | CI secret-hygiene scan + unit tests |
| **NFR-005** | Crash Safety | Atomic `.tmp` -> `MoveFileExW` writes; corrupt JSON quarantined to `*.corrupt.<ts>` | Crash/corruption unit tests |
| **NFR-006** | Update Integrity | HTTPS allowlisted release URL + mandatory SHA-256 verification before execution | Tampered-digest rejection test |
| **NFR-007** | Fast Test Loop | Core domain & download unit tests compile and pass in `< 3 s` incrementally | `cargo test -p browso-core -p browso-download` |

---

## 4. Core User Flows

1. **Instant Launch & Pre-Warmed Browsing:** `Browso.exe` acquires the profile mutex, loads only `window.json` + `settings.json`, paints the native chrome immediately (`< 150 ms`), and pre-warms WebView2 in the background while Lane 1 loads bookmarks/history/session.
2. **Private & Ember Tabs:** `--private` windows and Ember tabs run with ephemeral WebView2 storage and zero writes to `history.json`, `session.json`, `downloads_queue.json`, or `account.token`. Ember tabs auto-burn after `burn_min`.
3. **IDM-Style Download Flow:** Downloads enter `DownloadQueue` -> Lane 3 probes `Accept-Ranges` & `Content-Length` -> allocates a single sparse `.part` file -> streams up to 8 segments with global/per-job token-bucket throttling -> atomically renames to final path + writes Windows `Zone.Identifier` (`ZoneId=3`).
4. **Media Playback Flow:** User picks or drops local audio/video files -> Browso maps only those explicit file handles onto a session-nonce `https://media.browso.local/<nonce>` virtual host supporting `206 Partial Content` seeking -> plays in a dedicated player tab with session playlist and keyboard shortcuts.
5. **Opt-In Sync & Self-Update:** Optional Google Drive sync uses loopback PKCE OAuth + DPAPI token; optional self-update checks configured GitHub Releases, verifies SHA-256 in Lane 3, and hands off to `Browso-Setup.exe --update`.

---

## 5. Product Glossary

| Term | Identifier | Meaning |
|---|---|---|
| **Profile** | `profiles/<clean-name>` | Isolated browser state directory (`[A-Za-z0-9 _-]`, max 40 chars) |
| **Ember Tab** | `TabKind::Ember`, `burn_min` | Ephemeral private tab that auto-burns cookies/history after configured minutes |
| **Fire Meter** | `mem_limit`, memory HUD | Live memory indicator and automatic background tab sleeper |
| **Living Crater** | `live_wall`, `ui::scene` | Dynamic start-page wallpaper (automatically paused when unfocused/minimized) |
| **Worker Lanes 0-3** | `browso-runtime` | Strict thread separation: UI/COM STA (0), Persistence (1), Compute (2), Transfers (3) |
