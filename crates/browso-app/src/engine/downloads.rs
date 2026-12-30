//! Native download execution bridge wiring `default_http_client()` (`WinHttpClient` on Windows),
//! `RangeEngine`, and `HlsDownloader` (`.m3u8`) into `browso-app` with live progress,
//! pause/resume/cancel tokens, automatic startup recovery of incomplete `.part` files,
//! and the `browso://downloads` UI.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use browso_core::model::{DownloadJob, DownloadSegment, DownloadStatus, Settings};
use browso_download::{
    categorize_filename, claim_unique_path, default_http_client, inspect_download_url, is_hls_url,
    DownloadQueue, HlsDownloader, HttpStreamClient, RangeDownloadConfig, RangeEngine, RangeError,
    ResumeState,
};
use browso_runtime::pool::{CancellationToken, CoalescedWakeup, WorkerEvent};
use browso_runtime::throttle::TokenBucket;
use crossbeam_channel::Sender;

/// Live progress snapshot tracked in memory per download job for UI rendering.
#[derive(Debug, Clone, Default)]
pub struct DownloadMetrics {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub sha256: Option<String>,
}

/// Manages active `RangeEngine` and `HlsDownloader` worker threads backed by
/// `default_http_client()` (`WinHttpClient` on Windows, `StdHttpClient` fallback on non-Windows).
pub struct DownloadManager {
    engine: Arc<RangeEngine>,
    hls: Arc<HlsDownloader>,
    global_bucket: Arc<TokenBucket>,
    active_tokens: HashMap<String, CancellationToken>,
    pub metrics: HashMap<String, DownloadMetrics>,
    worker_tx: Sender<WorkerEvent>,
    wakeup: CoalescedWakeup,
    seq: u64,
}

impl DownloadManager {
    /// Creates a production `DownloadManager` backed by `default_http_client()`
    /// (native Windows `WinHttpClient` with TLS + system proxy support).
    pub fn new(worker_tx: Sender<WorkerEvent>, wakeup: CoalescedWakeup) -> Self {
        Self::with_client(default_http_client(), worker_tx, wakeup)
    }

    /// Creates a `DownloadManager` with a custom `HttpStreamClient` (useful for tests).
    pub fn with_client(
        client: Arc<dyn HttpStreamClient>,
        worker_tx: Sender<WorkerEvent>,
        wakeup: CoalescedWakeup,
    ) -> Self {
        Self {
            engine: Arc::new(RangeEngine::new(Arc::clone(&client))),
            hls: Arc::new(HlsDownloader::new(client)),
            global_bucket: Arc::new(TokenBucket::unlimited()),
            active_tokens: HashMap::new(),
            metrics: HashMap::new(),
            worker_tx,
            wakeup,
            seq: 0,
        }
    }

    /// Updates global bandwidth cap from `Settings::dl_global_kbps` (`0` = unlimited).
    pub fn apply_speed_limit(&mut self, global_kbps: u64) {
        self.global_bucket.set_rate(global_kbps.saturating_mul(1024));
    }

    /// Seeds `self.seq` past any persisted `dl-<N>` IDs so newly created downloads never collide.
    fn sync_seq_from_queue(&mut self, queue: &DownloadQueue) {
        for job in &queue.jobs {
            if let Some(n) = job.id.strip_prefix("dl-").and_then(|s| s.parse::<u64>().ok()) {
                if n > self.seq {
                    self.seq = n;
                }
            }
        }
    }

