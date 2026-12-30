# 06 — Standalone Media Player Specification

**Modules:** `browso-app::ui::player`, `browso-app::engine::media_bridge`, `browso-runtime::pool` (Lane 2)

---

## 1. Locked Product Decisions

| Decision Area | Standalone Design (v1.0.0) |
|---|---|
| Playback surface | **Dedicated `browso://player` Browser Tab (Default) + Optional Pop-Out Mini Window:** Keeps tabs, shortcuts, and Fire Meter memory limits unified while supporting a borderless always-on-top mini-player. |
| Playlist & resume state | **Session-Only Playlist by default** (zero accidental local path leakage into `session.json` or sync). Optional local-only `media_resume_local` flag (default `false`, never synced, disabled in private/Ember mode). |
| Codec / container tiers | **Tier 1 (Guaranteed on Win10/11 WebView2):** MP4 (`H.264` + `AAC`), WebM (`VP9`/`AV1` + `Opus`), MP3, WAV, FLAC, OGG. **Tier 2 (OS-Dependent):** HEVC/H.265 & MKV tracks rely on installed Windows Media Extensions; unsupported codecs show a clear inline diagnostic banner rather than a blank screen. |
| Network streams | **Direct Media URLs (`http`/`https`) + Unencrypted HLS (`.m3u8`)** via locally embedded `hls.js` (zero CDN). DRM circumvention and encrypted-stream extraction are explicitly out of scope. |

---

## 2. Architecture & Workerized Media Pipeline

1. **Entry Points (Lane 0):**
   - `Ctrl+O` native Windows `IFileOpenDialog` (multi-select enabled to populate a session playlist immediately).
   - Drag-and-drop local audio/video files onto the Browso window.
   - Windows file-association CLI launch (`Browso.exe "C:\path\video.mp4"` -> single-instance `WM_COPYDATA` handoff).
   - Direct media URL in address bar or "Play in Browso" action on completed downloads.
2. **Nonce-Scoped `206`-Range Local Bridge (`engine/media_bridge.rs`):**
   - Instead of raw `file:///` navigation (which suffers from subtitle CORS blocks and broad filesystem exposure), map **only explicitly user-selected file handles** onto a per-session random-nonce virtual host (`https://media.browso.local/<uuid>`) via WebView2 `WebResourceRequested` with full HTTP `206 Partial Content` byte-range streaming.
   - Enables instant scrubbing on multi-GB local videos, native `.vtt` subtitle loading without CORS hacks, and strict path confinement.
3. **Off-Thread Metadata & Subtitle Pipeline (Lane 2):**
   - Container header probing (duration, resolution, codec tags, embedded cover art) and `.srt` -> WebVTT conversion run on **Lane 2 (High priority)** so opening dozens of local media files never stalls the UI thread.
4. **Dedicated Player Surface (`ui/player.rs` + statically embedded UI bundle):**
   - Keyboard-first transport: `Space` (play/pause), `Left/Right` (-/+5s), `J/L` (-/+10s), `Up/Down` (volume), `M` (mute), `F` (fullscreen), `[` / `]` (speed `0.5x..3.0x`), `N/P` (next/prev item), `C` (toggle captions).
   - Session playlist sidebar with drag-reorder, loop-one/loop-all, shuffle, and remove.

---

## 3. Security & Privacy Invariants

- **Explicit User Selection Only:** Zero background folder scanning or automatic library indexing; the virtual host serves only handles explicitly picked or dropped by the user.
- **Zero Remote Scripts or Companion Gateways:** Player UI assets and optional `hls.js` are statically embedded inside `Browso.exe`; zero CDN loads and zero query-string auto-actions.
- **Zero Capture Permissions:** Microphone, camera, and screen-recording APIs are never enabled for the player surface.
- **Private / Ember Isolation:** Media opened in `--private` or Ember tabs bypasses `media_resume_local` and leaves zero trace on disk.

---

## 4. Phased Verification

1. **P1 (Core Playback):** `Ctrl+O` picker, `206 Partial Content` seeking on >2 GB local MP4, speed, volume, fullscreen on Windows 10 & 11.
2. **P2 (Playlist & Subtitles):** Multi-file picker, drag-and-drop, Lane 2 `.srt` -> `.vtt` unit tests, keyboard transport tests.
3. **P3 (HLS & Polish):** Local embedded `hls.js` playback of unencrypted `.m3u8`, unsupported-codec diagnostic banner, optional local-only resume position.
