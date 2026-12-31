//! Native Win32/GDI+ double-buffered tab bar, navigation toolbar (Back/Forward/Reload/Home,
//! editable address bar, live download indicator, action pills), and optional bookmarks bar
//! with real cached site favicons painted directly on tabs and bookmark pills.

use browso_core::model::Settings;

use crate::state::tabs::Tab;
use crate::ui::favicon::FaviconCache;
use crate::ui::theme::ThemePalette;

/// Logical pixel heights of the native top chrome rows.
pub const TAB_BAR_HEIGHT: i32 = 38;
pub const TOOLBAR_HEIGHT: i32 = 42;
pub const BOOKMARKS_BAR_HEIGHT: i32 = 30;
pub const CHROME_HEIGHT: i32 = TAB_BAR_HEIGHT + TOOLBAR_HEIGHT;

pub const fn chrome_height(show_bookmarks_bar: bool) -> i32 {
    if show_bookmarks_bar {
        TAB_BAR_HEIGHT + TOOLBAR_HEIGHT + BOOKMARKS_BAR_HEIGHT
    } else {
        CHROME_HEIGHT
    }
}

pub struct BookmarkBarItem {
    pub label: &'static str,
    pub url: &'static str,
}

pub const DEFAULT_BOOKMARKS_BAR: &[BookmarkBarItem] = &[
    BookmarkBarItem { label: "Google", url: "https://www.google.com" },
    BookmarkBarItem { label: "YouTube", url: "https://www.youtube.com" },
    BookmarkBarItem { label: "GitHub", url: "https://github.com" },
    BookmarkBarItem { label: "Wikipedia", url: "https://www.wikipedia.org" },
    BookmarkBarItem { label: "EPUB", url: "browso://epub" },
    BookmarkBarItem { label: "Downloads", url: "browso://downloads" },
    BookmarkBarItem { label: "Home", url: "browso://home" },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeHit {
    None,
    Tab(usize),
    CloseTab(usize),
    NewTabButton,
    BackButton,
    ForwardButton,
    ReloadButton,
    HomeButton,
    AddressBar,
    DownloadsButton,
    OpenMediaButton,
    SettingsButton,
    DiagnosticsButton,
    Bookmark(usize),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

#[derive(Debug, Default)]
pub struct ChromeState {
    pub address_text: String,
    pub editing_address: bool,
    pub focused: bool,
    pub hovered_tab: Option<usize>,
    pub hovered_tile: Option<usize>,
    pub width: i32,
    pub height: i32,
    pub show_bookmarks_bar: bool,
    pub active_dl_pct: Option<u8>,
    pub native_edit_active: bool,
}

impl ChromeState {
    pub fn total_height(&self) -> i32 {
        chrome_height(self.show_bookmarks_bar)
    }

    pub fn begin_address_edit(&mut self) {
        self.editing_address = true;
    }

    pub fn push_address_char(&mut self, ch: char) {
        if !self.editing_address {
            self.editing_address = true;
        }
        if !ch.is_control() && self.address_text.len() < 2048 {
            self.address_text.push(ch);
        }
    }

    pub fn backspace_address(&mut self) {
        if self.editing_address {
            self.address_text.pop();
        }
    }

    pub fn cancel_address_edit(&mut self, current_url: &str) {
        self.editing_address = false;
        self.address_text = current_url.to_string();
    }

    /// Computes deterministic hit-test regions for the top chrome.
    pub fn hit_test(&self, tabs: &[Tab], x: i32, y: i32) -> ChromeHit {
        let total_h = self.total_height();
        if y < 0 || y >= total_h {
            return ChromeHit::None;
        }

        // Row 1: Tab strip
        if y < TAB_BAR_HEIGHT {
            let tab_w = compute_tab_width(self.width, tabs.len());
            let mut cursor_x = 8;
            for (idx, _tab) in tabs.iter().enumerate() {
                let tab_rect = RectI {
                    left: cursor_x,
                    top: 6,
                    right: cursor_x + tab_w,
                    bottom: TAB_BAR_HEIGHT,
                };
                let close_rect = RectI {
                    left: tab_rect.right - 24,
                    top: 10,
                    right: tab_rect.right - 6,
                    bottom: TAB_BAR_HEIGHT - 6,
                };
                if close_rect.contains(x, y) {
                    return ChromeHit::CloseTab(idx);
                }
                if tab_rect.contains(x, y) {
                    return ChromeHit::Tab(idx);
                }
                cursor_x += tab_w + 4;
            }
            let plus_rect = RectI {
                left: cursor_x + 2,
                top: 8,
                right: cursor_x + 30,
                bottom: TAB_BAR_HEIGHT - 4,
            };
            if plus_rect.contains(x, y) {
                return ChromeHit::NewTabButton;
            }
            return ChromeHit::None;
        }

        // Row 2: Navigation + Address Bar + Right Action Pills
        if y < CHROME_HEIGHT {
            let btn_top = TAB_BAR_HEIGHT + 6;
            let btn_bot = CHROME_HEIGHT - 6;
            let nav_buttons = [
                (8, 38, ChromeHit::BackButton),
                (42, 72, ChromeHit::ForwardButton),
                (76, 106, ChromeHit::ReloadButton),
                (110, 140, ChromeHit::HomeButton),
            ];
            for (left, right, hit) in nav_buttons {
                if (RectI { left, top: btn_top, right, bottom: btn_bot }).contains(x, y) {
                    return hit;
                }
            }

            let dl_left = (self.width - 332).max(240);
            let dl_btn = RectI { left: dl_left, top: btn_top, right: dl_left + 74, bottom: btn_bot };
            if dl_btn.contains(x, y) {
                return ChromeHit::DownloadsButton;
            }
            let media_btn = RectI { left: dl_left + 80, top: btn_top, right: dl_left + 158, bottom: btn_bot };
            if media_btn.contains(x, y) {
                return ChromeHit::OpenMediaButton;
            }
            let set_btn = RectI { left: dl_left + 164, top: btn_top, right: dl_left + 234, bottom: btn_bot };
            if set_btn.contains(x, y) {
                return ChromeHit::SettingsButton;
            }
            let diag_btn = RectI { left: dl_left + 240, top: btn_top, right: dl_left + 320, bottom: btn_bot };
            if diag_btn.contains(x, y) {
                return ChromeHit::DiagnosticsButton;
            }

            let addr_rect = RectI {
                left: 148,
                top: btn_top,
                right: (dl_left - 10).max(160),
                bottom: btn_bot,
            };
            if addr_rect.contains(x, y) {
                return ChromeHit::AddressBar;
            }
            return ChromeHit::None;
        }

        // Row 3: Optional Bookmarks Bar
        if self.show_bookmarks_bar && y < total_h {
            let mut bx = 12;
            for (idx, _item) in DEFAULT_BOOKMARKS_BAR.iter().enumerate() {
                let item_w = 104;
                let r = RectI {
                    left: bx,
                    top: CHROME_HEIGHT + 3,
                    right: bx + item_w,
                    bottom: total_h - 3,
                };
                if r.contains(x, y) {
                    return ChromeHit::Bookmark(idx);
                }
                bx += item_w + 6;
            }
        }
        ChromeHit::None
    }
}

pub fn compute_tab_width(window_width: i32, tab_count: usize) -> i32 {
    let available = (window_width - 56).max(160);
    let count = tab_count.max(1) as i32;
    (available / count).clamp(112, 224)
}

/// Returns the outer GDI+ pill rectangle for the toolbar address bar.
pub fn address_bar_rect(window_width: i32) -> RectI {
    let dl_left = (window_width - 332).max(240);
    let btn_top = TAB_BAR_HEIGHT + 6;
    let btn_bot = CHROME_HEIGHT - 6;
    RectI {
        left: 148,
        top: btn_top,
        right: (dl_left - 10).max(160),
        bottom: btn_bot,
    }
}

/// Returns the inset client rectangle for the native Win32 `EDIT` omnibox control,
/// leaving space on the left for the HTTPS security indicator badge.
pub fn address_edit_rect(window_width: i32) -> RectI {
    let pill = address_bar_rect(window_width);
    RectI {
        left: pill.left + 26,
        top: pill.top + 6,
        right: (pill.right - 8).max(pill.left + 40),
        bottom: (pill.bottom - 5).max(pill.top + 18),
    }
}

/// Converts a GDI+ `0xAARRGGBB` color into a Win32 GDI `COLORREF` (`0x00BBGGRR`).
pub const fn argb_to_colorref(argb: u32) -> u32 {
    let r = (argb >> 16) & 0xFF;
    let g = (argb >> 8) & 0xFF;
    let b = argb & 0xFF;
    (b << 16) | (g << 8) | r
}

#[cfg(target_os = "windows")]
pub mod gdiplus_paint {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush, FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY,
        DeleteDC, DeleteObject, DrawTextW, FillRect, SelectObject, SetBkMode, SetTextColor,
        DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, HDC, SRCCOPY, TRANSPARENT,
    };
    use windows::Win32::Graphics::GdiPlus::{
        FillModeAlternate, GdipAddPathArcI, GdipClosePathFigure, GdipCreateFromHDC,
        GdipCreatePath, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics,
        GdipDeletePath, GdipFillPath, GdipFillRectangleI, GdipSetSmoothingMode, GdiplusShutdown,
        GdiplusStartup, GdiplusStartupInput, GpBrush, GpGraphics, GpPath, GpSolidFill,
        SmoothingModeAntiAlias,
    };

    /// RAII guard for process-wide GDI+ initialization.
    pub struct GdiPlusToken {
        token: usize,
    }

    impl GdiPlusToken {
        pub fn startup() -> Option<Self> {
            let mut token = 0usize;
            let input = GdiplusStartupInput {
                GdiplusVersion: 1,
                ..Default::default()
            };
            let status = unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) };
            if status.0 == 0 {
                Some(Self { token })
            } else {
                None
            }
        }
    }

    impl Drop for GdiPlusToken {
        fn drop(&mut self) {
            unsafe { GdiplusShutdown(self.token) };
        }
    }

    /// Double-buffered GDI+ + ClearType text paint of the top tab strip, navigation toolbar,
    /// and optional bookmarks bar with real cached favicons.
    pub fn paint_chrome(
        hdc: HDC,
        width: i32,
        tabs: &[Tab],
        active_idx: usize,
        chrome: &ChromeState,
        settings: &Settings,
        favicons: &FaviconCache,
    ) {
        if width <= 0 {
            return;
        }
        let palette = ThemePalette::from_settings(settings);
        let total_h = chrome.total_height();

        unsafe {
            let mem_dc = CreateCompatibleDC(Some(hdc));
            let bmp = CreateCompatibleBitmap(hdc, width, total_h);
            let old_bmp = SelectObject(mem_dc, bmp.into());

            // 1. GDI+ anti-aliased surface fills + real favicon bitmaps
            let mut graphics: *mut GpGraphics = std::ptr::null_mut();
            if GdipCreateFromHDC(mem_dc, &mut graphics).0 == 0 && !graphics.is_null() {
                let _ = GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);

                fill_argb(graphics, palette.strip_argb, 0, 0, width, TAB_BAR_HEIGHT);
                fill_argb(graphics, palette.toolbar_argb, 0, TAB_BAR_HEIGHT, width, TOOLBAR_HEIGHT);
                if chrome.show_bookmarks_bar {
                    fill_argb(graphics, palette.toolbar_argb, 0, CHROME_HEIGHT, width, BOOKMARKS_BAR_HEIGHT);
                }

                // Tabs with real favicon (or accent indicator) + active bottom bar
                let tab_w = compute_tab_width(width, tabs.len());
                let mut x = 8;
                for (i, tab) in tabs.iter().enumerate() {
                    let color = if i == active_idx {
                        palette.tab_active_argb
                    } else if chrome.hovered_tab == Some(i) {
                        palette.tab_hover_argb
                    } else {
                        palette.tab_idle_argb
                    };
                    fill_round_rect(graphics, color, x, 6, tab_w, TAB_BAR_HEIGHT - 6, 8);
                    if i == active_idx {
                        fill_round_rect(graphics, palette.accent.argb, x + 10, TAB_BAR_HEIGHT - 3, (tab_w - 20).max(8), 3, 2);
                    }
                    let icon_x = x + 9;
                    let icon_y = 14;
                    if !favicons.draw_for_url(graphics, &tab.url, icon_x, icon_y, 16) {
                        fill_argb(graphics, palette.accent.argb, icon_x + 2, icon_y + 2, 12, 12);
                    }
                    x += tab_w + 4;
                }

                // New-tab "+" pill
                fill_round_rect(graphics, palette.btn_bg_argb, x + 2, 8, 28, TAB_BAR_HEIGHT - 12, 8);

                // Navigation buttons: Back, Forward, Reload, Home
                let btn_y = TAB_BAR_HEIGHT + 6;
                let btn_h = TOOLBAR_HEIGHT - 12;
                for bx in [8, 42, 76, 110] {
                    fill_round_rect(graphics, palette.btn_bg_argb, bx, btn_y, 30, btn_h, 8);
                }

                // Address bar pill (accent focus ring when native EDIT is focused)
                let dl_left = (width - 332).max(240);
                let addr_w = (dl_left - 158).max(80);
                if chrome.editing_address {
                    fill_round_rect(graphics, palette.accent.argb, 146, btn_y - 1, addr_w + 4, btn_h + 2, 14);
                }
                fill_round_rect(graphics, palette.pill_bg_argb, 148, btn_y, addr_w, btn_h, 13);
                // Security/scheme indicator badge on left of omnibox pill
                let badge_argb = if chrome.address_text.starts_with("https://") {
                    0xFF10B981
                } else if chrome.address_text.starts_with("browso://") {
                    palette.accent.argb
                } else {
                    0xFF94A3B8
                };
                fill_round_rect(graphics, badge_argb, 156, btn_y + 10, 10, 10, 5);

                // Right action buttons: DL (accented when active), Media, Set, Diag
                let dl_color = if chrome.active_dl_pct.is_some() {
                    palette.accent.argb
                } else {
                    palette.btn_bg_argb
                };
                fill_round_rect(graphics, dl_color, dl_left, btn_y, 74, btn_h, 9);
                fill_round_rect(graphics, palette.btn_bg_argb, dl_left + 80, btn_y, 78, btn_h, 9);
                fill_round_rect(graphics, palette.btn_bg_argb, dl_left + 164, btn_y, 70, btn_h, 9);
                fill_round_rect(graphics, palette.btn_bg_argb, dl_left + 240, btn_y, 80, btn_h, 9);

                // Optional Bookmarks bar items with real favicons
                if chrome.show_bookmarks_bar {
                    let mut bx = 12;
                    for item in DEFAULT_BOOKMARKS_BAR {
                        fill_round_rect(graphics, palette.tab_idle_argb, bx, CHROME_HEIGHT + 3, 104, BOOKMARKS_BAR_HEIGHT - 6, 8);
                        if !favicons.draw_for_url(graphics, item.url, bx + 7, CHROME_HEIGHT + 7, 16) {
                            fill_argb(graphics, palette.accent.argb, bx + 9, CHROME_HEIGHT + 9, 12, 12);
                        }
                        bx += 110;
                    }
                }

                let _ = GdipDeleteGraphics(graphics);
            } else {
                let bg = CreateSolidBrush(COLORREF(0x0017100D));
                let rc = RECT { left: 0, top: 0, right: width, bottom: total_h };
                let _ = FillRect(mem_dc, &rc, bg);
                let _ = DeleteObject(bg.into());
            }

            // 2. Crisp Segoe UI text labels
            let font_name: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
            let font = CreateFontW(
                -13, 0, 0, 0, 400, 0, 0, 0, FONT_CHARSET(0), FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), FONT_QUALITY(5), 0,
                PCWSTR(font_name.as_ptr()),
            );
            let old_font = SelectObject(mem_dc, font.into());
            let _ = SetBkMode(mem_dc, TRANSPARENT);
            let _ = SetTextColor(mem_dc, COLORREF(palette.text_colorref));

            let tab_w = compute_tab_width(width, tabs.len());
            let mut x = 8;
            for tab in tabs {
                draw_label(mem_dc, &tab.title, x + 30, 6, x + tab_w - 26, TAB_BAR_HEIGHT);
                draw_center(mem_dc, "x", x + tab_w - 22, 6, x + tab_w - 4, TAB_BAR_HEIGHT);
                x += tab_w + 4;
            }
            draw_center(mem_dc, "+", x + 2, 8, x + 30, TAB_BAR_HEIGHT - 4);

            let btn_top = TAB_BAR_HEIGHT + 6;
            let btn_bot = CHROME_HEIGHT - 6;
            draw_center(mem_dc, "<", 8, btn_top, 38, btn_bot);
            draw_center(mem_dc, ">", 42, btn_top, 72, btn_bot);
            draw_center(mem_dc, "R", 76, btn_top, 106, btn_bot);
            draw_center(mem_dc, "H", 110, btn_top, 140, btn_bot);

            let dl_left = (width - 332).max(240);
            if !chrome.native_edit_active {
                let addr_display = if chrome.editing_address {
                    format!("{}|", chrome.address_text)
                } else if chrome.address_text.is_empty() {
                    "Search or enter address (Ctrl+L)".to_string()
                } else {
                    chrome.address_text.clone()
                };
                draw_label(mem_dc, &addr_display, 174, btn_top, dl_left - 18, btn_bot);
            }

            let dl_label = match chrome.active_dl_pct {
                Some(pct) => format!("DL {pct}%"),
                None => "DL".to_string(),
            };
            draw_center(mem_dc, &dl_label, dl_left, btn_top, dl_left + 74, btn_bot);
            draw_center(mem_dc, "Media", dl_left + 80, btn_top, dl_left + 158, btn_bot);
            draw_center(mem_dc, "Set", dl_left + 164, btn_top, dl_left + 234, btn_bot);
            draw_center(mem_dc, "Diag", dl_left + 240, btn_top, dl_left + 320, btn_bot);

            if chrome.show_bookmarks_bar {
                let mut bx = 12;
                for item in DEFAULT_BOOKMARKS_BAR {
                    draw_label(mem_dc, item.label, bx + 28, CHROME_HEIGHT + 3, bx + 100, total_h - 3);
                    bx += 110;
                }
            }

            let _ = SelectObject(mem_dc, old_font);
            let _ = DeleteObject(font.into());

            // 3. Single flicker-free blit to window DC
            let _ = BitBlt(hdc, 0, 0, width, total_h, Some(mem_dc), 0, 0, SRCCOPY);
            let _ = SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem_dc);
        }
    }

    unsafe fn fill_argb(g: *mut GpGraphics, argb: u32, x: i32, y: i32, w: i32, h: i32) {
        let mut brush: *mut GpSolidFill = std::ptr::null_mut();
        if GdipCreateSolidFill(argb, &mut brush).0 == 0 && !brush.is_null() {
            let _ = GdipFillRectangleI(g, brush as *mut GpBrush, x, y, w, h);
            let _ = GdipDeleteBrush(brush as *mut GpBrush);
        }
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
            fill_argb(g, argb, x, y, w, h);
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

    unsafe fn draw_label(hdc: HDC, text: &str, left: i32, top: i32, right: i32, bottom: i32) {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT { left, top, right, bottom };
        let _ = DrawTextW(hdc, &mut wide, &mut rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }

    unsafe fn draw_center(hdc: HDC, text: &str, left: i32, top: i32, right: i32, bottom: i32) {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT { left, top, right, bottom };
        let _ = DrawTextW(hdc, &mut wide, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tabs::TabKind;

    #[test]
    fn hit_tests_nav_address_buttons_and_bookmarks() {
        let tabs = vec![
            Tab { id: 1, url: "browso://home".into(), title: "New Tab".into(), kind: TabKind::Normal, pinned: false, group_id: None, created_at_ms: 0 },
        ];
        let mut chrome = ChromeState {
            address_text: String::new(),
            editing_address: false,
            focused: true,
            hovered_tab: None,
            hovered_tile: None,
            width: 1200,
            height: 800,
            show_bookmarks_bar: true,
            active_dl_pct: Some(42),
            native_edit_active: false,
        };
        assert_eq!(chrome.hit_test(&tabs, 20, TAB_BAR_HEIGHT + 16), ChromeHit::BackButton);
        assert_eq!(chrome.hit_test(&tabs, 55, TAB_BAR_HEIGHT + 16), ChromeHit::ForwardButton);
        assert_eq!(chrome.hit_test(&tabs, 90, TAB_BAR_HEIGHT + 16), ChromeHit::ReloadButton);
        assert_eq!(chrome.hit_test(&tabs, 125, TAB_BAR_HEIGHT + 16), ChromeHit::HomeButton);
        assert_eq!(chrome.hit_test(&tabs, 300, TAB_BAR_HEIGHT + 16), ChromeHit::AddressBar);
        assert_eq!(chrome.hit_test(&tabs, 1200 - 300, TAB_BAR_HEIGHT + 16), ChromeHit::DownloadsButton);
        assert_eq!(chrome.hit_test(&tabs, 40, CHROME_HEIGHT + 12), ChromeHit::Bookmark(0));

        chrome.push_address_char('h');
        chrome.push_address_char('i');
        chrome.backspace_address();
        assert_eq!(chrome.address_text, "h");

        let pill = address_bar_rect(1200);
        let edit = address_edit_rect(1200);
        assert!(edit.left > pill.left && edit.right < pill.right);
        assert!(edit.top > pill.top && edit.bottom < pill.bottom);
        assert_eq!(argb_to_colorref(0xFF112233), 0x00332211);
    }
}
