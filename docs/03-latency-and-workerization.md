# 03 — Latency Optimization & 4-Lane Workerization Plan

---

## 1. Latency Budgets & Built-In Instrumentation

Build `browso-runtime::telemetry` from Milestone 0 so every feature is measured against hard latency budgets from Day 1 (zero-allocation atomic counters + 512-entry lock-free ring buffer; zero network upload):

| Metric | Target Budget (v1.0.0) | Measurement Point |
|---|---|---|
| `startup_to_shell_paint_ms` | **< 150 ms** (cold), **< 60 ms** (warm) | `main()` entry -> first `WM_PAINT` completion |
| `webview2_env_ready_ms` | **< 250 ms** perceived (pre-warmed in bg) | `CreateCoreWebView2EnvironmentWithOptions` callback |
| `ui_event_drain_us` | **< 2,000 us** (p95), **< 8,000 us** (p99) | `events::drain()` start -> end |
| `input_to_paint_ms` | **< 16 ms** (60 Hz) / **< 8 ms** (120 Hz) | `WM_INPUT`/`WM_KEYDOWN` -> `EndPaint` |
| `idle_cpu_pct` | **< 0.5%** unfocused; **0.0%** minimized | Process CPU delta over 30s idle |
| `worker_queue_wait_ms` | **< 5 ms** (High), **< 50 ms** (Normal) | Job enqueue -> worker pop |

---

## 2. Startup Critical Path (Sub-150 ms First Paint)

Keep the pre-paint path strictly minimal:

1. **T+0 ms (Synchronous Minimal Boot on Lane 0):**
   - Acquire profile single-instance mutex (`Local\BrowsoProfile_<sha256_prefix>`). If already held, forward CLI args/URLs via `WM_COPYDATA` and exit immediately (`< 15 ms`).
   - Read ONLY `window.json` (bounds/DPI) and `settings.json` (theme/flags) — both `< 8 KB`.
   - Create Win32 window and issue immediate first `WM_PAINT` using solid/gradient theme surface.
2. **T+20 ms (Post-Paint Asynchronous Warm-Up):**
   - **Lane 0 (Idle callback):** Kick off `CreateCoreWebView2EnvironmentWithOptions` immediately after first paint so the Chromium host process is warm before the user finishes typing a URL.
   - **Lane 1 (Persistence Thread):** Asynchronously load `bookmarks.json`, `history.json`, `session.json`, and `downloads_queue.json`; post `WorkerEvent::ProfileLoaded` to Lane 0.
   - **Lane 2 (Compute Pool):** Compile bundled EasyList/EasyPrivacy filter trie, decode wallpaper bitmap at exact window DPI, and defer optional update checks (`T + 10s`) and optional Drive sync (`T + 15s`).

---

## 3. Adaptive Timers & Dirty-Rect Rendering

Never run continuous polling timers:
- **Animation Timer (`ANIM_ID`):** Active **only** while an animation, Living Crater motion, or visible download progress bar is rendering in the foreground. Call `KillTimer` immediately when transitions settle, window minimizes (`SIZE_MINIMIZED`), or window loses focus (`WM_ACTIVATE == WA_INACTIVE` for Living Crater).
- **Maintenance Tick:** Single coarse **60s** timer for Ember-tab burn and Fire Meter memory checks; suspended completely when minimized with no active Ember tabs or downloads.
- **Throttled Worker Snapshots:** Lane 3 pushes `WorkerEvent::DownloadSnapshot` at **max 4 Hz (250 ms)** instead of per-chunk UI repaints.
- **Dirty-Rect Backbuffer:** Cache static tab bar / toolbar bitmaps in an off-screen DIB section and call `InvalidateRect(&dirty_rc, FALSE)` only for changed strips.

---

## 4. The 4-Lane Bounded Worker Architecture

Direct `std::thread::spawn` in feature modules is **banned** (enforced via clippy/code review). All background work runs on explicit lanes:

