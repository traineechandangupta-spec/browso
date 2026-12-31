//! Native Windows WinHTTP TLS-capable `HttpStreamClient` for multi-segment
//! HTTPS & HTTP downloads with automatic system proxy support, `HEAD` -> `Range: bytes=0-0`
//! fallback probing, and RAII handle management.

use std::io::Read;
use std::time::Duration;

use browso_runtime::pool::CancellationToken;

use crate::bridge::validate_download_url;
use crate::range::{HttpStreamClient, ProbeInfo, RangeError};

/// Parses the total entity length from an HTTP `Content-Range` header
/// (e.g., `bytes 0-0/1048576` -> `Some(1048576)`).
pub fn parse_content_range_total(header: &str) -> Option<u64> {
    let (_, total_str) = header.trim().rsplit_once('/')?;
    if total_str == "*" {
        return None;
    }
    total_str.trim().parse::<u64>().ok()
}

/// Parses `filename="..."` from a `Content-Disposition` header.
pub fn parse_disposition_filename(header: &str) -> Option<String> {
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix("filename=") {
            let cleaned = rest.trim().trim_matches('"');
            if !cleaned.is_empty() {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub is_https: bool,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

pub fn parse_url_parts(url: &str) -> Result<ParsedUrl, RangeError> {
    validate_download_url(url).map_err(RangeError::InvalidUrl)?;
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    let (is_https, rest) = if lower.starts_with("https://") {
        (true, &trimmed["https://".len()..])
    } else if lower.starts_with("http://") {
        (false, &trimmed["http://".len()..])
    } else {
        return Err(RangeError::UnsupportedScheme(trimmed.to_string()));
    };

    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_string()),
        None => (rest, "/".to_string()),
    };
    let host_port = authority.rsplit_once('@').map(|(_, hp)| hp).unwrap_or(authority);
    let default_port = if is_https { 443 } else { 80 };

    let (host, port) = if let Some(after) = host_port.strip_prefix('[') {
        let (ipv6, tail) = after
            .split_once(']')
            .ok_or_else(|| RangeError::InvalidUrl("malformed IPv6 host".into()))?;
        let port = if let Some(p) = tail.strip_prefix(':') {
            p.parse::<u16>()
                .map_err(|_| RangeError::InvalidUrl("invalid port".into()))?
        } else {
            default_port
        };
        (ipv6.to_string(), port)
    } else if let Some((h, p)) = host_port.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| RangeError::InvalidUrl("invalid port".into()))?;
        (h.to_string(), port)
    } else {
        (host_port.to_string(), default_port)
    };

    Ok(ParsedUrl {
        is_https,
        host,
        port,
        path_and_query,
    })
}

/// Native Windows WinHTTP client supporting TLS 1.2/1.3 HTTPS, automatic system proxy,
/// bounded redirects, and streaming byte-range reads.
#[derive(Debug, Clone)]
pub struct WinHttpClient {
    pub user_agent: String,
    pub timeout: Duration,
    pub max_redirects: u32,
}

impl Default for WinHttpClient {
    fn default() -> Self {
        Self {
            user_agent: "Browso/1.0 (Windows NT 10.0; Win64; x64)".to_string(),
            timeout: Duration::from_secs(30),
            max_redirects: 10,
        }
    }
}

#[cfg(target_os = "windows")]
mod win_backend {
    use super::*;
    use std::ffi::c_void;
    use std::io;

    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Networking::WinHttp::{
        WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
        WINHTTP_OPTION_MAX_HTTP_AUTOMATIC_REDIRECTS, WINHTTP_QUERY_ACCEPT_RANGES,
        WINHTTP_QUERY_CONTENT_DISPOSITION, WINHTTP_QUERY_CONTENT_LENGTH,
        WINHTTP_QUERY_CONTENT_RANGE, WINHTTP_QUERY_ETAG, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_LAST_MODIFIED, WINHTTP_QUERY_STATUS_CODE,
    };

    struct HInternet(*mut c_void);

    // WinHTTP handles are thread-safe when used sequentially from a single reader thread.
    unsafe impl Send for HInternet {}

    impl Drop for HInternet {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    struct WinHttpReader {
        // Strict drop order: request -> connection -> session
        request: HInternet,
        _connection: HInternet,
        _session: HInternet,
        cancel: CancellationToken,
    }

