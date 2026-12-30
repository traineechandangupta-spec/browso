//! Clean-room built-in `browso://` internal pages:
//! `browso://history`, `browso://bookmarks`, `browso://notes`,
//! `browso://passwords`, `browso://extensions`, `browso://memory`, `browso://translate`.

use browso_core::model::{
    Bookmark, ExtensionRecord, NoteEntry, PasswordEntry, Settings, Visit,
};
use browso_runtime::telemetry::Telemetry;

use crate::ui::lang::strings_for;
use crate::ui::theme::ThemePalette;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn page_shell(title: &str, subtitle: &str, settings: &Settings, ipc_token: &str, body: &str, script: &str) -> String {
    let css_vars = ThemePalette::from_settings(settings).css_vars();
    let tok = serde_json::to_string(ipc_token).unwrap_or_else(|_| "\"\"".into());
    format!(
        "<!doctype html><html lang='en'><head><meta charset='utf-8'/><title>{title} — Browso</title><style>\
        :root{{{css_vars}}}\
        *{{box-sizing:border-box;margin:0;padding:0}}\
        body{{background:var(--bg);color:var(--text);font:13px/1.5 'Segoe UI',system-ui,sans-serif;padding:28px 20px}}\
        .wrap{{max-width:880px;margin:0 auto;display:flex;flex-direction:column;gap:14px}}\
        .hero{{background:var(--accent-grad);border-radius:16px;padding:22px 26px;color:#fff;box-shadow:0 12px 28px rgba(0,0,0,0.25)}}\
        .hero h1{{font-size:23px;font-weight:600;margin-bottom:4px}}\
        .hero p{{font-size:13px;opacity:.9}}\
        .nav{{display:flex;flex-wrap:wrap;gap:8px}}\
        .chip{{background:var(--panel);border:1px solid var(--border);color:var(--text);border-radius:999px;padding:6px 13px;font-size:12px;cursor:pointer}}\
        .chip:hover{{border-color:var(--accent)}}\
        .card{{background:var(--panel);border:1px solid var(--border);border-radius:14px;padding:16px 18px;display:flex;flex-direction:column;gap:10px}}\
        .row{{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:10px 0;border-top:1px solid var(--border)}}\
        .row:first-child{{border-top:none;padding-top:0}}\
        .meta{{min-width:0;flex:1}}\
        .title{{font-size:14px;font-weight:600;word-break:break-word}}\
        .sub{{font-size:12px;color:var(--muted);word-break:break-all}}\
        .form{{display:flex;flex-wrap:wrap;gap:8px}}\
        input,textarea,select{{background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:10px;padding:9px 12px;font-size:13px;outline:none}}\
        input:focus,textarea:focus{{border-color:var(--accent)}}\
        textarea{{width:100%;min-height:90px;resize:vertical;font-family:inherit}}\
        button{{padding:8px 14px;border-radius:10px;border:1px solid var(--border);background:var(--surface);color:var(--text);cursor:pointer;font-size:12px;font-weight:500}}\
        button:hover{{border-color:var(--accent)}}\
        button.primary{{background:var(--accent-grad);border-color:transparent;color:#fff;font-weight:600}}\
        .grid{{display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:12px}}\
        .stat{{background:var(--panel);border:1px solid var(--border);border-radius:14px;padding:16px}}\
        .stat-v{{font-size:24px;font-weight:600;margin-top:4px}}\
        .empty{{text-align:center;color:var(--muted);padding:26px}}\
        </style></head><body>\
        <div class='wrap'>\
          <div class='hero'><h1>{title}</h1><p>{subtitle}</p></div>\
          <div class='nav'>\
            <button class='chip' onclick=\"nav('browso://home')\">Home</button>\
            <button class='chip' onclick=\"nav('browso://bookmarks')\">Bookmarks</button>\
            <button class='chip' onclick=\"nav('browso://history')\">History</button>\
            <button class='chip' onclick=\"nav('browso://notes')\">Notes</button>\
            <button class='chip' onclick=\"nav('browso://passwords')\">Passwords</button>\
            <button class='chip' onclick=\"nav('browso://extensions')\">Extensions</button>\
            <button class='chip' onclick=\"nav('browso://memory')\">Memory</button>\
            <button class='chip' onclick=\"nav('browso://translate')\">Translate</button>\
            <button class='chip' onclick=\"nav('browso://downloads')\">Downloads</button>\
            <button class='chip' onclick=\"nav('browso://settings')\">Settings</button>\
          </div>\
          {body}\
        </div>\
        <script>\
        const TOKEN={tok};\
        function post(msg){{if(window.chrome&&window.chrome.webview)window.chrome.webview.postMessage(JSON.stringify(Object.assign({{token:TOKEN}},msg)));}}\
        function nav(input){{post({{cmd:'navigate',input}});}}\
        {script}\
        </script></body></html>"
    )
}

