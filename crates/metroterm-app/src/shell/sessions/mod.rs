use super::*;

mod auth;
mod explorer;
mod panel;

impl Workbench {
    pub(in crate::shell) fn activate_terminal_tab(&mut self, idx: usize) {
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
        self.reconcile_filer_context();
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
            self.activate_terminal_tab(idx);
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
            self.status_message = "终端数量已达上限".into();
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
        if self.lock_view.is_some()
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
            self.activate_terminal_tab(idx);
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
        self.status_message = tr("Terminal tab moved").to_owned();
        cx.notify();
    }

    /// Reorder the Sessions list without moving a tab into another pane.
    pub(in crate::shell) fn reorder_session_list_tab(
        &mut self,
        drag: &TerminalTabDrag,
        target: &str,
        cx: &mut Context<Self>,
    ) {
        if self.lock_view.is_some() || drag.workspace != self.current_window || drag.id == target {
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
        self.status_message = tr("Terminal tab moved").to_owned();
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
        self.activate_terminal_tab(idx);
        let fh = self.tabs[idx].primary_view.read(cx).focus_handle.clone();
        window.focus(&fh, cx);
        self.status_message = tr("Tab moved to a new pane").to_owned();
        cx.notify();
    }

    pub(in crate::shell) fn run_tmux_command(
        &mut self,
        key: &str,
        control: bool,
        alt: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match key {
            "%" | "percent" => self.split_terminal(false, window, cx),
            "\"" | "quotedbl" => self.split_terminal(true, window, cx),
            "z" => {
                if self
                    .terminal_split
                    .as_ref()
                    .is_some_and(|tree| matches!(tree, TerminalSplit::Branch { .. }))
                {
                    self.split_zoomed = !self.split_zoomed;
                    cx.notify();
                }
            }
            "x" => {
                let group = self
                    .tabs
                    .get(self.active_tab_idx)
                    .and_then(|tab| {
                        self.terminal_split
                            .as_ref()
                            .and_then(|tree| tree.group(&tab.id))
                    })
                    .unwrap_or_default();
                self.request_close_tabs(group, window, cx);
            }
            "!" | "exclam" => {
                if let Some(id) = self.tabs.get(self.active_tab_idx).map(|tab| tab.id.clone()) {
                    self.move_tab_to_new_pane(&id, window, cx);
                }
            }
            "n" => self.step_pane_tab(1, window, cx),
            "p" => self.step_pane_tab(-1, window, cx),
            "o" | ";" | "semicolon" => {
                if let (Some(tree), Some(tab)) =
                    (&self.terminal_split, self.tabs.get(self.active_tab_idx))
                {
                    let mut leaves = Vec::new();
                    tree.leaves(&mut leaves);
                    if let Some(pos) = leaves.iter().position(|id| id == &tab.id)
                        && leaves.len() > 1
                    {
                        let target = if key == "o" {
                            (pos + 1) % leaves.len()
                        } else {
                            (pos + leaves.len() - 1) % leaves.len()
                        };
                        if let Some(idx) = self.tabs.iter().position(|tab| tab.id == leaves[target])
                        {
                            self.activate_terminal_tab(idx);
                            let focus = self.tabs[idx].primary_view.read(cx).focus_handle.clone();
                            window.focus(&focus, cx);
                            cx.notify();
                        }
                    }
                }
            }
            "{" | "braceleft" | "}" | "braceright" => {
                if let (Some(tree), Some(tab)) =
                    (&mut self.terminal_split, self.tabs.get(self.active_tab_idx))
                {
                    let mut leaves = Vec::new();
                    tree.leaves(&mut leaves);
                    if let Some(pos) = leaves.iter().position(|id| id == &tab.id)
                        && leaves.len() > 1
                    {
                        let target = if matches!(key, "{" | "braceleft") {
                            (pos + leaves.len() - 1) % leaves.len()
                        } else {
                            (pos + 1) % leaves.len()
                        };
                        tree.swap_panes(&tab.id, &leaves[target]);
                        cx.notify();
                    }
                }
            }
            "&" | "ampersand" => {
                if let Some(id) = self.tabs.get(self.active_tab_idx).map(|tab| tab.id.clone()) {
                    self.request_close_tabs(vec![id], window, cx);
                }
            }
            "," | "comma" => {
                self.ask_window_dialog(WindowDialog::RenameTab(self.active_tab_idx), window, cx)
            }
            "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                let target = key.parse::<usize>().ok().and_then(|n| {
                    self.tabs
                        .get(self.active_tab_idx)
                        .and_then(|tab| self.terminal_split.as_ref()?.group(&tab.id))
                        .and_then(|ids| ids.get(n).cloned())
                });
                if let Some(idx) =
                    target.and_then(|id| self.tabs.iter().position(|tab| tab.id == id))
                {
                    self.activate_terminal_tab(idx);
                    let focus = self.tabs[idx].primary_view.read(cx).focus_handle.clone();
                    window.focus(&focus, cx);
                    cx.notify();
                }
            }
            _ if SplitDirection::from_key(key).is_some() => {
                let direction = SplitDirection::from_key(key).expect("guarded direction");
                if let Some(id) = self.tabs.get(self.active_tab_idx).map(|tab| tab.id.clone()) {
                    if control || alt {
                        if let Some(tree) = &mut self.terminal_split
                            && tree.resize_toward(&id, direction, if alt { 0.1 } else { 0.03 })
                        {
                            cx.notify();
                        }
                    } else if let Some(target) = self
                        .terminal_split
                        .as_ref()
                        .and_then(|tree| tree.adjacent(&id, direction))
                        && let Some(idx) = self.tabs.iter().position(|tab| tab.id == target)
                    {
                        self.activate_terminal_tab(idx);
                        let focus = self.tabs[idx].primary_view.read(cx).focus_handle.clone();
                        window.focus(&focus, cx);
                        cx.notify();
                    }
                }
            }
            "c" => {
                let profile = self
                    .tabs
                    .get(self.active_tab_idx)
                    .map(|t| t.profile.clone());
                if let Some(profile) = profile {
                    self.spawn_tab_from_profile(profile, cx);
                }
                if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                    let fh = tab.primary_view.read(cx).focus_handle.clone();
                    window.focus(&fh, cx);
                }
            }
            "b" if control => {
                if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                    tab.primary_view.read(cx).session.send_raw(vec![2]);
                }
            }
            _ => {}
        }
    }

    /// End the transient shortcut event without erasing a newer status message.
    pub(in crate::shell) fn cancel_shortcut_prefix(&mut self) {
        if self.tmux_prefix.cancel() {
            clear_shortcut_status(&mut self.status_message);
        }
    }

    pub(in crate::shell) fn handle_workspace_key(
        &mut self,
        ks: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
        from_terminal: bool,
    ) -> bool {
        if self.lock_view.is_some() {
            self.cancel_shortcut_prefix();
            self.tmux_resize_repeat = None;
            return false;
        }
        let key = ks.key.to_ascii_lowercase();
        let in_terminal = from_terminal
            || self
                .tabs
                .iter()
                .any(|t| t.primary_view.read(cx).focus_handle.is_focused(window));
        if let Some(repeat) = self.tmux_resize_repeat.take() {
            let same_owner = in_terminal
                && repeat.workspace == self.current_window
                && self
                    .tabs
                    .get(self.active_tab_idx)
                    .is_some_and(|tab| tab.id == repeat.tab_id);
            if same_owner && repeat.held(&ks.modifiers) && SplitDirection::from_key(&key).is_some()
            {
                let weak = cx.weak_entity();
                let owner = repeat.tab_id.clone();
                let workspace = repeat.workspace;
                let alt = repeat.alt;
                self.tmux_resize_repeat = Some(repeat);
                window.defer(cx, move |window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if this.lock_view.is_none()
                            && this.current_window == workspace
                            && this
                                .tabs
                                .get(this.active_tab_idx)
                                .is_some_and(|tab| tab.id == owner)
                        {
                            this.run_tmux_command(&key, !alt, alt, window, cx);
                        }
                    });
                });
                return true;
            }
        }
        if self.tmux_prefix.pending.is_some() {
            let tab_id = self.tabs.get(self.active_tab_idx).map(|tab| tab.id.clone());
            let valid = in_terminal
                && self.tmux_prefix.valid_for(
                    Instant::now(),
                    self.current_window,
                    tab_id.as_deref(),
                );
            self.cancel_shortcut_prefix();
            cx.notify();
            if valid && key == "escape" {
                return true;
            }
            let command_key =
                if !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.platform {
                    ks.key_char
                        .as_deref()
                        .filter(|text| text.chars().count() == 1)
                        .unwrap_or(&key)
                        .to_owned()
                } else {
                    key.clone()
                };
            if valid && is_tmux_command(&command_key, &ks.modifiers) {
                let key = command_key;
                if SplitDirection::from_key(&key).is_some()
                    && (ks.modifiers.control || ks.modifiers.alt)
                    && let Some(tab_id) = tab_id.as_deref()
                {
                    self.tmux_resize_repeat = Some(ResizeRepeat {
                        workspace: self.current_window,
                        tab_id: tab_id.to_owned(),
                        alt: ks.modifiers.alt,
                    });
                }
                let weak = cx.weak_entity();
                let control = ks.modifiers.control;
                let alt = ks.modifiers.alt;
                let owner = tab_id;
                let workspace = self.current_window;
                window.defer(cx, move |window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if this.lock_view.is_none()
                            && this.current_window == workspace
                            && this
                                .tabs
                                .get(this.active_tab_idx)
                                .map(|tab| tab.id.as_str())
                                == owner.as_deref()
                        {
                            this.run_tmux_command(&key, control, alt, window, cx);
                        }
                    });
                });
                return true;
            }
            // Invalid, expired, or wrong-context input cancels the prefix but is not swallowed.
        }
        if in_terminal
            && key == "b"
            && ks.modifiers.control
            && !ks.modifiers.shift
            && !ks.modifiers.alt
            && !ks.modifiers.platform
        {
            let Some(tab_id) = self.tabs.get(self.active_tab_idx).map(|tab| tab.id.clone()) else {
                return false;
            };
            let generation = self
                .tmux_prefix
                .start(Instant::now(), self.current_window, tab_id);
            self.status_message = "Ctrl+B".to_owned();
            cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
                cx.background_executor()
                    .timer(SHORTCUT_PREFIX_TIMEOUT)
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    if this.tmux_prefix.expire(generation, Instant::now()) {
                        clear_shortcut_status(&mut this.status_message);
                        cx.notify();
                    }
                });
            })
            .detach();
            cx.notify();
            return true;
        }
        if in_terminal
            && ks.modifiers.control
            && !ks.modifiers.shift
            && !ks.modifiers.alt
            && !ks.modifiers.platform
        {
            let delta = match key.as_str() {
                "pageup" | "page_up" => Some(-1),
                "pagedown" | "page_down" => Some(1),
                _ => None,
            };
            if let Some(delta) = delta {
                let weak = cx.weak_entity();
                let workspace = self.current_window;
                let owner = self.tabs.get(self.active_tab_idx).map(|tab| tab.id.clone());
                window.defer(cx, move |window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if this.lock_view.is_none()
                            && this.current_window == workspace
                            && this.tabs.get(this.active_tab_idx).map(|tab| &tab.id)
                                == owner.as_ref()
                        {
                            this.step_pane_tab(delta, window, cx);
                        }
                    });
                });
                return true;
            }
        }
        // GPUI's XKB backend folds Shift into printable symbols, e.g. Ctrl+Shift+1
        // arrives as Ctrl+! with the Shift flag cleared. Unshifted Ctrl+1 remains untouched.
        let shifted_symbol = matches!(
            key.as_str(),
            "!" | "@" | "#" | "$" | "%" | "^" | "&" | "*" | "("
        );
        if self.window_dialog.is_some()
            || self.explorer_dialog.is_some()
            || self.layout.active_modal.is_some()
            || !ks.modifiers.control
            || (!ks.modifiers.shift && !shifted_symbol)
            || ks.modifiers.alt
            || ks.modifiers.platform
        {
            return false;
        }
        let idx = match key.as_str() {
            "1" | "!" | "exclam" => Some(0),
            "2" | "@" | "at" => Some(1),
            "3" | "#" | "numbersign" => Some(2),
            "4" | "$" | "dollar" => Some(3),
            "5" | "%" | "percent" => Some(4),
            "6" | "^" | "asciicircum" => Some(5),
            "7" | "&" | "ampersand" => Some(6),
            "8" | "*" | "asterisk" => Some(7),
            "9" | "(" | "parenleft" => Some(8),
            "pageup" | "page_up" => {
                Some((self.current_window + self.windows.len() - 1) % self.windows.len())
            }
            "pagedown" | "page_down" => Some((self.current_window + 1) % self.windows.len()),
            _ => None,
        };
        if let Some(idx) = idx {
            self.switch_window(idx, window, cx);
            true
        } else {
            false
        }
    }

    /// Transfer a live entity into the active group of a different workspace.
    /// Authentication prompts and running Sender plans are intentionally not moved.
    pub(in crate::shell) fn move_tab_to_workspace(
        &mut self,
        drag: &TerminalTabDrag,
        target: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lock_view.is_some()
            || self.window_dialog.is_some()
            || self.explorer_dialog.is_some()
            || self.layout.active_modal.is_some()
            || self.ssh_prompt.is_some()
            || self.ssh_password_prompt.is_some()
            || drag.workspace != self.current_window
            || target == self.current_window
        {
            return;
        }
        if self.sender.is_running {
            self.status_message =
                tr("Stop the Sender before moving a tab between workspaces.").to_owned();
            cx.notify();
            return;
        }
        let Some(idx) = self.tabs.iter().position(|tab| tab.id == drag.id) else {
            return;
        };
        if self.tabs[idx].primary_view.read(cx).session.runtime_state()
            == SessionRuntimeState::Connecting
        {
            self.status_message =
                tr("Wait for the connection to finish before moving the tab.").to_owned();
            cx.notify();
            return;
        }
        let Some(destination) = self.windows.get(target).and_then(|w| w.state.as_ref()) else {
            return;
        };
        if destination.sender.is_running {
            self.status_message =
                tr("Stop the Sender before moving a tab between workspaces.").to_owned();
            cx.notify();
            return;
        }
        if destination.tabs.iter().any(|t| t.id == drag.id)
            || destination
                .tabs
                .get(destination.active_tab_idx)
                .is_some_and(|tab| {
                    !destination
                        .terminal_split
                        .as_ref()
                        .is_some_and(|tree| tree.contains(&tab.id))
                })
        {
            return;
        }
        let active_id = self.tabs.get(self.active_tab_idx).map(|t| t.id.clone());
        let successor = self
            .terminal_split
            .as_ref()
            .and_then(|t| t.group(&drag.id))
            .and_then(|ids| {
                let at = ids.iter().position(|id| id == &drag.id)?;
                ids.get(at + 1)
                    .or_else(|| at.checked_sub(1).and_then(|n| ids.get(n)))
                    .cloned()
            });
        let moved = self.tabs.remove(idx);
        self.terminal_split = self
            .terminal_split
            .take()
            .and_then(|tree| tree.without(&drag.id));
        self.sender.selected_tab_ids.retain(|id| id != &drag.id);
        self.terminal_cwds.remove(&drag.id);
        let chosen = if active_id.as_deref() == Some(drag.id.as_str()) {
            successor
        } else {
            active_id
        };
        self.active_tab_idx = chosen
            .as_ref()
            .and_then(|id| self.tabs.iter().position(|t| &t.id == id))
            .unwrap_or_else(|| {
                let mut leaves = Vec::new();
                if let Some(tree) = &self.terminal_split {
                    tree.leaves(&mut leaves);
                }
                self.tabs
                    .iter()
                    .position(|t| leaves.contains(&t.id))
                    .unwrap_or(0)
            });
        if self.tabs.is_empty()
            || !self
                .terminal_split
                .as_ref()
                .is_some_and(|t| matches!(t, TerminalSplit::Branch { .. }))
        {
            self.split_zoomed = false;
        }
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            if let Some(tree) = &mut self.terminal_split {
                tree.select(&tab.id);
            }
            window.focus(&tab.primary_view.read(cx).focus_handle.clone(), cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
        self.cancel_shortcut_prefix();
        self.tmux_resize_repeat = None;
        self.reconcile_filer_context();
        let target_state = self.windows[target]
            .state
            .as_mut()
            .expect("destination checked above");
        let anchor = target_state
            .tabs
            .get(target_state.active_tab_idx)
            .map(|t| t.id.clone());
        match (&mut target_state.terminal_split, anchor) {
            (Some(tree), Some(anchor)) => {
                tree.add_to_group(&anchor, moved.id.clone());
            }
            _ => target_state.terminal_split = Some(TerminalSplit::leaf(moved.id.clone())),
        }
        moved.primary_view.update(cx, |view, vcx| {
            view.set_theme(MetroTheme::for_mode(target_state.layout.theme_mode), vcx);
            view.set_font_size(target_state.layout.font_size_px, vcx);
            view.gutter_mode = target_state.layout.gutter_mode;
            view.highlight_keywords = target_state.layout.highlight_keywords;
            vcx.notify();
        });
        target_state.tabs.push(moved);
        target_state.active_tab_idx = target_state.tabs.len() - 1;
        self.status_message =
            tr("Tab moved to workspace {name}").replace("{name}", &self.windows[target].name);
        self.persist_workspaces();
        cx.notify();
    }

    pub(in crate::shell) fn switch_window(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if idx >= self.windows.len() || idx == self.current_window {
            return;
        }
        if self.layout.focus_mode {
            self.exit_focus_mode(window, cx);
        }
        let Some(next) = self.windows[idx].state.take() else {
            return;
        };
        let old = self.take_workspace();
        self.windows[self.current_window].state = Some(old);
        self.put_workspace(next);
        self.current_window = idx;
        self.active_input = ActiveTextInput::None;
        self.close_popovers();
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            let fh = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
        self.status_message = format!("{} · {} 个标签页", self.windows[idx].name, self.tabs.len());
        cx.notify();
    }

    pub(in crate::shell) fn new_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.layout.focus_mode {
            self.exit_focus_mode(window, cx);
        }
        if self.windows.len() >= 32 {
            self.status_message = tr("Maximum of 32 windows reached.").to_owned();
            cx.notify();
            return;
        }
        let mut n = 1;
        while self.windows.iter().any(|w| w.name == format!("Window {n}")) {
            n += 1;
        }
        let old = self.take_workspace();
        let theme = old.layout.theme_mode;
        self.windows[self.current_window].state = Some(old);
        self.windows.push(WorkWindow {
            name: format!("Window {n}"),
            state: None,
        });
        self.current_window = self.windows.len() - 1;
        self.layout.theme_mode = theme;
        self.layout.right_panel_visible = false;
        self.theme = MetroTheme::for_mode(theme);
        self.theme.metrics.ui_font_size = self.ui_font_size as f32;
        self.theme.metrics.ui_font_small = (self.ui_font_size as f32 * 11.0 / 12.0).round();
        self.filer_path_draft = self.filer.current_dir.display().to_string();
        self.active_input = ActiveTextInput::None;
        self.close_popovers();
        self.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
        if let Some(tab) = self.tabs.first() {
            let fh = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
        self.status_message = format!("{} 已打开", self.windows[self.current_window].name);
        cx.notify();
    }

    pub(in crate::shell) fn ask_window_dialog(
        &mut self,
        dialog: WindowDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_popovers();
        if matches!(self.window_dialog, Some(WindowDialog::ReplaceExport))
            && !matches!(dialog, WindowDialog::ReplaceExport)
        {
            self.pending_export = None;
            self.save_in_progress = false;
        }
        if matches!(
            dialog,
            WindowDialog::Close(_) | WindowDialog::CloseTabs | WindowDialog::Exit
        ) {
            self.confirmation_saved_input = self.active_input;
        }
        let name = match dialog {
            WindowDialog::Rename(idx) => self.windows.get(idx).map(|item| item.name.clone()),
            WindowDialog::RenameTab(idx) => self.tabs.get(idx).map(|tab| tab.title.clone()),
            WindowDialog::Close(_)
            | WindowDialog::CloseTabs
            | WindowDialog::SignalProcess
            | WindowDialog::Exit
            | WindowDialog::ReplaceExport => None,
        };
        if let Some(name) = name {
            self.window_name_draft = name;
            self.active_input = ActiveTextInput::WindowName;
            self.edit_field = ActiveTextInput::None;
            self.init_edit_selection();
            self.edit_anchor = 0;
        } else {
            self.active_input = ActiveTextInput::None;
        }
        self.window_dialog = Some(dialog);
        self.confirmation_generation = self.confirmation_generation.wrapping_add(1);
        self.native_confirmation_open = false;
        if matches!(
            dialog,
            WindowDialog::Close(_) | WindowDialog::CloseTabs | WindowDialog::Exit
        ) {
            self.open_native_confirmation(dialog, window, cx);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(in crate::shell) fn request_close_tabs(
        &mut self,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<_> = ids
            .into_iter()
            .filter(|id| self.tabs.iter().any(|tab| &tab.id == id))
            .collect();
        if ids.is_empty() {
            return;
        }
        self.pending_close_tabs = ids;
        self.pending_close_workspace = self.current_window;
        self.ask_window_dialog(WindowDialog::CloseTabs, window, cx);
    }

    pub(in crate::shell) fn cancel_window_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_monitor_signal = None;
        self.native_confirmation_open = false;
        self.confirmation_window = None;
        self.confirmation_generation = self.confirmation_generation.wrapping_add(1);
        if matches!(self.window_dialog.take(), Some(WindowDialog::ReplaceExport)) {
            self.pending_export = None;
            self.save_in_progress = false;
            self.status_message = tr("Save cancelled.").to_owned();
        }
        self.active_input = ActiveTextInput::None;
        if self.lock_view.is_some() {
            self.active_input = match self.lock_view {
                Some(LockView::Setup) if self.lock_settings.has_password() => {
                    ActiveTextInput::LockCurrent
                }
                Some(LockView::Setup) => ActiveTextInput::LockPassword,
                Some(LockView::Locked) if self.lock_settings.has_password() => {
                    ActiveTextInput::LockPassword
                }
                _ => ActiveTextInput::None,
            };
            window.focus(&self.focus_handle, cx);
        } else if self.ssh_password_prompt.is_some() {
            self.active_input = ActiveTextInput::SshPassword;
            window.focus(&self.focus_handle, cx);
        } else if self.ssh_prompt.is_some() {
            window.focus(&self.focus_handle, cx);
        } else if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            let focus = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
        }
        if self.dialog_window.is_some() {
            self.active_input = self.confirmation_saved_input;
            self.activate_top_dialog(cx);
        }
        cx.notify();
    }

    pub(in crate::shell) fn submit_window_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.window_dialog.take() else {
            return;
        };
        self.native_confirmation_open = false;
        self.confirmation_window = None;
        self.confirmation_generation = self.confirmation_generation.wrapping_add(1);
        self.active_input = ActiveTextInput::None;
        match dialog {
            WindowDialog::Rename(idx) => {
                if let Some(item) = self.windows.get_mut(idx) {
                    let name: String = self.window_name_draft.trim().chars().take(40).collect();
                    item.name = if name.is_empty() {
                        format!("Window {}", idx + 1)
                    } else {
                        name
                    };
                    self.status_message = format!("窗口已重命名为 {}", item.name);
                }
            }
            WindowDialog::RenameTab(idx) => {
                let name: String = self.window_name_draft.trim().chars().take(80).collect();
                if let Some(tab) = self.tabs.get_mut(idx) {
                    let name = if name.is_empty() {
                        tab.default_title.clone()
                    } else {
                        name
                    };
                    tab.title = name.clone();
                    tab.primary_view
                        .update(cx, |view, _| view.title = name.clone());
                    self.status_message = tr("Tab renamed to {title}").replace("{title}", &name);
                }
            }
            WindowDialog::ReplaceExport => {
                if let Some(pending) = self.pending_export.take() {
                    let save_epoch = self.save_epoch.clone();
                    let generation = save_epoch.load(std::sync::atomic::Ordering::Acquire);
                    cx.spawn(async move |weak, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                if save_epoch.load(std::sync::atomic::Ordering::Acquire)
                                    != generation
                                {
                                    return Err(std::io::Error::other("Save cancelled."));
                                }
                                replace_export(
                                    &pending.path,
                                    pending.content.as_bytes(),
                                    &pending.expected,
                                )
                                .map(|()| (pending.path, pending.kind))
                            })
                            .await;
                        let _ = weak.update(cx, |this, cx| {
                            if this.save_epoch.load(std::sync::atomic::Ordering::Acquire)
                                != generation
                            {
                                return;
                            }
                            this.save_in_progress = false;
                            this.status_message = export_result_message(result);
                            cx.notify();
                        });
                    })
                    .detach();
                } else {
                    self.save_in_progress = false;
                }
            }
            WindowDialog::CloseTabs => {
                let ids = std::mem::take(&mut self.pending_close_tabs);
                if self.current_window == self.pending_close_workspace {
                    for id in ids {
                        if let Some(idx) = self.tabs.iter().position(|tab| tab.id == id) {
                            self.close_tab(idx, cx);
                        }
                    }
                }
            }
            WindowDialog::SignalProcess => {
                if let Some((target, signal)) = self.pending_monitor_signal.take() {
                    if !self.monitor_target_is_current(&target) {
                        self.status_message =
                            tr("Process action cancelled because the active session changed.")
                                .to_owned();
                        cx.notify();
                        return;
                    }
                    if target.remote_lease.is_some() {
                        let action = if signal == ProcessSignal::Kill {
                            metroterm_session::monitor::RemoteProcessAction::Kill
                        } else {
                            metroterm_session::monitor::RemoteProcessAction::Terminate
                        };
                        self.request_remote_process_action(target, action, cx);
                        cx.notify();
                        return;
                    }
                    let label = if signal == ProcessSignal::Kill {
                        "SIGKILL"
                    } else {
                        "SIGTERM"
                    };
                    self.status_message =
                        match send_process_signal(target.pid, target.start_ticks, signal) {
                            Ok(()) => tr("Sent {signal} to PID {pid}.")
                                .replace("{signal}", label)
                                .replace("{pid}", &target.pid.to_string()),
                            Err(err) => {
                                tr("Process signal failed: {error}").replace("{error}", &err)
                            }
                        };
                }
            }
            WindowDialog::Exit => {
                self.capture_main_window_size(window);
                self.persist_workspaces();
                cx.quit();
                return;
            }
            WindowDialog::Close(idx) => {
                if self.windows.len() > 1 && idx < self.windows.len() {
                    if idx == self.current_window {
                        let next = if idx + 1 < self.windows.len() {
                            idx + 1
                        } else {
                            idx - 1
                        };
                        self.switch_window(next, window, cx);
                    }
                    let removed = self.windows.remove(idx);
                    if let Some(state) = removed.state {
                        for tab in state.tabs {
                            tab.primary_view.read(cx).session.shutdown();
                        }
                    }
                    if idx < self.current_window {
                        self.current_window -= 1;
                    }
                    self.status_message = format!("{} 已关闭", removed.name);
                }
            }
        }
        if self.dialog_window.is_some() {
            self.active_input = self.confirmation_saved_input;
            self.activate_top_dialog(cx);
        } else if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            let fh = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
        cx.notify();
    }

    pub(in crate::shell) fn move_window(
        &mut self,
        idx: usize,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        let target = idx.checked_add_signed(delta);
        if let Some(target) = target.filter(|n| *n < self.windows.len()) {
            self.windows.swap(idx, target);
            if self.current_window == idx {
                self.current_window = target;
            } else if self.current_window == target {
                self.current_window = idx;
            }
        }
        cx.notify();
    }

    pub fn spawn_tab_from_profile(&mut self, profile: ConnectionProfile, cx: &mut Context<Self>) {
        self.spawn_tab_from_profile_with_password(profile, None, cx);
    }

    /// Opens a tab, optionally pre-answering the first SSH password prompt with a
    /// value typed in the connection form. The secret lives only in the worker.
    pub fn spawn_tab_from_profile_with_password(
        &mut self,
        profile: ConnectionProfile,
        initial_password: Option<Zeroizing<String>>,
        cx: &mut Context<Self>,
    ) {
        self.spawn_tab_from_profile_with_credentials(profile, initial_password, Vec::new(), cx);
    }

    /// Like [`Self::spawn_tab_from_profile_with_password`], but also passes
    /// per-hop passwords typed for custom jump hosts. They answer each hop's
    /// first password attempt and are never written to the profile.
    pub fn spawn_tab_from_profile_with_credentials(
        &mut self,
        profile: ConnectionProfile,
        initial_password: Option<Zeroizing<String>>,
        jump_passwords: Vec<metroterm_session::SshJumpPassword>,
        cx: &mut Context<Self>,
    ) {
        let tab_id = format!("tab-{}", self.next_tab_seq);
        self.next_tab_seq += 1;
        let base = profile.name.clone();
        let title = if self.tabs.iter().all(|t| t.title != base) {
            base
        } else {
            (2..)
                .map(|n| format!("{base} ({n})"))
                .find(|candidate| self.tabs.iter().all(|t| t.title != *candidate))
                .expect("available tab title")
        };
        let init_grid = TerminalGridSize {
            cols: 120,
            rows: 34,
            cell_width_px: 8,
            cell_height_px: 19,
        };
        let mut effective_profile = profile.clone();
        if effective_profile.use_global_proxy
            && matches!(
                effective_profile.transport,
                TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
            )
        {
            if self.global_proxy == ProxySpec::None {
                self.status_message =
                    tr("Global proxy is not configured; no connection was made.").to_owned();
                cx.notify();
                return;
            }
            effective_profile.proxy = self.global_proxy.clone();
            effective_profile.proxy_username = self.global_proxy_username.clone();
            effective_profile.global_proxy_credential_id = self.global_proxy_credential_id.clone();
        }
        match TerminalSessionHandle::spawn_with_credentials(
            tab_id.clone(),
            effective_profile,
            init_grid,
            self.effective_terminal_scheme(),
            self.spawn_real_pty,
            self.scrollback_lines as usize,
            initial_password,
            jump_passwords,
        ) {
            Ok(handle) => {
                let theme = self.themed(self.theme.clone());
                let font_size = self.layout.font_size_px;
                let font_ligatures = self.font_ligatures;
                let font_override = self.terminal_font.clone().map(SharedString::from);
                let render_bold = self.bold_text;
                let cursor_override = self.cursor_shape_setting();
                let cursor_blink = self.cursor_blink;
                let background_opacity = self.background_opacity;
                let gutter = self.layout.gutter_mode;
                let highlight_keywords = self.layout.highlight_keywords;
                let view_title = title.clone();
                let view_id = tab_id.clone();
                let weak_workbench = cx.weak_entity();
                let primary_view = cx.new(|vcx| {
                    let mut v = TerminalView::new(
                        view_id, view_title, handle, theme, font_size, gutter, vcx,
                    );
                    v.font_ligatures = font_ligatures;
                    v.highlight_keywords = highlight_keywords;
                    v.font_family_override = font_override;
                    v.render_bold = render_bold;
                    v.cursor_style_override = cursor_override;
                    v.set_cursor_blink(cursor_blink, vcx);
                    v.set_background_opacity(background_opacity, vcx);
                    let weak_focus = weak_workbench.clone();
                    v.workspace_focus_handler = Some(Rc::new(move |id, cx| {
                        let _ = weak_focus.update(cx, |workbench, cx| {
                            if let Some(idx) = workbench.tabs.iter().position(|t| t.id == id) {
                                if workbench.active_tab_idx != idx {
                                    workbench.cancel_shortcut_prefix();
                                }
                                workbench.active_tab_idx = idx;
                                workbench.reconcile_filer_context();
                                cx.notify();
                            }
                        });
                    }));
                    let weak_status = weak_workbench.clone();
                    v.workspace_status_handler = Some(Rc::new(move |message, cx| {
                        let _ = weak_status.update(cx, |wb, cx| {
                            if wb.lock_view.is_none() {
                                wb.status_message = message.to_owned();
                                cx.notify();
                            }
                        });
                    }));
                    let weak_context = weak_workbench.clone();
                    v.workspace_context_handler = Some(Rc::new(move |id, position, window, cx| {
                        // The terminal entity is currently borrowed for the mouse event;
                        // defer opening so popup rendering can safely inspect that entity.
                        let id = id.to_owned();
                        let parent = window.window_handle().downcast::<Workbench>();
                        let weak_context = weak_context.clone();
                        cx.defer(move |cx| {
                            let _ = weak_context.update(cx, |wb, cx| {
                                if wb.lock_view.is_some() {
                                    return;
                                }
                                let Some(idx) = wb.tabs.iter().position(|tab| tab.id == id) else {
                                    return;
                                };
                                wb.activate_terminal_tab(idx);
                                wb.close_popovers();
                                wb.terminal_context_target = Some(id);
                                wb.terminal_context_pos =
                                    (position.x / px(1.0), position.y / px(1.0));
                                wb.active_popover = Some(FloatingPopover::TerminalTextContext);
                                wb.bump_menu_anim();
                                let generation = wb.menu_anim_seq;
                                if let Some(parent) = parent {
                                    cx.defer(move |app| {
                                        let _ = parent.update(app, |wb, window, cx| {
                                            if wb.active_popover
                                                == Some(FloatingPopover::TerminalTextContext)
                                                && wb.menu_anim_seq == generation
                                            {
                                                wb.show_workbench_popup(
                                                    FloatingPopover::TerminalTextContext,
                                                    window,
                                                    cx,
                                                );
                                                cx.notify();
                                            }
                                        });
                                    });
                                }
                                cx.notify();
                            });
                        });
                    }));
                    v.workspace_key_handler = Some(Rc::new(move |key, window, cx| {
                        weak_workbench
                            .update(cx, |workbench, cx| {
                                workbench.handle_workspace_key(key, window, cx, true)
                            })
                            .unwrap_or(false)
                    }));
                    v
                });
                let old_active = self.tabs.get(self.active_tab_idx).map(|t| t.id.clone());
                if let Some(tree) = &mut self.terminal_split {
                    if let Some(old) = old_active {
                        tree.add_to_group(&old, tab_id.clone());
                    }
                } else {
                    self.terminal_split = Some(TerminalSplit::leaf(tab_id.clone()));
                }
                if self.explorer.profiles.iter().any(|p| p.id == profile.id) {
                    self.recent_profile_ids.retain(|id| id != &profile.id);
                    self.recent_profile_ids.insert(0, profile.id.clone());
                    self.recent_profile_ids.truncate(6);
                }
                self.tabs.push(TerminalTabEntry {
                    id: tab_id,
                    title: title.clone(),
                    default_title: title.clone(),
                    profile,
                    primary_view,
                });
                self.active_tab_idx = self.tabs.len() - 1;
                self.reconcile_filer_context();
                if let Err(err) = self.logger.record(LogLevel::Info, "session", "已启动会话") {
                    self.log_error = format!("日志写入失败：{err}");
                }
                self.status_message = tr("Opened tab {title}").replace("{title}", &title);
                cx.notify();
            }
            Err(err) => {
                if let Err(log_err) = self
                    .logger
                    .record(LogLevel::Error, "session", "启动会话失败")
                {
                    self.log_error = format!("日志写入失败：{log_err}");
                }
                self.status_message = format!("启动会话失败: {err}");
                cx.notify();
            }
        }
    }

    pub(in crate::shell) fn reconnect_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            tab.primary_view.read(cx).session.reconnect();
            self.status_message =
                tr("Reconnect requested for {title}").replace("{title}", &tab.title);
            cx.notify();
        }
    }

    pub fn close_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        let was_active = idx == self.active_tab_idx;
        let removed_id = self.tabs[idx].id.clone();
        let next_in_group = self
            .terminal_split
            .as_ref()
            .and_then(|tree| tree.group(&removed_id))
            .and_then(|ids| {
                let pos = ids.iter().position(|id| id == &removed_id)?;
                ids.get(pos + 1)
                    .or_else(|| pos.checked_sub(1).and_then(|i| ids.get(i)))
                    .cloned()
            });
        let removed = self.tabs.remove(idx);
        if let Some(tree) = self.terminal_split.take() {
            self.terminal_split = tree.without(&removed.id);
        }
        if idx < self.active_tab_idx {
            self.active_tab_idx -= 1;
        }
        self.terminal_cwds.remove(&removed.id);
        removed.primary_view.read(cx).session.shutdown();
        self.discard_stale_ssh_prompts();
        if self.tabs.is_empty() {
            self.active_tab_idx = 0;
            self.split_zoomed = false;
        } else if self.active_tab_idx >= self.tabs.len() {
            self.active_tab_idx = self.tabs.len() - 1;
        }
        self.reconcile_filer_context();
        if self.terminal_split.is_none() {
            self.terminal_split = self
                .tabs
                .get(self.active_tab_idx)
                .map(|t| TerminalSplit::leaf(t.id.clone()));
        } else if was_active {
            let mut leaves = Vec::new();
            if let Some(tree) = &self.terminal_split {
                tree.leaves(&mut leaves);
            }
            if let Some(index) = next_in_group
                .as_ref()
                .and_then(|id| self.tabs.iter().position(|t| &t.id == id))
                .or_else(|| self.tabs.iter().position(|t| leaves.contains(&t.id)))
            {
                self.active_tab_idx = index;
                self.reconcile_filer_context();
            }
        }
        if let Err(err) = self.logger.record(LogLevel::Info, "session", "已关闭会话") {
            self.log_error = format!("日志写入失败：{err}");
        }
        self.status_message = tr("Closed tab {title}").replace("{title}", &removed.title);
        cx.notify();
    }

    pub(in crate::shell) fn set_profile_on_open_tabs(
        &mut self,
        profile: &ConnectionProfile,
        old_name: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let update = |tab: &mut TerminalTabEntry, cx: &mut Context<Self>| {
            if tab.profile.id == profile.id {
                if old_name.is_some_and(|name| tab.title == name) {
                    tab.title = profile.name.clone();
                }
                tab.profile.sync_display_metadata_from(profile);
                let title = tab.title.clone();
                tab.primary_view.update(cx, |view, _| view.title = title);
            }
        };
        for tab in &mut self.tabs {
            update(tab, cx);
        }
        for window in &mut self.windows {
            if let Some(state) = &mut window.state {
                for tab in &mut state.tabs {
                    update(tab, cx);
                }
            }
        }
    }

    pub(in crate::shell) fn toggle_profile_favorite(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(profile) = self.explorer.profiles.iter_mut().find(|p| p.id == id) else {
            return;
        };
        profile.favorite = !profile.favorite;
        let profile = profile.clone();
        self.set_profile_on_open_tabs(&profile, None, cx);
        self.status_message = format!(
            "{}收藏: {}",
            if profile.favorite {
                "已添加到"
            } else {
                "已从"
            },
            profile.name
        );
        cx.notify();
    }

    pub fn toggle_active_favorite(&mut self, cx: &mut Context<Self>) {
        let id = self
            .tabs
            .get(self.active_tab_idx)
            .map(|t| t.profile.id.clone());
        if let Some(id) = id {
            self.toggle_profile_favorite(&id, cx);
        }
    }
}

