use browso_core::model::{DownloadJob, DownloadQueueState, DownloadStatus, SCHEMA_VERSION};
use crate::bridge::{categorize_filename, validate_download_url};

pub const BATCH_IMPORT_LIMIT: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleWindow {
    pub start_hour: u8,
    pub end_hour: u8,
}

impl ScheduleWindow {
    pub fn allows_hour(self, hour: u8) -> bool {
        if self.start_hour <= self.end_hour {
            hour >= self.start_hour && hour < self.end_hour
        } else {
            hour >= self.start_hour || hour < self.end_hour
        }
    }
}

#[derive(Debug, Clone)]
pub struct QueueConfig {
    pub max_active: usize,
    pub max_global_connections: usize,
    pub schedule: Option<ScheduleWindow>,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self { max_active: 4, max_global_connections: 16, schedule: None }
    }
}

#[derive(Debug, Default)]
pub struct DownloadQueue {
    pub config: QueueConfig,
    pub jobs: Vec<DownloadJob>,
}

impl DownloadQueue {
    pub fn new() -> Self { Self::default() }

    /// Hydrates a `DownloadQueue` from a persisted `downloads_queue.json` snapshot.
    pub fn from_persisted_state(state: DownloadQueueState) -> Self {
        Self {
            config: QueueConfig::default(),
            jobs: state.jobs.into_iter().filter(|j| !j.private).collect(),
        }
    }

    pub fn enqueue(&mut self, mut job: DownloadJob) -> Result<(), String> {
        validate_download_url(&job.url)?;
        if job.category.is_empty() || job.category == "Other" {
            job.category = categorize_filename(&job.final_path).to_string();
        }
        job.status = DownloadStatus::Queued;
        self.jobs.push(job);
        Ok(())
    }

    pub fn import_batch(&mut self, urls: &[String], private: bool) -> Result<usize, String> {
        if urls.len() > BATCH_IMPORT_LIMIT {
            return Err(format!("batch import exceeds hard limit of {BATCH_IMPORT_LIMIT} URLs"));
        }
        let mut added = 0usize;
        for (i, url) in urls.iter().enumerate() {
            validate_download_url(url)?;
            self.jobs.push(DownloadJob {
                id: format!("batch-{}-{i}", self.jobs.len()),
                url: url.clone(),
                status: DownloadStatus::Queued,
                private,
                ..Default::default()
            });
            added += 1;
        }
        Ok(added)
    }

    pub fn active_count(&self) -> usize {
        self.jobs.iter().filter(|j| matches!(j.status, DownloadStatus::Probing | DownloadStatus::Downloading | DownloadStatus::Finalizing)).count()
    }

    pub fn pause_all(&mut self) {
        for j in &mut self.jobs {
            if matches!(j.status, DownloadStatus::Queued | DownloadStatus::Probing | DownloadStatus::Downloading | DownloadStatus::Finalizing) {
                j.status = DownloadStatus::Paused;
            }
        }
    }

    pub fn resume_all(&mut self) {
        for j in &mut self.jobs {
            if j.status == DownloadStatus::Paused {
                j.status = DownloadStatus::Queued;
            }
        }
    }

    pub fn cancel_all(&mut self) {
        for j in &mut self.jobs {
            if !matches!(j.status, DownloadStatus::Completed | DownloadStatus::Canceled) {
                j.status = DownloadStatus::Canceled;
            }
        }
    }

    /// Excludes private/Ember downloads from disk persistence.
    pub fn to_persisted_state(&self) -> DownloadQueueState {
        DownloadQueueState {
            schema_ver: SCHEMA_VERSION,
            jobs: self.jobs.iter().filter(|j| !j.private).cloned().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_controls_and_private_exclusion() {
        let mut q = DownloadQueue::new();
        q.enqueue(DownloadJob { id: "1".into(), url: "https://a.test/f.zip".into(), private: false, ..Default::default() }).unwrap();
        q.enqueue(DownloadJob { id: "2".into(), url: "https://b.test/p.zip".into(), private: true, ..Default::default() }).unwrap();
        q.pause_all();
        assert!(q.jobs.iter().all(|j| j.status == DownloadStatus::Paused));
        q.resume_all();
        assert!(q.jobs.iter().all(|j| j.status == DownloadStatus::Queued));
        let persisted = q.to_persisted_state();
        assert_eq!(persisted.jobs.len(), 1);
        assert_eq!(persisted.jobs[0].id, "1");
        let restored = DownloadQueue::from_persisted_state(persisted);
        assert_eq!(restored.jobs.len(), 1);
        assert_eq!(restored.jobs[0].id, "1");
    }
}