```rust
// crates/browso-runtime/src/lib.rs
pub enum JobPriority { High, Normal, Low }

#[derive(Clone)]
pub struct CancellationToken(Arc<AtomicBool>);

pub enum WorkerEvent {
    ProfileLoaded(LoadedProfile),
    PersistError { file: &'static str, err: String },
    AdblockCompiled(Arc<FilterEngine>),
    WallpaperDecoded { gen_id: u64, rgba: Vec<u8>, w: u32, h: u32 },
    TranslateResult { req_id: u64, result: Result<String, String> },
    DownloadSnapshot(Vec<DownloadProgress>), // Coalesced max 4 Hz
    MediaProbed { tab_id: u64, meta: MediaMetadata },
    SubtitleConverted { tab_id: u64, vtt: String },
    UpdateAvailable(ReleaseInfo),
    SyncCompleted(SyncReport),
    ExtensionReady(ExtensionInstallResult),
}
```

### Coalesced UI Wakeup Protocol (Zero Message-Queue Flooding)
Workers send `WorkerEvent` into a bounded `crossbeam_channel::Sender<WorkerEvent>` (capacity 512). An atomic `WAKEUP_PENDING: AtomicBool` guarantees at most **one** `PostMessageW(hwnd, WM_APP_WORKER_DONE, 0, 0)` is queued in Win32 at a time. On receipt, Lane 0 clears `WAKEUP_PENDING` and drains at most 32 events per frame slice to protect the `< 8 ms` frame budget.

### Lane Allocation Matrix

| Lane | Threading Model | Strict Constraints | Owned Workloads |
|---|---|---|---|
| **Lane 0: UI & COM STA** | Main thread (1 thread) | Owns `HWND`, GDI+/D2D, `ICoreWebView2`, `AppState`. **NEVER** executes disk I/O, JSON serde, SQLite, zip, or blocking HTTP. | Win32 message loop, painting, input, WebView2 callbacks, `DeferredUiAction` dispatch. |
| **Lane 1: Persistence & Crypto** | 1 serialized thread | Owns all profile disk writes; coalesces dirty snapshots (250–1000 ms) and flushes synchronously on `WM_CLOSE`. | `settings.json`, `bookmarks.json`, `history.json`, `session.json`, `window.json`, `downloads_queue.json`, DPAPI encrypt/decrypt. |
| **Lane 2: Bounded Compute Pool** | Fixed pool: `clamp(num_cpus - 1, 2, 4)` threads | Priority queue (`High` > `Normal` > `Low`); per-job `CancellationToken`; per-job timeout. | EasyList compile, wallpaper decode/resize, `.srt`->`.vtt` & media header probe, CRX unzip/adapt, Chrome/Firefox SQLite import, translation, OAuth loopback, Drive sync merge, update check. |
| **Lane 3: Download & Media Transfers** | Dedicated I/O pool (max 16 sockets globally) | Long-lived cancellable streams governed by `DownloadQueue` + `TokenBucket`. Never starves Lane 2 interactive jobs. | Multi-segment HTTP Range downloads, direct-media downloads, unencrypted HLS segment fetch & mux, SHA-256 update installer download. |

---

## 5. Job Retry, Idempotency & Shutdown Policy

| Job Type | Lane | Retry / Backoff | Cancellation / Shutdown |
|---|---|---|---|
| Profile Save | Lane 1 | 1 immediate retry on `ERROR_SHARING_VIOLATION` (50 ms) | Synchronous final flush before process exit (1.5 s max budget) |
| Wallpaper Decode | Lane 2 (High) | Fallback to solid theme color | Generation ID (`gen_id`) cancels stale decodes on rapid resize |
| Media Probe / `.srt` | Lane 2 (High) | None; inline player warning | Cancelled on tab close |
| Translation | Lane 2 (High) | 1 retry on transient 5xx (500 ms); 6 s timeout | Cancelled on tab close or new selection |
| Adblock Compile | Lane 2 (Normal) | Fallback to bundled snapshot | Cooperative token checked between rule chunks |
| Drive Sync (Opt-in) | Lane 2 (Low) | Exponential backoff (`180s -> 360s -> 900s`) | Cancelled on sign-out or private mode |
| HTTP Download / HLS | Lane 3 | 5 retries with jittered backoff (`1s, 2s, 4s, 8s, 16s`) | Pause checkpoints byte offsets; cancel deletes `.part` |
