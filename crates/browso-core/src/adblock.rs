use std::collections::HashSet;

#[derive(Debug, Clone, Default)]
pub struct FilterEngine {
    block_domains: HashSet<String>,
    allow_domains: HashSet<String>,
    popup_domains: HashSet<String>,
    block_substrings: Vec<String>,
    allow_substrings: Vec<String>,
}

impl FilterEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_rules(rules: &str) -> Self {
        let mut engine = Self::new();
        engine.add_rules(rules);
        engine
    }

    pub fn add_rules(&mut self, rules: &str) {
        for raw in rules.lines() {
            let line = raw.trim();
            if line.is_empty()
                || line.starts_with('!')
                || line.starts_with('[')
                || line.contains("##")
                || line.contains("#@#")
            {
                continue;
            }
            let (is_allow, body) = match line.strip_prefix("@@") {
                Some(rest) => (true, rest),
                None => (false, line),
            };
            let pattern = body.split('$').next().unwrap_or(body).trim();
            if pattern.is_empty() {
                continue;
            }
            if let Some(domain_part) = pattern.strip_prefix("||") {
                let domain = domain_part
                    .split(['^', '/', '?', '#'])
                    .next()
                    .unwrap_or("")
                    .trim_end_matches('.')
                    .to_ascii_lowercase();
                if !domain.is_empty() && !domain.contains('*') {
                    if is_allow {
                        self.allow_domains.insert(domain);
                    } else {
                        self.block_domains.insert(domain);
                    }
                    continue;
                }
            }
            let sub = pattern.trim_end_matches('^').to_ascii_lowercase();
            if !sub.is_empty() {
                if is_allow {
                    self.allow_substrings.push(sub);
                } else {
                    self.block_substrings.push(sub);
                }
            }
        }
    }

    /// Loads newline-delimited hostnames (such as EasyList/EasyPrivacy compiled `hosts.txt`)
    /// directly into the O(1) domain hash set.
    pub fn add_hosts(&mut self, hosts_text: &str) -> usize {
        let before = self.block_domains.len();
        self.block_domains.reserve(hosts_text.len() / 20);
        for raw in hosts_text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
                continue;
            }
            let domain = line
                .split_whitespace()
                .last()
                .unwrap_or("")
                .trim_end_matches('.')
                .to_ascii_lowercase();
            if !domain.is_empty() && domain.contains('.') && !domain.contains('*') {
                self.block_domains.insert(domain);
            }
        }
        self.block_domains.len().saturating_sub(before)
    }

    /// Loads newline-delimited popup-blocking hostnames (`popups.txt`).
    pub fn add_popup_hosts(&mut self, popups_text: &str) -> usize {
        let before = self.popup_domains.len();
        for raw in popups_text.lines() {
            let domain = raw.trim().trim_end_matches('.').to_ascii_lowercase();
            if !domain.is_empty() && !domain.starts_with('#') && !domain.starts_with('!') {
                self.popup_domains.insert(domain);
            }
        }
        self.popup_domains.len().saturating_sub(before)
    }

    pub fn rule_count(&self) -> usize {
        self.block_domains.len()
            + self.allow_domains.len()
            + self.popup_domains.len()
            + self.block_substrings.len()
            + self.allow_substrings.len()
    }

    pub fn should_block_popup(&self, url: &str) -> bool {
        let lower = url.to_ascii_lowercase();
        if let Some(h) = extract_host(&lower) {
            if domain_matches(h, &self.allow_domains) {
                return false;
            }
            if domain_matches(h, &self.popup_domains) || domain_matches(h, &self.block_domains) {
                return true;
            }
        }
        false
    }

    pub fn should_block(&self, url: &str) -> bool {
        let lower = url.to_ascii_lowercase();
        let host = extract_host(&lower);
        if let Some(h) = host {
            if domain_matches(h, &self.allow_domains) {
                return false;
            }
        }
        if self.allow_substrings.iter().any(|s| lower.contains(s)) {
            return false;
        }
        if let Some(h) = host {
            if domain_matches(h, &self.block_domains) {
                return true;
            }
        }
        self.block_substrings.iter().any(|s| lower.contains(s))
    }
}

fn extract_host(url: &str) -> Option<&str> {
    let after = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = after.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit_once('@').map(|(_, hp)| hp).unwrap_or(authority);
    let host = host_port.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.trim_end_matches('.'))
    }
}

fn domain_matches(host: &str, set: &HashSet<String>) -> bool {
    if set.contains(host) {
        return true;
    }
    let mut rest = host;
    while let Some((_, parent)) = rest.split_once('.') {
        if set.contains(parent) {
            return true;
        }
        rest = parent;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_domains_and_respects_exceptions() {
        let eng = FilterEngine::from_rules("||ads.example.com^\n@@||ok.ads.example.com^\n/tracking/pixel");
        assert!(eng.should_block("https://sub.ads.example.com/banner.js"));
        assert!(!eng.should_block("https://ok.ads.example.com/safe.js"));
        assert!(eng.should_block("https://site.org/tracking/pixel.gif"));
        assert!(!eng.should_block("https://site.org/index.html"));
    }

    #[test]
    fn loads_hosts_and_popup_lists() {
        let mut eng = FilterEngine::new();
        assert_eq!(eng.add_hosts("doubleclick.net\n0.0.0.0 googlesyndication.com\n# comment\n"), 2);
        assert_eq!(eng.add_popup_hosts("popunder.bad\n"), 1);
        assert!(eng.should_block("https://ad.doubleclick.net/pixel.js"));
        assert!(eng.should_block("https://pagead2.googlesyndication.com/tag"));
        assert!(eng.should_block_popup("https://go.popunder.bad/offer"));
        assert!(!eng.should_block("https://example.com/"));
    }
}
