#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod engine;
mod import;
mod integrations;
mod state;
mod ui;

use std::cell::RefCell;
use std::io::Read;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use browso_core::adblock::FilterEngine;
use browso_core::model::{
    BookmarksState, DownloadQueueState, ExtensionsState, HistoryState, NotesState, OAuthSession,
    PasswordsState, Settings, WindowPlace,
};
use browso_download::queue::DownloadQueue;
use browso_runtime::persist::{load_or_quarantine, PersistWorker, StoreKind};
use browso_runtime::pool::{CoalescedWakeup, ComputePool, FnWakeup, JobPriority, WorkerEvent};
use browso_runtime::telemetry::Telemetry;
use crossbeam_channel::Receiver;

use crate::engine::downloads::DownloadManager;
use crate::engine::webview::{WebViewHost, WebViewShared};
use crate::state::commands::{execute_deferred_action, DeferredUiAction};
use crate::state::events::UiEvent;
use crate::state::profiles::ProfileResolver;
use crate::state::tabs::{TabKind, TabManager};
use crate::state::AppState;

const MAX_EVENTS_PER_SLICE: usize = 32;
static EASYLIST_BUNDLE_ZIP: &[u8] = include_bytes!("../../../assets/filters/easylist_bundle.zip");

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchArgs {
    pub private: bool,
    pub profile: Option<String>,
    pub urls: Vec<String>,
}

impl LaunchArgs {
    pub fn parse<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut parsed = Self::default();
        for raw in args.into_iter().map(Into::into) {
            if raw == "--private" {
                parsed.private = true;
            } else if let Some(name) = raw.strip_prefix("--profile=") {
                if !name.trim().is_empty() {
                    parsed.profile = Some(name.trim().to_string());
                }
            } else if !raw.starts_with("--") {
                parsed.urls.push(raw);
            }
        }
        parsed
    }
}

fn generate_session_nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}_{:x}", std::process::id(), nanos)
}

fn load_minimal_startup_state(profile_dir: &Path) -> (WindowPlace, Settings, DownloadQueue) {
    let window = load_or_quarantine::<WindowPlace>(&profile_dir.join("window.json"));
    let settings = load_or_quarantine::<Settings>(&profile_dir.join("settings.json"));
    let dl_state = load_or_quarantine::<DownloadQueueState>(&profile_dir.join("downloads_queue.json"));
    (window, settings, DownloadQueue::from_persisted_state(dl_state))
}

/// Compiles the embedded baseline filter rules plus the bundled EasyList/EasyPrivacy
/// host and popup domain lists (`assets/filters/easylist_bundle.zip`) on Lane 2.
pub fn compile_embedded_adblock_engine() -> FilterEngine {
    let mut engine = FilterEngine::from_rules(include_str!("../../../assets/filters/baseline.txt"));
    if let Ok(mut archive) = zip::ZipArchive::new(std::io::Cursor::new(EASYLIST_BUNDLE_ZIP)) {
        if let Ok(mut hosts_file) = archive.by_name("hosts.txt") {
            let mut text = String::new();
            if hosts_file.read_to_string(&mut text).is_ok() {
                engine.add_hosts(&text);
            }
        }
        if let Ok(mut popups_file) = archive.by_name("popups.txt") {
            let mut text = String::new();
            if popups_file.read_to_string(&mut text).is_ok() {
                engine.add_popup_hosts(&text);
            }
        }
    }
    engine
}

fn drain_worker_events(
    rx: &Receiver<WorkerEvent>,
    wakeup: &CoalescedWakeup,
    state: &Rc<RefCell<AppState>>,
) -> (usize, Vec<DeferredUiAction>) {
    wakeup.clear();
    let t0 = Instant::now();
    let mut processed = 0usize;
    let mut deferred = Vec::new();
    {
        let mut st = state.borrow_mut();
        while processed < MAX_EVENTS_PER_SLICE {
            match rx.try_recv() {
                Ok(ev) => {
                    processed += 1;
                    if let Some(act) = st.handle_worker_event(ev) {
                        deferred.push(act);
                    }
                }
                Err(_) => break,
            }
        }
        st.telemetry.set_ui_event_drain_us(t0.elapsed().as_micros() as u64);
    }
    (processed, deferred)
}

fn run_deferred_actions(actions: Vec<DeferredUiAction>, state: &Rc<RefCell<AppState>>) {
    for action in actions {
        if let Some(ev) = execute_deferred_action(action) {
            let mut st = state.borrow_mut();
            let _ = st.dispatch_event(ev);
        }
    }
}

