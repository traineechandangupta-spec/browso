use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use browso_core::model::DownloadSegment;
use browso_runtime::pool::CancellationToken;
use browso_runtime::throttle::TokenBucket;
use sha2::{Digest, Sha256};

use crate::bridge::write_motw_zone_identifier;

pub const MIB: u64 = 1024 * 1024;
pub const DEFAULT_MIN_SPLIT_BYTES: u64 = 2 * MIB;
pub const DEFAULT_MAX_SEGMENTS: u32 = 8;
pub const RETRY_BACKOFF_SECS: [u64; 5] = [1, 2, 4, 8, 16];
pub const STREAM_CHUNK_BYTES: usize = 16 * 1024;
const PROGRESS_THROTTLE_MS: u64 = 150;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeInfo {
    pub accept_ranges: bool,
    pub content_length: Option<u64>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub suggested_filename: Option<String>,
}

#[derive(Debug)]
pub enum RangeError {
    InvalidUrl(String),
    UnsupportedScheme(String),
    HttpStatus { status: u16, message: String },
    Canceled,
    Io(io::Error),
    Protocol(String),
}

impl fmt::Display for RangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(m) => write!(f, "invalid URL: {m}"),
            Self::UnsupportedScheme(m) => write!(f, "unsupported scheme: {m}"),
            Self::HttpStatus { status, message } => write!(f, "HTTP {status}: {message}"),
            Self::Canceled => write!(f, "download canceled"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Protocol(m) => write!(f, "HTTP protocol error: {m}"),
        }
    }
}

impl std::error::Error for RangeError {}
impl From<io::Error> for RangeError {
    fn from(v: io::Error) -> Self { Self::Io(v) }
}

pub trait HttpStreamClient: Send + Sync {
    fn probe(&self, url: &str) -> Result<ProbeInfo, RangeError>;
    fn fetch_range(
        &self,
        url: &str,
        start: u64,
        end_inclusive: Option<u64>,
        cancel: &CancellationToken,
    ) -> Result<Box<dyn Read + Send>, RangeError>;
}

#[derive(Debug, Clone)]
pub struct StdHttpClient {
    pub timeout: Duration,
}

impl Default for StdHttpClient {
    fn default() -> Self { Self { timeout: Duration::from_secs(30) } }
}

fn parse_http_url(url: &str) -> Result<(String, u16, String), RangeError> {
    if url.starts_with("https://") {
        return Err(RangeError::UnsupportedScheme("https requires TLS client".into()));
    }
    let rest = url.strip_prefix("http://").ok_or_else(|| RangeError::InvalidUrl("expected http://".into()))?;
    let (auth, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    let hp = auth.rsplit_once('@').map(|(_, x)| x).unwrap_or(auth);
    let (host, port) = match hp.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().map_err(|_| RangeError::InvalidUrl("bad port".into()))?),
        None => (hp.to_string(), 80),
    };
    Ok((host, port, path))
}

fn read_headers<R: BufRead>(r: &mut R) -> Result<(u16, Vec<(String, String)>), RangeError> {
    let mut line = String::new();
    r.read_line(&mut line)?;
    let status = line.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| RangeError::Protocol("malformed status line".into()))?;
    let mut hdrs = Vec::new();
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            hdrs.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    Ok((status, hdrs))
}

impl HttpStreamClient for StdHttpClient {
    fn probe(&self, url: &str) -> Result<ProbeInfo, RangeError> {
        let (host, port, path) = parse_http_url(url)?;
        let mut s = TcpStream::connect(format!("{host}:{port}"))?;
        s.set_read_timeout(Some(self.timeout))?;
        write!(s, "HEAD {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n")?;
        let mut br = BufReader::new(s);
        let (status, hdrs) = read_headers(&mut br)?;
        if !(200..300).contains(&status) {
            return Err(RangeError::HttpStatus { status, message: "HEAD failed".into() });
        }
        let get = |k: &str| hdrs.iter().find(|(hk, _)| hk == k).map(|(_, v)| v.clone());
        Ok(ProbeInfo {
            accept_ranges: get("accept-ranges").map(|v| v.eq_ignore_ascii_case("bytes")).unwrap_or(false),
            content_length: get("content-length").and_then(|v| v.parse::<u64>().ok()),
            etag: get("etag"),
            last_modified: get("last-modified"),
            suggested_filename: None,
        })
    }

