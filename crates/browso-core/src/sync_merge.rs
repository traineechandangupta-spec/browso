use std::collections::BTreeMap;
use crate::model::{Bookmark, Settings, Visit, HISTORY_MAX};

pub fn merge_bookmarks(local: &[Bookmark], remote: &[Bookmark]) -> Vec<Bookmark> {
    let mut map: BTreeMap<String, Bookmark> = BTreeMap::new();
    for item in local.iter().chain(remote.iter()) {
        let key = if !item.id.is_empty() { item.id.clone() } else { item.url.clone() };
        match map.get(&key) {
            Some(existing) if existing.updated_at > item.updated_at => {}
            Some(existing) if existing.updated_at == item.updated_at && existing.deleted => {}
            _ => { map.insert(key, item.clone()); }
        }
    }
    map.into_values().collect()
}

pub fn merge_history(local: &[Visit], remote: &[Visit]) -> Vec<Visit> {
    let mut map: BTreeMap<(u64, String), Visit> = BTreeMap::new();
    for v in local.iter().chain(remote.iter()) {
        map.entry((v.visited_at, v.url.clone())).or_insert_with(|| v.clone());
    }
    let mut merged: Vec<Visit> = map.into_values().collect();
    merged.sort_by(|a, b| b.visited_at.cmp(&a.visited_at).then_with(|| a.url.cmp(&b.url)));
    merged.truncate(HISTORY_MAX);
    merged
}

/// Merges settings while preserving device-local fields (`download_dir`, `no_gpu`, `ram_cache`, `mem_limit`).
pub fn merge_settings(local: &Settings, remote: &Settings) -> Settings {
    if remote.updated_at <= local.updated_at {
        return local.clone();
    }
    let mut out = remote.clone();
    out.download_dir = local.download_dir.clone();
    out.no_gpu = local.no_gpu;
    out.ram_cache = local.ram_cache;
    out.mem_limit = local.mem_limit;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn bookmark_merge_is_commutative_and_idempotent(
            t1 in 0u64..1000,
            t2 in 0u64..1000,
            d1 in any::<bool>(),
            d2 in any::<bool>()
        ) {
            let a = vec![Bookmark { id: "1".into(), url: "https://a.test".into(), title: "A".into(), folder: "".into(), updated_at: t1, deleted: d1 }];
            let b = vec![Bookmark { id: "1".into(), url: "https://a.test".into(), title: "A".into(), folder: "".into(), updated_at: t2, deleted: d2 }];
            let ab = merge_bookmarks(&a, &b);
            let ba = merge_bookmarks(&b, &a);
            prop_assert_eq!(&ab, &ba);
            prop_assert_eq!(&merge_bookmarks(&ab, &ab), &ab);
        }
    }

    #[test]
    fn settings_merge_preserves_device_local_fields() {
        let local = Settings { download_dir: "D:\\DL".into(), no_gpu: true, updated_at: 10, ..Default::default() };
        let remote = Settings { download_dir: "C:\\Other".into(), no_gpu: false, web_dark: true, updated_at: 20, ..Default::default() };
        let merged = merge_settings(&local, &remote);
        assert_eq!(merged.download_dir, "D:\\DL");
        assert!(merged.no_gpu);
        assert!(merged.web_dark);
    }
}
