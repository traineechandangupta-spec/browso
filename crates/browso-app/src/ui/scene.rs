//! Native GDI+ double-buffered New Tab scene (0 ms render, zero `NavigateToString` flash)
//! with theme-matched gradient backdrop, interactive search bar pill, 2x4 speed-dial tiles
//! with real cached favicons, and deterministic hit-testing.

use browso_core::model::Settings;

use crate::ui::chrome::RectI;
use crate::ui::favicon::FaviconCache;
use crate::ui::theme::ThemePalette;

#[derive(Debug, Default)]
pub struct DirtyRects {
    pub full_repaint: bool,
}

impl DirtyRects {
    pub fn full() -> Self {
        Self { full_repaint: true }
    }
    pub fn mark_all(&mut self) {
        self.full_repaint = true;
    }
    pub fn clear(&mut self) {
        self.full_repaint = false;
    }
}

pub struct SpeedDialTile {
    pub label: &'static str,
    pub short: &'static str,
    pub url: &'static str,
    pub badge_argb: u32,
}

pub const SPEED_DIAL_TILES: &[SpeedDialTile] = &[
    SpeedDialTile { label: "Google", short: "G", url: "https://www.google.com", badge_argb: 0xFF2563EB },
    SpeedDialTile { label: "YouTube", short: "YT", url: "https://www.youtube.com", badge_argb: 0xFFDC2626 },
    SpeedDialTile { label: "GitHub", short: "GH", url: "https://github.com", badge_argb: 0xFF334155 },
    SpeedDialTile { label: "Wikipedia", short: "W", url: "https://www.wikipedia.org", badge_argb: 0xFF475569 },
    SpeedDialTile { label: "EPUB Reader", short: "EB", url: "browso://epub", badge_argb: 0xFF0D9488 },
    SpeedDialTile { label: "Media", short: "MV", url: "browso://player", badge_argb: 0xFF7C3AED },
    SpeedDialTile { label: "Settings", short: "ST", url: "browso://settings", badge_argb: 0xFF059669 },
    SpeedDialTile { label: "Extensions", short: "EX", url: "browso://extensions", badge_argb: 0xFFD97706 },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewTabHit {
    None,
    SearchBox,
    Tile(usize),
}

pub struct NewTabLayout {
    pub search_rect: RectI,
    pub tile_rects: Vec<RectI>,
}

/// Computes deterministic layout geometry for the native GDI+ New Tab viewport.
pub fn compute_new_tab_layout(width: i32, height: i32, top_offset: i32) -> NewTabLayout {
    let vp_h = (height - top_offset).max(320);
    let cx = width / 2;
    let search_w = (width - 120).clamp(320, 620);
    let search_h = 46;
    let search_y = top_offset + (vp_h / 4).clamp(72, 170);

    let search_rect = RectI {
        left: cx - search_w / 2,
        top: search_y,
        right: cx + search_w / 2,
        bottom: search_y + search_h,
    };

    let cols = 4;
    let tile_w = 136;
    let tile_h = 92;
    let gap_x = 18;
    let gap_y = 18;
    let grid_w = cols * tile_w + (cols - 1) * gap_x;
    let start_x = cx - grid_w / 2;
    let start_y = search_rect.bottom + 36;

    let mut tile_rects = Vec::with_capacity(SPEED_DIAL_TILES.len());
    for (idx, _) in SPEED_DIAL_TILES.iter().enumerate() {
        let col = (idx as i32) % cols;
        let row = (idx as i32) / cols;
        let left = start_x + col * (tile_w + gap_x);
        let top = start_y + row * (tile_h + gap_y);
        tile_rects.push(RectI {
            left,
            top,
            right: left + tile_w,
            bottom: top + tile_h,
        });
    }

    NewTabLayout {
        search_rect,
        tile_rects,
    }
}

pub fn hit_test_new_tab(width: i32, height: i32, top_offset: i32, x: i32, y: i32) -> NewTabHit {
    if y < top_offset {
        return NewTabHit::None;
    }
    let layout = compute_new_tab_layout(width, height, top_offset);
    if layout.search_rect.contains(x, y) {
        return NewTabHit::SearchBox;
    }
    for (idx, rect) in layout.tile_rects.iter().enumerate() {
        if rect.contains(x, y) {
            return NewTabHit::Tile(idx);
        }
    }
    NewTabHit::None
}

/// Returns true when the given tab URL is rendered natively via GDI+ instead of WebView2.
pub fn is_native_new_tab_url(url: &str) -> bool {
    url == "browso://home" || url == "about:blank" || url.is_empty()
}

#[cfg(target_os = "windows")]
pub mod gdiplus_scene {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, DeleteDC, FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY, DeleteObject,
        DrawTextW, SelectObject, SetBkMode, SetTextColor, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
        DT_SINGLELINE, DT_VCENTER, HDC, SRCCOPY, TRANSPARENT,
    };
    use windows::Win32::Graphics::GdiPlus::{
        FillModeAlternate, GdipAddPathArcI, GdipClosePathFigure, GdipCreateFromHDC,
        GdipCreateLineBrushFromRectI, GdipCreatePath, GdipCreateSolidFill, GdipDeleteBrush,
        GdipDeleteGraphics, GdipDeletePath, GdipFillPath, GdipFillRectangleI, GdipSetSmoothingMode,
        GpBrush, GpGraphics, GpLineGradient, GpPath, GpSolidFill, Rect,
        LinearGradientModeVertical, SmoothingModeAntiAlias, WrapModeTileFlipXY,
    };

    #[allow(clippy::too_many_arguments)]
    pub fn paint_new_tab_scene(
        hdc: HDC,
        width: i32,
        height: i32,
        top_offset: i32,
        settings: &Settings,
        favicons: &FaviconCache,
        hovered_tile: Option<usize>,
        adblock_rules: usize,
        active_downloads: usize,
    ) {
        let vp_h = height - top_offset;
        if width <= 0 || vp_h <= 0 {
            return;
        }
        let palette = ThemePalette::from_settings(settings);
        let layout = compute_new_tab_layout(width, height, top_offset);

        unsafe {
            let mem_dc = CreateCompatibleDC(Some(hdc));
            let bmp = CreateCompatibleBitmap(hdc, width, vp_h);
            let old_bmp = SelectObject(mem_dc, bmp.into());

            let mut graphics: *mut GpGraphics = std::ptr::null_mut();
            if GdipCreateFromHDC(mem_dc, &mut graphics).0 == 0 && !graphics.is_null() {
                let _ = GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);

                // 1. Smooth theme-matched vertical gradient backdrop
                let bg_rect = Rect {
                    X: 0,
                    Y: 0,
                    Width: width,
                    Height: vp_h,
                };
                let mut grad_brush: *mut GpLineGradient = std::ptr::null_mut();
                if GdipCreateLineBrushFromRectI(
                    &bg_rect,
                    palette.scene_top_argb,
                    palette.scene_bottom_argb,
                    LinearGradientModeVertical,
                    WrapModeTileFlipXY,
                    &mut grad_brush,
                )
                .0 == 0
                    && !grad_brush.is_null()
                {
                    let _ = GdipFillRectangleI(graphics, grad_brush as *mut GpBrush, 0, 0, width, vp_h);
                    let _ = GdipDeleteBrush(grad_brush as *mut GpBrush);
                } else {
                    fill_argb(graphics, palette.scene_top_argb, 0, 0, width, vp_h);
                }

                // 2. Top accent hairline
                fill_argb(graphics, palette.accent.argb, 0, 0, width, 2);

                // 3. Search box pill
                let sr = layout.search_rect;
                let s_top = sr.top - top_offset;
                let s_w = sr.right - sr.left;
                let s_h = sr.bottom - sr.top;
                fill_round_rect(graphics, palette.border_argb, sr.left - 1, s_top - 1, s_w + 2, s_h + 2, 23);
                fill_round_rect(graphics, palette.pill_bg_argb, sr.left, s_top, s_w, s_h, 22);

                // 4. Speed-dial tiles with real favicons
                for (idx, (tile, rect)) in SPEED_DIAL_TILES.iter().zip(layout.tile_rects.iter()).enumerate() {
                    let ty = rect.top - top_offset;
                    let tw = rect.right - rect.left;
                    let th = rect.bottom - rect.top;
                    let bg = if hovered_tile == Some(idx) {
                        palette.tile_hover_argb
                    } else {
                        palette.tile_bg_argb
                    };
                    let border = if hovered_tile == Some(idx) {
                        palette.accent.argb
                    } else {
                        palette.border_argb
                    };
                    fill_round_rect(graphics, border, rect.left - 1, ty - 1, tw + 2, th + 2, 15);
                    fill_round_rect(graphics, bg, rect.left, ty, tw, th, 14);

                    let icon_size = 28;
                    let ix = rect.left + (tw - icon_size) / 2;
                    let iy = ty + 16;
                    if !favicons.draw_for_url(graphics, tile.url, ix, iy, icon_size) {
                        fill_round_rect(graphics, tile.badge_argb, ix, iy, icon_size, icon_size, 8);
                    }
                }

                let _ = GdipDeleteGraphics(graphics);
            }

            // 5. Crisp ClearType typography
            let font_name: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
            let title_font = CreateFontW(-36, 0, 0, 0, 600, 0, 0, 0, FONT_CHARSET(0), FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), FONT_QUALITY(5), 0, PCWSTR(font_name.as_ptr()));
            let body_font = CreateFontW(-14, 0, 0, 0, 400, 0, 0, 0, FONT_CHARSET(0), FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), FONT_QUALITY(5), 0, PCWSTR(font_name.as_ptr()));
            let small_font = CreateFontW(-12, 0, 0, 0, 600, 0, 0, 0, FONT_CHARSET(0), FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), FONT_QUALITY(5), 0, PCWSTR(font_name.as_ptr()));

            let _ = SetBkMode(mem_dc, TRANSPARENT);
            let old_font = SelectObject(mem_dc, title_font.into());
            let _ = SetTextColor(mem_dc, COLORREF(palette.text_colorref));

            let s_top = layout.search_rect.top - top_offset;
            draw_center(mem_dc, "Browso", 0, (s_top - 64).max(14), width, (s_top - 14).max(56));

            let _ = SelectObject(mem_dc, body_font.into());
            let _ = SetTextColor(mem_dc, COLORREF(palette.muted_colorref));
            draw_left(
                mem_dc,
                "Search the web or enter an address (Ctrl+L)",
                layout.search_rect.left + 18,
                s_top,
                layout.search_rect.right - 16,
                s_top + (layout.search_rect.bottom - layout.search_rect.top),
            );

            // Tile labels & fallback monograms
            for (tile, rect) in SPEED_DIAL_TILES.iter().zip(layout.tile_rects.iter()) {
                let ty = rect.top - top_offset;
                let tw = rect.right - rect.left;
                let icon_size = 28;
                let ix = rect.left + (tw - icon_size) / 2;
                let iy = ty + 16;

                let has_bmp = crate::ui::favicon::favicon_host_key(tile.url)
                    .and_then(|h| favicons.get_bytes(&h))
                    .is_some();
                if !has_bmp {
                    let _ = SelectObject(mem_dc, small_font.into());
                    let _ = SetTextColor(mem_dc, COLORREF(0x00FFFFFF));
                    draw_center(mem_dc, tile.short, ix, iy, ix + icon_size, iy + icon_size);
                }

                let _ = SelectObject(mem_dc, body_font.into());
                let _ = SetTextColor(mem_dc, COLORREF(palette.text_colorref));
                draw_center(mem_dc, tile.label, rect.left + 6, ty + 54, rect.right - 6, ty + 84);
            }

            // Status footer
            let _ = SelectObject(mem_dc, small_font.into());
            let _ = SetTextColor(mem_dc, COLORREF(palette.muted_colorref));
            let shield_status = if settings.adblock {
                format!("Shield Active ({adblock_rules} rules)")
            } else {
                "Shield Paused".to_string()
            };
            let footer = format!(
                "{shield_status}  ·  {active_downloads} Active Downloads  ·  Native GDI+ Scene"
            );
            draw_center(mem_dc, &footer, 16, (vp_h - 38).max(0), width - 16, vp_h - 10);

            let _ = SelectObject(mem_dc, old_font);
            let _ = DeleteObject(title_font.into());
            let _ = DeleteObject(body_font.into());
            let _ = DeleteObject(small_font.into());

            let _ = BitBlt(hdc, 0, top_offset, width, vp_h, Some(mem_dc), 0, 0, SRCCOPY);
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

    unsafe fn draw_left(hdc: HDC, text: &str, left: i32, top: i32, right: i32, bottom: i32) {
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

    #[test]
    fn hit_tests_search_box_and_all_speed_dial_tiles() {
        let layout = compute_new_tab_layout(1280, 800, 80);
        assert_eq!(layout.tile_rects.len(), SPEED_DIAL_TILES.len());
        let scx = (layout.search_rect.left + layout.search_rect.right) / 2;
        let scy = (layout.search_rect.top + layout.search_rect.bottom) / 2;
        assert_eq!(hit_test_new_tab(1280, 800, 80, scx, scy), NewTabHit::SearchBox);

        for (i, r) in layout.tile_rects.iter().enumerate() {
            let tx = (r.left + r.right) / 2;
            let ty = (r.top + r.bottom) / 2;
            assert_eq!(hit_test_new_tab(1280, 800, 80, tx, ty), NewTabHit::Tile(i));
        }
        assert!(is_native_new_tab_url("browso://home"));
        assert!(!is_native_new_tab_url("https://example.com"));
    }
}
