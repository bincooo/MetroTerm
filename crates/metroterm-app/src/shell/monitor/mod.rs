use super::*;

/// Fixed slot after each column label so a sort chevron appearing or
/// disappearing never shifts the title.
pub(in crate::shell) const MONITOR_SORT_SLOT_PX: f32 = 14.0;

/// Small muted caption used by the monitor stat and process title rows.
fn monitor_stat_text(ui: &UiTokens, text: String) -> gpui::Div {
    div()
        .text_size(metroterm_ui::ui_text_size(11.5))
        .text_color(to_hsla(ui.muted))
        .child(text)
}

pub(in crate::shell) mod remote;

impl Workbench {
    pub(in crate::shell) fn sample_monitor(&mut self) {
        if !self.local_monitor_allowed()
            || self.monitor.paused
            || !self.is_dock_view_visible(DockPanelView::Monitor)
        {
            return;
        }
        self.monitor.sample_now();
        self.monitor_next_at =
            Some(Instant::now() + Duration::from_secs(self.monitor_interval_secs));
        if self.monitor_selected_process.is_some_and(|(pid, start)| {
            !self
                .monitor
                .latest
                .top_processes
                .iter()
                .any(|p| p.pid == pid && p.start_ticks == start)
        }) {
            self.monitor_selected_process = None;
        }
    }

    pub(in crate::shell) fn monitor_process_action(
        &mut self,
        action: MonitorProcessAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.monitor_process_target.clone() else {
            return;
        };
        self.close_popovers();
        if !self.monitor_target_is_current(&target) {
            self.status_message =
                tr("Process action cancelled because the active session changed.").to_owned();
            self.monitor_process_target = None;
            cx.notify();
            return;
        }
        if !action.permitted(Some(&target)) {
            self.status_message =
                tr("Safe process actions are unavailable on this host.").to_owned();
            self.monitor_process_target = None;
            cx.notify();
            return;
        }
        match action {
            MonitorProcessAction::Terminate | MonitorProcessAction::Kill => {
                let signal = if matches!(action, MonitorProcessAction::Kill) {
                    ProcessSignal::Kill
                } else {
                    ProcessSignal::Terminate
                };
                self.pending_monitor_signal = Some((target, signal));
                self.ask_window_dialog(WindowDialog::SignalProcess, window, cx);
            }
            _ => {
                if matches!(action, MonitorProcessAction::CopyCommand)
                    && target.remote_lease.is_some()
                {
                    self.request_remote_process_action(
                        target,
                        metroterm_session::monitor::RemoteProcessAction::CopyCommand,
                        cx,
                    );
                    self.monitor_process_target = None;
                    cx.notify();
                    return;
                }
                let value = match action {
                    MonitorProcessAction::CopyPid => Ok(target.pid.to_string()),
                    MonitorProcessAction::CopyName => Ok(target.name),
                    MonitorProcessAction::CopyCommand => {
                        process_command_line(target.pid, target.start_ticks)
                    }
                    _ => unreachable!(),
                };
                match value {
                    Ok(text) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        self.status_message = "已复制进程信息".into();
                    }
                    Err(err) => self.status_message = format!("复制失败: {err}"),
                }
            }
        }
        self.monitor_process_target = None;
        cx.notify();
    }
}

impl Workbench {
    pub(in crate::shell) fn local_monitor_allowed(&self) -> bool {
        cfg!(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "windows"
        )) && self
            .tabs
            .get(self.active_tab_idx)
            .is_some_and(|tab| tab.profile.transport.permits_local_filer())
    }

    pub(in crate::shell) fn monitor_target_is_current(
        &self,
        target: &MonitorProcessTarget,
    ) -> bool {
        let correct_tab = self.current_window == target.workspace
            && self
                .tabs
                .get(self.active_tab_idx)
                .is_some_and(|tab| tab.id == target.tab_id);
        correct_tab
            && match &target.remote_lease {
                Some(lease) => lease.is_current() && self.current_remote_monitor(),
                None => self.local_monitor_allowed(),
            }
    }
}

