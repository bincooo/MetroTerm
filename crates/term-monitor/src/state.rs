//! Monitor panel state: local sampler, remote monitor state and UI interaction.
use crate::MonitorProcessTarget;
use crate::domain::HostMonitorSampler;
use crate::domain::ProcessSignal;
use crate::remote::RemoteMonitorState;
use gpui::{Bounds, Pixels};
use serde_json::Value;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;
use term_panel_api::{PANEL_STATE_SETTINGS, PanelState};
use term_ui::SelectScrollState;

pub struct State {
    pub sampler: HostMonitorSampler,
    pub interval_secs: u64,
    pub next_at: Option<Instant>,
    pub remote: RemoteMonitorState,
    pub window_visible: bool,
    pub visibility_subscription: Option<gpui::Subscription>,
    pub interval_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub select_scroll: SelectScrollState,
    pub search_open: bool,
    pub query: String,
    pub sort_memory: bool,
    pub selected_process: Option<(u32, u64)>,
    pub process_target: Option<MonitorProcessTarget>,
    pub pending_signal: Option<(MonitorProcessTarget, ProcessSignal)>,
    pub process_pos: (f32, f32),
    pub last_source: Option<(usize, Option<String>)>,
}

impl State {
    #[must_use]
    pub fn new() -> Self {
        Self {
            sampler: HostMonitorSampler::new_idle(),
            interval_secs: 2,
            next_at: None,
            remote: RemoteMonitorState::default(),
            window_visible: false,
            visibility_subscription: None,
            interval_bounds: Rc::new(Cell::new(None)),
            select_scroll: SelectScrollState::default(),
            search_open: false,
            query: String::new(),
            sort_memory: false,
            selected_process: None,
            process_target: None,
            pending_signal: None,
            process_pos: (0.0, 0.0),
            last_source: None,
        }
    }

    #[must_use]
    pub fn snapshot(&self) -> PanelState {
        PanelState::from_fragments(
            None,
            None,
            Some(serde_json::json!({
                "interval_secs": self.interval_secs,
                "query": self.query,
                "sort_memory": self.sort_memory,
            })),
        )
    }

    pub fn restore(&mut self, state: &PanelState) {
        if state.is_null() {
            return;
        }
        let Some(settings) = state
            .fragment(PANEL_STATE_SETTINGS)
            .and_then(Value::as_object)
        else {
            return;
        };
        if let Some(value) = settings.get("interval_secs").and_then(Value::as_u64) {
            self.interval_secs = value.clamp(1, 5);
        }
        if let Some(value) = settings.get("query").and_then(Value::as_str) {
            self.query = value.to_string();
        }
        if let Some(value) = settings.get("sort_memory").and_then(Value::as_bool) {
            self.sort_memory = value;
        }
    }

    /// Local sampling requires a permitted host, an unpaused panel, a visible
    /// dock view and a visible window.
    #[must_use]
    pub fn should_sample(
        &self,
        panel_visible: bool,
        window_visible: bool,
        local_allowed: bool,
    ) -> bool {
        local_allowed && !self.sampler.paused && panel_visible && window_visible
    }

    /// Invalidate remote samples and process selection when the active
    /// tab/workspace/lease changed. Returns whether anything was reset.
    pub fn apply_source_change(&mut self, workspace: usize, tab_id: Option<&str>) -> bool {
        let had_remote = self.remote.tab_id.is_some() || self.remote.lease.is_some();
        let stale = had_remote
            && (self.remote.tab_id.as_deref() != tab_id
                || self.remote.workspace != workspace
                || self
                    .remote
                    .lease
                    .as_ref()
                    .is_some_and(|lease| !lease.is_current()));
        if stale {
            self.remote.reset();
        }
        let had_selection = self.selected_process.is_some() || self.process_target.is_some();
        self.selected_process = None;
        self.process_target = None;
        stale || had_selection
    }

    /// Whether a process target still belongs to the active host/session.
    #[must_use]
    pub fn target_is_current(
        &self,
        source: &crate::MonitorSource,
        target: &MonitorProcessTarget,
    ) -> bool {
        let correct_tab = source.workspace == target.workspace
            && source.tab_id.as_deref() == Some(target.tab_id.as_str());
        correct_tab
            && match &target.remote_lease {
                Some(lease) => {
                    lease.is_current()
                        && self.remote.tab_id.as_deref() == source.tab_id.as_deref()
                        && self.remote.workspace == source.workspace
                        && self.remote.lease.as_ref().is_some_and(|l| l.is_current())
                }
                None => source.local_allowed,
            }
    }

    /// Take the confirmed signal request, if any.
    pub fn take_pending_signal(&mut self) -> Option<(MonitorProcessTarget, ProcessSignal)> {
        self.pending_signal.take()
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}
