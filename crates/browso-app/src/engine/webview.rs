//! True multi-tab WebView2 `ICoreWebView2Controller` pool (one controller per tab),
//! post-paint pre-warming, EasyList/EasyPrivacy adblock + popup interception,
//! `WebResourceRequested` wiring for `media.browso.local`, `DownloadStarting` handoff
//! to the native `WinHttpClient` + `RangeEngine` downloader, `DocumentTitleChanged` live
//! tab titles, custom branded error pages on `NavigationCompleted` failure, and
//! `ipc_token`-gated `WebMessageReceived` internal commands.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use browso_core::adblock::FilterEngine;
use browso_core::model::Settings;
use browso_runtime::pool::{CoalescedWakeup, WorkerEvent};
use browso_runtime::telemetry::Telemetry;
use crossbeam_channel::Sender;

use crate::engine::media_bridge::MediaBridge;
use crate::engine::prewarm::PrewarmState;
use crate::ui::chrome::CHROME_HEIGHT;
use crate::ui::error_page::render_error_page_html;

/// Shared state accessed safely from WebView2 COM callbacks on Lane 0.
#[derive(Clone)]
pub struct WebViewShared {
    pub ipc_token: String,
    pub media_bridge: Arc<RwLock<MediaBridge>>,
    pub adblock: Arc<RwLock<FilterEngine>>,
    pub adblock_enabled: Arc<AtomicBool>,
    pub settings: Arc<RwLock<Settings>>,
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
            settings: Arc::new(RwLock::new(Settings::default())),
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
        CreateCoreWebView2EnvironmentCompletedHandler, DocumentTitleChangedEventHandler,
        DownloadStartingEventHandler, NavigationCompletedEventHandler,
        NewWindowRequestedEventHandler, WebMessageReceivedEventHandler,
        WebResourceRequestedEventHandler,
    };
    use windows::core::{Interface, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::SHCreateMemStream;

    use crate::engine::download_hook::should_intercept_webview_download;

    /// Converts a COM-allocated `PWSTR` to a Rust `String` and frees it with `CoTaskMemFree`.
    unsafe fn pwstr_to_string_and_free(raw: PWSTR) -> Option<String> {
        if raw.is_null() {
            return None;
        }
        let res = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void));
        res
    }

    #[derive(Default)]
    struct TabSlot {
        controller: Option<ICoreWebView2Controller>,
        webview: Option<ICoreWebView2>,
        pending_url: Option<String>,
        pending_html: Option<String>,
        creating: bool,
        showing_native_scene: bool,
    }

    #[derive(Default)]
    struct PoolState {
        hwnd: Option<HWND>,
        env: Option<ICoreWebView2Environment>,
        tabs: HashMap<u64, TabSlot>,
        active_tab_id: u64,
        pending_extensions: Vec<String>,
        extensions_loaded: bool,
        last_bounds: (i32, i32),
        chrome_top: i32,
    }

    pub struct WebViewHost {
        pub prewarm: PrewarmState,
        pub shared: WebViewShared,
        pool: Rc<RefCell<PoolState>>,
    }

    impl WebViewHost {
        pub fn new(shared: WebViewShared) -> Self {
            Self {
                prewarm: PrewarmState::default(),
                shared,
                pool: Rc::new(RefCell::new(PoolState {
                    active_tab_id: 1,
                    chrome_top: CHROME_HEIGHT,
                    ..PoolState::default()
                })),
            }
        }

        pub fn begin_prewarm(&mut self, profile_dir: &Path) {
            self.prewarm.mark_started(profile_dir);
        }

        pub fn controller_count(&self) -> usize {
            self.pool
                .borrow()
                .tabs
                .values()
                .filter(|s| s.controller.is_some())
                .count()
        }

        /// Asynchronously creates the shared `ICoreWebView2Environment` attached to `hwnd`.
        /// Individual tab controllers are spawned on demand as tabs navigate to web/HTML pages.
        pub fn attach_to_hwnd(&mut self, hwnd: HWND, profile_dir: &Path, width: i32, height: i32) {
            self.prewarm.mark_started(profile_dir);
            let user_data = profile_dir.join("WebView2");
            let _ = std::fs::create_dir_all(&user_data);
            {
                let mut p = self.pool.borrow_mut();
                p.hwnd = Some(hwnd);
                p.last_bounds = (width, height);
                if p.chrome_top <= 0 {
                    p.chrome_top = CHROME_HEIGHT;
                }
            }

            let pool_env = Rc::clone(&self.pool);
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

                    let pending_tabs: Vec<u64> = {
                        let mut p = pool_env.borrow_mut();
                        p.env = Some(env.clone());
                        p.tabs
                            .iter()
                            .filter(|(_, s)| {
                                s.controller.is_none()
                                    && !s.creating
                                    && (s.pending_url.is_some() || s.pending_html.is_some())
                            })
                            .map(|(&id, _)| id)
                            .collect()
                    };

                    for tab_id in pending_tabs {
                        spawn_tab_controller(Rc::clone(&pool_env), shared_env.clone(), tab_id);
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

        /// Switches visibility across the per-tab controller pool in 0 ms without destroying
        /// scroll position, form state, video playback, or navigation history.
        pub fn activate_tab(&self, tab_id: u64, is_native_scene: bool) {
            let mut p = self.pool.borrow_mut();
            p.active_tab_id = tab_id;
            let (w, h) = p.last_bounds;
            let top = p.chrome_top.max(CHROME_HEIGHT);

            for (&id, slot) in p.tabs.iter_mut() {
                let visible = id == tab_id && !is_native_scene;
                if id == tab_id {
                    slot.showing_native_scene = is_native_scene;
                }
                if let Some(ctrl) = &slot.controller {
                    if visible {
                        apply_bounds(ctrl, w, h, top);
                    }
                    unsafe {
                        let _ = ctrl.SetIsVisible(visible);
                    }
                }
            }
        }

        /// Closes and frees the dedicated `ICoreWebView2Controller` owned by `tab_id`.
        pub fn close_tab(&self, tab_id: u64) {
            let mut p = self.pool.borrow_mut();
            if let Some(slot) = p.tabs.remove(&tab_id) {
                if let Some(ctrl) = slot.controller {
                    unsafe {
                        let _ = ctrl.SetIsVisible(false);
                        let _ = ctrl.Close();
                    }
                }
            }
        }

        pub fn set_chrome_height(&self, chrome_top: i32) {
            let mut p = self.pool.borrow_mut();
            p.chrome_top = chrome_top.max(CHROME_HEIGHT);
            let (w, ht) = p.last_bounds;
            let active = p.active_tab_id;
            if let Some(slot) = p.tabs.get(&active) {
                if let Some(ctrl) = &slot.controller {
                    apply_bounds(ctrl, w, ht, p.chrome_top);
                }
            }
        }

        pub fn resize(&self, width: i32, height: i32) {
            let mut p = self.pool.borrow_mut();
            p.last_bounds = (width, height);
            let top = p.chrome_top.max(CHROME_HEIGHT);
            let active = p.active_tab_id;
            if let Some(slot) = p.tabs.get(&active) {
                if let Some(ctrl) = &slot.controller {
                    apply_bounds(ctrl, width, height, top);
                }
            }
        }

        pub fn go_back(&self) {
            let p = self.pool.borrow();
            if let Some(wv) = p.tabs.get(&p.active_tab_id).and_then(|s| s.webview.as_ref()) {
                unsafe { let _ = wv.GoBack(); }
            }
        }

        pub fn go_forward(&self) {
            let p = self.pool.borrow();
            if let Some(wv) = p.tabs.get(&p.active_tab_id).and_then(|s| s.webview.as_ref()) {
                unsafe { let _ = wv.GoForward(); }
            }
        }

        pub fn reload(&self) {
            let p = self.pool.borrow();
            if let Some(wv) = p.tabs.get(&p.active_tab_id).and_then(|s| s.webview.as_ref()) {
                unsafe { let _ = wv.Reload(); }
            }
        }

        pub fn navigate_tab(&self, tab_id: u64, url: &str) {
            let needs_spawn = {
                let mut p = self.pool.borrow_mut();
                p.active_tab_id = tab_id;
                let slot = p.tabs.entry(tab_id).or_default();
                slot.showing_native_scene = false;
                if let Some(wv) = &slot.webview {
                    let wide = HSTRING::from(url);
                    unsafe {
                        let _ = wv.Navigate(PCWSTR(wide.as_ptr()));
                    }
                    false
                } else {
                    slot.pending_html = None;
                    slot.pending_url = Some(url.to_string());
                    !slot.creating && p.env.is_some()
                }
            };
            self.activate_tab(tab_id, false);
            if needs_spawn {
                spawn_tab_controller(Rc::clone(&self.pool), self.shared.clone(), tab_id);
            }
        }

        pub fn navigate_tab_to_string(&self, tab_id: u64, html: &str) {
            let needs_spawn = {
                let mut p = self.pool.borrow_mut();
                p.active_tab_id = tab_id;
                let slot = p.tabs.entry(tab_id).or_default();
                slot.showing_native_scene = false;
                if let Some(wv) = &slot.webview {
                    let wide = HSTRING::from(html);
                    unsafe {
                        let _ = wv.NavigateToString(PCWSTR(wide.as_ptr()));
                    }
                    false
                } else {
                    slot.pending_url = None;
                    slot.pending_html = Some(html.to_string());
                    !slot.creating && p.env.is_some()
                }
            };
            self.activate_tab(tab_id, false);
            if needs_spawn {
                spawn_tab_controller(Rc::clone(&self.pool), self.shared.clone(), tab_id);
            }
        }

        pub fn navigate(&self, url: &str) {
            let tab_id = self.pool.borrow().active_tab_id;
            self.navigate_tab(tab_id, url);
        }

        pub fn navigate_to_string(&self, html: &str) {
            let tab_id = self.pool.borrow().active_tab_id;
            self.navigate_tab_to_string(tab_id, html);
        }

        pub fn execute_script(&self, js: &str) {
            let p = self.pool.borrow();
            if let Some(wv) = p.tabs.get(&p.active_tab_id).and_then(|s| s.webview.as_ref()) {
                let wide = HSTRING::from(js);
                unsafe {
                    let _ = wv.ExecuteScript(PCWSTR(wide.as_ptr()), None);
                }
            }
        }

        /// Loads an unpacked Chromium extension folder into the shared WebView2 profile
        /// via `ICoreWebView2_13::Profile()` -> `ICoreWebView2Profile7::AddBrowserExtension`.
        pub fn load_browser_extension(&self, folder_path: &Path) {
            let path_str = folder_path.to_string_lossy().to_string();
            let mut p = self.pool.borrow_mut();
            if let Some(wv) = p.tabs.values().find_map(|s| s.webview.as_ref()) {
                add_extension_to_webview(wv, &path_str);
            } else {
                p.pending_extensions.push(path_str);
            }
        }
    }

    fn spawn_tab_controller(pool: Rc<RefCell<PoolState>>, shared: WebViewShared, tab_id: u64) {
        let (env, hwnd) = {
            let mut p = pool.borrow_mut();
            let Some(env) = p.env.clone() else { return; };
            let Some(hwnd) = p.hwnd else { return; };
            let slot = p.tabs.entry(tab_id).or_default();
            if slot.creating || slot.controller.is_some() {
                return;
            }
            slot.creating = true;
            (env, hwnd)
        };

        let pool_ctrl = Rc::clone(&pool);
        let shared_ctrl = shared.clone();
        let env_for_req = env.clone();

        let ctrl_handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |hr_ctrl, ctrl_opt| {
                hr_ctrl?;
                let Some(controller) = ctrl_opt else { return Ok(()); };
                let webview = unsafe { controller.CoreWebView2()? };

                wire_tab_events(&env_for_req, &webview, &shared_ctrl, tab_id);

                let (w, h, top, is_active, is_native, pending_url, pending_html, pending_exts) = {
                    let mut p = pool_ctrl.borrow_mut();
                    let w = p.last_bounds.0;
                    let h = p.last_bounds.1;
                    let top = p.chrome_top.max(CHROME_HEIGHT);
                    let is_active = p.active_tab_id == tab_id;
                    let pending_exts = if !p.extensions_loaded {
                        p.extensions_loaded = true;
                        std::mem::take(&mut p.pending_extensions)
                    } else {
                        Vec::new()
                    };
                    let slot = p.tabs.entry(tab_id).or_default();
                    slot.creating = false;
                    slot.controller = Some(controller.clone());
                    slot.webview = Some(webview.clone());
                    (
                        w,
                        h,
                        top,
                        is_active,
                        slot.showing_native_scene,
                        slot.pending_url.take(),
                        slot.pending_html.take(),
                        pending_exts,
                    )
                };

                for ext_dir in pending_exts {
                    add_extension_to_webview(&webview, &ext_dir);
                }

                apply_bounds(&controller, w, h, top);
                unsafe {
                    let _ = controller.SetIsVisible(is_active && !is_native);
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
            },
        ));

        unsafe {
            let _ = env.CreateCoreWebView2Controller(hwnd, &ctrl_handler);
        }
    }

    fn wire_tab_events(
        env: &ICoreWebView2Environment,
        webview: &ICoreWebView2,
        shared: &WebViewShared,
        tab_id: u64,
    ) {
        // 1. WebResourceRequested (media.browso.local 206 streaming + EasyList/EasyPrivacy adblock)
        let filter_all = HSTRING::from("*");
        unsafe {
            let _ = webview.AddWebResourceRequestedFilter(
                PCWSTR(filter_all.as_ptr()),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            );
        }
        {
            let shared_req = shared.clone();
            let env_req = env.clone();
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
        }

        // 2. DocumentTitleChanged -> live tab title updates
        {
            let shared_title = shared.clone();
            let mut title_token = 0i64;
            let title_handler = DocumentTitleChangedEventHandler::create(Box::new(
                move |sender_opt, _args| {
                    if let Some(wv) = sender_opt {
                        let mut raw_title = PWSTR::null();
                        if unsafe { wv.DocumentTitle(&mut raw_title) }.is_ok() {
                            if let Some(title) = unsafe { pwstr_to_string_and_free(raw_title) } {
                                if !title.trim().is_empty() {
                                    let _ = shared_title.worker_tx.send(
                                        WorkerEvent::TabTitleUpdated { tab_id, title },
                                    );
                                    shared_title.wakeup.signal();
                                }
                            }
                        }
                    }
                    Ok(())
                },
            ));
            unsafe {
                let _ = webview.add_DocumentTitleChanged(&title_handler, &mut title_token);
            }
        }

        // 3. NavigationCompleted -> sync live URL + render Custom Branded Error Page on failure
        {
            let shared_nav = shared.clone();
            let mut nav_token = 0i64;
            let nav_handler = NavigationCompletedEventHandler::create(Box::new(
                move |sender_opt, args_opt| {
                    let (Some(wv), Some(args)) = (sender_opt, args_opt) else {
                        return Ok(());
                    };
                    let mut raw_uri = PWSTR::null();
                    let uri = if unsafe { wv.Source(&mut raw_uri) }.is_ok() {
                        unsafe { pwstr_to_string_and_free(raw_uri) }.unwrap_or_default()
                    } else {
                        String::new()
                    };

                    let mut is_success = windows::Win32::Foundation::BOOL(1);
                    let _ = unsafe { args.IsSuccess(&mut is_success) };
                    if is_success.as_bool() {
                        if !uri.is_empty() && uri != "about:blank" {
                            let _ = shared_nav.worker_tx.send(WorkerEvent::TabUrlUpdated {
                                tab_id,
                                url: uri,
                            });
                            shared_nav.wakeup.signal();
                        }
                    } else if uri.starts_with("http://") || uri.starts_with("https://") {
                        let mut err_status = webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_ERROR_STATUS(0);
                        let _ = unsafe { args.WebErrorStatus(&mut err_status) };
                        let settings_snap = shared_nav
                            .settings
                            .read()
                            .map(|s| s.clone())
                            .unwrap_or_default();
                        let err_html = render_error_page_html(
                            &uri,
                            err_status.0,
                            &settings_snap,
                            &shared_nav.ipc_token,
                        );
                        let wide = HSTRING::from(err_html);
                        unsafe {
                            let _ = wv.NavigateToString(PCWSTR(wide.as_ptr()));
                        }
                    }
                    Ok(())
                },
            ));
            unsafe {
                let _ = webview.add_NavigationCompleted(&nav_handler, &mut nav_token);
            }
        }

        // 4. NewWindowRequested -> popup adblock + open legitimate target=_blank links in a Browso tab
        {
            let shared_pop = shared.clone();
            let mut pop_token = 0i64;
            let pop_handler = NewWindowRequestedEventHandler::create(Box::new(
                move |_sender, args_opt| {
                    let Some(args) = args_opt else { return Ok(()); };
                    let mut uri_raw = PWSTR::null();
                    let url = if unsafe { args.Uri(&mut uri_raw) }.is_ok() {
                        unsafe { pwstr_to_string_and_free(uri_raw) }.unwrap_or_default()
                    } else {
                        String::new()
                    };
                    unsafe {
                        let _ = args.SetHandled(true);
                    }
                    if url.is_empty() {
                        return Ok(());
                    }
                    let blocked = if shared_pop.adblock_enabled.load(Ordering::Acquire) {
                        shared_pop
                            .adblock
                            .read()
                            .map(|eng| eng.should_block_popup(&url))
                            .unwrap_or(false)
                    } else {
                        false
                    };
                    if !blocked {
                        let _ = shared_pop
                            .worker_tx
                            .send(WorkerEvent::OpenTabRequested { url });
                        shared_pop.wakeup.signal();
                    }
                    Ok(())
                },
            ));
            unsafe {
                let _ = webview.add_NewWindowRequested(&pop_handler, &mut pop_token);
            }
        }

        // 5. DownloadStarting -> hand off HTTP/HTTPS downloads to native WinHttpClient + RangeEngine
        if let Ok(wv4) = webview.cast::<ICoreWebView2_4>() {
            let shared_dl = shared.clone();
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

                    unsafe {
                        let _ = args.SetCancel(true);
                        let _ = args.SetHandled(true);
                    }
                    let _ = shared_dl.worker_tx.send(WorkerEvent::DownloadRequested {
                        url,
                        suggested_filename,
                        private: false,
                    });
                    shared_dl.wakeup.signal();
                    Ok(())
                },
            ));
            unsafe {
                let _ = wv4.add_DownloadStarting(&dl_handler, &mut dl_token);
            }
        }

        // 6. WebMessageReceived -> ipc_token-gated internal commands
        {
            let shared_msg = shared.clone();
            let mut msg_token = 0i64;
            let msg_handler = WebMessageReceivedEventHandler::create(Box::new(
                move |sender_opt, args_opt| {
                    let Some(args) = args_opt else { return Ok(()); };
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
                    dispatch_internal_web_message(&shared_msg, &json_str);
                    Ok(())
                },
            ));
            unsafe {
                let _ = webview.add_WebMessageReceived(&msg_handler, &mut msg_token);
            }
        }
    }

    fn dispatch_internal_web_message(shared_msg: &WebViewShared, json_str: &str) {
        let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) else {
            return;
        };
        if val.get("token").and_then(|v| v.as_str()) != Some(shared_msg.ipc_token.as_str()) {
            return;
        }
        match val.get("cmd").and_then(|v| v.as_str()) {
            Some("start_download") => {
                if let Some(url) = val.get("url").and_then(|v| v.as_str()) {
                    let _ = shared_msg.worker_tx.send(WorkerEvent::DownloadRequested {
                        url: url.to_string(),
                        suggested_filename: None,
                        private: false,
                    });
                    shared_msg.wakeup.signal();
                }
            }
            Some("download_control") => {
                if let (Some(action), Some(id)) = (
                    val.get("action").and_then(|v| v.as_str()),
                    val.get("id").and_then(|v| v.as_str()),
                ) {
                    let _ = shared_msg.worker_tx.send(WorkerEvent::DownloadControl {
                        action: action.to_string(),
                        id: id.to_string(),
                    });
                    shared_msg.wakeup.signal();
                }
            }
            Some("navigate") => {
                if let Some(input) = val.get("input").and_then(|v| v.as_str()) {
                    let _ = shared_msg.worker_tx.send(WorkerEvent::NavigateRequested {
                        input: input.to_string(),
                    });
                    shared_msg.wakeup.signal();
                }
            }
            Some("open_page") => {
                if let Some(page) = val.get("page").and_then(|v| v.as_str()) {
                    let _ = shared_msg
                        .worker_tx
                        .send(WorkerEvent::OpenInternalPage(page.to_string()));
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
                let dl_max_active = val.get("dl_max_active").and_then(|v| v.as_u64()).unwrap_or(4).clamp(1, 16) as u32;
                let dl_segments_per_file = val.get("dl_segments_per_file").and_then(|v| v.as_u64()).unwrap_or(8).clamp(1, 16) as u32;
                let dl_global_kbps = val.get("dl_global_kbps").and_then(|v| v.as_u64()).unwrap_or(0).min(1_000_000);
                let dl_segmentation_enabled = val.get("dl_segmentation_enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                let download_dir = val.get("download_dir").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                let theme_accent = val.get("theme_accent").and_then(|v| v.as_str()).unwrap_or("ocean").to_string();
                let color_mode = val.get("color_mode").and_then(|v| v.as_str()).unwrap_or("dark").to_string();
                let search_engine = val.get("search_engine").and_then(|v| v.as_str()).unwrap_or("google").to_string();
                let show_bookmarks_bar = val.get("show_bookmarks_bar").and_then(|v| v.as_bool()).unwrap_or(true);
                let tab_sleep_sec = val.get("tab_sleep_sec").and_then(|v| v.as_u64()).unwrap_or(300).min(86_400) as u32;
                let restore_tabs = val.get("restore_tabs").and_then(|v| v.as_bool()).unwrap_or(true);
                let _ = shared_msg.worker_tx.send(WorkerEvent::SettingsUpdate {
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
                });
                shared_msg.wakeup.signal();
            }
            _ => {}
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

        // 2. Built-in EasyList/EasyPrivacy Adblock check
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
    use std::cell::RefCell;

    #[derive(Debug, Default, Clone)]
    struct StubTabSlot {
        pub last_url: Option<String>,
        pub last_html: Option<String>,
        pub visible: bool,
    }

    pub struct WebViewHost {
        pub prewarm: PrewarmState,
        pub shared: WebViewShared,
        active_tab_id: RefCell<u64>,
        tabs: RefCell<HashMap<u64, StubTabSlot>>,
    }

    impl WebViewHost {
        pub fn new(shared: WebViewShared) -> Self {
            Self {
                prewarm: PrewarmState::default(),
                shared,
                active_tab_id: RefCell::new(1),
                tabs: RefCell::new(HashMap::new()),
            }
        }

        pub fn begin_prewarm(&mut self, profile_dir: &Path) {
            self.prewarm.mark_started(profile_dir);
        }

        pub fn controller_count(&self) -> usize {
            self.tabs.borrow().len()
        }

        pub fn activate_tab(&self, tab_id: u64, is_native_scene: bool) {
            *self.active_tab_id.borrow_mut() = tab_id;
            let mut map = self.tabs.borrow_mut();
            for (&id, slot) in map.iter_mut() {
                slot.visible = id == tab_id && !is_native_scene;
            }
        }

        pub fn close_tab(&self, tab_id: u64) {
            self.tabs.borrow_mut().remove(&tab_id);
        }

        pub fn set_chrome_height(&self, _chrome_top: i32) {}

        pub fn resize(&self, _width: i32, _height: i32) {}

        pub fn go_back(&self) {}

        pub fn go_forward(&self) {}

        pub fn reload(&self) {}

        pub fn navigate_tab(&self, tab_id: u64, url: &str) {
            *self.active_tab_id.borrow_mut() = tab_id;
            let mut map = self.tabs.borrow_mut();
            let slot = map.entry(tab_id).or_default();
            slot.last_url = Some(url.to_string());
            slot.last_html = None;
            slot.visible = true;
        }

        pub fn navigate_tab_to_string(&self, tab_id: u64, html: &str) {
            *self.active_tab_id.borrow_mut() = tab_id;
            let mut map = self.tabs.borrow_mut();
            let slot = map.entry(tab_id).or_default();
            slot.last_html = Some(html.to_string());
            slot.visible = true;
        }

        pub fn navigate(&self, url: &str) {
            let id = *self.active_tab_id.borrow();
            self.navigate_tab(id, url);
        }

        pub fn navigate_to_string(&self, html: &str) {
            let id = *self.active_tab_id.borrow();
            self.navigate_tab_to_string(id, html);
        }

        pub fn execute_script(&self, _js: &str) {}

        pub fn load_browser_extension(&self, _folder_path: &Path) {}
    }
}

#[cfg(target_os = "windows")]
pub use win_impl::WebViewHost;

#[cfg(not(target_os = "windows"))]
pub use stub_impl::WebViewHost;
