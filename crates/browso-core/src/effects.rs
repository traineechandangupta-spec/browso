use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

pub trait FileStore: Send + Sync {
    fn read(&self, path: &str) -> io::Result<Vec<u8>>;
    fn write_atomic(&self, path: &str, data: &[u8]) -> io::Result<()>;
    fn remove(&self, path: &str) -> io::Result<()>;
    fn exists(&self, path: &str) -> bool;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self { method: "GET".to_string(), url: url.into(), headers: Vec::new(), body: None }
    }
    pub fn head(url: impl Into<String>) -> Self {
        Self { method: "HEAD".to_string(), url: url.into(), headers: Vec::new(), body: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

pub trait HttpTransport: Send + Sync {
    fn send(&self, request: HttpRequest) -> io::Result<HttpResponse>;
}

pub trait SecretStore: Send + Sync {
    fn get_secret(&self, key: &str) -> io::Result<Option<String>>;
    fn set_secret(&self, key: &str, value: &str) -> io::Result<()>;
    fn delete_secret(&self, key: &str) -> io::Result<()>;
}

#[derive(Debug, Clone, Default)]
pub struct FakeClock {
    now_ms: Arc<AtomicU64>,
}

impl FakeClock {
    pub fn new(initial_ms: u64) -> Self {
        Self { now_ms: Arc::new(AtomicU64::new(initial_ms)) }
    }
    pub fn advance_ms(&self, delta: u64) -> u64 {
        self.now_ms.fetch_add(delta, Ordering::SeqCst) + delta
    }
    pub fn set_ms(&self, value: u64) {
        self.now_ms.store(value, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, Default)]
pub struct MemoryFileStore {
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl MemoryFileStore {
    pub fn new() -> Self { Self::default() }
}

impl FileStore for MemoryFileStore {
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let g = self.files.lock().unwrap_or_else(|e| e.into_inner());
        g.get(path).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path))
    }
    fn write_atomic(&self, path: &str, data: &[u8]) -> io::Result<()> {
        let mut g = self.files.lock().unwrap_or_else(|e| e.into_inner());
        g.insert(path.to_string(), data.to_vec());
        Ok(())
    }
    fn remove(&self, path: &str) -> io::Result<()> {
        let mut g = self.files.lock().unwrap_or_else(|e| e.into_inner());
        g.remove(path);
        Ok(())
    }
    fn exists(&self, path: &str) -> bool {
        let g = self.files.lock().unwrap_or_else(|e| e.into_inner());
        g.contains_key(path)
    }
}

#[derive(Debug, Clone, Default)]
pub struct FakeSecretStore {
    secrets: Arc<Mutex<HashMap<String, String>>>,
}

impl FakeSecretStore {
    pub fn new() -> Self { Self::default() }
}

impl SecretStore for FakeSecretStore {
    fn get_secret(&self, key: &str) -> io::Result<Option<String>> {
        let g = self.secrets.lock().unwrap_or_else(|e| e.into_inner());
        Ok(g.get(key).cloned())
    }
    fn set_secret(&self, key: &str, value: &str) -> io::Result<()> {
        let mut g = self.secrets.lock().unwrap_or_else(|e| e.into_inner());
        g.insert(key.to_string(), value.to_string());
        Ok(())
    }
    fn delete_secret(&self, key: &str) -> io::Result<()> {
        let mut g = self.secrets.lock().unwrap_or_else(|e| e.into_inner());
        g.remove(key);
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct FakeHttpTransport {
    routes: Arc<Mutex<HashMap<String, HttpResponse>>>,
}

impl FakeHttpTransport {
    pub fn new() -> Self { Self::default() }
    pub fn stub(&self, url: impl Into<String>, response: HttpResponse) {
        let mut g = self.routes.lock().unwrap_or_else(|e| e.into_inner());
        g.insert(url.into(), response);
    }
}

impl HttpTransport for FakeHttpTransport {
    fn send(&self, request: HttpRequest) -> io::Result<HttpResponse> {
        let g = self.routes.lock().unwrap_or_else(|e| e.into_inner());
        g.get(&request.url)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, request.url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_capabilities_work_deterministically() {
        let clk = FakeClock::new(100);
        assert_eq!(clk.advance_ms(50), 150);
        let fs = MemoryFileStore::new();
        fs.write_atomic("a.json", b"{}").unwrap();
        assert!(fs.exists("a.json"));
        let sec = FakeSecretStore::new();
        sec.set_secret("k", "v").unwrap();
        assert_eq!(sec.get_secret("k").unwrap().as_deref(), Some("v"));
    }
}