impl Workbench {
    pub(in crate::shell) fn monitor_format_bytes(value: f64) -> String {
        if value >= 1_073_741_824.0 {
            format!("{:.1} GB", value / 1_073_741_824.0)
        } else if value >= 1_048_576.0 {
            format!("{:.1} MB", value / 1_048_576.0)
        } else if value >= 1024.0 {
            format!("{:.1} KB", value / 1024.0)
        } else {
            format!("{value:.0} B")
        }
    }

    pub(in crate::shell) fn monitor_graph(
        first: Vec<f32>,
        second: Vec<f32>,
        first_color: ColorRgba,
        second_color: ColorRgba,
        bg: ColorRgba,
        fixed_scale: Option<f32>,
    ) -> impl IntoElement {
        let max = fixed_scale
            .unwrap_or_else(|| first.iter().chain(&second).copied().fold(1.0f32, f32::max))
            .max(1.0);
        div()
            .w_full()
            .h(px(42.0))
            .flex_shrink_0()
            .bg(to_hsla(bg))
            .child(
                canvas(
                    move |_, _, _| (first, second),
                    move |bounds: Bounds<Pixels>,
                          (first, second): (Vec<f32>, Vec<f32>),
                          window: &mut Window,
                          _| {
                        for (samples, color) in [(first, first_color), (second, second_color)] {
                            if samples.len() < 2 {
                                continue;
                            }
                            let step = bounds.size.width / 59.0;
                            let first_x = bounds.size.width - step * ((samples.len() - 1) as f32);
                            let mut path = gpui::PathBuilder::stroke(px(1.2));
                            for (i, sample) in samples.iter().enumerate() {
                                let x = bounds.origin.x + first_x + step * i as f32;
                                let y = bounds.origin.y + bounds.size.height
                                    - px(1.0)
                                    - (bounds.size.height - px(2.0))
                                        * (sample / max).clamp(0.0, 1.0);
                                if i == 0 {
                                    path.move_to(point(x, y));
                                } else {
                                    path.line_to(point(x, y));
                                }
                            }
                            if let Ok(path) = path.build() {
                                window.paint_path(path, to_hsla(color));
                            }
                        }
                    },
                )
                .size_full(),
            )
    }

