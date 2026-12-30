//! WebView2 COM controller lifecycle, post-paint pre-warming, adblock interception,
//! `WebResourceRequested` wiring for `media.browso.local`, `DownloadStarting` handoff
//! to the native `WinHttpClient` + `RangeEngine` downloader, and internal `WebMessageReceived`
//! commands for `browso://downloads`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use browso_core::adblock::FilterEngine;
use browso_runtime::pool::{CoalescedWakeup, WorkerEvent};
use browso_runtime::telemetry::Telemetry;
use crossbeam_channel::Sender;

use crate::engine::media_bridge::MediaBridge;
use crate::engine::prewarm::PrewarmState;
use crate::ui::chrome::CHROME_HEIGHT;

/// Shared state accessed safely from WebView2 COM callbacks on Lane 0.
#[derive(Clone)]
pub struct WebViewShared {
    pub ipc_token: String,
    pub media_bridge: Arc<RwLock<MediaBridge>>,
    pub adblock: Arc<RwLock<FilterEngine>>,
    pub adblock_enabled: Arc<AtomicBool>,
    pub telemetry: Telemetry,
    pub worker_tx: Sender<WorkerEvent>,
    pub wakeup: CoalescedWakeup,
}

impl WebViewShared {
    pub fn new(
        nonce: impl Into<String>,
        adblock_enabled: bool,
        telemetry: Telemetry,
        worker_tx: Sender<WorkerEvent>,
        wakeup: CoalescedWakeup,
    ) -> Self {
        let nonce_str = nonce.into();
        Self {
            ipc_token: nonce_str.clone(),
            media_bridge: Arc::new(RwLock::new(MediaBridge::new(nonce_str))),
            adblock: Arc::new(RwLock::new(FilterEngine::new())),
            adblock_enabled: Arc::new(AtomicBool::new(adblock_enabled)),
            telemetry,
            worker_tx,
            wakeup,
        }
    }
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Instant;

