use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError {
    NotFound,
    InvalidRange,
    Io(String),
}

#[derive(Debug, Clone)]
pub struct RangeResponse {
    pub status: u16,
    pub content_type: &'static str,
    pub content_range: Option<String>,
    pub total_len: u64,
    pub body: Vec<u8>,
}

/// Nonce-scoped virtual host (`https://media.browso.local/<nonce>/<id>`) serving
/// ONLY explicitly user-selected local media handles with HTTP 206 byte ranges.
pub struct MediaBridge {
    nonce: String,
    entries: HashMap<String, PathBuf>,
    next_id: u64,
}

impl MediaBridge {
    pub fn new(nonce: impl Into<String>) -> Self {
        Self { nonce: nonce.into(), entries: HashMap::new(), next_id: 1 }
    }

    pub fn register_user_selected_file(&mut self, path: PathBuf) -> String {
        let id = format!("m{}", self.next_id);
        self.next_id += 1;
        self.entries.insert(id.clone(), path);
        format!("https://media.browso.local/{}/{id}", self.nonce)
    }

    pub fn serve_range_request(&self, path: &str, range_header: Option<&str>) -> Result<RangeResponse, MediaError> {
        let expected_prefix = format!("/{}/", self.nonce);
        let id = path.strip_prefix(&expected_prefix).ok_or(MediaError::NotFound)?;
        let file_path = self.entries.get(id).ok_or(MediaError::NotFound)?;
        let mut f = File::open(file_path).map_err(|e| MediaError::Io(e.to_string()))?;
        let total = f.metadata().map_err(|e| MediaError::Io(e.to_string()))?.len();
        let mime = detect_mime(file_path);

        if let Some(rh) = range_header.and_then(|s| s.strip_prefix("bytes=")) {
            let (a, b) = rh.split_once('-').ok_or(MediaError::InvalidRange)?;
            let start: u64 = a.parse().map_err(|_| MediaError::InvalidRange)?;
            let max_chunk = 1024 * 1024;
            let end: u64 = if b.is_empty() {
                (start + max_chunk - 1).min(total.saturating_sub(1))
            } else {
                b.parse::<u64>().map_err(|_| MediaError::InvalidRange)?.min(total.saturating_sub(1))
            };
            if start > end || start >= total {
                return Err(MediaError::InvalidRange);
            }
            let len = (end - start + 1) as usize;
            let mut body = vec![0u8; len];
            f.seek(SeekFrom::Start(start)).map_err(|e| MediaError::Io(e.to_string()))?;
            f.read_exact(&mut body).map_err(|e| MediaError::Io(e.to_string()))?;
            Ok(RangeResponse {
                status: 206,
                content_type: mime,
                content_range: Some(format!("bytes {start}-{end}/{total}")),
                total_len: total,
                body,
            })
        } else {
            let mut body = Vec::with_capacity(total.min(4 * 1024 * 1024) as usize);
            f.read_to_end(&mut body).map_err(|e| MediaError::Io(e.to_string()))?;
            Ok(RangeResponse { status: 200, content_type: mime, content_range: None, total_len: total, body })
        }
    }
}

fn detect_mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("ts") => "video/mp2t",
        Some("mov") => "video/quicktime",
        Some("avi") => "video/x-msvideo",
        Some("mp3") => "audio/mpeg",
        Some("m4a") => "audio/mp4",
        Some("aac") => "audio/aac",
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("ogg" | "opus") => "audio/ogg",
        Some("vtt") => "text/vtt",
        _ => "application/octet-stream",
    }
}

/// Converts SubRip (`.srt`) captions to WebVTT off the UI thread (Lane 2).
pub fn convert_srt_to_vtt(srt: &str) -> String {
    let mut out = String::from("WEBVTT

");
    for block in srt.replace("
", "
").split("

") {
        let mut lines = block.lines().peekable();
        if let Some(first) = lines.peek() {
            if first.trim().chars().all(|c| c.is_ascii_digit()) && !first.trim().is_empty() {
                lines.next();
            }
        }
        let mut emitted = false;
        for line in lines {
            if line.contains("-->") {
                out.push_str(&line.replace(',', "."));
                out.push('\n');
                emitted = true;
            } else {
                out.push_str(line);
                out.push('\n');
                emitted = true;
            }
        }
        if emitted {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_srt_to_vtt_cleanly() {
        let srt = "1
00:00:01,250 --> 00:00:03,500
Hello Browso!

2
00:00:04,000 --> 00:00:05,000
Line 2";
        let vtt = convert_srt_to_vtt(srt);
        assert!(vtt.starts_with("WEBVTT

"));
        assert!(vtt.contains("00:00:01.250 --> 00:00:03.500"));
        assert!(vtt.contains("Hello Browso!"));
    }
}
