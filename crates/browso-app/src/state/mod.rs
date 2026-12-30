pub mod commands;
pub mod events;
pub mod profiles;
pub mod tabs;

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use std::time::{SystemTime, UNIX_EPOCH};

use browso_core::adblock::FilterEngine;
use browso_core::model::{
    resolve_address_input, Bookmark, BookmarksState, DownloadStatus, ExtensionsState,
    HistoryState, NoteEntry, NotesState, OAuthSession, PasswordsState, Settings, Visit,
    WindowPlace, HISTORY_MAX,
};
use browso_download::queue::DownloadQueue;
use browso_runtime::persist::{PersistHandle, StoreKind};
use browso_runtime::pool::WorkerEvent;
use browso_runtime::telemetry::Telemetry;

use crate::engine::downloads::{render_downloads_html_with_settings, DownloadManager};
use crate::engine::webview::WebViewHost;
use crate::import::browser_import::import_bookmarks_from_browser;
use crate::integrations::ext::{install_from_chrome_web_store, install_unpacked_extension, remove_extension, toggle_extension};
use crate::integrations::google::{build_google_auth_url, generate_pkce_pair, DEFAULT_GOOGLE_CLIENT_ID};
use crate::integrations::sync::sync_bookmarks_with_drive;
use crate::integrations::translate::translate_text;
use crate::integrations::update::check_latest_release;
use crate::integrations::vault::{delete_password, upsert_password};
use crate::state::commands::{DeferredUiAction, PendingCommandQueue};
use crate::state::events::UiEvent;
use crate::state::tabs::{TabKind, TabManager};
use crate::ui::chrome::ChromeState;
use crate::ui::diagnostics::render_diagnostics_html;
use crate::ui::home::render_home_html;
use crate::ui::pages::{
    render_bookmarks_html, render_extensions_html, render_history_html, render_memory_html,
    render_notes_html, render_passwords_html, render_translate_html,
};
use crate::ui::player::EMBEDDED_PLAYER_HTML;
use crate::ui::scene::DirtyRects;
use crate::ui::settings::render_settings_html;

fn unix_secs_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct AppState {
    pub profile_dir: PathBuf,
    pub window: WindowPlace,
    pub settings: Settings,
    pub tabs: TabManager,
    pub adblock: FilterEngine,
    pub downloads: DownloadQueue,
    pub download_mgr: DownloadManager,
    pub persist: PersistHandle,
    pub telemetry: Telemetry,
    pub webview: WebViewHost,
    pub chrome: ChromeState,
    pub bookmarks: BookmarksState,
    pub history: HistoryState,
    pub notes: NotesState,
    pub passwords: PasswordsState,
    pub extensions: ExtensionsState,
    pub oauth_session: Option<OAuthSession>,
    pub last_translation: Option<String>,
    pub dirty: DirtyRects,
    pub deferred_actions: PendingCommandQueue,
}

