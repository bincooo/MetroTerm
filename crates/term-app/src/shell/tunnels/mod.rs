//! Application adapter for the Tunnels panel crate: host services, panel
//! plugin adapter and dialog content host.
use super::*;
use term_core::{ConnectionProfile, SharedSshLease};
use term_tunnels::{
    Config, DialogHost, Draft, Host as TunnelsHost, Kind, Panel as TunnelsPanel, TunnelField,
};

pub(in crate::shell) struct TunnelsHostAdapter {
    workbench: WeakEntity<Workbench>,
}

impl TunnelsHostAdapter {
    pub(in crate::shell) fn new(workbench: WeakEntity<Workbench>) -> Self {
        Self { workbench }
    }
}

impl TunnelsHost for TunnelsHostAdapter {
    fn theme(&self, cx: &App) -> MetroTheme {
        self.workbench
            .upgrade()
            .map(|wb| wb.read(cx).theme.clone())
            .unwrap_or_else(|| MetroTheme::for_mode(MetroThemeMode::Dark))
    }

    fn is_locked(&self, cx: &App) -> bool {
        self.workbench
            .upgrade()
            .is_some_and(|wb| wb.read(cx).lock_state.lock_view.is_some())
    }

    fn ssh_leases(&self, cx: &App) -> Vec<(ConnectionProfile, SharedSshLease)> {
        self.workbench
            .upgrade()
            .map(|wb| {
                let wb = wb.read(cx);
                wb.all_tabs()
                    .filter_map(|tab| {
                        let session = &tab.primary_view.read(cx).session;
                        let lease = session.shared_ssh()?;
                        lease.is_current().then(|| (session.profile.clone(), lease))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn selected_ssh_session(
        &self,
        selected_tab: Option<&str>,
        cx: &App,
    ) -> Option<(ConnectionProfile, SharedSshLease)> {
        let wb = self.workbench.upgrade()?;
        let wb = wb.read(cx);
        let tab = selected_tab
            .and_then(|sid| wb.tabs.iter().position(|tab| tab.id == sid))
            .or(Some(wb.active_tab_idx))
            .and_then(|idx| wb.tabs.get(idx))
            .filter(|tab| tab.profile.transport == TransportKind::Ssh)?;
        let session = &tab.primary_view.read(cx).session;
        let lease = session.shared_ssh()?;
        lease.is_current().then(|| (session.profile.clone(), lease))
    }

    fn saved_matching_profile(
        &self,
        expected: &ConnectionProfile,
        cx: &App,
    ) -> Option<ConnectionProfile> {
        let wb = self.workbench.upgrade()?;
        let wb = wb.read(cx);
        let profile = wb
            .explorer_tree(cx)
            .profiles
            .iter()
            .find(|profile| profile.id == expected.id)?
            .clone();
        let mut effective = profile.clone();
        if effective.use_global_proxy {
            if wb.proxy_state.global_proxy == ProxySpec::None {
                return None;
            }
            effective.proxy = wb.proxy_state.global_proxy.clone();
            effective.proxy_username = wb.proxy_state.global_proxy_username.clone();
            effective.global_proxy_credential_id =
                wb.proxy_state.global_proxy_credential_id.clone();
        }
        term_tunnels::same_identity(&effective, expected).then_some(profile)
    }

    fn has_tab_matching(&self, profile: &ConnectionProfile, cx: &App) -> bool {
        self.workbench.upgrade().is_some_and(|wb| {
            let wb = wb.read(cx);
            wb.all_tabs().any(|tab| {
                term_tunnels::same_identity(&tab.primary_view.read(cx).session.profile, profile)
            })
        })
    }

    fn spawn_profile_tab(&self, profile: ConnectionProfile, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| wb.spawn_tab_from_profile(profile, cx));
        }
    }

    fn persist_configs(&self, _configs: Vec<Config>, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        cx.defer(move |cx| {
            wb.update(cx, |wb, cx| {
                wb.persist_workspaces(cx);
                cx.notify();
            });
        });
    }

    fn open_tunnels_dialog(&self, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        cx.defer(move |cx| {
            wb.update(cx, |wb, cx| wb.open_modal_window(ActiveModal::Tunnels, cx));
        });
    }
}

pub(in crate::shell) struct TunnelsPanelAdapter {
    entity: Entity<TunnelsPanel>,
}

impl TunnelsPanelAdapter {
    pub(in crate::shell) fn new(entity: Entity<TunnelsPanel>) -> Self {
        Self { entity }
    }
}

impl PanelPlugin for TunnelsPanelAdapter {
    fn view(&self) -> DockPanelView {
        DockPanelView::Tunnels
    }

    fn label_key(&self) -> &'static str {
        "Tunnels"
    }

    fn swatch(&self) -> ColorRgba {
        DockPanelView::Tunnels.swatch_color()
    }

    fn show_in_switcher(&self) -> bool {
        false
    }

    fn focus_handle(&self, _wb: &Workbench, cx: &App) -> FocusHandle {
        self.entity.read(cx).focus_handle()
    }

    fn render_body(&self, _wb: &Workbench, _cx: &mut Context<Workbench>) -> gpui::AnyElement {
        self.entity.clone().into_any_element()
    }
}

impl Workbench {
    pub(in crate::shell) fn save_tunnel_draft(&mut self, cx: &mut Context<Self>) {
        let panel = self.tunnels_panel.clone();
        cx.defer(move |cx| {
            panel.update(cx, |panel, pcx| panel.save_tunnel_draft(pcx));
        });
    }

    #[cfg(test)]
    pub(in crate::shell) fn edit_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        let panel = self.tunnels_panel.clone();
        cx.defer(move |cx| {
            panel.update(cx, |panel, pcx| panel.edit_tunnel(&id, pcx));
        });
    }

    pub(in crate::shell) fn cancel_tunnel_edit(&mut self, cx: &mut Context<Self>) {
        self.tunnels_panel
            .update(cx, |panel, pcx| panel.cancel_tunnel_edit(pcx));
    }

    #[cfg(test)]
    pub(in crate::shell) fn stop_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        let panel = self.tunnels_panel.clone();
        cx.defer(move |cx| {
            panel.update(cx, |panel, pcx| panel.stop_tunnel(&id, pcx));
        });
    }

