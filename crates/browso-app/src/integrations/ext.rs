//! Clean-room Chrome Web Store (CRX3) downloader via `WinHttpClient`,
//! safe pure-Rust ZIP extractor (Zip-Slip & zip-bomb guarded), and unpacked extension manager.

use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use browso_core::model::{ExtensionRecord, ExtensionsState};
use browso_download::default_http_client;
use browso_runtime::CancellationToken;

const MAX_CRX_BYTES: usize = 32 * 1024 * 1024; // 32 MB download cap
const MAX_UNPACKED_BYTES: u64 = 64 * 1024 * 1024; // 64 MB extracted cap
const MAX_UNPACKED_FILES: usize = 2000;

/// Extracts and validates a 32-character Chrome Web Store extension ID (`a`..=`p`)
/// from either a raw ID or a Chrome Web Store detail URL.
pub fn parse_extension_id(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    if is_valid_ext_id(trimmed) {
        return Ok(trimmed.to_ascii_lowercase());
    }
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    for seg in without_query.split('/').rev() {
        if is_valid_ext_id(seg) {
            return Ok(seg.to_ascii_lowercase());
        }
    }
    Err("invalid Chrome Web Store URL or 32-character extension ID".into())
}

fn is_valid_ext_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b.to_ascii_lowercase(), b'a'..=b'p'))
}

/// Builds the official Chrome Web Store CRX3 update download URL for a validated extension ID.
pub fn build_crx3_download_url(ext_id: &str) -> String {
    format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=131.0.0.0&acceptformat=crx3&x=id%3D{ext_id}%26uc"
    )
}

/// Strips a CRX3 binary header (`Cr24` magic + version + protobuf header length)
/// and returns the embedded ZIP slice.
pub fn extract_crx3_zip_payload(crx_bytes: &[u8]) -> Result<&[u8], String> {
    if crx_bytes.len() < 12 || &crx_bytes[0..4] != b"Cr24" {
        return Err("not a valid CRX3 binary (missing Cr24 magic)".into());
    }
    let version = u32::from_le_bytes([crx_bytes[4], crx_bytes[5], crx_bytes[6], crx_bytes[7]]);
    if version != 3 {
        return Err(format!("unsupported CRX version {version} (expected CRX3)"));
    }
    let hdr_len = u32::from_le_bytes([crx_bytes[8], crx_bytes[9], crx_bytes[10], crx_bytes[11]]) as usize;
    let zip_start = 12usize.saturating_add(hdr_len);
    if zip_start >= crx_bytes.len() {
        return Err("CRX3 header length exceeds file size".into());
    }
    Ok(&crx_bytes[zip_start..])
}

/// Safely extracts a ZIP archive to `dest_dir` with Zip-Slip and zip-bomb protections.
pub fn safe_extract_zip(zip_bytes: &[u8], dest_dir: &Path) -> Result<usize, String> {
    let reader = Cursor::new(zip_bytes);
    let mut archive =
        zip::ZipArchive::new(reader).map_err(|e| format!("invalid ZIP payload in CRX3: {e}"))?;
    if archive.len() > MAX_UNPACKED_FILES {
        return Err(format!("extension archive exceeds {MAX_UNPACKED_FILES} file limit"));
    }
    fs::create_dir_all(dest_dir).map_err(|e| format!("create extension dir failed: {e}"))?;

    let mut total_written = 0u64;
    let mut files_extracted = 0usize;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("zip entry {i} error: {e}"))?;
        let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            return Err("rejected unsafe path traversal entry in CRX3 archive".into());
        };
        let out_path = dest_dir.join(&rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| format!("mkdir failed: {e}"))?;
            continue;
        }
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir parent failed: {e}"))?;
        }
        let mut out_file = fs::File::create(&out_path).map_err(|e| format!("create file failed: {e}"))?;
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = entry.read(&mut buf).map_err(|e| format!("zip read failed: {e}"))?;
            if n == 0 {
                break;
            }
            total_written = total_written.saturating_add(n as u64);
            if total_written > MAX_UNPACKED_BYTES {
                return Err("extension archive exceeds 64 MB unpacked safety cap".into());
            }
            std::io::Write::write_all(&mut out_file, &buf[..n])
                .map_err(|e| format!("write file failed: {e}"))?;
        }
        files_extracted += 1;
    }
    Ok(files_extracted)
}

