use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;
pub const HISTORY_MAX: usize = 5000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema_ver: u32,
    pub adblock: bool,
    pub drive_sync: bool,
    pub updates: bool,
    pub no_notes: bool,
    pub ram_cache: bool,
    pub no_gpu: bool,
    pub web_dark: bool,
    pub ask_dl: bool,
    pub burn_min: u32,
    pub mem_limit: u32,
    pub dl_max_active: u32,
    pub dl_segments_per_file: u32,
    pub dl_max_connections: u32,
    pub dl_global_kbps: u64,
    pub dl_segmentation_enabled: bool,
    pub media_resume_local: bool,
    pub download_dir: String,
    pub theme_accent: String,
    pub color_mode: String,
    pub search_engine: String,
    pub show_bookmarks_bar: bool,
    pub tab_sleep_sec: u32,
    pub restore_tabs: bool,
    pub language: String,
    pub updated_at: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_ver: SCHEMA_VERSION,
            adblock: true,
            drive_sync: false,
            updates: true,
            no_notes: false,
            ram_cache: false,
            no_gpu: false,
            web_dark: false,
            ask_dl: false,
            burn_min: 15,
            mem_limit: 0,
            dl_max_active: 4,
            dl_segments_per_file: 8,
            dl_max_connections: 16,
            dl_global_kbps: 0,
            dl_segmentation_enabled: true,
            media_resume_local: false,
            download_dir: String::new(),
            theme_accent: "ocean".to_string(),
            color_mode: "dark".to_string(),
            search_engine: "google".to_string(),
            show_bookmarks_bar: true,
            tab_sleep_sec: 300,
            restore_tabs: true,
            language: "en".to_string(),
            updated_at: 0,
        }
    }
}