    /// Validates `url`, claims a unique output path, enqueues the job, and launches
    /// a dedicated background `RangeEngine` or `HlsDownloader` worker thread.
    pub fn start_download(
        &mut self,
        queue: &mut DownloadQueue,
        url: &str,
        suggested_filename: Option<&str>,
        settings: &Settings,
        private: bool,
    ) -> Result<String, String> {
        let inspection = inspect_download_url(url)?;
        self.apply_speed_limit(settings.dl_global_kbps);
        self.sync_seq_from_queue(queue);

        let dl_dir = resolve_download_dir(settings);
        let raw_name = suggested_filename
            .filter(|s| !s.trim().is_empty())
            .map(|s| {
                let trimmed = s.trim();
                if is_hls_url(url) && is_hls_url(trimmed) {
                    replace_hls_extension_with_ts(trimmed)
                } else {
                    trimmed.to_string()
                }
            })
            .unwrap_or_else(|| extract_filename_from_url(url));

        let final_path = claim_unique_path(&dl_dir, &raw_name)
            .map_err(|e| format!("failed to allocate download path: {e}"))?;
        let part_path = PathBuf::from(format!("{}.part", final_path.to_string_lossy()));

        self.seq += 1;
        let now_ms = now_unix_ms();
        let id = format!("dl-{}", self.seq);
        let category = categorize_filename(&final_path.to_string_lossy()).to_string();

        let job = DownloadJob {
            id: id.clone(),
            url: inspection.safe_display_url,
            final_path: final_path.to_string_lossy().to_string(),
            part_path: part_path.to_string_lossy().to_string(),
            status: DownloadStatus::Queued,
            category,
            created_at: now_ms,
            updated_at: now_ms,
            private,
            ..Default::default()
        };
        queue.enqueue(job)?;
        if let Some(j) = queue.jobs.iter_mut().find(|j| j.id == id) {
            j.status = DownloadStatus::Probing;
        }

        self.spawn_worker(
            id.clone(),
            url.trim().to_string(),
            final_path,
            part_path,
            settings,
            None,
        );
        Ok(id)
    }

    /// Resumes an existing paused, failed, or interrupted job from its saved `.part` file
    /// and persisted segment/ETag checkpoint via `RangeEngine::download_or_resume_to_path`
    /// (or restarts `.m3u8` playlists via `HlsDownloader`).
    pub fn resume_job(
        &mut self,
        queue: &mut DownloadQueue,
        id: &str,
        settings: &Settings,
    ) -> Result<(), String> {
        if self.active_tokens.contains_key(id) {
            return Ok(());
        }
        self.apply_speed_limit(settings.dl_global_kbps);

        let (url, final_path, part_path, resume_state) = {
            let job = queue
                .jobs
                .iter_mut()
                .find(|j| j.id == id)
                .ok_or_else(|| format!("download job {id} not found"))?;
            if matches!(job.status, DownloadStatus::Completed | DownloadStatus::Canceled) {
                return Err(format!("download job {id} is already {:?}", job.status));
            }
            job.status = DownloadStatus::Probing;
            job.error = None;
            job.updated_at = now_unix_ms();

            let part = if job.part_path.trim().is_empty() {
                format!("{}.part", job.final_path)
            } else {
                job.part_path.clone()
            };
            job.part_path = part.clone();

            let resume = ResumeState {
                etag: job.etag.clone(),
                last_modified: job.last_modified.clone(),
                total_bytes: job.total_bytes,
                segments: job.segments.clone(),
            };
            (
                job.url.clone(),
                PathBuf::from(&job.final_path),
                PathBuf::from(part),
                resume,
            )
        };

        let prior_written: u64 = resume_state.segments.iter().map(|s| s.written).sum();
        let m = self.metrics.entry(id.to_string()).or_default();
        m.downloaded_bytes = prior_written;
        m.total_bytes = resume_state.total_bytes;

        self.spawn_worker(
            id.to_string(),
            url,
            final_path,
            part_path,
            settings,
            Some(resume_state),
        );
        Ok(())
    }