    #[cfg(test)]
    pub(in crate::shell) fn delete_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        let panel = self.tunnels_panel.clone();
        cx.defer(move |cx| {
            panel.update(cx, |panel, pcx| panel.delete_tunnel(&id, pcx));
        });
    }

    /// Test helper: edit the Tunnels panel's draft through its public state entry.
    #[cfg(test)]
    pub(in crate::shell) fn edit_tunnel_draft(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Draft),
    ) {
        self.tunnels_panel.update(cx, |panel, pcx| {
            edit(panel.draft_mut());
            pcx.notify();
        });
    }

    pub(in crate::shell) fn tunnel_draft_is_dynamic(&self, cx: &App) -> bool {
        self.tunnels_panel.read(cx).draft().kind == Kind::Dynamic
    }

    pub(in crate::shell) fn tunnel_editing(&self, cx: &App) -> bool {
        self.tunnels_panel.read(cx).tunnel_editing()
    }
}

impl DialogHost for MetroDialogWindow {
    fn ui(&self, cx: &App) -> UiTokens {
        self.workbench.read(cx).theme.ui
    }

    fn draft(&self, cx: &App) -> Draft {
        self.workbench
            .read(cx)
            .tunnels_panel
            .read(cx)
            .draft()
            .clone()
    }

    fn edit_id(&self, cx: &App) -> Option<String> {
        self.workbench
            .read(cx)
            .tunnels_panel
            .read(cx)
            .edit_id()
            .map(str::to_owned)
    }

    fn editing_profile_summary(&self, cx: &App, edit_id: &str) -> Option<String> {
        self.workbench
            .read(cx)
            .tunnels_panel
            .read(cx)
            .configs()
            .iter()
            .find(|config| config.id == edit_id)
            .map(|config| config.profile.endpoint_summary())
    }

    fn error(&self, cx: &App) -> String {
        self.workbench
            .read(cx)
            .tunnels_panel
            .read(cx)
            .error_message()
            .to_string()
    }

    fn ssh_tabs(&self, cx: &App) -> Vec<(String, String)> {
        self.workbench
            .read(cx)
            .tabs
            .iter()
            .filter(|tab| tab.profile.transport == TransportKind::Ssh)
            .map(|tab| (tab.id.clone(), tab.title.clone()))
            .collect()
    }

