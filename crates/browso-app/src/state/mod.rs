pub mod commands;
pub mod events;
pub mod profiles;
pub mod tabs;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use browso_core::adblock::FilterEngine;
use browso_core::model::{
    resolve_address_input, Bookmark, BookmarksState, DownloadStatus, ExtensionsState,
    HistoryState, NoteEntry, NotesState, OAuthSession, PasswordsState, Settings, Visit,
    WindowPlace, HISTORY_MAX,
};
use browso_download::queue::DownloadQueue;
use browso_runtime::persist::{PersistHandle, StoreKind};
use browso_runtime::pool::{ComputePool, WorkerEvent};
use browso_runtime::telemetry::Telemetry;

use crate::engine::downloads::{render_downloads_html_with_settings, DownloadManager};
use crate::engine::webview::WebViewHost;
use crate::import::browser_import::import_bookmarks_from_browser;
use crate::integrations::ext::{
    install_from_chrome_web_store, install_unpacked_extension, remove_extension, toggle_extension,
};
use crate::integrations::google::{
    build_google_auth_url, generate_pkce_pair, DEFAULT_GOOGLE_CLIENT_ID,
};
use crate::integrations::sync::sync_bookmarks_with_drive;
use crate::integrations::translate::translate_text;
use crate::integrations::update::check_latest_release;
use crate::integrations::vault::{delete_password, upsert_password};
use crate::state::commands::{DeferredUiAction, PendingCommandQueue};
use crate::state::events::UiEvent;
use crate::state::tabs::{TabKind, TabManager};
use crate::ui::chrome::{ChromeHit, ChromeState, DEFAULT_BOOKMARKS_BAR};
use crate::ui::diagnostics::render_diagnostics_html;
use crate::ui::epub::{epub_theme_for_settings, render_epub_reader_html};
use crate::ui::favicon::FaviconCache;
use crate::ui::pages::{
    render_bookmarks_html, render_extensions_html, render_history_html, render_memory_html,
    render_notes_html, render_passwords_html, render_translate_html,
};
use crate::ui::player::EMBEDDED_PLAYER_HTML;
use crate::ui::scene::{
    hit_test_new_tab, is_native_new_tab_url, DirtyRects, NewTabHit, SPEED_DIAL_TILES,
};
use crate::ui::settings::render_settings_html;

