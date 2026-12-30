use std::path::{Component, Path, PathBuf};

/// Prevents Zip-Slip path traversal when extracting CRX archives.
pub fn validate_archive_entry_path(dest_root: &Path, entry: &str) -> Result<PathBuf, String> {
    let rel = Path::new(entry);
    for c in rel.components() {
        if matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)) {
            return Err(format!("unsafe archive entry rejected: {entry}"));
        }
    }
    Ok(dest_root.join(rel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zip_slip_entries() {
        assert!(validate_archive_entry_path(Path::new("ext"), "../evil.dll").is_err());
        assert!(validate_archive_entry_path(Path::new("ext"), "js/content.js").is_ok());
    }
}
