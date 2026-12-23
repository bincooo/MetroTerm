use super::*;

pub(in crate::shell) mod appearance;

fn settings_scheme_preview(
    theme: MetroThemeMode,
    path: &str,
    checked: Option<&(String, TerminalScheme)>,
    applied_path: Option<&str>,
    applied: Option<&TerminalScheme>,
) -> Option<TerminalScheme> {
    let path = path.trim();
    if path.is_empty() {
        return Some(MetroTheme::for_mode(theme).terminal);
    }
    checked
        .filter(|(checked_path, _)| checked_path == path)
        .map(|(_, scheme)| scheme.clone())
        .or_else(|| {
            (applied_path == Some(path))
                .then(|| applied.cloned())
                .flatten()
        })
}

#[cfg(test)]
pub(in crate::shell) fn settings_button_probe(
    probe: Rc<Cell<Option<Bounds<Pixels>>>>,
) -> impl IntoElement {
    canvas(
        move |bounds, _, _| probe.set(Some(bounds)),
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl MetroDialogWindow {
    /// Ask for a directory without changing the application's file pane or saved settings.
    pub(in crate::shell) fn choose_log_directory(&mut self, cx: &mut Context<Self>) {
        if self.log_folder_choosing {
            return;
        }
        self.log_folder_choosing = true;
        let result = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择目录".into()),
        });
        cx.spawn(async move |weak, cx| {
            let selection: Result<Option<std::path::PathBuf>, String> = match result.await {
                Ok(Ok(Some(paths))) => Ok(paths.into_iter().next()),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(error)) => {
                    #[cfg(target_os = "linux")]
                    {
                        let _ = error;
                        cx.background_executor()
                            .spawn(async move { term_files::choose_directory_with_zenity() })
                            .await
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        let _ = error;
                        Err("无法打开系统目录选择器".into())
                    }
                }
                Err(_) => Err("目录选择窗口已关闭".into()),
            };
            let _ = weak.update(cx, |this, cx| {
                this.log_folder_choosing = false;
                this.workbench.update(cx, |wb, wcx| {
                    if wb.layout.active_modal != Some(ActiveModal::LogSettings) {
                        return;
                    }
                    match selection {
                        Ok(Some(dir)) => {
                            match wb.logger.path_in_selected_directory(&wb.log_draft, &dir) {
                                Ok(path) => {
                                    wb.commit_number_edit(wcx);
                                    wb.log_draft.path = path;
                                    wb.active_input = ActiveTextInput::None;
                                    wb.edit_field = ActiveTextInput::None;
                                    wb.log_error.clear();
                                }
                                Err(error) => wb.log_error = format!("选择目录失败：{error}"),
                            }
                        }
                        Ok(None) => {}
                        Err(error) => wb.log_error = format!("无法选择目录：{error}"),
                    }
                    wcx.notify();
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn terminal_theme_choice(path: &str) -> TerminalThemeChoice {
        let label = std::path::Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(path)
            .to_owned();
        let (scheme, error) = match Workbench::read_terminal_scheme(path) {
            Ok(scheme) => (scheme, None),
            Err(error) => (None, Some(error)),
        };
        TerminalThemeChoice {
            path: path.to_owned(),
            label,
            scheme,
            error,
        }
    }

    /// Read the upstream-compatible black/white theme directory. No file is modified.
    pub(in crate::shell) fn refresh_terminal_themes(&mut self, cx: &mut Context<Self>) {
        let wb = self.workbench.read(cx);
        let theme = wb.preferences_draft.theme;
        let current = wb.preferences_draft.terminal_scheme_path.trim().to_owned();
        let mut choices = vec![TerminalThemeChoice {
            path: String::new(),
            label: i18n("Default").to_owned(),
            scheme: Some(MetroTheme::for_mode(theme).terminal),
            error: None,
        }];
        let folder = if theme == MetroThemeMode::Light {
            "white"
        } else {
            "black"
        };
        let dir = dirs::home_dir().map(|home| home.join(".metroterm/themes").join(folder));
        if let Some(dir) = dir {
            if let Err(error) = std::fs::create_dir_all(&dir) {
                self.scheme_error = Some((
                    current.clone(),
                    format!("Cannot read the themes folder: {error}"),
                ));
            } else if let Ok(entries) = std::fs::read_dir(&dir) {
                let mut paths: Vec<_> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|path| {
                        path.extension()
                            .and_then(|s| s.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("itermcolors"))
                            && path.is_file()
                            && !is_builtin_terminal_theme_path(path)
                    })
                    .take(256)
                    .collect();
                paths.sort_by_cached_key(|p| {
                    p.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_lowercase()
                });
                for path in paths {
                    let Some(path) = path.to_str() else { continue };
                    choices.push(Self::terminal_theme_choice(path));
                }
            }
        }
        // Preserve legacy saved paths rather than silently discarding a user's existing choice.
        if !current.is_empty() && !choices.iter().any(|choice| choice.path == current) {
            choices.push(Self::terminal_theme_choice(&current));
        }
        self.terminal_colors_highlight = choices
            .iter()
            .position(|choice| choice.path == current)
            .unwrap_or(0);
        self.terminal_theme_choices = choices;
        self.terminal_theme_scroll
            .scroll_to_item(self.terminal_colors_highlight);
    }

    pub(in crate::shell) fn select_terminal_colors(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(choice) = self.terminal_theme_choices.get(index).cloned() else {
            return;
        };
        self.terminal_colors_select_open = false;
        self.scheme_error = choice.error.map(|error| (choice.path.clone(), error));
        self.scheme_preview = choice.scheme.map(|scheme| (choice.path.clone(), scheme));
        self.workbench.update(cx, |wb, wcx| {
            wb.commit_number_edit(wcx);
            wb.preferences_draft.terminal_scheme_path = choice.path;
            wb.active_input = ActiveTextInput::None;
            wb.edit_field = ActiveTextInput::None;
            wcx.notify();
        });
        cx.notify();
    }

    pub(in crate::shell) fn render_log_settings_body(
        &self,
        focus: CaretFocus,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let ui = wb.theme.ui;
        let draft = wb.log_draft.clone();
        let active = wb.active_input;
        let menu_open = wb.log_level_open;
        let error = wb.log_error.clone();
        let select_probe = self.log_select_bounds.clone();
        let muted = to_hsla(ui.muted);
        let label = |name: &'static str| create_form_label(i18n(name), &ui);
        let hint = |name: &'static str| create_form_hint(i18n(name), &ui);
        let format_button = |id: &'static str, name: &'static str, format: LogFormat| {
            let selected = draft.format == format;
            create_segmented_option(id, selected, true, &ui)
                .on_click(cx.listener(move |this, _, _, dcx| {
                    this.workbench.update(dcx, |wb, wcx| {
                        wb.commit_number_edit(wcx);
                        wb.log_draft.format = format;
                        wb.log_level_open = false;
                        wcx.notify();
                    });
                }))
                .child(i18n(name))
        };
        div().relative().flex_1().min_h_0().flex().flex_col()
            .child(create_dialog_content().child(create_dialog_scroll_content("log-settings-scroll")
                .track_scroll(&self.scroll_handle)
                .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| this.dismiss_dialog_select_popups(cx)))
                .child(div().flex().flex_col().gap(px(4.0)).child(label("Log level").h(px(16.0)))
                    .child(create_select_trigger("log-level-toggle", &ui, menu_open).relative().h(px(26.0))
                        .child(canvas(move |bounds, _, _| select_probe.set(Some(bounds)), |_, (), _, _| {}).absolute().top_0().left_0().size_full())
                        .on_click(cx.listener(|this, _, window, dcx| { let opened = this.workbench.update(dcx, |wb, wcx| { wb.commit_number_edit(wcx); wb.log_level_open = !wb.log_level_open; wcx.notify(); wb.log_level_open }); if opened { this.show_select_popup(DialogSelectPopup::LogLevel, window, dcx); } }))
                        .child(create_select_value(draft.level.label())).child(create_select_indicator(IconName::ChevronDown, 14.0, to_hsla(ui.muted))))
                    .child(hint("Minimum level written to the log file.")))
                .child(div().flex().flex_col().gap(px(4.0)).child(label("Log file"))
                    .child(div().flex().gap(px(4.0))
                        .child(create_form_field(div().id("log-path").relative().flex_1().min_w_0().h(px(26.0)).px(px(METRO_INPUT_INSET)), &ui, active == ActiveTextInput::LogPath)
                            .when(active == ActiveTextInput::LogPath, |el| el.child(ime::anchor(cx.entity(), self.focus_handle.clone())))
                            .flex().items_center().overflow_hidden().cursor_text()
                            .on_click(cx.listener(|this, _, window, dcx| { window.focus(&this.focus_handle, dcx); this.workbench.update(dcx, |wb, wcx| { wb.commit_number_edit(wcx); wb.active_input=ActiveTextInput::LogPath; wb.edit_field=ActiveTextInput::None; wb.log_level_open=false; wb.reset_caret(); wcx.notify(); }); }))
                            .child(wb.interactive_edit_value(ActiveTextInput::LogPath, draft.path.clone(), 0, wb.edit_value_view(focus, ActiveTextInput::LogPath, &draft.path, if draft.path.is_empty() && active != ActiveTextInput::LogPath { "留空使用默认路径" } else { &draft.path }), self.workbench.clone(), self.focus_handle.clone())))
                        .child(create_dialog_secondary_button("log-open-folder", &ui).px(px(0.0)).w(px(26.0)).h(px(26.0)).on_click(cx.listener(|this, _, _, dcx| this.choose_log_directory(dcx))).child(create_icon(IconName::Folder, 15.0, to_hsla(ui.ink)))))
                    .child(hint("Default: ~/.metroterm/logs/metroterm.log")))
                .child(div().flex().flex_col().gap(px(4.0)).child(label("Log format"))
                    .child(create_segmented_group(&ui)
                        .child(format_button("log-format-text", "Text", LogFormat::Text))
                        .child(format_button("log-format-json", "JSON lines", LogFormat::Json)))
                    .child(div().px(px(8.0)).py(px(4.0)).bg(to_hsla(ui.control_bg)).text_size(term_ui::ui_text_size(10.0)).text_color(muted)
                        .child(if draft.format==LogFormat::Text { "2026-11-25 12:00:00.000 INFO  [app] 应用启动" } else { "{\"time\":\"…\",\"level\":\"INFO\",\"target\":\"app\",\"message\":\"应用启动\"}" })))
                .child(div().flex().gap(px(10.0))
                    .child(div().flex_1().flex().flex_col().gap(px(4.0)).child(label("File size limit (MB)"))
                        .child(self.render_dialog_number_input(focus, "log-size", 96.0, 26.0, draft.max_size_mb.to_string(), None, draft.max_size_mb==0, draft.max_size_mb>=1024, active==ActiveTextInput::NumberField("log-size"), &ui,
                            |wb, d, wcx| { wb.log_draft.max_size_mb=(wb.log_draft.max_size_mb as i32+d).clamp(0,1024) as u32; wcx.notify(); }, cx))
                        .child(hint("0 disables rotation; maximum 1024 MB.")))
                    .child(div().flex_1().flex().flex_col().gap(px(4.0)).child(label("Retained files"))
                        .child(self.render_dialog_number_input(focus, "log-keep", 96.0, 26.0, draft.keep.to_string(), None, draft.keep==0, draft.keep>=20, active==ActiveTextInput::NumberField("log-keep"), &ui,
                            |wb, d, wcx| { wb.log_draft.keep=(wb.log_draft.keep as i32+d).clamp(0,20) as u32; wcx.notify(); }, cx))
                        .child(hint("Keep 0–20 rotated files."))))
                .child(hint("Logs application and session events, not terminal input or output."))
                .when(!error.is_empty(), |el| el.child(div().text_size(term_ui::ui_text_size(11.0)).text_color(to_hsla(ui.ink)).child(error))))
                .child(self.render_dialog_scrollbar(&ui, cx)))
            .child(create_dialog_footer(&ui)
                .child(create_dialog_secondary_button("log-cancel", &ui).on_click(cx.listener(|this, _, window, dcx| this.close_self(window, dcx))).child(i18n("Cancel")))
                .child(create_dialog_primary_button("log-save", &ui).on_click(cx.listener(|this, _, window, dcx| {
                    let saved = this.workbench.update(dcx, |wb, wcx| {
                        wb.commit_number_edit(wcx);
                        match wb.logger.configure_with(wb.log_draft.clone(), |settings| {
                            Workbench::persist_log_settings(settings)
                                .map_err(std::io::Error::other)
                        }) {
                            Ok(()) => { wb.log_error.clear(); wb.status_message="日志设置已保存".into(); if let Err(err)=wb.logger.record(LogLevel::Info,"app","日志设置已更新") { wb.log_error=format!("日志写入失败：{err}"); wcx.notify(); return false; } wcx.notify(); true },
                            Err(err) => {wb.log_error=format!("保存失败：{err}"); wcx.notify(); false}
                        }
                    });
                    if saved { this.close_self(window, dcx); }
                })).child(i18n("Save")).child(create_icon(IconName::ArrowRight, 14.0, to_hsla(ui.primary_button_ink)))))
    }

    /// Editable select: the value area uses the standard text editor while the arrow
    /// opens the existing native menu. The shared select shell is configured per use.
    fn render_font_select(
        &self,
        focus: CaretFocus,
        ui_font: bool,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let wb = self.workbench.read(cx);
        let (field, value, open, bounds, id, arrow_id, kind) = if ui_font {
            (
                ActiveTextInput::UiFont,
                wb.preferences_draft.ui_font.clone(),
                wb.ui_font_select_open,
                self.ui_font_select_bounds.clone(),
                "pref-ui-font-select",
                "pref-ui-font-arrow",
                DialogSelectPopup::UiFont,
            )
        } else {
            (
                ActiveTextInput::TerminalFont,
                wb.preferences_draft.terminal_font.clone(),
                wb.font_select_open,
                self.font_select_bounds.clone(),
                "pref-font-select",
                "pref-font-arrow",
                DialogSelectPopup::TerminalFont,
            )
        };
        let text = value.unwrap_or_default();
        let focused = wb.active_input == field;
        let display = if text.is_empty() && !focused {
            i18n("Default")
        } else {
            &text
        };
        let view = wb.edit_value_view(focus, field, &text, display);
        let edit = wb.interactive_edit_value(
            field,
            text,
            0,
            view,
            self.workbench.clone(),
            self.focus_handle.clone(),
        );
        term_ui::create_select_trigger_configured(
            id,
            ui,
            term_ui::SelectTriggerConfig {
                open,
                editable: true,
                focused,
            },
        )
        .relative()
        .h(px(PREFERENCES_CONTROL_HEIGHT))
        .text_size(term_ui::ui_text_size(12.0))
        .text_color(to_hsla(ui.ink))
        .child(
            canvas(move |b, _, _| bounds.set(Some(b)), |_, (), _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
        .when(focused, |el| {
            el.child(ime::anchor(cx.entity(), self.focus_handle.clone()))
        })
        .child(edit)
        .child(
            div()
                .id(arrow_id)
                .h_full()
                .w(px(20.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, dcx| {
                    let opened = this.workbench.update(dcx, |wb, wcx| {
                        wb.commit_number_edit(wcx);
                        wb.active_input = ActiveTextInput::None;
                        wb.edit_field = ActiveTextInput::None;
                        let next = if ui_font {
                            !wb.ui_font_select_open
                        } else {
                            !wb.font_select_open
                        };
                        wb.ui_font_select_open = ui_font && next;
                        wb.font_select_open = !ui_font && next;
                        wcx.notify();
                        next
                    });
                    if opened {
                        this.agent_sound_select_open = false;
                        this.terminal_colors_select_open = false;
                        this.show_select_popup(kind, window, dcx);
                    }
                    dcx.stop_propagation();
                }))
                .child(create_select_indicator(
                    IconName::ChevronDown,
                    14.0,
                    to_hsla(ui.muted),
                )),
        )
    }

    pub(in crate::shell) fn render_settings_body(
        &self,
        focus: CaretFocus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let ui = wb.theme.ui;
        let draft = wb.preferences_draft.clone();
        let audio_error = self.agent_sound_error.clone();
        #[cfg(test)]
        let audio_preview_probe = self.agent_sound_preview_bounds.clone();
        let scheme_error = self
            .scheme_error
            .as_ref()
            .filter(|(path, _)| path == draft.terminal_scheme_path.trim())
            .map(|(_, error)| error.clone());
        let scheme_preview = if scheme_error.is_some() {
            None
        } else {
            settings_scheme_preview(
                draft.theme,
                &draft.terminal_scheme_path,
                self.scheme_preview.as_ref(),
                wb.terminal_scheme_path.as_deref(),
                wb.terminal_scheme_custom.as_ref(),
            )
        };
        #[cfg(test)]
        let cancel_probe = self.preferences_cancel_bounds.clone();
        #[cfg(test)]
        let save_probe = self.preferences_save_bounds.clone();
        let active_input = wb.active_input;
        let (preview_font_family, _) =
            term_terminal::resolve_terminal_font_stack(window, draft.terminal_font.as_deref());
        let lock_has_password = wb.lock_state.lock_settings.has_password();
        let idle_lock_supported = wb.lock_state.idle_lock_supported;
        let lock_skip_prompt = draft.lock_skip_prompt;
        let mcp_phase = wb.mcp.phase;
        let mcp_error = wb.mcp.error.clone();
        let decoration_fallback =
            cfg!(target_os = "linux") && wb.native_titlebar != wb.native_decorations_active;
        let window_opacity_supported = wb.window_opacity_supported;
        let opacity_slider_bounds = self.opacity_slider_bounds.clone();
        let opacity_slider_probe = opacity_slider_bounds.clone();
        #[cfg(test)]
        let ligatures_switch_probe = self.ligatures_switch_bounds.clone();
        let label = |text: &'static str| create_form_label(i18n(text).to_uppercase(), &ui);
        let unsupported = || create_form_hint(i18n("Not editable yet"), &ui);
        let section = create_form_section;
        create_dialog_body()
            .child(
                create_dialog_content()
                    .child(
                        create_dialog_scroll_content("settings-scroll")
                            .track_scroll(&self.scroll_handle)
                            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                                // Any open select (including the editable font pickers) is
                                // anchored to its trigger; scrolling the outer list moves that
                                // trigger, so dismiss it like the basic selects do.
                                this.dismiss_dialog_select_popups(cx);
                            }))
                            .child(
                                section().child(label("Language")).child(
                                    create_segmented_group(&ui).children(
                                        [
                                            (Language::English, "English"),
                                            (Language::Chinese, "中文"),
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        .map(
                                            |(i, (language, name))| {
                                                create_segmented_option(
                                                    ("pref-language", i),
                                                    draft.language == language,
                                                    true,
                                                    &ui,
                                                )
                                                .on_click(cx.listener(move |this, _, _, dcx| {
                                                    this.workbench.update(dcx, |wb, wcx| {
                                                        wb.commit_number_edit(wcx);
                                                        wb.preferences_draft.language = language;
                                                        wcx.notify();
                                                    });
                                                }))
                                                .child(name)
                                            },
                                        ),
                                    ),
                                ),
                            )
                            .child(
                                section().child(label("Theme")).child(
                                    create_segmented_group(&ui).children(
                                        [MetroThemeMode::Light, MetroThemeMode::Dark, MetroThemeMode::Gold].into_iter().enumerate().map(
                                            |(i, mode)| {
                                                let text = match mode {
                                                    MetroThemeMode::Dark => "Dark",
                                                    MetroThemeMode::Light => "Light",
                                                    MetroThemeMode::Gold => "Gold",
                                                };
                                                create_segmented_option(
                                                    ("set-theme", i),
                                                    draft.theme == mode,
                                                    true,
                                                    &ui,
                                                )
                                                .gap(px(6.0))
                                                .when(mode == MetroThemeMode::Gold, |el| {
                                                    el.child(create_icon(
                                                        IconName::Crown,
                                                        14.0,
                                                        to_hsla(ColorRgba::rgb(0xd9b45a)),
                                                    ))
                                                })
                                                .on_click(cx.listener(move |this, _, _, dcx| {
                                                    this.workbench.update(dcx, |wb, wcx| {
                                                        wb.commit_number_edit(wcx);
                                                        wb.preferences_draft.theme = mode;
                                                        wcx.notify();
                                                    });
                                                }))
                                                .child(i18n(text))
                                            },
                                        ),
                                    ),
                                ),
                            )
                            .child(
                                section().child(label("Terminal theme"))
                                    .child({
                                        let bounds = self.terminal_colors_bounds.clone();
                                        let selected = if draft.terminal_scheme_path.trim().is_empty() {
                                            i18n("Default").to_owned()
                                        } else {
                                            std::path::Path::new(draft.terminal_scheme_path.trim()).file_stem()
                                                .and_then(|v| v.to_str()).unwrap_or(draft.terminal_scheme_path.trim()).to_owned()
                                        };
                                        create_select_trigger("terminal-colors-select", &ui, self.terminal_colors_select_open)
                                            .relative().w_full()
                                            .child(canvas(move |b, _, _| bounds.set(Some(b)), |_, (), _, _| {}).absolute().top_0().left_0().size_full())
                                            .child(create_select_value(selected).when(draft.terminal_scheme_path.trim().is_empty(), |el| el.text_color(to_hsla(ui.muted))))
                                            .child(create_select_indicator(if self.terminal_colors_select_open { IconName::ChevronUp } else { IconName::ChevronDown }, 14.0, to_hsla(ui.muted)))
                                            .on_click(cx.listener(|this, _, window, dcx| {
                                                this.terminal_colors_select_open = !this.terminal_colors_select_open;
                                                if this.terminal_colors_select_open {
                                                    this.agent_sound_select_open = false;
                                                    this.workbench.update(dcx, |wb, wcx| { wb.commit_number_edit(wcx); wb.font_select_open = false; wb.ui_font_select_open = false; wcx.notify(); });
                                                    this.show_select_popup(DialogSelectPopup::TerminalColors, window, dcx);
                                                }
                                                dcx.notify(); dcx.stop_propagation();
                                            }))
                                    })
                                    .when_some(scheme_error.clone(), |el, error| el.child(create_form_hint(error, &ui)))
                            .when_some(scheme_preview.clone(), |el, scheme| {
                                let ansi = scheme.ansi;
                                el.child(
                                    div()
                                        .child(i18n("Terminal preview"))
                                        .text_size(term_ui::ui_text_size(12.0))
                                        .text_color(to_hsla(ui.muted)),
                                )
                                    .child(
                                        create_form_preview(&ui)
                                            .bg(to_hsla(scheme.background))
                                            .font_family(preview_font_family.clone())
                                            .text_size(px(draft.font_size_px))
                                            .text_color(to_hsla(scheme.foreground))
                                            .font_weight(if draft.bold_text {
                                                gpui::FontWeight::BOLD
                                            } else {
                                                gpui::FontWeight::NORMAL
                                            })
                                            .child("AaBbCc 00 1lI {}[] => 中文 ✓")
                                            .child(
                                                div().flex().flex_wrap().gap(px(3.0))
                                                    .children(ansi.into_iter().map(|color| {
                                                        div().w(px(14.0)).h(px(12.0)).bg(to_hsla(color))
                                                    })),
                                            ),
                                    )
                            })
                            )
                            .child(
                                section()
                                    .child(div().flex().justify_between().child(label("Title bar"))
                                        .when(!cfg!(target_os = "linux"), |el| el.child(unsupported())))
                                    .child(create_segmented_group(&ui).children(
                                        [(false, "Frameless"), (true, "Native")].into_iter().enumerate().map(|(i, (native, name))| {
                                            create_segmented_option(("pref-titlebar", i), draft.native_titlebar == native, cfg!(target_os = "linux"), &ui)
                                                .when(cfg!(target_os = "linux"), |el| el.on_click(cx.listener(move |this, _, _, dcx| {
                                                    this.workbench.update(dcx, |wb, wcx| {
                                                        wb.commit_number_edit(wcx);
                                                        wb.preferences_draft.native_titlebar = native;
                                                        wcx.notify();
                                                    });
                                                })))
                                                .child(i18n(name))
                                        })
                                    ))
                                    .when(decoration_fallback, |el| el.child(create_form_hint(i18n("The window manager does not support the saved title bar style; a fallback is in use."), &ui))),
                            )
                            .child(
                                section()
                                    .child(div().flex().justify_between().child(label("Window opacity"))
                                        .when(!window_opacity_supported, |el| el.child(unsupported())))
                                    .child(div().h(px(26.0)).w_full().flex().items_center().gap(px(15.0))
                                        .child(div().id("pref-window-opacity").relative().flex_1().h(px(26.0))
                                            .when(window_opacity_supported, |el| el.cursor_pointer().on_mouse_down(MouseButton::Left,
                                                cx.listener(move |this, ev: &MouseDownEvent, _, dcx| {
                                                    if let Some(bounds) = opacity_slider_bounds.get() {
                                                        let value = opacity::opacity_from_position(ev.position.x, bounds);
                                                        this.opacity_slider_dragging = true;
                                                        this.workbench.update(dcx, |wb, wcx| {
                                                            wb.commit_number_edit(wcx);
                                                            wb.preferences_draft.window_opacity = value;
                                                            wcx.notify();
                                                        });
                                                        dcx.stop_propagation(); dcx.notify();
                                                    }
                                                })))
                                            .child(canvas(move |bounds, _, _| opacity_slider_probe.set(Some(bounds)), |_, (), _, _| {}).absolute().size_full())
                                            .child(div().absolute().left(px(5.0)).right(px(5.0)).top(px(12.0)).h(px(2.0)).bg(to_hsla(ui.control_line)))
                                            .child(div().absolute().left(gpui::relative(f32::from(draft.window_opacity.clamp(30, 100) - 30) / 70.0))
                                                .ml(px(-5.0 + 5.0 - 10.0 * (f32::from(draft.window_opacity.clamp(30, 100) - 30) / 70.0)))
                                                .top(px(7.0)).w(px(10.0)).h(px(12.0)).bg(to_hsla(ui.muted))))
                                        .child(div().w(px(42.0)).text_size(term_ui::ui_text_size(12.0)).text_color(to_hsla(ui.muted))
                                            .child(format!("{}%", draft.window_opacity.clamp(30, 100)))))
                                    .when(window_opacity_supported, |el| el.child(create_form_hint(i18n("Requires an X11 compositor; changes preview immediately."), &ui)))
                                    .when(!window_opacity_supported, |el| el.child(create_form_hint(i18n("Window opacity is unavailable on this window system."), &ui))),
                            )
                            .child(
                                section()
                                    .child(label("Fonts"))
                                    .child(
                                        div()
                                            .flex()
                                            .gap(px(12.0))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(5.0))
                                                    .child(label("Terminal font"))
                                                    .child(self.render_font_select(focus, false, &ui, cx))
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(5.0))
                                                    .child(label("Interface font"))
                                                    .child(self.render_font_select(focus, true, &ui, cx))
                                            ),
                                    )
                                    .child(
                                        create_form_preview(&ui)
                                            .child(
                                                div()
                                                    .font_family(preview_font_family.clone())
                                                    .text_size(px(draft.font_size_px))
                                                    .font_weight(if draft.bold_text {
                                                        gpui::FontWeight::BOLD
                                                    } else {
                                                        gpui::FontWeight::NORMAL
                                                    })
                                                    .text_color(to_hsla(ui.ink))
                                                    .child("AaBbCc 00 1lI {}[] => 中文 ✓"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(term_ui::ui_text_size(11.0))
                                                    .text_color(to_hsla(ui.muted))
                                                    .child(i18n("Session · Preferences · Settings…")),
                                            ),
                                    ),
                            )
                            .child(
                                section()
                                    .child(label("Bold text"))
                                    .child(
                                        create_segmented_group(&ui).children(
                                            [(false, "Regular"), (true, "Bold")]
                                                .into_iter()
                                                .enumerate()
                                                .map(|(i, (value, name))| {
                                                    create_segmented_option(
                                                        ("pref-bold", i),
                                                        draft.bold_text == value,
                                                        true,
                                                        &ui,
                                                    )
                                                    .on_click(cx.listener(
                                                        move |this, _, _, dcx| {
                                                            this.workbench.update(
                                                                dcx,
                                                                |wb, wcx| {
                                                                    wb.commit_number_edit(wcx);
                                                                    wb.preferences_draft
                                                                        .bold_text = value;
                                                                    wcx.notify();
                                                                },
                                                            );
                                                        },
                                                    ))
                                                    .child(i18n(name))
                                                }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(12.0))
                                    .flex_shrink_0()
                                    .child(
                                        section()
                                            .flex_1()
                                            .min_w_0()
                                            .child(label("Terminal font size"))
                                            .child(self.render_dialog_number_input(
                                                focus,
                                                "pref-font-size",
                                                96.0,
                                                PREFERENCES_CONTROL_HEIGHT,
                                                format!("{:.0}", draft.font_size_px),
                                                Some("px"),
                                                draft.font_size_px <= 10.0,
                                                draft.font_size_px >= 24.0,
                                                active_input
                                                    == ActiveTextInput::NumberField(
                                                        "pref-font-size",
                                                    ),
                                                &ui,
                                                |wb, delta, wcx| {
                                                    wb.preferences_draft.font_size_px =
                                                        (wb.preferences_draft.font_size_px
                                                            + delta as f32)
                                                            .clamp(10.0, 24.0);
                                                    wcx.notify();
                                                },
                                                cx,
                                            )),
                                    )
                                    .child(section().flex_1().min_w_0().child(label("UI font size")).child(self.render_dialog_number_input(
                                focus, "pref-ui-font-size", 96.0, PREFERENCES_CONTROL_HEIGHT,
                                draft.ui_font_size.to_string(), Some("px"),
                                draft.ui_font_size <= 10, draft.ui_font_size >= 16,
                                active_input == ActiveTextInput::NumberField("pref-ui-font-size"), &ui,
                                |wb, delta, wcx| { wb.preferences_draft.ui_font_size = (wb.preferences_draft.ui_font_size as i32 + delta).clamp(10, 16) as u32; wcx.notify(); }, cx)))
                                    .child(
                                        section()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex()
                                                    .justify_between()
                                                    .child(label("Scrollback lines")),
                                            )
                                            .child(self.render_dialog_number_input(
                                                focus,
                                                "pref-scrollback",
                                                96.0,
                                                PREFERENCES_CONTROL_HEIGHT,
                                                draft.scrollback_lines.to_string(),
                                                None,
                                                draft.scrollback_lines <= 1_000,
                                                draft.scrollback_lines >= 200_000,
                                                active_input
                                                    == ActiveTextInput::NumberField(
                                                        "pref-scrollback",
                                                    ),
                                                &ui,
                                                |wb, delta, wcx| {
                                                    wb.preferences_draft.scrollback_lines =
                                                        (wb.preferences_draft.scrollback_lines
                                                            as i32
                                                            + delta * 1000)
                                                            .clamp(1_000, 200_000)
                                                            as u32;
                                                    wcx.notify();
                                                },
                                                cx,
                                            )),
                                    )
                            )
                            .child(
                                section()
                                    .child(div().flex().items_center().justify_between()
                                        .child(label("Terminal font ligatures"))
                                        .child({
                                            let switch = create_switch("pref-ligatures-switch", draft.ligatures, &ui).relative();
                                            #[cfg(test)]
                                            let switch = switch.child(settings_button_probe(ligatures_switch_probe));
                                            switch.on_click(cx.listener(|this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| {
                                                wb.commit_number_edit(wcx);
                                                wb.preferences_draft.ligatures = !wb.preferences_draft.ligatures;
                                                wcx.notify();
                                            })))
                                        }))
                                    .child(create_form_hint(i18n("Off keeps strict monospace; on enables font ligatures."), &ui)),
                            )
                    .child(
                        section()
                            .child(label("Cursor style"))
                            .child(create_segmented_group(&ui).children(
                                [
                                    (0u8, "Follow terminal"),
                                    (1u8, "Block"),
                                    (2u8, "Bar"),
                                    (3u8, "Underline"),
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(i, (value, name))| {
                                    create_segmented_option(
                                        ("pref-cursor-style", i),
                                        draft.cursor_style == value,
                                        true,
                                        &ui,
                                    )
                                    .on_click(cx.listener(move |this, _, _, dcx| {
                                        this.workbench.update(dcx, |wb, wcx| {
                                            wb.commit_number_edit(wcx);
                                            wb.preferences_draft.cursor_style = value;
                                            wcx.notify();
                                        });
                                    }))
                                    .child(i18n(name))
                                }),
                            ))
                            .child(
                                div()
                                    .text_size(term_ui::ui_text_size(11.0))
                                    .text_color(to_hsla(ui.muted))
                                    .child(i18n(
                                        "Follow terminal lets DECSCUSR decide the shape.",
                                    )),
                            ),
                    )
                    .child(
                        section().child(div().flex().items_center().justify_between()
                            .child(label("Cursor blink"))
                            .child(create_switch("pref-cursor-blink-switch", draft.cursor_blink, &ui)
                                .on_click(cx.listener(|this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| {
                                    wb.commit_number_edit(wcx);
                                    wb.preferences_draft.cursor_blink = !wb.preferences_draft.cursor_blink;
                                    wcx.notify();
                                }))))),
                    )
                            .child(
                                section().child(div().flex().items_center().justify_between()
                                    .child(label("Agent tip sound"))
                                    .child(create_switch("pref-agent-sound-switch", draft.agent_sound != crate::shell::agent::AgentSound::Off, &ui)
                                        .on_click(cx.listener(|this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| {
                                            wb.commit_number_edit(wcx);
                                            wb.preferences_draft.agent_sound = if wb.preferences_draft.agent_sound == crate::shell::agent::AgentSound::Off { wb.preferences_draft.agent_sound_choice } else { crate::shell::agent::AgentSound::Off };
                                            wcx.notify();
                                        })))))
                                    .when(draft.agent_sound != crate::shell::agent::AgentSound::Off, |el| el
                                    .child(div().w_full().flex().items_center().gap(px(6.0))
                                        .child({
                                            let bounds = self.agent_sound_select_bounds.clone();
                                            create_select_trigger("agent-sound-select", &ui, self.agent_sound_select_open)
                                                .relative().flex_1().min_w_0()
                                                .child(canvas(move |bounds_now, _, _| bounds.set(Some(bounds_now)), |_, (), _, _| {})
                                                    .absolute().top_0().left_0().size_full())
                                                .child(create_select_value(i18n(if draft.agent_sound == crate::shell::agent::AgentSound::Off { draft.agent_sound_choice } else { draft.agent_sound }.label())))
                                                .child(create_select_indicator(if self.agent_sound_select_open { IconName::ChevronUp } else { IconName::ChevronDown }, 14.0, to_hsla(ui.muted)))
                                                .on_click(cx.listener(|this, _, window, dcx| {
                                                    this.agent_sound_select_open = !this.agent_sound_select_open;
                                                    if this.agent_sound_select_open {
                                                        this.terminal_colors_select_open = false;
                                                        this.agent_sound_highlight = crate::shell::agent::AgentSound::SELECTABLE.iter()
                                                            .position(|sound| { let draft = &this.workbench.read(dcx).preferences_draft; *sound == if draft.agent_sound == crate::shell::agent::AgentSound::Off { draft.agent_sound_choice } else { draft.agent_sound } }).unwrap_or(0);
                                                        this.workbench.update(dcx, |wb, wcx| {
                                                            wb.commit_number_edit(wcx); wb.font_select_open = false; wb.ui_font_select_open = false; wcx.notify();
                                                        });
                                                        this.show_select_popup(DialogSelectPopup::AgentSound, window, dcx);
                                                    }
                                                    dcx.notify(); dcx.stop_propagation();
                                                }))
                                        })
                                        .child({
                                            let button = create_dialog_secondary_button("agent-sound-preview", &ui).relative().gap(px(6.0));
                                            #[cfg(test)]
                                            let button = button.child(settings_button_probe(audio_preview_probe));
                                            button.on_click(cx.listener(|this, _, _, dcx| {
                                                let sound = this.workbench.read(dcx).preferences_draft.agent_sound_choice;
                                                this.agent_sound_error.clear();
                                                let result = crate::shell::agent::play(sound, true);
                                                dcx.notify();
                                                dcx.spawn(async move |weak, cx| {
                                                    if let Ok(Err(error)) = result.recv().await {
                                                        let _ = weak.update(cx, |this, cx| { this.agent_sound_error = error; cx.notify(); });
                                                    }
                                                }).detach();
                                            }))
                                            .child(create_icon(IconName::Play, 11.0, to_hsla(ui.muted)))
                                            .child(i18n("Play"))
                                        }))
                                    .child(create_form_hint(i18n("Played when an agent needs input or finishes its turn."), &ui))
                                    .when(!audio_error.is_empty(), |el| el.child(create_form_hint(i18n(&audio_error).to_owned(), &ui)))),
                            )
                            .child(
                                term_ui::create_settings_fieldset(i18n("Lock screen"), &ui,
                                section().child(div().flex().gap(px(12.0))
                                        .child(section().flex_1().min_w_0().child(label("Lock password"))
                                            .child(div().flex().items_center().child(div().flex_1().min_w_0().h(px(PREFERENCES_CONTROL_HEIGHT))
                                                .border_1().border_color(to_hsla(ui.control_line)).px(px(8.0)).flex().items_center()
                                                .text_color(to_hsla(ui.muted)).child(i18n(if lock_has_password { "Set" } else { "Not set" })))
                                                .child(create_dialog_secondary_button("settings-lock-set", &ui).child(i18n("Set…"))
                                                    .on_click(cx.listener(|this, _, window, dcx| this.open_settings_lock_setup(window, dcx))))))
                                        .child(section().flex_1().min_w_0().child(label("Auto lock after idle"))
                                            .when(idle_lock_supported, |el| el.child(self.render_dialog_number_input(
                                                focus, "pref-lock-idle", 96.0, PREFERENCES_CONTROL_HEIGHT, draft.lock_idle_minutes.to_string(), Some("min"),
                                                draft.lock_idle_minutes == 0, draft.lock_idle_minutes >= 1440,
                                                active_input == ActiveTextInput::NumberField("pref-lock-idle"), &ui,
                                                |wb, delta, wcx| { wb.preferences_draft.lock_idle_minutes = (i64::from(wb.preferences_draft.lock_idle_minutes) + i64::from(delta)).clamp(0, 1440) as u32; wcx.notify(); }, cx)))
                                            .when(!idle_lock_supported, |el| el.child(create_form_hint(i18n("Auto lock is unavailable on this window system."), &ui)))))
                                    .child(create_checkbox("settings-lock-prompt", !lock_skip_prompt, i18n("Offer to set a password when locking without one"), &ui)
                                        .on_click(cx.listener(|this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| { wb.preferences_draft.lock_skip_prompt = !wb.preferences_draft.lock_skip_prompt; wcx.notify(); }))))
                                    .child(create_form_hint(i18n("Auto lock: 0 = off. Keyboard and mouse activity reset the timer; terminal output does not. The lock protects this application, not the operating system."), &ui))),
                            )
                            .child(
                                section().child(div().flex().items_center().justify_between()
                                    .child(label("MCP server"))
                                    .child(create_switch("pref-mcp-enabled-switch", draft.mcp.enabled, &ui)
                                        .on_click(cx.listener(|this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| {
                                            wb.commit_number_edit(wcx);
                                            let enabled = !wb.preferences_draft.mcp.enabled;
                                            if enabled && wb.preferences_draft.mcp.token.is_empty() {
                                                match term_mcp::McpConfig::generate_token() {
                                                    Ok(token) => wb.preferences_draft.mcp.token = token,
                                                    Err(error) => { wb.mcp.error = Some(error.to_owned()); wcx.notify(); return; }
                                                }
                                            }
                                            wb.preferences_draft.mcp.enabled = enabled;
                                            wcx.notify();
                                        })))))
                                    .when(draft.mcp.enabled, |el| el.child(
                                        section().border_1().border_color(to_hsla(ui.control_line)).p(px(12.0))
                                        .child(div().flex().gap(px(12.0)).child(
                                            section().flex_1().min_w_0().child(label("Access token"))
                                                .child(div().flex().w_full().items_center()
                                                    .child(div().flex_1().min_w_0().overflow_hidden().h(px(PREFERENCES_CONTROL_HEIGHT)).px(px(8.0))
                                                        .border_1().border_color(to_hsla(ui.control_line)).bg(to_hsla(ui.control_bg))
                                                        .flex().items_center().text_size(term_ui::ui_text_size(12.0))
                                                        .child(div().w_full().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(draft.mcp.token.clone())))
                                                    .child(create_dialog_secondary_button("mcp-token-copy", &ui).child(i18n("Copy"))
                                                        .on_click(cx.listener(|this, _, _, dcx| {
                                                            let token = this.workbench.read(dcx).preferences_draft.mcp.token.clone();
                                                            if !token.is_empty() { dcx.write_to_clipboard(gpui::ClipboardItem::new_string(token)); }
                                                        })))
                                                    .child(create_dialog_secondary_button("mcp-token-new", &ui).child(i18n("New"))
                                                        .on_click(cx.listener(|this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| {
                                                            match term_mcp::McpConfig::generate_token() {
                                                                Ok(token) => wb.preferences_draft.mcp.token = token,
                                                                Err(error) => wb.mcp.error = Some(error.to_owned()),
                                                            }; wcx.notify();
                                                        }))))))
                                            .child(section().w(px(120.0)).child(label("Port"))
                                                .child(self.render_dialog_number_input(focus, "pref-mcp-port", 120.0, PREFERENCES_CONTROL_HEIGHT,
                                                    draft.mcp.port.to_string(), None, draft.mcp.port <= 1, draft.mcp.port == u16::MAX,
                                                    active_input == ActiveTextInput::NumberField("pref-mcp-port"), &ui,
                                                    |wb, delta, wcx| { wb.preferences_draft.mcp.port = (i32::from(wb.preferences_draft.mcp.port) + delta).clamp(1, 65535) as u16; wcx.notify(); }, cx))))
                                        .child(create_checkbox("mcp-allow-write", draft.mcp.allow_write, i18n("Allow agents to type, open and arrange tabs"), &ui)
                                            .on_click(cx.listener(|this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| { wb.preferences_draft.mcp.allow_write = !wb.preferences_draft.mcp.allow_write; wcx.notify(); }))))
                                        .child(create_segmented_group(&ui).children(["Claude Code", "Codex", "Gemini CLI", "JSON"].into_iter().enumerate().map(|(i, name)| {
                                            create_segmented_option(("mcp-client", i), self.mcp_client_tab == i, true, &ui)
                                                .on_click(cx.listener(move |this, _, _, dcx| { this.mcp_client_tab = i; dcx.notify(); }))
                                                .child(name)
                                        })))
                                        .child({
                                            let token = &draft.mcp.token;
                                            let base = format!("http://127.0.0.1:{}", draft.mcp.port);
                                            let auth = format!("Bearer {token}");
                                            let snippet = match self.mcp_client_tab {
                                                0 => format!("claude mcp add --transport sse metroterm {base}/sse --header \"Authorization: {auth}\""),
                                                1 => format!("# ~/.codex/config.toml\n[mcp_servers.metroterm]\nurl = \"{base}/mcp\"\nhttp_headers = {{ Authorization = \"{auth}\" }}"),
                                                2 => serde_json::json!({"mcpServers":{"metroterm":{"url":format!("{base}/sse"),"headers":{"Authorization":auth}}}}).to_string(),
                                                _ => serde_json::json!({"mcpServers":{"metroterm":{"type":"sse","url":format!("{base}/sse"),"headers":{"Authorization":auth}}}}).to_string(),
                                            };
                                            let copy = snippet.clone();
                                            create_form_preview(&ui).child(div().flex().items_start().gap(px(8.0))
                                                .child(div().flex_1().min_w_0().text_size(term_ui::ui_text_size(11.0)).child(snippet))
                                                .child(create_dialog_secondary_button("mcp-snippet-copy", &ui).child(i18n("Copy"))
                                                    .on_click(cx.listener(move |_, _, _, dcx| dcx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))))))
                                        })
                                    .child(create_form_hint(i18n("Applied when you save. When enabled, the server starts automatically on future launches."), &ui))
                                    .when(mcp_phase == mcp_control::Phase::Starting, |el| el.child(create_form_hint(i18n("MCP is starting"), &ui)))
                                    .when(mcp_phase == mcp_control::Phase::Running, |el| el.child(create_form_hint(i18n("MCP is running on localhost."), &ui)))))
                                    .when_some(mcp_error, |el, error| el.child(create_form_hint(i18n(&error).to_owned(), &ui))),
                            )
                    )
                    .child(self.render_dialog_scrollbar(&ui, cx)),
            )
            .when_some(self.settings_save_error.clone(), |el, error| el.child(create_form_hint(error, &ui)))
            .child(
                create_dialog_footer(&ui)
                    .child({
                        let button = create_dialog_secondary_button("preferences-cancel", &ui).relative();
                        #[cfg(test)]
                        let button = button.child(settings_button_probe(cancel_probe));
                        button.h(px(PREFERENCES_CONTROL_HEIGHT))
                            .px(px(14.0))
                            .on_click(
                                cx.listener(|this, _, window, dcx| this.close_self(window, dcx)),
                            )
                            .child(i18n("Cancel"))
                    })
                    .child({
                        let button = create_dialog_primary_button("preferences-save", &ui).relative();
                        #[cfg(test)]
                        let button = button.child(settings_button_probe(save_probe));
                        button.h(px(PREFERENCES_CONTROL_HEIGHT))
                            .px(px(14.0))
                            .gap(px(7.0))
                            .on_click(cx.listener(|this, _, window, dcx| {
                                let scheme_error = this.workbench.update(dcx, |wb, wcx| {
                                    wb.commit_number_edit(wcx);
                                    wb.apply_preferences(wcx)
                                });
                                if let Some(error) = scheme_error {
                                    this.settings_save_error = Some(error.clone());
                                    let path = this.workbench.read(dcx)
                                        .preferences_draft.terminal_scheme_path.trim().to_owned();
                                    this.scheme_preview = None;
                                    this.scheme_error = Some((path, error));
                                    dcx.notify();
                                } else {
                                    this.close_self(window, dcx);
                                }
                            }))
                            .child(i18n("Save"))
                            .child(create_icon(
                                IconName::ArrowRight,
                                14.0,
                                to_hsla(ui.primary_button_ink),
                            ))
                    }),
            )
            .relative()
            .when(self.settings_lock_setup, |el| el.child(self.render_settings_lock_overlay(focus, &ui, cx)))
    }
}

#[cfg(test)]
mod settings_preview_tests {
    use super::*;

    #[test]
    fn scheme_preview_uses_draft_theme_and_rejects_stale_checked_paths() {
        for mode in MetroThemeMode::ALL {
            let expected = MetroTheme::for_mode(mode).terminal;
            assert_eq!(
                settings_scheme_preview(mode, "  ", None, None, None),
                Some(expected)
            );
        }
        let checked = ("/first.itermcolors".to_owned(), TerminalScheme::dark());
        let applied = TerminalScheme::light();
        assert_eq!(
            settings_scheme_preview(
                MetroThemeMode::Gold,
                " /first.itermcolors ",
                Some(&checked),
                None,
                None
            ),
            Some(checked.1.clone())
        );
        assert_eq!(
            settings_scheme_preview(
                MetroThemeMode::Gold,
                "/second.itermcolors",
                Some(&checked),
                Some("/second.itermcolors"),
                Some(&applied)
            ),
            Some(applied)
        );
        assert_eq!(
            settings_scheme_preview(
                MetroThemeMode::Dark,
                "/other.itermcolors",
                Some(&checked),
                None,
                None
            ),
            None
        );
    }
}