pub fn render_history_html(visits: &[Visit], settings: &Settings, ipc_token: &str) -> String {
    let l = strings_for(&settings.language);
    let mut rows = String::new();
    for v in visits.iter().rev().take(200) {
        let url_e = esc(&v.url);
        let title_e = if v.title.is_empty() { url_e.clone() } else { esc(&v.title) };
        rows.push_str(&format!(
            "<div class='row'><div class='meta'><div class='title'>{title_e}</div><div class='sub'>{url_e}</div></div>\
             <button onclick=\"nav('{url_e}')\">Open</button></div>"
        ));
    }
    if rows.is_empty() {
        rows.push_str("<div class='empty'>No browsing history recorded yet.</div>");
    }
    let body = format!(
        "<div class='form'><button onclick=\"post({{cmd:'history_clear'}})\">Clear Browsing History</button></div>\
         <div class='card'>{rows}</div>"
    );
    page_shell(l.history, "Recent pages visited in normal tabs (stored locally in history.json)", settings, ipc_token, &body, "")
}

pub fn render_bookmarks_html(bookmarks: &[Bookmark], settings: &Settings, ipc_token: &str) -> String {
    let l = strings_for(&settings.language);
    let mut rows = String::new();
    for b in bookmarks.iter().filter(|b| !b.deleted).rev() {
        let id_e = esc(&b.id);
        let url_e = esc(&b.url);
        let title_e = esc(&b.title);
        rows.push_str(&format!(
            "<div class='row'><div class='meta'><div class='title'>{title_e}</div><div class='sub'>{url_e}</div></div>\
             <div style='display:flex;gap:8px'><button onclick=\"nav('{url_e}')\">Open</button>\
             <button onclick=\"post({{cmd:'bookmark_action',action:'delete',id:'{id_e}'}})\">Delete</button></div></div>"
        ));
    }
    if rows.is_empty() {
        rows.push_str("<div class='empty'>No saved bookmarks yet. Add one above or import from Chrome/Edge/Brave.</div>");
    }
    let body = format!(
        "<div class='card'>\
           <form class='form' id='bm-form'>\
             <input id='bm-title' placeholder='Title' style='flex:1' required />\
             <input id='bm-url' type='url' placeholder='https://example.com' style='flex:2' required />\
             <button class='primary' type='submit'>Add Bookmark</button>\
           </form>\
           <div class='form' style='margin-top:6px'>\
             <button onclick=\"post({{cmd:'import_browser',browser:'chrome'}})\">Import from Chrome</button>\
             <button onclick=\"post({{cmd:'import_browser',browser:'edge'}})\">Import from Edge</button>\
             <button onclick=\"post({{cmd:'import_browser',browser:'brave'}})\">Import from Brave</button>\
             <button onclick=\"post({{cmd:'trigger_sync'}})\">Sync with Google Drive</button>\
           </div>\
         </div>\
         <div class='card'>{rows}</div>"
    );
    let script = "document.getElementById('bm-form').addEventListener('submit',(e)=>{e.preventDefault();post({cmd:'bookmark_action',action:'add',title:document.getElementById('bm-title').value,url:document.getElementById('bm-url').value});});";
    page_shell(l.bookmarks, "Saved bookmarks with deterministic CRDT sync & Chromium JSON import", settings, ipc_token, &body, script)
}

pub fn render_notes_html(notes: &[NoteEntry], settings: &Settings, ipc_token: &str) -> String {
    let l = strings_for(&settings.language);
    let mut rows = String::new();
    for n in notes.iter().rev() {
        let id_e = esc(&n.id);
        rows.push_str(&format!(
            "<div class='row'><div class='meta'><div class='title'>{}</div><div class='sub'>{}</div></div>\
             <button onclick=\"post({{cmd:'note_action',action:'delete',id:'{id_e}'}})\">Delete</button></div>",
            esc(&n.title),
            esc(&n.body),
        ));
    }
    if rows.is_empty() {
        rows.push_str("<div class='empty'>No notes yet. Jot down links, ideas, or snippets above.</div>");
    }
    let body = format!(
        "<div class='card'>\
           <form class='form' id='note-form' style='flex-direction:column'>\
             <input id='n-title' placeholder='Note title' required />\
             <textarea id='n-body' placeholder='Write your note...' required></textarea>\
             <div><button class='primary' type='submit'>Save Note</button></div>\
           </form>\
         </div>\
         <div class='card'>{rows}</div>"
    );
    let script = "document.getElementById('note-form').addEventListener('submit',(e)=>{e.preventDefault();post({cmd:'note_action',action:'add',title:document.getElementById('n-title').value,body:document.getElementById('n-body').value});});";
    page_shell(l.notes, "Quick browser scratchpad persisted on Lane 1 (notes.json)", settings, ipc_token, &body, script)
}

