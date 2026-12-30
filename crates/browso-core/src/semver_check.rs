use semver::Version;

pub fn is_newer_release(current: &str, candidate: &str, allow_prerelease: bool) -> Result<bool, String> {
    let cur = Version::parse(current.trim().trim_start_matches('v'))
        .map_err(|e| format!("invalid current semver '{current}': {e}"))?;
    let cand = Version::parse(candidate.trim().trim_start_matches('v'))
        .map_err(|e| format!("invalid candidate semver '{candidate}': {e}"))?;
    if !cand.pre.is_empty() && !allow_prerelease {
        return Ok(false);
    }
    Ok(cand > cur)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_and_prereleases() {
        assert!(is_newer_release("1.0.0", "v1.0.1", false).unwrap());
        assert!(!is_newer_release("1.0.0", "1.1.0-rc.1", false).unwrap());
        assert!(is_newer_release("1.0.0", "1.1.0-rc.1", true).unwrap());
        assert!(!is_newer_release("1.2.0", "1.1.9", false).unwrap());
    }
}
