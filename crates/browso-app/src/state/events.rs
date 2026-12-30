use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiEvent {
    StartupComplete,
    RequestOpenMedia,
    OpenMediaFiles(Vec<PathBuf>),
    OpenDownloads,
    StartDownload {
        url: String,
        suggested_filename: Option<String>,
    },
    PauseDownload(String),
    ResumeDownload(String),
    CancelDownload(String),
    OpenSettings,
    OpenDiagnostics,
    OpenHome,
    GoBack,
    GoForward,
    Reload,
    ToggleBookmarksBar,
    FocusAddressBar,
    AddressChar(char),
    AddressBackspace,
    SubmitAddressBar,
    CancelAddressEdit,
    Navigate(String),
    NewTab,
    SelectTab(usize),
    CloseTab(usize),
    Resize(i32, i32),
}
