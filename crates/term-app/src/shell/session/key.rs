//! tmux 快捷键与工作区键盘处理。

use super::*;

impl Workbench {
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
                            self.activate_terminal_tab(idx, cx);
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
                    self.activate_terminal_tab(idx, cx);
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
                        self.activate_terminal_tab(idx, cx);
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
        if self.lock_state.lock_view.is_some() {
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
                        if this.lock_state.lock_view.is_none()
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
                        if this.lock_state.lock_view.is_none()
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
                        if this.lock_state.lock_view.is_none()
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
        if self.dialog_state.window_dialog.is_some()
            || self.explorer_dialog_open(cx)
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
}
