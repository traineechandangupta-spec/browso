# 04 — Storage, Data Model, Environment & Privacy

---

## 1. Profile Directory Resolution

Browso resolves its profile root in strict priority order:
1. `BROWSO_DATA` environment variable (explicit override for testing or custom storage).
2. Portable mode: `data/` folder located alongside `Browso.exe`.
3. Installed mode: `%LOCALAPPDATA%\Browso`.

Named profiles live under `<root>/profiles/<clean-name>/` (sanitized to `[A-Za-z0-9 _-]`, max 40 chars, case-collision checked).

---

## 2. Clean English Profile Schema (`schema_ver: 1`)

Every JSON file includes an explicit `schema_ver` field and uses `#[serde(default)]` for forward/backward compatibility:

| File | Struct (`browso-core`) | Synced (Opt-in)? | Retention & Constraints |
|---|---|---|---|
| `settings.json` | `Settings` | Partial (excludes device-local paths & GPU flags) | Loaded at T+0ms; atomic `.tmp` -> rename |
| `bookmarks.json` | `Vec<Bookmark>` | Yes (3-way merged by URL) | Folders exist while non-empty |
| `history.json` | `Vec<Visit>` | Yes (deduped by `(time, url)`) | Capped at `HISTORY_MAX = 5000` |
| `session.json` | `Session` (tabs, active index, groups) | No | Excludes private & Ember tabs |
| `window.json` | `WindowPlace` (bounds, maximized, DPI) | No | Loaded at T+0ms |
| `downloads_queue.json` | `DownloadQueueState` | No | Active, queued, paused, completed records |
| `account.token` | DPAPI-encrypted refresh token bytes | No | Bound to Windows user; deleted on sign-out |
| `sync.json` | `SyncMarker` (remote timestamp + local hash) | No | Deleted on sign-out |
| `google.json` | Optional user-supplied OAuth client config | No | Never shipped in build artifacts |

```mermaid
erDiagram
  PROFILE ||--|| SETTINGS : configures
  PROFILE ||--o{ BOOKMARK : contains
  PROFILE ||--o{ VISIT : records
  PROFILE ||--|| SESSION : restores
  PROFILE ||--|| DOWNLOAD_QUEUE : tracks
  SESSION ||--o{ SAVED_TAB : contains
  SESSION ||--o{ TAB_GROUP : groups
  DOWNLOAD_QUEUE ||--o{ DOWNLOAD_JOB : manages
```

---

## 3. Async Write-Behind Persistence Protocol (Lane 1)

All profile mutations execute on Lane 1 (`browso-runtime::persist`) so Lane 0 never touches disk:
1. Lane 0 mutates in-memory `AppState` and sends `PersistCmd::MarkDirty(StoreKind, Arc<Snapshot>)` to Lane 1.
2. Lane 1 coalesces bursts with per-store debounce windows:
   - `window.json` (resize/move): **500 ms**
   - `history.json` / `session.json`: **1,000 ms**
   - `settings.json` / `bookmarks.json`: **250 ms**
   - `downloads_queue.json`: **500 ms** (progress checkpoints) or **immediate** on state transitions (started/paused/completed/canceled).
3. Atomic write sequence: serialize JSON -> write `<file>.tmp` -> `FlushFileBuffers` (for `settings.json` and `downloads_queue.json`) -> `MoveFileExW(tmp, target, MOVEFILE_REPLACE_EXISTING)`.
4. Corruption quarantine: If `serde_json::from_slice` fails on load, rename the damaged file to `<file>.corrupt.<timestamp>`, record a ring-buffer diagnostic, and return clean defaults (never silently destroying user data).
5. Shutdown barrier: On `WM_CLOSE`, Lane 0 sends `PersistCmd::FlushAndExit` and waits up to **1,500 ms** for Lane 1 to commit all dirty snapshots.

---

## 4. Environment Variables & Feature Flags

| Variable | Purpose | Default |
|---|---|---|
| `BROWSO_DATA` | Override profile base directory | Portable `data/` or `%LOCALAPPDATA%\Browso` |
| `BROWSO_WV2_ARGS` | Extra WebView2 launch flags | Empty |
| `BROWSO_UPDATE_REPO` | Build-time/runtime GitHub repo (`owner/repo`) for updates | Configured at build time |
| `BROWSO_TEST_UPDATE_URL` | Local mock update feed URL for integration tests | Unset |
| `BROWSO_TRACE` | Enable local startup/latency trace file (`1`) | `0` |

**Core Persisted Settings (`Settings`):**
`adblock` (`true`), `drive_sync` (`false`), `updates` (`true`), `no_notes` (`false`), `ram_cache` (`false`), `no_gpu` (`false`), `web_dark` (`false`), `ask_dl` (`false`), `burn_min` (`15`), `mem_limit` (`0` = auto), `dl_max_active` (`4`), `dl_segments_per_file` (`8`), `dl_max_connections` (`16`), `dl_global_kbps` (`0` = unlimited), `dl_segmentation_enabled` (`true`), `media_resume_local` (`false`).

---

## 5. Privacy & Private-Mode Invariants

- **Private Windows (`--private`) & Ember Tabs:** Isolated ephemeral WebView2 user-data directory cleaned on exit; never read or write `account.token`, `sync.json`, `history.json`, `session.json`, `downloads_queue.json`, or `media_resume_local`.
- **Zero Credential Leakage:** `downloads_queue.json` never persists passwords, OAuth tokens, or raw `Cookie` headers; signed query parameters are redacted in local diagnostics.
- **Local-First Boundary:** Zero browsing, download, or media data ever leaves the device unless the user explicitly enables optional Google Drive Sync (which syncs only `bookmarks.json`, `history.json`, and non-device-local `settings.json`).
