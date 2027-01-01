//! Clean-room GitHub Releases auto-updater using `browso_download::default_http_client()`
//! and `browso_core::semver_check::is_newer`.

use std::io::Read;

use browso_core::semver_check::is_newer_release;
use browso_runtime::CancellationToken;
use browso_download::default_http_client;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

pub const UPDATE_REPO: &str = match option_env!("BROWSO_UPDATE_REPO") {
    Some(v) => v,
    None => "",
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub download_url: String,
    pub sha256: String,
}

pub fn parse_github_release(json_text: &str, current_version: &str) -> Result<Option<ReleaseInfo>, String> {
    let val: serde_json::Value =
        serde_json::from_str(json_text).map_err(|e| format!("invalid release JSON: {e}"))?;
    let tag = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim_start_matches('v');
    if tag.is_empty() || !is_newer_release(current_version, tag, false).unwrap_or(false) {
        return Ok(None);
    }
    let assets = val.get("assets").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let mut exe_url = String::new();
    for asset in &assets {
        let name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if name.eq_ignore_ascii_case("Browso-Setup.exe") || name.ends_with(".exe") {
            if let Some(u) = asset.get("browser_download_url").and_then(|v| v.as_str()) {
                exe_url = u.to_string();
                break;
            }
        }
    }
    if exe_url.is_empty() {
        return Err("release found but no Windows .exe asset attached".into());
    }
    Ok(Some(ReleaseInfo {
        version: tag.to_string(),
        download_url: exe_url,
        sha256: String::new(),
    }))
}

/// Polls GitHub Releases API for a newer Browso release when `BROWSO_UPDATE_REPO` is configured.
pub fn check_latest_release() -> Result<Option<ReleaseInfo>, String> {
    if UPDATE_REPO.trim().is_empty() {
        return Err("BROWSO_UPDATE_REPO is not configured at build time".into());
    }
    let url = format!("https://api.github.com/repos/{}/releases/latest", UPDATE_REPO.trim());
    let client = default_http_client();
    let cancel = CancellationToken::new();
    let mut reader = client.fetch_range(&url, 0, None, &cancel).map_err(|e| format!("update fetch failed: {e}"))?;
    let mut body = String::new();
    reader
        .read_to_string(&mut body)
        .map_err(|e| format!("update check read failed: {e}"))?;
    parse_github_release(&body, CURRENT_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_newer_release_asset() {
        let payload = r#"{
            "tag_name": "v2.0.0",
            "assets": [
                {"name": "Browso-Setup.exe", "browser_download_url": "https://github.com/org/browso/releases/download/v2.0.0/Browso-Setup.exe"}
            ]
        }"#;
        let info = parse_github_release(payload, "1.0.0").unwrap().unwrap();
        assert_eq!(info.version, "2.0.0");
        assert!(info.download_url.ends_with("Browso-Setup.exe"));
    }
}
