//! Remote samples are bound to the active tab, workspace and SSH lease.
use crate::domain::remote_domain::RemoteMonitorSampler;
use std::time::Instant;
use term_core::{SharedSshLease, monitor::MonitorRequest};

#[derive(Default)]
pub struct RemoteMonitorState {
    pub tab_id: Option<String>,
    pub workspace: usize,
    pub lease: Option<SharedSshLease>,
    pub sampler: RemoteMonitorSampler,
    pub error: Option<String>,
    pub request: Option<MonitorRequest>,
    pub action: Option<MonitorRequest>,
    pub action_generation: u64,
    pub generation: u64,
    pub next_at: Option<Instant>,
}

impl RemoteMonitorState {
    pub(crate) fn cancel_request(&mut self) {
        if self.request.take().is_some() {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub fn reset(&mut self) {
        self.cancel_request();
        self.action.take();
        self.action_generation = self.action_generation.wrapping_add(1);
        self.tab_id = None;
        self.lease = None;
        self.sampler = RemoteMonitorSampler::default();
        self.error = None;
        self.next_at = None;
    }
}