    fn fetch_range(&self, url: &str, start: u64, end_inclusive: Option<u64>, cancel: &CancellationToken) -> Result<Box<dyn Read + Send>, RangeError> {
        if cancel.is_cancelled() {
            return Err(RangeError::Canceled);
        }
        let (host, port, path) = parse_http_url(url)?;
        let mut s = TcpStream::connect(format!("{host}:{port}"))?;
        s.set_read_timeout(Some(self.timeout))?;
        let range = match end_inclusive {
            Some(e) => format!("Range: bytes={start}-{e}\r\n"),
            None => format!("Range: bytes={start}-\r\n"),
        };
        write!(s, "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\n{range}Connection: close\r\n\r\n")?;
        let mut br = BufReader::new(s);
        let (status, _) = read_headers(&mut br)?;
        if status != 206 && !(status == 200 && start == 0) {
            return Err(RangeError::HttpStatus { status, message: "GET range failed".into() });
        }
        Ok(Box::new(br))
    }
}

pub fn plan_segments(total_bytes: u64, max_segments: u32, segmentation_enabled: bool) -> Vec<DownloadSegment> {
    if total_bytes == 0 {
        return Vec::new();
    }
    let cap = max_segments.max(1);
    let desired = if !segmentation_enabled || total_bytes < 2 * MIB {
        1
    } else if total_bytes <= 10 * MIB {
        2
    } else if total_bytes <= 50 * MIB {
        4
    } else {
        cap
    };
    let count = desired.min(cap).max(1) as u64;
    let base = total_bytes / count;
    let rem = total_bytes % count;
    let mut out = Vec::with_capacity(count as usize);
    let mut cur = 0u64;
    for i in 0..count {
        let len = base + u64::from(i < rem);
        out.push(DownloadSegment { index: i as u32, start: cur, end: cur + len - 1, written: 0 });
        cur += len;
    }
    out
}

pub fn steal_work(segments: &mut Vec<DownloadSegment>, min_split_bytes: u64) -> Option<u32> {
    let (best_idx, remaining) = segments
        .iter()
        .enumerate()
        .map(|(i, s)| (i, (s.end + 1).saturating_sub(s.start + s.written)))
        .max_by_key(|(_, rem)| *rem)?;
    if remaining < min_split_bytes {
        return None;
    }
    let half = remaining / 2;
    let orig_end = segments[best_idx].end;
    let split_start = orig_end + 1 - half;
    segments[best_idx].end = split_start - 1;
    let new_index = segments.len() as u32;
    segments.push(DownloadSegment { index: new_index, start: split_start, end: orig_end, written: 0 });
    Some(new_index)
}

#[derive(Clone)]
pub struct SparsePartWriter {
    path: PathBuf,
}

