//! Embedded standalone EPUB 3.0 & 2.0 Reader (`browso://epub`) with two-page spread,
//! single-page, and continuous scroll layouts, IndexedDB library shelf, TOC, full-text
//! search, 5-color highlights, bookmarks, and Web Speech TTS narration.

use browso_core::model::Settings;

pub const EMBEDDED_EPUB_READER_HTML: &str = include_str!("epub_reader.html");

/// Maps Browso's 5 color modes to the EPUB Reader's `data-theme` values
/// (`light`, `sepia`, `nordic`, `dark`, `black`).
pub fn epub_theme_for_settings(settings: &Settings) -> &'static str {
    match settings.color_mode.to_ascii_lowercase().as_str() {
        "light" => "light",
        "sepia" => "sepia",
        "nordic" => "nordic",
        "amoled" | "oled" | "black" => "black",
        _ => "dark",
    }
}

/// Renders the embedded EPUB 3.0+ Reader HTML synced to Browso's active color mode.
pub fn render_epub_reader_html(settings: &Settings) -> String {
    let theme = epub_theme_for_settings(settings);
    EMBEDDED_EPUB_READER_HTML
        .replacen("data-theme=\"light\"", &format!("data-theme=\"{theme}\""), 1)
        .replacen("<link rel=\"manifest\" href=\"manifest.json\" />", "", 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_browso_themes_and_renders_embedded_reader() {
        let mut s = Settings::default();
        s.color_mode = "amoled".into();
        assert_eq!(epub_theme_for_settings(&s), "black");
        let html = render_epub_reader_html(&s);
        assert!(html.contains("data-theme=\"black\""));
        assert!(html.contains("class EpubEngine"));
        assert!(!html.contains("manifest.json"));
    }
}
