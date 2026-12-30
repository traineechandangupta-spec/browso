mod work;

use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Clone, PartialEq, Eq)]
enum SetupMode {
    Install { source: Option<PathBuf> },
    Update { source: Option<PathBuf> },
    Uninstall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SetupArgs {
    mode: SetupMode,
    install_dir: PathBuf,
}

impl SetupArgs {
    fn parse<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut mode = SetupMode::Install { source: None };
        let mut install_dir = work::default_install_dir();

        for raw in args.into_iter().map(Into::into) {
            if raw == "--uninstall" {
                mode = SetupMode::Uninstall;
            } else if raw == "--update" {
                mode = SetupMode::Update { source: None };
            } else if let Some(src) = raw.strip_prefix("--update=") {
                mode = SetupMode::Update { source: Some(PathBuf::from(src)) };
            } else if let Some(src) = raw.strip_prefix("--install=") {
                mode = SetupMode::Install { source: Some(PathBuf::from(src)) };
            } else if let Some(dir) = raw.strip_prefix("--dir=") {
                if !dir.trim().is_empty() {
                    install_dir = PathBuf::from(dir.trim());
                }
            }
        }
        Self { mode, install_dir }
    }
}

fn resolve_source_binary(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        if p.exists() {
            return Ok(p);
        }
        return Err(format!("specified Browso binary not found: {}", p.display()));
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let sibling = exe_dir.join("Browso.exe");
    if sibling.exists() {
        return Ok(sibling);
    }
    Err(format!(
        "Browso.exe not found next to setup binary ({}); pass --install=<path> or --update=<path>",
        sibling.display()
    ))
}

fn run(args: SetupArgs) -> Result<(), String> {
    match args.mode {
        SetupMode::Uninstall => {
            work::uninstall(&args.install_dir)
                .map_err(|e| format!("uninstall failed in {}: {e}", args.install_dir.display()))?;
            println!("Uninstalled Browso from {}", args.install_dir.display());
            Ok(())
        }
        SetupMode::Install { source } | SetupMode::Update { source } => {
            let src = resolve_source_binary(source)?;
            let bytes = std::fs::read(&src)
                .map_err(|e| format!("failed to read {}: {e}", src.display()))?;
            work::atomic_update_binary(&args.install_dir, &bytes).map_err(|e| {
                format!("atomic binary swap failed in {}: {e}", args.install_dir.display())
            })?;
            println!(
                "Installed Browso atomically into {}",
                args.install_dir.display()
            );
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let args = SetupArgs::parse(std::env::args().skip(1));
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("browso-setup error: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_install_update_and_uninstall_flags() {
        let u = SetupArgs::parse(["--uninstall", "--dir=/tmp/b"]);
        assert_eq!(u.mode, SetupMode::Uninstall);
        assert_eq!(u.install_dir, PathBuf::from("/tmp/b"));

        let up = SetupArgs::parse(["--update=/tmp/Browso.exe", "--dir=/tmp/b"]);
        assert_eq!(
            up.mode,
            SetupMode::Update { source: Some(PathBuf::from("/tmp/Browso.exe")) }
        );
    }

    #[test]
    fn end_to_end_install_and_uninstall_via_run() {
        let root = std::env::temp_dir().join(format!("browso_setup_cli_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        let src = root.join("Browso.exe");
        let target_dir = root.join("installed");
        std::fs::write(&src, b"PE_BINARY_PAYLOAD").unwrap();

        run(SetupArgs {
            mode: SetupMode::Install { source: Some(src.clone()) },
            install_dir: target_dir.clone(),
        })
        .unwrap();
        assert_eq!(std::fs::read(target_dir.join("Browso.exe")).unwrap(), b"PE_BINARY_PAYLOAD");

        run(SetupArgs {
            mode: SetupMode::Uninstall,
            install_dir: target_dir.clone(),
        })
        .unwrap();
        assert!(!target_dir.join("Browso.exe").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