impl SparsePartWriter {
    pub fn create(path: &Path, total_bytes: Option<u64>) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let f = OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
        if let Some(len) = total_bytes {
            f.set_len(len)?;
        }
        Ok(Self { path: path.to_path_buf() })
    }

    pub fn download_segment<C: HttpStreamClient + ?Sized>(
        &self,
        client: &C,
        url: &str,
        seg: &mut DownloadSegment,
        global_bucket: &TokenBucket,
        job_bucket: &TokenBucket,
        cancel: &CancellationToken,
    ) -> Result<(), RangeError> {
        self.download_segment_with_counters(
            client,
            url,
            seg,
            global_bucket,
            job_bucket,
            cancel,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn download_segment_with_counters<C: HttpStreamClient + ?Sized>(
        &self,
        client: &C,
        url: &str,
        seg: &mut DownloadSegment,
        global_bucket: &TokenBucket,
        job_bucket: &TokenBucket,
        cancel: &CancellationToken,
        total_progress: Option<&AtomicU64>,
        seg_written: Option<&AtomicU64>,
    ) -> Result<(), RangeError> {
        let mut attempt = 0usize;
        loop {
            let resume_at = seg.start + seg.written;
            if resume_at > seg.end {
                return Ok(());
            }
            match client.fetch_range(url, resume_at, Some(seg.end), cancel) {
                Ok(mut reader) => {
                    let mut file = OpenOptions::new().write(true).open(&self.path)?;
                    file.seek(SeekFrom::Start(resume_at))?;
                    let mut buf = [0u8; STREAM_CHUNK_BYTES];
                    loop {
                        if cancel.is_cancelled() {
                            return Err(RangeError::Canceled);
                        }
                        let left = (seg.end + 1).saturating_sub(seg.start + seg.written) as usize;
                        if left == 0 {
                            return Ok(());
                        }
                        let to_read = left.min(buf.len());
                        let n = reader.read(&mut buf[..to_read])?;
                        if n == 0 {
                            break;
                        }
                        if !global_bucket.consume(n as u64, cancel) || !job_bucket.consume(n as u64, cancel) {
                            return Err(RangeError::Canceled);
                        }
                        file.write_all(&buf[..n])?;
                        seg.written += n as u64;
                        if let Some(sc) = seg_written {
                            sc.store(seg.written, Ordering::Relaxed);
                        }
                        if let Some(counter) = total_progress {
                            counter.fetch_add(n as u64, Ordering::Relaxed);
                        }
                    }
                    if seg.start + seg.written > seg.end {
                        return Ok(());
                    }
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
}

/// Persisted checkpoint passed to `RangeEngine::download_or_resume_to_path` so
/// interrupted or paused `.part` files resume without redownloading verified bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResumeState {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub total_bytes: Option<u64>,
    pub segments: Vec<DownloadSegment>,
}

impl ResumeState {
    fn validators_match(&self, probe: &ProbeInfo) -> bool {
        if !probe.accept_ranges {
            return false;
        }
        if let (Some(old), Some(new)) = (self.etag.as_deref(), probe.etag.as_deref()) {
            if old != new {
                return false;
            }
        }
        if let (Some(old), Some(new)) = (self.last_modified.as_deref(), probe.last_modified.as_deref()) {
            if old != new {
                return false;
            }
        }
        if let (Some(old_len), Some(new_len)) = (self.total_bytes, probe.content_length) {
            if old_len != new_len {
                return false;
            }
        }
        true
    }
}

#[derive(Clone)]
pub struct RangeDownloadConfig {
    pub max_segments: u32,
    pub segmentation_enabled: bool,
    pub global_bucket: Arc<TokenBucket>,
    pub job_bucket: Arc<TokenBucket>,
    pub write_motw: bool,
}

impl Default for RangeDownloadConfig {
    fn default() -> Self {
        Self {
            max_segments: DEFAULT_MAX_SEGMENTS,
            segmentation_enabled: true,
            global_bucket: Arc::new(TokenBucket::unlimited()),
            job_bucket: Arc::new(TokenBucket::unlimited()),
            write_motw: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub segments: Vec<DownloadSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeOutcome {
    pub final_path: PathBuf,
    pub total_bytes: u64,
    pub sha256: String,
    pub range_supported: bool,
    pub segments: Vec<DownloadSegment>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// High-level multi-segment download orchestrator backed by any `HttpStreamClient`
/// (natively `WinHttpClient` on Windows via `default_http_client()`).
#[derive(Clone)]
pub struct RangeEngine {
    client: Arc<dyn HttpStreamClient>,
}

impl RangeEngine {
    pub fn new(client: Arc<dyn HttpStreamClient>) -> Self {
        Self { client }
    }

    pub fn with_default_client() -> Self {
        Self { client: crate::default_http_client() }
    }

    pub fn probe(&self, url: &str) -> Result<ProbeInfo, RangeError> {
        self.client.probe(url)
    }

    /// Starts a fresh download (delegates to `download_or_resume_to_path` with `resume = None`).
    pub fn download_to_path<F>(
        &self,
        url: &str,
        final_path: &Path,
        part_path: &Path,
        cfg: &RangeDownloadConfig,
        cancel: &CancellationToken,
        on_progress: F,
    ) -> Result<RangeOutcome, RangeError>
    where
        F: Fn(RangeProgress) + Send + Sync + 'static,
    {
        self.download_or_resume_to_path(url, final_path, part_path, cfg, None, cancel, on_progress)
    }

    /// Probes, resumes an existing `.part` file when ETag/Last-Modified/length validators match
    /// (or cleanly starts fresh otherwise), downloads via multi-segment or single-stream,
    /// verifies SHA-256, atomically moves `part_path` -> `final_path`, and writes Windows MOTW.
    #[allow(clippy::too_many_arguments)]
    pub fn download_or_resume_to_path<F>(
        &self,
        url: &str,
        final_path: &Path,
        part_path: &Path,
        cfg: &RangeDownloadConfig,
        resume: Option<&ResumeState>,
        cancel: &CancellationToken,
        on_progress: F,
    ) -> Result<RangeOutcome, RangeError>
    where
        F: Fn(RangeProgress) + Send + Sync + 'static,
    {
        if cancel.is_cancelled() {
            return Err(RangeError::Canceled);
        }

        let probe = self.client.probe(url).unwrap_or_default();
        let total_opt = probe.content_length;
        let part_meta_len = std::fs::metadata(part_path).ok().map(|m| m.len());
        let can_resume_segments = resume
            .map(|r| {
                r.validators_match(&probe)
                    && !r.segments.is_empty()
                    && part_meta_len.is_some()
                    && total_opt.map(|t| part_meta_len == Some(t)).unwrap_or(false)
            })
            .unwrap_or(false);

        let can_segment = probe.accept_ranges && cfg.segmentation_enabled && total_opt.unwrap_or(0) > 0;
        let segments: Vec<DownloadSegment> = if can_resume_segments {
            resume.unwrap().segments.clone()
        } else {
            match total_opt {
                Some(total) if total > 0 => plan_segments(total, cfg.max_segments, can_segment),
                _ => Vec::new(),
            }
        };

        let prior_bytes: u64 = if can_resume_segments {
            segments.iter().map(|s| s.written).sum()
        } else {
            0
        };

        let downloaded = Arc::new(AtomicU64::new(prior_bytes));
        let started = Instant::now();
        let on_progress = Arc::new(on_progress);

        let completed_segments: Vec<DownloadSegment>;
        let final_total: u64;

        if !segments.is_empty() && probe.accept_ranges {
            let writer = SparsePartWriter::create(part_path, total_opt)?;

            // Shared per-segment atomic counters so live progress snapshots carry exact resume checkpoints
            let seg_templates: Arc<Vec<DownloadSegment>> = Arc::new(segments.clone());
            let seg_counters: Arc<Vec<AtomicU64>> = Arc::new(
                segments.iter().map(|s| AtomicU64::new(s.written)).collect(),
            );

            let reporter_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let rep_done_bg = Arc::clone(&reporter_done);
            let rep_dl = Arc::clone(&downloaded);
            let rep_cb = Arc::clone(&on_progress);
            let rep_tpl = Arc::clone(&seg_templates);
            let rep_cnt = Arc::clone(&seg_counters);
            let rep_etag = probe.etag.clone();
            let rep_lm = probe.last_modified.clone();

            let rep_handle = thread::spawn(move || {
                while !rep_done_bg.load(Ordering::Acquire) {
                    let cur = rep_dl.load(Ordering::Relaxed);
                    let session_bytes = cur.saturating_sub(prior_bytes);
                    let elapsed = started.elapsed().as_secs_f64().max(0.05);
                    let snap: Vec<DownloadSegment> = rep_tpl
                        .iter()
                        .enumerate()
                        .map(|(i, s)| DownloadSegment {
                            index: s.index,
                            start: s.start,
                            end: s.end,
                            written: rep_cnt[i].load(Ordering::Relaxed),
                        })
                        .collect();
                    rep_cb(RangeProgress {
                        downloaded_bytes: cur,
                        total_bytes: total_opt,
                        speed_bps: (session_bytes as f64 / elapsed) as u64,
                        etag: rep_etag.clone(),
                        last_modified: rep_lm.clone(),
                        segments: snap,
                    });
                    thread::sleep(Duration::from_millis(PROGRESS_THROTTLE_MS));
                }
            });

            let seg_results: Arc<Mutex<Vec<Result<DownloadSegment, RangeError>>>> =
                Arc::new(Mutex::new(Vec::with_capacity(segments.len())));
            let mut handles = Vec::with_capacity(segments.len());

            for (slot, mut seg) in segments.into_iter().enumerate() {
                let client = Arc::clone(&self.client);
                let writer_c = writer.clone();
                let url_c = url.to_string();
                let g_bkt = Arc::clone(&cfg.global_bucket);
                let j_bkt = Arc::clone(&cfg.job_bucket);
                let cancel_c = cancel.clone();
                let dl_c = Arc::clone(&downloaded);
                let cnt_c = Arc::clone(&seg_counters);
                let res_c = Arc::clone(&seg_results);

                handles.push(thread::spawn(move || {
                    let r = writer_c
                        .download_segment_with_counters(
                            client.as_ref(),
                            &url_c,
                            &mut seg,
                            &g_bkt,
                            &j_bkt,
                            &cancel_c,
                            Some(&dl_c),
                            Some(&cnt_c[slot]),
                        )
                        .map(|()| seg);
                    res_c.lock().unwrap_or_else(|e| e.into_inner()).push(r);
                }));
            }

            for h in handles {
                let _ = h.join();
            }
            reporter_done.store(true, Ordering::Release);
            let _ = rep_handle.join();

            // Emit one final checkpoint snapshot even if canceled so exact written counts persist
            let final_snap: Vec<DownloadSegment> = seg_templates
                .iter()
                .enumerate()
                .map(|(i, s)| DownloadSegment {
                    index: s.index,
                    start: s.start,
                    end: s.end,
                    written: seg_counters[i].load(Ordering::Relaxed),
                })
                .collect();
            let cur_bytes = downloaded.load(Ordering::Relaxed);
            let elapsed = started.elapsed().as_secs_f64().max(0.05);
            on_progress(RangeProgress {
                downloaded_bytes: cur_bytes,
                total_bytes: total_opt,
                speed_bps: (cur_bytes.saturating_sub(prior_bytes) as f64 / elapsed) as u64,
                etag: probe.etag.clone(),
                last_modified: probe.last_modified.clone(),
                segments: final_snap,
            });

            let mut results = seg_results.lock().unwrap_or_else(|e| e.into_inner());
            let mut ok_segs = Vec::with_capacity(results.len());
            for res in results.drain(..) {
                ok_segs.push(res?);
            }
            ok_segs.sort_by_key(|s| s.index);
            final_total = ok_segs.iter().map(|s| s.written).sum();
            completed_segments = ok_segs;
        } else {
            // Single-stream download with optional byte-offset resume when Range is supported
            if let Some(parent) = part_path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            let resume_offset = match (resume, part_meta_len) {
                (Some(r), Some(existing)) if existing > 0 && r.validators_match(&probe) => {
                    if total_opt.map(|t| existing < t).unwrap_or(true) {
                        existing
                    } else {
                        0
                    }
                }
                _ => 0,
            };

            let mut reader = self.client.fetch_range(url, resume_offset, None, cancel)?;
            let mut file = if resume_offset > 0 {
                let mut f = OpenOptions::new().write(true).open(part_path)?;
                f.seek(SeekFrom::Start(resume_offset))?;
                f
            } else {
                OpenOptions::new().write(true).create(true).truncate(true).open(part_path)?
            };

            let mut buf = [0u8; STREAM_CHUNK_BYTES];
            let mut total_written = resume_offset;
            let mut last_report = Instant::now();

            loop {
                if cancel.is_cancelled() {
                    return Err(RangeError::Canceled);
                }
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                if !cfg.global_bucket.consume(n as u64, cancel) || !cfg.job_bucket.consume(n as u64, cancel) {
                    return Err(RangeError::Canceled);
                }
                file.write_all(&buf[..n])?;
                total_written += n as u64;
                if last_report.elapsed() >= Duration::from_millis(PROGRESS_THROTTLE_MS) {
                    let elapsed = started.elapsed().as_secs_f64().max(0.05);
                    on_progress(RangeProgress {
                        downloaded_bytes: total_written,
                        total_bytes: total_opt,
                        speed_bps: (total_written.saturating_sub(resume_offset) as f64 / elapsed) as u64,
                        etag: probe.etag.clone(),
                        last_modified: probe.last_modified.clone(),
                        segments: Vec::new(),
                    });
                    last_report = Instant::now();
                }
            }
            file.flush()?;
            final_total = total_written;
            completed_segments = if total_written > 0 {
                vec![DownloadSegment { index: 0, start: 0, end: total_written - 1, written: total_written }]
            } else {
                Vec::new()
            };
        }

        let elapsed = started.elapsed().as_secs_f64().max(0.05);
        on_progress(RangeProgress {
            downloaded_bytes: final_total,
            total_bytes: Some(final_total),
            speed_bps: (final_total.saturating_sub(prior_bytes) as f64 / elapsed) as u64,
            etag: probe.etag.clone(),
            last_modified: probe.last_modified.clone(),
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
            total_bytes: final_total,
            sha256,
            range_supported: probe.accept_ranges,
            segments: completed_segments,
            etag: probe.etag,
            last_modified: probe.last_modified,
        })
    }
}

pub fn verify_file_sha256(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn adaptive_planning_and_work_stealing() {
        let mut segs = plan_segments(100 * MIB, 8, true);
        assert_eq!(segs.len(), 8);
        let stolen = steal_work(&mut segs, DEFAULT_MIN_SPLIT_BYTES);
        assert!(stolen.is_some());
        assert_eq!(segs.len(), 9);
    }

    #[test]
    fn range_engine_resumes_partial_part_file_and_verifies_sha256() {
        let payload: Vec<u8> = (0..128_000u32).map(|i| (i % 251) as u8).collect();
        let expected_sha = hex::encode(Sha256::digest(&payload));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let data = Arc::new(payload.clone());

        let srv_data = data.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let d = srv_data.clone();
                thread::spawn(move || {
                    let mut br = BufReader::new(stream.try_clone().unwrap());
                    let mut req_line = String::new();
                    let _ = br.read_line(&mut req_line);
                    let mut range_hdr = None;
                    let mut line = String::new();
                    while br.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                            range_hdr = Some(v.trim().to_string());
                        }
                        line.clear();
                    }
                    let mut s = stream;
                    if req_line.starts_with("HEAD") {
                        let _ = write!(
                            s,
                            "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            d.len()
                        );
                    } else if let Some(rh) = range_hdr {
                        let (a, b) = rh.split_once('-').unwrap();
                        let start: usize = a.parse().unwrap();
                        let end: usize = b.parse().unwrap_or(d.len() - 1).min(d.len() - 1);
                        let slice = &d[start..=end];
                        let _ = write!(
                            s,
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        );
                        let _ = s.write_all(slice);
                    }
                });
            }
        });

        let url = format!("http://{addr}/blob.bin");
        let engine = RangeEngine::new(Arc::new(StdHttpClient::default()));
        let dir = std::env::temp_dir();
        let final_path = dir.join(format!("browso_resume_test_{}.bin", std::process::id()));
        let part_path = dir.join(format!("browso_resume_test_{}.bin.part", std::process::id()));

        // Pre-populate .part with the first half of segment 0 and zero for segment 1
        {
            let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&part_path).unwrap();
            f.set_len(128_000).unwrap();
            f.seek(SeekFrom::Start(0)).unwrap();
            f.write_all(&payload[..32_000]).unwrap();
        }

        let resume = ResumeState {
            etag: Some("\"v1\"".into()),
            last_modified: None,
            total_bytes: Some(128_000),
            segments: vec![
                DownloadSegment { index: 0, start: 0, end: 63_999, written: 32_000 },
                DownloadSegment { index: 1, start: 64_000, end: 127_999, written: 0 },
            ],
        };

        let cancel = CancellationToken::new();
        let cfg = RangeDownloadConfig { write_motw: false, ..RangeDownloadConfig::default() };

        let outcome = engine
            .download_or_resume_to_path(&url, &final_path, &part_path, &cfg, Some(&resume), &cancel, |_| {})
            .unwrap();
        assert_eq!(outcome.sha256, expected_sha);
        assert_eq!(outcome.total_bytes, 128_000);
        assert!(final_path.exists());
        let _ = std::fs::remove_file(&final_path);
    }
}
