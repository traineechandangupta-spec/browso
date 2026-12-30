#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKind {
    Normal,
    Private,
    Ember,
}

#[derive(Debug, Clone)]
pub struct Tab {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub kind: TabKind,
    pub pinned: bool,
    pub group_id: Option<String>,
    pub created_at_ms: u64,
}

#[derive(Debug, Default)]
pub struct TabManager {
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_id: u64,
}

impl TabManager {
    pub fn new() -> Self { Self::default() }

    pub fn open_tab(&mut self, url: &str, kind: TabKind) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.tabs.push(Tab {
            id,
            url: url.to_string(),
            title: url.to_string(),
            kind,
            pinned: false,
            group_id: None,
            created_at_ms: 0,
        });
        self.active = self.tabs.len() - 1;
        id
    }

    pub fn navigate_active(&mut self, url: &str) {
        if let Some(t) = self.tabs.get_mut(self.active) {
            t.url = url.to_string();
        }
    }

    pub fn burn_expired_ember_tabs(&mut self, now_ms: u64, burn_min: u32) -> usize {
        let ttl_ms = u64::from(burn_min) * 60_000;
        let before = self.tabs.len();
        self.tabs.retain(|t| t.kind != TabKind::Ember || now_ms.saturating_sub(t.created_at_ms) < ttl_ms);
        if self.active >= self.tabs.len() && !self.tabs.is_empty() {
            self.active = self.tabs.len() - 1;
        }
        before - self.tabs.len()
    }
}
