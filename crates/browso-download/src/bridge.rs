use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};

use browso_core::model::sanitize_windows_filename;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlInspection {
    pub safe_display_url: String,
    pub had_credentials: bool,
    pub warning: Option<String>,
}

pub fn validate_download_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("download URL must not be empty".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("download URL contains illegal control or whitespace characters".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &trimmed["https://".len()..]
    } else if lower.starts_with("http://") {
        &trimmed["http://".len()..]
    } else {
        return Err("only http:// and https:// download URLs are allowed".to_string());
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map(|(_, hp)| hp).unwrap_or(authority);
    if host_port.is_empty() {
        return Err("download URL is missing a host".to_string());
    }
    Ok(())
}

pub fn redact_url_credentials(url: &str) -> (String, bool) {
    let Some(idx) = url.find("://") else {
        return (url.to_string(), false);
    };
    let scheme_end = idx + 3;
    let rest = &url[scheme_end..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let Some(at_pos) = authority.rfind('@') else {
        return (url.to_string(), false);
    };
    let mask = if authority[..at_pos].contains(':') { "***:***" } else { "***" };
    let mut out = String::with_capacity(url.len());
    out.push_str(&url[..scheme_end]);
    out.push_str(mask);
    out.push('@');
    out.push_str(&authority[at_pos + 1..]);
    out.push_str(&rest[authority_end..]);
    (out, true)
}

pub fn inspect_download_url(url: &str) -> Result<UrlInspection, String> {
    validate_download_url(url)?;
    let (safe_display_url, had_credentials) = redact_url_credentials(url.trim());
    let warning = if had_credentials {
        Some("URL credentials redacted for display and logs.".to_string())
    } else {
        None
    };
    Ok(UrlInspection { safe_display_url, had_credentials, warning })
}

pub fn categorize_filename(filename: &str) -> &'static str {
    let ext = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "csv" | "md" | "epub") => "Documents",
        Some("mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "ts") => "Video",
        Some("mp3" | "flac" | "wav" | "aac" | "ogg" | "opus" | "m4a") => "Audio",
        Some("zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "zst" | "iso") => "Archives",
        Some("exe" | "msi" | "msix" | "bat" | "ps1") => "Programs",
        _ => "Other",
    }
}

pub fn claim_unique_path(dir: &Path, filename: &str) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let sanitized = sanitize_windows_filename(filename);
    let (stem, ext) = match sanitized.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (sanitized.as_str(), None),
    };
    for attempt in 0u32..=10_000 {
        let name = if attempt == 0 {
            sanitized.clone()
        } else if let Some(e) = ext {
            format!("{stem} ({attempt}).{e}")
        } else {
            format!("{stem} ({attempt})")
        };
        let candidate = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "exhausted unique filename attempts"))
}

#[cfg(windows)]
pub fn write_motw_zone_identifier(path: &Path) -> io::Result<()> {
    use std::io::Write;
    let mut ads = path.as_os_str().to_os_string();
    ads.push(":Zone.Identifier");
    let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(PathBuf::from(ads))?;
    f.write_all(b"[ZoneTransfer]
ZoneId=3
")?;
    f.flush()
}

#[cfg(not(windows))]
pub fn write_motw_zone_identifier(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_validation_and_categories() {
        assert!(validate_download_url("https://example.com/a.zip").is_ok());
        assert!(validate_download_url("file:///c:/windows/win.ini").is_err());
        assert!(validate_download_url("javascript:alert(1)").is_err());
        assert_eq!(categorize_filename("movie.mp4"), "Video");
        assert_eq!(categorize_filename("archive.7z"), "Archives");
    }
}
