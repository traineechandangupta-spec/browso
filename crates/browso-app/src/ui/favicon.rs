//! Real site favicon cache, background WinHTTP fetcher, disk persistence, and
//! Windows GDI+ `GdipCreateBitmapFromStream` renderer for tabs, bookmarks bar,
//! and the native GDI+ New Tab speed-dial grid.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use browso_download::default_http_client;
use browso_runtime::pool::{ComputePool, JobPriority, WorkerEvent};

/// Extracts a normalized lowercase hostname from an HTTP(S) URL for favicon keying.
pub fn favicon_host_key(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("browso://") || lower.starts_with("about:") || lower.starts_with("file:") {
        return None;
    }
    let after = lower.split_once("://").map(|(_, r)| r).unwrap_or(&lower);
    let authority = after.split(['/', '?', '#']).next()?;
    let host = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority)
        .split(':')
        .next()?
        .trim_end_matches('.');
    if host.is_empty() || !host.contains('.') {
        None
    } else {
        Some(host.to_string())
    }
}

fn sanitize_host_filename(host: &str) -> String {
    host.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect()
}

pub struct FaviconCache {
    cache_dir: PathBuf,
    bytes_by_host: HashMap<String, Vec<u8>>,
    in_flight: HashSet<String>,
    #[cfg(target_os = "windows")]
    bitmaps: HashMap<String, isize>,
}

impl FaviconCache {
    pub fn new(profile_dir: &Path) -> Self {
        let cache_dir = profile_dir.join("favicons");
        let _ = std::fs::create_dir_all(&cache_dir);
        Self {
            cache_dir,
            bytes_by_host: HashMap::new(),
            in_flight: HashSet::new(),
            #[cfg(target_os = "windows")]
            bitmaps: HashMap::new(),
        }
    }

    pub fn get_bytes(&self, host: &str) -> Option<&[u8]> {
        self.bytes_by_host.get(host).map(|v| v.as_slice())
    }

    pub fn insert_bytes(&mut self, host: String, bytes: Vec<u8>) {
        self.in_flight.remove(&host);
        if bytes.is_empty() || bytes.len() > 512 * 1024 {
            return;
        }
        let disk_path = self.cache_dir.join(format!("{}.bin", sanitize_host_filename(&host)));
        let _ = std::fs::write(&disk_path, &bytes);
        #[cfg(target_os = "windows")]
        {
            if let Some(old) = self.bitmaps.remove(&host) {
                win_gdi_bitmap::dispose_bitmap(old);
            }
            if let Some(bmp) = win_gdi_bitmap::decode_bitmap(&bytes) {
                self.bitmaps.insert(host.clone(), bmp);
            }
        }
        self.bytes_by_host.insert(host, bytes);
    }

    /// Loads a cached favicon from disk if present; otherwise schedules an asynchronous
    /// background fetch on Lane 2 `ComputePool` using `WinHttpClient`.
    pub fn ensure_requested(&mut self, url: &str, pool: &ComputePool) {
        let Some(host) = favicon_host_key(url) else {
            return;
        };
        if self.bytes_by_host.contains_key(&host) || self.in_flight.contains(&host) {
            return;
        }
        let disk_path = self.cache_dir.join(format!("{}.bin", sanitize_host_filename(&host)));
        if let Ok(bytes) = std::fs::read(&disk_path) {
            if !bytes.is_empty() {
                self.insert_bytes(host, bytes);
                return;
            }
        }
        self.in_flight.insert(host.clone());
        pool.spawn(JobPriority::Low, move |tx_c, wk| {
            let client = default_http_client();
            let candidates = [
                format!("https://{host}/favicon.ico"),
                format!("https://www.google.com/s2/favicons?domain={host}&sz=32"),
            ];
            let cancel = browso_runtime::CancellationToken::new();
            for endpoint in candidates {
                if let Ok(reader) = client.fetch_range(&endpoint, 0, Some(256 * 1024), &cancel) {
                    use std::io::Read;
                    let mut bytes = Vec::new();
                    if reader.take(256 * 1024).read_to_end(&mut bytes).is_ok() && bytes.len() >= 16 {
                        let _ = tx_c.send(WorkerEvent::FaviconLoaded { host, bytes });
                        wk.signal();
                        return;
                    }
                }
            }
        });
    }

    #[cfg(target_os = "windows")]
    pub fn draw_for_url(
        &self,
        graphics: *mut windows::Win32::Graphics::GdiPlus::GpGraphics,
        url: &str,
        x: i32,
        y: i32,
        size: i32,
    ) -> bool {
        let Some(host) = favicon_host_key(url) else {
            return false;
        };
        if let Some(&bmp) = self.bitmaps.get(&host) {
            return win_gdi_bitmap::draw_bitmap(graphics, bmp, x, y, size);
        }
        false
    }
}

#[cfg(target_os = "windows")]
impl Drop for FaviconCache {
    fn drop(&mut self) {
        for (_, bmp) in self.bitmaps.drain() {
            win_gdi_bitmap::dispose_bitmap(bmp);
        }
    }
}

#[cfg(target_os = "windows")]
mod win_gdi_bitmap {
    use windows::Win32::Graphics::GdiPlus::{
        GdipCreateBitmapFromStream, GdipDisposeImage, GdipDrawImageRectI, GpBitmap, GpGraphics,
        GpImage,
    };
    use windows::Win32::UI::Shell::SHCreateMemStream;

    pub fn decode_bitmap(bytes: &[u8]) -> Option<isize> {
        let stream = unsafe { SHCreateMemStream(Some(bytes)) }?;
        let mut bmp: *mut GpBitmap = std::ptr::null_mut();
        let status = unsafe { GdipCreateBitmapFromStream(&stream, &mut bmp) };
        if status.0 == 0 && !bmp.is_null() {
            Some(bmp as isize)
        } else {
            None
        }
    }

    pub fn draw_bitmap(graphics: *mut GpGraphics, bmp_ptr: isize, x: i32, y: i32, size: i32) -> bool {
        if graphics.is_null() || bmp_ptr == 0 {
            return false;
        }
        let img = bmp_ptr as *mut GpImage;
        unsafe { GdipDrawImageRectI(graphics, img, x, y, size, size).0 == 0 }
    }

    pub fn dispose_bitmap(bmp_ptr: isize) {
        if bmp_ptr != 0 {
            unsafe {
                let _ = GdipDisposeImage(bmp_ptr as *mut GpImage);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_hosts_and_persists_favicon_bytes() {
        assert_eq!(favicon_host_key("https://GitHub.com/user/repo"), Some("github.com".into()));
        assert_eq!(favicon_host_key("browso://home"), None);
        assert_eq!(favicon_host_key("about:blank"), None);

        let dir = std::env::temp_dir().join(format!("browso_fav_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cache = FaviconCache::new(&dir);
        cache.insert_bytes("example.com".into(), vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0, 0, 0]);
        assert!(cache.get_bytes("example.com").is_some());
        assert!(dir.join("favicons").join("example.com.bin").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
