# 02 — Greenfield Architecture, Crate Boundaries & ADRs

---

## 1. Standalone Runtime Topology

Browso is built from Day 1 as a **5-crate Rust Windows workspace**. Lane 0 owns all Win32 and WebView2 COM objects; Lanes 1-3 own all I/O, compute, and network transfers.

```mermaid
flowchart TB
  subgraph UI["Lane 0: Win32 STA UI Thread (browso-app)"]
    Pump[Win32 Message Loop + DeferredUiAction Dispatcher]
    State[AppState: Tabs / Profiles / UI Chrome]
    Engine[WebView2 Controller Manager + Pre-Warmer]
    Player[Media Player Tab + Nonce Virtual Host]
  end

  subgraph Core["Pure Domain Logic (browso-core)"]
    Effects[Blood-Style Capability Traits: Clock / Fs / Http / Secret]
    Model[Schema / Settings / Validation]
    Adblock[EasyList / EasyPrivacy Matcher]
    Merge[3-Way Sync Merge & SemVer]
  end

  subgraph Workers["Background Lanes (browso-runtime & browso-download)"]
    L1[Lane 1: Async Write-Behind Store + DPAPI]
    L2[Lane 2: Bounded Compute Pool 2-4 Threads]
    L3[Lane 3: IDM Transfer Pool + Token Bucket]
    Tel[Ring-Buffer Telemetry & Latency Counters]
  end

  subgraph LocalOS["Local OS & Optional External Services"]
    Disk[(Profile JSON + Sparse .part Files)]
    WV2[Microsoft WebView2 Runtime]
    OptNet[Optional: Configured GitHub Releases / Google Sync / Translate]
  end

  Pump --> State
  State --> Engine --> WV2
  State --> Player --> WV2
  State <--> Core
  State -- "MPSC Cmd" --> L1 --> Disk
  State -- "Priority Job" --> L2
  State -- "Transfer Job" --> L3 --> Disk
  L1 & L2 & L3 -- "Coalesced WM_APP_WORKER_DONE" --> Pump
  L2 -. "Opt-in only" .-> OptNet
  State & L1 & L2 & L3 --> Tel
```

---

## 2. Crate Responsibility & Dependency Rules

Strict acyclic crate boundaries keep incremental builds fast and prevent monolithic coupling:

| Crate | Allowed Dependencies | Owned Responsibilities |
|---|---|---|
| **`browso-core`** | `serde`, `serde_json`, `semver` (zero Win32/OS APIs) | Pure data models, capability traits (`Clock`, `FileStore`, `HttpTransport`, `SecretStore`), EasyList matcher, deterministic 3-way sync merge, SemVer comparison, filename/profile sanitization. |
| **`browso-runtime`** | `browso-core`, `crossbeam-channel`, `windows` (DPAPI/file flush only) | Lane 1 debounced persistence worker, Lane 2 priority compute pool with `CancellationToken`, atomic `TokenBucket`, zero-alloc ring-buffer telemetry. |
| **`browso-download`** | `browso-core`, `browso-runtime`, WinHTTP/HTTP client | Lane 3 `DownloadQueue`, `RangeEngine` (sparse `.part` offset writer + dynamic work-stealing), unencrypted HLS muxer, WebView2 fallback adapter, Windows MOTW `Zone.Identifier`. |
| **`browso-app`** | All internal crates, `windows`, `webview2-com`, `rusqlite` (bundled) | `Browso.exe` entrypoint, single-instance mutex, modular `state/*`, `engine/*`, `ui/*`, `integrations/*`, `import/*`. |
| **`browso-setup`** | `browso-core`, `windows`, `winresource` | `Browso-Setup.exe` per-user installer, silent `--update` binary swap, rollback, uninstall. |

---

## 3. Dependency Policy