pub fn render_passwords_html(entries: &[PasswordEntry], settings: &Settings, ipc_token: &str) -> String {
    let l = strings_for(&settings.language);
    let mut rows = String::new();
    for e in entries.iter().rev() {
        let id_e = esc(&e.id);
        rows.push_str(&format!(
            "<div class='row'><div class='meta'><div class='title'>{}</div><div class='sub'>{} &middot; &bull;&bull;&bull;&bull;&bull;&bull;&bull;&bull; (DPAPI sealed)</div></div>\
             <button onclick=\"post({{cmd:'password_action',action:'delete',id:'{id_e}'}})\">Delete</button></div>",
            esc(&e.origin),
            esc(&e.username),
        ));
    }
    if rows.is_empty() {
        rows.push_str("<div class='empty'>Vault is empty. Credentials are encrypted with Windows DPAPI (CryptProtectData).</div>");
    }
    let body = format!(
        "<div class='card'>\
           <form class='form' id='pw-form'>\
             <input id='pw-origin' placeholder='https://site.example' style='flex:2' required />\
             <input id='pw-user' placeholder='Username / Email' style='flex:1' required />\
             <input id='pw-pass' type='password' placeholder='Password' style='flex:1' required />\
             <button class='primary' type='submit'>Seal &amp; Save</button>\
           </form>\
         </div>\
         <div class='card'>{rows}</div>"
    );
    let script = "document.getElementById('pw-form').addEventListener('submit',(e)=>{e.preventDefault();post({cmd:'password_action',action:'add',origin:document.getElementById('pw-origin').value,username:document.getElementById('pw-user').value,password:document.getElementById('pw-pass').value});});";
    page_shell(l.passwords, "Local password vault encrypted with per-user Windows DPAPI", settings, ipc_token, &body, script)
}

pub fn render_extensions_html(extensions: &[ExtensionRecord], settings: &Settings, ipc_token: &str) -> String {
    let l = strings_for(&settings.language);
    let mut rows = String::new();
    for ext in extensions {
        let id_e = esc(&ext.id);
        let status = if ext.enabled { "Enabled" } else { "Disabled" };
        let toggle_lbl = if ext.enabled { "Disable" } else { "Enable" };
        rows.push_str(&format!(
            "<div class='row'><div class='meta'><div class='title'>{} <span class='sub'>v{} ({status})</span></div><div class='sub'>{}</div></div>\
             <div style='display:flex;gap:8px'>\
               <button onclick=\"post({{cmd:'extension_action',action:'toggle',id:'{id_e}'}})\">{toggle_lbl}</button>\
               <button onclick=\"post({{cmd:'extension_action',action:'remove',id:'{id_e}'}})\">Remove</button>\
             </div></div>",
            esc(&ext.name),
            esc(&ext.version),
            esc(&ext.path),
        ));
    }
    if rows.is_empty() {
        rows.push_str("<div class='empty'>No extensions installed. Enter an unpacked Chromium extension folder containing manifest.json above.</div>");
    }
    let body = format!(
        "<div class='card'>\
           <form class='form' id='cws-form'>\
             <input id='cws-input' placeholder='Chrome Web Store URL or 32-char Extension ID (CRX3 via WinHTTP)' style='flex:1' required />\
             <button class='primary' type='submit'>Install CRX3</button>\
           </form>\
           <form class='form' id='ext-form' style='margin-top:8px'>\
             <input id='ext-path' placeholder='C:\\path\\to\\unpacked-extension-folder' style='flex:1' required />\
             <button type='submit'>Load Unpacked</button>\
           </form>\
         </div>\
         <div class='card'>{rows}</div>"
    );
    let script = "document.getElementById('cws-form').addEventListener('submit',(e)=>{e.preventDefault();post({cmd:'extension_action',action:'install_cws',path:document.getElementById('cws-input').value});});document.getElementById('ext-form').addEventListener('submit',(e)=>{e.preventDefault();post({cmd:'extension_action',action:'install',path:document.getElementById('ext-path').value});});";
    page_shell(l.extensions, "Manage unpacked Chromium extensions & CRX3 packages", settings, ipc_token, &body, script)
}