impl Workbench {
    pub(in crate::shell) fn active_terminal_cwd_any(&self, cx: &App) -> Option<std::path::PathBuf> {
        self.tabs
            .get(self.active_tab_idx)
            .and_then(|t| t.primary_view.read(cx).session.current_cwd())
    }

    pub(in crate::shell) fn active_terminal_cwd_with_id(
        &self,
        cx: &App,
    ) -> Option<(String, std::path::PathBuf)> {
        if !self.local_filer_allowed() {
            return None;
        }
        let tab = self.tabs.get(self.active_tab_idx)?;
        Some((
            tab.id.clone(),
            tab.primary_view.read(cx).session.current_cwd()?,
        ))
    }
}

// These labels are application-owned; user-provided names are interpolated only
// after translating the surrounding template and are never passed to the catalog.
pub(in crate::shell) fn panel_label(view: DockPanelView) -> &'static str {
    tr(match view {
        DockPanelView::Explorer => "Explorer",
        DockPanelView::Filer => "Files",
        DockPanelView::Sender => "Sender",
        DockPanelView::Sessions => "Session",
        DockPanelView::Monitor => "Monitor",
        DockPanelView::Snippets => "Snippets",
        DockPanelView::Tunnels => "Tunnels",
    })
}

#[cfg(test)]
pub(in crate::shell) fn workspace_tooltip(name: &str, count: usize) -> String {
    tr(if count == 1 {
        "{name} · {count} tab; right-click to manage"
    } else {
        "{name} · {count} tabs; right-click to manage"
    })
    .replace("{count}", &count.to_string())
    .replace("{name}", name)
}

pub(in crate::shell) fn is_tmux_command(key: &str, modifiers: &gpui::Modifiers) -> bool {
    if modifiers.platform || (modifiers.control && modifiers.alt) {
        return false;
    }
    if modifiers.shift && key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        return false;
    }
    if modifiers.control || modifiers.alt {
        return !modifiers.shift
            && ((modifiers.control && key == "b") || SplitDirection::from_key(key).is_some());
    }
    matches!(
        key,
        "%" | "percent"
            | "\""
            | "quotedbl"
            | "!"
            | "exclam"
            | "z"
            | "x"
            | "n"
            | "p"
            | "o"
            | ";"
            | "semicolon"
            | "{"
            | "braceleft"
            | "}"
            | "braceright"
            | "&"
            | "ampersand"
            | ","
            | "comma"
            | "c"
            | "0"
            | "1"
            | "2"
            | "3"
            | "4"
            | "5"
            | "6"
            | "7"
            | "8"
            | "9"
    ) || SplitDirection::from_key(key).is_some()
}
