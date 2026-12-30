# 05 — IDM-Style Download Manager Specification

**Crate:** `crates/browso-download` (Lane 3 Transfer Pool)

---

## 1. Scope & Explicit Non-Goals

Browso's built-in download manager provides IDM-class speed, crash recovery, and queue control inside a lightweight native footprint:
- **In Scope:** Resumable HTTP/HTTPS downloads, multi-connection HTTP Range segmentation, persistent queue & scheduling, global + per-job bandwidth caps, direct-link & batch URL capture, category auto-folders, SHA-256/ETag verification, and direct-media / unencrypted HLS capture.
- **Explicit Non-Goals:** YouTube downloading, DRM/CDM circumvention, encrypted HLS decryption, live-stream recording, or exporting cookies beyond the originating download request. Unsupported auth/blob flows fall back transparently to WebView2's native downloader.

---

## 2. Locked Engine Defaults

| Parameter | Default Value | Configurable Range |
|---|---|---|
| Segmentation enabled | `true` (for files `>= 2 MB` with `Accept-Ranges: bytes` + `Content-Length`) | Toggleable (`dl_segmentation_enabled`) |
| Max active concurrent downloads | `4` | `1..16` |
| Segments per file | Adaptive: `2–10 MB` -> 2, `10–50 MB` -> 4, `> 50 MB` -> 8 | `1..16` |
| Global max simultaneous connections | `16` (shared across all active segmented & HLS jobs) | `4..64` |
| Global bandwidth cap | `0` (Unlimited) | `0` or `64 KB/s .. 100 MB/s` |
| Retry policy (transient 5xx / timeout) | `5` retries, jittered exponential backoff (`1s, 2s, 4s, 8s, 16s`) | Bounded policy |
| Batch URL import limit | `500` URLs per batch | Hard cap for memory safety |
| Category folders | Opt-in (`Documents`, `Video`, `Audio`, `Archives`, `Programs`, `Other`) | User-editable in Settings |

---

## 3. State Machine & Lane 3 Engine Design

```mermaid
stateDiagram-v2
  [*] --> Queued
  Queued --> Probing : Active slot acquired
  Probing --> Downloading : Range or Single stream ready
  Probing --> WebViewFallback : Unsupported auth/protocol
  Downloading --> Paused : User pause / App shutdown
  Paused --> Queued : User resume / App restart
  Downloading --> Finalizing : All segments complete
  Finalizing --> Completed : Atomic rename + ZoneId=3
  Downloading --> Failed : Retries exhausted / Disk full
  Failed --> Queued : User retry
  Queued --> Canceled : User cancel
  Downloading --> Canceled : User cancel (.part deleted)
  Paused --> Canceled : User cancel (.part deleted)
```

### Key Modules in `crates/browso-download`
1. **`queue.rs` (`DownloadQueue`):** Owns job states, active slot semaphore, optional start/stop time scheduler, and bulk controls (`Pause All`, `Resume All`, `Cancel All`). Persists checkpoints via Lane 1 to `downloads_queue.json`.
2. **`range.rs` (`RangeEngine`):**
   - Probes `HEAD` (with `Range: bytes=0-0` fallback) for `Accept-Ranges: bytes`, `Content-Length`, `ETag`/`Last-Modified`, and `Content-Disposition` filename.
   - Pre-allocates a single sparse `.part` file (`SetFilePointerEx` + `SetEndOfFile`) and writes each segment directly at its byte offset using independent `FILE_SHARE_WRITE` handles — **zero post-download concatenation latency and zero 2x disk-space spike**.
   - **Dynamic work-stealing:** When a fast segment finishes early, it bisects the largest remaining incomplete segment (`> 2 MB` left) so slow tail connections never stall completion.
3. **`throttle.rs` (`TokenBucket`):** Lock-free atomic token bucket shared across Lane 3 workers supporting both global and per-job caps. Checks pause/cancel tokens every `16 KB` chunk so pause/cancel responds in `< 50 ms` even at `64 KB/s`.
4. **`bridge.rs` (`WebViewAdapter`):** Optionally intercepts WebView2 downloads, passing origin-scoped `Cookie`/`Referer`/`User-Agent` in memory only (never persisted to disk). Falls back cleanly to WebView2 on 401/403 or JS blob URLs.

---

## 4. Crash-Safe Persistence & Security Invariants

- **Checkpoint Schema (`downloads_queue.json`):** Stores `job_id`, `url`, `final_path`, `part_path`, `total_bytes`, `etag`, `last_modified`, `range_supported`, `segments: Vec<{start, end, written}>`, `status`, `category`, `retry_count`, `created_at`, `updated_at`. Never stores passwords, OAuth tokens, or raw `Cookie` headers.
- **No Overwrite Guarantee:** Collision naming (`file (1).ext`, `file (2).ext`) runs atomically via `CREATE_NEW` claim logic before renaming `.part` -> final file.
- **Mark of the Web (MOTW):** Completed files receive Windows `Zone.Identifier` NTFS Alternate Data Stream (`ZoneId=3`).
- **URL & Path Hardening:** Allowlist `http://` and `https://` only; max 10 redirects; reject `file://`, `javascript:`, `..` traversal, and Windows reserved device names (`CON`, `NUL`, `PRN`, `AUX`, `COM1-9`, `LPT1-9`).
- **Private Mode:** Downloads from `--private` or Ember tabs stay strictly in memory and are never written to `downloads_queue.json`.

---

## 5. Phased Verification (Using Blood-Style Fake `HttpTransport` + Local Mock Server)

| Phase | Scope | Exit Gate |
|---|---|---|
| **P1: Queue & Single-Stream Resume** | `DownloadQueue`, Lane 1 `downloads_queue.json`, `ETag` resume, bounded retries | Interrupted download resumes at exact byte offset across restart; non-range server restarts cleanly. |
| **P2: Multi-Segment & Work-Stealing** | Sparse `.part` offset writer, global connection cap, dynamic bisection | 8-segment download matches SHA-256 of source; cancel removes `.part`; disk-full fails cleanly. |
| **P3: Throttling & Scheduling** | Shared `TokenBucket`, global + per-job caps, scheduler, 4 Hz UI snapshots | Sum of active speeds within +/-5% of global cap; pause responds in `< 50 ms` at `64 KB/s`. |
| **P4: Capture & WebView2 Bridge** | Context-menu capture, batch import (up to 500), WebView2 intercept + fallback | Private-mode downloads leave zero disk trace; unsafe schemes/filenames rejected. |
