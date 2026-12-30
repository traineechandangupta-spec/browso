use browso_runtime::telemetry::Telemetry;

pub fn render_diagnostics_html(telemetry: &Telemetry) -> String {
    let report = telemetry.export_sanitized_report().replace('<', "&lt;").replace('>', "&gt;");
    format!(
        "<!doctype html><html><body style='background:#0f1117;color:#e8ecf4;font-family:monospace;padding:16px'><h2>Browso Diagnostics</h2><pre>{report}</pre></body></html>"
    )
}