    fn selected_session(&self, cx: &App) -> Option<String> {
        let wb = self.workbench.read(cx);
        wb.tunnels_panel
            .read(cx)
            .draft()
            .session_tab
            .clone()
            .or_else(|| {
                wb.tabs
                    .get(wb.active_tab_idx)
                    .filter(|tab| tab.profile.transport == TransportKind::Ssh)
                    .map(|tab| tab.id.clone())
            })
    }

    fn session_select_open(&self) -> bool {
        self.tunnel_session_select_open
    }

    fn session_select_bounds(&self) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        self.tunnel_session_select_bounds.clone()
    }

    fn scroll_handle(&self) -> ScrollHandle {
        self.scroll_handle.clone()
    }

    fn render_text_field(
        &self,
        id: &'static str,
        field: TunnelField,
        value: String,
        placeholder: &str,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let input = match field {
            TunnelField::Name => ActiveTextInput::TunnelName,
            TunnelField::Bind => ActiveTextInput::TunnelBind,
            TunnelField::BindPort => ActiveTextInput::TunnelBindPort,
            TunnelField::Target => ActiveTextInput::TunnelTarget,
            TunnelField::TargetPort => ActiveTextInput::TunnelTargetPort,
        };
        self.session_text_field_with_placeholder(id, input, value, placeholder, ui, cx)
            .into_any_element()
    }

    fn on_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.workbench.update(cx, |wb, wcx| {
            wb.tunnels_panel.update(wcx, |panel, pcx| {
                panel.draft_mut().kind = kind;
                pcx.notify();
            });
            if kind == Kind::Dynamic
                && matches!(
                    wb.active_input,
                    ActiveTextInput::TunnelTarget | ActiveTextInput::TunnelTargetPort
                )
            {
                wb.active_input = ActiveTextInput::TunnelBind;
            }
            wcx.notify();
        });
    }

    fn on_auto_start_toggled(&mut self, cx: &mut Context<Self>) {
        self.workbench.update(cx, |wb, wcx| {
            wb.tunnels_panel.update(wcx, |panel, pcx| {
                let next = !panel.draft().auto_start;
                panel.draft_mut().auto_start = next;
                pcx.notify();
            });
            wcx.notify();
        });
    }

    fn on_session_trigger(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tunnel_session_select_open = !self.tunnel_session_select_open;
        if self.tunnel_session_select_open {
            self.agent_sound_select_open = false;
            self.terminal_colors_select_open = false;
            let highlight = {
                let wb = self.workbench.read(cx);
                let ids: Vec<String> = wb
                    .tabs
                    .iter()
                    .filter(|tab| tab.profile.transport == TransportKind::Ssh)
                    .map(|tab| tab.id.clone())
                    .collect();
                let sel = wb
                    .tunnels_panel
                    .read(cx)
                    .draft()
                    .session_tab
                    .clone()
                    .or_else(|| {
                        wb.tabs
                            .get(wb.active_tab_idx)
                            .filter(|tab| tab.profile.transport == TransportKind::Ssh)
                            .map(|tab| tab.id.clone())
                    });
                sel.and_then(|sid| ids.iter().position(|id| *id == sid))
                    .unwrap_or(0)
            };
            self.tunnel_session_highlight = highlight;
            self.show_select_popup(DialogSelectPopup::TunnelSession, window, cx);
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn on_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_self(window, cx);
    }

    fn on_save(&mut self, cx: &mut Context<Self>) {
        self.workbench
            .update(cx, |wb, wcx| wb.save_tunnel_draft(wcx));
    }

    fn dismiss_select_popups(&mut self, cx: &mut Context<Self>) {
        self.dismiss_dialog_select_popups(cx);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod gui_tests {
    use super::*;
    use std::net::SocketAddr;
    use std::{
        io::{Read, Write},
        net::TcpStream,
        sync::{Arc, Mutex, mpsc},
    };
    use term_tunnels::{Phase, Run};
    fn exchange(addr: SocketAddr, socks_target: Option<u16>) -> mpsc::Receiver<Result<(), String>> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = (|| -> Result<(), String> {
                let mut socket = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
                    .map_err(|e| e.to_string())?;
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .map_err(|e| e.to_string())?;
                if let Some(port) = socks_target {
                    socket.write_all(&[5, 1, 0]).map_err(|e| e.to_string())?;
                    let mut method = [0; 2];
                    socket.read_exact(&mut method).map_err(|e| e.to_string())?;
                    if method != [5, 0] {
                        return Err("SOCKS method failed".into());
                    }
                    let port = port.to_be_bytes();
                    socket
                        .write_all(&[5, 1, 0, 1, 127, 0, 0, 1, port[0], port[1]])
                        .map_err(|e| e.to_string())?;
                    let mut reply = [0; 10];
                    socket.read_exact(&mut reply).map_err(|e| e.to_string())?;
                    if reply[1] != 0 {
                        return Err("SOCKS connect failed".into());
                    }
                }
                socket.write_all(b"GUIOK").map_err(|e| e.to_string())?;
                let mut data = [0; 5];
                socket.read_exact(&mut data).map_err(|e| e.to_string())?;
                if &data != b"GUIOK" {
                    return Err("tunnel response differs".into());
                }
                Ok(())
            })();
            let _ = tx.send(result);
        });
        rx
    }
    fn client_done(client: &Option<mpsc::Receiver<Result<(), String>>>) -> Result<bool, String> {
        match client.as_ref().ok_or("missing client")?.try_recv() {
            Ok(result) => {
                result?;
                Ok(true)
            }
            Err(mpsc::TryRecvError::Empty) => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }
    #[test]
    #[ignore = "requires isolated X11, disposable sshd, agent, and echo server"]
    fn tunnel_gui_saves_stops_reconnects_and_restores_autostart() {
        let port: u16 = std::env::var("METROTERM_TEST_SSH_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let user = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
        let target: u16 = std::env::var("METROTERM_TEST_TUNNEL_TARGET")
            .unwrap()
            .parse()
            .unwrap();
        let stage = std::env::var("METROTERM_TEST_TUNNEL_GUI_STAGE").unwrap();
        let restore = stage == "restore" || stage == "spawn";
        let skip = stage == "skip";
        let result = Arc::new(Mutex::new(None::<Result<(), String>>));
        let output = result.clone();
        crate::desktop_application().run(move |app| {
            crate::actions::register_keybindings(app);
            let handle = app
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(30.0), px(30.0)),
                            size(px(1100.0), px(720.0)),
                        ))),
                        show: true,
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
                )
                .unwrap();
            app.spawn(async move |app| {
                let mut phase = if skip {
                    20
                } else if restore {
                    10
                } else {
                    0
                };
                let mut tunnel_id = String::new();
                let mut extra_id = String::new();
                let mut client: Option<mpsc::Receiver<Result<(), String>>> = None;
                let mut stopped_at = None;
                let mut outcome = Err(format!("timed out at phase {phase}"));
                for _ in 0..350 {
                    app.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                        if wb.ssh_prompt.is_some() {
                            wb.respond_ssh_prompt(true, window, cx);
                        }
                        match phase {
                            0 => {
                                let mut profile = ConnectionProfile::local_default();
                                profile.id = "tunnel-gui-ssh".into();
                                profile.name = "Tunnel SSH".into();
                                profile.transport = TransportKind::Ssh;
                                profile.host = "127.0.0.1".into();
                                profile.port = port;
                                profile.username = user.clone();
                                wb.push_explorer_profile(cx, profile.clone());
                                wb.spawn_tab_from_profile(profile, cx);
                                phase = 1;
                            }
                            1 if wb.tabs.last().is_some_and(|tab| {
                                tab.primary_view.read(cx).session.is_alive()
                            }) =>
                            {
                                wb.open_modal_window(ActiveModal::Tunnels, cx);
                                wb.set_theme_mode(MetroThemeMode::Light, cx);
                                phase = 40;
                            }
                            40 if wb.dialog_state.dialog_window.is_some() => {
                                wb.set_theme_mode(MetroThemeMode::Gold, cx);
                                phase = 41;
                            }
                            41 => {
                                wb.set_theme_mode(MetroThemeMode::Dark, cx);
                                phase = 42;
                            }
                            42 => {
                                wb.edit_tunnel_draft(cx, |draft| {
                                    draft.name = "Test tunnel".into();
                                    draft.bind_host = "0.0.0.0".into();
                                    draft.bind_port = "0".into();
                                    draft.target_host = "127.0.0.1".into();
                                    draft.target_port = target.to_string();
                                    draft.auto_start = true;
                                });
                                wb.save_tunnel_draft(cx);
                                if !wb.tunnels_panel.read(cx).state().configs.is_empty()
                                    || wb.tunnels_panel.read(cx).state().error.is_empty()
                                {
                                    return Err("unsafe bind was accepted".into());
                                }
                                wb.edit_tunnel_draft(cx, |draft| {
                                    draft.bind_host = "127.0.0.1".into();
                                    draft.bind_port = "0".into();
                                });
                                wb.save_tunnel_draft(cx);
                                tunnel_id = wb
                                    .tunnels_panel
                                    .read(cx)
                                    .state()
                                    .configs
                                    .first()
                                    .ok_or("tunnel not saved")?
                                    .id
                                    .clone();
                                if !wb.tunnels_panel.read(cx).state().configs[0].auto_start {
                                    return Err("auto start not saved".into());
                                }
                                phase = 2;
                            }
                            2 | 11 => {
                                if phase == 11 && tunnel_id.is_empty() {
                                    let config = wb
                                        .tunnels_panel
                                        .read(cx)
                                        .state()
                                        .configs
                                        .first()
                                        .ok_or("saved config was not restored")?;
                                    if !config.auto_start || config.name != "Edited tunnel" {
                                        return Err("persisted config differs".into());
                                    }
                                    tunnel_id = config.id.clone();
                                    wb.open_modal_window(ActiveModal::Tunnels, cx);
                                }
                                if let Some(Run {
                                    phase: Phase::Running(addr),
                                    ..
                                }) = wb.tunnels_panel.read(cx).state().runs.get(&tunnel_id)
                                {
                                    let addr = *addr;
                                    client = Some(exchange(addr, None));
                                    phase = if restore { 12 } else { 3 };
                                }
                            }
                            3 | 12 if client_done(&client)? => {
                                let run = wb
                                    .tunnels_panel
                                    .read(cx)
                                    .state()
                                    .runs
                                    .get(&tunnel_id)
                                    .ok_or("running tunnel lost")?;
                                if run.handle.stats().sent < 5 || run.handle.stats().received < 5 {
                                    return Err("live traffic statistics missing".into());
                                }
                                wb.stop_tunnel(&tunnel_id, cx);
                                stopped_at = Some(Instant::now());
                                phase = if restore { 13 } else { 4 };
                            }
                            4 | 13
                                if !wb
                                    .tunnels_panel
                                    .read(cx)
                                    .state()
                                    .runs
                                    .contains_key(&tunnel_id)
                                    && stopped_at.is_some_and(|t| {
                                        t.elapsed() > Duration::from_millis(1300)
                                    }) =>
                            {
                                if restore {
                                    return Ok(true);
                                }
                                wb.edit_tunnel(&tunnel_id, cx);
                                wb.edit_tunnel_draft(cx, |draft| {
                                    draft.name = "Edited tunnel".into();
                                });
                                wb.save_tunnel_draft(cx);
                                if wb.tunnels_panel.read(cx).state().configs[0].name
                                    != "Edited tunnel"
                                {
                                    return Err("edit was not saved".into());
                                }
                                phase = 5;
                            }
                            5 if wb
                                .tunnels_panel
                                .read(cx)
                                .state()
                                .runs
                                .get(&tunnel_id)
                                .is_some_and(|run| matches!(run.phase, Phase::Running(_))) =>
                            {
                                wb.stop_tunnel(&tunnel_id, cx);
                                phase = 6;
                            }
                            6 if !wb
                                .tunnels_panel
                                .read(cx)
                                .state()
                                .runs
                                .contains_key(&tunnel_id) =>
                            {
                                let session = &wb
                                    .tabs
                                    .last()
                                    .ok_or("SSH tab missing")?
                                    .primary_view
                                    .read(cx)
                                    .session;
                                session.reconnect();
                                phase = 7;
                            }
                            7 if wb
                                .tunnels_panel
                                .read(cx)
                                .state()
                                .runs
                                .get(&tunnel_id)
                                .is_some_and(|run| matches!(run.phase, Phase::Running(_))) =>
                            {
                                wb.edit_tunnel_draft(cx, |draft| {
                                    draft.name = "SOCKS test".into();
                                    draft.kind = Kind::Dynamic;
                                    draft.bind_host = "127.0.0.1".into();
                                    draft.bind_port = "0".into();
                                    draft.auto_start = false;
                                });
                                wb.save_tunnel_draft(cx);
                                extra_id = wb
                                    .tunnels_panel
                                    .read(cx)
                                    .state()
                                    .configs
                                    .last()
                                    .ok_or("SOCKS not saved")?
                                    .id
                                    .clone();
                                phase = 30;
                            }
                            30 => {
                                if let Some(Run {
                                    phase: Phase::Running(addr),
                                    ..
                                }) = wb.tunnels_panel.read(cx).state().runs.get(&extra_id)
                                {
                                    client = Some(exchange(*addr, Some(target)));
                                    phase = 31;
                                }
                            }
                            31 if client_done(&client)? => {
                                wb.stop_tunnel(&extra_id, cx);
                                phase = 32;
                            }
                            32 if !wb
                                .tunnels_panel
                                .read(cx)
                                .state()
                                .runs
                                .contains_key(&extra_id) =>
                            {
                                wb.delete_tunnel(&extra_id, cx);
                                let probe = std::net::TcpListener::bind("127.0.0.1:0")
                                    .map_err(|e| e.to_string())?;
                                let remote_port =
                                    probe.local_addr().map_err(|e| e.to_string())?.port();
                                drop(probe);
                                wb.edit_tunnel_draft(cx, |draft| {
                                    draft.name = "Remote test".into();
                                    draft.kind = Kind::Remote;
                                    draft.bind_host = "127.0.0.1".into();
                                    draft.bind_port = remote_port.to_string();
                                    draft.target_host = "localhost".into();
                                    draft.target_port = target.to_string();
                                });
                                wb.save_tunnel_draft(cx);
                                extra_id = wb
                                    .tunnels_panel
                                    .read(cx)
                                    .state()
                                    .configs
                                    .last()
                                    .ok_or("remote tunnel not saved")?
                                    .id
                                    .clone();
                                phase = 33;
                            }
                            33 => {
                                if let Some(Run {
                                    phase: Phase::Running(addr),
                                    ..
                                }) = wb.tunnels_panel.read(cx).state().runs.get(&extra_id)
                                {
                                    client = Some(exchange(*addr, None));
                                    phase = 34;
                                }
                            }
                            34 if client_done(&client)? => {
                                wb.stop_tunnel(&extra_id, cx);
                                phase = 35;
                            }
                            35 if !wb
                                .tunnels_panel
                                .read(cx)
                                .state()
                                .runs
                                .contains_key(&extra_id) =>
                            {
                                wb.delete_tunnel(&extra_id, cx);
                                wb.persist_workspaces(cx);
                                let saved: SavedWorkspaces = serde_json::from_slice(
                                    &std::fs::read(Workbench::persistence_path().unwrap())
                                        .map_err(|e| e.to_string())?,
                                )
                                .map_err(|e| e.to_string())?;
                                if saved.tunnels.len() != 1 || !saved.tunnels[0].auto_start {
                                    return Err("tunnel persistence missing".into());
                                }
                                return Ok(true);
                            }
                            10 => {
                                phase = 11;
                            }
                            20 if wb.tunnels_panel.read(cx).state().launch_pending.is_empty() => {
                                if !wb.tunnels_panel.read(cx).state().runs.is_empty()
                                    || wb.tabs.iter().any(|tab| tab.profile.id == "tunnel-gui-ssh")
                                    || !wb
                                        .tunnels_panel
                                        .read(cx)
                                        .state()
                                        .error
                                        .contains("saved SSH profile")
                                {
                                    return Err(
                                        "changed SSH profile was used for auto-start".into()
                                    );
                                }
                                return Ok(true);
                            }
                            _ => {}
                        }
                        Ok(false)
                    });
                    match step {
                        Ok(Ok(true)) => {
                            outcome = Ok(());
                            break;
                        }
                        Ok(Ok(false)) => {
                            outcome = Err(format!("timed out at phase {phase}"));
                        }
                        Ok(Err(e)) => {
                            outcome = Err(e);
                            break;
                        }
                        Err(e) => {
                            outcome = Err(e.to_string());
                            break;
                        }
                    }
                }
                *output.lock().unwrap() = Some(outcome);
                app.update(|app| app.quit());
            })
            .detach();
        });
        result
            .lock()
            .unwrap()
            .take()
            .expect("GUI task did not finish")
            .expect("tunnel GUI test failed");
    }
}
