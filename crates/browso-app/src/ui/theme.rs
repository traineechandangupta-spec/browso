//! Unified 5-mode (`light`, `sepia`, `nordic`, `dark`, `amoled`) and 7-accent theme palette
//! shared across native GDI+ chrome, the native GDI+ New Tab scene, and internal `browso://` pages.

use browso_core::model::Settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub start_hex: &'static str,
    pub end_hex: &'static str,
    pub argb: u32,
}

pub const ACCENT_PRESETS: &[AccentPreset] = &[
    AccentPreset { id: "ocean", label: "Ocean", start_hex: "#2563eb", end_hex: "#06b6d4", argb: 0xFF2563EB },
    AccentPreset { id: "aurora", label: "Aurora", start_hex: "#7c3aed", end_hex: "#06b6d4", argb: 0xFF7C3AED },
    AccentPreset { id: "sunset", label: "Sunset", start_hex: "#f97316", end_hex: "#ec4899", argb: 0xFFF97316 },
    AccentPreset { id: "forest", label: "Forest", start_hex: "#10b981", end_hex: "#84cc16", argb: 0xFF10B981 },
    AccentPreset { id: "gold", label: "Gold", start_hex: "#d97706", end_hex: "#facc15", argb: 0xFFD97706 },
    AccentPreset { id: "rose", label: "Rose", start_hex: "#e11d48", end_hex: "#fb7185", argb: 0xFFE11D48 },
    AccentPreset { id: "graphite", label: "Graphite", start_hex: "#64748b", end_hex: "#cbd5e1", argb: 0xFF64748B },
];

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub accent: AccentPreset,
    pub is_light: bool,
    pub bg_hex: &'static str,
    pub panel_hex: &'static str,
    pub surface_hex: &'static str,
    pub border_hex: &'static str,
    pub text_hex: &'static str,
    pub muted_hex: &'static str,
    // GDI+ ARGB (0xAARRGGBB) colors
    pub strip_argb: u32,
    pub toolbar_argb: u32,
    pub tab_active_argb: u32,
    pub tab_hover_argb: u32,
    pub tab_idle_argb: u32,
    pub pill_bg_argb: u32,
    pub btn_bg_argb: u32,
    pub scene_top_argb: u32,
    pub scene_bottom_argb: u32,
    pub tile_bg_argb: u32,
    pub tile_hover_argb: u32,
    pub border_argb: u32,
    // Win32 COLORREF (0x00BBGGRR) text colors
    pub text_colorref: u32,
    pub muted_colorref: u32,
}

pub fn resolve_accent(id: &str) -> AccentPreset {
    ACCENT_PRESETS
        .iter()
        .copied()
        .find(|p| p.id.eq_ignore_ascii_case(id))
        .unwrap_or(ACCENT_PRESETS[0])
}

impl ThemePalette {
    pub fn from_settings(settings: &Settings) -> Self {
        Self::from_parts(&settings.color_mode, &settings.theme_accent)
    }