| Dependency | Version / Policy | Purpose | Upgrade Risk |
|---|---|---|---|
| `windows` | `0.62` (pin minor; minimal feature flags) | Win32, GDI+/D2D, DPAPI, WinHTTP, COM | High (ABI/COM) |
| `webview2-com` | `0.39` (pin minor) | WebView2 COM bindings | High (Engine APIs) |
| `serde` / `serde_json` | `1.x` | Schema serialization | Low |
| `crossbeam-channel` | `0.5` | Bounded lock-free worker queues | Low |
| `semver` | `1.x` | Strict SemVer 2.0 update comparison | Low |
| `rusqlite` (feature `bundled`) | `0.32+` | Safe read-only Chrome/Firefox SQLite import | Low |
| `proptest` (dev-dependency) | `1.x` | Property-based shrinking tests (Blood-style) | Low |
| `winresource` | `0.1` | Windows `.exe` icon & version metadata | Medium |

**Rule:** Never upgrade `windows` or `webview2-com` without passing the full Windows UI, WebView2, media seek, download, notification, and installer smoke checklist.

---

## 4. Architecture Decision Records (ADRs)

### ADR-0001: Native Win32 Shell with Microsoft WebView2
- **Status:** Accepted.
- **Decision:** Build native Rust/Win32 chrome (`Browso.exe`) hosting Microsoft WebView2 for web/media rendering rather than Electron/Tauri.
- **Optimization:** Pre-warm `ICoreWebView2Environment` asynchronously immediately after first shell paint; use off-screen backbuffer + dirty-rect invalidation.
- **Consequences:** Minimal binary size and RAM footprint; Windows 10/11 64-bit only.

### ADR-0002: Async Write-Behind JSON Profile Storage & DPAPI
- **Status:** Accepted.
- **Decision:** Store profile state as clean, versioned English JSON files per profile (`settings.json`, `bookmarks.json`, `history.json`, `session.json`, `window.json`, `downloads_queue.json`) with Windows DPAPI encryption for optional OAuth refresh tokens. Route all disk writes through Lane 1 (debounced write-behind + atomic `.tmp` rename).
- **Consequences:** Portable, human-inspectable state with zero UI-thread disk stalls and zero concurrent write corruption.

### ADR-0003: Bounded 4-Lane Worker Runtime
- **Status:** Accepted.
- **Decision:** Enforce 4 dedicated execution lanes (`UI/COM STA`, `Serialized Persistence`, `Bounded Compute Pool`, `Bounded Download/Media Transfer Pool`) with cooperative `CancellationToken`s and coalesced `WM_APP_WORKER_DONE` wakeups. Direct `std::thread::spawn` in feature modules is banned.
- **Consequences:** Predictable CPU/RAM usage, clean shutdown barriers, and strict COM/Win32 thread safety.

### ADR-0004: Zero-Dependency Standalone Identity
- **Status:** Accepted.
- **Decision:** Ship Browso as a 100% standalone application (`Browso.exe`, `Browso-Setup.exe`, `Browso-Portable.zip`, `%LOCALAPPDATA%\Browso`, `BROWSO_*` env vars) with no mandatory cloud backend. GitHub Releases update repository is configured at build time (`BROWSO_UPDATE_REPO`).
- **Consequences:** Complete offline reliability, zero external SPOFs, and clean branding from v1.0.0.

### ADR-0005: Blood-Style Effect/DI Traits in `browso-core` & `browso-download`
- **Status:** Accepted.
- **Context:** Keeping Rust gives us production-audited memory safety, DPAPI security, and mature Win32/WebView2 bindings, while adopting Blood's best agent-friendly testing ergonomics.
- **Decision:** Inject explicit capability traits (`Clock`, `FileStore`, `HttpTransport`, `SecretStore`) into all pure domain and download services, paired with deterministic in-memory fakes and `proptest` property shrinking.
- **Consequences:** `cargo test -p browso-core -p browso-download` runs in `< 3 s` without touching Windows APIs, disk, or network—testing Ember-tab expiry, disk-full `.part` recovery, retry backoff, and sync merges deterministically.
