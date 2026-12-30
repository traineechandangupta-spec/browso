//! Clean-room Chromium extension folder manager and CRX3 payload extractor.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use browso_core::model::{ExtensionRecord, ExtensionsState};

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

/// Validates an unpacked extension directory containing `manifest.json` and registers it.
pub fn install_unpacked_extension(
    state: &mut ExtensionsState,
    dir: &Path,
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
    let id = format!("ext-{}-{now}", state.extensions.len() + 1);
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
