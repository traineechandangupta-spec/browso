use std::collections::BinaryHeap;
use std::cmp::Ordering as CmpOrdering;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use browso_core::adblock::FilterEngine;
use browso_core::model::DownloadSegment;
use crossbeam_channel::{Receiver, Sender};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum JobPriority {
    Low = 0,
    Normal = 1,
    High = 2,
}

#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl CancellationToken {
    pub fn new() -> Self { Self::default() }
    pub fn cancel(&self) { self.cancelled.store(true, Ordering::Release); }
    pub fn is_cancelled(&self) -> bool { self.cancelled.load(Ordering::Acquire) }
}

pub trait WakeupNotifier: Send + Sync + 'static {
    fn notify(&self);
}

#[derive(Clone)]
pub struct CoalescedWakeup {
    pending: Arc<AtomicBool>,
    notifier: Arc<dyn WakeupNotifier>,
}

impl CoalescedWakeup {
    pub fn new(notifier: Arc<dyn WakeupNotifier>) -> Self {
        Self { pending: Arc::new(AtomicBool::new(false)), notifier }
    }
    pub fn signal(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            self.notifier.notify();
        }
    }
    pub fn clear(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

pub struct FnWakeup<F: Fn() + Send + Sync + 'static>(pub F);
impl<F: Fn() + Send + Sync + 'static> WakeupNotifier for FnWakeup<F> {
    fn notify(&self) { (self.0)(); }
}

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    ProfileLoaded { bookmarks: usize, history: usize },
    PersistError { file: &'static str, err: String },
    AdblockCompiled(Arc<FilterEngine>),
    WallpaperDecoded { gen_id: u64, width: u32, height: u32 },
    TranslateResult { req_id: u64, result: Result<String, String> },
    DownloadSnapshot { active: usize, total_bps: u64 },
    DownloadRequested { url: String, suggested_filename: Option<String>, private: bool },
    DownloadControl { action: String, id: String },
    DownloadProgress {
        id: String,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        speed_bps: u64,
        etag: Option<String>,
        last_modified: Option<String>,
        segments: Vec<DownloadSegment>,
    },
    DownloadFinished { id: String, final_path: String, total_bytes: u64, sha256: String },
    DownloadFailed { id: String, error: String, canceled: bool },
    NavigateRequested { input: String },
    SettingsUpdate {
        adblock: bool,
        dl_max_active: u32,
        dl_segments_per_file: u32,
        dl_global_kbps: u64,
        dl_segmentation_enabled: bool,
        download_dir: String,
        theme_accent: String,
        color_mode: String,
        search_engine: String,
        show_bookmarks_bar: bool,
        tab_sleep_sec: u32,
        restore_tabs: bool,
    },
    MediaProbed { tab_id: u64, title: String },
    SubtitleConverted { tab_id: u64, vtt: String },
    UpdateAvailable { version: String, download_url: String, sha256: String },
    SyncCompleted { merged_bookmarks: usize },
    ExtensionReady { id: String, ok: bool },
    BookmarkAction { action: String, id: String, title: String, url: String },
    HistoryClear,
    NoteAction { action: String, id: String, title: String, body: String },
    PasswordAction { action: String, id: String, origin: String, username: String, password: String },
    ExtensionAction { action: String, id: String, path: String },
    TriggerOAuthLogin,
    TriggerSync,
    TriggerUpdateCheck,
    TranslateRequest { req_id: u64, text: String, target_lang: String },
    ImportBrowserData { browser: String },
    OpenInternalPage(String),
    TabTitleUpdated { tab_id: u64, title: String },
    TabUrlUpdated { tab_id: u64, url: String },
    FaviconLoaded { host: String, bytes: Vec<u8> },
    OpenTabRequested { url: String },
}

struct PrioritizedJob {
    priority: JobPriority,
    seq: u64,
    task: Box<dyn FnOnce() + Send + 'static>,
}

impl PartialEq for PrioritizedJob {
    fn eq(&self, other: &Self) -> bool { self.priority == other.priority && self.seq == other.seq }
}
impl Eq for PrioritizedJob {}
impl PartialOrd for PrioritizedJob {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> { Some(self.cmp(other)) }
}
impl Ord for PrioritizedJob {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        self.priority.cmp(&other.priority).then_with(|| other.seq.cmp(&self.seq))
    }
}

struct QueueState {
    heap: BinaryHeap<PrioritizedJob>,
    shutdown: bool,
}

pub struct ComputePool {
    state: Arc<(Mutex<QueueState>, Condvar)>,
    seq: AtomicU64,
    workers: Vec<JoinHandle<()>>,
    tx: Sender<WorkerEvent>,
    wakeup: CoalescedWakeup,
}

impl ComputePool {
    pub fn new(tx: Sender<WorkerEvent>, wakeup: CoalescedWakeup) -> Self {
        let cores = thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
        let worker_count = cores.saturating_sub(1).clamp(2, 4);
        Self::with_threads(worker_count, tx, wakeup)
    }

    pub fn with_threads(count: usize, tx: Sender<WorkerEvent>, wakeup: CoalescedWakeup) -> Self {
        let state = Arc::new((
            Mutex::new(QueueState { heap: BinaryHeap::new(), shutdown: false }),
            Condvar::new(),
        ));
        let mut workers = Vec::with_capacity(count);
        for idx in 0..count {
            let st = Arc::clone(&state);
            let handle = thread::Builder::new()
                .name(format!("browso-compute-{idx}"))
                .spawn(move || loop {
                    let job = {
                        let (lock, cv) = &*st;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while guard.heap.is_empty() && !guard.shutdown {
                            guard = cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        if guard.shutdown && guard.heap.is_empty() {
                            break;
                        }
                        guard.heap.pop()
                    };
                    if let Some(j) = job {
                        (j.task)();
                    }
                })
                .expect("spawn compute worker");
            workers.push(handle);
        }
        Self { state, seq: AtomicU64::new(0), workers, tx, wakeup }
    }

    pub fn spawn<F>(&self, priority: JobPriority, f: F)
    where
        F: FnOnce(&Sender<WorkerEvent>, &CoalescedWakeup) + Send + 'static,
    {
        let tx = self.tx.clone();
        let wakeup = self.wakeup.clone();
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.heap.push(PrioritizedJob {
            priority,
            seq,
            task: Box::new(move || f(&tx, &wakeup)),
        });
        cv.notify_one();
    }

    pub fn create_channel() -> (Sender<WorkerEvent>, Receiver<WorkerEvent>) {
        crossbeam_channel::bounded(512)
    }
}

impl Drop for ComputePool {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.state;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.shutdown = true;
            cv.notify_all();
        }
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}
