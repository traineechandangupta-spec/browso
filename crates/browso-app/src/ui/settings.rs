//! Built-in categorized `browso://settings` page with live search filter,
//! Appearance (Dark/Light/AMOLED + 7 accent themes), General, Downloads,
//! Privacy, Performance, and Shortcuts sections wired via `ipc_token`-gated IPC.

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

    let banner = if saved_banner {
        "<div class='banner'>Settings saved and applied live across Browso.</div>"
    } else {
        ""
    };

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
        let cls = if settings.color_mode.eq_ignore_ascii_case(id) {
            "mode-btn active"
        } else {
            "mode-btn"
        };
        format!("<button type='button' class='{cls}' data-mode='{id}'>{label}</button>")
    };
    let mode_buttons = format!(
        "{}{}{}",
        mode_btn("dark", "Dark"),
        mode_btn("light", "Light"),
        mode_btn("amoled", "AMOLED"),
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
        body{{background:var(--bg);color:var(--text);font-family:'Segoe UI',system-ui,sans-serif;display:flex;min-height:100vh}}\
        aside{{width:250px;background:var(--panel);border-right:1px solid var(--border);padding:18px 14px;display:flex;flex-direction:column;gap:8px;position:sticky;top:0;height:100vh}}\
        .search{{width:100%;padding:9px 12px;border-radius:10px;border:1px solid var(--border);background:var(--bg);color:var(--text);font-size:13px;outline:none;margin-bottom:8px}}\
        .search:focus{{border-color:var(--accent)}}\
        .nav-group{{font-size:11px;text-transform:uppercase;letter-spacing:.06em;color:var(--muted);padding:10px 10px 4px}}\
        .nav-btn{{text-align:left;background:transparent;border:none;color:var(--text);padding:9px 12px;border-radius:10px;font-size:13px;cursor:pointer}}\
        .nav-btn:hover{{background:var(--surface)}}\
        .nav-btn.active{{background:var(--accent-grad);color:#fff;font-weight:600}}\
        main{{flex:1;padding:28px 36px;max-width:860px}}\
        h1{{font-size:24px;font-weight:600;margin-bottom:6px}}\
        .sub{{color:var(--muted);font-size:13px;margin-bottom:20px}}\
        .banner{{background:rgba(16,185,129,0.16);border:1px solid #10b981;color:#34d399;padding:10px 14px;border-radius:10px;margin-bottom:18px;font-size:13px}}\
        .section{{background:var(--panel);border:1px solid var(--border);border-radius:14px;padding:18px 20px;margin-bottom:16px}}\
        .section h2{{font-size:15px;font-weight:600;margin-bottom:14px}}\
        .row{{display:flex;align-items:center;justify-content:space-between;gap:16px;padding:10px 0;border-top:1px solid var(--border)}}\
        .row:first-of-type{{border-top:none;padding-top:0}}\
        .lbl{{font-size:14px;font-weight:500}}\
        .hint{{font-size:12px;color:var(--muted);margin-top:2px}}\
        input[type=number],input[type=text],select{{background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:8px;padding:8px 10px;font-size:13px;outline:none}}\
        input[type=text]{{width:300px}}\
        input[type=number]{{width:110px}}\
        input[type=checkbox]{{width:18px;height:18px;accent-color:var(--accent);cursor:pointer}}\
        .swatches{{display:grid;grid-template-columns:repeat(auto-fill,minmax(108px,1fr));gap:10px;margin-top:8px}}\
        .swatch{{background:var(--bg);border:2px solid var(--border);border-radius:12px;padding:8px;color:var(--text);font-size:12px;cursor:pointer;display:flex;flex-direction:column;gap:6px;align-items:center}}\
        .swatch.active{{border-color:var(--accent)}}\
        .swatch-bar{{width:100%;height:26px;border-radius:8px;display:block}}\
        .modes{{display:flex;gap:8px}}\
        .mode-btn{{background:var(--bg);border:1px solid var(--border);color:var(--text);padding:7px 14px;border-radius:8px;font-size:13px;cursor:pointer}}\
        .mode-btn.active{{background:var(--accent-grad);border-color:transparent;color:#fff;font-weight:600}}\
        .save-bar{{position:sticky;bottom:16px;display:flex;justify-content:flex-end;gap:10px;margin-top:12px}}\
        .btn{{background:var(--accent-grad);color:#fff;border:none;border-radius:10px;padding:10px 20px;font-size:14px;font-weight:600;cursor:pointer;box-shadow:0 8px 20px rgba(0,0,0,0.25)}}\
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
          <h1>Settings</h1>\
          <div class='sub'>Changes apply immediately across Browso and persist via Lane 1 storage.</div>\
          {banner}\
          <section class='section' id='sec-general'>\
            <h2>General</h2>\
            <div class='row'><div><div class='lbl'>Default Search Engine</div><div class='hint'>Used when address bar input is not a URL</div></div>\
              <select id='search_engine'>{search_options}</select></div>\
            <div class='row'><div><div class='lbl'>Show Bookmarks Bar</div><div class='hint'>Quick-access bar below the toolbar (Ctrl+Shift+B)</div></div>\
              <input id='show_bookmarks_bar' type='checkbox' {bm_checked}/></div>\
            <div class='row'><div><div class='lbl'>Restore Tabs on Startup</div><div class='hint'>Keep your previous session ready when Browso opens</div></div>\
              <input id='restore_tabs' type='checkbox' {restore_checked}/></div>\
          </section>\
          <section class='section' id='sec-appearance'>\
            <h2>Appearance</h2>\
            <div class='row'><div><div class='lbl'>Color Mode</div><div class='hint'>Applies to native chrome and built-in pages</div></div>\
              <div class='modes'>{mode_buttons}</div></div>\
            <div style='padding-top:12px'><div class='lbl'>Accent Theme</div>\
              <div class='swatches'>{swatches}</div></div>\
          </section>\
          <section class='section' id='sec-downloads'>\
            <h2>IDM-Style Download Manager</h2>\
            <div class='row'><div><div class='lbl'>Download Directory</div><div class='hint'>Leave empty for default profile Downloads folder</div></div>\
              <input id='download_dir' type='text' value='{dl_dir}' placeholder='Default Downloads folder'/></div>\
            <div class='row'><div><div class='lbl'>Max Concurrent Downloads</div><div class='hint'>Simultaneous active jobs (1–16)</div></div>\
              <input id='dl_max_active' type='number' min='1' max='16' value='{}'/></div>\
            <div class='row'><div><div class='lbl'>Segments per Download</div><div class='hint'>Parallel HTTP Range streams per file (1–16)</div></div>\
              <input id='dl_segments_per_file' type='number' min='1' max='16' value='{}'/></div>\
            <div class='row'><div><div class='lbl'>Multi-Segment Acceleration</div><div class='hint'>Split Range-capable files across parallel WinHTTP connections</div></div>\
              <input id='dl_segmentation_enabled' type='checkbox' {seg_checked}/></div>\
            <div class='row'><div><div class='lbl'>Global Bandwidth Cap (KB/s)</div><div class='hint'>0 = unlimited; updates TokenBucket rate live</div></div>\
              <input id='dl_global_kbps' type='number' min='0' max='1000000' value='{}'/></div>\
          </section>\
          <section class='section' id='sec-privacy'>\
            <h2>Privacy &amp; Adblock</h2>\
            <div class='row'><div><div class='lbl'>Built-in EasyList / EasyPrivacy Blocker</div><div class='hint'>Blocks ads and trackers natively inside WebResourceRequested</div></div>\
              <input id='adblock' type='checkbox' {adblock_checked}/></div>\
          </section>\
          <section class='section' id='sec-perf'>\
            <h2>Performance</h2>\
            <div class='row'><div><div class='lbl'>Background Tab Sleep (seconds)</div><div class='hint'>0 = never sleep inactive tabs</div></div>\
              <input id='tab_sleep_sec' type='number' min='0' max='86400' value='{}'/></div>\
          </section>\
          <section class='section' id='sec-shortcuts'>\
            <h2>Keyboard Shortcuts &amp; About</h2>\
            <div class='row'><div class='lbl'>Focus Address Bar</div><span class='kbd'>Ctrl + L</span></div>\
            <div class='row'><div class='lbl'>New Tab</div><span class='kbd'>Ctrl + T</span></div>\
            <div class='row'><div class='lbl'>Downloads Manager</div><span class='kbd'>Ctrl + J</span></div>\
            <div class='row'><div class='lbl'>Open Local Media Player</div><span class='kbd'>Ctrl + O</span></div>\
            <div class='row'><div class='lbl'>Toggle Bookmarks Bar</div><span class='kbd'>Ctrl + Shift + B</span></div>\
            <div class='row'><div class='lbl'>Settings</div><span class='kbd'>Ctrl + ,</span></div>\
            <div class='row'><div><div class='lbl'>Browso</div><div class='hint'>Version 1.0.0 · Native Win32 + WebView2 + WinHTTP Range Engine</div></div></div>\
          </section>\
          <div class='save-bar'><button class='btn' type='button' id='save-btn'>Save &amp; Apply</button></div>\
        </main>\
        <script>\
        const TOKEN={token_json};\
        let selectedAccent={};\
        let selectedMode={};\
        document.querySelectorAll('.swatch').forEach(b=>b.addEventListener('click',()=>{{selectedAccent=b.dataset.accent;document.querySelectorAll('.swatch').forEach(x=>x.classList.remove('active'));b.classList.add('active');}}));\
        document.querySelectorAll('.mode-btn').forEach(b=>b.addEventListener('click',()=>{{selectedMode=b.dataset.mode;document.querySelectorAll('.mode-btn').forEach(x=>x.classList.remove('active'));b.classList.add('active');}}));\
        document.querySelectorAll('.nav-btn').forEach(b=>b.addEventListener('click',()=>{{document.querySelectorAll('.nav-btn').forEach(x=>x.classList.remove('active'));b.classList.add('active');const t=document.getElementById(b.dataset.sec);if(t)t.scrollIntoView({{behavior:'smooth'}});}}));\
        document.getElementById('filter').addEventListener('input',(e)=>{{const q=e.target.value.trim().toLowerCase();document.querySelectorAll('.section').forEach(sec=>{{sec.style.display=!q||sec.textContent.toLowerCase().includes(q)?'':'none';}});}});\
        document.getElementById('save-btn').addEventListener('click',()=>{{const payload={{token:TOKEN,cmd:'save_settings',adblock:document.getElementById('adblock').checked,dl_max_active:parseInt(document.getElementById('dl_max_active').value,10)||4,dl_segments_per_file:parseInt(document.getElementById('dl_segments_per_file').value,10)||8,dl_global_kbps:parseInt(document.getElementById('dl_global_kbps').value,10)||0,dl_segmentation_enabled:document.getElementById('dl_segmentation_enabled').checked,download_dir:document.getElementById('download_dir').value.trim(),theme_accent:selectedAccent,color_mode:selectedMode,search_engine:document.getElementById('search_engine').value,show_bookmarks_bar:document.getElementById('show_bookmarks_bar').checked,tab_sleep_sec:parseInt(document.getElementById('tab_sleep_sec').value,10)||0,restore_tabs:document.getElementById('restore_tabs').checked}};if(window.chrome&&window.chrome.webview)window.chrome.webview.postMessage(JSON.stringify(payload));}});\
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
    fn renders_categorized_settings_with_themes_and_token() {
        let s = Settings {
            adblock: false,
            dl_max_active: 6,
            dl_segments_per_file: 12,
            dl_global_kbps: 2048,
            download_dir: r"D:\Downloads".into(),
            theme_accent: "aurora".into(),
            color_mode: "amoled".into(),
            ..Settings::default()
        };
        let html = render_settings_html(&s, true, "sec-tok-1");
        assert!(html.contains("Settings saved and applied live"));
        assert!(html.contains("sec-tok-1"));
        assert!(html.contains("data-accent='aurora'"));
        assert!(html.contains("data-mode='amoled'"));
        assert!(html.contains("D:\\Downloads"));
    }
}