    /// Scans `queue` restored from `downloads_queue.json` on startup and automatically
    /// resumes paused or interrupted jobs that have incomplete `.part` files (or were
    /// mid-flight when Browso exited), up to `settings.dl_max_active`.
    pub fn restore_and_resume_on_startup(
        &mut self,
        queue: &mut DownloadQueue,
        settings: &Settings,
    ) -> usize {
        self.sync_seq_from_queue(queue);
        let max_active = settings.dl_max_active.max(1) as usize;

        for job in &queue.jobs {
            let written: u64 = if !job.segments.is_empty() {
                job.segments.iter().map(|s| s.written).sum()
            } else if job.status == DownloadStatus::Completed {
                job.total_bytes.unwrap_or(0)
            } else {
                std::fs::metadata(&job.part_path).map(|m| m.len()).unwrap_or(0)
            };
            self.metrics.insert(
                job.id.clone(),
                DownloadMetrics {
                    downloaded_bytes: written,
                    total_bytes: job.total_bytes,
                    speed_bps: 0,
                    sha256: None,
                },
            );
        }

        let candidates: Vec<String> = queue
            .jobs
            .iter()
            .filter(|j| {
                let has_part = !j.part_path.is_empty() && Path::new(&j.part_path).exists();
                match j.status {
                    DownloadStatus::Probing
                    | DownloadStatus::Downloading
                    | DownloadStatus::Finalizing
                    | DownloadStatus::Queued => true,
                    DownloadStatus::Paused => has_part,
                    _ => false,
                }
            })
            .map(|j| j.id.clone())
            .collect();

        let mut resumed = 0usize;
        for id in candidates {
            if resumed >= max_active {
                if let Some(j) = queue.jobs.iter_mut().find(|j| j.id == id) {
                    j.status = DownloadStatus::Queued;
                }
                continue;
            }
            if self.resume_job(queue, &id, settings).is_ok() {
                resumed += 1;
            }
        }
        resumed
    }

