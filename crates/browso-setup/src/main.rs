#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod work;

use std::path::PathBuf;
use std::process::ExitCode;

static EMBEDDED_BROWSO_EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/embedded_browso.bin"));

#[derive(Debug, Clone, PartialEq, Eq)]
enum SetupMode {
    Install { source: Option<PathBuf> },
    Update { source: Option<PathBuf> },
    Uninstall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SetupArgs {
    mode: SetupMode,
    install_dir: PathBuf,
    silent: bool,
}

impl SetupArgs {
    fn parse<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut mode = SetupMode::Install { source: None };
        let mut install_dir = work::default_install_dir();
        let mut silent = false;

        for raw in args.into_iter().map(Into::into) {
            if raw == "--silent" || raw == "/S" {
                silent = true;
            } else if raw == "--uninstall" {
                mode = SetupMode::Uninstall;
            } else if raw == "--update" {
                mode = SetupMode::Update { source: None };
            } else if let Some(src) = raw.strip_prefix("--update=") {
                mode = SetupMode::Update { source: Some(PathBuf::from(src)) };
            } else if let Some(src) = raw.strip_prefix("--install=") {
                mode = SetupMode::Install { source: Some(PathBuf::from(src)) };
            } else if let Some(dir) = raw.strip_prefix("--dir=") {
                if !dir.trim().is_empty() {
                    install_dir = PathBuf::from(dir.trim());
                }
            }
        }
        Self { mode, install_dir, silent }
    }
}