fn unix_secs_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn friendly_internal_title(url: &str) -> Option<&'static str> {
    match url {
        "browso://home" | "about:blank" | "" => Some("New Tab"),
        "browso://epub" | "browso://reader" | "browso://books" => Some("EPUB Reader"),
        "browso://settings" => Some("Settings"),
        "browso://downloads" => Some("Downloads"),
        "browso://diagnostics" => Some("Diagnostics"),
        "browso://history" => Some("History"),
        "browso://bookmarks" => Some("Bookmarks"),
        "browso://notes" => Some("Notes"),
        "browso://passwords" => Some("Passwords"),
        "browso://extensions" => Some("Extensions"),
        "browso://memory" => Some("Memory"),
        "browso://translate" => Some("Translate"),
        "browso://player" => Some("Media Player"),
        _ => None,
    }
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
    pub favicons: FaviconCache,
    pub pool: Option<Arc<ComputePool>>,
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
        mut tabs: TabManager,
        adblock: FilterEngine,
        downloads: DownloadQueue,
        download_mgr: DownloadManager,
        persist: PersistHandle,
        telemetry: Telemetry,
        webview: WebViewHost,
    ) -> Self {
        let width = window.width;
        let height = window.height;
        let show_bookmarks_bar = settings.show_bookmarks_bar;
        for t in &mut tabs.tabs {
            if let Some(label) = friendly_internal_title(&t.url) {
                t.title = label.to_string();
            }
        }
        let initial_url = tabs
            .tabs
            .get(tabs.active)
            .map(|t| t.url.clone())
            .unwrap_or_else(|| "browso://home".to_string());
        let chrome = ChromeState {
            address_text: initial_url,
            width,
            height,
            show_bookmarks_bar,
            ..ChromeState::default()
        };
        if let Ok(mut shared_s) = webview.shared.settings.write() {
            *shared_s = settings.clone();
        }
        webview.set_chrome_height(chrome.total_height());
        let favicons = FaviconCache::new(&profile_dir);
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
            favicons,
            pool: None,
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

    pub fn set_compute_pool(&mut self, pool: Arc<ComputePool>) {
        self.pool = Some(pool);
        self.prefetch_default_favicons();
    }

    pub fn prefetch_default_favicons(&mut self) {
        let Some(pool) = self.pool.clone() else {
            return;
        };
        for tile in SPEED_DIAL_TILES {
            self.favicons.ensure_requested(tile.url, &pool);
        }
        for bm in DEFAULT_BOOKMARKS_BAR {
            self.favicons.ensure_requested(bm.url, &pool);
        }
        let tab_urls: Vec<String> = self.tabs.tabs.iter().map(|t| t.url.clone()).collect();
        for url in tab_urls {
            self.favicons.ensure_requested(&url, &pool);
        }
    }

    fn request_favicon(&mut self, url: &str) {
        if let Some(pool) = self.pool.clone() {
            self.favicons.ensure_requested(url, &pool);
        }
    }

    pub fn active_tab_id(&self) -> u64 {
        self.tabs
            .tabs
            .get(self.tabs.active)
            .map(|t| t.id)
            .unwrap_or(1)
    }

    pub fn active_tab_url(&self) -> &str {
        self.tabs
            .tabs
            .get(self.tabs.active)
            .map(|t| t.url.as_str())
            .unwrap_or("browso://home")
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
        self.active_tab_url() == "browso://downloads"
    }

    fn refresh_downloads_view_if_active(&self) {
        if self.is_downloads_tab_active() {
            let tab_id = self.active_tab_id();
            let html = render_downloads_html_with_settings(
                &self.downloads,
                &self.download_mgr.metrics,
                &self.settings,
                &self.webview.shared.ipc_token,
            );
            self.webview.navigate_tab_to_string(tab_id, &html);
        }
    }

    fn render_url_in_webview(&self, url: &str) {
        let tab_id = self.active_tab_id();
        if is_native_new_tab_url(url) {
            // 0 ms native double-buffered GDI+ New Tab scene — hide WebView2 controllers.
            self.webview.activate_tab(tab_id, true);
            return;
        }
        match url {
            "browso://epub" | "browso://reader" | "browso://books" => {
                let html = render_epub_reader_html(&self.settings);
                self.webview.navigate_tab_to_string(tab_id, &html);
            }
            "browso://diagnostics" => {
                let html = render_diagnostics_html(&self.telemetry);
                self.webview.navigate_tab_to_string(tab_id, &html);
            }
            "browso://downloads" => {
                let html = render_downloads_html_with_settings(
                    &self.downloads,
                    &self.download_mgr.metrics,
                    &self.settings,
                    &self.webview.shared.ipc_token,
                );
                self.webview.navigate_tab_to_string(tab_id, &html);
            }
            "browso://settings" => {
                let html = render_settings_html(&self.settings, false, &self.webview.shared.ipc_token);
                self.webview.navigate_tab_to_string(tab_id, &html);
            }
            "browso://history" => {
                let html = render_history_html(
                    &self.history.visits,
                    &self.settings,
                    &self.webview.shared.ipc_token,
                );
                self.webview.navigate_tab_to_string(tab_id, &html);
            }
            "browso://bookmarks" => {
                let html = render_bookmarks_html(
                    &self.bookmarks.items,
                    &self.settings,
                    &self.webview.shared.ipc_token,
                );
                self.webview.navigate_tab_to_string(tab_id, &html);
            }
            "browso://notes" => {
                let html = render_notes_html(
                    &self.notes.notes,
                    &self.settings,
                    &self.webview.shared.ipc_token,
                );
                self.webview.navigate_tab_to_string(tab_id, &html);
            }
            "browso://passwords" => {
                let html = render_passwords_html(
                    &self.passwords.entries,
                    &self.settings,
                    &self.webview.shared.ipc_token,
                );
                self.webview.navigate_tab_to_string(tab_id, &html);
            }
            "browso://extensions" => {
                let html = render_extensions_html(
                    &self.extensions.extensions,
                    &self.settings,
                    &self.webview.shared.ipc_token,
                );
                self.webview.navigate_tab_to_string(tab_id, &html);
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
                self.webview.navigate_tab_to_string(tab_id, &html);
            }
            "browso://translate" => {
                let html = render_translate_html(
                    self.last_translation.as_deref(),
                    &self.settings,
                    &self.webview.shared.ipc_token,
                );
                self.webview.navigate_tab_to_string(tab_id, &html);
            }
            "browso://player" => {
                self.webview.activate_tab(tab_id, false);
            }
            other => {
                self.webview.navigate_tab(tab_id, other);
            }
        }
    }

    fn set_active_tab_title_if_internal(&mut self, url: &str) {
        if let Some(title) = friendly_internal_title(url) {
            if let Some(t) = self.tabs.tabs.get_mut(self.tabs.active) {
                t.title = title.to_string();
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
                let url = self.active_tab_url().to_string();
                self.request_favicon(&url);
                self.render_url_in_webview(&url);
                None
            }
            UiEvent::RequestOpenMedia => Some(DeferredUiAction::OpenFilePicker),
            UiEvent::OpenMediaFiles(paths) => {
                let mut epub_paths = Vec::new();
                let mut media_paths = Vec::new();
                for p in paths {
                    let is_epub = p
                        .extension()
                        .and_then(|s| s.to_str())
                        .map(|ext| ext.eq_ignore_ascii_case("epub"))
                        .unwrap_or(false);
                    if is_epub {
                        epub_paths.push(p);
                    } else {
                        media_paths.push(p);
                    }
                }

                // If the user dropped/selected .epub files, open them in the embedded EPUB Reader.
                if !epub_paths.is_empty() {
                    let mut virtual_books = Vec::new();
                    {
                        let mut bridge = self
                            .webview
                            .shared
                            .media_bridge
                            .write()
                            .unwrap_or_else(|e| e.into_inner());
                        for ep in epub_paths {
                            let name = ep
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("book.epub")
                                .to_string();
                            let vurl = bridge.register_user_selected_file(ep);
                            virtual_books.push(serde_json::json!({ "name": name, "url": vurl }));
                        }
                    }
                    let tab_id = self.tabs.open_tab("browso://epub", TabKind::Normal);
                    self.set_active_tab_title_if_internal("browso://epub");
                    self.chrome.editing_address = false;
                    self.chrome.address_text = "browso://epub".to_string();
                    let json = serde_json::to_string(&virtual_books)
                        .unwrap_or_else(|_| "[]".into())
                        .replace('&', "\\u0026")
                        .replace('<', "\\u003c")
                        .replace('>', "\\u003e");
                    let boot_script = format!(
                        "<script>window.addEventListener('load',async()=>{{const items={json};const inp=document.querySelector('input[type=\"file\"]');if(!inp)return;const dt=new DataTransfer();for(const it of items){{try{{const res=await fetch(it.url);if(res.ok){{const blob=await res.blob();dt.items.add(new File([blob],it.name,{{type:'application/epub+zip'}}));}}}}catch(_){{}}}}if(dt.files.length){{inp.files=dt.files;inp.dispatchEvent(new Event('change',{{bubbles:true}}));}}}});</script></body>"
                    );
                    let html = render_epub_reader_html(&self.settings).replace("</body>", &boot_script);
                    self.webview.navigate_tab_to_string(tab_id, &html);
                    self.dirty.mark_all();
                }

                // Register standard audio/video files in the native Media Player.
                let mut playlist_items = Vec::new();
                if !media_paths.is_empty() {
                    let mut bridge = self
                        .webview
                        .shared
                        .media_bridge
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    for path in media_paths {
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
                    let tab_id = self.tabs.open_tab("browso://player", TabKind::Normal);
                    self.set_active_tab_title_if_internal("browso://player");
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
                    self.webview.navigate_tab_to_string(tab_id, &html);
                    self.dirty.mark_all();
                }
                None
            }
            UiEvent::OpenDownloads => {
                if !self.is_downloads_tab_active() {
                    self.tabs.open_tab("browso://downloads", TabKind::Normal);
                    self.set_active_tab_title_if_internal("browso://downloads");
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
                let already = self.active_tab_url() == "browso://settings";
                if !already {
                    self.tabs.open_tab("browso://settings", TabKind::Normal);
                    self.set_active_tab_title_if_internal("browso://settings");
                }
                self.chrome.editing_address = false;
                self.chrome.address_text = "browso://settings".to_string();
                self.render_url_in_webview("browso://settings");
                self.dirty.mark_all();
                None
            }
            UiEvent::OpenDiagnostics => {
                self.tabs.open_tab("browso://diagnostics", TabKind::Normal);
                self.set_active_tab_title_if_internal("browso://diagnostics");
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
                let active_url = self.active_tab_url().to_string();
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
                if let Ok(mut shared_s) = self.webview.shared.settings.write() {
                    *shared_s = self.settings.clone();
                }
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
                let cur = self.active_tab_url().to_string();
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
            UiEvent::SubmitAddressText(text) => {
                self.chrome.editing_address = false;
                self.chrome.address_text = text;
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
                self.set_active_tab_title_if_internal(&url);
                self.chrome.address_text = url.clone();
                self.request_favicon(&url);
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
                self.set_active_tab_title_if_internal("browso://home");
                self.chrome.editing_address = false;
                self.chrome.address_text = "browso://home".to_string();
                self.render_url_in_webview("browso://home");
                self.dirty.mark_all();
                None
            }
            UiEvent::SelectTab(idx) => {
                if idx < self.tabs.tabs.len() {
                    self.tabs.active = idx;
                    let tab_id = self.tabs.tabs[idx].id;
                    let url = self.tabs.tabs[idx].url.clone();
                    self.chrome.editing_address = false;
                    self.chrome.address_text = url.clone();
                    // True multi-tab switch: swap ICoreWebView2Controller visibility without reloading.
                    self.webview.activate_tab(tab_id, is_native_new_tab_url(&url));
                    self.dirty.mark_all();
                }
                None
            }
            UiEvent::CloseTab(idx) => {
                if self.tabs.tabs.len() > 1 && idx < self.tabs.tabs.len() {
                    let closed_id = self.tabs.tabs[idx].id;
                    self.tabs.tabs.remove(idx);
                    self.webview.close_tab(closed_id);
                    if self.tabs.active >= self.tabs.tabs.len() {
                        self.tabs.active = self.tabs.tabs.len() - 1;
                    }
                    let next_id = self.tabs.tabs[self.tabs.active].id;
                    let url = self.tabs.tabs[self.tabs.active].url.clone();
                    self.chrome.editing_address = false;
                    self.chrome.address_text = url.clone();
                    self.webview.activate_tab(next_id, is_native_new_tab_url(&url));
                    self.dirty.mark_all();
                }
                None
            }
            UiEvent::DuplicateTab(idx) => {
                if let Some((url, kind)) = self.tabs.tabs.get(idx).map(|t| (t.url.clone(), t.kind)) {
                    self.tabs.open_tab(&url, kind);
                    self.set_active_tab_title_if_internal(&url);
                    self.chrome.editing_address = false;
                    self.chrome.address_text = url.clone();
                    self.request_favicon(&url);
                    self.render_url_in_webview(&url);
                    self.dirty.mark_all();
                }
                None
            }
            UiEvent::CloseOtherTabs(idx) => {
                if idx < self.tabs.tabs.len() && self.tabs.tabs.len() > 1 {
                    let keep_id = self.tabs.tabs[idx].id;
                    let keep_url = self.tabs.tabs[idx].url.clone();
                    let to_close: Vec<u64> = self
                        .tabs
                        .tabs
                        .iter()
                        .filter(|t| t.id != keep_id)
                        .map(|t| t.id)
                        .collect();
                    for id in to_close {
                        self.webview.close_tab(id);
                    }
                    self.tabs.tabs.retain(|t| t.id == keep_id);
                    self.tabs.active = 0;
                    self.chrome.editing_address = false;
                    self.chrome.address_text = keep_url.clone();
                    self.webview.activate_tab(keep_id, is_native_new_tab_url(&keep_url));
                    self.dirty.mark_all();
                }
                None
            }
            UiEvent::MouseMove(x, y) => {
                let mut changed = false;
                let new_tab_hover = if y < self.chrome.total_height() {
                    match self.chrome.hit_test(&self.tabs.tabs, x, y) {
                        ChromeHit::Tab(i) | ChromeHit::CloseTab(i) => Some(i),
                        _ => None,
                    }
                } else {
                    None
                };
                if self.chrome.hovered_tab != new_tab_hover {
                    self.chrome.hovered_tab = new_tab_hover;
                    changed = true;
                }
                let new_tile_hover = if is_native_new_tab_url(self.active_tab_url()) {
                    match hit_test_new_tab(
                        self.chrome.width,
                        self.chrome.height,
                        self.chrome.total_height(),
                        x,
                        y,
                    ) {
                        NewTabHit::Tile(i) => Some(i),
                        _ => None,
                    }
                } else {
                    None
                };
                if self.chrome.hovered_tile != new_tile_hover {
                    self.chrome.hovered_tile = new_tile_hover;
                    changed = true;
                }
                if changed {
                    self.dirty.mark_all();
                }
                None
            }
            UiEvent::Resize(w, h) => {
                self.window.width = w;
                self.window.height = h;
                self.chrome.width = w;
                self.chrome.height = h;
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
            WorkerEvent::TabTitleUpdated { tab_id, title } => {
                if let Some(tab) = self.tabs.tabs.iter_mut().find(|t| t.id == tab_id) {
                    if !title.trim().is_empty() {
                        tab.title = title;
                        self.dirty.mark_all();
                    }
                }
                None
            }
            WorkerEvent::TabUrlUpdated { tab_id, url } => {
                if let Some(idx) = self.tabs.tabs.iter().position(|t| t.id == tab_id) {
                    self.tabs.tabs[idx].url = url.clone();
                    if idx == self.tabs.active && !self.chrome.editing_address {
                        self.chrome.address_text = url.clone();
                    }
                    self.request_favicon(&url);
                    self.dirty.mark_all();
                }
                None
            }
            WorkerEvent::FaviconLoaded { host, bytes } => {
                self.favicons.insert_bytes(host, bytes);
                self.dirty.mark_all();
                None
            }
            WorkerEvent::OpenTabRequested { url } => {
                self.tabs.open_tab(&url, TabKind::Normal);
                self.set_active_tab_title_if_internal(&url);
                self.chrome.editing_address = false;
                self.chrome.address_text = url.clone();
                self.request_favicon(&url);
                self.render_url_in_webview(&url);
                self.dirty.mark_all();
                None
            }
            WorkerEvent::NavigateRequested { input } => {
                let resolved = resolve_address_input(&input, &self.settings.search_engine);
                self.dispatch_event(UiEvent::Navigate(resolved))
            }
            WorkerEvent::OpenInternalPage(page) => {
                let target = if page.starts_with("browso://") {
                    page
                } else {
                    format!("browso://{page}")
                };
                self.dispatch_event(UiEvent::Navigate(target))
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

                // Apply live across WebView2 adblock, shared settings, chrome layout, and DownloadQueue
                self.webview.shared.adblock_enabled.store(adblock, Ordering::Release);
                if let Ok(mut shared_s) = self.webview.shared.settings.write() {
                    *shared_s = self.settings.clone();
                }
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
                let active_url = self.active_tab_url().to_string();
                if active_url == "browso://epub"
                    || active_url == "browso://reader"
                    || active_url == "browso://books"
                {
                    let epub_theme = epub_theme_for_settings(&self.settings);
                    self.webview.execute_script(&format!(
                        "document.documentElement.setAttribute('data-theme','{epub_theme}');"
                    ));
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
                            title: if title.trim().is_empty() {
                                url.trim().to_string()
                            } else {
                                title.trim().to_string()
                            },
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
                        if let Err(err) =
                            upsert_password(&mut self.passwords, &origin, &username, &password)
                        {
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
                        match install_from_chrome_web_store(
                            &mut self.extensions,
                            &self.profile_dir,
                            path.trim(),
                        ) {
                            Ok(rec) => {
                                self.webview
                                    .load_browser_extension(std::path::Path::new(&rec.path));
                                self.telemetry.record(
                                    0,
                                    "INFO",
                                    "ext",
                                    format!("Installed CRX3 extension {} ({})", rec.name, rec.id),
                                );
                            }
                            Err(err) => self.telemetry.record(0, "WARN", "ext", err),
                        }
                    }
                    "install" => {
                        match install_unpacked_extension(
                            &mut self.extensions,
                            std::path::Path::new(path.trim()),
                        ) {
                            Ok(rec) => {
                                self.webview
                                    .load_browser_extension(std::path::Path::new(&rec.path));
                                self.telemetry.record(
                                    0,
                                    "INFO",
                                    "ext",
                                    format!("Installed extension {}", rec.name),
                                );
                            }
                            Err(err) => self.telemetry.record(0, "WARN", "ext", err),
                        }
                    }
                    "toggle" => {
                        let _ = toggle_extension(&mut self.extensions, &id);
                    }
                    "remove" => {
                        let _ = remove_extension(&mut self.extensions, &id);
                    }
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
                        self.telemetry.record(
                            0,
                            "INFO",
                            "import",
                            format!("Imported {count} bookmarks from {browser}"),
                        );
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
                match build_google_auth_url(
                    DEFAULT_GOOGLE_CLIENT_ID,
                    "http://127.0.0.1:43110/callback",
                    &pkce,
                ) {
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
                match sync_bookmarks_with_drive(
                    self.oauth_session.as_ref(),
                    &self.bookmarks.items,
                    None,
                ) {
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
                    Ok(None) => self
                        .telemetry
                        .record(0, "INFO", "update", "Browso is up to date"),
                    Err(err) => self.telemetry.record(0, "WARN", "update", err),
                }
                None
            }
            WorkerEvent::TranslateRequest { text, target_lang, .. } => {
                match translate_text(&text, &target_lang) {
                    Ok(translated) => self.last_translation = Some(translated),
                    Err(err) => {
                        self.last_translation = Some(format!("Translation unavailable: {err}"))
                    }
                }
                self.render_url_in_webview("browso://translate");
                None
            }
            WorkerEvent::TranslateResult { result, .. } => {
                self.last_translation =
                    Some(result.unwrap_or_else(|e| format!("Translation error: {e}")));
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

#[cfg(test)]
mod tests {
    use super::*;
    use browso_runtime::persist::PersistWorker;
    use browso_runtime::pool::{CoalescedWakeup, ComputePool, FnWakeup};
    use std::time::Duration;

    fn make_test_state() -> (AppState, PersistWorker) {
        let dir = std::env::temp_dir().join(format!(
            "browso_state_test_{}_{}",
            std::process::id(),
            unix_secs_now()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let (tx, _rx) = ComputePool::create_channel();
        let wakeup = CoalescedWakeup::new(Arc::new(FnWakeup(|| {})));
        let telemetry = Telemetry::new();
        let shared = crate::engine::webview::WebViewShared::new("nonce", true, telemetry.clone(), tx.clone(), wakeup.clone());
        let persist = PersistWorker::start(dir.clone());
        let mut tabs = TabManager::new();
        tabs.open_tab("browso://home", TabKind::Normal);
        let st = AppState::new(
            dir,
            WindowPlace::default(),
            Settings::default(),
            tabs,
            FilterEngine::new(),
            DownloadQueue::new(),
            DownloadManager::new(tx, wakeup),
            persist.handle(),
            telemetry,
            WebViewHost::new(shared),
        );
        (st, persist)
    }

    #[test]
    fn multi_tab_pool_and_epub_reader_and_live_themes_work() {
        let (mut st, persist) = make_test_state();

        // Tab 1 starts on native New Tab -> 0 WebView2 controllers spawned yet
        let _ = st.dispatch_event(UiEvent::StartupComplete);
        assert_eq!(st.tabs.tabs[0].title, "New Tab");
        assert_eq!(st.webview.controller_count(), 0);

        // Navigate Tab 1 to example.com -> spawns controller 1
        let _ = st.dispatch_event(UiEvent::Navigate("https://example.com".into()));
        assert_eq!(st.webview.controller_count(), 1);

        // Open Tab 2 and navigate to EPUB Reader -> spawns controller 2
        let _ = st.dispatch_event(UiEvent::NewTab);
        let _ = st.dispatch_event(UiEvent::Navigate("browso://epub".into()));
        assert_eq!(st.tabs.tabs.len(), 2);
        assert_eq!(st.tabs.tabs[1].title, "EPUB Reader");
        assert_eq!(st.webview.controller_count(), 2);

        // Switching back to Tab 1 preserves both controllers
        let _ = st.dispatch_event(UiEvent::SelectTab(0));
        assert_eq!(st.tabs.active, 0);
        assert_eq!(st.webview.controller_count(), 2);

        // Closing Tab 2 disposes its controller cleanly
        let _ = st.dispatch_event(UiEvent::CloseTab(1));
        assert_eq!(st.tabs.tabs.len(), 1);
        assert_eq!(st.webview.controller_count(), 1);

        // Live 5-theme update updates settings & shared WebView2 settings immediately
        let _ = st.handle_worker_event(WorkerEvent::SettingsUpdate {
            adblock: true,
            dl_max_active: 4,
            dl_segments_per_file: 4,
            dl_global_kbps: 0,
            dl_segmentation_enabled: true,
            download_dir: String::new(),
            theme_accent: "emerald".into(),
            color_mode: "nordic".into(),
            search_engine: "google".into(),
            show_bookmarks_bar: true,
            tab_sleep_sec: 1800,
            restore_tabs: true,
        });
        assert_eq!(st.settings.color_mode, "nordic");
        assert_eq!(
            st.webview.shared.settings.read().unwrap().color_mode,
            "nordic"
        );

        let dir = st.profile_dir.clone();
        drop(st);
        persist.flush_and_shutdown(Duration::from_millis(500));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
