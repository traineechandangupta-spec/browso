# 08 — Security, Integration Contracts & Risk Register

---

## 1. Standalone Trust Boundaries

Browso is engineered as a **self-contained, local-first Windows desktop app**. External endpoints are strictly opt-in and allowlisted:

```text
[Local User Device]
  ├── Browso.exe (Win32 + WebView2 Sandbox)
  │     ├── DPAPI Boundary: account.token (Windows user-scoped encryption)
  │     ├── Media Virtual Host: https://media.browso.local/<nonce> (user-selected handles only)
  │     └── Download Sandbox: HTTP/HTTPS only, MOTW ZoneId=3, no path traversal
  │
  ├── [Optional] Configured GitHub Releases -> HTTPS + mandatory SHA-256 verification
  ├── [Optional] EasyList / EasyPrivacy -> Read-only filter snapshot updates
  └── [Optional] Google OAuth / Drive Sync -> Loopback PKCE (127.0.0.1:<port>) via BYO google.json or optional Worker
```

### Hardening Controls
- **Zero Bundled Secrets:** `build.ps1` runs a pre-package check that fails the build if `google.json` or secret token patterns appear in `dist/`.
- **Strict Input Sanitization:**
  - Profile names: `[A-Za-z0-9 _-]`, max 40 chars, case-collision safe.
  - Download filenames: rejects `..` traversal and Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1-9`, `LPT1-9`).
  - Windows toasts (`note.rs`): strict XML escaping and control-character stripping.
  - CRX extensions (`crx.rs`): Zip-Slip path validation prior to extraction.

---

## 2. Optional External Integration Contracts

### A. Self-Update Contract (Configurable at Build Time)
- **Config:** Set `BROWSO_UPDATE_REPO="<owner>/<repo>"` in build/CI config (when unset, self-update checks are cleanly disabled).
- **Endpoint:** `GET https://api.github.com/repos/<owner>/<repo>/releases/latest`
- **Required fields:**
  - `tag_name` (valid SemVer 2.0, e.g., `v1.0.0`)
  - `assets[].name == "Browso-Setup.exe"`
  - `assets[].browser_download_url` (must match `https://github.com/<owner>/<repo>/releases/download/`)
  - `assets[].digest` (`sha256:<64-hex>`) or verified `SHA256SUMS.txt`
- **Enforcement:** Lane 3 downloads to temp path -> verifies SHA-256 -> deletes immediately on mismatch; never executes unverified bytes.

### B. Optional OAuth Token Helper (`server/src/index.js`)
Completely optional; Browso works 100% offline or with a user-supplied local `google.json`. If you deploy the optional Cloudflare Worker for public Google Drive sync:
- **Endpoint:** `POST /token` (`application/x-www-form-urlencoded`, max body `8192` bytes).
- **Allowlisted grants only:**
  - `authorization_code`: loopback redirect `http://127.0.0.1:<port>`, `code`, and 43–128 char PKCE `code_verifier`.
  - `refresh_token`: non-empty refresh token.
- **Controls:** IP rate limit `30 req/min`; headers `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`; zero token logging (`observability.enabled: false`); `GOOGLE_CLIENT_SECRET` stored exclusively via `wrangler secret put`.

---

## 3. Threat & Risk Register

| Risk | Likelihood | Impact | Built-In Mitigation |
|---|---|---|---|
| **WebView2 runtime missing/outdated** | Medium | High | Startup check with direct Microsoft Evergreen installer link and clear error dialog. |
| **Cloudflare Worker outage / DDoS** | Medium | Low | Strictly optional; core browser, downloads, and media player never depend on it. |
| **Malicious or tampered update binary** | Low | Critical | Strict HTTPS release-prefix allowlist + mandatory SHA-256 verification before execution. |
| **Sync merge corrupts bookmarks/history** | Low | High | Deterministic 3-way merge with tombstones in `browso-core::sync_merge` + `proptest` verification. |
| **Profile JSON corruption on crash** | Low | High | Lane 1 atomic `.tmp` + `FlushFileBuffers` + `MoveFileExW` + `*.corrupt.<ts>` quarantine. |
| **Win32/COM modal reentrancy crash** | Low | High | 2-phase `DeferredUiAction` command queue prevents nested `AppState` borrows. |
| **Locked Chrome/Firefox DB breaks import** | Medium | Low | Copy source SQLite file to temp folder before read-only bundled `rusqlite` query. |
| **SmartScreen / AV warning on unsigned `.exe`** | Medium | Medium | Publish GitHub Build Provenance Attestations + `SHA256SUMS.txt`; plan Authenticode signing before wide public launch. |
