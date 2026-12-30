use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct PrewarmState {
    pub started: bool,
    pub user_data_dir: Option<PathBuf>,
}

impl PrewarmState {
    pub fn mark_started(&mut self, profile_dir: &Path) {
        self.started = true;
        self.user_data_dir = Some(profile_dir.join("WebView2"));
    }
}
