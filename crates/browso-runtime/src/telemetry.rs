use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const RING_CAPACITY: usize = 512;

#[derive(Debug, Clone)]
pub struct TraceEvent {
    pub timestamp_ms: u64,
    pub lane: u8,
    pub level: &'static str,
    pub module: &'static str,
    pub message: String,
}

#[derive(Clone)]
pub struct Telemetry {
    inner: Arc<TelemetryInner>,
}

struct TelemetryInner {
    events: Mutex<Vec<TraceEvent>>,
    cursor: AtomicUsize,
    startup_to_shell_paint_ms: AtomicU64,
    webview2_env_ready_ms: AtomicU64,
    ui_event_drain_us: AtomicU64,
    worker_queue_wait_ms: AtomicU64,
}

impl Default for Telemetry {
    fn default() -> Self { Self::new() }
}

impl Telemetry {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(TelemetryInner {
                events: Mutex::new(Vec::with_capacity(RING_CAPACITY)),
                cursor: AtomicUsize::new(0),
                startup_to_shell_paint_ms: AtomicU64::new(0),
                webview2_env_ready_ms: AtomicU64::new(0),
                ui_event_drain_us: AtomicU64::new(0),
                worker_queue_wait_ms: AtomicU64::new(0),
            }),
        }
    }

    pub fn record(&self, lane: u8, level: &'static str, module: &'static str, message: impl Into<String>) {
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let ev = TraceEvent { timestamp_ms: ts, lane, level, module, message: message.into() };
        let mut guard = self.inner.events.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() < RING_CAPACITY {
            guard.push(ev);
        } else {
            let idx = self.inner.cursor.fetch_add(1, Ordering::Relaxed) % RING_CAPACITY;
            guard[idx] = ev;
        }
    }

    pub fn set_startup_to_shell_paint_ms(&self, ms: u64) { self.inner.startup_to_shell_paint_ms.store(ms, Ordering::Relaxed); }
    pub fn set_webview2_env_ready_ms(&self, ms: u64) { self.inner.webview2_env_ready_ms.store(ms, Ordering::Relaxed); }
    pub fn set_ui_event_drain_us(&self, us: u64) { self.inner.ui_event_drain_us.store(us, Ordering::Relaxed); }
    pub fn set_worker_queue_wait_ms(&self, ms: u64) { self.inner.worker_queue_wait_ms.store(ms, Ordering::Relaxed); }

    pub fn startup_to_shell_paint_ms(&self) -> u64 { self.inner.startup_to_shell_paint_ms.load(Ordering::Relaxed) }
    pub fn webview2_env_ready_ms(&self) -> u64 { self.inner.webview2_env_ready_ms.load(Ordering::Relaxed) }
    pub fn ui_event_drain_us(&self) -> u64 { self.inner.ui_event_drain_us.load(Ordering::Relaxed) }
    pub fn worker_queue_wait_ms(&self) -> u64 { self.inner.worker_queue_wait_ms.load(Ordering::Relaxed) }

    pub fn snapshot_events(&self) -> Vec<TraceEvent> {
        self.inner.events.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn export_sanitized_report(&self) -> String {
        let mut out = format!(
            "startup_to_shell_paint_ms={}\nwebview2_env_ready_ms={}\nui_event_drain_us={}\nworker_queue_wait_ms={}\n",
            self.startup_to_shell_paint_ms(),
            self.webview2_env_ready_ms(),
            self.ui_event_drain_us(),
            self.worker_queue_wait_ms(),
        );
        for ev in self.snapshot_events() {
            out.push_str(&format!("[{}] L{} {} {}: {}\n", ev.timestamp_ms, ev.lane, ev.level, ev.module, ev.message));
        }
        out
    }
}
