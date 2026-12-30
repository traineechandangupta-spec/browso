use std::path::PathBuf;
use browso_core::model::sanitize_profile_name;

pub struct ProfileResolver {
    profile_name: Option<String>,
}

impl ProfileResolver {
    pub fn new(profile_name: Option<&str>) -> Self {
        Self { profile_name: profile_name.map(sanitize_profile_name) }
    }

    pub fn resolve_base_dir(&self) -> PathBuf {
        if let Ok(custom) = std::env::var("BROWSO_DATA") {
            if !custom.trim().is_empty() {
                return PathBuf::from(custom);
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let portable = dir.join("data");
                if portable.is_dir() {
                    return portable;
                }
            }
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local).join("Browso");
        }
        std::env::temp_dir().join("Browso")
    }

    pub fn resolve_profile_dir(&self) -> PathBuf {
        let base = self.resolve_base_dir();
        match &self.profile_name {
            Some(name) if name != "default" => base.join("profiles").join(name),
            _ => base,
        }
    }
}