/// Resolves user input from the address bar or new-tab search box into a navigable URL.
pub fn resolve_address_input(raw: &str, search_engine: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "browso://home".to_string();
    }
    if trimmed.starts_with("browso://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("about:")
    {
        return trimmed.to_string();
    }
    let looks_like_host = !trimmed.contains(char::is_whitespace)
        && (trimmed.contains('.') || trimmed.starts_with("localhost"));
    if looks_like_host {
        if trimmed.starts_with("localhost") || trimmed.starts_with("127.") {
            return format!("http://{trimmed}");
        }
        return format!("https://{trimmed}");
    }
    let encoded = percent_encode_query(trimmed);
    match search_engine {
        "duckduckgo" => format!("https://duckduckgo.com/?q={encoded}"),
        "bing" => format!("https://www.bing.com/search?q={encoded}"),
        "brave" => format!("https://search.brave.com/search?q={encoded}"),
        _ => format!("https://www.google.com/search?q={encoded}"),
    }
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Bookmark {
    pub id: String,
    pub url: String,
    pub title: String,
    pub folder: String,
    pub updated_at: u64,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Visit {
    pub url: String,
    pub title: String,
    pub visited_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabGroup {
    pub id: String,
    pub name: String,
    pub color: String,
    pub collapsed: bool,
}

impl Default for TabGroup {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            color: "#3b82f6".to_string(),
            collapsed: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub group_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub schema_ver: u32,
    pub active: usize,
    pub tabs: Vec<SavedTab>,
    pub groups: Vec<TabGroup>,
}

impl Default for Session {
    fn default() -> Self {
        Self { schema_ver: SCHEMA_VERSION, active: 0, tabs: Vec::new(), groups: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPlace {
    pub schema_ver: u32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
    pub dpi: u32,
}

impl Default for WindowPlace {
    fn default() -> Self {
        Self {
            schema_ver: SCHEMA_VERSION,
            x: 100,
            y: 100,
            width: 1280,
            height: 800,
            maximized: false,
            dpi: 96,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum DownloadStatus {
    #[default]
    Queued,
    Probing,
    Downloading,
    Paused,
    Finalizing,
    Completed,
    Failed,
    Canceled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DownloadSegment {
    pub index: u32,
    pub start: u64,
    pub end: u64,
    pub written: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadJob {
    pub id: String,
    pub url: String,
    pub final_path: String,
    pub part_path: String,
    pub total_bytes: Option<u64>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub range_supported: bool,
    pub segments: Vec<DownloadSegment>,
    pub status: DownloadStatus,
    pub category: String,
    pub retry_count: u32,
    pub created_at: u64,
    pub updated_at: u64,
    pub error: Option<String>,
    pub private: bool,
}

impl Default for DownloadJob {
    fn default() -> Self {
        Self {
            id: String::new(),
            url: String::new(),
            final_path: String::new(),
            part_path: String::new(),
            total_bytes: None,
            etag: None,
            last_modified: None,
            range_supported: false,
            segments: Vec::new(),
            status: DownloadStatus::Queued,
            category: "Other".to_string(),
            retry_count: 0,
            created_at: 0,
            updated_at: 0,
            error: None,
            private: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadQueueState {
    pub schema_ver: u32,
    pub jobs: Vec<DownloadJob>,
}

impl Default for DownloadQueueState {
    fn default() -> Self {
        Self { schema_ver: SCHEMA_VERSION, jobs: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MediaItem {
    pub id: String,
    pub title: String,
    pub path_or_url: String,
    pub duration_ms: Option<u64>,
    pub is_local: bool,
}


#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct NoteEntry {
    pub id: String,
    pub title: String,
    pub body: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PasswordEntry {
    pub id: String,
    pub origin: String,
    pub username: String,
    /// DPAPI-encrypted (Windows) or base64-encoded (headless test) secret payload.
    pub secret_b64: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ExtensionRecord {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub path: String,
    pub enabled: bool,
    pub installed_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct OAuthSession {
    pub email: String,
    pub access_token_b64: String,
    pub refresh_token_b64: String,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BookmarksState {
    pub schema_ver: u32,
    pub items: Vec<Bookmark>,
}
impl Default for BookmarksState {
    fn default() -> Self { Self { schema_ver: SCHEMA_VERSION, items: Vec::new() } }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryState {
    pub schema_ver: u32,
    pub visits: Vec<Visit>,
}
impl Default for HistoryState {
    fn default() -> Self { Self { schema_ver: SCHEMA_VERSION, visits: Vec::new() } }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotesState {
    pub schema_ver: u32,
    pub notes: Vec<NoteEntry>,
}
impl Default for NotesState {
    fn default() -> Self { Self { schema_ver: SCHEMA_VERSION, notes: Vec::new() } }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PasswordsState {
    pub schema_ver: u32,
    pub entries: Vec<PasswordEntry>,
}
impl Default for PasswordsState {
    fn default() -> Self { Self { schema_ver: SCHEMA_VERSION, entries: Vec::new() } }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtensionsState {
    pub schema_ver: u32,
    pub extensions: Vec<ExtensionRecord>,
}
impl Default for ExtensionsState {
    fn default() -> Self { Self { schema_ver: SCHEMA_VERSION, extensions: Vec::new() } }
}

pub fn sanitize_profile_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-'))
        .collect::<String>()
        .trim()
        .chars()
        .take(40)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() { "default".to_string() } else { trimmed.to_string() }
}

fn is_windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

pub fn sanitize_windows_filename(raw: &str) -> String {
    let no_trav = raw.replace("..", "_");
    let mut cleaned: String = no_trav
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        .collect();
    cleaned = cleaned.trim().trim_end_matches([' ', '.']).to_string();
    if cleaned.is_empty() {
        return "download".to_string();
    }
    if is_windows_reserved(&cleaned) {
        return format!("_{cleaned}");
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_and_filename_sanitization() {
        assert_eq!(sanitize_profile_name("Work-01"), "Work-01");
        assert_eq!(sanitize_profile_name("///"), "default");
        assert_eq!(sanitize_windows_filename("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_windows_filename("..\\evil/file*.bin"), "__evilfile.bin");
    }

    #[test]
    fn resolves_urls_and_search_queries() {
        assert_eq!(resolve_address_input("", "google"), "browso://home");
        assert_eq!(resolve_address_input("browso://settings", "google"), "browso://settings");
        assert_eq!(resolve_address_input("rust-lang.org", "google"), "https://rust-lang.org");
        assert_eq!(resolve_address_input("localhost:8080", "google"), "http://localhost:8080");
        assert_eq!(
            resolve_address_input("lightweight browser", "duckduckgo"),
            "https://duckduckgo.com/?q=lightweight+browser"
        );
    }
}