    fn spawn_worker(
        &mut self,
        id: String,
        raw_url: String,
        final_path: PathBuf,
        part_path: PathBuf,
        settings: &Settings,
        resume: Option<ResumeState>,
    ) {
        let cancel = CancellationToken::new();
        self.active_tokens.insert(id.clone(), cancel.clone());
        self.metrics.entry(id.clone()).or_default();

        let cfg = RangeDownloadConfig {
            max_segments: settings.dl_segments_per_file.clamp(1, 16),
            segmentation_enabled: settings.dl_segmentation_enabled,
            global_bucket: Arc::clone(&self.global_bucket),
            job_bucket: Arc::new(TokenBucket::unlimited()),
            write_motw: true,
        };

        let engine = Arc::clone(&self.engine);
        let hls = Arc::clone(&self.hls);
        let id_bg = id.clone();
        let tx = self.worker_tx.clone();
        let wk = self.wakeup.clone();

        let _ = thread::Builder::new()
            .name(format!("browso-dl-{id_bg}"))
            .spawn(move || {
                let tx_prog = tx.clone();
                let wk_prog = wk.clone();
                let id_prog = id_bg.clone();

                let on_progress = move |prog: browso_download::RangeProgress| {
                    let _ = tx_prog.try_send(WorkerEvent::DownloadProgress {
                        id: id_prog.clone(),
                        downloaded_bytes: prog.downloaded_bytes,
                        total_bytes: prog.total_bytes,
                        speed_bps: prog.speed_bps,
                        etag: prog.etag,
                        last_modified: prog.last_modified,
                        segments: prog.segments,
                    });
                    wk_prog.signal();
                };

                let res = if is_hls_url(&raw_url) {
                    hls.download_playlist(
                        &raw_url,
                        &final_path,
                        &part_path,
                        &cfg,
                        &cancel,
                        on_progress,
                    )
                } else {
                    engine.download_or_resume_to_path(
                        &raw_url,
                        &final_path,
                        &part_path,
                        &cfg,
                        resume.as_ref(),
                        &cancel,
                        on_progress,
                    )
                };

                match res {
                    Ok(outcome) => {
                        let _ = tx.send(WorkerEvent::DownloadFinished {
                            id: id_bg,
                            final_path: outcome.final_path.to_string_lossy().to_string(),
                            total_bytes: outcome.total_bytes,
                            sha256: outcome.sha256,
                        });
                    }
                    Err(RangeError::Canceled) => {
                        let _ = tx.send(WorkerEvent::DownloadFailed {
                            id: id_bg,
                            error: "Canceled".to_string(),
                            canceled: true,
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(WorkerEvent::DownloadFailed {
                            id: id_bg,
                            error: e.to_string(),
                            canceled: false,
                        });
                    }
                }
                wk.signal();
            });
    }

    pub fn pause_job(&mut self, queue: &mut DownloadQueue, id: &str) {
        if let Some(tok) = self.active_tokens.remove(id) {
            tok.cancel();
        }
        if let Some(job) = queue.jobs.iter_mut().find(|j| j.id == id) {
            if matches!(
                job.status,
                DownloadStatus::Queued | DownloadStatus::Probing | DownloadStatus::Downloading
            ) {
                job.status = DownloadStatus::Paused;
                job.updated_at = now_unix_ms();
            }
        }
    }

    /// Cleanly aborts active WinHTTP sockets on app exit while preserving `.part` files
    /// and marking in-flight jobs `Paused` so the next launch resumes automatically.
    pub fn pause_all_for_shutdown(&mut self, queue: &mut DownloadQueue) {
        for (_, tok) in self.active_tokens.drain() {
            tok.cancel();
        }
        queue.pause_all();
    }

    /// Returns the verified local path for a completed Video/Audio download so it can
    /// be registered in `MediaBridge` and opened in the embedded player.
    pub fn completed_media_path(queue: &DownloadQueue, id: &str) -> Option<PathBuf> {
        let job = queue.jobs.iter().find(|j| j.id == id)?;
        if job.status != DownloadStatus::Completed {
            return None;
        }
        if !matches!(job.category.as_str(), "Video" | "Audio") {
            return None;
        }
        let path = PathBuf::from(&job.final_path);
        if path.exists() {
            Some(path)
        } else {
            None
        }
    }

    pub fn cancel_job(&mut self, queue: &mut DownloadQueue, id: &str) {
        if let Some(tok) = self.active_tokens.remove(id) {
            tok.cancel();
        }
        if let Some(job) = queue.jobs.iter_mut().find(|j| j.id == id) {
            if !matches!(job.status, DownloadStatus::Completed | DownloadStatus::Canceled) {
                job.status = DownloadStatus::Canceled;
                job.updated_at = now_unix_ms();
                let _ = std::fs::remove_file(&job.part_path);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_progress(
        &mut self,
        queue: &mut DownloadQueue,
        id: &str,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        speed_bps: u64,
        etag: Option<String>,
        last_modified: Option<String>,
        segments: Vec<DownloadSegment>,
    ) {
        let entry = self.metrics.entry(id.to_string()).or_default();
        entry.downloaded_bytes = downloaded_bytes;
        entry.total_bytes = total_bytes;
        entry.speed_bps = speed_bps;

        if let Some(job) = queue.jobs.iter_mut().find(|j| j.id == id) {
            if matches!(job.status, DownloadStatus::Queued | DownloadStatus::Probing) {
                job.status = DownloadStatus::Downloading;
            }
            if total_bytes.is_some() {
                job.total_bytes = total_bytes;
            }
            if etag.is_some() {
                job.etag = etag;
            }
            if last_modified.is_some() {
                job.last_modified = last_modified;
            }
            if !segments.is_empty() {
                job.range_supported = true;
                job.segments = segments;
            }
            job.updated_at = now_unix_ms();
        }
    }

    pub fn on_finished(
        &mut self,
        queue: &mut DownloadQueue,
        id: &str,
        final_path: String,
        total_bytes: u64,
        sha256: String,
    ) {
        self.active_tokens.remove(id);
        let entry = self.metrics.entry(id.to_string()).or_default();
        entry.downloaded_bytes = total_bytes;
        entry.total_bytes = Some(total_bytes);
        entry.speed_bps = 0;
        entry.sha256 = Some(sha256);

        if let Some(job) = queue.jobs.iter_mut().find(|j| j.id == id) {
            job.final_path = final_path;
            job.total_bytes = Some(total_bytes);
            job.status = DownloadStatus::Completed;
            job.error = None;
            job.updated_at = now_unix_ms();
        }
    }

    pub fn on_failed(
        &mut self,
        queue: &mut DownloadQueue,
        id: &str,
        error: String,
        canceled: bool,
    ) {
        self.active_tokens.remove(id);
        if let Some(m) = self.metrics.get_mut(id) {
            m.speed_bps = 0;
        }
        if let Some(job) = queue.jobs.iter_mut().find(|j| j.id == id) {
            if canceled && job.status == DownloadStatus::Paused {
                return;
            }
            job.status = if canceled {
                DownloadStatus::Canceled
            } else {
                DownloadStatus::Failed
            };
            job.error = if canceled { None } else { Some(error) };
            job.updated_at = now_unix_ms();
        }
    }
}

pub fn resolve_download_dir(settings: &Settings) -> PathBuf {
    let custom = settings.download_dir.trim();
    if !custom.is_empty() {
        return PathBuf::from(custom);
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile).join("Downloads");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join("Downloads");
    }
    std::env::temp_dir().join("BrowsoDownloads")
}

fn replace_hls_extension_with_ts(name: &str) -> String {
    let stem = name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .filter(|s| !s.is_empty())
        .unwrap_or("stream");
    format!("{stem}.ts")
}

pub fn extract_filename_from_url(url: &str) -> String {
    let no_frag = url.split('#').next().unwrap_or(url);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);
    let tail = no_query.rsplit('/').next().unwrap_or("");
    if is_hls_url(url) {
        return replace_hls_extension_with_ts(tail);
    }
    if tail.is_empty() || !tail.contains('.') {
        "download.bin".to_string()
    } else {
        tail.to_string()
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn format_bytes(n: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let f = n as f64;
    if f >= GB {
        format!("{:.2} GB", f / GB)
    } else if f >= MB {
        format!("{:.2} MB", f / MB)
    } else if f >= KB {
        format!("{:.1} KB", f / KB)
    } else {
        format!("{n} B")
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Renders the built-in `browso://downloads` manager page using the default theme.
pub fn render_downloads_html(
    queue: &DownloadQueue,
    metrics: &HashMap<String, DownloadMetrics>,
    ipc_token: &str,
) -> String {
    render_downloads_html_with_settings(queue, metrics, &Settings::default(), ipc_token)
}

/// Renders the built-in `browso://downloads` manager page with a gradient hero banner,
/// live speed/ETA summary, and sleek rounded download cards matched to `ThemePalette`.
pub fn render_downloads_html_with_settings(
    queue: &DownloadQueue,
    metrics: &HashMap<String, DownloadMetrics>,
    settings: &Settings,
    ipc_token: &str,
) -> String {
    let palette = crate::ui::theme::ThemePalette::from_settings(settings);
    let css_vars = palette.css_vars();
    let token_js = serde_json::to_string(ipc_token).unwrap_or_else(|_| "\"\"".into());

    let mut running_count = 0usize;
    let mut completed_count = 0usize;
    let mut total_speed_bps = 0u64;
    for job in &queue.jobs {
        match job.status {
            DownloadStatus::Queued | DownloadStatus::Probing | DownloadStatus::Downloading => {
                running_count += 1;
                if let Some(m) = metrics.get(&job.id) {
                    total_speed_bps = total_speed_bps.saturating_add(m.speed_bps);
                }
            }
            DownloadStatus::Completed => completed_count += 1,
            _ => {}
        }
    }

    let hero_sub = if running_count > 0 {
        format!("{running_count} running &middot; {}/s", format_bytes(total_speed_bps))
    } else if completed_count > 0 {
        format!("Idle &middot; {completed_count} completed")
    } else {
        "WinHTTP Multi-Segment &amp; HLS Engine ready".to_string()
    };

    let mut cards = String::new();
    for job in queue.jobs.iter().rev() {
        let m = metrics.get(&job.id).cloned().unwrap_or_default();
        let name = Path::new(&job.final_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&job.final_path);
        let total = m.total_bytes.or(job.total_bytes);
        let pct = match (m.downloaded_bytes, total) {
            (dl, Some(tot)) if tot > 0 => ((dl as f64 / tot as f64) * 100.0).min(100.0),
            (_, _) if job.status == DownloadStatus::Completed => 100.0,
            _ => 0.0,
        };
        let speed = if m.speed_bps > 0 {
            format!("{}/s", format_bytes(m.speed_bps))
        } else {
            format!("{:?}", job.status)
        };
        let eta = match (total, m.speed_bps) {
            (Some(tot), bps) if bps > 0 && tot > m.downloaded_bytes => {
                let secs = (tot - m.downloaded_bytes) / bps;
                format!(" &middot; {secs}s left")
            }
            _ => String::new(),
        };
        let size_str = match total {
            Some(tot) => format!("{} of {}", format_bytes(m.downloaded_bytes), format_bytes(tot)),
            None => format_bytes(m.downloaded_bytes),
        };
        let err_html = job
            .error
            .as_deref()
            .map(|e| format!("<div class='err'>{}</div>", html_escape(e)))
            .unwrap_or_default();

        let controls = match job.status {
            DownloadStatus::Queued | DownloadStatus::Probing | DownloadStatus::Downloading => {
                format!(
                    "<button onclick=\"sendCmd('pause','{id}')\">Pause</button><button onclick=\"sendCmd('cancel','{id}')\">Cancel</button>",
                    id = html_escape(&job.id)
                )
            }
            DownloadStatus::Paused | DownloadStatus::Failed => {
                format!(
                    "<button onclick=\"sendCmd('resume','{id}')\">Resume</button><button onclick=\"sendCmd('cancel','{id}')\">Cancel</button>",
                    id = html_escape(&job.id)
                )
            }
            DownloadStatus::Completed if matches!(job.category.as_str(), "Video" | "Audio") => {
                format!(
                    "<button class='play' onclick=\"sendCmd('play','{id}')\">Play in Browso</button>",
                    id = html_escape(&job.id)
                )
            }
            _ => String::new(),
        };

        cards.push_str(&format!(
            "<div class='card'>\
               <div class='card-top'>\
                 <div class='meta'>\
                   <div class='name'>{} <span class='badge'>{}</span></div>\
                   <div class='sub'>{} &middot; {}{}</div>\
                   {}\
                 </div>\
                 <div class='right'>\
                   <span class='pct'>{:.0}%</span>\
                   <div class='actions'>{}</div>\
                 </div>\
               </div>\
               <div class='bar'><div style='width:{:.1}%'></div></div>\
             </div>",
            html_escape(name),
            html_escape(&job.category),
            html_escape(&size_str),
            html_escape(&speed),
            eta,
            err_html,
            pct,
            controls,
            pct,
        ));
    }

    if cards.is_empty() {
        cards.push_str("<div class='empty'>No downloads yet. Paste an HTTP/HTTPS or .m3u8 URL above, or click any download link in WebView2.</div>");
    }

    format!(
        "<!doctype html><html lang='en'><head><meta charset='utf-8'/><title>Browso Downloads</title><style>\
        :root{{{css_vars}}}\
        *{{box-sizing:border-box;margin:0;padding:0}}\
        body{{background:var(--bg);color:var(--text);font:13px/1.5 'Segoe UI',system-ui,sans-serif;padding:28px 20px}}\
        .wrap{{max-width:860px;margin:0 auto;display:flex;flex-direction:column;gap:14px}}\
        .hero{{background:var(--accent-grad);border-radius:16px;padding:24px 26px;color:#fff;box-shadow:0 12px 28px rgba(0,0,0,0.28)}}\
        .hero h1{{font-size:24px;font-weight:600;margin-bottom:4px}}\
        .hero-sub{{font-size:13px;opacity:.9}}\
        .add{{display:flex;gap:8px}}\
        input{{flex:1;padding:11px 14px;border-radius:12px;border:1px solid var(--border);background:var(--panel);color:var(--text);outline:none;font-size:13px}}\
        input:focus{{border-color:var(--accent)}}\
        button{{padding:8px 14px;border-radius:10px;border:1px solid var(--border);background:var(--surface);color:var(--text);cursor:pointer;font-size:12px;font-weight:500}}\
        button:hover{{border-color:var(--accent)}}\
        button.primary,button.play{{background:var(--accent-grad);border-color:transparent;color:#fff;font-weight:600}}\
        .card{{background:var(--panel);border:1px solid var(--border);border-radius:14px;padding:16px 18px;display:flex;flex-direction:column;gap:12px}}\
        .card-top{{display:flex;justify-content:space-between;align-items:center;gap:14px}}\
        .meta{{min-width:0;flex:1}}\
        .name{{font-size:14px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}\
        .badge{{font-size:11px;font-weight:500;background:var(--surface);border:1px solid var(--border);color:var(--muted);padding:2px 7px;border-radius:999px;margin-left:6px}}\
        .sub{{font-size:12px;color:var(--muted);margin-top:3px}}\
        .err{{font-size:12px;color:#f87171;margin-top:4px}}\
        .right{{display:flex;align-items:center;gap:12px}}\
        .pct{{font-size:20px;font-weight:600;min-width:48px;text-align:right}}\
        .actions{{display:flex;gap:8px}}\
        .bar{{height:6px;background:var(--surface);border-radius:999px;overflow:hidden}}\
        .bar>div{{height:100%;background:var(--accent-grad);border-radius:999px;transition:width .2s}}\
        .empty{{background:var(--panel);border:1px solid var(--border);border-radius:14px;text-align:center;color:var(--muted);padding:34px 20px}}\
        </style></head><body>\
        <div class='wrap'>\
          <div class='hero'><h1>Downloads</h1><div class='hero-sub'>{hero_sub}</div></div>\
          <form class='add' onsubmit='startDl(event)'>\
            <input id='dlUrl' type='url' placeholder='Paste HTTP/HTTPS file URL or .m3u8 playlist...' required />\
            <button class='primary' type='submit'>Download</button>\
          </form>\
          {cards}\
        </div>\
        <script>\
        const IPC_TOKEN={token_js};\
        function post(msg){{if(window.chrome&&window.chrome.webview)window.chrome.webview.postMessage(JSON.stringify(Object.assign({{token:IPC_TOKEN}},msg)));}}\
        function startDl(e){{e.preventDefault();var u=document.getElementById('dlUrl').value.trim();if(u){{post({{cmd:'start_download',url:u}});document.getElementById('dlUrl').value='';}}}}\
        function sendCmd(action,id){{post({{cmd:'download_control',action:action,id:id}});}}\
        </script></body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use browso_core::model::{DownloadQueueState, SCHEMA_VERSION};
    use browso_runtime::persist::load_or_quarantine;
    use browso_runtime::pool::{ComputePool, FnWakeup};
    use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
    use std::net::TcpListener;

    #[test]
    fn resumes_interrupted_part_file_from_persisted_queue_on_startup() {
        let payload: Vec<u8> = (0..64_000u32).map(|i| (i % 241) as u8).collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let data = Arc::new(payload.clone());

        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let d = data.clone();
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
                            "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nETag: \"r1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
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

        let root = std::env::temp_dir().join(format!("browso_startup_resume_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        let final_path = root.join("archive.bin");
        let part_path = root.join("archive.bin.part");
        let queue_json_path = root.join("downloads_queue.json");

        {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&part_path)
                .unwrap();
            f.set_len(64_000).unwrap();
            f.seek(SeekFrom::Start(0)).unwrap();
            f.write_all(&payload[..20_000]).unwrap();
        }

        let persisted = DownloadQueueState {
            schema_ver: SCHEMA_VERSION,
            jobs: vec![DownloadJob {
                id: "dl-7".into(),
                url: format!("http://{addr}/archive.bin"),
                final_path: final_path.to_string_lossy().to_string(),
                part_path: part_path.to_string_lossy().to_string(),
                total_bytes: Some(64_000),
                etag: Some("\"r1\"".into()),
                range_supported: true,
                segments: vec![
                    DownloadSegment { index: 0, start: 0, end: 31_999, written: 20_000 },
                    DownloadSegment { index: 1, start: 32_000, end: 63_999, written: 0 },
                ],
                status: DownloadStatus::Paused,
                category: "Other".into(),
                ..Default::default()
            }],
        };
        std::fs::write(&queue_json_path, serde_json::to_vec(&persisted).unwrap()).unwrap();

        let loaded = load_or_quarantine::<DownloadQueueState>(&queue_json_path);
        let mut queue = DownloadQueue::from_persisted_state(loaded);
        let (tx, rx) = ComputePool::create_channel();
        let wakeup = CoalescedWakeup::new(Arc::new(FnWakeup(|| {})));
        let mut mgr = DownloadManager::new(tx, wakeup);
        let settings = Settings::default();

        assert_eq!(mgr.restore_and_resume_on_startup(&mut queue, &settings), 1);

        let mut completed = false;
        for _ in 0..50 {
            if let Ok(ev) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
                match ev {
                    WorkerEvent::DownloadProgress {
                        id,
                        downloaded_bytes,
                        total_bytes,
                        speed_bps,
                        etag,
                        last_modified,
                        segments,
                    } => {
                        mgr.on_progress(
                            &mut queue,
                            &id,
                            downloaded_bytes,
                            total_bytes,
                            speed_bps,
                            etag,
                            last_modified,
                            segments,
                        );
                    }
                    WorkerEvent::DownloadFinished { id, final_path, total_bytes, sha256 } => {
                        mgr.on_finished(&mut queue, &id, final_path, total_bytes, sha256);
                        completed = true;
                        break;
                    }
                    WorkerEvent::DownloadFailed { error, .. } => panic!("resume failed: {error}"),
                    _ => {}
                }
            }
        }

        assert!(completed, "expected resumed download to complete");
        assert_eq!(std::fs::read(&final_path).unwrap(), payload);
        assert!(!part_path.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn download_manager_routes_m3u8_to_hls_downloader() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                thread::spawn(move || {
                    let mut br = BufReader::new(stream.try_clone().unwrap());
                    let mut req_line = String::new();
                    let _ = br.read_line(&mut req_line);
                    let mut line = String::new();
                    while br.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                        line.clear();
                    }
                    let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                    let body: &[u8] = match path {
                        "/clip.m3u8" => b"#EXTM3U\n#EXTINF:2.0,\np1.ts\n#EXTINF:2.0,\np2.ts\n#EXT-X-ENDLIST\n",
                        "/p1.ts" => b"SEG_ONE_",
                        "/p2.ts" => b"SEG_TWO",
                        _ => b"",
                    };
                    let mut s = stream;
                    let _ = write!(
                        s,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(body);
                });
            }
        });

        let root = std::env::temp_dir().join(format!("browso_hls_mgr_{}", std::process::id()));
        let settings = Settings {
            download_dir: root.to_string_lossy().to_string(),
            ..Settings::default()
        };
        let (tx, rx) = ComputePool::create_channel();
        let wakeup = CoalescedWakeup::new(Arc::new(FnWakeup(|| {})));
        let mut mgr = DownloadManager::new(tx, wakeup);
        let mut queue = DownloadQueue::new();

        let id = mgr
            .start_download(&mut queue, &format!("http://{addr}/clip.m3u8"), None, &settings, false)
            .unwrap();
        assert_eq!(queue.jobs.iter().find(|j| j.id == id).unwrap().category, "Video");

        let mut out_path = None;
        for _ in 0..50 {
            if let Ok(ev) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
                if let WorkerEvent::DownloadFinished { final_path, .. } = ev {
                    out_path = Some(final_path);
                    break;
                } else if let WorkerEvent::DownloadFailed { error, .. } = ev {
                    panic!("HLS download failed: {error}");
                }
            }
        }
        let path = out_path.expect("expected HLS DownloadFinished");
        assert!(path.ends_with(".ts"));
        assert_eq!(std::fs::read(&path).unwrap(), b"SEG_ONE_SEG_TWO");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn renders_play_button_only_for_completed_video_and_audio() {
        let mut q = DownloadQueue::new();
        q.jobs.push(DownloadJob {
            id: "dl-1".into(),
            url: "https://cdn.test/clip.ts".into(),
            final_path: "clip.ts".into(),
            status: DownloadStatus::Completed,
            category: "Video".into(),
            ..Default::default()
        });
        q.jobs.push(DownloadJob {
            id: "dl-2".into(),
            url: "https://cdn.test/song.mp3".into(),
            final_path: "song.mp3".into(),
            status: DownloadStatus::Completed,
            category: "Audio".into(),
            ..Default::default()
        });
        q.jobs.push(DownloadJob {
            id: "dl-3".into(),
            url: "https://cdn.test/data.zip".into(),
            final_path: "data.zip".into(),
            status: DownloadStatus::Completed,
            category: "Archives".into(),
            ..Default::default()
        });
        let html = render_downloads_html(&q, &HashMap::new(), "test-nonce");
        assert!(html.contains("sendCmd('play','dl-1')"));
        assert!(html.contains("sendCmd('play','dl-2')"));
        assert!(!html.contains("sendCmd('play','dl-3')"));
    }
}
