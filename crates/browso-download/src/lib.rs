use std::sync::Arc;

pub mod bridge;
pub mod hls;
pub mod queue;
pub mod range;
pub mod winhttp;

pub use bridge::{
    categorize_filename, claim_unique_path, inspect_download_url, redact_url_credentials,
    validate_download_url, write_motw_zone_identifier, UrlInspection,
};
pub use hls::{is_hls_url, parse_m3u8, select_best_variant, HlsDownloader, HlsError, HlsPlaylist};
pub use queue::{DownloadQueue, QueueConfig, ScheduleWindow, BATCH_IMPORT_LIMIT};
pub use range::{
    plan_segments, steal_work, verify_file_sha256, HttpStreamClient, ProbeInfo,
    RangeDownloadConfig, RangeEngine, RangeError, RangeOutcome, RangeProgress, ResumeState,
    SparsePartWriter, StdHttpClient, DEFAULT_MAX_SEGMENTS, DEFAULT_MIN_SPLIT_BYTES,
    RETRY_BACKOFF_SECS,
};
pub use winhttp::WinHttpClient;

/// Returns the platform-appropriate production HTTP/HTTPS download client
/// (`WinHttpClient` on Windows with native TLS & proxy; `StdHttpClient` fallback on non-Windows).
pub fn default_http_client() -> Arc<dyn HttpStreamClient> {
    #[cfg(target_os = "windows")]
    {
        Arc::new(WinHttpClient::default())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Arc::new(StdHttpClient::default())
    }
}