/// Downloads a CRX3 package from the Chrome Web Store via `WinHttpClient` (or `StdHttpClient`),
/// strips the CRX3 header, unpacks it safely into `<profile_dir>/extensions/<ext_id>`, and registers it.
pub fn install_from_chrome_web_store(
    state: &mut ExtensionsState,
    profile_dir: &Path,
    id_or_url: &str,
) -> Result<ExtensionRecord, String> {
    let ext_id = parse_extension_id(id_or_url)?;
    let url = build_crx3_download_url(&ext_id);
    let client = default_http_client();
    let cancel = CancellationToken::new();
    let mut reader = client.fetch_range(&url, 0, None, &cancel).map_err(|e| format!("CRX3 fetch failed: {e}"))?;
    let mut crx_bytes = Vec::new();
    let mut chunk = [0u8; 32 * 1024];
    loop {
        let n = reader
            .read(&mut chunk)
            .map_err(|e| format!("CRX3 download read failed: {e}"))?;
        if n == 0 {
            break;
        }
        if crx_bytes.len().saturating_add(n) > MAX_CRX_BYTES {
            return Err("CRX3 package exceeds 32 MB size cap".into());
        }
        crx_bytes.extend_from_slice(&chunk[..n]);
    }
    let zip_slice = extract_crx3_zip_payload(&crx_bytes)?;
    let dest_dir = profile_dir.join("extensions").join(&ext_id);
    if dest_dir.exists() {
        let _ = fs::remove_dir_all(&dest_dir);
    }
    safe_extract_zip(zip_slice, &dest_dir)?;
    install_unpacked_extension_with_id(state, &dest_dir, Some(ext_id))
}

/// Validates an unpacked extension directory containing `manifest.json` and registers it.
pub fn install_unpacked_extension(
    state: &mut ExtensionsState,
    dir: &Path,
) -> Result<ExtensionRecord, String> {
    install_unpacked_extension_with_id(state, dir, None)
}

fn install_unpacked_extension_with_id(
    state: &mut ExtensionsState,
    dir: &Path,
    forced_id: Option<String>,
) -> Result<ExtensionRecord, String> {
    let manifest_path = dir.join("manifest.json");
    let raw = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("unable to read manifest.json: {e}"))?;
    let val: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("invalid manifest.json: {e}"))?;
    let name = val
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "manifest.json missing 'name'".to_string())?
        .to_string();
    let version = val
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("1.0.0")
        .to_string();
    let description = val
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let id = forced_id.unwrap_or_else(|| format!("ext-{}-{now}", state.extensions.len() + 1));
    state.extensions.retain(|e| e.id != id);
    let rec = ExtensionRecord {
        id,
        name,
        version,
        description,
        path: dir.to_string_lossy().to_string(),
        enabled: true,
        installed_at: now,
    };
    state.extensions.push(rec.clone());
    Ok(rec)
}

pub fn toggle_extension(state: &mut ExtensionsState, id: &str) -> bool {
    if let Some(ext) = state.extensions.iter_mut().find(|e| e.id == id) {
        ext.enabled = !ext.enabled;
        return true;
    }
    false
}

pub fn remove_extension(state: &mut ExtensionsState, id: &str) -> bool {
    let before = state.extensions.len();
    state.extensions.retain(|e| e.id != id);
    state.extensions.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chrome_web_store_urls_and_ids() {
        let id = "cjpalhdlnbpafiamejdnhcphjbkeiagm";
        assert_eq!(parse_extension_id(id).unwrap(), id);
        assert_eq!(
            parse_extension_id(&format!("https://chromewebstore.google.com/detail/ublock-origin/{id}?hl=en")).unwrap(),
            id
        );
        assert!(parse_extension_id("invalid-short-id").is_err());
    }

    #[test]
    fn strips_crx3_header() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"Cr24");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes());
        buf.extend_from_slice(b"HDR!");
        buf.extend_from_slice(b"PK\x03\x04ZIPDATA");
        let zip = extract_crx3_zip_payload(&buf).unwrap();
        assert_eq!(zip, b"PK\x03\x04ZIPDATA");
    }
}
