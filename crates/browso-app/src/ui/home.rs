//! Clean-room atmospheric New Tab / Home page (`browso://home`) with live clock,
//! greeting, search/URL bar, speed-dial shortcuts, and quick theme/tool links.

use browso_core::model::Settings;

use crate::ui::theme::ThemePalette;

pub struct SpeedDialItem {
    pub label: &'static str,
    pub badge: &'static str,
    pub color: &'static str,
    pub url: &'static str,
}

pub const DEFAULT_SPEED_DIAL: &[SpeedDialItem] = &[
    SpeedDialItem { label: "Google", badge: "G", color: "#4285f4", url: "https://www.google.com" },
    SpeedDialItem { label: "YouTube", badge: "YT", color: "#ef4444", url: "https://www.youtube.com" },
    SpeedDialItem { label: "GitHub", badge: "GH", color: "#6366f1", url: "https://github.com" },
    SpeedDialItem { label: "Wikipedia", badge: "W", color: "#14b8a6", url: "https://www.wikipedia.org" },
    SpeedDialItem { label: "Downloads", badge: "DL", color: "#f59e0b", url: "browso://downloads" },
    SpeedDialItem { label: "Settings", badge: "SET", color: "#8b5cf6", url: "browso://settings" },
];

#[allow(dead_code)]
pub fn render_home_html(settings: &Settings, active_downloads: usize, ipc_token: &str) -> String {
    let palette = ThemePalette::from_settings(settings);
    let css_vars = palette.css_vars();
    let token_json = serde_json::to_string(ipc_token).unwrap_or_else(|_| "\"\"".into());

    let mut tiles = String::new();
    for item in DEFAULT_SPEED_DIAL {
        tiles.push_str(&format!(
            "<button class='tile' data-url='{}'>\
               <span class='tile-icon' style='background:{}'>{}</span>\
               <span class='tile-label'>{}</span>\
             </button>",
            item.url, item.color, item.badge, item.label
        ));
    }

    let dl_pill = if active_downloads > 0 {
        format!("{active_downloads} active download(s)")
    } else {
        "Downloads".to_string()
    };

    let sky_glow = if palette.is_light {
        "radial-gradient(ellipse 80% 55% at 50% 0%, rgba(37,99,235,0.14), transparent 70%), radial-gradient(ellipse 65% 45% at 85% 95%, rgba(6,182,212,0.14), transparent 65%)"
    } else {
        "radial-gradient(ellipse 85% 55% at 50% -5%, rgba(56,189,248,0.16), transparent 70%), radial-gradient(ellipse 65% 50% at 85% 100%, rgba(124,58,237,0.18), transparent 65%)"
    };

    format!(
        "<!doctype html><html lang='en'><head><meta charset='utf-8'/><title>New Tab — Browso</title><style>\
        :root{{{css_vars}}}\
        *{{box-sizing:border-box;margin:0;padding:0}}\
        body{{min-height:100vh;background:var(--bg);background-image:{sky_glow};color:var(--text);font-family:'Segoe UI',system-ui,sans-serif;display:flex;flex-direction:column;justify-content:space-between;overflow-x:hidden}}\
        .center{{flex:1;display:flex;flex-direction:column;align-items:center;justify-content:center;padding:32px 20px;gap:24px}}\
        .clock-wrap{{text-align:center}}\
        .clock{{font-size:64px;font-weight:300;letter-spacing:-0.03em;line-height:1.05}}\
        .greeting{{margin-top:8px;font-size:14px;color:var(--muted)}}\
        .search-form{{width:100%;max-width:620px;position:relative}}\
        .search-box{{width:100%;padding:15px 52px 15px 22px;border-radius:999px;border:1px solid var(--border);background:var(--panel);color:var(--text);font-size:15px;outline:none;box-shadow:0 10px 30px rgba(0,0,0,0.22);transition:border-color .15s,box-shadow .15s}}\
        .search-box:focus{{border-color:var(--accent);box-shadow:0 0 0 3px rgba(59,130,246,0.22)}}\
        .search-btn{{position:absolute;right:8px;top:50%;transform:translateY(-50%);border:none;border-radius:999px;padding:8px 16px;background:var(--accent-grad);color:#fff;font-size:13px;font-weight:600;cursor:pointer}}\
        .grid{{display:grid;grid-template-columns:repeat(auto-fit,minmax(88px,1fr));gap:14px;width:100%;max-width:620px;margin-top:6px}}\
        .tile{{background:transparent;border:none;color:var(--text);display:flex;flex-direction:column;align-items:center;gap:8px;padding:10px 6px;border-radius:14px;cursor:pointer;transition:background .15s,transform .15s}}\
        .tile:hover{{background:var(--surface);transform:translateY(-2px)}}\
        .tile-icon{{width:48px;height:48px;border-radius:14px;display:flex;align-items:center;justify-content:center;color:#fff;font-weight:700;font-size:15px;box-shadow:0 6px 18px rgba(0,0,0,0.25)}}\
        .tile-label{{font-size:12px;color:var(--muted)}}\
        .footer{{display:flex;justify-content:space-between;align-items:center;padding:16px 24px;gap:12px}}\
        .pill{{background:var(--panel);border:1px solid var(--border);color:var(--text);border-radius:999px;padding:8px 14px;font-size:12px;cursor:pointer;display:inline-flex;align-items:center;gap:6px}}\
        .pill:hover{{border-color:var(--accent)}}\
        .dot{{width:8px;height:8px;border-radius:50%;background:var(--accent-grad)}}\
        </style></head><body>\
        <main class='center'>\
          <div class='clock-wrap'>\
            <div class='clock' id='clock'>--:--</div>\
            <div class='greeting' id='greeting'>Welcome to Browso</div>\
          </div>\
          <form class='search-form' id='search-form'>\
            <input class='search-box' id='q' autocomplete='off' placeholder='Search the web or enter an address' autofocus />\
            <button class='search-btn' type='submit'>Go</button>\
          </form>\
          <div class='grid'>{tiles}</div>\
        </main>\
        <footer class='footer'>\
          <div style='display:flex;flex-wrap:wrap;gap:8px'>\
            <button class='pill' data-url='browso://downloads'><span class='dot'></span>{dl_pill}</button>\
            <button class='pill' data-url='browso://bookmarks'>Bookmarks</button>\
            <button class='pill' data-url='browso://history'>History</button>\
            <button class='pill' data-url='browso://notes'>Notes</button>\
            <button class='pill' data-url='browso://passwords'>Passwords</button>\
            <button class='pill' data-url='browso://extensions'>Extensions</button>\
            <button class='pill' data-url='browso://memory'>Memory</button>\
            <button class='pill' data-url='browso://translate'>Translate</button>\
          </div>\
          <button class='pill' data-url='browso://settings'><span class='dot'></span>Appearance &amp; Themes</button>\
        </footer>\
        <script>\
        const TOKEN={token_json};\
        function go(input){{if(window.chrome&&window.chrome.webview)window.chrome.webview.postMessage(JSON.stringify({{token:TOKEN,cmd:'navigate',input}}));}}\
        document.getElementById('search-form').addEventListener('submit',(e)=>{{e.preventDefault();const v=document.getElementById('q').value.trim();if(v)go(v);}});\
        document.querySelectorAll('[data-url]').forEach(el=>el.addEventListener('click',()=>go(el.dataset.url)));\
        function tick(){{\
          const d=new Date();\
          const hh=String(d.getHours()).padStart(2,'0');\
          const mm=String(d.getMinutes()).padStart(2,'0');\
          document.getElementById('clock').textContent=hh+':'+mm;\
          const h=d.getHours();\
          const greet=h<12?'Good morning':(h<18?'Good afternoon':'Good evening');\
          const fmt=d.toLocaleDateString(undefined,{{weekday:'long',month:'long',day:'numeric',year:'numeric'}});\
          document.getElementById('greeting').textContent=greet+' \\u00b7 '+fmt;\
        }}\
        tick();setInterval(tick,1000);\
        </script></body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_home_page_with_token_and_shortcuts() {
        let s = Settings::default();
        let html = render_home_html(&s, 2, "tok-home");
        assert!(html.contains("tok-home"));
        assert!(html.contains("2 active download(s)"));
        assert!(html.contains("browso://settings"));
        assert!(html.contains("Search the web or enter an address"));
    }
}
