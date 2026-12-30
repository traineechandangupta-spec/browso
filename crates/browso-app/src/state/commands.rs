//! 2-Phase Deferred UI Action queue executed strictly after `RefCell<AppState>` borrow drops.

use std::path::PathBuf;
use browso_download::validate_download_url;
use crate::state::events::UiEvent;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeferredUiAction {
    OpenFilePicker,
    ShowContextMenu { x: i32, y: i32 },
    ShowConfirmDialog { title: String, message: String },
    LaunchUpdater { version: String, download_url: String, sha256: String },
}

#[derive(Debug, Default)]
pub struct PendingCommandQueue {
    items: Vec<DeferredUiAction>,
}

impl PendingCommandQueue {
    pub fn new() -> Self { Self::default() }
    pub fn push(&mut self, action: DeferredUiAction) { self.items.push(action); }
    pub fn drain(&mut self) -> Vec<DeferredUiAction> { std::mem::take(&mut self.items) }
}

/// Runs strictly outside any `RefCell<AppState>` borrow to prevent Win32 modal reentrancy panics.
pub fn execute_deferred_action(action: DeferredUiAction) -> Option<UiEvent> {
    match action {
        DeferredUiAction::OpenFilePicker => {
            let paths = pick_media_files_native();
            if paths.is_empty() {
                None
            } else {
                Some(UiEvent::OpenMediaFiles(paths))
            }
        }
        DeferredUiAction::ShowContextMenu { .. } => None,
        DeferredUiAction::ShowConfirmDialog { title, message } => {
            show_confirm_dialog_native(&title, &message);
            None
        }
        DeferredUiAction::LaunchUpdater { version, download_url, sha256 } => {
            // Stage verified HTTPS release downloads through Browso's native WinHTTP RangeEngine
            let valid_sha = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
            if download_url.starts_with("https://") && validate_download_url(&download_url).is_ok() && valid_sha {
                Some(UiEvent::StartDownload {
                    url: download_url,
                    suggested_filename: Some(format!("Browso-Setup-{version}.exe")),
                })
            } else {
                None
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn show_confirm_dialog_native(title: &str, message: &str) {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};

    let t = HSTRING::from(title);
    let m = HSTRING::from(message);
    unsafe {
        let _ = MessageBoxW(None, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_OK | MB_ICONINFORMATION);
    }
}

#[cfg(not(target_os = "windows"))]
fn show_confirm_dialog_native(_title: &str, _message: &str) {}

#[cfg(target_os = "windows")]
fn pick_media_files_native() -> Vec<PathBuf> {
    use windows::core::w;
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, SIGDN_FILESYSPATH,
    };

    let mut selected = Vec::new();
    unsafe {
        let Ok(dialog): windows::core::Result<IFileOpenDialog> =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)
        else {
            return selected;
        };

        let filters = [
            COMDLG_FILTERSPEC {
                pszName: w!("Media Files (MP4, WebM, MKV, TS, MP3, FLAC, WAV, OGG)"),
                pszSpec: w!("*.mp4;*.m4v;*.webm;*.mkv;*.ts;*.mp3;*.m4a;*.aac;*.flac;*.wav;*.ogg;*.opus"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("All Files"),
                pszSpec: w!("*.*"),
            },
        ];
        let _ = dialog.SetFileTypes(&filters);
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(opts | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST);
        }
        let _ = dialog.SetTitle(w!("Open Media in Browso"));

        if dialog.Show(None).is_ok() {
            if let Ok(items) = dialog.GetResults() {
                if let Ok(count) = items.GetCount() {
                    for i in 0..count {
                        if let Ok(item) = items.GetItemAt(i) {
                            if let Ok(path_pwstr) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                                if !path_pwstr.is_null() {
                                    if let Ok(s) = path_pwstr.to_string() {
                                        selected.push(PathBuf::from(s));
                                    }
                                    CoTaskMemFree(Some(path_pwstr.0 as *const core::ffi::c_void));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    selected
}

#[cfg(not(target_os = "windows"))]
fn pick_media_files_native() -> Vec<PathBuf> {
    Vec::new()
}
