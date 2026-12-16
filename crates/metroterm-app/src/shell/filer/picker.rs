use super::*;

impl MetroDialogWindow {
    pub(in crate::shell) fn open_folder_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wb = self.workbench.read(cx);
        self.folder_picker_highlight = wb.draft_parent_folder.clone();
        self.folder_picker_folded.remove(&None);
        let mut parent = wb.draft_parent_folder.clone();
        let mut seen = HashSet::new();
        while let Some(id) = parent {
            if !seen.insert(id.clone()) {
                break;
            }
            parent = wb
                .explorer
                .folders
                .iter()
                .find(|f| f.id == id)
                .and_then(|f| f.parent_id.clone());
            self.folder_picker_folded.remove(&parent);
        }
        let rows = wb.explorer.folder_picker_rows(&self.folder_picker_folded);
        if let Some(index) = rows
            .iter()
            .position(|r| r.id == self.folder_picker_highlight)
        {
            self.folder_picker_scroll.scroll_to_item(index);
        }
        self.session_popup = Some(SessionPopup::Folder);
        self.show_folder_popup(window, cx);
    }

    pub(in crate::shell) fn show_folder_popup(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_select_popup(DialogSelectPopup::Folder, window, cx);
    }

    pub(in crate::shell) fn handle_folder_picker_key(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session_popup != Some(SessionPopup::Folder) {
            return false;
        }
        let rows = self
            .workbench
            .read(cx)
            .explorer
            .folder_picker_rows(&self.folder_picker_folded);
        let index = rows
            .iter()
            .position(|r| r.id == self.folder_picker_highlight)
            .unwrap_or(0);
        let row = &rows[index];
        match key {
            "up" => self.folder_picker_highlight = rows[index.saturating_sub(1)].id.clone(),
            "down" => {
                self.folder_picker_highlight = rows[(index + 1).min(rows.len() - 1)].id.clone()
            }
            "home" => self.folder_picker_highlight = rows[0].id.clone(),
            "end" => self.folder_picker_highlight = rows[rows.len() - 1].id.clone(),
            "right" if row.has_children => {
                if !self.folder_picker_folded.remove(&row.id) && index + 1 < rows.len() {
                    self.folder_picker_highlight = rows[index + 1].id.clone();
                }
            }
            "left" => {
                if row.has_children && !self.folder_picker_folded.contains(&row.id) {
                    self.folder_picker_folded.insert(row.id.clone());
                } else if let Some(parent) = &row.parent {
                    self.folder_picker_highlight = parent.clone();
                }
            }
            "enter" | "return" | "space" => {
                let selected = self.folder_picker_highlight.clone();
                self.workbench.update(cx, |wb, wcx| {
                    wb.draft_parent_folder = selected;
                    wb.active_input = ActiveTextInput::None;
                    wcx.notify();
                });
                self.session_popup = None;
            }
            "tab" => {
                self.session_popup = None;
                cx.notify();
                return false;
            }
            _ => return false,
        }
        let new_rows = self
            .workbench
            .read(cx)
            .explorer
            .folder_picker_rows(&self.folder_picker_folded);
        if let Some(i) = new_rows
            .iter()
            .position(|r| r.id == self.folder_picker_highlight)
        {
            self.folder_picker_scroll.scroll_to_item(i);
        }
        cx.notify();
        true
    }

    pub(in crate::shell) fn render_folder_picker_row(
        &self,
        row: FolderPickerRow,
        selected: bool,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id.clone();
        let toggle_id = row.id.clone();
        let hover_id = row.id.clone();
        let folded = self.folder_picker_folded.contains(&row.id);
        let highlighted = self.folder_picker_highlight == row.id;
        let root = row.parent.is_none();
        let line = to_hsla(ui.control_line);
        let mut guides: Vec<AnyElement> = row
            .guides
            .iter()
            .map(|more| {
                div()
                    .relative()
                    .w(px(16.0))
                    .h_full()
                    .flex_shrink_0()
                    .when(*more, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left(px(7.0))
                                .top_0()
                                .bottom_0()
                                .w(px(1.0))
                                .bg(line),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        if !root {
            guides.push(
                div()
                    .relative()
                    .w(px(16.0))
                    .h_full()
                    .flex_shrink_0()
                    .child(
                        div()
                            .absolute()
                            .left(px(7.0))
                            .top_0()
                            .w(px(1.0))
                            .when(row.last, |el| el.h(relative(0.5)))
                            .when(!row.last, |el| el.bottom_0())
                            .bg(line),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(7.0))
                            .right(px(1.0))
                            .top(relative(0.5))
                            .h(px(1.0))
                            .bg(line),
                    )
                    .into_any_element(),
            );
        }
        create_select_option(
            SharedString::from(format!(
                "folder-picker-row-{}",
                id.as_deref().unwrap_or("root")
            )),
            ui,
            selected || highlighted,
        )
        .px(px(8.0))
        .flex_shrink_0()
        .gap(px(0.0))
        .items_stretch()
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            if *hovered {
                this.folder_picker_highlight = hover_id.clone();
                cx.notify();
            }
        }))
        .on_click(cx.listener(move |this, _, _, dcx| {
            this.session_popup = None;
            let id = id.clone();
            this.workbench.update(dcx, |wb, wcx| {
                wb.draft_parent_folder = id;
                wb.active_input = ActiveTextInput::None;
                wcx.notify();
            });
            dcx.stop_propagation();
        }))
        .children(guides)
        .child(
            div()
                .id(SharedString::from(format!(
                    "folder-picker-toggle-{}",
                    toggle_id.as_deref().unwrap_or("root")
                )))
                .w(px(14.0))
                .h_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .when(row.has_children, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(to_hsla(ui.control_hover)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.folder_picker_folded.remove(&toggle_id) {
                                this.folder_picker_folded.insert(toggle_id.clone());
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .child(create_icon(
                            if folded {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            },
                            12.0,
                            to_hsla(ui.muted),
                        ))
                })
                .when(!row.has_children, |el| {
                    el.child(div().size(px(3.0)).bg(line))
                }),
        )
        .child(
            div()
                .w(px(16.0))
                .ml(px(4.0))
                .mr(px(6.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(create_icon(
                    if root {
                        IconName::Home
                    } else if row.has_children && !folded {
                        IconName::FolderFilled
                    } else {
                        IconName::Folder
                    },
                    14.0,
                    to_hsla(ui.muted),
                )),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .mr(px(metroterm_ui::METRO_SPACE_RELATED))
                .flex()
                .items_center()
                .child(if root {
                    tr("Top level").to_owned()
                } else {
                    row.name
                }),
        )
        .when(row.session_count > 0, |el| {
            el.child(
                div()
                    .min_w(px(16.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .text_size(metroterm_ui::ui_text_size(10.0))
                    .text_color(to_hsla(ui.muted))
                    .child(row.session_count.to_string()),
            )
        })
        .child(
            div()
                .w(px(18.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .when(selected, |el| {
                    el.child(create_icon(IconName::Check, 12.0, to_hsla(ui.ink)))
                }),
        )
        .into_any_element()
    }
}

/// Fallback for minimal Linux desktops that have no XDG file-chooser portal.
#[cfg(target_os = "linux")]
pub(in crate::shell) fn choose_directory_with_zenity() -> Result<Option<std::path::PathBuf>, String>
{
    // Zenity 4's GTK file picker no longer accepts --filename or --title on all builds.
    let output = std::process::Command::new("zenity")
        .args(["--file-selection", "--directory"])
        .output()
        .map_err(|_| "请安装 zenity 或启用桌面文件选择器".to_owned())?;
    if output.status.success() {
        let value =
            String::from_utf8(output.stdout).map_err(|_| "选择的路径不是有效 UTF-8".to_owned())?;
        let value = value.trim_end_matches(['\r', '\n']);
        if value.is_empty() {
            return Err("目录选择器未返回路径".into());
        }
        Ok(Some(std::path::PathBuf::from(value)))
    } else if output.status.code() == Some(1) {
        Ok(None)
    } else {
        Err("系统目录选择器启动失败，请检查桌面环境或安装 zenity".into())
    }
}