#[cfg(target_os = "windows")]
mod platform_win {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicIsize, Ordering};

    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, COLORREF, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT,
        POINT, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, ClientToScreen, CreateFontW, CreateSolidBrush, FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY, DeleteObject, EndPaint,
        InvalidateRect, SetBkColor, SetTextColor, HBRUSH, HDC, HFONT, PAINTSTRUCT,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex};
    use windows::Win32::UI::Controls::{
        InitCommonControlsEx, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
    };
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, SetFocus, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT,
    };
    use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CallWindowProcW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyMenu, DispatchMessageW, GetClientRect, GetMessageW, GetWindowTextLengthW,
        GetWindowTextW, KillTimer, MoveWindow, PostMessageW, PostQuitMessage, RegisterClassExW,
        SendMessageW, SetTimer, SetWindowLongPtrW, SetWindowTextW, ShowWindow, TrackPopupMenuEx,
        TranslateMessage, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL, ES_LEFT, GWLP_WNDPROC, HMENU,
        MF_SEPARATOR, MF_STRING, MSG, SIZE_MINIMIZED, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON,
        WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_APP, WM_CHAR, WM_CTLCOLOREDIT, WM_DESTROY,
        WM_DROPFILES, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_MOUSEMOVE,
        WM_PAINT, WM_RBUTTONUP, WM_SETFOCUS, WM_SETFONT, WM_SIZE, WM_TIMER, WNDCLASSEXW, WNDPROC,
        WS_CHILD, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE,
    };

    use crate::ui::chrome::{
        address_edit_rect, argb_to_colorref, gdiplus_paint, ChromeHit, DEFAULT_BOOKMARKS_BAR,
    };
    use crate::ui::scene::{
        gdiplus_scene, hit_test_new_tab, is_native_new_tab_url, NewTabHit, SPEED_DIAL_TILES,
    };
    use crate::ui::theme::ThemePalette;

    pub const WM_APP_WORKER_DONE: u32 = WM_APP + 1;
    const TIMER_MAINT_ID: usize = 2;
    const TIMER_MAINT_MS: u32 = 60_000;

    // Native Win32 EDIT control messages & ID
    const EM_SETSEL: u32 = 0x00B1;
    const EM_SETCUEBANNER: u32 = 0x1501;
    const ID_ADDRESS_EDIT: isize = 2001;

    // Context menu command IDs
    const CMD_NEW_TAB: usize = 1001;
    const CMD_DUPLICATE_TAB: usize = 1002;
    const CMD_CLOSE_TAB: usize = 1003;
    const CMD_CLOSE_OTHER_TABS: usize = 1004;
    const CMD_OPEN_EPUB: usize = 1005;
    const CMD_OPEN_DOWNLOADS: usize = 1006;
    const CMD_TOGGLE_BOOKMARKS: usize = 1007;
    const CMD_OPEN_SETTINGS: usize = 1008;
    const CMD_OPEN_DIAGNOSTICS: usize = 1009;

    static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
    static ORIG_EDIT_WNDPROC: AtomicIsize = AtomicIsize::new(0);

    thread_local! {
        static TL_STATE: RefCell<Option<Rc<RefCell<AppState>>>> = const { RefCell::new(None) };
        static TL_RX: RefCell<Option<Receiver<WorkerEvent>>> = const { RefCell::new(None) };
        static TL_WAKEUP: RefCell<Option<CoalescedWakeup>> = const { RefCell::new(None) };
        static TL_EDIT_HWND: RefCell<Option<HWND>> = const { RefCell::new(None) };
        static TL_EDIT_FONT: RefCell<Option<HFONT>> = const { RefCell::new(None) };
        static TL_EDIT_BRUSH: RefCell<Option<(u32, HBRUSH)>> = const { RefCell::new(None) };
    }

    pub struct ProfileMutex(HANDLE);

    impl ProfileMutex {
        pub fn acquire(profile_key: &str) -> Option<Self> {
            let clean: String = profile_key
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            let name = HSTRING::from(format!("Local\\BrowsoProfile_{clean}"));
            let h = unsafe { CreateMutexW(None, true, &name) }.ok()?;
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe {
                    let _ = CloseHandle(h);
                }
                return None;
            }
            Some(Self(h))
        }
    }

    impl Drop for ProfileMutex {
        fn drop(&mut self) {
            unsafe {
                let _ = ReleaseMutex(self.0);
                let _ = CloseHandle(self.0);
            }
        }
    }

    pub fn post_worker_done_wakeup() {
        let raw = MAIN_HWND.load(Ordering::Acquire);
        if raw != 0 {
            let hwnd = HWND(raw as *mut core::ffi::c_void);
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_APP_WORKER_DONE, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn main_hwnd_opt() -> Option<HWND> {
        let raw = MAIN_HWND.load(Ordering::Acquire);
        if raw != 0 {
            Some(HWND(raw as *mut core::ffi::c_void))
        } else {
            None
        }
    }

    unsafe fn read_edit_text(edit_hwnd: HWND) -> String {
        let len = GetWindowTextLengthW(edit_hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(edit_hwnd, &mut buf) as usize;
        String::from_utf16_lossy(&buf[..copied])
    }

    unsafe fn sync_address_edit(main_hwnd: HWND) {
        let Some(edit_hwnd) = TL_EDIT_HWND.with(|c| *c.borrow()) else {
            return;
        };
        let (width, desired_text, editing) = TL_STATE.with(|cell| {
            let opt = cell.borrow();
            let Some(st_rc) = opt.as_ref() else {
                return (0, String::new(), false);
            };
            let st = st_rc.borrow();
            let display = if is_native_new_tab_url(&st.chrome.address_text) {
                String::new()
            } else {
                st.chrome.address_text.clone()
            };
            (st.chrome.width, display, st.chrome.editing_address)
        });
        if width > 0 {
            let rc = address_edit_rect(width);
            let _ = MoveWindow(
                edit_hwnd,
                rc.left,
                rc.top,
                (rc.right - rc.left).max(40),
                (rc.bottom - rc.top).max(18),
                true,
            );
        }
        if !editing {
            let current = read_edit_text(edit_hwnd);
            if current != desired_text {
                let wide = HSTRING::from(desired_text);
                let _ = SetWindowTextW(edit_hwnd, &wide);
            }
        }
        let _ = InvalidateRect(Some(edit_hwnd), None, true);
        let _ = InvalidateRect(Some(main_hwnd), None, false);
    }

    unsafe fn focus_address_edit() {
        if let Some(edit_hwnd) = TL_EDIT_HWND.with(|c| *c.borrow()) {
            let _ = SetFocus(Some(edit_hwnd));
            let _ = SendMessageW(edit_hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    }

    unsafe extern "system" fn edit_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let call_orig = || -> LRESULT {
            let orig = ORIG_EDIT_WNDPROC.load(Ordering::Acquire);
            if orig != 0 {
                let proc_fn: WNDPROC = std::mem::transmute::<isize, WNDPROC>(orig);
                CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        };

        match msg {
            WM_SETFOCUS => {
                TL_STATE.with(|cell| {
                    if let Some(st_rc) = cell.borrow().as_ref() {
                        st_rc.borrow_mut().chrome.editing_address = true;
                    }
                });
                let res = call_orig();
                let _ = PostMessageW(Some(hwnd), EM_SETSEL, WPARAM(0), LPARAM(-1));
                if let Some(main_h) = main_hwnd_opt() {
                    let _ = InvalidateRect(Some(main_h), None, false);
                }
                res
            }
            WM_KILLFOCUS => {
                TL_STATE.with(|cell| {
                    if let Some(st_rc) = cell.borrow().as_ref() {
                        st_rc.borrow_mut().chrome.editing_address = false;
                    }
                });
                let res = call_orig();
                if let Some(main_h) = main_hwnd_opt() {
                    let _ = InvalidateRect(Some(main_h), None, false);
                }
                res
            }
            WM_KEYDOWN => {
                let ctrl_down = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                if wparam.0 == VK_RETURN.0 as usize {
                    let text = read_edit_text(hwnd);
                    if let Some(main_h) = main_hwnd_opt() {
                        let _ = SetFocus(Some(main_h));
                        dispatch_ui_and_run_deferred(main_h, UiEvent::SubmitAddressText(text));
                    }
                    return LRESULT(0);
                }
                if wparam.0 == VK_ESCAPE.0 as usize {
                    if let Some(main_h) = main_hwnd_opt() {
                        let _ = SetFocus(Some(main_h));
                        dispatch_ui_and_run_deferred(main_h, UiEvent::CancelAddressEdit);
                    }
                    return LRESULT(0);
                }
                if ctrl_down && wparam.0 == 'A' as usize {
                    let _ = SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return LRESULT(0);
                }
                if ctrl_down && wparam.0 == 'L' as usize {
                    let _ = SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return LRESULT(0);
                }
                // Forward global browser shortcuts (Ctrl+T/W/E/J/H/O/Comma/Shift+B) to main window
                if ctrl_down
                    && matches!(
                        wparam.0,
                        x if x == 'T' as usize
                            || x == 'W' as usize
                            || x == 'E' as usize
                            || x == 'J' as usize
                            || x == 'H' as usize
                            || x == 'O' as usize
                            || x == 'B' as usize
                            || x == 0xBCusize
                    )
                {
                    if let Some(main_h) = main_hwnd_opt() {
                        let _ = PostMessageW(Some(main_h), WM_KEYDOWN, wparam, lparam);
                    }
                    return LRESULT(0);
                }
                // Native Ctrl+C, Ctrl+V, Ctrl+X, Ctrl+Z, Shift+Arrows, Home/End handled by EDIT
                call_orig()
            }
            WM_CHAR => {
                // Suppress single-line EDIT beep for Enter, Escape, and Ctrl+A
                if matches!(wparam.0, 0x0D | 0x0A | 0x1B | 0x01) {
                    return LRESULT(0);
                }
                call_orig()
            }
            _ => call_orig(),
        }
    }

    unsafe fn create_address_edit_control(
        parent: HWND,
        hinst: windows::Win32::Foundation::HINSTANCE,
        window_width: i32,
    ) -> Option<HWND> {
        let rc = address_edit_rect(window_width);
        let style = WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | WINDOW_STYLE(ES_AUTOHSCROLL as u32 | ES_LEFT as u32);
        let edit_hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            w!(""),
            style,
            rc.left,
            rc.top,
            (rc.right - rc.left).max(40),
            (rc.bottom - rc.top).max(18),
            Some(parent),
            Some(HMENU(ID_ADDRESS_EDIT as *mut core::ffi::c_void)),
            Some(hinst),
            None,
        )
        .ok()?;

        // Apply crisp Segoe UI font
        let font_name: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
        let font = CreateFontW(
            -14,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            FONT_CHARSET(0),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(5),
            0,
            PCWSTR(font_name.as_ptr()),
        );
        if !font.is_invalid() {
            let _ = SendMessageW(
                edit_hwnd,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
            TL_EDIT_FONT.with(|c| *c.borrow_mut() = Some(font));
        }

        // Set ComCtl32 v6 cue banner (shown even when focused until user types)
        let cue: Vec<u16> = "Search or enter address (Ctrl+L)\0".encode_utf16().collect();
        let _ = SendMessageW(
            edit_hwnd,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(cue.as_ptr() as isize)),
        );

        // Subclass for Enter, Escape, Ctrl+A, focus ring, and global shortcuts
        let orig = SetWindowLongPtrW(
            edit_hwnd,
            GWLP_WNDPROC,
            edit_wnd_proc as *const () as isize,
        );
        ORIG_EDIT_WNDPROC.store(orig, Ordering::Release);
        TL_EDIT_HWND.with(|c| *c.borrow_mut() = Some(edit_hwnd));
        Some(edit_hwnd)
    }

    fn dispatch_ui_and_run_deferred(hwnd: HWND, ev: UiEvent) {
        let wants_focus_edit = matches!(ev, UiEvent::FocusAddressBar);
        let deferred = TL_STATE.with(|cell| {
            let opt = cell.borrow();
            let st_rc = opt.as_ref()?;
            let mut st = st_rc.borrow_mut();
            st.dispatch_event(ev)
        });
        if let Some(act) = deferred {
            if let Some(st_rc) = TL_STATE.with(|c| c.borrow().clone()) {
                run_deferred_actions(vec![act], &st_rc);
            }
        }
        unsafe {
            if wants_focus_edit {
                focus_address_edit();
            }
            sync_address_edit(hwnd);
        }
    }

    unsafe fn show_native_context_menu(hwnd: HWND, x: i32, y: i32) {
        let tab_idx = TL_STATE.with(|cell| {
            let opt = cell.borrow();
            let st_rc = opt.as_ref()?;
            let st = st_rc.borrow();
            if y < st.chrome.total_height() {
                match st.chrome.hit_test(&st.tabs.tabs, x, y) {
                    ChromeHit::Tab(i) | ChromeHit::CloseTab(i) => Some(i),
                    _ => None,
                }
            } else {
                None
            }
        });

        let Ok(hmenu) = CreatePopupMenu() else {
            return;
        };

        if tab_idx.is_some() {
            let _ = AppendMenuW(hmenu, MF_STRING, CMD_NEW_TAB, w!("New Tab\tCtrl+T"));
            let _ = AppendMenuW(hmenu, MF_STRING, CMD_DUPLICATE_TAB, w!("Duplicate Tab"));
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(hmenu, MF_STRING, CMD_CLOSE_TAB, w!("Close Tab\tCtrl+W"));
            let _ = AppendMenuW(hmenu, MF_STRING, CMD_CLOSE_OTHER_TABS, w!("Close Other Tabs"));
        } else {
            let _ = AppendMenuW(hmenu, MF_STRING, CMD_NEW_TAB, w!("New Tab\tCtrl+T"));
            let _ = AppendMenuW(hmenu, MF_STRING, CMD_OPEN_EPUB, w!("Open EPUB Reader\tCtrl+E"));
            let _ = AppendMenuW(hmenu, MF_STRING, CMD_OPEN_DOWNLOADS, w!("Downloads\tCtrl+J"));
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                CMD_TOGGLE_BOOKMARKS,
                w!("Toggle Bookmarks Bar\tCtrl+Shift+B"),
            );
            let _ = AppendMenuW(hmenu, MF_STRING, CMD_OPEN_SETTINGS, w!("Settings\tCtrl+,"));
            let _ = AppendMenuW(hmenu, MF_STRING, CMD_OPEN_DIAGNOSTICS, w!("Diagnostics"));
        }

        let mut pt = POINT { x, y };
        let _ = ClientToScreen(hwnd, &mut pt);
        let cmd = TrackPopupMenuEx(
            hmenu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        )
        .0 as usize;
        let _ = DestroyMenu(hmenu);

        match cmd {
            CMD_NEW_TAB => dispatch_ui_and_run_deferred(hwnd, UiEvent::NewTab),
            CMD_DUPLICATE_TAB => {
                if let Some(i) = tab_idx {
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::DuplicateTab(i));
                }
            }
            CMD_CLOSE_TAB => {
                if let Some(i) = tab_idx {
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::CloseTab(i));
                }
            }
            CMD_CLOSE_OTHER_TABS => {
                if let Some(i) = tab_idx {
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::CloseOtherTabs(i));
                }
            }
            CMD_OPEN_EPUB => {
                dispatch_ui_and_run_deferred(hwnd, UiEvent::Navigate("browso://epub".to_string()))
            }
            CMD_OPEN_DOWNLOADS => dispatch_ui_and_run_deferred(hwnd, UiEvent::OpenDownloads),
            CMD_TOGGLE_BOOKMARKS => {
                dispatch_ui_and_run_deferred(hwnd, UiEvent::ToggleBookmarksBar)
            }
            CMD_OPEN_SETTINGS => dispatch_ui_and_run_deferred(hwnd, UiEvent::OpenSettings),
            CMD_OPEN_DIAGNOSTICS => dispatch_ui_and_run_deferred(hwnd, UiEvent::OpenDiagnostics),
            _ => {}
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                let (bg_ref, fg_ref) = TL_STATE.with(|cell| {
                    let opt = cell.borrow();
                    if let Some(st_rc) = opt.as_ref() {
                        let st = st_rc.borrow();
                        let pal = ThemePalette::from_settings(&st.settings);
                        (argb_to_colorref(pal.pill_bg_argb), pal.text_colorref)
                    } else {
                        (0x002B201B, 0x00ECE8E4)
                    }
                });
                let _ = SetTextColor(hdc, COLORREF(fg_ref));
                let _ = SetBkColor(hdc, COLORREF(bg_ref));
                let brush = TL_EDIT_BRUSH.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    if let Some((cached_col, br)) = *guard {
                        if cached_col == bg_ref {
                            return br;
                        }
                        let _ = DeleteObject(br.into());
                    }
                    let br = CreateSolidBrush(COLORREF(bg_ref));
                    *guard = Some((bg_ref, br));
                    br
                });
                LRESULT(brush.0 as isize)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = windows::Win32::Foundation::RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let w_px = rc.right - rc.left;
                let h_px = rc.bottom - rc.top;
                TL_STATE.with(|cell| {
                    if let Some(st_rc) = cell.borrow().as_ref() {
                        let mut st = st_rc.borrow_mut();
                        gdiplus_paint::paint_chrome(
                            hdc,
                            w_px,
                            &st.tabs.tabs,
                            st.tabs.active,
                            &st.chrome,
                            &st.settings,
                            &st.favicons,
                        );
                        if is_native_new_tab_url(st.active_tab_url()) {
                            gdiplus_scene::paint_new_tab_scene(
                                hdc,
                                w_px,
                                h_px,
                                st.chrome.total_height(),
                                &st.settings,
                                &st.favicons,
                                st.chrome.hovered_tile,
                                st.adblock.rule_count(),
                                st.active_download_count(),
                            );
                        }
                        st.dirty.clear();
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_SIZE => {
                let width = (lparam.0 & 0xFFFF) as i16 as i32;
                let height = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                if wparam.0 == SIZE_MINIMIZED as usize {
                    let _ = KillTimer(Some(hwnd), TIMER_MAINT_ID);
                } else {
                    let _ = SetTimer(Some(hwnd), TIMER_MAINT_ID, TIMER_MAINT_MS, None);
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::Resize(width, height));
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let needs_repaint = TL_STATE.with(|cell| {
                    let opt = cell.borrow();
                    let Some(st_rc) = opt.as_ref() else {
                        return false;
                    };
                    let mut st = st_rc.borrow_mut();
                    let _ = st.dispatch_event(UiEvent::MouseMove(x, y));
                    st.dirty.full_repaint
                });
                if needs_repaint {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                show_native_context_menu(hwnd, x, y);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let (chrome_hit, scene_hit) = TL_STATE.with(|cell| {
                    let opt = cell.borrow();
                    let Some(st_rc) = opt.as_ref() else {
                        return (None, NewTabHit::None);
                    };
                    let st = st_rc.borrow();
                    if y < st.chrome.total_height() {
                        (Some(st.chrome.hit_test(&st.tabs.tabs, x, y)), NewTabHit::None)
                    } else if is_native_new_tab_url(st.active_tab_url()) {
                        (
                            None,
                            hit_test_new_tab(
                                st.chrome.width,
                                st.chrome.height,
                                st.chrome.total_height(),
                                x,
                                y,
                            ),
                        )
                    } else {
                        (None, NewTabHit::None)
                    }
                });
                match chrome_hit {
                    Some(ChromeHit::Tab(i)) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::SelectTab(i))
                    }
                    Some(ChromeHit::CloseTab(i)) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::CloseTab(i))
                    }
                    Some(ChromeHit::NewTabButton) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::NewTab)
                    }
                    Some(ChromeHit::BackButton) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::GoBack)
                    }
                    Some(ChromeHit::ForwardButton) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::GoForward)
                    }
                    Some(ChromeHit::ReloadButton) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::Reload)
                    }
                    Some(ChromeHit::HomeButton) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::OpenHome)
                    }
                    Some(ChromeHit::AddressBar) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::FocusAddressBar)
                    }
                    Some(ChromeHit::DownloadsButton) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::OpenDownloads)
                    }
                    Some(ChromeHit::OpenMediaButton) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::RequestOpenMedia)
                    }
                    Some(ChromeHit::SettingsButton) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::OpenSettings)
                    }
                    Some(ChromeHit::DiagnosticsButton) => {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::OpenDiagnostics)
                    }
                    Some(ChromeHit::Bookmark(i)) => {
                        if let Some(bm) = DEFAULT_BOOKMARKS_BAR.get(i) {
                            dispatch_ui_and_run_deferred(
                                hwnd,
                                UiEvent::Navigate(bm.url.to_string()),
                            );
                        }
                    }
                    _ => match scene_hit {
                        NewTabHit::SearchBox => {
                            dispatch_ui_and_run_deferred(hwnd, UiEvent::FocusAddressBar);
                        }
                        NewTabHit::Tile(i) => {
                            if let Some(tile) = SPEED_DIAL_TILES.get(i) {
                                dispatch_ui_and_run_deferred(
                                    hwnd,
                                    UiEvent::Navigate(tile.url.to_string()),
                                );
                            }
                        }
                        NewTabHit::None => {}
                    },
                }
                LRESULT(0)
            }
            WM_CHAR => {
                let (editing, native_active) = TL_STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map(|s| {
                            let st = s.borrow();
                            (st.chrome.editing_address, st.chrome.native_edit_active)
                        })
                        .unwrap_or((false, false))
                });
                if editing && !native_active {
                    if let Some(ch) = char::from_u32(wparam.0 as u32) {
                        if !ch.is_control() {
                            dispatch_ui_and_run_deferred(hwnd, UiEvent::AddressChar(ch));
                            return LRESULT(0);
                        }
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_KEYDOWN => {
                let ctrl_down = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let shift_down = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                if ctrl_down && wparam.0 == 'L' as usize {
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::FocusAddressBar);
                    return LRESULT(0);
                }
                if ctrl_down && shift_down && wparam.0 == 'B' as usize {
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::ToggleBookmarksBar);
                    return LRESULT(0);
                }
                if ctrl_down && wparam.0 == 'E' as usize {
                    dispatch_ui_and_run_deferred(
                        hwnd,
                        UiEvent::Navigate("browso://epub".to_string()),
                    );
                    return LRESULT(0);
                }
                if ctrl_down && wparam.0 == 'W' as usize {
                    let active_idx = TL_STATE.with(|cell| {
                        cell.borrow().as_ref().map(|s| s.borrow().tabs.active).unwrap_or(0)
                    });
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::CloseTab(active_idx));
                    return LRESULT(0);
                }
                if ctrl_down && wparam.0 == 'O' as usize {
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::RequestOpenMedia);
                    return LRESULT(0);
                }
                if ctrl_down && wparam.0 == 'J' as usize {
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::OpenDownloads);
                    return LRESULT(0);
                }
                if ctrl_down && wparam.0 == 0xBCusize {
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::OpenSettings);
                    return LRESULT(0);
                }
                if ctrl_down && wparam.0 == 'T' as usize {
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::NewTab);
                    return LRESULT(0);
                }
                if ctrl_down && wparam.0 == 'H' as usize {
                    dispatch_ui_and_run_deferred(
                        hwnd,
                        UiEvent::Navigate("browso://history".to_string()),
                    );
                    return LRESULT(0);
                }
                if ctrl_down && shift_down && wparam.0 == 'O' as usize {
                    dispatch_ui_and_run_deferred(
                        hwnd,
                        UiEvent::Navigate("browso://bookmarks".to_string()),
                    );
                    return LRESULT(0);
                }
                let (editing, native_active) = TL_STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map(|s| {
                            let st = s.borrow();
                            (st.chrome.editing_address, st.chrome.native_edit_active)
                        })
                        .unwrap_or((false, false))
                });
                if editing && !native_active {
                    if wparam.0 == VK_RETURN.0 as usize {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::SubmitAddressBar);
                        return LRESULT(0);
                    }
                    if wparam.0 == VK_BACK.0 as usize {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::AddressBackspace);
                        return LRESULT(0);
                    }
                    if wparam.0 == VK_ESCAPE.0 as usize {
                        dispatch_ui_and_run_deferred(hwnd, UiEvent::CancelAddressEdit);
                        return LRESULT(0);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wparam.0 as *mut core::ffi::c_void);
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                let mut paths = Vec::with_capacity(count as usize);
                for i in 0..count {
                    let len = DragQueryFileW(hdrop, i, None) as usize;
                    if len > 0 {
                        let mut buf = vec![0u16; len + 1];
                        DragQueryFileW(hdrop, i, Some(&mut buf));
                        if let Ok(s) = String::from_utf16(&buf[..len]) {
                            paths.push(PathBuf::from(s));
                        }
                    }
                }
                DragFinish(hdrop);
                if !paths.is_empty() {
                    dispatch_ui_and_run_deferred(hwnd, UiEvent::OpenMediaFiles(paths));
                }
                LRESULT(0)
            }
            WM_APP_WORKER_DONE => {
                let deferred = TL_STATE.with(|s_cell| {
                    TL_RX.with(|r_cell| {
                        TL_WAKEUP.with(|w_cell| {
                            if let (Some(st), Some(rx), Some(wk)) = (
                                s_cell.borrow().as_ref(),
                                r_cell.borrow().as_ref(),
                                w_cell.borrow().as_ref(),
                            ) {
                                drain_worker_events(rx, wk, st).1
                            } else {
                                Vec::new()
                            }
                        })
                    })
                });
                if let Some(st_rc) = TL_STATE.with(|c| c.borrow().clone()) {
                    run_deferred_actions(deferred, &st_rc);
                }
                sync_address_edit(hwnd);
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == TIMER_MAINT_ID {
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    TL_STATE.with(|cell| {
                        if let Some(st_rc) = cell.borrow().as_ref() {
                            let mut st = st_rc.borrow_mut();
                            let burn = st.settings.burn_min;
                            st.tabs.burn_expired_ember_tabs(now_ms, burn);
                        }
                    });
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                let active = (wparam.0 & 0xFFFF) != 0;
                TL_STATE.with(|cell| {
                    if let Some(st_rc) = cell.borrow().as_ref() {
                        st_rc.borrow_mut().chrome.focused = active;
                    }
                });
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = KillTimer(Some(hwnd), TIMER_MAINT_ID);
                TL_EDIT_HWND.with(|c| *c.borrow_mut() = None);
                ORIG_EDIT_WNDPROC.store(0, Ordering::Release);
                TL_EDIT_FONT.with(|c| {
                    if let Some(f) = c.borrow_mut().take() {
                        let _ = DeleteObject(f.into());
                    }
                });
                TL_EDIT_BRUSH.with(|c| {
                    if let Some((_, br)) = c.borrow_mut().take() {
                        let _ = DeleteObject(br.into());
                    }
                });
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn run_window_loop(
        boot: Instant,
        state: &Rc<RefCell<AppState>>,
        rx: Receiver<WorkerEvent>,
        wakeup: CoalescedWakeup,
    ) {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let icc = INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_STANDARD_CLASSES,
            };
            let _ = InitCommonControlsEx(&icc);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let _gdiplus = gdiplus_paint::GdiPlusToken::startup();

        TL_STATE.with(|c| *c.borrow_mut() = Some(Rc::clone(state)));
        TL_RX.with(|c| *c.borrow_mut() = Some(rx));
        TL_WAKEUP.with(|c| *c.borrow_mut() = Some(wakeup));

        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class_name = w!("BrowsoMainWindowClass");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let (x, y, w_px, h_px, profile_dir) = {
                let st = state.borrow();
                (
                    st.window.x,
                    st.window.y,
                    st.window.width.max(480),
                    st.window.height.max(360),
                    st.profile_dir.clone(),
                )
            };

            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class_name,
                w!("Browso"),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                x,
                y,
                w_px,
                h_px,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW failed");

            MAIN_HWND.store(hwnd.0 as isize, Ordering::Release);
            DragAcceptFiles(hwnd, true);

            // Create native Win32 EDIT omnibox with selection, copy/paste, and ComCtl32 v6 cue banner
            let native_edit_ok = create_address_edit_control(hwnd, hinst.into(), w_px).is_some();

            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetTimer(Some(hwnd), TIMER_MAINT_ID, TIMER_MAINT_MS, None);

            // Record T+0ms -> shell window paint milestone, then attach WebView2 asynchronously
            {
                let mut st = state.borrow_mut();
                st.chrome.native_edit_active = native_edit_ok;
                st.telemetry
                    .set_startup_to_shell_paint_ms(boot.elapsed().as_millis() as u64);
                st.webview.attach_to_hwnd(hwnd, &profile_dir, w_px, h_px);
                let _ = st.dispatch_event(UiEvent::StartupComplete);
            }
            sync_address_edit(hwnd);

            // Blocking Win32 message loop (0% idle CPU when unfocused)
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            MAIN_HWND.store(0, Ordering::Release);
            CoUninitialize();
        }

        TL_STATE.with(|c| *c.borrow_mut() = None);
        TL_RX.with(|c| *c.borrow_mut() = None);
        TL_WAKEUP.with(|c| *c.borrow_mut() = None);
    }
}