    use webview2_com::Microsoft::Web::WebView2::Win32::{
        CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
        ICoreWebView2Environment, ICoreWebView2Profile7, ICoreWebView2WebResourceRequestedEventArgs,
        ICoreWebView2_13, ICoreWebView2_4, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
    };
    use webview2_com::{
        CreateCoreWebView2ControllerCompletedHandler,
        CreateCoreWebView2EnvironmentCompletedHandler, DownloadStartingEventHandler,
        WebMessageReceivedEventHandler, WebResourceRequestedEventHandler,
    };
    use windows::core::{Interface, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::SHCreateMemStream;

    /// Converts a COM-allocated `PWSTR` to a Rust `String` and frees it with `CoTaskMemFree`.
    unsafe fn pwstr_to_string_and_free(raw: PWSTR) -> Option<String> {
        if raw.is_null() {
            return None;
        }
        let res = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void));
        res
    }

    use crate::engine::download_hook::should_intercept_webview_download;

    #[derive(Default)]
    struct ComHandles {
        env: Option<ICoreWebView2Environment>,
        controller: Option<ICoreWebView2Controller>,
        webview: Option<ICoreWebView2>,
        pending_url: Option<String>,
        pending_html: Option<String>,
        pending_extensions: Vec<String>,
        last_bounds: (i32, i32),
        chrome_top: i32,
    }

    pub struct WebViewHost {
        pub prewarm: PrewarmState,
        pub shared: WebViewShared,
        handles: Rc<RefCell<ComHandles>>,
    }

    impl WebViewHost {
        pub fn new(shared: WebViewShared) -> Self {
            Self {
                prewarm: PrewarmState::default(),
                shared,
                handles: Rc::new(RefCell::new(ComHandles::default())),
            }
        }

        pub fn begin_prewarm(&mut self, profile_dir: &Path) {
            self.prewarm.mark_started(profile_dir);
        }

        /// Asynchronously creates `ICoreWebView2Environment` + `ICoreWebView2Controller`
        /// attached to `hwnd` and wires:
        /// 1. `WebResourceRequested` (`media.browso.local` 206 streaming + EasyList adblock)
        /// 2. `DownloadStarting` (cancels Chromium shelf and hands off HTTP/HTTPS downloads to `WinHttpClient` + `RangeEngine`)
        /// 3. `WebMessageReceived` (internal `browso://downloads` UI commands)
        pub fn attach_to_hwnd(&mut self, hwnd: HWND, profile_dir: &Path, width: i32, height: i32) {
            self.prewarm.mark_started(profile_dir);
            let user_data = profile_dir.join("WebView2");
            let _ = std::fs::create_dir_all(&user_data);
            {
                let mut h = self.handles.borrow_mut();
                h.last_bounds = (width, height);
                if h.chrome_top <= 0 {
                    h.chrome_top = CHROME_HEIGHT;
                }
            }

            let handles_env = Rc::clone(&self.handles);
            let shared_env = self.shared.clone();
            let started = Instant::now();
            let user_data_h = HSTRING::from(user_data.to_string_lossy().as_ref());

            let env_handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
                move |hr, env_opt| {
                    hr?;
                    let Some(env) = env_opt else { return Ok(()); };
                    shared_env
                        .telemetry
                        .set_webview2_env_ready_ms(started.elapsed().as_millis() as u64);
                    handles_env.borrow_mut().env = Some(env.clone());

                    let handles_ctrl = Rc::clone(&handles_env);
                    let shared_ctrl = shared_env.clone();
                    let env_for_req = env.clone();

                    let ctrl_handler = CreateCoreWebView2ControllerCompletedHandler::create(
                        Box::new(move |hr_ctrl, ctrl_opt| {
                            hr_ctrl?;
                            let Some(controller) = ctrl_opt else { return Ok(()); };
                            let webview = unsafe { controller.CoreWebView2()? };

                            // 1. Register WebResourceRequested filter for all URLs (adblock + media bridge)
                            let filter_all = HSTRING::from("*");
                            unsafe {
                                let _ = webview.AddWebResourceRequestedFilter(
                                    PCWSTR(filter_all.as_ptr()),
                                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                                );
                            }

                            let shared_req = shared_ctrl.clone();
                            let env_req = env_for_req.clone();
                            let mut token = 0i64;
                            let req_handler = WebResourceRequestedEventHandler::create(Box::new(
                                move |_sender, args_opt| {
                                    if let Some(args) = args_opt {
                                        handle_web_resource_requested(&env_req, &shared_req, &args);
                                    }
                                    Ok(())
                                },
                            ));
                            unsafe {
                                let _ = webview.add_WebResourceRequested(&req_handler, &mut token);
                            }

                            // 2. Wire DownloadStarting -> native WinHttpClient + RangeEngine handoff
                            if let Ok(wv4) = webview.cast::<ICoreWebView2_4>() {
                                let shared_dl = shared_ctrl.clone();
                                let mut dl_token = 0i64;
                                let dl_handler = DownloadStartingEventHandler::create(Box::new(
                                    move |_sender, args_opt| {
                                        let Some(args) = args_opt else { return Ok(()); };
                                        let Ok(op) = (unsafe { args.DownloadOperation() }) else {
                                            return Ok(());
                                        };
                                        let mut uri_raw = PWSTR::null();
                                        if unsafe { op.Uri(&mut uri_raw) }.is_err() {
                                            return Ok(());
                                        }
                                        let Some(url) = (unsafe { pwstr_to_string_and_free(uri_raw) }) else {
                                            return Ok(());
                                        };
                                        if !should_intercept_webview_download(&url, true) {
                                            return Ok(());
                                        }

                                        let mut path_raw = PWSTR::null();
                                        let suggested_filename = if unsafe { args.ResultFilePath(&mut path_raw) }.is_ok() {
                                            unsafe { pwstr_to_string_and_free(path_raw) }.and_then(|p| {
                                                Path::new(&p)
                                                    .file_name()
                                                    .and_then(|n| n.to_str())
                                                    .map(|s| s.to_string())
                                            })
                                        } else {
                                            None
                                        };

                                        // Cancel Chromium's default download shelf and route to RangeEngine
                                        unsafe {
                                            let _ = args.SetCancel(true);
                                            let _ = args.SetHandled(true);
                                        }
                                        let _ = shared_dl.worker_tx.send(
                                            WorkerEvent::DownloadRequested {
                                                url,
                                                suggested_filename,
                                                private: false,
                                            },
                                        );
                                        shared_dl.wakeup.signal();
                                        Ok(())
                                    },
                                ));
                                unsafe {
                                    let _ = wv4.add_DownloadStarting(&dl_handler, &mut dl_token);
                                }
                            }

                            // 3. Wire WebMessageReceived for internal browso://downloads UI controls
                            {
                                let shared_msg = shared_ctrl.clone();
                                let mut msg_token = 0i64;
                                let msg_handler = WebMessageReceivedEventHandler::create(Box::new(
                                    move |sender_opt, args_opt| {
                                        let Some(args) = args_opt else { return Ok(()); };
                                        // Only accept privileged download commands from NavigateToString (about:blank)
                                        let source = sender_opt
                                            .and_then(|s| {
                                                let mut src_raw = PWSTR::null();
                                                unsafe { s.Source(&mut src_raw).ok()? };
                                                unsafe { pwstr_to_string_and_free(src_raw) }
                                            })
                                            .unwrap_or_default();
                                        if source != "about:blank" && !source.starts_with("browso://") {
                                            return Ok(());
                                        }

                                        let mut raw_msg = PWSTR::null();
                                        if unsafe { args.TryGetWebMessageAsString(&mut raw_msg) }.is_err() {
                                            return Ok(());
                                        }
                                        let Some(json_str) = (unsafe { pwstr_to_string_and_free(raw_msg) }) else {
                                            return Ok(());
                                        };
                                        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&json_str) {
                                            // Require per-session secret IPC token embedded only in Browso's internal HTML
                                            if val.get("token").and_then(|v| v.as_str()) != Some(shared_msg.ipc_token.as_str()) {
                                                return Ok(());
                                            }
                                            match val.get("cmd").and_then(|v| v.as_str()) {
                                                Some("start_download") => {
                                                    if let Some(url) = val.get("url").and_then(|v| v.as_str()) {
                                                        let _ = shared_msg.worker_tx.send(
                                                            WorkerEvent::DownloadRequested {
                                                                url: url.to_string(),
                                                                suggested_filename: None,
                                                                private: false,
                                                            },
                                                        );
                                                        shared_msg.wakeup.signal();
                                                    }
                                                }
                                                Some("download_control") => {
                                                    if let (Some(action), Some(id)) = (
                                                        val.get("action").and_then(|v| v.as_str()),
                                                        val.get("id").and_then(|v| v.as_str()),
                                                    ) {
                                                        let _ = shared_msg.worker_tx.send(
                                                            WorkerEvent::DownloadControl {
                                                                action: action.to_string(),
                                                                id: id.to_string(),
                                                            },
                                                        );
                                                        shared_msg.wakeup.signal();
                                                    }
                                                }
                                                Some("navigate") => {
                                                    if let Some(input) = val.get("input").and_then(|v| v.as_str()) {
                                                        let _ = shared_msg.worker_tx.send(
                                                            WorkerEvent::NavigateRequested {
                                                                input: input.to_string(),
                                                            },
                                                        );
                                                        shared_msg.wakeup.signal();
                                                    }
                                                }
                                                Some("bookmark_action") => {
                                                    let action = val.get("action").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let url = val.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let _ = shared_msg.worker_tx.send(WorkerEvent::BookmarkAction { action, id, title, url });
                                                    shared_msg.wakeup.signal();
                                                }
                                                Some("history_clear") => {
                                                    let _ = shared_msg.worker_tx.send(WorkerEvent::HistoryClear);
                                                    shared_msg.wakeup.signal();
                                                }
                                                Some("note_action") => {
                                                    let action = val.get("action").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let body = val.get("body").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let _ = shared_msg.worker_tx.send(WorkerEvent::NoteAction { action, id, title, body });
                                                    shared_msg.wakeup.signal();
                                                }
                                                Some("password_action") => {
                                                    let action = val.get("action").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let origin = val.get("origin").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let username = val.get("username").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let password = val.get("password").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let _ = shared_msg.worker_tx.send(WorkerEvent::PasswordAction { action, id, origin, username, password });
                                                    shared_msg.wakeup.signal();
                                                }
                                                Some("extension_action") => {
                                                    let action = val.get("action").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let path = val.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let _ = shared_msg.worker_tx.send(WorkerEvent::ExtensionAction { action, id, path });
                                                    shared_msg.wakeup.signal();
                                                }
                                                Some("trigger_sync") => {
                                                    let _ = shared_msg.worker_tx.send(WorkerEvent::TriggerSync);
                                                    shared_msg.wakeup.signal();
                                                }
                                                Some("trigger_oauth") => {
                                                    let _ = shared_msg.worker_tx.send(WorkerEvent::TriggerOAuthLogin);
                                                    shared_msg.wakeup.signal();
                                                }
                                                Some("trigger_update_check") => {
                                                    let _ = shared_msg.worker_tx.send(WorkerEvent::TriggerUpdateCheck);
                                                    shared_msg.wakeup.signal();
                                                }
                                                Some("translate") => {
                                                    let text = val.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                                    let target_lang = val.get("target_lang").and_then(|v| v.as_str()).unwrap_or("en").to_string();
                                                    let _ = shared_msg.worker_tx.send(WorkerEvent::TranslateRequest { req_id: 1, text, target_lang });
                                                    shared_msg.wakeup.signal();
                                                }
                                                Some("import_browser") => {
                                                    let browser = val.get("browser").and_then(|v| v.as_str()).unwrap_or("chrome").to_string();
                                                    let _ = shared_msg.worker_tx.send(WorkerEvent::ImportBrowserData { browser });
                                                    shared_msg.wakeup.signal();
                                                }
                                                Some("save_settings") => {
                                                    let adblock = val.get("adblock").and_then(|v| v.as_bool()).unwrap_or(true);
                                                    let dl_max_active = val
                                                        .get("dl_max_active")
                                                        .and_then(|v| v.as_u64())
                                                        .unwrap_or(4)
                                                        .clamp(1, 16) as u32;
                                                    let dl_segments_per_file = val
                                                        .get("dl_segments_per_file")
                                                        .and_then(|v| v.as_u64())
                                                        .unwrap_or(8)
                                                        .clamp(1, 16) as u32;
                                                    let dl_global_kbps = val
                                                        .get("dl_global_kbps")
                                                        .and_then(|v| v.as_u64())
                                                        .unwrap_or(0)
                                                        .min(1_000_000);
                                                    let dl_segmentation_enabled = val
                                                        .get("dl_segmentation_enabled")
                                                        .and_then(|v| v.as_bool())
                                                        .unwrap_or(true);
                                                    let download_dir = val
                                                        .get("download_dir")
                                                        .and_then(|v| v.as_str())
                                                        .unwrap_or("")
                                                        .trim()
                                                        .to_string();
                                                    let theme_accent = val
                                                        .get("theme_accent")
                                                        .and_then(|v| v.as_str())
                                                        .unwrap_or("ocean")
                                                        .to_string();
                                                    let color_mode = val
                                                        .get("color_mode")
                                                        .and_then(|v| v.as_str())
                                                        .unwrap_or("dark")
                                                        .to_string();
                                                    let search_engine = val
                                                        .get("search_engine")
                                                        .and_then(|v| v.as_str())
                                                        .unwrap_or("google")
                                                        .to_string();
                                                    let show_bookmarks_bar = val
                                                        .get("show_bookmarks_bar")
                                                        .and_then(|v| v.as_bool())
                                                        .unwrap_or(true);
                                                    let tab_sleep_sec = val
                                                        .get("tab_sleep_sec")
                                                        .and_then(|v| v.as_u64())
                                                        .unwrap_or(300)
                                                        .min(86_400) as u32;
                                                    let restore_tabs = val
                                                        .get("restore_tabs")
                                                        .and_then(|v| v.as_bool())
                                                        .unwrap_or(true);
                                                    let _ = shared_msg.worker_tx.send(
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
                                                        },
                                                    );
                                                    shared_msg.wakeup.signal();
                                                }
                                                _ => {}
                                            }
                                        }
                                        Ok(())
                                    },
                                ));
                                unsafe {
                                    let _ = webview.add_WebMessageReceived(&msg_handler, &mut msg_token);
                                }
                            }

                            // Apply initial bounds below the native GDI+ chrome bar
                            let (w, h, top) = {
                                let hb = handles_ctrl.borrow();
                                (hb.last_bounds.0, hb.last_bounds.1, hb.chrome_top.max(CHROME_HEIGHT))
                            };
                            apply_bounds(&controller, w, h, top);
                            unsafe {
                                let _ = controller.SetIsVisible(true);
                            }

                            let (pending_url, pending_html, pending_exts) = {
                                let mut h_mut = handles_ctrl.borrow_mut();
                                h_mut.controller = Some(controller);
                                h_mut.webview = Some(webview.clone());
                                (
                                    h_mut.pending_url.take(),
                                    h_mut.pending_html.take(),
                                    std::mem::take(&mut h_mut.pending_extensions),
                                )
                            };
                            for ext_dir in pending_exts {
                                add_extension_to_webview(&webview, &ext_dir);
                            }

                            if let Some(html) = pending_html {
                                let h_str = HSTRING::from(html);
                                unsafe {
                                    let _ = webview.NavigateToString(PCWSTR(h_str.as_ptr()));
                                }
                            } else if let Some(url) = pending_url {
                                let u_str = HSTRING::from(url);
                                unsafe {
                                    let _ = webview.Navigate(PCWSTR(u_str.as_ptr()));
                                }
                            }
                            Ok(())
                        }),
                    );

                    unsafe {
                        let _ = env.CreateCoreWebView2Controller(hwnd, &ctrl_handler);
                    }
                    Ok(())
                },
            ));

            unsafe {
                let _ = CreateCoreWebView2EnvironmentWithOptions(
                    PCWSTR::null(),
                    PCWSTR(user_data_h.as_ptr()),
                    None,
                    &env_handler,
                );
            }
        }

        pub fn set_chrome_height(&self, chrome_top: i32) {
            let mut h = self.handles.borrow_mut();
            h.chrome_top = chrome_top.max(CHROME_HEIGHT);
            let (w, ht) = h.last_bounds;
            if let Some(ctrl) = &h.controller {
                apply_bounds(ctrl, w, ht, h.chrome_top);
            }
        }

        pub fn resize(&self, width: i32, height: i32) {
            let mut h = self.handles.borrow_mut();
            h.last_bounds = (width, height);
            let top = h.chrome_top.max(CHROME_HEIGHT);
            if let Some(ctrl) = &h.controller {
                apply_bounds(ctrl, width, height, top);
            }
        }

        pub fn go_back(&self) {
            if let Some(wv) = &self.handles.borrow().webview {
                unsafe { let _ = wv.GoBack(); }
            }
        }

        pub fn go_forward(&self) {
            if let Some(wv) = &self.handles.borrow().webview {
                unsafe { let _ = wv.GoForward(); }
            }
        }

        pub fn reload(&self) {
            if let Some(wv) = &self.handles.borrow().webview {
                unsafe { let _ = wv.Reload(); }
            }
        }

        pub fn navigate(&self, url: &str) {
            let mut h = self.handles.borrow_mut();
            if let Some(wv) = &h.webview {
                let wide = HSTRING::from(url);
                unsafe {
                    let _ = wv.Navigate(PCWSTR(wide.as_ptr()));
                }
            } else {
                h.pending_html = None;
                h.pending_url = Some(url.to_string());
            }
        }

        pub fn navigate_to_string(&self, html: &str) {
            let mut h = self.handles.borrow_mut();
            if let Some(wv) = &h.webview {
                let wide = HSTRING::from(html);
                unsafe {
                    let _ = wv.NavigateToString(PCWSTR(wide.as_ptr()));
                }
            } else {
                h.pending_url = None;
                h.pending_html = Some(html.to_string());
            }
        }

        pub fn execute_script(&self, js: &str) {
            let h = self.handles.borrow();
            if let Some(wv) = &h.webview {
                let wide = HSTRING::from(js);
                unsafe {
                    let _ = wv.ExecuteScript(PCWSTR(wide.as_ptr()), None);
                }
            }
        }

        /// Loads an unpacked Chromium extension folder into the active WebView2 profile
        /// via `ICoreWebView2_13::Profile()` -> `ICoreWebView2Profile7::AddBrowserExtension`.
        pub fn load_browser_extension(&self, folder_path: &Path) {
            let path_str = folder_path.to_string_lossy().to_string();
            let mut h = self.handles.borrow_mut();
            if let Some(wv) = &h.webview {
                add_extension_to_webview(wv, &path_str);
            } else {
                h.pending_extensions.push(path_str);
            }
        }
    }

    fn add_extension_to_webview(webview: &ICoreWebView2, folder_path: &str) {
        if let Ok(wv13) = webview.cast::<ICoreWebView2_13>() {
            if let Ok(profile) = unsafe { wv13.Profile() } {
                if let Ok(profile7) = profile.cast::<ICoreWebView2Profile7>() {
                    let wide = HSTRING::from(folder_path);
                    unsafe {
                        let _ = profile7.AddBrowserExtension(PCWSTR(wide.as_ptr()), None);
                    }
                }
            }
        }
    }

    fn apply_bounds(controller: &ICoreWebView2Controller, width: i32, height: i32, chrome_top: i32) {
        let rc = RECT {
            left: 0,
            top: chrome_top,
            right: width.max(1),
            bottom: height.max(chrome_top + 1),
        };
        unsafe {
            let _ = controller.SetBounds(rc);
        }
    }

    /// Intercepts WebView2 requests:
    /// 1. `https://media.browso.local/...` -> served from `MediaBridge` with HTTP 206 byte ranges.
    /// 2. External ad/tracker URLs -> blocked with HTTP 403 empty response via `FilterEngine`.
    fn handle_web_resource_requested(
        env: &ICoreWebView2Environment,
        shared: &WebViewShared,
        args: &ICoreWebView2WebResourceRequestedEventArgs,
    ) {
        let Ok(req) = (unsafe { args.Request() }) else { return; };
        let mut uri_raw = PWSTR::null();
        if unsafe { req.Uri(&mut uri_raw) }.is_err() {
            return;
        }
        let Some(uri) = (unsafe { pwstr_to_string_and_free(uri_raw) }) else {
            return;
        };

        // 1. Nonce-scoped local media virtual host
        if let Some(path) = uri.strip_prefix("https://media.browso.local") {
            let range_hdr = read_request_header(&req, "Range");
            let resp_res = {
                let bridge = shared.media_bridge.read().unwrap_or_else(|e| e.into_inner());
                bridge.serve_range_request(path, range_hdr.as_deref())
            };

            match resp_res {
                Ok(rr) => {
                    let reason = if rr.status == 206 { "Partial Content" } else { "OK" };
                    let mut headers = format!(
                        "Content-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\n",
                        rr.content_type,
                        rr.body.len()
                    );
                    if let Some(cr) = rr.content_range {
                        headers.push_str(&format!("Content-Range: {cr}\r\n"));
                    }
                    if let Some(stream) = unsafe { SHCreateMemStream(Some(&rr.body)) } {
                        let reason_h = HSTRING::from(reason);
                        let hdrs_h = HSTRING::from(headers);
                        if let Ok(web_resp) = unsafe {
                            env.CreateWebResourceResponse(
                                &stream,
                                rr.status as i32,
                                PCWSTR(reason_h.as_ptr()),
                                PCWSTR(hdrs_h.as_ptr()),
                            )
                        } {
                            unsafe {
                                let _ = args.SetResponse(&web_resp);
                            }
                        }
                    }
                }
                Err(_) => {
                    let reason_h = HSTRING::from("Not Found");
                    let hdrs_h = HSTRING::from("Content-Type: text/plain\r\n");
                    if let Ok(web_resp) = unsafe {
                        env.CreateWebResourceResponse(
                            None,
                            404,
                            PCWSTR(reason_h.as_ptr()),
                            PCWSTR(hdrs_h.as_ptr()),
                        )
                    } {
                        unsafe {
                            let _ = args.SetResponse(&web_resp);
                        }
                    }
                }
            }
            return;
        }

        // 2. Built-in EasyList/EasyPrivacy Adblock check (live-toggleable via browso://settings)
        let blocked = if shared.adblock_enabled.load(Ordering::Acquire) {
            let eng = shared.adblock.read().unwrap_or_else(|e| e.into_inner());
            eng.should_block(&uri)
        } else {
            false
        };
        if blocked {
            let reason_h = HSTRING::from("Blocked by Browso Adblock");
            let hdrs_h = HSTRING::from("Content-Type: text/plain\r\n");
            if let Ok(web_resp) = unsafe {
                env.CreateWebResourceResponse(
                    None,
                    403,
                    PCWSTR(reason_h.as_ptr()),
                    PCWSTR(hdrs_h.as_ptr()),
                )
            } {
                unsafe {
                    let _ = args.SetResponse(&web_resp);
                }
            }
        }
    }

    fn read_request_header(
        req: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2WebResourceRequest,
        name: &str,
    ) -> Option<String> {
        let headers = unsafe { req.Headers().ok()? };
        let name_h = HSTRING::from(name);
        let mut val_raw = PWSTR::null();
        if unsafe { headers.GetHeader(PCWSTR(name_h.as_ptr()), &mut val_raw) }.is_ok() {
            unsafe { pwstr_to_string_and_free(val_raw) }
        } else {
            None
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod stub_impl {
    use super::*;

    pub struct WebViewHost {
        pub prewarm: PrewarmState,
        pub shared: WebViewShared,
        pub last_navigated: Option<String>,
    }

    impl WebViewHost {
        pub fn new(shared: WebViewShared) -> Self {
            Self {
                prewarm: PrewarmState::default(),
                shared,
                last_navigated: None,
            }
        }

        pub fn begin_prewarm(&mut self, profile_dir: &Path) {
            self.prewarm.mark_started(profile_dir);
        }

        pub fn set_chrome_height(&self, _chrome_top: i32) {}

        pub fn resize(&self, _width: i32, _height: i32) {}

        pub fn go_back(&self) {}

        pub fn go_forward(&self) {}

        pub fn reload(&self) {}

        pub fn navigate(&self, _url: &str) {}

        pub fn navigate_to_string(&self, _html: &str) {}

        pub fn execute_script(&self, _js: &str) {}

        pub fn load_browser_extension(&self, _folder_path: &Path) {}
    }
}

#[cfg(target_os = "windows")]
pub use win_impl::WebViewHost;

#[cfg(not(target_os = "windows"))]
pub use stub_impl::WebViewHost;