pub fn current_process_memory_mb() -> (f64, f64) {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows::Win32::System::Threading::GetCurrentProcess;
        let mut pmc = PROCESS_MEMORY_COUNTERS::default();
        let ok = unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut pmc,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            )
            .is_ok()
        };
        if ok {
            let ws = pmc.WorkingSetSize as f64 / (1024.0 * 1024.0);
            let pf = pmc.PagefileUsage as f64 / (1024.0 * 1024.0);
            return (ws, pf);
        }
    }
    (0.0, 0.0)
}

pub fn render_memory_html(
    tab_count: usize,
    active_downloads: usize,
    adblock_rules: usize,
    telemetry: &Telemetry,
    settings: &Settings,
    ipc_token: &str,
) -> String {
    let l = strings_for(&settings.language);
    let (ws_mb, pf_mb) = current_process_memory_mb();
    let report = esc(&telemetry.export_sanitized_report());
    let body = format!(
        "<div class='grid'>\
           <div class='stat'><div class='sub'>Working Set (App Shell)</div><div class='stat-v'>{ws_mb:.1} MB</div></div>\
           <div class='stat'><div class='sub'>Private Commit</div><div class='stat-v'>{pf_mb:.1} MB</div></div>\
           <div class='stat'><div class='sub'>Open Tabs</div><div class='stat-v'>{tab_count}</div></div>\
           <div class='stat'><div class='sub'>Active Downloads</div><div class='stat-v'>{active_downloads}</div></div>\
           <div class='stat'><div class='sub'>Adblock Rules Loaded</div><div class='stat-v'>{adblock_rules}</div></div>\
         </div>\
         <div class='form'>\
           <button class='primary' onclick=\"nav('browso://memory')\">Refresh Snapshot</button>\
           <button onclick=\"post({{cmd:'trigger_update_check'}})\">Check for Browso Updates</button>\
         </div>\
         <div class='card'><div class='title'>Runtime Telemetry</div><pre style='white-space:pre-wrap;font-size:12px;color:var(--muted)'>{report}</pre></div>"
    );
    page_shell(l.memory, "Live Win32 process memory footprint and Lane 0/1/2 telemetry", settings, ipc_token, &body, "")
}

pub fn render_translate_html(
    last_result: Option<&str>,
    settings: &Settings,
    ipc_token: &str,
) -> String {
    let l = strings_for(&settings.language);
    let out_block = match last_result {
        Some(res) => format!("<div class='card'><div class='title'>Translation Result</div><div style='margin-top:6px;white-space:pre-wrap'>{}</div></div>", esc(res)),
        None => String::new(),
    };
    let body = format!(
        "<div class='card'>\
           <form class='form' id='tr-form' style='flex-direction:column'>\
             <textarea id='tr-text' placeholder='Paste text to translate...' required></textarea>\
             <div style='display:flex;gap:8px;align-items:center'>\
               <select id='tr-lang'>\
                 <option value='en'>English</option>\
                 <option value='hi'>Hindi</option>\
                 <option value='id'>Indonesian</option>\
                 <option value='es'>Spanish</option>\
                 <option value='fr'>French</option>\
                 <option value='de'>German</option>\
                 <option value='ja'>Japanese</option>\
               </select>\
               <button class='primary' type='submit'>Translate via WinHTTP</button>\
             </div>\
           </form>\
         </div>\
         {out_block}"
    );
    let script = "document.getElementById('tr-form').addEventListener('submit',(e)=>{e.preventDefault();post({cmd:'translate',text:document.getElementById('tr-text').value,target_lang:document.getElementById('tr-lang').value});});";
    page_shell(l.translate, "On-demand text translation routed through Browso's native HTTP worker", settings, ipc_token, &body, script)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_all_internal_pages_with_ipc_token() {
        let s = Settings::default();
        let t = Telemetry::new();
        assert!(render_history_html(&[], &s, "tok").contains("tok"));
        assert!(render_bookmarks_html(&[], &s, "tok").contains("Import from Chrome"));
        assert!(render_notes_html(&[], &s, "tok").contains("Save Note"));
        assert!(render_passwords_html(&[], &s, "tok").contains("DPAPI"));
        assert!(render_extensions_html(&[], &s, "tok").contains("Load Unpacked"));
        assert!(render_memory_html(3, 1, 50, &t, &s, "tok").contains("Open Tabs"));
        assert!(render_translate_html(Some("Hola"), &s, "tok").contains("Hola"));
    }
}
