use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn default_install_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("Programs").join("Browso");
    }
    std::env::temp_dir().join("BrowsoInstall")
}

/// Atomically swaps `Browso.exe` with `.old` backup and automatic rollback on failure.
pub fn atomic_update_binary(install_dir: &Path, new_binary_bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(install_dir)?;
    let target = install_dir.join("Browso.exe");
    let backup = install_dir.join("Browso.exe.old");
    let staged = install_dir.join("Browso.exe.new");

    fs::write(&staged, new_binary_bytes)?;
    let had_prev = target.exists();
    if had_prev {
        let _ = fs::remove_file(&backup);
        fs::rename(&target, &backup)?;
    }
    match fs::rename(&staged, &target) {
        Ok(()) => {
            if had_prev { let _ = fs::remove_file(&backup); }
            Ok(())
        }
        Err(e) => {
            if had_prev && backup.exists() {
                let _ = fs::rename(&backup, &target);
            }
            let _ = fs::remove_file(&staged);
            Err(e)
        }
    }
}

pub fn uninstall(install_dir: &Path) -> io::Result<()> {
    let target = install_dir.join("Browso.exe");
    if target.exists() {
        fs::remove_file(target)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_update_replaces_binary_cleanly() {
        let dir = std::env::temp_dir().join(format!("browso_setup_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        atomic_update_binary(&dir, b"v1").unwrap();
        assert_eq!(fs::read(dir.join("Browso.exe")).unwrap(), b"v1");
        atomic_update_binary(&dir, b"v2").unwrap();
        assert_eq!(fs::read(dir.join("Browso.exe")).unwrap(), b"v2");
        assert!(!dir.join("Browso.exe.old").exists());
        uninstall(&dir).unwrap();
        assert!(!dir.join("Browso.exe").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