fn load_payload_bytes(explicit: Option<PathBuf>) -> Result<Vec<u8>, String> {
    if let Some(p) = explicit {
        return std::fs::read(&p)
            .map_err(|e| format!("failed to read {}: {e}", p.display()));
    }
    if !EMBEDDED_BROWSO_EXE.is_empty() {
        return Ok(EMBEDDED_BROWSO_EXE.to_vec());
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let sibling = exe_dir.join("Browso.exe");
    if sibling.exists() {
        return std::fs::read(&sibling)
            .map_err(|e| format!("failed to read {}: {e}", sibling.display()));
    }
    Err(format!(
        "Browso.exe payload not embedded or found at {}; pass --install=<path>",
        sibling.display()
    ))
}

fn run_cli(args: SetupArgs) -> Result<(), String> {
    match args.mode {
        SetupMode::Uninstall => {
            work::uninstall(&args.install_dir)
                .map_err(|e| format!("uninstall failed in {}: {e}", args.install_dir.display()))?;
            println!("Uninstalled Browso from {}", args.install_dir.display());
            Ok(())
        }
        SetupMode::Install { source } | SetupMode::Update { source } => {
            let bytes = load_payload_bytes(source)?;
            work::atomic_update_binary(&args.install_dir, &bytes).map_err(|e| {
                format!("atomic binary swap failed in {}: {e}", args.install_dir.display())
            })?;
            work::install_windows_integration(&args.install_dir);
            println!(
                "Installed Browso atomically into {}",
                args.install_dir.display()
            );
            Ok(())
        }
    }
}

#[cfg(target_os = "windows")]
mod gui_win {
    use super::*;
    use std::cell::RefCell;
    use std::process::Command;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, DeleteDC, FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY,
        DeleteObject, DrawTextW, EndPaint, InvalidateRect, SelectObject, SetBkMode, SetTextColor,
        DT_CENTER, DT_SINGLELINE, DT_VCENTER, HDC, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
    };
    use windows::Win32::Graphics::GdiPlus::{
        FillModeAlternate, GdipAddPathArcI, GdipClosePathFigure, GdipCreateFromHDC,
        GdipCreateLineBrushFromRectI, GdipCreatePath, GdipCreateSolidFill, GdipDeleteBrush,
        GdipDeleteGraphics, GdipDeletePath, GdipFillEllipseI, GdipFillPath, GdipFillRectangleI,
        GdipSetSmoothingMode, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpBrush,
        GpGraphics, GpLineGradient, GpPath, GpSolidFill, Rect, LinearGradientModeVertical,
        SmoothingModeAntiAlias, WrapModeTileFlipXY,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW,
        GetSystemMetrics, KillTimer, PostQuitMessage, RegisterClassExW, SetTimer, ShowWindow,
        TranslateMessage, CS_HREDRAW, CS_VREDRAW, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW,
        WINDOW_EX_STYLE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT,
        WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    };

    const WIN_W: i32 = 560;
    const WIN_H: i32 = 380;
    const TIMER_ANIM_ID: usize = 1;

    #[derive(Clone)]
    struct InstallProgress {
        stage: String,
        target_pct: f32,
        done: bool,
        error: Option<String>,
    }

    struct GuiState {
        args: SetupArgs,
        started_at: Instant,
        started_install: bool,
        display_pct: f32,
        hover_btn: bool,
        progress: Arc<Mutex<InstallProgress>>,
    }

    thread_local! {
        static TL_GUI: RefCell<Option<GuiState>> = const { RefCell::new(None) };
    }

    fn btn_rect(w: i32, h: i32) -> (i32, i32, i32, i32) {
        let bw = 200;
        let bh = 42;
        ((w - bw) / 2, h - 76, bw, bh)
    }

    fn in_rect(x: i32, y: i32, r: (i32, i32, i32, i32)) -> bool {
        x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
    }

    fn start_background_install(state: &mut GuiState) {
        if state.started_install {
            return;
        }
        state.started_install = true;
        let prog = Arc::clone(&state.progress);
        let args = state.args.clone();
        std::thread::spawn(move || {
            let set_stage = |stage: &str, pct: f32| {
                if let Ok(mut g) = prog.lock() {
                    g.stage = stage.to_string();
                    g.target_pct = pct;
                }
            };
            match args.mode {
                SetupMode::Uninstall => {
                    set_stage("Removing Browso and shortcuts...", 50.0);
                    match work::uninstall(&args.install_dir) {
                        Ok(()) => {
                            if let Ok(mut g) = prog.lock() {
                                g.stage = "Browso has been uninstalled.".into();
                                g.target_pct = 100.0;
                                g.done = true;
                            }
                        }
                        Err(e) => {
                            if let Ok(mut g) = prog.lock() {
                                g.error = Some(e.to_string());
                                g.done = true;
                            }
                        }
                    }
                }
                SetupMode::Install { source } | SetupMode::Update { source } => {
                    set_stage("Preparing Browso package...", 25.0);
                    match load_payload_bytes(source) {
                        Ok(bytes) => {
                            set_stage("Installing Browso.exe...", 65.0);
                            match work::atomic_update_binary(&args.install_dir, &bytes) {
                                Ok(()) => {
                                    set_stage("Creating shortcuts & registering...", 88.0);
                                    work::install_windows_integration(&args.install_dir);
                                    if let Ok(mut g) = prog.lock() {
                                        g.stage = "Browso is ready to browse.".into();
                                        g.target_pct = 100.0;
                                        g.done = true;
                                    }
                                }
                                Err(e) => {
                                    if let Ok(mut g) = prog.lock() {
                                        g.error = Some(format!("Install failed: {e}"));
                                        g.done = true;
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            if let Ok(mut g) = prog.lock() {
                                g.error = Some(e);
                                g.done = true;
                            }
                        }
                    }
                }
            }
        });
    }

    unsafe fn fill_round_rect(
        g: *mut GpGraphics,
        argb: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
    ) {
        if w <= 0 || h <= 0 {
            return;
        }
        let r = radius.min(w / 2).min(h / 2).max(1);
        let d = r * 2;
        let mut path: *mut GpPath = std::ptr::null_mut();
        if GdipCreatePath(FillModeAlternate, &mut path).0 != 0 || path.is_null() {
            return;
        }
        let _ = GdipAddPathArcI(path, x, y, d, d, 180.0, 90.0);
        let _ = GdipAddPathArcI(path, x + w - d, y, d, d, 270.0, 90.0);
        let _ = GdipAddPathArcI(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        let _ = GdipAddPathArcI(path, x, y + h - d, d, d, 90.0, 90.0);
        let _ = GdipClosePathFigure(path);

        let mut brush: *mut GpSolidFill = std::ptr::null_mut();
        if GdipCreateSolidFill(argb, &mut brush).0 == 0 && !brush.is_null() {
            let _ = GdipFillPath(g, brush as *mut GpBrush, path);
            let _ = GdipDeleteBrush(brush as *mut GpBrush);
        }
        let _ = GdipDeletePath(path);
    }

    unsafe fn draw_center(hdc: HDC, text: &str, left: i32, top: i32, right: i32, bottom: i32) {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT { left, top, right, bottom };
        let _ = DrawTextW(hdc, &mut wide, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }

    unsafe fn paint_installer(hdc: HDC, w: i32, h: i32, gui: &GuiState) {
        let mem_dc = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, bmp.into());

        let t = gui.started_at.elapsed().as_secs_f32();
        let pulse = (t * 2.2).sin() * 0.5 + 0.5;
        let prog_snap = gui.progress.lock().map(|g| g.clone()).unwrap_or(InstallProgress {
            stage: "Ready to install Browso 1.0.0".into(),
            target_pct: 0.0,
            done: false,
            error: None,
        });

        let mut g: *mut GpGraphics = std::ptr::null_mut();
        if GdipCreateFromHDC(mem_dc, &mut g).0 == 0 && !g.is_null() {
            let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);

            // 1. Sleek Apple-dark vertical backdrop
            let bg_rect = Rect { X: 0, Y: 0, Width: w, Height: h };
            let mut grad: *mut GpLineGradient = std::ptr::null_mut();
            if GdipCreateLineBrushFromRectI(
                &bg_rect,
                0xFF0A0F1A,
                0xFF141B2D,
                LinearGradientModeVertical,
                WrapModeTileFlipXY,
                &mut grad,
            )
            .0 == 0
                && !grad.is_null()
            {
                let _ = GdipFillRectangleI(g, grad as *mut GpBrush, 0, 0, w, h);
                let _ = GdipDeleteBrush(grad as *mut GpBrush);
            }

            // 2. Animated breathing ambient glow orb behind wordmark
            let orb_r = (72.0 + pulse * 14.0) as i32;
            let orb_alpha = (28.0 + pulse * 24.0) as u32;
            let mut orb_brush: *mut GpSolidFill = std::ptr::null_mut();
            if GdipCreateSolidFill((orb_alpha << 24) | 0x003B82F6, &mut orb_brush).0 == 0
                && !orb_brush.is_null()
            {
                let _ = GdipFillEllipseI(
                    g,
                    orb_brush as *mut GpBrush,
                    w / 2 - orb_r,
                    48 - orb_r / 2,
                    orb_r * 2,
                    orb_r * 2,
                );
                let _ = GdipDeleteBrush(orb_brush as *mut GpBrush);
            }

            // 3. Progress bar track + animated fill
            let bar_x = 64;
            let bar_y = 216;
            let bar_w = w - 128;
            let bar_h = 10;
            fill_round_rect(g, 0xFF1F2937, bar_x, bar_y, bar_w, bar_h, 5);
            let fill_w = ((bar_w as f32) * (gui.display_pct / 100.0)).round() as i32;
            if fill_w > 4 {
                let fill_col = if prog_snap.error.is_some() {
                    0xFFEF4444
                } else if prog_snap.done {
                    0xFF10B981
                } else {
                    0xFF3B82F6
                };
                fill_round_rect(g, fill_col, bar_x, bar_y, fill_w, bar_h, 5);
            }

            // 4. Primary rounded pill button
            let (bx, by, bw, bh) = btn_rect(w, h);
            let btn_col = if gui.started_install && !prog_snap.done {
                0xFF273244
            } else if gui.hover_btn {
                0xFF2563EB
            } else {
                0xFF3B82F6
            };
            fill_round_rect(g, btn_col, bx, by, bw, bh, 21);

            let _ = GdipDeleteGraphics(g);
        }

        // 5. Crisp Segoe UI typography
        let font_name: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
        let title_font = CreateFontW(-34, 0, 0, 0, 600, 0, 0, 0, FONT_CHARSET(0), FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), FONT_QUALITY(5), 0, PCWSTR(font_name.as_ptr()));
        let sub_font = CreateFontW(-14, 0, 0, 0, 400, 0, 0, 0, FONT_CHARSET(0), FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), FONT_QUALITY(5), 0, PCWSTR(font_name.as_ptr()));
        let btn_font = CreateFontW(-15, 0, 0, 0, 600, 0, 0, 0, FONT_CHARSET(0), FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), FONT_QUALITY(5), 0, PCWSTR(font_name.as_ptr()));

        let _ = SetBkMode(mem_dc, TRANSPARENT);
        let old_font = SelectObject(mem_dc, title_font.into());
        let _ = SetTextColor(mem_dc, COLORREF(0x00F8FAFC));
        draw_center(mem_dc, "Browso", 0, 62, w, 114);

        let _ = SelectObject(mem_dc, sub_font.into());
        let _ = SetTextColor(mem_dc, COLORREF(0x0094A3B8));
        draw_center(mem_dc, "Fast. Private. Native for Windows.", 24, 118, w - 24, 144);

        let status_line = prog_snap
            .error
            .as_deref()
            .unwrap_or(&prog_snap.stage);
        let _ = SetTextColor(
            mem_dc,
            COLORREF(if prog_snap.error.is_some() { 0x006868F8 } else { 0x00E2E8F0 }),
        );
        draw_center(mem_dc, status_line, 32, 180, w - 32, 206);

        let (bx, by, bw, bh) = btn_rect(w, h);
        let btn_label = if !gui.started_install {
            if matches!(gui.args.mode, SetupMode::Uninstall) {
                "Uninstall Browso"
            } else {
                "Install Browso"
            }
        } else if !prog_snap.done {
            "Installing..."
        } else if prog_snap.error.is_some() || matches!(gui.args.mode, SetupMode::Uninstall) {
            "Close"
        } else {
            "Launch Browso"
        };
        let _ = SelectObject(mem_dc, btn_font.into());
        let _ = SetTextColor(mem_dc, COLORREF(0x00FFFFFF));
        draw_center(mem_dc, btn_label, bx, by, bx + bw, by + bh);

        let _ = SelectObject(mem_dc, old_font);
        let _ = DeleteObject(title_font.into());
        let _ = DeleteObject(sub_font.into());
        let _ = DeleteObject(btn_font.into());

        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
        let _ = SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
    }

    unsafe extern "system" fn setup_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                TL_GUI.with(|cell| {
                    if let Some(gui) = cell.borrow_mut().as_mut() {
                        if let Ok(prog) = gui.progress.lock() {
                            let target = prog.target_pct;
                            gui.display_pct += (target - gui.display_pct) * 0.14;
                            if (target - gui.display_pct).abs() < 0.25 {
                                gui.display_pct = target;
                            }
                        }
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let hit = in_rect(x, y, btn_rect(rc.right - rc.left, rc.bottom - rc.top));
                TL_GUI.with(|cell| {
                    if let Some(gui) = cell.borrow_mut().as_mut() {
                        gui.hover_btn = hit;
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                if in_rect(x, y, btn_rect(rc.right - rc.left, rc.bottom - rc.top)) {
                    let mut should_close = false;
                    let mut launch_exe: Option<PathBuf> = None;
                    TL_GUI.with(|cell| {
                        if let Some(gui) = cell.borrow_mut().as_mut() {
                            if !gui.started_install {
                                start_background_install(gui);
                            } else if let Ok(prog) = gui.progress.lock() {
                                if prog.done {
                                    if prog.error.is_none()
                                        && !matches!(gui.args.mode, SetupMode::Uninstall)
                                    {
                                        launch_exe = Some(gui.args.install_dir.join("Browso.exe"));
                                    }
                                    should_close = true;
                                }
                            }
                        }
                    });
                    if let Some(exe) = launch_exe {
                        let _ = Command::new(exe).spawn();
                    }
                    if should_close {
                        PostQuitMessage(0);
                    }
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                TL_GUI.with(|cell| {
                    if let Some(gui) = cell.borrow().as_ref() {
                        paint_installer(hdc, rc.right - rc.left, rc.bottom - rc.top, gui);
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = KillTimer(Some(hwnd), TIMER_ANIM_ID);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn run_animated_gui(args: SetupArgs) -> Result<(), String> {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let mut gdiplus_token = 0usize;
        let gdi_in = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        let gdi_ok = unsafe { GdiplusStartup(&mut gdiplus_token, &gdi_in, std::ptr::null_mut()) }.0 == 0;

        let init_stage = format!("Install to {}", args.install_dir.display());
        TL_GUI.with(|c| {
            *c.borrow_mut() = Some(GuiState {
                args,
                started_at: Instant::now(),
                started_install: false,
                display_pct: 0.0,
                hover_btn: false,
                progress: Arc::new(Mutex::new(InstallProgress {
                    stage: init_stage,
                    target_pct: 0.0,
                    done: false,
                    error: None,
                })),
            });
        });

        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let cls = w!("BrowsoSetupWindowClass");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(setup_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: cls,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let sw = GetSystemMetrics(SM_CXSCREEN);
            let sh = GetSystemMetrics(SM_CYSCREEN);
            let x = ((sw - WIN_W) / 2).max(40);
            let y = ((sh - WIN_H) / 2).max(40);

            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                cls,
                w!("Browso Setup"),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                x,
                y,
                WIN_W,
                WIN_H,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetTimer(Some(hwnd), TIMER_ANIM_ID, 16, None);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            CoUninitialize();
        }

        TL_GUI.with(|c| *c.borrow_mut() = None);
        if gdi_ok {
            unsafe { GdiplusShutdown(gdiplus_token) };
        }
        Ok(())
    }
}

fn main() -> ExitCode {
    let args = SetupArgs::parse(std::env::args().skip(1));
    #[cfg(target_os = "windows")]
    let res = if args.silent {
        run_cli(args)
    } else {
        gui_win::run_animated_gui(args)
    };
    #[cfg(not(target_os = "windows"))]
    let res = run_cli(args);

    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("browso-setup error: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_install_update_uninstall_and_silent_flags() {
        let u = SetupArgs::parse(["--uninstall", "--silent", "--dir=/tmp/b"]);
        assert_eq!(u.mode, SetupMode::Uninstall);
        assert!(u.silent);
        assert_eq!(u.install_dir, PathBuf::from("/tmp/b"));

        let up = SetupArgs::parse(["--update=/tmp/Browso.exe", "--dir=/tmp/b"]);
        assert_eq!(
            up.mode,
            SetupMode::Update { source: Some(PathBuf::from("/tmp/Browso.exe")) }
        );
    }

    #[test]
    fn end_to_end_install_and_uninstall_via_cli() {
        let root = std::env::temp_dir().join(format!("browso_setup_cli_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        let src = root.join("Browso.exe");
        let target_dir = root.join("installed");
        std::fs::write(&src, b"PE_BINARY_PAYLOAD").unwrap();

        run_cli(SetupArgs {
            mode: SetupMode::Install { source: Some(src.clone()) },
            install_dir: target_dir.clone(),
            silent: true,
        })
        .unwrap();
        assert_eq!(std::fs::read(target_dir.join("Browso.exe")).unwrap(), b"PE_BINARY_PAYLOAD");

        run_cli(SetupArgs {
            mode: SetupMode::Uninstall,
            install_dir: target_dir.clone(),
            silent: true,
        })
        .unwrap();
        assert!(!target_dir.join("Browso.exe").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
