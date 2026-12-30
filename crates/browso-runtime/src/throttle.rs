use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::pool::CancellationToken;

#[derive(Clone)]
pub struct TokenBucket {
    bytes_per_sec: Arc<AtomicU64>,
    state: Arc<Mutex<BucketState>>,
}

struct BucketState {
    tokens: f64,
    last_refill: Instant,
}

impl TokenBucket {
    pub fn new(bytes_per_sec: u64) -> Self {
        Self {
            bytes_per_sec: Arc::new(AtomicU64::new(bytes_per_sec)),
            state: Arc::new(Mutex::new(BucketState {
                tokens: bytes_per_sec as f64,
                last_refill: Instant::now(),
            })),
        }
    }

    pub fn unlimited() -> Self { Self::new(0) }

    pub fn set_rate(&self, bytes_per_sec: u64) {
        self.bytes_per_sec.store(bytes_per_sec, Ordering::Release);
    }

    pub fn rate(&self) -> u64 {
        self.bytes_per_sec.load(Ordering::Acquire)
    }

    /// Cooperatively consumes `bytes`, waking every <= 50ms to check `cancel`.
    /// Returns `false` if canceled before tokens became available.
    pub fn consume(&self, bytes: u64, cancel: &CancellationToken) -> bool {
        if bytes == 0 {
            return !cancel.is_cancelled();
        }
        loop {
            if cancel.is_cancelled() {
                return false;
            }
            let rate = self.rate();
            if rate == 0 {
                return true;
            }
            let wait_ms = {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                let elapsed = now.duration_since(st.last_refill).as_secs_f64();
                st.last_refill = now;
                let max_burst = (rate as f64).max(bytes as f64);
                st.tokens = (st.tokens + elapsed * rate as f64).min(max_burst);
                if st.tokens >= bytes as f64 {
                    st.tokens -= bytes as f64;
                    return true;
                }
                let deficit = bytes as f64 - st.tokens;
                ((deficit / rate as f64) * 1000.0).ceil() as u64
            };
            thread::sleep(Duration::from_millis(wait_ms.clamp(1, 50)));
        }
    }
}
