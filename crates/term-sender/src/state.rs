//! Sender panel state: domain handle, editor cursor, popup anchors and snapshots.
use crate::domain::SenderPanelState;
use crate::run_tokens::take_run_token;
use gpui::{Bounds, Pixels};
use serde_json::{Map, Value};
use std::cell::Cell;
use std::rc::Rc;
use term_panel_api::{PANEL_STATE_WORKSPACE, PanelState};
use term_ui::SelectScrollState;

/// Sender panel state. Owned by the Sender `Panel` entity; the domain handle
/// is reachable directly through `Deref`.
pub struct State {
    pub(crate) panel: SenderPanelState,
    pub cursor: usize,
    pub(crate) target_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(crate) select_scroll: SelectScrollState,
    /// Serializable id of the active run token in the module registry.
    pub(crate) run_id: Option<u64>,
    pub(crate) number_bounds: [Rc<Cell<Option<Bounds<Pixels>>>>; 2],
}

impl State {
    #[must_use]
    pub fn new() -> Self {
        Self {
            panel: SenderPanelState::default(),
            cursor: 0,
            target_bounds: Rc::new(Cell::new(None)),
            select_scroll: SelectScrollState::default(),
            run_id: None,
            number_bounds: [Rc::new(Cell::new(None)), Rc::new(Cell::new(None))],
        }
    }

    /// Non-destructive workspace snapshot.
    #[must_use]
    pub fn snapshot(&self) -> PanelState {
        let mut workspace = Map::new();
        workspace.insert(
            "sender".into(),
            serde_json::to_value(&self.panel).unwrap_or(Value::Null),
        );
        workspace.insert("cursor".into(), serde_json::json!(self.cursor));
        if self.panel.is_running {
            if let Some(run_id) = self.run_id {
                workspace.insert("run_id".into(), serde_json::json!(run_id));
            }
        }
        PanelState::from_fragments(Some(Value::Object(workspace)), None, None)
    }

    /// Restore a workspace snapshot; `Null` resets to defaults.
    pub fn restore(&mut self, state: &PanelState) {
        if state.is_null() {
            *self = Self::new();
            return;
        }
        let Some(workspace) = state
            .fragment(PANEL_STATE_WORKSPACE)
            .and_then(Value::as_object)
        else {
            return;
        };
        let mut panel: SenderPanelState = workspace
            .get("sender")
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let run_id = workspace.get("run_id").and_then(Value::as_u64);
        let restored_run = if panel.is_running {
            match run_id.and_then(take_run_token) {
                Some(token) => {
                    panel.restore_run_token(token);
                    run_id
                }
                None => {
                    panel.is_running = false;
                    None
                }
            }
        } else {
            None
        };
        let cursor = workspace
            .get("cursor")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(0)
            .min(panel.buffer.len());
        *self = Self {
            panel,
            cursor,
            target_bounds: Rc::new(Cell::new(None)),
            select_scroll: SelectScrollState::default(),
            run_id: restored_run,
            number_bounds: [Rc::new(Cell::new(None)), Rc::new(Cell::new(None))],
        };
    }

    #[must_use]
    pub fn target_bounds(&self) -> Option<Bounds<Pixels>> {
        self.target_bounds.get()
    }

    #[must_use]
    pub fn number_bounds(&self) -> [Option<Bounds<Pixels>>; 2] {
        [self.number_bounds[0].get(), self.number_bounds[1].get()]
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

impl std::ops::Deref for State {
    type Target = SenderPanelState;

    fn deref(&self) -> &Self::Target {
        &self.panel
    }
}

impl std::ops::DerefMut for State {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.panel
    }
}