impl AppState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        profile_dir: PathBuf,
        window: WindowPlace,
        settings: Settings,
        tabs: TabManager,
        adblock: FilterEngine,
        downloads: DownloadQueue,
        download_mgr: DownloadManager,
        persist: PersistHandle,
        telemetry: Telemetry,
        webview: WebViewHost,
    ) -> Self {
        let width = window.width;
        let show_bookmarks_bar = settings.show_bookmarks_bar;
        let initial_url = tabs
            .tabs
            .get(tabs.active)
            .map(|t| t.url.clone())
            .unwrap_or_else(|| "browso://home".to_string());
        let chrome = ChromeState {
            address_text: initial_url,
            width,
            show_bookmarks_bar,
            ..ChromeState::default()
        };
        webview.set_chrome_height(chrome.total_height());
        Self {
            profile_dir,
            window,
            settings,
            tabs,
            adblock,
            downloads,
            download_mgr,
            persist,
            telemetry,
            webview,
            chrome,
            bookmarks: BookmarksState::default(),
            history: HistoryState::default(),
            notes: NotesState::default(),
            passwords: PasswordsState::default(),
            extensions: ExtensionsState::default(),
            oauth_session: None,
            last_translation: None,
            dirty: DirtyRects::full(),
            deferred_actions: PendingCommandQueue::new(),
        }
    }

    pub fn active_download_count(&self) -> usize {
        self.downloads
            .jobs
            .iter()
            .filter(|j| {
                matches!(
                    j.status,
                    DownloadStatus::Queued | DownloadStatus::Probing | DownloadStatus::Downloading
                )
            })
            .count()
    }

    fn sync_chrome_download_badge(&mut self) {
        let mut total_dl = 0u64;
        let mut total_size = 0u64;
        let mut running = 0usize;
        for job in &self.downloads.jobs {
            if matches!(
                job.status,
                DownloadStatus::Queued | DownloadStatus::Probing | DownloadStatus::Downloading
            ) {
                running += 1;
                if let Some(m) = self.download_mgr.metrics.get(&job.id) {
                    total_dl = total_dl.saturating_add(m.downloaded_bytes);
                    if let Some(t) = m.total_bytes.or(job.total_bytes) {
                        total_size = total_size.saturating_add(t);
                    }
                }
            }
        }
        self.chrome.active_dl_pct = if running == 0 {
            None
        } else if total_size > 0 {
            Some(((total_dl as f64 / total_size as f64) * 100.0).clamp(0.0, 100.0) as u8)
        } else {
            Some(0)
        };
    }

    /// Resumes paused or interrupted downloads loaded from `downloads_queue.json`
    /// whose `.part` files are incomplete on disk.
    pub fn restore_downloads_on_startup(&mut self) -> usize {
        let resumed = self
            .download_mgr
            .restore_and_resume_on_startup(&mut self.downloads, &self.settings);
        if resumed > 0 {
            self.sync_chrome_download_badge();
            self.telemetry.record(
                0,
                "INFO",
                "download",
                format!("Auto-resumed {resumed} incomplete download(s) from downloads_queue.json"),
            );
        }
        resumed
    }

    /// Pauses active downloads cleanly on app exit so `.part` files and segment
    /// checkpoints survive intact in `downloads_queue.json` for automatic resume.
    pub fn pause_active_downloads_for_shutdown(&mut self) {
        self.download_mgr.pause_all_for_shutdown(&mut self.downloads);
        self.sync_chrome_download_badge();
    }

    fn is_downloads_tab_active(&self) -> bool {
        self.tabs
            .tabs
            .get(self.tabs.active)
            .map(|t| t.url == "browso://downloads")
            .unwrap_or(false)
    }

    fn refresh_downloads_view_if_active(&self) {
        if self.is_downloads_tab_active() {
            let html = render_downloads_html_with_settings(
                &self.downloads,
                &self.download_mgr.metrics,
                &self.settings,
                &self.webview.shared.ipc_token,
            );
            self.webview.navigate_to_string(&html);
        }
    }

    fn render_url_in_webview(&self, url: &str) {
        match url {
            "browso://home" | "about:blank" => {
                let html = render_home_html(
                    &self.settings,
                    self.active_download_count(),
                    &self.webview.shared.ipc_token,
                );
                self.webview.navigate_to_string(&html);
            }
            "browso://diagnostics" => {
                let html = render_diagnostics_html(&self.telemetry);
                self.webview.navigate_to_string(&html);
            }
            "browso://downloads" => {
                let html = render_downloads_html_with_settings(
                    &self.downloads,
                    &self.download_mgr.metrics,
                    &self.settings,
                    &self.webview.shared.ipc_token,
                );
                self.webview.navigate_to_string(&html);
            }
            "browso://settings" => {
                let html = render_settings_html(&self.settings, false, &self.webview.shared.ipc_token);
                self.webview.navigate_to_string(&html);
            }
            "browso://history" => {
                let html = render_history_html(&self.history.visits, &self.settings, &self.webview.shared.ipc_token);
                self.webview.navigate_to_string(&html);
            }
            "browso://bookmarks" => {
                let html = render_bookmarks_html(&self.bookmarks.items, &self.settings, &self.webview.shared.ipc_token);
                self.webview.navigate_to_string(&html);
            }
            "browso://notes" => {
                let html = render_notes_html(&self.notes.notes, &self.settings, &self.webview.shared.ipc_token);
                self.webview.navigate_to_string(&html);
            }
            "browso://passwords" => {
                let html = render_passwords_html(&self.passwords.entries, &self.settings, &self.webview.shared.ipc_token);
                self.webview.navigate_to_string(&html);
            }
            "browso://extensions" => {
                let html = render_extensions_html(&self.extensions.extensions, &self.settings, &self.webview.shared.ipc_token);
                self.webview.navigate_to_string(&html);
            }
            "browso://memory" => {
                let html = render_memory_html(
                    self.tabs.tabs.len(),
                    self.active_download_count(),
                    self.adblock.rule_count(),
                    &self.telemetry,
                    &self.settings,
                    &self.webview.shared.ipc_token,
                );
                self.webview.navigate_to_string(&html);
            }
            "browso://translate" => {
                let html = render_translate_html(
                    self.last_translation.as_deref(),
                    &self.settings,
                    &self.webview.shared.ipc_token,
                );
                self.webview.navigate_to_string(&html);
            }
            "browso://player" => {}
            other => {
                self.webview.navigate(other);
            }
        }
    }

    pub fn dispatch_event(&mut self, event: UiEvent) -> Option<DeferredUiAction> {
        match event {
            UiEvent::StartupComplete => {
                self.webview.begin_prewarm(&self.profile_dir);
                for ext in &self.extensions.extensions {
                    if ext.enabled {
                        self.webview.load_browser_extension(std::path::Path::new(&ext.path));
                    }
                }
                let url = self
                    .tabs
                    .tabs
                    .get(self.tabs.active)
                    .map(|t| t.url.clone())
                    .unwrap_or_else(|| "browso://home".to_string());
                self.render_url_in_webview(&url);
                None
            }
            UiEvent::RequestOpenMedia => Some(DeferredUiAction::OpenFilePicker),
            UiEvent::OpenMediaFiles(paths) => {
                let mut playlist_items = Vec::new();
                {
                    let mut bridge = self
                        .webview
                        .shared
                        .media_bridge
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    for path in paths {
                        let title = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("Media")
                            .to_string();
                        let virtual_url = bridge.register_user_selected_file(path);
                        playlist_items.push(serde_json::json!({
                            "title": title,
                            "url": virtual_url
                        }));
                    }
                }
                if !playlist_items.is_empty() {
                    self.tabs.open_tab("browso://player", TabKind::Normal);
                    self.chrome.editing_address = false;
                    self.chrome.address_text = "browso://player".to_string();
                    let json = serde_json::to_string(&playlist_items)
                        .unwrap_or_else(|_| "[]".into())
                        .replace('&', "\\u0026")
                        .replace('<', "\\u003c")
                        .replace('>', "\\u003e");
                    let html = EMBEDDED_PLAYER_HTML.replace(
                        "</body>",
                        &format!("<script>window.addEventListener('DOMContentLoaded',()=>window.browsoLoadPlaylist({json}));</script></body>"),
                    );
                    self.webview.navigate_to_string(&html);
                    self.dirty.mark_all();
                }
                None
            }
            UiEvent::OpenDownloads => {
                if !self.is_downloads_tab_active() {
                    self.tabs.open_tab("browso://downloads", TabKind::Normal);
                }
                self.chrome.editing_address = false;
                self.chrome.address_text = "browso://downloads".to_string();
                self.render_url_in_webview("browso://downloads");
                self.dirty.mark_all();
                None
            }
            UiEvent::StartDownload { url, suggested_filename } => {
                let private = self
                    .tabs
                    .tabs
                    .get(self.tabs.active)
                    .map(|t| t.kind == TabKind::Private)
                    .unwrap_or(false);
                match self.download_mgr.start_download(
                    &mut self.downloads,
                    &url,
                    suggested_filename.as_deref(),
                    &self.settings,
                    private,
                ) {
                    Ok(id) => {
                        self.sync_chrome_download_badge();
                        self.telemetry.record(
                            0,
                            "INFO",
                            "download",
                            format!("Started native download {id}"),
                        );
                        self.refresh_downloads_view_if_active();
                    }
                    Err(err) => {
                        self.telemetry.record(0, "WARN", "download", err);
                    }
                }
                self.dirty.mark_all();
                None
            }
            UiEvent::PauseDownload(id) => {
                self.download_mgr.pause_job(&mut self.downloads, &id);
                self.sync_chrome_download_badge();
                self.refresh_downloads_view_if_active();
                self.dirty.mark_all();
                None
            }
            UiEvent::ResumeDownload(id) => {
                if let Err(err) = self
                    .download_mgr
                    .resume_job(&mut self.downloads, &id, &self.settings)
                {
                    self.telemetry.record(0, "WARN", "download", err);
                }
                self.sync_chrome_download_badge();
                self.refresh_downloads_view_if_active();
                self.dirty.mark_all();
                None
            }
            UiEvent::CancelDownload(id) => {
                self.download_mgr.cancel_job(&mut self.downloads, &id);
                self.sync_chrome_download_badge();
                self.refresh_downloads_view_if_active();
                self.dirty.mark_all();
                None
            }
            UiEvent::OpenSettings => {
                let already = self
                    .tabs
                    .tabs
                    .get(self.tabs.active)
                    .map(|t| t.url == "browso://settings")
                    .unwrap_or(false);
                if !already {
                    self.tabs.open_tab("browso://settings", TabKind::Normal);
                }
                self.chrome.editing_address = false;
                self.chrome.address_text = "browso://settings".to_string();
                self.render_url_in_webview("browso://settings");
                self.dirty.mark_all();
                None
            }
            UiEvent::OpenDiagnostics => {
                self.tabs.open_tab("browso://diagnostics", TabKind::Normal);
                self.chrome.editing_address = false;
                self.chrome.address_text = "browso://diagnostics".to_string();
                self.render_url_in_webview("browso://diagnostics");
                self.dirty.mark_all();
                None
            }
            UiEvent::OpenHome => {
                self.dispatch_event(UiEvent::Navigate("browso://home".to_string()))
            }
            UiEvent::GoBack => {
                self.webview.go_back();
                None
            }
            UiEvent::GoForward => {
                self.webview.go_forward();
                None
            }
            UiEvent::Reload => {
                let active_url = self
                    .tabs
                    .tabs
                    .get(self.tabs.active)
                    .map(|t| t.url.clone())
                    .unwrap_or_default();
                if active_url.starts_with("browso://") {
                    self.render_url_in_webview(&active_url);
                } else {
                    self.webview.reload();
                }
                None
            }
            UiEvent::ToggleBookmarksBar => {
                self.settings.show_bookmarks_bar = !self.settings.show_bookmarks_bar;
                self.chrome.show_bookmarks_bar = self.settings.show_bookmarks_bar;
                self.webview.set_chrome_height(self.chrome.total_height());
                if let Ok(bytes) = serde_json::to_vec(&self.settings) {
                    self.persist.enqueue(StoreKind::Settings, bytes);
                }
                self.dirty.mark_all();
                None
            }
            UiEvent::FocusAddressBar => {
                self.chrome.begin_address_edit();
                self.dirty.mark_all();
                None
            }
            UiEvent::AddressChar(ch) => {
                self.chrome.push_address_char(ch);
                self.dirty.mark_all();
                None
            }
            UiEvent::AddressBackspace => {
                self.chrome.backspace_address();
                self.dirty.mark_all();
                None
            }
            UiEvent::CancelAddressEdit => {
                let cur = self
                    .tabs
                    .tabs
                    .get(self.tabs.active)
                    .map(|t| t.url.clone())
                    .unwrap_or_default();
                self.chrome.cancel_address_edit(&cur);
                self.dirty.mark_all();
                None
            }
            UiEvent::SubmitAddressBar => {
                self.chrome.editing_address = false;
                let resolved = resolve_address_input(
                    &self.chrome.address_text,
                    &self.settings.search_engine,
                );
                self.dispatch_event(UiEvent::Navigate(resolved))
            }
            UiEvent::Navigate(url) => {
                self.chrome.editing_address = false;
                let is_private = self
                    .tabs
                    .tabs
                    .get(self.tabs.active)
                    .map(|t| t.kind == TabKind::Private)
                    .unwrap_or(false);
                self.tabs.navigate_active(&url);
                self.chrome.address_text = url.clone();
                if !is_private && (url.starts_with("https://") || url.starts_with("http://")) {
                    self.history.visits.push(Visit {
                        url: url.clone(),
                        title: url.clone(),
                        visited_at: unix_secs_now(),
                    });
                    if self.history.visits.len() > HISTORY_MAX {
                        let excess = self.history.visits.len() - HISTORY_MAX;
                        self.history.visits.drain(0..excess);
                    }
                    if let Ok(bytes) = serde_json::to_vec(&self.history) {
                        self.persist.enqueue(StoreKind::History, bytes);
                    }
                }
                self.render_url_in_webview(&url);
                self.dirty.mark_all();
                None
            }
            UiEvent::NewTab => {
                self.tabs.open_tab("browso://home", TabKind::Normal);
                self.chrome.editing_address = false;
                self.chrome.address_text = "browso://home".to_string();
                self.render_url_in_webview("browso://home");
                self.dirty.mark_all();
                None
            }
            UiEvent::SelectTab(idx) => {
                if idx < self.tabs.tabs.len() {
                    self.tabs.active = idx;
                    let url = self.tabs.tabs[idx].url.clone();
                    self.chrome.editing_address = false;
                    self.chrome.address_text = url.clone();
                    self.render_url_in_webview(&url);
                    self.dirty.mark_all();
                }
                None
            }
            UiEvent::CloseTab(idx) => {
                if self.tabs.tabs.len() > 1 && idx < self.tabs.tabs.len() {
                    self.tabs.tabs.remove(idx);
                    if self.tabs.active >= self.tabs.tabs.len() {
                        self.tabs.active = self.tabs.tabs.len() - 1;
                    }
                    let url = self.tabs.tabs[self.tabs.active].url.clone();
                    self.chrome.editing_address = false;
                    self.chrome.address_text = url.clone();
                    self.render_url_in_webview(&url);
                    self.dirty.mark_all();
                }
                None
            }
            UiEvent::Resize(w, h) => {
                self.window.width = w;
                self.window.height = h;
                self.chrome.width = w;
                self.webview.resize(w, h);
                self.dirty.mark_all();
                None
            }
        }
    }

    pub fn handle_worker_event(&mut self, event: WorkerEvent) -> Option<DeferredUiAction> {
        match event {
            WorkerEvent::AdblockCompiled(eng) => {
                self.adblock = (*eng).clone();
                if let Ok(mut shared_eng) = self.webview.shared.adblock.write() {
                    *shared_eng = (*eng).clone();
                }
                self.telemetry.record(
                    0,
                    "INFO",
                    "adblock",
                    format!("Loaded {} rules", self.adblock.rule_count()),
                );
                None
            }
            WorkerEvent::NavigateRequested { input } => {
                let resolved = resolve_address_input(&input, &self.settings.search_engine);
                self.dispatch_event(UiEvent::Navigate(resolved))
            }
            WorkerEvent::DownloadRequested { url, suggested_filename, private } => {
                match self.download_mgr.start_download(
                    &mut self.downloads,
                    &url,
                    suggested_filename.as_deref(),
                    &self.settings,
                    private,
                ) {
                    Ok(id) => {
                        self.sync_chrome_download_badge();
                        self.telemetry.record(
                            0,
                            "INFO",
                            "download",
                            format!("Intercepted WebView2 download {id}"),
                        );
                        if !self.is_downloads_tab_active() {
                            let _ = self.dispatch_event(UiEvent::OpenDownloads);
                        } else {
                            self.refresh_downloads_view_if_active();
                        }
                    }
                    Err(err) => {
                        self.telemetry.record(0, "WARN", "download", err);
                    }
                }
                self.dirty.mark_all();
                None
            }
            WorkerEvent::DownloadControl { action, id } => {
                match action.as_str() {
                    "pause" => self.download_mgr.pause_job(&mut self.downloads, &id),
                    "resume" => {
                        if let Err(err) = self
                            .download_mgr
                            .resume_job(&mut self.downloads, &id, &self.settings)
                        {
                            self.telemetry.record(0, "WARN", "download", err);
                        }
                    }
                    "cancel" => self.download_mgr.cancel_job(&mut self.downloads, &id),
                    "play" => {
                        if let Some(path) = DownloadManager::completed_media_path(&self.downloads, &id) {
                            let _ = self.dispatch_event(UiEvent::OpenMediaFiles(vec![path]));
                            return None;
                        }
                        self.telemetry.record(
                            0,
                            "WARN",
                            "download",
                            format!("Completed media file for download {id} is no longer available on disk"),
                        );
                    }
                    _ => {}
                }
                self.sync_chrome_download_badge();
                self.refresh_downloads_view_if_active();
                self.dirty.mark_all();
                None
            }
            WorkerEvent::DownloadProgress {
                id,
                downloaded_bytes,
                total_bytes,
                speed_bps,
                etag,
                last_modified,
                segments,
            } => {
                self.download_mgr.on_progress(
                    &mut self.downloads,
                    &id,
                    downloaded_bytes,
                    total_bytes,
                    speed_bps,
                    etag,
                    last_modified,
                    segments,
                );
                self.sync_chrome_download_badge();
                self.refresh_downloads_view_if_active();
                self.dirty.mark_all();
                None
            }
            WorkerEvent::DownloadFinished { id, final_path, total_bytes, sha256 } => {
                self.download_mgr.on_finished(
                    &mut self.downloads,
                    &id,
                    final_path,
                    total_bytes,
                    sha256,
                );
                self.sync_chrome_download_badge();
                self.telemetry.record(
                    0,
                    "INFO",
                    "download",
                    format!("Completed download {id} ({total_bytes} bytes)"),
                );
                self.refresh_downloads_view_if_active();
                self.dirty.mark_all();
                None
            }
            WorkerEvent::DownloadFailed { id, error, canceled } => {
                self.download_mgr.on_failed(&mut self.downloads, &id, error.clone(), canceled);
                self.sync_chrome_download_badge();
                if !canceled {
                    self.telemetry.record(
                        0,
                        "ERROR",
                        "download",
                        format!("Download {id} failed: {error}"),
                    );
                }
                self.refresh_downloads_view_if_active();
                self.dirty.mark_all();
                None
            }
            WorkerEvent::SettingsUpdate {
                adblock,
                dl_max_active,
                dl_segments_per_file,
                dl_global_kbps,
                dl_segmentation_enabled,
                download_dir,
                theme_accent,
                color_mode,
                search_engine,
                show_bookmarks_bar,
                tab_sleep_sec,
                restore_tabs,
            } => {
                self.settings.adblock = adblock;
                self.settings.dl_max_active = dl_max_active.clamp(1, 16);
                self.settings.dl_segments_per_file = dl_segments_per_file.clamp(1, 16);
                self.settings.dl_global_kbps = dl_global_kbps;
                self.settings.dl_segmentation_enabled = dl_segmentation_enabled;
                self.settings.download_dir = download_dir;
                self.settings.theme_accent = theme_accent;
                self.settings.color_mode = color_mode;
                self.settings.search_engine = search_engine;
                self.settings.show_bookmarks_bar = show_bookmarks_bar;
                self.settings.tab_sleep_sec = tab_sleep_sec;
                self.settings.restore_tabs = restore_tabs;

                // Apply live across WebView2 adblock, chrome layout, DownloadQueue, and TokenBucket
                self.webview.shared.adblock_enabled.store(adblock, Ordering::Release);
                self.chrome.show_bookmarks_bar = show_bookmarks_bar;
                self.webview.set_chrome_height(self.chrome.total_height());
                self.downloads.config.max_active = self.settings.dl_max_active as usize;
                self.download_mgr.apply_speed_limit(self.settings.dl_global_kbps);

                // Persist immediately on Lane 1
                if let Ok(bytes) = serde_json::to_vec(&self.settings) {
                    self.persist.enqueue(StoreKind::Settings, bytes);
                }
                self.telemetry.record(
                    0,
                    "INFO",
                    "settings",
                    format!(
                        "Updated live: theme={}/{}, adblock={}, max_active={}, cap_kbps={}",
                        self.settings.color_mode,
                        self.settings.theme_accent,
                        self.settings.adblock,
                        self.settings.dl_max_active,
                        self.settings.dl_global_kbps,
                    ),
                );
                let active_url = self
                    .tabs
                    .tabs
                    .get(self.tabs.active)
                    .map(|t| t.url.clone())
                    .unwrap_or_default();
                if active_url == "browso://settings" {
                    let html = render_settings_html(&self.settings, true, &self.webview.shared.ipc_token);
                    self.webview.navigate_to_string(&html);
                } else if active_url == "browso://home" {
                    self.render_url_in_webview("browso://home");
                }
                self.dirty.mark_all();
                None
            }
            WorkerEvent::BookmarkAction { action, id, title, url } => {
                match action.as_str() {
                    "add" if !url.trim().is_empty() => {
                        let now = unix_secs_now();
                        let bm_id = format!("bm-{}-{now}", self.bookmarks.items.len() + 1);
                        self.bookmarks.items.push(Bookmark {
                            id: bm_id,
                            url: url.trim().to_string(),
                            title: if title.trim().is_empty() { url.trim().to_string() } else { title.trim().to_string() },
                            folder: "Bookmarks".to_string(),
                            updated_at: now,
                            deleted: false,
                        });
                    }
                    "delete" => {
                        for b in &mut self.bookmarks.items {
                            if b.id == id {
                                b.deleted = true;
                                b.updated_at = unix_secs_now();
                            }
                        }
                    }
                    _ => {}
                }
                if let Ok(bytes) = serde_json::to_vec(&self.bookmarks) {
                    self.persist.enqueue(StoreKind::Bookmarks, bytes);
                }
                self.render_url_in_webview("browso://bookmarks");
                None
            }
            WorkerEvent::HistoryClear => {
                self.history.visits.clear();
                if let Ok(bytes) = serde_json::to_vec(&self.history) {
                    self.persist.enqueue(StoreKind::History, bytes);
                }
                self.render_url_in_webview("browso://history");
                None
            }
            WorkerEvent::NoteAction { action, id, title, body } => {
                match action.as_str() {
                    "add" if !title.trim().is_empty() => {
                        let now = unix_secs_now();
                        self.notes.notes.push(NoteEntry {
                            id: format!("note-{}-{now}", self.notes.notes.len() + 1),
                            title: title.trim().to_string(),
                            body: body.trim().to_string(),
                            updated_at: now,
                        });
                    }
                    "delete" => {
                        self.notes.notes.retain(|n| n.id != id);
                    }
                    _ => {}
                }
                if let Ok(bytes) = serde_json::to_vec(&self.notes) {
                    self.persist.enqueue(StoreKind::Notes, bytes);
                }
                self.render_url_in_webview("browso://notes");
                None
            }
            WorkerEvent::PasswordAction { action, id, origin, username, password } => {
                match action.as_str() {
                    "add" => {
                        if let Err(err) = upsert_password(&mut self.passwords, &origin, &username, &password) {
                            self.telemetry.record(0, "WARN", "vault", err);
                        }
                    }
                    "delete" => {
                        let _ = delete_password(&mut self.passwords, &id);
                    }
                    _ => {}
                }
                if let Ok(bytes) = serde_json::to_vec(&self.passwords) {
                    self.persist.enqueue(StoreKind::Passwords, bytes);
                }
                self.render_url_in_webview("browso://passwords");
                None
            }
            WorkerEvent::ExtensionAction { action, id, path } => {
                match action.as_str() {
                    "install_cws" => {
                        match install_from_chrome_web_store(&mut self.extensions, &self.profile_dir, path.trim()) {
                            Ok(rec) => {
                                self.webview.load_browser_extension(std::path::Path::new(&rec.path));
                                self.telemetry.record(0, "INFO", "ext", format!("Installed CRX3 extension {} ({})", rec.name, rec.id));
                            }
                            Err(err) => self.telemetry.record(0, "WARN", "ext", err),
                        }
                    }
                    "install" => {
                        match install_unpacked_extension(&mut self.extensions, std::path::Path::new(path.trim())) {
                            Ok(rec) => {
                                self.webview.load_browser_extension(std::path::Path::new(&rec.path));
                                self.telemetry.record(0, "INFO", "ext", format!("Installed extension {}", rec.name));
                            }
                            Err(err) => self.telemetry.record(0, "WARN", "ext", err),
                        }
                    }
                    "toggle" => { let _ = toggle_extension(&mut self.extensions, &id); }
                    "remove" => { let _ = remove_extension(&mut self.extensions, &id); }
                    _ => {}
                }
                if let Ok(bytes) = serde_json::to_vec(&self.extensions) {
                    self.persist.enqueue(StoreKind::Extensions, bytes);
                }
                self.render_url_in_webview("browso://extensions");
                None
            }
            WorkerEvent::ImportBrowserData { browser } => {
                match import_bookmarks_from_browser(&browser) {
                    Ok(imported) => {
                        let count = imported.len();
                        self.bookmarks.items.extend(imported);
                        if let Ok(bytes) = serde_json::to_vec(&self.bookmarks) {
                            self.persist.enqueue(StoreKind::Bookmarks, bytes);
                        }
                        self.telemetry.record(0, "INFO", "import", format!("Imported {count} bookmarks from {browser}"));
                    }
                    Err(err) => {
                        self.telemetry.record(0, "WARN", "import", err);
                    }
                }
                self.render_url_in_webview("browso://bookmarks");
                None
            }
            WorkerEvent::TriggerOAuthLogin => {
                let pkce = generate_pkce_pair();
                match build_google_auth_url(DEFAULT_GOOGLE_CLIENT_ID, "http://127.0.0.1:43110/callback", &pkce) {
                    Ok(auth_url) => {
                        let _ = self.dispatch_event(UiEvent::Navigate(auth_url));
                    }
                    Err(err) => {
                        self.telemetry.record(0, "WARN", "oauth", err);
                    }
                }
                None
            }
            WorkerEvent::TriggerSync => {
                match sync_bookmarks_with_drive(self.oauth_session.as_ref(), &self.bookmarks.items, None) {
                    Ok(summary) => {
                        self.bookmarks.items = summary.merged_bookmarks;
                        if let Ok(bytes) = serde_json::to_vec(&self.bookmarks) {
                            self.persist.enqueue(StoreKind::Bookmarks, bytes);
                        }
                        self.telemetry.record(0, "INFO", "sync", summary.note);
                    }
                    Err(err) => {
                        self.telemetry.record(0, "WARN", "sync", err);
                    }
                }
                self.render_url_in_webview("browso://bookmarks");
                None
            }
            WorkerEvent::TriggerUpdateCheck => {
                match check_latest_release() {
                    Ok(Some(rel)) => {
                        return Some(DeferredUiAction::LaunchUpdater {
                            version: rel.version,
                            download_url: rel.download_url,
                            sha256: rel.sha256,
                        });
                    }
                    Ok(None) => self.telemetry.record(0, "INFO", "update", "Browso is up to date"),
                    Err(err) => self.telemetry.record(0, "WARN", "update", err),
                }
                None
            }
            WorkerEvent::TranslateRequest { text, target_lang, .. } => {
                match translate_text(&text, &target_lang) {
                    Ok(translated) => self.last_translation = Some(translated),
                    Err(err) => self.last_translation = Some(format!("Translation unavailable: {err}")),
                }
                self.render_url_in_webview("browso://translate");
                None
            }
            WorkerEvent::TranslateResult { result, .. } => {
                self.last_translation = Some(result.unwrap_or_else(|e| format!("Translation error: {e}")));
                self.render_url_in_webview("browso://translate");
                None
            }
            WorkerEvent::UpdateAvailable { version, download_url, sha256 } => {
                Some(DeferredUiAction::LaunchUpdater { version, download_url, sha256 })
            }
            _ => None,
        }
    }
}