    pub fn from_parts(color_mode: &str, accent_id: &str) -> Self {
        let accent = resolve_accent(accent_id);
        match color_mode.to_ascii_lowercase().as_str() {
            "light" => Self {
                accent,
                is_light: true,
                bg_hex: "#f4f6fb",
                panel_hex: "#ffffff",
                surface_hex: "#e9edf5",
                border_hex: "#d2d9e7",
                text_hex: "#111827",
                muted_hex: "#4b5563",
                strip_argb: 0xFFE3E8F2,
                toolbar_argb: 0xFFF4F6FB,
                tab_active_argb: 0xFFFFFFFF,
                tab_hover_argb: 0xFFEEF2FA,
                tab_idle_argb: 0xFFD9E0EE,
                pill_bg_argb: 0xFFFFFFFF,
                btn_bg_argb: 0xFFE5EAF4,
                scene_top_argb: 0xFFEEF3FC,
                scene_bottom_argb: 0xFFDCE5F7,
                tile_bg_argb: 0xF2FFFFFF,
                tile_hover_argb: 0xFFFFFFFF,
                border_argb: 0xFFD2D9E7,
                text_colorref: 0x00271811,
                muted_colorref: 0x0063554B,
            },
            "sepia" => Self {
                accent,
                is_light: true,
                bg_hex: "#f6efe2",
                panel_hex: "#fbf7ef",
                surface_hex: "#ece2d0",
                border_hex: "#d8cbb4",
                text_hex: "#2d241b",
                muted_hex: "#6b5a48",
                strip_argb: 0xFFE8DEC9,
                toolbar_argb: 0xFFF6EFE2,
                tab_active_argb: 0xFFFBF7EF,
                tab_hover_argb: 0xFFF0E7D6,
                tab_idle_argb: 0xFFDFD3BC,
                pill_bg_argb: 0xFFFBF7EF,
                btn_bg_argb: 0xFFEBE1CE,
                scene_top_argb: 0xFFF7F0E2,
                scene_bottom_argb: 0xFFE7D9C1,
                tile_bg_argb: 0xF2FBF7EF,
                tile_hover_argb: 0xFFFFFFFF,
                border_argb: 0xFFD8CBB4,
                text_colorref: 0x001B242D,
                muted_colorref: 0x00485A6B,
            },
            "nordic" => Self {
                accent,
                is_light: false,
                bg_hex: "#242933",
                panel_hex: "#2e3440",
                surface_hex: "#3b4252",
                border_hex: "#4c566a",
                text_hex: "#eceff4",
                muted_hex: "#a5b1c2",
                strip_argb: 0xFF242933,
                toolbar_argb: 0xFF2E3440,
                tab_active_argb: 0xFF3B4252,
                tab_hover_argb: 0xFF353C4A,
                tab_idle_argb: 0xFF292F3B,
                pill_bg_argb: 0xFF242933,
                btn_bg_argb: 0xFF3B4252,
                scene_top_argb: 0xFF242933,
                scene_bottom_argb: 0xFF323A49,
                tile_bg_argb: 0xE62E3440,
                tile_hover_argb: 0xFF3B4252,
                border_argb: 0xFF4C566A,
                text_colorref: 0x00F4EFEC,
                muted_colorref: 0x00C2B1A5,
            },
            "amoled" | "oled" => Self {
                accent,
                is_light: false,
                bg_hex: "#000000",
                panel_hex: "#0b0d12",
                surface_hex: "#141821",
                border_hex: "#222838",
                text_hex: "#f3f6fc",
                muted_hex: "#8b96a8",
                strip_argb: 0xFF000000,
                toolbar_argb: 0xFF0A0C10,
                tab_active_argb: 0xFF171B24,
                tab_hover_argb: 0xFF11141C,
                tab_idle_argb: 0xFF07090D,
                pill_bg_argb: 0xFF11141C,
                btn_bg_argb: 0xFF171B24,
                scene_top_argb: 0xFF000000,
                scene_bottom_argb: 0xFF090C14,
                tile_bg_argb: 0xE60E1118,
                tile_hover_argb: 0xFF171C28,
                border_argb: 0xFF222838,
                text_colorref: 0x00FCF6F3,
                muted_colorref: 0x00A8968B,
            },
            _ => Self {
                accent,
                is_light: false,
                bg_hex: "#0d1017",
                panel_hex: "#151924",
                surface_hex: "#1d2232",
                border_hex: "#2b3247",
                text_hex: "#edf1f8",
                muted_hex: "#94a0b8",
                strip_argb: 0xFF0D1017,
                toolbar_argb: 0xFF151924,
                tab_active_argb: 0xFF22283A,
                tab_hover_argb: 0xFF1A2030,
                tab_idle_argb: 0xFF121621,
                pill_bg_argb: 0xFF0D1017,
                btn_bg_argb: 0xFF22283A,
                scene_top_argb: 0xFF0D1017,
                scene_bottom_argb: 0xFF161D2E,
                tile_bg_argb: 0xE6151A27,
                tile_hover_argb: 0xFF222A3E,
                border_argb: 0xFF2B3247,
                text_colorref: 0x00F8F1ED,
                muted_colorref: 0x00B8A094,
            },
        }
    }

    pub fn css_vars(&self) -> String {
        format!(
            "--bg:{};--panel:{};--surface:{};--border:{};--text:{};--muted:{};--accent:{};--accent-end:{};--accent-grad:linear-gradient(120deg,{},{});",
            self.bg_hex,
            self.panel_hex,
            self.surface_hex,
            self.border_hex,
            self.text_hex,
            self.muted_hex,
            self.accent.start_hex,
            self.accent.end_hex,
            self.accent.start_hex,
            self.accent.end_hex,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_all_five_color_modes_and_fallback() {
        assert!(ThemePalette::from_parts("light", "ocean").is_light);
        assert!(ThemePalette::from_parts("sepia", "gold").is_light);
        assert!(!ThemePalette::from_parts("nordic", "aurora").is_light);
        assert_eq!(ThemePalette::from_parts("amoled", "aurora").bg_hex, "#000000");
        assert_eq!(ThemePalette::from_parts("oled", "aurora").bg_hex, "#000000");
        let fallback = ThemePalette::from_parts("unknown", "nonexistent");
        assert_eq!(fallback.accent.id, "ocean");
        assert!(!fallback.is_light);
    }
}
