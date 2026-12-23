//! GPUI rendering for the Monitor panel entity.
use crate::{MonitorProcessTarget, Panel};
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    ScrollEvent, StatefulInteractiveElement, Styled, canvas, div, px, relative,
};
use term_i18n::{i18n, i18n_args};
use term_theme::UiTokens;
use term_ui::{
    IconName, create_icon_button, create_select_indicator, create_select_trigger,
    create_select_value, to_hsla,
};

fn monitor_stat_text(ui: &UiTokens, text: String) -> gpui::Div {
    div()
        .text_size(term_ui::ui_text_size(11.5))
        .text_color(to_hsla(ui.muted))
        .child(text)
}

/// Render-time focus facts for caret and selection painting. Captured at the
/// top of `Render::render` so drawing never trusts stale search-focus flags.
#[derive(Clone, Copy, Debug, Default)]
pub struct PanelFocus {
    /// The panel's focus handle currently holds window focus.
    pub focused: bool,
    /// The window is OS-active.
    pub window_active: bool,
}

impl PanelFocus {
    #[must_use]
    pub fn new(handle: &gpui::FocusHandle, window: &gpui::Window) -> Self {
        Self {
            focused: handle.is_focused(window),
            window_active: window.is_window_active(),
        }
    }
}

impl Panel {
    pub fn render_monitor_tab(
        &self,
        panel_focus: PanelFocus,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.host.theme(&*cx);
        let ui = &theme.ui;
        let source = self.host.source(&*cx);
        let remote = source.remote;
        let same_source = self.state.remote.tab_id.as_deref() == source.tab_id.as_deref()
            && self.state.remote.workspace == source.workspace;
        let ready = remote
            && self.current_remote_monitor(&source)
            && !self.state.remote.sampler.latest.hostname.is_empty()
            && self.state.remote.error.is_none();
        if (!remote && !source.local_allowed) || (remote && !ready) {
            let message = if remote {
                self.state
                    .remote
                    .error
                    .as_ref()
                    .filter(|_| same_source)
                    .cloned()
                    .unwrap_or_else(|| i18n("Waiting for SSH monitor sample…").to_string())
            } else {
                i18n("Monitoring is unavailable for this session or platform.").to_string()
            };
            return div()
                .flex_1()
                .w_full()
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .text_size(term_ui::ui_text_size(12.0))
                .text_color(to_hsla(ui.muted))
                .child(message)
                .when(remote && self.state.sampler.paused, |el| {
                    el.child(
                        create_icon_button(
                            "mon-resume-empty",
                            IconName::Play,
                            14.0,
                            24.0,
                            24.0,
                            to_hsla(ui.mon_cpu),
                            to_hsla(ui.hover),
                            i18n("Resume sampling"),
                            ui,
                        )
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.state.sampler.paused = false;
                            panel.poll(cx);
                            cx.notify();
                        })),
                    )
                });
        }
        let (snap, history) = if remote {
            (
                &self.state.remote.sampler.latest,
                &self.state.remote.sampler.history,
            )
        } else {
            (&self.state.sampler.latest, &self.state.sampler.history)
        };
        let rate = |v: f64| format!("{}/s", Self::monitor_format_bytes(v));
        let stat_text = |s: String| monitor_stat_text(ui, s);
        let section = || {
            div()
                .w_full()
                .flex_shrink_0()
                .py(px(7.0))
                .border_b_1()
                .border_color(to_hsla(ui.line_soft))
                .flex()
                .flex_col()
                .gap(px(4.0))
        };
        let title_row = |name: &'static str, extra: String, value: String| {
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .text_size(term_ui::ui_text_size(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .min_w_0()
                        .child(div().text_color(to_hsla(ui.ink)).child(name))
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(to_hsla(ui.muted))
                                .child(extra),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(to_hsla(ui.ink))
                        .child(value),
                )
        };
        let interval_open = self.host.interval_popover_open(&*cx);
        let bounds_probe = self.state.interval_bounds.clone();
        let cpu_history = history.cpu.iter().copied().collect();
        let mem_history = history.mem.iter().copied().collect();
        let rx_history = history.rx_kbps.iter().copied().collect();
        let tx_history = history.tx_kbps.iter().copied().collect();
        let disk_read = history.disk_read_kbps.iter().copied().collect();
        let disk_write = history.disk_write_kbps.iter().copied().collect();
        div()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(32.0))
                    .px(px(6.0))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(to_hsla(ui.line_soft))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(term_ui::ui_text_size(12.0))
                            .text_color(to_hsla(ui.ink))
                            .child(i18n_args(
                                if remote {
                                    "SSH · {host}"
                                } else {
                                    "Local · {host}"
                                },
                                &[("host", &snap.hostname)],
                            )),
                    )
                    .child(
                        create_select_trigger("monitor-interval-select", ui, interval_open)
                            .relative()
                            .w(px(70.0))
                            .h(px(24.0))
                            .child(
                                canvas(
                                    move |bounds, _, _| bounds_probe.set(Some(bounds)),
                                    |_, (), _, _| {},
                                )
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.host.toggle_interval_popup(window, &mut *cx);
                                cx.notify();
                            }))
                            .child(create_select_value(i18n_args(
                                "{seconds} s",
                                &[("seconds", &self.state.interval_secs.to_string())],
                            )))
                            .child(create_select_indicator(
                                if interval_open {
                                    IconName::ChevronUp
                                } else {
                                    IconName::ChevronDown
                                },
                                12.0,
                                to_hsla(ui.muted),
                            )),
                    )
                    .child(
                        create_icon_button(
                            "mon-pause-btn",
                            if self.state.sampler.paused {
                                IconName::Play
                            } else {
                                IconName::Pause
                            },
                            14.0,
                            24.0,
                            24.0,
                            if self.state.sampler.paused {
                                to_hsla(ui.mon_cpu)
                            } else {
                                to_hsla(ui.ink)
                            },
                            to_hsla(ui.hover),
                            i18n(if self.state.sampler.paused {
                                "Resume sampling"
                            } else {
                                "Pause sampling"
                            }),
                            ui,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.sampler.paused = !this.state.sampler.paused;
                            if !this.state.sampler.paused {
                                this.sample(cx);
                            }
                            this.poll_remote_monitor(cx);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("monitor-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(&self.scroll_handle)
                            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
                            .px(px(6.0))
                            .flex()
                            .flex_col()
                            .child(
                                section()
                                    .gap(px(2.0))
                                    .child(stat_text(if snap.load_avg_available {
                                        format!(
                                            "{}  {} {}  {} {:.2} {:.2} {:.2}",
                                            snap.kernel,
                                            i18n("Uptime"),
                                            crate::domain::format_uptime(snap.uptime_secs),
                                            i18n("Load"),
                                            snap.load_avg[0],
                                            snap.load_avg[1],
                                            snap.load_avg[2]
                                        )
                                    } else {
                                        format!(
                                            "{}  {} {}",
                                            snap.kernel,
                                            i18n("Uptime"),
                                            crate::domain::format_uptime(snap.uptime_secs)
                                        )
                                    }))
                                    .child(stat_text(i18n_args(
                                        "{count} processes",
                                        &[("count", &snap.process_count.to_string())],
                                    ))),
                            )
                            .child(
                                section()
                                    .child(title_row(
                                        if snap.cpu_estimated {
                                            i18n("CPU (estimated)")
                                        } else {
                                            "CPU"
                                        },
                                        i18n_args(
                                            "{count} cores",
                                            &[(
                                                "count",
                                                &snap
                                                    .cpu_core_count
                                                    .max(snap.per_core_percent.len())
                                                    .to_string(),
                                            )],
                                        ),
                                        format!("{:.1}%", snap.cpu_percent),
                                    ))
                                    .child(term_ui::create_meter(snap.cpu_percent, ui.mon_cpu, ui))
                                    .child(Self::monitor_graph(
                                        cpu_history,
                                        vec![],
                                        ui.mon_cpu,
                                        ui.mon_cpu,
                                        ui.terminal,
                                        Some(100.0),
                                    ))
                                    .when(!snap.per_core_percent.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .w_full()
                                                .h(px(24.0))
                                                .flex()
                                                .items_end()
                                                .gap(px(2.0))
                                                .children(
                                                    snap.per_core_percent.iter().take(32).map(
                                                        |pct| {
                                                            div()
                                                                .flex_1()
                                                                .min_w(px(2.0))
                                                                .h_full()
                                                                .bg(to_hsla(ui.mon_track))
                                                                .flex()
                                                                .items_end()
                                                                .child(
                                                                    div()
                                                                        .w_full()
                                                                        .h(relative(
                                                                            (pct / 100.0)
                                                                                .clamp(0.0, 1.0),
                                                                        ))
                                                                        .bg(to_hsla(ui.mon_cpu)),
                                                                )
                                                        },
                                                    ),
                                                ),
                                        )
                                    }),
                            )
                            .child(
                                section()
                                    .child(title_row(
                                        i18n("Memory"),
                                        format!(
                                            "{} / {}",
                                            Self::monitor_format_bytes(snap.mem_used_bytes as f64),
                                            Self::monitor_format_bytes(snap.mem_total_bytes as f64)
                                        ),
                                        format!("{:.1}%", snap.mem_percent()),
                                    ))
                                    .child(term_ui::create_meter(
                                        snap.mem_percent(),
                                        ui.mon_mem,
                                        ui,
                                    ))
                                    .child(Self::monitor_graph(
                                        mem_history,
                                        vec![],
                                        ui.mon_mem,
                                        ui.mon_mem,
                                        ui.terminal,
                                        Some(100.0),
                                    )),
                            )
                            .child(
                                section()
                                    .child(title_row(
                                        i18n("Swap"),
                                        if snap.swap_available {
                                            format!(
                                                "{} / {}",
                                                Self::monitor_format_bytes(
                                                    snap.swap_used_bytes as f64
                                                ),
                                                Self::monitor_format_bytes(
                                                    snap.swap_total_bytes as f64
                                                )
                                            )
                                        } else {
                                            String::new()
                                        },
                                        if snap.swap_available {
                                            format!("{:.1}%", snap.swap_percent())
                                        } else {
                                            i18n("Unavailable").to_owned()
                                        },
                                    ))
                                    .when(snap.swap_available, |el| {
                                        el.child(term_ui::create_meter(
                                            snap.swap_percent(),
                                            ui.mon_mem,
                                            ui,
                                        ))
                                    }),
                            )
                            .child(
                                section()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(8.0))
                                            .text_size(term_ui::ui_text_size(12.0))
                                            .child(
                                                div()
                                                    .text_color(to_hsla(ui.ink))
                                                    .child(i18n("Network")),
                                            )
                                            .child(div().text_color(to_hsla(ui.mon_rx)).child(
                                                format!("↓ {}", rate(snap.rx_bytes_per_sec)),
                                            ))
                                            .child(div().text_color(to_hsla(ui.mon_tx)).child(
                                                format!("↑ {}", rate(snap.tx_bytes_per_sec)),
                                            )),
                                    )
                                    .child(Self::monitor_graph(
                                        rx_history,
                                        tx_history,
                                        ui.mon_rx,
                                        ui.mon_tx,
                                        ui.terminal,
                                        None,
                                    )),
                            )
                            .child(
                                section()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(8.0))
                                            .text_size(term_ui::ui_text_size(12.0))
                                            .child(
                                                div()
                                                    .text_color(to_hsla(ui.ink))
                                                    .child(i18n("Disk I/O")),
                                            )
                                            .when(snap.disk_io_available, |el| {
                                                el.child(
                                                    div().text_color(to_hsla(ui.mon_rx)).child(
                                                        format!(
                                                            "R {}",
                                                            rate(snap.disk_read_bytes_per_sec)
                                                        ),
                                                    ),
                                                )
                                                .child(div().text_color(to_hsla(ui.mon_tx)).child(
                                                    format!(
                                                        "W {}",
                                                        rate(snap.disk_write_bytes_per_sec)
                                                    ),
                                                ))
                                            })
                                            .when(!snap.disk_io_available, |el| {
                                                el.child(
                                                    div()
                                                        .text_color(to_hsla(ui.muted))
                                                        .child(i18n("Unavailable")),
                                                )
                                            }),
                                    )
                                    .when(snap.disk_io_available, |el| {
                                        el.child(Self::monitor_graph(
                                            disk_read,
                                            disk_write,
                                            ui.mon_rx,
                                            ui.mon_tx,
                                            ui.terminal,
                                            None,
                                        ))
                                    }),
                            )
                            .child(
                                section()
                                    .child(title_row(i18n("Disks"), String::new(), String::new()))
                                    .children(snap.disks.iter().map(|disk| {
                                        let pct = if disk.total_bytes == 0 {
                                            0.0
                                        } else {
                                            100.0 * disk.used_bytes as f32 / disk.total_bytes as f32
                                        };
                                        div()
                                            .w_full()
                                            .h(px(22.0))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .text_size(term_ui::ui_text_size(11.0))
                                            .child(
                                                div()
                                                    .w(relative(0.26))
                                                    .min_w(px(35.0))
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_color(to_hsla(ui.ink))
                                                    .child(disk.mount.clone()),
                                            )
                                            .child(div().flex_1().min_w(px(18.0)).child(
                                                term_ui::create_meter(
                                                    pct,
                                                    if pct >= 90.0 {
                                                        ui.mon_hot
                                                    } else {
                                                        ui.mon_cpu
                                                    },
                                                    ui,
                                                ),
                                            ))
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_color(to_hsla(ui.muted))
                                                    .child(format!(
                                                        "{} / {}",
                                                        Self::monitor_format_bytes(
                                                            disk.used_bytes as f64
                                                        ),
                                                        Self::monitor_format_bytes(
                                                            disk.total_bytes as f64
                                                        )
                                                    )),
                                            )
                                    })),
                            )
                            .child(self.render_monitor_processes(
                                ui,
                                snap,
                                remote,
                                panel_focus,
                                cx,
                            )),
                    )
                    .child(self.render_scrollbar(ui, cx)),
            )
    }

    /// Column specs shared by the process table header and rows. Column widths
    /// are fixed (`PROCESS_COLUMN_WIDTHS`); Name takes the remaining width.
    fn monitor_process_columns(sort_memory: bool) -> [term_ui::MetroTableColumn; 5] {
        let widths = crate::domain::PROCESS_COLUMN_WIDTHS;
        let cpu = term_ui::MetroTableColumn::fixed("CPU", widths[2])
            .right_aligned()
            .sortable();
        let mem = term_ui::MetroTableColumn::fixed(i18n("Memory"), widths[3])
            .right_aligned()
            .sortable();
        [
            term_ui::MetroTableColumn::fixed("PID", widths[0]),
            term_ui::MetroTableColumn::flex(i18n("Name"), 40.0),
            term_ui::MetroTableColumn::fixed(i18n("User"), widths[1]),
            if sort_memory { cpu } else { cpu.sorted(false) },
            if sort_memory { mem.sorted(false) } else { mem },
        ]
    }

    /// Column header for the process table.
    pub(crate) fn monitor_process_header(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let sort_memory = self.state.sort_memory;
        let columns = Self::monitor_process_columns(sort_memory);
        term_ui::create_table_header("monitor-process-header", ui)
            .h(px(24.0))
            .px(px(6.0))
            .gap(px(4.0))
            .text_size(term_ui::ui_text_size(11.0))
            .text_color(to_hsla(ui.muted))
            .children(columns.into_iter().enumerate().map(|(i, column)| {
                let sortable = column.sortable;
                term_ui::create_table_header_cell(
                    ("monitor-col", i),
                    &column,
                    ui,
                    term_ui::ui_text_size(11.0),
                    true,
                    2.0,
                )
                .when(sortable, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.state.sort_memory = i == 4;
                        cx.notify();
                    }))
                })
            }))
    }

    /// Process block: title row, optional search, fixed header, scrolling rows.
    pub(crate) fn render_monitor_processes(
        &self,
        ui: &UiTokens,
        snap: &crate::domain::MonitorSnapshot,
        remote: bool,
        panel_focus: PanelFocus,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let query = self.state.query.trim().to_lowercase();
        let mut processes = crate::domain::matching_processes(snap, &query, self.state.sort_memory);
        let matched_count = processes.len();
        processes.truncate(20);
        let visible_count = processes.len();
        let stat_text = |s: String| monitor_stat_text(ui, s);
        div()
            .flex_shrink_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(6.0))
                    .py(px(6.0))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .when(!snap.process_actions_available, |el| {
                        el.child(stat_text(
                            i18n("Safe process actions are unavailable on this host.").to_owned(),
                        ))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(term_ui::ui_text_size(12.0))
                            .child(div().text_color(to_hsla(ui.ink)).child(i18n("Processes")))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(stat_text(if query.is_empty() {
                                        format!("{visible_count} / {}", snap.process_count)
                                    } else {
                                        i18n_args(
                                            "{visible_count} / {matched_count} matches",
                                            &[
                                                ("visible_count", &visible_count.to_string()),
                                                ("matched_count", &matched_count.to_string()),
                                            ],
                                        )
                                    }))
                                    .child(
                                        create_icon_button(
                                            "monitor-search-toggle",
                                            IconName::Search,
                                            14.0,
                                            22.0,
                                            22.0,
                                            to_hsla(ui.muted),
                                            to_hsla(ui.hover),
                                            i18n("Filter processes"),
                                            ui,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.state.search_open = !this.state.search_open;
                                                if this.state.search_open {
                                                    this.activate_search(cx);
                                                    window.focus(&this.focus_handle, cx);
                                                } else {
                                                    this.state.query.clear();
                                                    this.search_focused = false;
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .when(self.state.search_open, |el| {
                        el.child(self.render_search_field(ui, panel_focus, cx))
                    }),
            )
            .child(self.monitor_process_header(ui, cx))
            .child(
                // Rows live in the panel's single vertical scroller so they
                // scroll with the stats above them instead of a nested one.
                div()
                    .flex_shrink_0()
                    .w_full()
                    // The horizontal inset lives on each row (not this wrapper)
                    // so a selected/hovered row's background spans the full row
                    // width while its cells still line up with the header.
                    .flex()
                    .flex_col()
                    .when(processes.is_empty(), |el| {
                        el.child(
                            div()
                                .py(px(14.0))
                                .w_full()
                                .flex_shrink_0()
                                .text_center()
                                .text_size(term_ui::ui_text_size(12.0))
                                .text_color(to_hsla(ui.muted))
                                .child(i18n(if query.is_empty() {
                                    "No readable processes"
                                } else {
                                    "No matching processes"
                                })),
                        )
                    })
                    .children(processes.into_iter().map(|p| {
                        let pid = p.pid;
                        let identity = (pid, p.start_ticks);
                        let selected = self.state.selected_process == Some(identity);
                        let source = self.host.source(&*cx);
                        let target = MonitorProcessTarget {
                            tab_id: source.tab_id.clone().unwrap_or_default(),
                            workspace: source.workspace,
                            remote_lease: if remote {
                                self.state.remote.lease.clone()
                            } else {
                                None
                            },
                            safe_actions: snap.process_actions_available,
                            pid,
                            start_ticks: p.start_ticks,
                            name: p.name.clone(),
                        };
                        term_ui::create_table_row(("proc-row", pid as usize), 23.0, 4.0)
                            .w_full()
                            // Keep cells aligned with the header's 6px inset
                            // while the row background spans the full width.
                            .px(px(6.0))
                            .text_size(term_ui::ui_text_size(11.0))
                            .bg(if selected {
                                to_hsla(ui.active)
                            } else {
                                gpui::transparent_black()
                            })
                            .hover(|s| s.bg(to_hsla(if selected { ui.active } else { ui.hover })))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.selected_process = Some(identity);
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    this.state.selected_process = Some(identity);
                                    this.state.process_target = Some(target.clone());
                                    this.state.process_pos =
                                        (ev.position.x / px(1.0), ev.position.y / px(1.0));
                                    this.host.open_process_popup(window, &mut *cx);
                                    window.focus(&this.focus_handle, cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            )
                            .child(
                                term_ui::create_table_cell(
                                    &Self::monitor_process_columns(false)[0],
                                    term_ui::ui_text_size(11.0),
                                )
                                .text_color(to_hsla(ui.muted))
                                .child(pid.to_string()),
                            )
                            .child(
                                term_ui::create_table_cell(
                                    &Self::monitor_process_columns(false)[1],
                                    term_ui::ui_text_size(11.0),
                                )
                                .text_color(to_hsla(ui.ink))
                                .child(p.name.clone()),
                            )
                            .child(
                                term_ui::create_table_cell(
                                    &Self::monitor_process_columns(false)[2],
                                    term_ui::ui_text_size(11.0),
                                )
                                .text_color(to_hsla(ui.muted))
                                .child(p.user.clone()),
                            )
                            .child(
                                term_ui::create_table_cell(
                                    &Self::monitor_process_columns(false)[3],
                                    term_ui::ui_text_size(11.0),
                                )
                                .text_color(to_hsla(if p.cpu_percent >= 50.0 {
                                    ui.mon_hot
                                } else {
                                    ui.ink
                                }))
                                .child(format!("{:.1}", p.cpu_percent)),
                            )
                            .child(
                                term_ui::create_table_cell(
                                    &Self::monitor_process_columns(false)[4],
                                    term_ui::ui_text_size(11.0),
                                )
                                .text_color(to_hsla(ui.ink))
                                .child(Self::monitor_format_bytes(p.rss_bytes as f64)),
                            )
                    })),
            )
            .into_any_element()
    }
}
