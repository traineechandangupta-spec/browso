# Browso v1

[![Website](https://img.shields.io/badge/Website-GitHub%20Pages-2563eb?style=flat-square)](https://traineechandangupta-spec.github.io/browso/)
[![License: MIT](https://img.shields.io/badge/License-MIT-10b981?style=flat-square)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-06b6d4?style=flat-square)](https://github.com/traineechandangupta-spec/browso/actions)
[![Rust](https://img.shields.io/badge/Rust-1.82%2B-f97316?style=flat-square)](Cargo.toml)

**Browso v1** is a lightweight, native Windows browser, IDM-style multi-segment & HLS download manager, and embedded local media player built from scratch in Rust, Win32/GDI+, and WebView2.

**Live Website:** [https://traineechandangupta-spec.github.io/browso/](https://traineechandangupta-spec.github.io/browso/)

---

## Highlights

- **Native Win32/GDI+ Browser Chrome:** Double-buffered top tab strip, Back/Forward/Reload/Home buttons, editable address bar (`Ctrl+L`), live download percentage pill, toggleable bookmarks bar (`Ctrl+Shift+B`), and Dark / Light / AMOLED modes with 7 accent themes.
- **IDM-Style Download Manager (`browso://downloads`):** Native Windows WinHTTP parallel HTTP Range engine with live `TokenBucket` bandwidth caps, crash-safe `.part` auto-resume on startup, native `.m3u8` HLS playlist concatenation, and one-click **Play in Browso**.
- **Embedded Local Media Player (`browso://player`):** Nonce-scoped `media.browso.local` HTTP 206 byte-range streaming for MP4, MKV, WebM, TS, MOV, AVI, MP3, FLAC, WAV, and Opus, plus SRT-to-VTT subtitle conversion and session playlists.
- **Built-In Privacy & Productivity Pages:**
  - `browso://home` — Atmospheric New Tab page with live clock, greeting, search/URL bar, and speed dial.
  - `browso://settings` — Categorized live settings with search filter, themes, download tuning, and EasyList adblock toggle.
  - `browso://bookmarks` & `browso://history` — Local bookmarks (with Chrome/Edge/Brave JSON import & Drive CRDT merge) and browsing history.
  - `browso://passwords` — Local password vault encrypted with per-user Windows DPAPI (`CryptProtectData`).
  - `browso://notes`, `browso://extensions`, `browso://memory`, `browso://translate`, and `browso://diagnostics`.
- **3-Lane Zero-Block Runtime:** Lane 0 blocking Win32 UI loop (0% idle CPU), Lane 1 atomic JSON `PersistWorker` with `.corrupt.<ts>` quarantine, and Lane 2 priority `ComputePool`.

---

## Workspace Architecture

| Crate / Folder | Responsibility |
|---|---|
| `crates/browso-core` | Pure domain models, EasyList adblock filter engine, semver checks, CRDT bookmark merge, capability traits & fakes |
| `crates/browso-runtime` | Lane 1 atomic `PersistWorker`, Lane 2 priority `ComputePool`, `TokenBucket` throttler, sanitized `Telemetry` |
| `crates/browso-download` | Native `WinHttpClient`, multi-segment `RangeEngine` with `.part` resume, native `.m3u8` `HlsDownloader`, queue |
| `crates/browso-app` | Win32/GDI+ chrome, WebView2 COM host, `MediaBridge` 206 server, DPAPI vault, OAuth/Drive sync, CRX, all `browso://` pages |
| `crates/browso-setup` | Standalone installer/updater/uninstaller CLI (`--install`, `--update`, `--uninstall`) with `.old` atomic rollback |
| `server/` | Cloudflare Worker for secret-bearing Google OAuth token exchange (`node server/test.mjs`) |
| `website/` | Static Browso v1 website deployed to GitHub Pages |

---

## Keyboard Shortcuts

| Action | Shortcut |
|---|---|
| Focus Address Bar | `Ctrl + L` |
| New Tab (`browso://home`) | `Ctrl + T` |
| Downloads Manager | `Ctrl + J` |
| Open Local Media Player | `Ctrl + O` |
| Browsing History | `Ctrl + H` |
| Bookmarks Manager | `Ctrl + Shift + O` |
| Toggle Bookmarks Bar | `Ctrl + Shift + B` |
| Settings | `Ctrl + ,` |

---

## Building from Source (Windows 10/11 x64)

Prerequisites: **Rust 1.82+** (MSVC toolchain), **PowerShell 5.1+**, and **Microsoft Edge WebView2 Evergreen Runtime**.

```powershell
git clone https://github.com/traineechandangupta-spec/browso.git
cd browso
.\build.ps1 -Test
```

Release artifacts (`Browso.exe`, `Browso-Setup.exe`, `Browso-Portable.zip`, and `SHA256SUMS.txt`) are generated in `dist/`.

To run the Cloudflare OAuth Worker unit tests locally:

```bash
node server/test.mjs
```

---

## License

MIT — see [LICENSE](LICENSE).
