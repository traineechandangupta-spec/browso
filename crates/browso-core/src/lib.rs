pub mod adblock;
pub mod effects;
pub mod model;
pub mod semver_check;
pub mod sync_merge;

pub use adblock::FilterEngine;
pub use effects::{
    Clock, FakeClock, FakeHttpTransport, FakeSecretStore, FileStore, HttpRequest, HttpResponse,
    HttpTransport, MemoryFileStore, SecretStore,
};
pub use model::{
    sanitize_profile_name, sanitize_windows_filename, Bookmark, DownloadJob, DownloadQueueState,
    DownloadSegment, DownloadStatus, MediaItem, SavedTab, Session, Settings, TabGroup, Visit,
    WindowPlace, HISTORY_MAX, SCHEMA_VERSION,
};
pub use semver_check::is_newer_release;
pub use sync_merge::{merge_bookmarks, merge_history, merge_settings};