    pub(in crate::shell) fn render_monitor_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.theme.ui;
        let remote = self
            .tabs
            .get(self.active_tab_idx)
            .is_some_and(|tab| tab.profile.transport == TransportKind::Ssh);
        let same_source = self
            .tabs
            .get(self.active_tab_idx)
            .is_some_and(|tab| self.remote_monitor.tab_id.as_deref() == Some(tab.id.as_str()))
            && self.current_window == self.remote_monitor.workspace;
        let ready = remote
            && self.current_remote_monitor()
            && !self.remote_monitor.sampler.latest.hostname.is_empty()
            && self.remote_monitor.error.is_none();
        if (!remote && !self.local_monitor_allowed()) || (remote && !ready) {
            let message = if remote {
                self.remote_monitor
                    .error
                    .as_ref()
                    .filter(|_| same_source)
                    .cloned()
                    .unwrap_or_else(|| tr("Waiting for SSH monitor sample…").to_owned())
            } else {
                tr("Monitoring is unavailable for this session or platform.").to_owned()
            };
            return div()
                .flex_1()
                .w_full()
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .text_size(metroterm_ui::ui_text_size(12.0))
                .text_color(to_hsla(ui.muted))
                .child(message)
                .when(remote && self.monitor.paused, |el| {
                    el.child(
                        create_icon_button(
                            "mon-resume-empty",
                            IconName::Play,
                            14.0,
                            24.0,
                            24.0,
                            to_hsla(ui.mon_cpu),
                            to_hsla(ui.hover),
                            tr("Resume sampling"),
                            ui,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.monitor.paused = false;
                            this.poll_remote_monitor(cx);
                            cx.notify();
                        })),
                    )
                });
        }
        let (snap, history) = if remote {
            (
                &self.remote_monitor.sampler.latest,
                &self.remote_monitor.sampler.history,
            )
        } else {
            (&self.monitor.latest, &self.monitor.history)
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
                .text_size(metroterm_ui::ui_text_size(12.0))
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
        let interval_open = self.active_popover == Some(FloatingPopover::MonitorInterval);
        let bounds_probe = self.monitor_interval_bounds.clone();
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
                            .text_size(metroterm_ui::ui_text_size(12.0))
                            .text_color(to_hsla(ui.ink))
                            .child(if self.language == Language::English {
                                format!(
                                    "{} · {}",
                                    if remote { "SSH" } else { "Local" },
                                    snap.hostname
                                )
                            } else {
                                format!(
                                    "{} · {}",
                                    if remote { "SSH" } else { "本机" },
                                    snap.hostname
                                )
                            }),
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
                                this.toggle_popover(FloatingPopover::MonitorInterval);
                                this.show_workbench_popup(
                                    FloatingPopover::MonitorInterval,
                                    window,
                                    cx,
                                );
                                cx.notify();
                            }))
                            .child(create_select_value(if self.language == Language::English {
                                format!("{} s", self.monitor_interval_secs)
                            } else {
                                format!("{} 秒", self.monitor_interval_secs)
                            }))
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
                            if self.monitor.paused {
                                IconName::Play
                            } else {
                                IconName::Pause
                            },
                            14.0,
                            24.0,
                            24.0,
                            if self.monitor.paused {
                                to_hsla(ui.mon_cpu)
                            } else {
                                to_hsla(ui.ink)
                            },
                            to_hsla(ui.hover),
                            tr(if self.monitor.paused {
                                "Resume sampling"
                            } else {
                                "Pause sampling"
                            }),
                            ui,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.monitor.paused = !this.monitor.paused;
                            if !this.monitor.paused {
                                this.sample_monitor();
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
                            .track_scroll(&self.scroll_monitor)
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
                                            tr("Uptime"),
                                            metroterm_monitor::format_uptime(snap.uptime_secs),
                                            tr("Load"),
                                            snap.load_avg[0],
                                            snap.load_avg[1],
                                            snap.load_avg[2]
                                        )
                                    } else {
                                        format!(
                                            "{}  {} {}",
                                            snap.kernel,
                                            tr("Uptime"),
                                            metroterm_monitor::format_uptime(snap.uptime_secs)
                                        )
                                    }))
                                    .child(stat_text(if self.language == Language::English {
                                        format!("{} processes", snap.process_count)
                                    } else {
                                        format!("{} 个进程", snap.process_count)
                                    })),
                            )
                            .child(
                                section()
                                    .child(title_row(
                                        if snap.cpu_estimated {
                                            tr("CPU (estimated)")
                                        } else {
                                            "CPU"
                                        },
                                        if self.language == Language::English {
                                            format!(
                                                "{} cores",
                                                snap.cpu_core_count
                                                    .max(snap.per_core_percent.len())
                                            )
                                        } else {
                                            format!(
                                                "{} 核",
                                                snap.cpu_core_count
                                                    .max(snap.per_core_percent.len())
                                            )
                                        },
                                        format!("{:.1}%", snap.cpu_percent),
                                    ))
                                    .child(metroterm_ui::create_meter(
                                        snap.cpu_percent,
                                        ui.mon_cpu,
                                        ui,
                                    ))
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
                                        tr("Memory"),
                                        format!(
                                            "{} / {}",
                                            Self::monitor_format_bytes(snap.mem_used_bytes as f64),
                                            Self::monitor_format_bytes(snap.mem_total_bytes as f64)
                                        ),
                                        format!("{:.1}%", snap.mem_percent()),
                                    ))
                                    .child(metroterm_ui::create_meter(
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
                                        tr("Swap"),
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
                                            tr("Unavailable").to_owned()
                                        },
                                    ))
                                    .when(snap.swap_available, |el| {
                                        el.child(metroterm_ui::create_meter(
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
                                            .text_size(metroterm_ui::ui_text_size(12.0))
                                            .child(
                                                div()
                                                    .text_color(to_hsla(ui.ink))
                                                    .child(tr("Network")),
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
                                            .text_size(metroterm_ui::ui_text_size(12.0))
                                            .child(
                                                div()
                                                    .text_color(to_hsla(ui.ink))
                                                    .child(tr("Disk I/O")),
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
                                                        .child(tr("Unavailable")),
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
                                    .child(title_row(tr("Disks"), String::new(), String::new()))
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
                                            .text_size(metroterm_ui::ui_text_size(11.0))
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
                                                metroterm_ui::create_meter(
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
                            .child(self.render_monitor_processes(ui, snap, remote, cx)),
                    )
                    .child(self.render_metro_v_scrollbar(ScrollbarId::Monitor, 0.0, 0.0, cx)),
            )
    }

    /// Column header for the process table. Column widths are fixed
    /// (`PROCESS_COLUMN_WIDTHS`); the Name column takes the remaining width.
    pub(in crate::shell) fn monitor_process_header(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let sort_memory = self.monitor_sort_memory;
        let header_cell = |col_idx: usize, label: String, right_align: bool, sortable: bool| {
            let width = metroterm_monitor::PROCESS_COLUMN_WIDTHS[col_idx];
            let sorted = match col_idx {
                2 => sortable && !sort_memory,
                3 => sortable && sort_memory,
                _ => false,
            };
            let make_slot = || {
                div()
                    .flex_shrink_0()
                    .w(px(MONITOR_SORT_SLOT_PX))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(sorted, |el| {
                        el.child(create_icon(
                            IconName::ChevronDown,
                            12.0,
                            to_hsla(ui.filer_head_ink).opacity(0.68),
                        ))
                    })
            };
            let label_el = div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(if sorted {
                    to_hsla(ui.ink)
                } else {
                    to_hsla(ui.filer_head_ink)
                })
                .child(label);
            let cell = div()
                .id(("monitor-col", col_idx))
                .relative()
                .w(px(width))
                .h_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(2.0))
                .when(right_align, |el| el.justify_end())
                .when(!right_align, |el| el.justify_between())
                .when(sortable, |el| {
                    el.cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.monitor_sort_memory = col_idx == 3;
                            cx.notify();
                        }))
                });
            // `Div` is not `Clone`, so each branch builds its own slot and takes
            // the label by move. Name takes whatever is left, so the fixed
            // columns end here.
            if right_align {
                cell.child(make_slot()).child(label_el)
            } else {
                cell.child(label_el).child(make_slot())
            }
        };
        div()
            .h(px(24.0))
            .w_full()
            .flex_shrink_0()
            .px(px(6.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .border_b_1()
            .border_color(to_hsla(ui.line_soft))
            .text_size(metroterm_ui::ui_text_size(11.0))
            .text_color(to_hsla(ui.muted))
            .child(header_cell(0, "PID".to_owned(), false, false))
            .child(
                div()
                    .flex_1()
                    .min_w(px(40.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(tr("Name")),
            )
            .child(header_cell(1, tr("User").to_owned(), false, false))
            .child(header_cell(2, "CPU".to_owned(), true, true))
            .child(header_cell(3, tr("Memory").to_owned(), true, true))
    }

    /// Process block: title row, optional search, fixed header, scrolling rows.
    pub(in crate::shell) fn render_monitor_processes(
        &self,
        ui: &UiTokens,
        snap: &metroterm_monitor::MonitorSnapshot,
        remote: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let query = self.monitor_query.trim().to_lowercase();
        let mut processes =
            metroterm_monitor::matching_processes(snap, &query, self.monitor_sort_memory);
        let matched_count = processes.len();
        processes.truncate(20);
        let visible_count = processes.len();
        let search_active = self.active_input == ActiveTextInput::MonitorSearch;
        let stat_text = |s: String| monitor_stat_text(ui, s);
        let widths = metroterm_monitor::PROCESS_COLUMN_WIDTHS;
        div()
            .flex_shrink_0()
            .w_full()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(to_hsla(ui.line_soft))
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
                            tr("Safe process actions are unavailable on this host.").to_owned(),
                        ))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(metroterm_ui::ui_text_size(12.0))
                            .child(div().text_color(to_hsla(ui.ink)).child(tr("Processes")))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(stat_text(if query.is_empty() {
                                        format!("{visible_count} / {}", snap.process_count)
                                    } else if self.language == Language::English {
                                        format!("{visible_count} / {matched_count} matched")
                                    } else {
                                        format!("{visible_count} / {matched_count} 匹配")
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
                                            tr("Filter processes"),
                                            ui,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.monitor_search_open =
                                                    !this.monitor_search_open;
                                                if this.monitor_search_open {
                                                    this.active_input =
                                                        ActiveTextInput::MonitorSearch;
                                                    this.edit_field = ActiveTextInput::None;
                                                    window.focus(&this.focus_handle, cx);
                                                } else {
                                                    this.monitor_query.clear();
                                                    this.active_input = ActiveTextInput::None;
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .when(self.monitor_search_open, |el| {
                        el.child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .py(px(3.0))
                                .child(
                                    create_form_field(
                                        div()
                                            .id("monitor-search")
                                            .relative()
                                            .flex_1()
                                            .min_w_0()
                                            .h(px(28.0))
                                            .px(px(METRO_INPUT_INSET)),
                                        ui,
                                        search_active,
                                    )
                                    .when(search_active, |el| {
                                        el.child(ime::anchor(
                                            cx.entity(),
                                            self.focus_handle.clone(),
                                        ))
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(px(METRO_INPUT_ICON_GAP))
                                    .text_color(to_hsla(ui.ink))
                                    .text_size(metroterm_ui::ui_text_size(12.0))
                                    .cursor_text()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.active_input = ActiveTextInput::MonitorSearch;
                                        this.edit_field = ActiveTextInput::None;
                                        this.input_caret_on = true;
                                        window.focus(&this.focus_handle, cx);
                                        cx.notify();
                                    }))
                                    .child(create_icon(IconName::Search, 14.0, to_hsla(ui.muted)))
                                    .child(
                                        div()
                                            .relative()
                                            .flex_1()
                                            .min_w_0()
                                            .h_full()
                                            .flex()
                                            .items_center()
                                            .overflow_hidden()
                                            .when(self.monitor_query.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .absolute()
                                                        .left_0()
                                                        .text_color(to_hsla(ui.placeholder))
                                                        .child(tr("Search PID, name or user")),
                                                )
                                            })
                                            .child(self.interactive_edit_value(
                                                ActiveTextInput::MonitorSearch,
                                                self.monitor_query.clone(),
                                                0,
                                                self.edit_value_view(
                                                    ActiveTextInput::MonitorSearch,
                                                    &self.monitor_query,
                                                    &self.monitor_query,
                                                ),
                                                cx.entity(),
                                                self.focus_handle.clone(),
                                            )),
                                    )
                                    .when(
                                        !self.monitor_query.is_empty(),
                                        |el| {
                                            el.child(
                                                create_input_icon_slot().child(
                                                    create_icon_button(
                                                        "monitor-search-clear",
                                                        IconName::Close,
                                                        12.0,
                                                        20.0,
                                                        20.0,
                                                        to_hsla(ui.muted),
                                                        to_hsla(ui.hover),
                                                        tr("Clear search"),
                                                        ui,
                                                    )
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.monitor_query.clear();
                                                        this.edit_field = ActiveTextInput::None;
                                                        this.active_input =
                                                            ActiveTextInput::MonitorSearch;
                                                        this.input_caret_on = true;
                                                        window.focus(&this.focus_handle, cx);
                                                        cx.stop_propagation();
                                                        cx.notify();
                                                    })),
                                                ),
                                            )
                                        },
                                    ),
                                )
                                .child(
                                    create_icon_button(
                                        "monitor-search-close",
                                        IconName::Close,
                                        14.0,
                                        24.0,
                                        24.0,
                                        to_hsla(ui.muted),
                                        to_hsla(ui.hover),
                                        tr("Close process search"),
                                        ui,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.monitor_search_open = false;
                                            this.monitor_query.clear();
                                            if this.active_input == ActiveTextInput::MonitorSearch {
                                                this.active_input = ActiveTextInput::None;
                                            }
                                            cx.stop_propagation();
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                    }),
            )
            .child(self.monitor_process_header(ui, cx))
            .child(
                // Rows live in the panel's single vertical scroller so they
                // scroll with the stats above them instead of a nested one.
                div()
                    .flex_shrink_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .when(processes.is_empty(), |el| {
                        el.child(
                            div()
                                .py(px(14.0))
                                .w_full()
                                .flex_shrink_0()
                                .text_center()
                                .text_size(metroterm_ui::ui_text_size(12.0))
                                .text_color(to_hsla(ui.muted))
                                .child(tr_legacy(if query.is_empty() {
                                    "暂无可读取的进程"
                                } else {
                                    "没有匹配的进程"
                                })),
                        )
                    })
                    .children(processes.into_iter().map(|p| {
                        let pid = p.pid;
                        let identity = (pid, p.start_ticks);
                        let selected = self.monitor_selected_process == Some(identity);
                        let target = MonitorProcessTarget {
                            tab_id: self.tabs[self.active_tab_idx].id.clone(),
                            workspace: self.current_window,
                            remote_lease: if remote {
                                self.remote_monitor.lease.clone()
                            } else {
                                None
                            },
                            safe_actions: snap.process_actions_available,
                            pid,
                            start_ticks: p.start_ticks,
                            name: p.name.clone(),
                        };
                        div()
                            .id(("proc-row", pid as usize))
                            .h(px(23.0))
                            // Rows sit directly under a height-bounded
                            // scroller; without this they shrink to fit it
                            // and the content never overflows, so the wheel
                            // has nothing to scroll.
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(metroterm_ui::ui_text_size(11.0))
                            .bg(if selected {
                                to_hsla(ui.active)
                            } else {
                                gpui::transparent_black()
                            })
                            .hover(|s| s.bg(to_hsla(if selected { ui.active } else { ui.hover })))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.monitor_selected_process = Some(identity);
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    dismiss_metro_tooltips(cx);
                                    this.close_popovers();
                                    this.monitor_selected_process = Some(identity);
                                    this.monitor_process_target = Some(target.clone());
                                    this.monitor_process_pos =
                                        (ev.position.x / px(1.0), ev.position.y / px(1.0));
                                    this.active_popover =
                                        Some(FloatingPopover::MonitorProcessContext);
                                    this.bump_menu_anim();
                                    this.show_workbench_popup(
                                        FloatingPopover::MonitorProcessContext,
                                        window,
                                        cx,
                                    );
                                    this.active_input = ActiveTextInput::None;
                                    window.focus(&this.focus_handle, cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .w(px(widths[0]))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_color(to_hsla(ui.muted))
                                    .child(pid.to_string()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(40.0))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_color(to_hsla(ui.ink))
                                    .child(p.name.clone()),
                            )
                            .child(
                                div()
                                    .w(px(widths[1]))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_color(to_hsla(ui.muted))
                                    .child(p.user.clone()),
                            )
                            .child(
                                div()
                                    .w(px(widths[2]))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_right()
                                    .text_color(to_hsla(if p.cpu_percent >= 50.0 {
                                        ui.mon_hot
                                    } else {
                                        ui.ink
                                    }))
                                    .child(format!("{:.1}", p.cpu_percent)),
                            )
                            .child(
                                div()
                                    .w(px(widths[3]))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_right()
                                    .text_color(to_hsla(ui.ink))
                                    .child(Self::monitor_format_bytes(p.rss_bytes as f64)),
                            )
                    })),
            )
            .into_any_element()
    }
}
