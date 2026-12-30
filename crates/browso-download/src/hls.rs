use std::fmt;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use browso_core::model::DownloadSegment;
use browso_runtime::pool::CancellationToken;

use crate::bridge::write_motw_zone_identifier;
use crate::range::{
    verify_file_sha256, HttpStreamClient, RangeDownloadConfig, RangeError, RangeOutcome,
    RangeProgress, RETRY_BACKOFF_SECS, STREAM_CHUNK_BYTES,
};

const MAX_PLAYLIST_BYTES: usize = 4 * 1024 * 1024;
const PROGRESS_THROTTLE_MS: u64 = 150;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HlsError {
    EncryptedStreamUnsupported,
    LiveStreamUnsupported,
    EmptyPlaylist,
}

impl fmt::Display for HlsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EncryptedStreamUnsupported => write!(f, "encrypted/DRM HLS streams are unsupported"),
            Self::LiveStreamUnsupported => write!(f, "live HLS streams without #EXT-X-ENDLIST are unsupported"),
            Self::EmptyPlaylist => write!(f, "HLS playlist contains no media segments"),
        }
    }
}

impl std::error::Error for HlsError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsPlaylist {
    pub segment_urls: Vec<String>,
}

/// Returns true if the URL path (ignoring query/fragment) ends with `.m3u8` or `.m3u`.
pub fn is_hls_url(url: &str) -> bool {
    let no_frag = url.split('#').next().unwrap_or(url);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);
    let lower = no_query.to_ascii_lowercase();
    lower.ends_with(".m3u8") || lower.ends_with(".m3u")
}

fn resolve_hls_uri(base_url: &str, uri: &str) -> String {
    if uri.starts_with("http://") || uri.starts_with("https://") {
        return uri.to_string();
    }
    let base_no_q = base_url.split(['?', '#']).next().unwrap_or(base_url);
    if uri.starts_with('/') {
        if let Some(scheme_idx) = base_no_q.find("://") {
            let after_scheme = &base_no_q[scheme_idx + 3..];
            let origin_end = after_scheme
                .find('/')
                .map(|i| scheme_idx + 3 + i)
                .unwrap_or(base_no_q.len());
            return format!("{}{}", &base_no_q[..origin_end], uri);
        }
    }
    let base_prefix = base_no_q
        .rsplit_once('/')
        .map(|(p, _)| format!("{p}/"))
        .unwrap_or_default();
    format!("{base_prefix}{uri}")
}

