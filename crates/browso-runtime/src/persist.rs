use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, Sender};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoreKind {
    Settings,
    Bookmarks,
    History,
    Session,
    Window,
    DownloadsQueue,
    Notes,
    Passwords,
    Extensions,
    OAuthSession,
}

impl StoreKind {
    pub fn filename(self) -> &'static str {
        match self {
            Self::Settings => "settings.json",
            Self::Bookmarks => "bookmarks.json",
            Self::History => "history.json",
            Self::Session => "session.json",
            Self::Window => "window.json",
            Self::DownloadsQueue => "downloads_queue.json",
            Self::Notes => "notes.json",
            Self::Passwords => "passwords.json",
            Self::Extensions => "extensions.json",
            Self::OAuthSession => "oauth_session.json",
        }
    }

    pub fn debounce(self) -> Duration {
        match self {
            Self::Settings | Self::Bookmarks | Self::Notes | Self::Passwords | Self::Extensions | Self::OAuthSession => Duration::from_millis(250),
            Self::Window | Self::DownloadsQueue => Duration::from_millis(500),
            Self::History | Self::Session => Duration::from_millis(1000),
        }
    }
}

enum PersistCmd {
    MarkDirty { kind: StoreKind, payload: Vec<u8>, immediate: bool },
    FlushAndShutdown(Sender<()>),
}

/// Cloneable non-blocking handle for enqueueing debounced or immediate writes on Lane 1.
#[derive(Clone)]
pub struct PersistHandle {
    tx: Sender<PersistCmd>,
}

impl PersistHandle {
    pub fn enqueue(&self, kind: StoreKind, payload: Vec<u8>) {
        let _ = self.tx.send(PersistCmd::MarkDirty { kind, payload, immediate: false });
    }

    pub fn enqueue_immediate(&self, kind: StoreKind, payload: Vec<u8>) {
        let _ = self.tx.send(PersistCmd::MarkDirty { kind, payload, immediate: true });
    }
}

pub struct PersistWorker {
    tx: Sender<PersistCmd>,
    handle: Option<JoinHandle<()>>,
}

impl PersistWorker {
    pub fn start(profile_dir: PathBuf) -> Self {
        let (tx, rx): (Sender<PersistCmd>, Receiver<PersistCmd>) = crossbeam_channel::bounded(256);
        let handle = thread::Builder::new()
            .name("browso-persist".to_string())
            .spawn(move || run_loop(profile_dir, rx))
            .expect("spawn persist worker");
        Self { tx, handle: Some(handle) }
    }

    pub fn handle(&self) -> PersistHandle {
        PersistHandle { tx: self.tx.clone() }
    }

    pub fn enqueue(&self, kind: StoreKind, payload: Vec<u8>) {
        let _ = self.tx.send(PersistCmd::MarkDirty { kind, payload, immediate: false });
    }

    pub fn enqueue_immediate(&self, kind: StoreKind, payload: Vec<u8>) {
        let _ = self.tx.send(PersistCmd::MarkDirty { kind, payload, immediate: true });
    }

    pub fn flush_and_shutdown(mut self, timeout: Duration) {
        let (ack_tx, ack_rx) = crossbeam_channel::bounded(1);
        let _ = self.tx.send(PersistCmd::FlushAndShutdown(ack_tx));
        let _ = ack_rx.recv_timeout(timeout);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

pub fn load_or_quarantine<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(bytes) = fs::read(path) else {
        return T::default();
    };
    match serde_json::from_slice::<T>(&bytes) {
        Ok(val) => val,
        Err(_) => {
            let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let quarantine = path.with_extension(format!("json.corrupt.{ts}"));
            let _ = fs::rename(path, quarantine);
            T::default()
        }
    }
}

fn run_loop(dir: PathBuf, rx: Receiver<PersistCmd>) {
    let mut dirty: HashMap<StoreKind, (Vec<u8>, Instant)> = HashMap::new();
    loop {
        let tick = rx.recv_timeout(Duration::from_millis(100));
        match tick {
            Ok(PersistCmd::MarkDirty { kind, payload, immediate }) => {
                if immediate {
                    let _ = atomic_write(&dir.join(kind.filename()), &payload);
                    dirty.remove(&kind);
                } else {
                    dirty.insert(kind, (payload, Instant::now() + kind.debounce()));
                }
            }
            Ok(PersistCmd::FlushAndShutdown(ack)) => {
                for (kind, (payload, _)) in dirty.drain() {
                    let _ = atomic_write(&dir.join(kind.filename()), &payload);
                }
                let _ = ack.send(());
                break;
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                let now = Instant::now();
                let due: Vec<StoreKind> = dirty
                    .iter()
                    .filter_map(|(k, (_, deadline))| if *deadline <= now { Some(*k) } else { None })
                    .collect();
                for k in due {
                    if let Some((payload, _)) = dirty.remove(&k) {
                        let _ = atomic_write(&dir.join(k.filename()), &payload);
                    }
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
}
