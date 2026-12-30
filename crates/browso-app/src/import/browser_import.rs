//! Clean-room Chromium-family (Chrome, Edge, Brave) JSON Bookmarks importer
//! and Windows per-user default-browser shell registration helper.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use browso_core::model::Bookmark;

pub fn detect_chromium_bookmarks_path(browser: &str) -> Option<PathBuf> {
    let local_app = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
    let rel = match browser.to_ascii_lowercase().as_str() {
        "chrome" => r"Google\Chrome\User Data\Default\Bookmarks",
        "edge" => r"Microsoft\Edge\User Data\Default\Bookmarks",
        "brave" => r"BraveSoftware\Brave-Browser\User Data\Default\Bookmarks",
        _ => return None,
    };
    let full = local_app.join(rel);
    if full.is_file() { Some(full) } else { None }
}

/// Parses a Chromium `Bookmarks` JSON file recursively into Browso `Bookmark` entries.
pub fn parse_chromium_bookmarks_json(json_text: &str, folder_prefix: &str) -> Result<Vec<Bookmark>, String> {
    let root: serde_json::Value =
        serde_json::from_str(json_text).map_err(|e| format!("invalid Bookmarks JSON: {e}"))?;
    let mut out = Vec::new();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Some(roots) = root.get("roots").and_then(|r| r.as_object()) {
        for (root_name, node) in roots {
            collect_node(node, &format!("{folder_prefix}/{root_name}"), now, &mut out);
        }
    }
    Ok(out)
}

fn collect_node(node: &serde_json::Value, folder: &str, now: u64, out: &mut Vec<Bookmark>) {
    let kind = node.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if kind == "url" {
        if let Some(url) = node.get("url").and_then(|v| v.as_str()) {
            let title = node
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(url)
                .to_string();
            let id = format!("imp-{}-{now}", out.len() + 1);
            out.push(Bookmark {
                id,
                url: url.to_string(),
                title,
                folder: folder.to_string(),
                updated_at: now,
                deleted: false,
            });
        }
    } else if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
        let next_folder = node
            .get("name")
            .and_then(|v| v.as_str())
            .map(|n| format!("{folder}/{n}"))
            .unwrap_or_else(|| folder.to_string());
        for child in children {
            collect_node(child, &next_folder, now, out);
        }
    }
}

pub fn import_bookmarks_from_browser(browser: &str) -> Result<Vec<Bookmark>, String> {
    let path = detect_chromium_bookmarks_path(browser)
        .ok_or_else(|| format!("No {browser} Bookmarks file found on this machine"))?;
    import_bookmarks_from_file(&path, browser)
}

pub fn import_bookmarks_from_file(path: &Path, label: &str) -> Result<Vec<Bookmark>, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    parse_chromium_bookmarks_json(&raw, label)
}

#[cfg(target_os = "windows")]
pub fn register_url_association_hkcu(exe_path: &Path) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let subkey = HSTRING::from(r"Software\Clients\StartMenuInternet\Browso\shell\open\command");
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &subkey,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if status.0 != 0 {
        return Err(format!("RegCreateKeyExW failed with code {}", status.0));
    }
    let cmd = format!("\"{}\" \"%1\"", exe_path.display());
    let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = unsafe {
        std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * std::mem::size_of::<u16>())
    };
    let set_status = unsafe { RegSetValueExW(hkey, None, None, REG_SZ, Some(bytes)) };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if set_status.0 != 0 {
        return Err(format!("RegSetValueExW failed with code {}", set_status.0));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_chromium_bookmarks_tree() {
        let sample = r#"{
            "roots": {
                "bookmark_bar": {
                    "type": "folder",
                    "name": "Bookmarks bar",
                    "children": [
                        {"type": "url", "name": "Rust", "url": "https://www.rust-lang.org"}
                    ]
                }
            }
        }"#;
        let items = parse_chromium_bookmarks_json(sample, "chrome").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Rust");
        assert_eq!(items[0].url, "https://www.rust-lang.org");
    }
}
