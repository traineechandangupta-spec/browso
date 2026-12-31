//! Instant live-toggle `browso://settings` page with live search filter,
//! 5 color modes (`Light`, `Sepia`, `Nordic`, `Dark`, `Oled`) + 7 accent themes,
//! General, Downloads, Privacy, Performance, and Shortcuts — zero "Save & Apply" button;
//! every toggle, mode pill, swatch, and input persists immediately via `ipc_token`-gated IPC.

use browso_core::model::Settings;

use crate::ui::theme::{ThemePalette, ACCENT_PRESETS};

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn render_settings_html(settings: &Settings, saved_banner: bool, ipc_token: &str) -> String {
    let palette = ThemePalette::from_settings(settings);
    let css_vars = palette.css_vars();
    let adblock_checked = if settings.adblock { "checked" } else { "" };
    let seg_checked = if settings.dl_segmentation_enabled { "checked" } else { "" };
    let bm_checked = if settings.show_bookmarks_bar { "checked" } else { "" };
    let restore_checked = if settings.restore_tabs { "checked" } else { "" };
    let dl_dir = html_escape(&settings.download_dir);
    let token_json = serde_json::to_string(ipc_token).unwrap_or_else(|_| "\"\"".into());

    let toast_cls = if saved_banner { "toast show" } else { "toast" };

    let mut swatches = String::new();
    for preset in ACCENT_PRESETS {
        let active = if preset.id.eq_ignore_ascii_case(&settings.theme_accent) {
            " active"
        } else {
            ""
        };
        swatches.push_str(&format!(
            "<button type='button' class='swatch{active}' data-accent='{}'>\
               <span class='swatch-bar' style='background:linear-gradient(120deg,{},{})'></span>\
               <span>{}</span>\
             </button>",
            preset.id, preset.start_hex, preset.end_hex, preset.label
        ));
    }

    let mode_btn = |id: &str, label: &str| {
        let normalized = if settings.color_mode.eq_ignore_ascii_case("amoled") {
            "oled"
        } else {
            settings.color_mode.as_str()
        };
        let cls = if normalized.eq_ignore_ascii_case(id) {
            "mode-btn active"
        } else {
            "mode-btn"
        };
        format!("<button type='button' class='{cls}' data-mode='{id}'>{label}</button>")
    };
    let mode_buttons = format!(
        "{}{}{}{}{}",
        mode_btn("light", "Light"),
        mode_btn("sepia", "Sepia"),
        mode_btn("nordic", "Nordic"),
        mode_btn("dark", "Dark"),
        mode_btn("oled", "Oled"),
    );

    let se_opt = |id: &str, label: &str| {
        let sel = if settings.search_engine.eq_ignore_ascii_case(id) {
            " selected"
        } else {
            ""
        };
        format!("<option value='{id}'{sel}>{label}</option>")
    };
    let search_options = format!(
        "{}{}{}{}",
        se_opt("google", "Google"),
        se_opt("duckduckgo", "DuckDuckGo"),
        se_opt("bing", "Bing"),
        se_opt("brave", "Brave Search"),
    );

    format!(
        "<!doctype html><html lang='en'><head><meta charset='utf-8'/><title>Browso Settings</title><style>\
        :root{{{css_vars}}}\
        *{{box-sizing:border-box;margin:0;padding:0}}\
        body{{background:var(--bg);color:var(--text);font-family:-apple-system,BlinkMacSystemFont,'SF Pro Text','Segoe UI Variable','Segoe UI',system-ui,sans-serif;-webkit-font-smoothing:antialiased;display:flex;min-height:100vh}}\
        aside{{width:244px;background:var(--panel);border-right:1px solid var(--border);padding:18px 12px;display:flex;flex-direction:column;gap:6px;position:sticky;top:0;height:100vh}}\
        .search{{width:100%;padding:9px 12px;border-radius:10px;border:1px solid var(--border);background:var(--bg);color:var(--text);font-size:13px;outline:none;margin-bottom:8px}}\
        .search:focus{{border-color:var(--accent)}}\
        .nav-group{{font-size:11px;text-transform:uppercase;letter-spacing:.06em;color:var(--muted);padding:10px 10px 4px}}\
        .nav-btn{{text-align:left;background:transparent;border:none;color:var(--text);padding:9px 12px;border-radius:10px;font-size:13px;cursor:pointer}}\
        .nav-btn:hover{{background:var(--surface)}}\
        .nav-btn.active{{background:var(--accent-grad);color:#fff;font-weight:600}}\
        main{{flex:1;padding:28px 36px;max-width:880px}}\
        .hdr{{display:flex;align-items:center;justify-content:space-between;margin-bottom:18px}}\
        h1{{font-size:24px;font-weight:600}}\
        .sub{{color:var(--muted);font-size:13px;margin-top:4px}}\
        .toast{{background:rgba(16,185,129,0.16);border:1px solid #10b981;color:#34d399;padding:6px 12px;border-radius:999px;font-size:12px;font-weight:600;opacity:0;transition:opacity .2s}}\
        .toast.show{{opacity:1}}\
        .section{{background:var(--panel);border:1px solid var(--border);border-radius:14px;padding:18px 20px;margin-bottom:16px}}\
        .section h2{{font-size:15px;font-weight:600;margin-bottom:14px}}\
        .row{{display:flex;align-items:center;justify-content:space-between;gap:16px;padding:10px 0;border-top:1px solid var(--border)}}\
        .row:first-of-type{{border-top:none;padding-top:0}}\
        .lbl{{font-size:14px;font-weight:500}}\
        .hint{{font-size:12px;color:var(--muted);margin-top:2px}}\
        input[type=number],input[type=text],select{{background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:8px;padding:8px 10px;font-size:13px;outline:none}}\
        input[type=text]{{width:300px}}\
        input[type=number]{{width:110px}}\
        .switch{{position:relative;display:inline-block;width:44px;height:24px;flex-shrink:0}}\
        .switch input{{opacity:0;width:0;height:0}}\
        .slider{{position:absolute;cursor:pointer;inset:0;background:var(--surface);border:1px solid var(--border);border-radius:999px;transition:.18s}}\
        .slider:before{{content:'';position:absolute;height:18px;width:18px;left:2px;top:2px;background:var(--text);border-radius:50%;transition:.18s}}\
        .switch input:checked+.slider{{background:#30d158;border-color:transparent}}\
        .switch input:checked+.slider:before{{transform:translateX(20px);background:#fff}}\
        .swatches{{display:grid;grid-template-columns:repeat(auto-fill,minmax(104px,1fr));gap:10px;margin-top:8px}}\
        .swatch{{background:var(--bg);border:2px solid var(--border);border-radius:12px;padding:8px;color:var(--text);font-size:12px;cursor:pointer;display:flex;flex-direction:column;gap:6px;align-items:center}}\
        .swatch.active{{border-color:var(--accent)}}\
        .swatch-bar{{width:100%;height:24px;border-radius:7px;display:block}}\
        .modes{{display:flex;gap:8px;flex-wrap:wrap}}\
        .mode-btn{{background:var(--bg);border:1px solid var(--border);color:var(--text);padding:7px 13px;border-radius:8px;font-size:13px;cursor:pointer}}\
        .mode-btn.active{{background:var(--accent-grad);border-color:transparent;color:#fff;font-weight:600}}\
        .kbd{{background:var(--surface);border:1px solid var(--border);border-radius:6px;padding:2px 7px;font-family:monospace;font-size:12px}}\
        </style></head><body>\
        <aside>\
          <input class='search' id='filter' placeholder='Search settings...' />\
          <div class='nav-group'>Everyday</div>\
          <button class='nav-btn active' data-sec='sec-general'>General</button>\
          <button class='nav-btn' data-sec='sec-appearance'>Appearance</button>\
          <button class='nav-btn' data-sec='sec-downloads'>Downloads</button>\
          <div class='nav-group'>Protection &amp; Speed</div>\
          <button class='nav-btn' data-sec='sec-privacy'>Privacy &amp; Adblock</button>\
          <button class='nav-btn' data-sec='sec-perf'>Performance</button>\
          <div class='nav-group'>More</div>\
          <button class='nav-btn' data-sec='sec-shortcuts'>Shortcuts &amp; About</button>\
        </aside>\
        <main>\
          <div class='hdr'>\
            <div><h1>Settings</h1><div class='sub'>Instant live toggles — every change applies immediately.</div></div>\
            <div id='saved-toast' class='{toast_cls}'>Applied live</div>\
          </div>\
          <section class='section' id='sec-general'>\
            <h2>General</h2>\
            <div class='row'><div><div class='lbl'>Default Search Engine</div><div class='hint'>Used when address bar input is not a URL</div></div>\
              <select id='search_engine' class='live-ctrl'>{search_options}</select></div>\
            <div class='row'><div><div class='lbl'>Show Bookmarks Bar</div><div class='hint'>Quick-access bar below the toolbar (Ctrl+Shift+B)</div></div>\
              <label class='switch'><input id='show_bookmarks_bar' class='live-ctrl' type='checkbox' {bm_checked}/><span class='slider'></span></label></div>\
            <div class='row'><div><div class='lbl'>Restore Tabs on Startup</div><div class='hint'>Keep your previous session ready when Browso opens</div></div>\
              <label class='switch'><input id='restore_tabs' class='live-ctrl' type='checkbox' {restore_checked}/><span class='slider'></span></label></div>\
          </section>\
          <section class='section' id='sec-appearance'>\
            <h2>Appearance</h2>\
            <div class='row'><div><div class='lbl'>Color Mode</div><div class='hint'>Instant live switch across chrome, New Tab, and built-in pages</div></div>\
              <div class='modes'>{mode_buttons}</div></div>\
            <div style='padding-top:12px'><div class='lbl'>Accent Theme</div>\
              <div class='swatches'>{swatches}</div></div>\
          </section>\
          <section class='section' id='sec-downloads'>\
            <h2>IDM-Style Download Manager</h2>\
            <div class='row'><div><div class='lbl'>Download Directory</div><div class='hint'>Leave empty for default profile Downloads folder</div></div>\
              <input id='download_dir' class='live-input' type='text' value='{dl_dir}' placeholder='Default Downloads folder'/></div>\
            <div class='row'><div><div class='lbl'>Max Concurrent Downloads</div><div class='hint'>Simultaneous active jobs (1–16)</div></div>\
              <input id='dl_max_active' class='live-input' type='number' min='1' max='16' value='{}'/></div>\
            <div class='row'><div><div class='lbl'>Segments per Download</div><div class='hint'>Parallel HTTP Range streams per file (1–16)</div></div>\
              <input id='dl_segments_per_file' class='live-input' type='number' min='1' max='16' value='{}'/></div>\
            <div class='row'><div><div class='lbl'>Multi-Segment Acceleration</div><div class='hint'>Split Range-capable files across parallel WinHTTP connections</div></div>\
              <label class='switch'><input id='dl_segmentation_enabled' class='live-ctrl' type='checkbox' {seg_checked}/><span class='slider'></span></label></div>\
            <div class='row'><div><div class='lbl'>Global Bandwidth Cap (KB/s)</div><div class='hint'>0 = unlimited; updates TokenBucket rate live</div></div>\
              <input id='dl_global_kbps' class='live-input' type='number' min='0' max='1000000' value='{}'/></div>\
          </section>\
          <section class='section' id='sec-privacy'>\
            <h2>Privacy &amp; Adblock</h2>\
            <div class='row'><div><div class='lbl'>Built-in EasyList / EasyPrivacy Blocker</div><div class='hint'>Blocks 57,000+ ad, tracker, and popup domains natively</div></div>\
              <label class='switch'><input id='adblock' class='live-ctrl' type='checkbox' {adblock_checked}/><span class='slider'></span></label></div>\
          </section>\
          <section class='section' id='sec-perf'>\
            <h2>Performance</h2>\
            <div class='row'><div><div class='lbl'>Background Tab Sleep (seconds)</div><div class='hint'>0 = never sleep inactive tabs</div></div>\
              <input id='tab_sleep_sec' class='live-input' type='number' min='0' max='86400' value='{}'/></div>\
          </section>\
          <section class='section' id='sec-shortcuts'>\
            <h2>Keyboard Shortcuts &amp; About</h2>\
            <div class='row'><div class='lbl'>Focus Address Bar</div><span class='kbd'>Ctrl + L</span></div>\
            <div class='row'><div class='lbl'>New Tab</div><span class='kbd'>Ctrl + T</span></div>\
            <div class='row'><div class='lbl'>Downloads Manager</div><span class='kbd'>Ctrl + J</span></div>\
            <div class='row'><div class='lbl'>Open EPUB Reader</div><span class='kbd'>Ctrl + E</span></div>\
            <div class='row'><div class='lbl'>Open Local Media Player</div><span class='kbd'>Ctrl + O</span></div>\
            <div class='row'><div class='lbl'>Toggle Bookmarks Bar</div><span class='kbd'>Ctrl + Shift + B</span></div>\
            <div class='row'><div class='lbl'>Settings</div><span class='kbd'>Ctrl + ,</span></div>\
            <div class='row'><div><div class='lbl'>Browso</div><div class='hint'>Version 1.0.0 · Native Win32 + Multi-Tab WebView2 + WinHTTP Range Engine</div></div></div>\
          </section>\
        </main>\
        <script>\
        const TOKEN={token_json};\
        let selectedAccent={};\
        let selectedMode={};\
        let debounceTimer=null;\
        function emitLiveSave(){{\
          const toast=document.getElementById('saved-toast');\
          if(toast){{toast.classList.add('show');clearTimeout(toast._t);toast._t=setTimeout(()=>toast.classList.remove('show'),1400);}}\
          const payload={{token:TOKEN,cmd:'save_settings',adblock:document.getElementById('adblock').checked,dl_max_active:parseInt(document.getElementById('dl_max_active').value,10)||4,dl_segments_per_file:parseInt(document.getElementById('dl_segments_per_file').value,10)||8,dl_global_kbps:parseInt(document.getElementById('dl_global_kbps').value,10)||0,dl_segmentation_enabled:document.getElementById('dl_segmentation_enabled').checked,download_dir:document.getElementById('download_dir').value.trim(),theme_accent:selectedAccent,color_mode:selectedMode,search_engine:document.getElementById('search_engine').value,show_bookmarks_bar:document.getElementById('show_bookmarks_bar').checked,tab_sleep_sec:parseInt(document.getElementById('tab_sleep_sec').value,10)||0,restore_tabs:document.getElementById('restore_tabs').checked}};\
          if(window.chrome&&window.chrome.webview)window.chrome.webview.postMessage(JSON.stringify(payload));\
        }}\
        document.querySelectorAll('.swatch').forEach(b=>b.addEventListener('click',()=>{{selectedAccent=b.dataset.accent;document.querySelectorAll('.swatch').forEach(x=>x.classList.remove('active'));b.classList.add('active');emitLiveSave();}}));\
        document.querySelectorAll('.mode-btn').forEach(b=>b.addEventListener('click',()=>{{selectedMode=b.dataset.mode;document.querySelectorAll('.mode-btn').forEach(x=>x.classList.remove('active'));b.classList.add('active');emitLiveSave();}}));\
        document.querySelectorAll('.live-ctrl').forEach(el=>el.addEventListener('change',emitLiveSave));\
        document.querySelectorAll('.live-input').forEach(el=>el.addEventListener('input',()=>{{clearTimeout(debounceTimer);debounceTimer=setTimeout(emitLiveSave,320);}}));\
        document.querySelectorAll('.nav-btn').forEach(b=>b.addEventListener('click',()=>{{document.querySelectorAll('.nav-btn').forEach(x=>x.classList.remove('active'));b.classList.add('active');const t=document.getElementById(b.dataset.sec);if(t)t.scrollIntoView({{behavior:'smooth'}});}}));\
        document.getElementById('filter').addEventListener('input',(e)=>{{const q=e.target.value.trim().toLowerCase();document.querySelectorAll('.section').forEach(sec=>{{sec.style.display=!q||sec.textContent.toLowerCase().includes(q)?'':'none';}});}});\
        </script></body></html>",
        settings.dl_max_active,
        settings.dl_segments_per_file,
        settings.dl_global_kbps,
        settings.tab_sleep_sec,
        serde_json::to_string(&settings.theme_accent).unwrap_or_else(|_| "\"ocean\"".into()),
        serde_json::to_string(&settings.color_mode).unwrap_or_else(|_| "\"dark\"".into()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_instant_live_settings_without_save_button() {
        let s = Settings {
            adblock: false,
            dl_max_active: 6,
            dl_segments_per_file: 12,
            dl_global_kbps: 2048,
            download_dir: r"D:\Downloads".into(),
            theme_accent: "aurora".into(),
            color_mode: "nordic".into(),
            ..Settings::default()
        };
        let html = render_settings_html(&s, true, "sec-tok-1");
        assert!(!html.contains("Save &amp; Apply"));
        assert!(html.contains("emitLiveSave()"));
        assert!(html.contains("data-mode='light'"));
        assert!(html.contains("data-mode='sepia'"));
        assert!(html.contains("data-mode='nordic'"));
        assert!(html.contains("data-mode='dark'"));
        assert!(html.contains("data-mode='oled'"));
        assert!(html.contains("sec-tok-1"));
    }
}
