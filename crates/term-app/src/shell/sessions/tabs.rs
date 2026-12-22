//! 标签页的激活、分屏、拖拽与重排。

use super::*;

impl Workbench {
    pub(in crate::shell) fn activate_terminal_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        let target = self.tabs[idx].id.clone();
        let old = self.tabs.get(self.active_tab_idx).map(|t| t.id.clone());
        if old.as_deref() != Some(target.as_str()) {
            self.cancel_shortcut_prefix();
            self.tmux_resize_repeat = None;
        }
        if let Some(tree) = &mut self.terminal_split {
            if !tree.select(&target) {
                if let Some(old) = old {
                    tree.add_to_group(&old, target);
                }
            }
        } else {
            self.terminal_split = Some(TerminalSplit::leaf(target));
        }
        self.active_tab_idx = idx;
        self.notify_filer_tab_changed(cx);
    }

    pub(in crate::shell) fn step_pane_tab(
        &mut self,
        step: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        let Some(ids) = self
            .terminal_split
            .as_ref()
            .and_then(|tree| tree.group(&active.id))
        else {
            return;
        };
        if ids.is_empty() {
            return;
        }
        let Some(pos) = ids.iter().position(|id| id == &active.id) else {
            return;
        };
        let next = (pos as i32 + step).rem_euclid(ids.len() as i32) as usize;
        if let Some(idx) = self.tabs.iter().position(|t| t.id == ids[next]) {
            self.activate_terminal_tab(idx, cx);
            let fh = self.tabs[idx].primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
            cx.notify();
        }
    }

    pub(in crate::shell) fn split_terminal(
        &mut self,
        vertical: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.len() >= 32 {
            self.status_message = "Maximum number of terminals reached".into();
            cx.notify();
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        let old = tab.id.clone();
        let profile = tab.profile.clone();
        let previous_tree = self.terminal_split.clone();
        let old_pane = previous_tree
            .as_ref()
            .and_then(|tree| tree.leaf_for(&old))
            .cloned()
            .unwrap_or_else(|| TerminalSplit::leaf(old.clone()));
        let count = self.tabs.len();
        self.spawn_tab_from_profile(profile, cx);
        if self.tabs.len() == count {
            return;
        }
        let new_id = self.tabs.last().expect("new terminal").id.clone();
        let new_tree = TerminalSplit::Branch {
            vertical,
            ratio: 0.5,
            first: Box::new(old_pane),
            second: Box::new(TerminalSplit::leaf(new_id)),
        };
        self.terminal_split = previous_tree.or_else(|| Some(TerminalSplit::leaf(old.clone())));
        if let Some(tree) = &mut self.terminal_split {
            tree.replace_leaf(&old, new_tree);
        }
        self.split_zoomed = false;
        if let Some(tab) = self.tabs.last() {
            let fh = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
        cx.notify();
    }

    pub(in crate::shell) fn drop_terminal_tab(
        &mut self,
        drag: &TerminalTabDrag,
        target: &str,
        before: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lock_state.lock_view.is_some()
            || drag.workspace != self.current_window
            || !self.tabs.iter().any(|tab| tab.id == drag.id)
        {
            return;
        }
        let Some(tree) = &mut self.terminal_split else {
            return;
        };
        if !tree.move_tab(&drag.id, target, before) {
            return;
        }
        if let Some(idx) = self.tabs.iter().position(|tab| tab.id == drag.id) {
            self.activate_terminal_tab(idx, cx);
            let focus = self.tabs[idx].primary_view.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
        }
        if !self
            .terminal_split
            .as_ref()
            .is_some_and(|tree| matches!(tree, TerminalSplit::Branch { .. }))
        {
            self.split_zoomed = false;
        }
        self.status_message = i18n("Terminal tab moved").to_owned();
        cx.notify();
    }

    /// Reorder the Sessions list without moving a tab into another pane.
    pub(in crate::shell) fn reorder_session_list_tab(
        &mut self,
        drag: &TerminalTabDrag,
        target: &str,
        cx: &mut Context<Self>,
    ) {
        if self.lock_state.lock_view.is_some()
            || drag.workspace != self.current_window
            || drag.id == target
        {
            return;
        }
        let Some(source_index) = self.tabs.iter().position(|tab| tab.id == drag.id) else {
            return;
        };
        if !self.tabs.iter().any(|tab| tab.id == target) {
            return;
        }
        let active_id = self.tabs.get(self.active_tab_idx).map(|tab| tab.id.clone());
        if let Some(tree) = &mut self.terminal_split
            && tree
                .leaf_for(&drag.id)
                .is_some_and(|leaf| leaf.contains(target))
        {
            let selected = match tree.leaf_for(&drag.id) {
                Some(TerminalSplit::Leaf { tab, .. }) => Some(tab.clone()),
                _ => None,
            };
            tree.move_tab(&drag.id, target, true);
            if let Some(selected) = selected {
                tree.select(&selected);
            }
        }
        let moved = self.tabs.remove(source_index);
        let target_index = self
            .tabs
            .iter()
            .position(|tab| tab.id == target)
            .expect("checked target");
        self.tabs.insert(target_index, moved);
        if let Some(active) = active_id
            && let Some(index) = self.tabs.iter().position(|tab| tab.id == active)
        {
            self.active_tab_idx = index;
        }
        self.status_message = i18n("Terminal tab moved").to_owned();
        cx.notify();
    }

    pub(in crate::shell) fn move_tab_to_new_pane(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(idx) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let Some(tree) = self
            .terminal_split
            .clone()
            .and_then(|tree| tree.break_tab(id))
        else {
            return;
        };
        self.terminal_split = Some(tree);
        self.split_zoomed = false;
        self.activate_terminal_tab(idx, cx);
        let fh = self.tabs[idx].primary_view.read(cx).focus_handle.clone();
        window.focus(&fh, cx);
        self.status_message = i18n("Tab moved to a new pane").to_owned();
        cx.notify();
    }
}
