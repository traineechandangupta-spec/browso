use browso_download::bridge::validate_download_url;

pub fn should_intercept_webview_download(url: &str, user_enabled: bool) -> bool {
    user_enabled && validate_download_url(url).is_ok()
}
