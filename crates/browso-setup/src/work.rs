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
            if had_prev {
                let _ = fs::remove_file(&backup);
            }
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

/// Copies the setup binary alongside `Browso.exe` for Add/Remove Programs uninstall,
/// creates Desktop + Start Menu shortcuts, and registers the per-user Uninstall key.
pub fn install_windows_integration(install_dir: &Path) {
    if let Ok(self_exe) = std::env::current_exe() {
        let uninstaller = install_dir.join("Browso-Setup.exe");
        if self_exe != uninstaller {
            let _ = fs::copy(&self_exe, &uninstaller);
        }
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let exe_path = install_dir.join("Browso.exe").to_string_lossy().replace('\'', "''");
        let setup_path = install_dir.join("Browso-Setup.exe").to_string_lossy().replace('\'', "''");
        let dir_str = install_dir.to_string_lossy().replace('\'', "''");

        let ps = format!(
            "$ws=New-Object -ComObject WScript.Shell;\
             foreach($lnk in @(\"$env:USERPROFILE\\Desktop\\Browso.lnk\",\"$env:APPDATA\\Microsoft\\Windows\\Start Menu\\Programs\\Browso.lnk\")){{\
               $s=$ws.CreateShortcut($lnk);$s.TargetPath='{exe_path}';$s.WorkingDirectory='{dir_str}';$s.Description='Browso Browser';$s.Save()\
             }};\
             $k='HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Browso';\
             New-Item -Path $k -Force|Out-Null;\
             Set-ItemProperty -Path $k -Name DisplayName -Value 'Browso';\
             Set-ItemProperty -Path $k -Name DisplayVersion -Value '1.0.0';\
             Set-ItemProperty -Path $k -Name Publisher -Value 'Browso';\
             Set-ItemProperty -Path $k -Name InstallLocation -Value '{dir_str}';\
             Set-ItemProperty -Path $k -Name DisplayIcon -Value '{exe_path}';\
             Set-ItemProperty -Path $k -Name UninstallString -Value '\"{setup_path}\" --uninstall --silent';"
        );

        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
}

pub fn uninstall(install_dir: &Path) -> io::Result<()> {
    let target = install_dir.join("Browso.exe");
    if target.exists() {
        fs::remove_file(target)?;
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let ps = "Remove-Item \"$env:USERPROFILE\\Desktop\\Browso.lnk\" -ErrorAction SilentlyContinue;\
                  Remove-Item \"$env:APPDATA\\Microsoft\\Windows\\Start Menu\\Programs\\Browso.lnk\" -ErrorAction SilentlyContinue;\
                  Remove-Item 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Browso' -Recurse -Force -ErrorAction SilentlyContinue;";
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", ps])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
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
