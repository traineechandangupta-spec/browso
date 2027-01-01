//! Clean-room text/page translation client using `browso_download::default_http_client()`.

use std::io::Read;

use browso_download::default_http_client;
use browso_runtime::CancellationToken;

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn build_translate_url(text: &str, target_lang: &str) -> String {
    let tl = if target_lang.trim().is_empty() { "en" } else { target_lang.trim() };
    format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={}&dt=t&q={}",
        percent_encode(tl),
        percent_encode(text)
    )
}

/// Parses the nested JSON array returned by Google Translate's lightweight endpoint.
pub fn parse_translate_response(json_text: &str) -> Result<String, String> {
    let v: serde_json::Value =
        serde_json::from_str(json_text).map_err(|e| format!("invalid translate JSON: {e}"))?;
    let Some(sentences) = v.get(0).and_then(|s| s.as_array()) else {
        return Err("missing translation array".into());
    };
    let mut out = String::new();
    for item in sentences {
        if let Some(seg) = item.get(0).and_then(|s| s.as_str()) {
            out.push_str(seg);
        }
    }
    if out.is_empty() {
        return Err("empty translation result".into());
    }
    Ok(out)
}

pub fn translate_text(text: &str, target_lang: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let url = build_translate_url(trimmed, target_lang);
    let client = default_http_client();
    let cancel = CancellationToken::new();
    let mut reader = client.fetch_range(&url, 0, None, &cancel).map_err(|e| format!("translate fetch failed: {e}"))?;
    let mut body = String::new();
    reader
        .read_to_string(&mut body)
        .map_err(|e| format!("translate read failed: {e}"))?;
    parse_translate_response(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_translate_json_payload() {
        let sample = r#"[[["Hello world","Hola mundo",null,null,1]],null,"es"]"#;
        assert_eq!(parse_translate_response(sample).unwrap(), "Hello world");
    }
}