/// If `body` is an HLS master playlist (`#EXT-X-STREAM-INF`), selects the highest-bandwidth
/// variant playlist URL resolved against `base_url`.
pub fn select_best_variant(base_url: &str, body: &str) -> Option<String> {
    let mut best: Option<(u64, String)> = None;
    let mut pending_bw: Option<u64> = None;

    for raw in body.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let bw = attrs
                .split(',')
                .find_map(|kv| {
                    let (k, v) = kv.trim().split_once('=')?;
                    if k.eq_ignore_ascii_case("BANDWIDTH") {
                        v.trim().parse::<u64>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            pending_bw = Some(bw);
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if let Some(bw) = pending_bw.take() {
            let resolved = resolve_hls_uri(base_url, line);
            if best.as_ref().map(|(b, _)| bw >= *b).unwrap_or(true) {
                best = Some((bw, resolved));
            }
        }
    }
    best.map(|(_, url)| url)
}

/// Parses an unencrypted VOD `.m3u8` playlist, rejecting DRM/encrypted and live streams.
pub fn parse_m3u8(base_url: &str, body: &str) -> Result<HlsPlaylist, HlsError> {
    let mut has_endlist = false;
    let mut segments = Vec::new();

    for raw in body.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#EXT-X-KEY") && !line.to_ascii_uppercase().contains("METHOD=NONE") {
            return Err(HlsError::EncryptedStreamUnsupported);
        }
        if line == "#EXT-X-ENDLIST" {
            has_endlist = true;
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        segments.push(resolve_hls_uri(base_url, line));
    }

    if !has_endlist {
        return Err(HlsError::LiveStreamUnsupported);
    }
    if segments.is_empty() {
        return Err(HlsError::EmptyPlaylist);
    }
    Ok(HlsPlaylist { segment_urls: segments })
}

/// Downloads and concatenates unencrypted VOD HLS (`.m3u8`) playlists natively via any
/// `HttpStreamClient` (`WinHttpClient` on Windows, `StdHttpClient` on non-Windows).
#[derive(Clone)]
pub struct HlsDownloader {
    client: Arc<dyn HttpStreamClient>,
}

impl HlsDownloader {
    pub fn new(client: Arc<dyn HttpStreamClient>) -> Self {
        Self { client }
    }

    pub fn with_default_client() -> Self {
        Self { client: crate::default_http_client() }
    }

    fn fetch_text(&self, url: &str, cancel: &CancellationToken) -> Result<String, RangeError> {
        let mut reader = self.client.fetch_range(url, 0, None, cancel)?;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            if cancel.is_cancelled() {
                return Err(RangeError::Canceled);
            }
            let n = reader.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            if buf.len() + n > MAX_PLAYLIST_BYTES {
                return Err(RangeError::Protocol("HLS playlist exceeds 4 MiB safety cap".into()));
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        String::from_utf8(buf).map_err(|e| RangeError::Protocol(format!("invalid UTF-8 playlist: {e}")))
    }

    /// Fetches the `.m3u8` playlist (automatically following master-playlist highest-bandwidth
    /// variants), downloads & concatenates all media segments into `part_path`, verifies SHA-256,
    /// atomically renames to `final_path`, and writes Windows MOTW.
    pub fn download_playlist<F>(
        &self,
        playlist_url: &str,
        final_path: &Path,
        part_path: &Path,
        cfg: &RangeDownloadConfig,
        cancel: &CancellationToken,
        on_progress: F,
    ) -> Result<RangeOutcome, RangeError>
    where
        F: Fn(RangeProgress) + Send + Sync + 'static,
    {
        if cancel.is_cancelled() {
            return Err(RangeError::Canceled);
        }

        let initial_body = self.fetch_text(playlist_url, cancel)?;
        let (effective_url, media_body) = match select_best_variant(playlist_url, &initial_body) {
            Some(variant_url) => {
                let body = self.fetch_text(&variant_url, cancel)?;
                (variant_url, body)
            }
            None => (playlist_url.to_string(), initial_body),
        };

        let playlist = parse_m3u8(&effective_url, &media_body)
            .map_err(|e| RangeError::Protocol(e.to_string()))?;

        if let Some(parent) = part_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut out = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(part_path)?;

        let started = Instant::now();
        let mut last_report = Instant::now();
        let mut total_written = 0u64;
        let seg_count = playlist.segment_urls.len() as u64;
        let mut buf = [0u8; STREAM_CHUNK_BYTES];

        for (idx, seg_url) in playlist.segment_urls.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(RangeError::Canceled);
            }
            let mut attempt = 0usize;
            loop {
                match self.client.fetch_range(seg_url, 0, None, cancel) {
                    Ok(mut reader) => {
                        loop {
                            if cancel.is_cancelled() {
                                return Err(RangeError::Canceled);
                            }
                            let n = reader.read(&mut buf)?;
                            if n == 0 {
                                break;
                            }
                            if !cfg.global_bucket.consume(n as u64, cancel)
                                || !cfg.job_bucket.consume(n as u64, cancel)
                            {
                                return Err(RangeError::Canceled);
                            }
                            out.write_all(&buf[..n])?;
                            total_written += n as u64;

                            if last_report.elapsed() >= Duration::from_millis(PROGRESS_THROTTLE_MS) {
                                let elapsed = started.elapsed().as_secs_f64().max(0.05);
                                let done_segs = (idx as u64).max(1);
                                let est_total = total_written
                                    .saturating_mul(seg_count)
                                    .checked_div(done_segs);
                                on_progress(RangeProgress {
                                    downloaded_bytes: total_written,
                                    total_bytes: est_total,
                                    speed_bps: (total_written as f64 / elapsed) as u64,
                                    etag: None,
                                    last_modified: None,
                                    segments: Vec::new(),
                                });
                                last_report = Instant::now();
                            }
                        }
                        break;
                    }
                    Err(RangeError::Canceled) => return Err(RangeError::Canceled),
                    Err(e) => {
                        if attempt >= RETRY_BACKOFF_SECS.len() {
                            return Err(e);
                        }
                        thread::sleep(Duration::from_secs(RETRY_BACKOFF_SECS[attempt]));
                        attempt += 1;
                    }
                }
            }
        }

        out.flush()?;
        drop(out);

        let elapsed = started.elapsed().as_secs_f64().max(0.05);
        let completed_segments = if total_written > 0 {
            vec![DownloadSegment {
                index: 0,
                start: 0,
                end: total_written - 1,
                written: total_written,
            }]
        } else {
            Vec::new()
        };

        on_progress(RangeProgress {
            downloaded_bytes: total_written,
            total_bytes: Some(total_written),
            speed_bps: (total_written as f64 / elapsed) as u64,
            etag: None,
            last_modified: None,
            segments: completed_segments.clone(),
        });

        let sha256 = verify_file_sha256(part_path)?;
        if final_path.exists() {
            let _ = std::fs::remove_file(final_path);
        }
        std::fs::rename(part_path, final_path)?;
        if cfg.write_motw {
            let _ = write_motw_zone_identifier(final_path);
        }

        Ok(RangeOutcome {
            final_path: final_path.to_path_buf(),
            total_bytes: total_written,
            sha256,
            range_supported: false,
            segments: completed_segments,
            etag: None,
            last_modified: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::range::StdHttpClient;
    use sha2::{Digest, Sha256};
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    #[test]
    fn rejects_encrypted_and_live_hls() {
        let drm = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\nseg1.ts\n#EXT-X-ENDLIST";
        assert_eq!(parse_m3u8("https://cdn.test/p.m3u8", drm), Err(HlsError::EncryptedStreamUnsupported));
        let live = "#EXTM3U\nseg1.ts\n";
        assert_eq!(parse_m3u8("https://cdn.test/p.m3u8", live), Err(HlsError::LiveStreamUnsupported));
        let vod = "#EXTM3U\nseg1.ts\n/abs/seg2.ts\n#EXT-X-ENDLIST";
        let ok = parse_m3u8("https://cdn.test/v/p.m3u8?tok=1", vod).unwrap();
        assert_eq!(
            ok.segment_urls,
            vec!["https://cdn.test/v/seg1.ts", "https://cdn.test/abs/seg2.ts"]
        );
        assert!(is_hls_url("https://cdn.test/master.m3u8?token=abc"));
        assert!(!is_hls_url("https://cdn.test/movie.mp4"));
    }

    #[test]
    fn hls_downloader_fetches_master_and_concatenates_segments() {
        let seg1 = b"AAAA_TS_PACKET_1_".to_vec();
        let seg2 = b"BBBB_TS_PACKET_2_".to_vec();
        let seg3 = b"CCCC_TS_PACKET_3_".to_vec();
        let mut expected = Vec::new();
        expected.extend_from_slice(&seg1);
        expected.extend_from_slice(&seg2);
        expected.extend_from_slice(&seg3);
        let expected_sha = hex::encode(Sha256::digest(&expected));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let (s1, s2, s3) = (seg1.clone(), seg2.clone(), seg3.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (a1, a2, a3) = (s1.clone(), s2.clone(), s3.clone());
                thread::spawn(move || {
                    let mut br = BufReader::new(stream.try_clone().unwrap());
                    let mut req_line = String::new();
                    let _ = br.read_line(&mut req_line);
                    let mut line = String::new();
                    while br.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                        line.clear();
                    }
                    let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                    let body: Vec<u8> = match path {
                        "/master.m3u8" => b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000\nlow.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2500000\nhigh/media.m3u8\n".to_vec(),
                        "/high/media.m3u8" => b"#EXTM3U\n#EXTINF:4.0,\nseg1.ts\n#EXTINF:4.0,\nseg2.ts\n#EXTINF:4.0,\nseg3.ts\n#EXT-X-ENDLIST\n".to_vec(),
                        "/high/seg1.ts" => a1,
                        "/high/seg2.ts" => a2,
                        "/high/seg3.ts" => a3,
                        _ => Vec::new(),
                    };
                    let mut s = stream;
                    let _ = write!(
                        s,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(&body);
                });
            }
        });

        let downloader = HlsDownloader::new(Arc::new(StdHttpClient::default()));
        let dir = std::env::temp_dir();
        let final_path = dir.join(format!("browso_hls_test_{}.ts", std::process::id()));
        let part_path = dir.join(format!("browso_hls_test_{}.ts.part", std::process::id()));
        let cancel = CancellationToken::new();
        let cfg = RangeDownloadConfig { write_motw: false, ..RangeDownloadConfig::default() };

        let url = format!("http://{addr}/master.m3u8");
        let outcome = downloader
            .download_playlist(&url, &final_path, &part_path, &cfg, &cancel, |_| {})
            .unwrap();
        assert_eq!(outcome.sha256, expected_sha);
        assert_eq!(std::fs::read(&final_path).unwrap(), expected);
        let _ = std::fs::remove_file(&final_path);
    }
}