    impl Read for WinHttpReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.cancel.is_cancelled() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "download canceled"));
            }
            if buf.is_empty() {
                return Ok(0);
            }
            let mut bytes_read: u32 = 0;
            let res = unsafe {
                WinHttpReadData(
                    self.request.0,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len().min(u32::MAX as usize) as u32,
                    &mut bytes_read,
                )
            };
            if res.is_err() {
                return Err(io::Error::last_os_error());
            }
            Ok(bytes_read as usize)
        }
    }

    fn open_request(
        client: &WinHttpClient,
        method: &str,
        parsed: &ParsedUrl,
        extra_headers: Option<&str>,
    ) -> Result<(HInternet, HInternet, HInternet, u16), RangeError> {
        let ua = HSTRING::from(&client.user_agent);
        let session_raw = unsafe {
            WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
        if session_raw.is_null() {
            return Err(RangeError::Io(io::Error::last_os_error()));
        }
        let session = HInternet(session_raw);

        let timeout_ms = client.timeout.as_millis().min(i32::MAX as u128) as i32;
        unsafe {
            let _ = WinHttpSetTimeouts(session.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms);
        }

        let host_h = HSTRING::from(&parsed.host);
        let conn_raw = unsafe { WinHttpConnect(session.0, PCWSTR(host_h.as_ptr()), parsed.port, 0) };
        if conn_raw.is_null() {
            return Err(RangeError::Io(io::Error::last_os_error()));
        }
        let connection = HInternet(conn_raw);

        let method_h = HSTRING::from(method);
        let path_h = HSTRING::from(&parsed.path_and_query);
        let flags = if parsed.is_https { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let req_raw = unsafe {
            WinHttpOpenRequest(
                connection.0,
                PCWSTR(method_h.as_ptr()),
                PCWSTR(path_h.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            )
        };
        if req_raw.is_null() {
            return Err(RangeError::Io(io::Error::last_os_error()));
        }
        let request = HInternet(req_raw);

        // Enforce redirect cap (default 10)
        let max_redirs = client.max_redirects;
        unsafe {
            let _ = WinHttpSetOption(
                Some(request.0),
                WINHTTP_OPTION_MAX_HTTP_AUTOMATIC_REDIRECTS,
                Some(&max_redirs.to_ne_bytes()),
            );
        }

        if let Some(hdrs) = extra_headers {
            let hdrs_wide: Vec<u16> = hdrs.encode_utf16().collect();
            unsafe {
                let _ = WinHttpAddRequestHeaders(
                    request.0,
                    &hdrs_wide,
                    WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
                );
            }
        }

        unsafe {
            WinHttpSendRequest(request.0, None, None, 0, 0, 0)
                .map_err(|_| RangeError::Io(io::Error::last_os_error()))?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut())
                .map_err(|_| RangeError::Io(io::Error::last_os_error()))?;
        }

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut c_void),
                &mut status_len,
                std::ptr::null_mut(),
            )
            .map_err(|_| RangeError::Io(io::Error::last_os_error()))?;
        }

        Ok((session, connection, request, status as u16))
    }

    fn query_header_string(req: &HInternet, query: u32) -> Option<String> {
        let mut len: u32 = 0;
        unsafe {
            let _ = WinHttpQueryHeaders(req.0, query, PCWSTR::null(), None, &mut len, std::ptr::null_mut());
        }
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; (len as usize / 2) + 1];
        let mut actual_len = len;
        let ok = unsafe {
            WinHttpQueryHeaders(
                req.0,
                query,
                PCWSTR::null(),
                Some(buf.as_mut_ptr() as *mut c_void),
                &mut actual_len,
                std::ptr::null_mut(),
            )
            .is_ok()
        };
        if !ok {
            return None;
        }
        let chars = (actual_len as usize) / 2;
        let trimmed = &buf[..chars.min(buf.len())];
        let nul_end = trimmed.iter().position(|&c| c == 0).unwrap_or(trimmed.len());
        String::from_utf16(&trimmed[..nul_end]).ok()
    }

    impl HttpStreamClient for WinHttpClient {
        fn probe(&self, url: &str) -> Result<ProbeInfo, RangeError> {
            let parsed = parse_url_parts(url)?;
            let (_sess, _conn, req, status) = open_request(self, "HEAD", &parsed, None)?;

            if status == 405 {
                // Fallback: GET with Range: bytes=0-0 when servers disallow HEAD
                let (_s2, _c2, req2, status2) =
                    open_request(self, "GET", &parsed, Some("Range: bytes=0-0\r\n"))?;
                if status2 != 206 && status2 != 200 {
                    return Err(RangeError::HttpStatus {
                        status: status2,
                        message: "Range fallback probe failed".into(),
                    });
                }
                let content_range = query_header_string(&req2, WINHTTP_QUERY_CONTENT_RANGE);
                let total = content_range
                    .as_deref()
                    .and_then(parse_content_range_total)
                    .or_else(|| {
                        query_header_string(&req2, WINHTTP_QUERY_CONTENT_LENGTH)
                            .and_then(|v| v.parse::<u64>().ok())
                    });
                return Ok(ProbeInfo {
                    accept_ranges: status2 == 206,
                    content_length: total,
                    etag: query_header_string(&req2, WINHTTP_QUERY_ETAG),
                    last_modified: query_header_string(&req2, WINHTTP_QUERY_LAST_MODIFIED),
                    suggested_filename: query_header_string(&req2, WINHTTP_QUERY_CONTENT_DISPOSITION)
                        .as_deref()
                        .and_then(parse_disposition_filename),
                });
            }

            if !(200..300).contains(&status) {
                return Err(RangeError::HttpStatus {
                    status,
                    message: "HEAD probe failed".into(),
                });
            }

            let accept_ranges = query_header_string(&req, WINHTTP_QUERY_ACCEPT_RANGES)
                .map(|v| v.eq_ignore_ascii_case("bytes"))
                .unwrap_or(false);
            let content_length = query_header_string(&req, WINHTTP_QUERY_CONTENT_LENGTH)
                .and_then(|v| v.parse::<u64>().ok());

            Ok(ProbeInfo {
                accept_ranges,
                content_length,
                etag: query_header_string(&req, WINHTTP_QUERY_ETAG),
                last_modified: query_header_string(&req, WINHTTP_QUERY_LAST_MODIFIED),
                suggested_filename: query_header_string(&req, WINHTTP_QUERY_CONTENT_DISPOSITION)
                    .as_deref()
                    .and_then(parse_disposition_filename),
            })
        }

        fn fetch_range(
            &self,
            url: &str,
            start: u64,
            end_inclusive: Option<u64>,
            cancel: &CancellationToken,
        ) -> Result<Box<dyn Read + Send>, RangeError> {
            if cancel.is_cancelled() {
                return Err(RangeError::Canceled);
            }
            let parsed = parse_url_parts(url)?;
            let range_hdr = match end_inclusive {
                Some(end) => format!("Range: bytes={start}-{end}\r\n"),
                None => format!("Range: bytes={start}-\r\n"),
            };
            let (session, connection, request, status) =
                open_request(self, "GET", &parsed, Some(&range_hdr))?;

            if status != 206 && !(status == 200 && start == 0) {
                return Err(RangeError::HttpStatus {
                    status,
                    message: "WinHTTP GET range failed".into(),
                });
            }

            Ok(Box::new(WinHttpReader {
                request,
                _connection: connection,
                _session: session,
                cancel: cancel.clone(),
            }))
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod non_win_backend {
    use super::*;
    use crate::range::StdHttpClient;

    impl HttpStreamClient for WinHttpClient {
        fn probe(&self, url: &str) -> Result<ProbeInfo, RangeError> {
            StdHttpClient { timeout: self.timeout }.probe(url)
        }

        fn fetch_range(
            &self,
            url: &str,
            start: u64,
            end_inclusive: Option<u64>,
            cancel: &CancellationToken,
        ) -> Result<Box<dyn Read + Send>, RangeError> {
            StdHttpClient { timeout: self.timeout }.fetch_range(url, start, end_inclusive, cancel)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_and_http_urls_cleanly() {
        let p = parse_url_parts("https://cdn.example.com/releases/browso.zip?v=1").unwrap();
        assert!(p.is_https);
        assert_eq!(p.host, "cdn.example.com");
        assert_eq!(p.port, 443);
        assert_eq!(p.path_and_query, "/releases/browso.zip?v=1");

        let p2 = parse_url_parts("http://127.0.0.1:8080/blob.bin").unwrap();
        assert!(!p2.is_https);
        assert_eq!(p2.port, 8080);
    }

    #[test]
    fn parses_content_range_and_disposition() {
        assert_eq!(parse_content_range_total("bytes 0-0/1048576"), Some(1_048_576));
        assert_eq!(parse_content_range_total("bytes 0-0/*"), None);
        assert_eq!(
            parse_disposition_filename("attachment; filename=\"Browso-Setup.exe\"").as_deref(),
            Some("Browso-Setup.exe")
        );
    }
}
