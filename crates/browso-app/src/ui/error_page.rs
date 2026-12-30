//! Custom branded error page rendered when a WebView2 navigation fails
//! (offline, DNS failure, TLS error, connection refused, or timeout).

use browso_core::model::Settings;

use crate::ui::theme::ThemePalette;

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn describe_webview_error_status(status_code: i32) -> (&'static str, &'static str) {
    match status_code {
        1..=5 => (
            "Security certificate issue",
            "Browso could not verify the HTTPS certificate for this site.",
        ),
        6 => (
            "Connection timed out",
            "The server took too long to respond. Check your network and try again.",
        ),
        7 | 8 | 10 => (
            "Could not reach this site",
            "The connection was refused or reset before the page could load.",
        ),
        11 => (
            "Server address not found",
            "DNS lookup failed for this domain. Check the spelling or your internet connection.",
        ),
        14 => (
            "You appear to be offline",
            "No active network connection was detected.",
        ),
        _ => (
            "This page couldn't be loaded",
            "An unexpected network or protocol error interrupted navigation.",
        ),
    }
}

pub fn render_error_page_html(
    url: &str,
    status_code: i32,
    settings: &Settings,
    ipc_token: &str,
) -> String {
    let palette = ThemePalette::from_settings(settings);
    let css_vars = palette.css_vars();
    let (headline, detail) = describe_webview_error_status(status_code);
    let url_esc = html_escape(url);
    let url_json = serde_json::to_string(url).unwrap_or_else(|_| "\"\"".into());
    let token_json = serde_json::to_string(ipc_token).unwrap_or_else(|_| "\"\"".into());

    format!(
        "<!doctype html><html lang='en'><head><meta charset='utf-8'/><title>{headline} · Browso</title><style>\
        :root{{{css_vars}}}\
        *{{box-sizing:border-box;margin:0;padding:0}}\
        body{{background:var(--bg);color:var(--text);font-family:'Segoe UI',system-ui,sans-serif;\
              min-height:100vh;display:flex;align-items:center;justify-content:center;padding:32px}}\
        .card{{max-width:560px;width:100%;background:var(--panel);border:1px solid var(--border);\
               border-radius:18px;padding:34px 36px;box-shadow:0 24px 60px rgba(0,0,0,0.28)}}\
        .badge{{display:inline-block;padding:4px 10px;border-radius:999px;font-size:11px;font-weight:600;\
                letter-spacing:.05em;text-transform:uppercase;background:var(--surface);color:var(--muted);margin-bottom:14px}}\
        h1{{font-size:24px;font-weight:600;margin-bottom:10px}}\
        p{{color:var(--muted);font-size:14px;line-height:1.55;margin-bottom:14px}}\
        .url{{background:var(--bg);border:1px solid var(--border);border-radius:10px;padding:10px 12px;\
              font-family:monospace;font-size:12px;color:var(--text);word-break:break-all;margin-bottom:22px}}\
        .actions{{display:flex;gap:10px;flex-wrap:wrap}}\
        .btn{{border:none;border-radius:10px;padding:10px 18px;font-size:14px;font-weight:600;cursor:pointer}}\
        .primary{{background:var(--accent-grad);color:#fff}}\
        .ghost{{background:var(--surface);color:var(--text);border:1px solid var(--border)}}\
        </style></head><body>\
        <div class='card'>\
          <div class='badge'>ERR_WEBVIEW_{status_code}</div>\
          <h1>{headline}</h1>\
          <p>{detail}</p>\
          <div class='url'>{url_esc}</div>\
          <div class='actions'>\
            <button class='btn primary' id='retry-btn' type='button'>Try Again</button>\
            <button class='btn ghost' id='home-btn' type='button'>New Tab</button>\
          </div>\
        </div>\
        <script>\
        const TOKEN={token_json};\
        const TARGET_URL={url_json};\
        document.getElementById('retry-btn').addEventListener('click',()=>{{if(window.chrome&&window.chrome.webview)window.chrome.webview.postMessage(JSON.stringify({{token:TOKEN,cmd:'navigate',input:TARGET_URL}}));}});\
        document.getElementById('home-btn').addEventListener('click',()=>{{if(window.chrome&&window.chrome.webview)window.chrome.webview.postMessage(JSON.stringify({{token:TOKEN,cmd:'open_page',page:'browso://home'}}));}});\
        </script></body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_escaped_error_page_with_retry_ipc() {
        let html = render_error_page_html(
            "https://bad.example/<script>alert(1)</script>",
            11,
            &Settings::default(),
            "tok-err-1",
        );
        assert!(html.contains("Server address not found"));
        assert!(html.contains("ERR_WEBVIEW_11"));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("tok-err-1"));
    }
}
