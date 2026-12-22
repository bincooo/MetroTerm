use super::*;

impl Workbench {
    /// Terminal scheme honoring a validated `.itermcolors` override; invalid or absent
    /// overrides fall back to the active theme's scheme.
    pub(in crate::shell) fn effective_terminal_scheme(&self) -> TerminalScheme {
        self.terminal_scheme_custom
            .clone()
            .unwrap_or_else(|| self.theme.terminal.clone())
    }

    /// Theme copy whose terminal scheme honors the custom override.
    pub(in crate::shell) fn themed(&self, theme: MetroTheme) -> MetroTheme {
        match &self.terminal_scheme_custom {
            Some(custom) => {
                let mut themed = theme;
                themed.terminal = custom.clone();
                themed
            }
            None => theme,
        }
    }

    pub(in crate::shell) fn cursor_shape_setting(&self) -> Option<term_vt::VtCursorShape> {
        match self.cursor_style {
            1 => Some(term_vt::VtCursorShape::Block),
            2 => Some(term_vt::VtCursorShape::Bar),
            3 => Some(term_vt::VtCursorShape::Underline),
            _ => None,
        }
    }

    /// Pushes every appearance preference onto one terminal view.
    fn apply_appearance_to_view(&self, view: &mut TerminalView, cx: &mut Context<TerminalView>) {
        view.set_font_choice(self.terminal_font.clone().map(SharedString::from), cx);
        view.set_render_bold(self.bold_text, cx);
        view.set_cursor_style(self.cursor_shape_setting(), cx);
        view.set_cursor_blink(self.cursor_blink, cx);
        view.set_background_opacity(self.background_opacity, cx);
        view.set_theme(self.themed(view.theme.clone()), cx);
    }

    /// Pushes the current appearance preferences onto every live terminal view in all
    /// workspace windows (the caller's pane keeps them live; background panes are stored).
    pub(in crate::shell) fn apply_appearance_to_views(&mut self, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            tab.primary_view
                .update(cx, |view, vcx| self.apply_appearance_to_view(view, vcx));
        }
        for window in &self.windows {
            if let Some(state) = window.state.as_ref() {
                for tab in &state.tabs {
                    tab.primary_view
                        .update(cx, |view, vcx| self.apply_appearance_to_view(view, vcx));
                }
            }
        }
        cx.notify();
    }

    pub fn set_theme_mode(&mut self, mode: MetroThemeMode, cx: &mut Context<Self>) {
        self.layout.theme_mode = mode;
        self.theme = MetroTheme::for_mode(mode);
        self.theme.metrics.ui_font_size = self.ui_font_size as f32;
        self.theme.metrics.ui_font_small = (self.ui_font_size as f32 * 11.0 / 12.0).round();
        let new_theme = self.themed(self.theme.clone());
        for tab in &self.tabs {
            let t = new_theme.clone();
            tab.primary_view.update(cx, |v, vcx| v.set_theme(t, vcx));
        }
        for workspace in &mut self.windows {
            if let Some(state) = workspace.state.as_mut() {
                state.layout.theme_mode = mode;
                for tab in &state.tabs {
                    let theme = new_theme.clone();
                    tab.primary_view
                        .update(cx, |v, vcx| v.set_theme(theme, vcx));
                }
            }
        }
        self.status_message =
            i18n_args("Switched theme: {theme}", &[("theme", i18n(mode.label()))]);
        cx.notify();
    }

    pub fn update_terminal_font_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.layout.font_size_px = (self.layout.font_size_px + delta).clamp(10.0, 24.0);
        let sz = self.layout.font_size_px;
        for tab in &self.tabs {
            tab.primary_view
                .update(cx, |v, vcx| v.set_font_size(sz, vcx));
        }
        self.status_message = i18n_args(
            "Terminal font size {size}px",
            &[("size", &format!("{sz:.0}"))],
        );
        cx.notify();
    }

    pub fn toggle_font_ligatures(&mut self, cx: &mut Context<Self>) {
        self.font_ligatures = !self.font_ligatures;
        let enabled = self.font_ligatures;
        for tab in &self.tabs {
            tab.primary_view
                .update(cx, |v, vcx| v.set_font_ligatures(enabled, vcx));
        }
        for workspace in &self.windows {
            if let Some(state) = workspace.state.as_ref() {
                for tab in &state.tabs {
                    tab.primary_view
                        .update(cx, |v, vcx| v.set_font_ligatures(enabled, vcx));
                }
            }
        }
        self.status_message = if enabled {
            "Terminal ligatures: on".to_owned()
        } else {
            "Terminal ligatures: off (strict monospace)".to_owned()
        };
        cx.notify();
    }

    pub fn cycle_gutter_mode(&mut self, cx: &mut Context<Self>) {
        self.layout.gutter_mode = self.layout.gutter_mode.next();
        let mode = self.layout.gutter_mode;
        for tab in &self.tabs {
            tab.primary_view.update(cx, |v, vcx| {
                v.gutter_mode = mode;
                vcx.notify();
            });
        }
        self.status_message = i18n_args("Gutter mode: {mode}", &[("mode", i18n(mode.label()))]);
        cx.notify();
    }
}

impl Workbench {
    pub(in crate::shell) fn set_ui_font_override(font: Option<String>) {
        term_ui::set_ui_font_family(font);
    }

    pub(in crate::shell) fn ui_font_family(window: &Window) -> SharedString {
        if let Some(font) = term_ui::resolve_ui_font_override(window) {
            return font;
        }
        static UI_FONT: std::sync::OnceLock<SharedString> = std::sync::OnceLock::new();
        UI_FONT
            .get_or_init(|| {
                let names = window.text_system().all_font_names();
                #[cfg(target_os = "windows")]
                let preferred = [
                    "Microsoft YaHei",
                    "微软雅黑",
                    "DejaVu Sans Mono",
                    "Noto Sans CJK SC",
                    "sans-serif",
                ];
                #[cfg(not(target_os = "windows"))]
                let preferred = [
                    "DejaVu Sans Mono",
                    "Noto Sans Mono",
                    "Noto Sans CJK SC",
                    "Noto Sans",
                    "sans-serif",
                ];
                for wanted in preferred {
                    if let Some(found) = names.iter().find(|name| name.eq_ignore_ascii_case(wanted))
                    {
                        return SharedString::from(found.clone());
                    }
                }
                SharedString::from("sans-serif")
            })
            .clone()
    }

    pub(in crate::shell) fn active_accent(&self) -> ColorRgba {
        self.theme
            .ui
            .session_tab_top_accent
            .unwrap_or(self.theme.ui.primary_button_bg)
    }
}

// The upstream app ships these reserved presets in the original theme folders.
// They are represented by Default; other files, including similarly named files
// outside these folders, remain available to users.
pub(in crate::shell) fn is_builtin_terminal_theme_path(path: &std::path::Path) -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    [
        ("black", "MetroTerm Dark.itermcolors"),
        ("white", "MetroTerm Light.itermcolors"),
    ]
    .iter()
    .any(|(folder, name)| {
        path.parent() == Some(home.join(".metroterm/themes").join(folder).as_path())
            && path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
    })
}