fn main() {
    let boot = Instant::now();
    let args = LaunchArgs::parse(std::env::args().skip(1));
    let resolver = ProfileResolver::new(args.profile.as_deref());
    let profile_dir = resolver.resolve_profile_dir();
    let _ = std::fs::create_dir_all(&profile_dir);

    #[cfg(target_os = "windows")]
    let _mutex_guard = if !args.private {
        match platform_win::ProfileMutex::acquire(&profile_dir.to_string_lossy()) {
            Some(g) => Some(g),
            None => return,
        }
    } else {
        None
    };

    let (window, settings, restored_downloads) = load_minimal_startup_state(&profile_dir);
    let telemetry = Telemetry::new();
    let (tx, rx) = ComputePool::create_channel();
    let wakeup = CoalescedWakeup::new(Arc::new(FnWakeup(|| {
        #[cfg(target_os = "windows")]
        platform_win::post_worker_done_wakeup();
    })));
    let pool = Arc::new(ComputePool::new(tx.clone(), wakeup.clone()));
    let persist = PersistWorker::start(profile_dir.clone());

    let mut tabs = TabManager::new();
    let kind = if args.private { TabKind::Private } else { TabKind::Normal };
    if args.urls.is_empty() {
        tabs.open_tab("browso://home", kind);
    } else {
        for u in &args.urls {
            tabs.open_tab(u, kind);
        }
    }

    let shared = WebViewShared::new(
        generate_session_nonce(),
        settings.adblock,
        telemetry.clone(),
        tx.clone(),
        wakeup.clone(),
    );
    let download_mgr = DownloadManager::new(tx.clone(), wakeup.clone());
    let state = Rc::new(RefCell::new(AppState::new(
        profile_dir,
        window,
        settings,
        tabs,
        FilterEngine::new(),
        restored_downloads,
        download_mgr,
        persist.handle(),
        telemetry.clone(),
        WebViewHost::new(shared),
    )));

    // Hydrate bookmarks, history, notes, DPAPI vault, extensions, OAuth session, and favicons
    {
        let mut st = state.borrow_mut();
        st.set_compute_pool(Arc::clone(&pool));
        if !args.private {
            let dir = st.profile_dir.clone();
            st.bookmarks = load_or_quarantine::<BookmarksState>(&dir.join("bookmarks.json"));
            st.history = load_or_quarantine::<HistoryState>(&dir.join("history.json"));
            st.notes = load_or_quarantine::<NotesState>(&dir.join("notes.json"));
            st.passwords = load_or_quarantine::<PasswordsState>(&dir.join("passwords.json"));
            st.extensions = load_or_quarantine::<ExtensionsState>(&dir.join("extensions.json"));
            let sess = load_or_quarantine::<OAuthSession>(&dir.join("oauth_session.json"));
            if !sess.email.is_empty() {
                st.oauth_session = Some(sess);
            }
            st.restore_downloads_on_startup();
        }
    }

    // Off-thread EasyList/EasyPrivacy bundle compilation on Lane 2 immediately after shell boot
    pool.spawn(JobPriority::Normal, |tx, wk| {
        let engine = compile_embedded_adblock_engine();
        let _ = tx.send(WorkerEvent::AdblockCompiled(Arc::new(engine)));
        wk.signal();
    });

    #[cfg(target_os = "windows")]
    platform_win::run_window_loop(boot, &state, rx, wakeup);

    #[cfg(not(target_os = "windows"))]
    {
        telemetry.set_startup_to_shell_paint_ms(boot.elapsed().as_millis() as u64);
        std::thread::sleep(Duration::from_millis(50));
        let (_, deferred) = drain_worker_events(&rx, &wakeup, &state);
        run_deferred_actions(deferred, &state);
    }

    // Pause active WinHTTP downloads cleanly (preserving .part files & checkpoints), then flush Lane 1
    state.borrow_mut().pause_active_downloads_for_shutdown();
    let (win_bytes, set_bytes, dl_bytes) = {
        let st = state.borrow();
        (
            serde_json::to_vec(&st.window).unwrap_or_default(),
            serde_json::to_vec(&st.settings).unwrap_or_default(),
            serde_json::to_vec(&st.downloads.to_persisted_state()).unwrap_or_default(),
        )
    };
    persist.enqueue_immediate(StoreKind::Window, win_bytes);
    persist.enqueue_immediate(StoreKind::Settings, set_bytes);
    persist.enqueue_immediate(StoreKind::DownloadsQueue, dl_bytes);
    drop(state);
    drop(pool);
    persist.flush_and_shutdown(Duration::from_millis(1500));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_flags_and_urls() {
        let a = LaunchArgs::parse(["--private", "--profile=dev", "https://example.com"]);
        assert!(a.private);
        assert_eq!(a.profile.as_deref(), Some("dev"));
        assert_eq!(a.urls, vec!["https://example.com"]);
    }

    #[test]
    fn compiles_embedded_easylist_and_popup_bundle() {
        let eng = compile_embedded_adblock_engine();
        assert!(
            eng.rule_count() > 50_000,
            "expected >50k EasyList domains, got {}",
            eng.rule_count()
        );
        assert!(eng.should_block("https://doubleclick.net/ad.js"));
    }
}
