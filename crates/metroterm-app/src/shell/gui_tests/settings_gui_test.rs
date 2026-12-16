//! Real X11 preferences round-trip: apply, persist, and restore terminal appearance.
use super::*;
use std::sync::{Arc, Mutex};

fn sample_scheme_text() -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n",
    );
    for i in 0u8..16 {
        out.push_str(&format!(
            "\t<key>Ansi {i} Color</key>\n\t<dict>\n\t\t<key>Red Component</key>\n\t\t<real>{:.3}</real>\n\t\t<key>Green Component</key>\n\t\t<real>{:.3}</real>\n\t\t<key>Blue Component</key>\n\t\t<real>{:.3}</real>\n\t</dict>\n",
            f32::from(i) * 0.05,
            1.0 - f32::from(i) * 0.05,
            0.25
        ));
    }
    out.push_str(
        "\t<key>Background Color</key>\n\t<dict>\n\t\t<key>Red Component</key>\n\t\t<real>0.05</real>\n\t\t<key>Green Component</key>\n\t\t<real>0.06</real>\n\t\t<key>Blue Component</key>\n\t\t<real>0.08</real>\n\t</dict>\n",
    );
    out.push_str(
        "\t<key>Foreground Color</key>\n\t<dict>\n\t\t<key>Red Component</key>\n\t\t<real>0.9</real>\n\t\t<key>Green Component</key>\n\t\t<real>0.92</real>\n\t\t<key>Blue Component</key>\n\t\t<real>0.95</real>\n\t</dict>\n",
    );
    out.push_str("</dict>\n</plist>\n");
    out
}

#[test]
#[ignore = "requires isolated X11 and real local PTY"]
fn preferences_apply_persist_and_restore_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    unsafe { std::env::set_var("HOME", &home) };
    let valid = dir.path().join("custom.itermcolors");
    let scheme_text = sample_scheme_text();
    std::fs::write(&valid, &scheme_text).unwrap();
    let invalid = dir.path().join("broken.itermcolors");
    std::fs::write(&invalid, "<plist><dict></dict></plist>").unwrap();
    let valid_path = valid.display().to_string();
    let invalid_path = invalid.display().to_string();
    let home_for_test = home.clone();
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    let alive = wb.tabs[0].primary_view.read(cx).session.is_alive();
                    if !(window.is_visible() && alive) {
                        return Ok(false);
                    }
                    match phase {
                        0 => {
                            // An invalid scheme must be refused and keep the theme colors.
                            wb.preferences_draft.terminal_scheme_path = invalid_path.clone();
                            let original_theme = wb.layout.theme_mode;
                            let original_bold = wb.bold_text;
                            wb.preferences_draft.theme = MetroThemeMode::Gold;
                            wb.preferences_draft.bold_text = !original_bold;
                            let err = wb.apply_preferences(cx);
                            if err.is_none() {
                                return Err("invalid scheme was accepted".into());
                            }
                            if wb.terminal_scheme_custom.is_some()
                                || wb.layout.theme_mode != original_theme
                                || wb.bold_text != original_bold
                            {
                                return Err("invalid scheme partially applied settings".into());
                            }
                            // Checking a valid file without Save must not change live colors.
                            Workbench::read_terminal_scheme(&valid_path)?;
                            if wb.terminal_scheme_custom.is_some() {
                                return Err("checking a scheme changed live colors".into());
                            }
                            // Cancel semantics: mutating the draft alone must not touch
                            // the workbench until Save applies it.
                            let original_bold = wb.bold_text;
                            wb.preferences_draft.bold_text = !original_bold;
                            if wb.bold_text != original_bold {
                                return Err("draft leaked without Save".into());
                            }
                            // A valid scheme plus every appearance preference.
                            wb.preferences_draft.terminal_scheme_path = valid_path.clone();
                            wb.preferences_draft.terminal_font =
                                Some("Definitely Missing Font".to_owned());
                            wb.preferences_draft.bold_text = false;
                            wb.preferences_draft.cursor_blink = false;
                            wb.preferences_draft.cursor_style = 2;
                            // A value below the default must survive restart unchanged.
                            wb.preferences_draft.scrollback_lines = 5_000;
                            wb.preferences_draft.background_opacity = 70;
                            wb.preferences_draft.window_opacity = 70;
                            wb.preferences_draft.language = Language::Chinese;
                            wb.preferences_draft.theme = MetroThemeMode::Gold;
                            wb.preferences_draft.font_size_px = 18.0;
                            wb.preferences_draft.ui_font = Some("DejaVu Sans Mono".into());
                            wb.preferences_draft.ui_font_size = 15;
                            wb.preferences_draft.native_titlebar = true;
                            let apply_err = wb.apply_preferences(cx);
                            if apply_err.is_some() {
                                return Err("valid scheme was rejected".into());
                            }
                            let view = wb.tabs[0].primary_view.read(cx);
                            if view.render_bold {
                                return Err("bold_text was not applied".into());
                            }
                            if view.cursor_blink_enabled {
                                return Err("cursor blink setting was not applied".into());
                            }
                            if view.background_alpha != 178 {
                                return Err(format!(
                                    "background alpha {} != 178",
                                    view.background_alpha
                                ));
                            }
                            if view.cursor_style_override != Some(metroterm_vt::VtCursorShape::Bar)
                            {
                                return Err("cursor style override was not applied".into());
                            }
                            if view.font_family_override.as_deref()
                                != Some("Definitely Missing Font")
                            {
                                return Err("font choice was not applied".into());
                            }
                            let tab_count = wb.tabs.len();
                            wb.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
                            if wb.tabs.len() != tab_count + 1 {
                                return Err("new terminal could not be created".into());
                            }
                            let new_view = wb.tabs.last().unwrap().primary_view.read(cx);
                            if new_view.background_alpha != 178 || new_view.cursor_blink_enabled {
                                return Err(
                                    "new terminal did not inherit appearance settings".into()
                                );
                            }
                            phase = 1;
                        }
                        1 => {
                            let path = home_for_test.join(".metrotermGpu/settings.json");
                            let saved = std::fs::read_to_string(&path)
                                .map_err(|e| format!("persisted file: {e}"))?;
                            let v: serde_json::Value = serde_json::from_str(&saved)
                                .map_err(|e| format!("persisted json: {e}"))?;
                            if v["bold_text"] != serde_json::json!(false)
                                || v["cursor_blink"] != serde_json::json!(false)
                                || v["cursor_style"] != serde_json::json!(2)
                                || v["scrollback_lines"] != serde_json::json!(5_000)
                                || v["background_opacity"] != serde_json::json!(70)
                                || v["window_opacity"] != serde_json::json!(70)
                                || v["ui_font"] != serde_json::json!("DejaVu Sans Mono")
                                || v["ui_font_size"] != serde_json::json!(15)
                                || v["terminal_font"]
                                    != serde_json::json!("Definitely Missing Font")
                                || v["terminal_scheme_path"] != serde_json::json!(valid_path)
                            {
                                return Err(format!("persisted prefs mismatch: {v}"));
                            }
                            // A fresh workbench must restore every field, including the
                            // re-parsed custom scheme and the refreshed draft.
                            let wb2 = cx.new(|cx| Workbench::new(MetroThemeMode::Light, true, cx));
                            wb2.update(cx, |w2, w2cx| {
                                assert!(w2.restore_workspaces(w2cx));
                                let scheme =
                                    metroterm_theme::itermcolors::parse_itermcolors(&scheme_text)
                                        .unwrap();
                                assert_eq!(w2.effective_terminal_scheme(), scheme);
                                // The custom override must win under all three UI themes.
                                for mode in MetroThemeMode::ALL {
                                    let themed = MetroTheme::for_mode(mode);
                                    let mut expected = themed.clone();
                                    expected.terminal = scheme.clone();
                                    assert_eq!(w2.themed(themed), expected);
                                    assert_eq!(
                                        w2.themed(MetroTheme::for_mode(mode)).terminal,
                                        scheme
                                    );
                                }
                                assert!(!w2.bold_text);
                                assert!(!w2.cursor_blink);
                                assert_eq!(w2.cursor_style, 2);
                                assert_eq!(w2.scrollback_lines, 5_000);
                                assert_eq!(w2.background_opacity, 70);
                                assert_eq!(w2.window_opacity, 70);
                                for tab in &w2.tabs {
                                    let view = tab.primary_view.read(w2cx);
                                    assert_eq!(view.background_alpha, 178);
                                    assert!(!view.cursor_blink_enabled);
                                }
                                assert_eq!(w2.language, Language::Chinese);
                                assert_eq!(w2.layout.theme_mode, MetroThemeMode::Gold);
                                assert_eq!(w2.layout.font_size_px, 18.0);
                                assert_eq!(w2.ui_font.as_deref(), Some("DejaVu Sans Mono"));
                                assert_eq!(w2.ui_font_size, 15);
                                assert_eq!(w2.theme.metrics.ui_font_size, 15.0);
                                assert_eq!(w2.preferences_draft.ui_font_size, 15);
                                assert_eq!(
                                    w2.preferences_draft.ui_font.as_deref(),
                                    Some("DejaVu Sans Mono")
                                );
                                for mode in MetroThemeMode::ALL {
                                    w2.set_theme_mode(mode, w2cx);
                                    assert_eq!(w2.theme.metrics.ui_font_size, 15.0);
                                }
                                w2.set_theme_mode(MetroThemeMode::Gold, w2cx);
                                assert!(w2.native_titlebar);
                                assert_eq!(
                                    w2.terminal_font.as_deref(),
                                    Some("Definitely Missing Font")
                                );
                                assert_eq!(w2.preferences_draft.cursor_style, 2);
                                assert_eq!(w2.preferences_draft.scrollback_lines, 5_000);
                                assert_eq!(w2.preferences_draft.background_opacity, 70);
                                assert_eq!(w2.preferences_draft.window_opacity, 70);
                                assert_eq!(w2.preferences_draft.language, Language::Chinese);
                                assert_eq!(w2.preferences_draft.theme, MetroThemeMode::Gold);
                                assert_eq!(w2.preferences_draft.font_size_px, 18.0);
                                assert!(w2.preferences_draft.native_titlebar);
                                assert_eq!(w2.preferences_draft.terminal_scheme_path, valid_path);
                            });
                            return Ok(true);
                        }
                        _ => return Ok(true),
                    }
                    Ok(false)
                });
                match r {
                    Ok(Ok(true)) => {
                        outcome = Ok(());
                        break;
                    }
                    Ok(Ok(false)) => {}
                    Ok(Err(e)) => {
                        outcome = Err(e);
                        break;
                    }
                    Err(e) => {
                        outcome = Err(format!("window update failed: {e}"));
                        break;
                    }
                }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    match result.lock().unwrap().take() {
        Some(Ok(())) => {}
        Some(Err(e)) => panic!("preferences round trip failed: {e}"),
        None => panic!("preferences round trip produced no result"),
    }
}

/// Uses X11/XTest pointer events, not GPUI's synthetic event dispatcher. The
/// setup and scroll are programmatic; Check, Cancel and Save are real clicks.
#[test]
#[ignore = "requires isolated X11, a window manager and xdotool"]
fn preferences_check_cancel_and_save_via_x11_mouse() {
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let folder = home.path().join(".metrotermGpu/themes/black");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("Mouse.itermcolors");
    std::fs::write(&path, sample_scheme_text()).unwrap();
    std::fs::write(
        folder.join("MetroTerm Dark.itermcolors"),
        sample_scheme_text(),
    )
    .unwrap();
    std::fs::write(folder.join("ignore.txt"), "not a theme").unwrap();
    let path = path.display().to_string();
    let expected = metroterm_theme::itermcolors::parse_itermcolors(&sample_scheme_text()).unwrap();
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(40.0), px(40.0)),
                        size(px(1100.0), px(800.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut outcome = Err("theme picker timed out".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 2 || phase == 6 {
                    let popup = app.update(|cx| {
                        cx.windows()
                            .into_iter()
                            .find_map(|h| h.downcast::<DialogSelectPopupWindow>())
                    });
                    if let Some(popup) = popup {
                        let check = handle
                            .update(app, |wb, _, cx| {
                                let (_, dialog) = wb.dialog_window.unwrap();
                                dialog
                                    .update(cx, |dlg, _, _| {
                                        if dlg.terminal_theme_choices.len() != 2
                                            || dlg.terminal_theme_choices[1].scheme.as_ref()
                                                != Some(&expected)
                                        {
                                            Err("theme list or preview incorrect".to_owned())
                                        } else {
                                            Ok(())
                                        }
                                    })
                                    .unwrap()
                            })
                            .unwrap();
                        if let Err(e) = check {
                            outcome = Err(e);
                            break;
                        }
                        let click = app.update_window(popup.into(), |_, window, _| {
                            physical_settings_click(
                                window,
                                Some(Bounds::new(
                                    point(
                                        px(25.0),
                                        px(5.0 + 1.5 * metroterm_ui::METRO_SELECT_ROW_HEIGHT),
                                    ),
                                    size(px(4.0), px(4.0)),
                                )),
                            )
                        });
                        if let Err(e) = click.unwrap() {
                            outcome = Err(e);
                            break;
                        }
                        phase += 1;
                    }
                    continue;
                }
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 1;
                        }
                        1 | 5 => {
                            if let Some((_, dialog)) = wb.dialog_window {
                                dialog
                                    .update(cx, |dlg, window, _| {
                                        physical_settings_click(
                                            window,
                                            dlg.terminal_colors_bounds.get(),
                                        )
                                    })
                                    .map_err(|e| e.to_string())??;
                                phase += 1;
                            }
                        }
                        3 | 7 if wb.preferences_draft.terminal_scheme_path == path => {
                            if wb.terminal_scheme_custom.is_some() {
                                return Err("theme applied before save".into());
                            }
                            let (_, dialog) = wb.dialog_window.unwrap();
                            dialog
                                .update(cx, |dlg, window, _| {
                                    physical_settings_click(
                                        window,
                                        if phase == 3 {
                                            dlg.preferences_cancel_bounds.get()
                                        } else {
                                            dlg.preferences_save_bounds.get()
                                        },
                                    )
                                })
                                .map_err(|e| e.to_string())??;
                            phase += 1;
                        }
                        4 if wb.dialog_window.is_none() => {
                            if wb.terminal_scheme_path.is_some() {
                                return Err("cancel applied theme".into());
                            }
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 5;
                        }
                        8 if wb.dialog_window.is_none() => {
                            if wb.terminal_scheme_path.as_deref() != Some(path.as_str())
                                || wb.terminal_scheme_custom.as_ref() != Some(&expected)
                            {
                                return Err("save failed to apply theme".into());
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
                    Ok(Ok(false)) => {}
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
            *output.lock().unwrap() = Some(outcome.map_err(|e| format!("phase {phase}: {e}")));
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("no test result")
        .expect("theme picker GUI");
}

fn physical_settings_click(window: &Window, bounds: Option<Bounds<Pixels>>) -> Result<(), String> {
    let bounds = bounds.ok_or("button bounds missing")?;
    let center = bounds.center();
    let origin = window.bounds().origin;
    let x = f32::from(origin.x + center.x).round() as i32;
    let y = f32::from(origin.y + center.y).round() as i32;
    let status = std::process::Command::new("xdotool")
        .args([
            "mousemove",
            "--sync",
            &x.to_string(),
            &y.to_string(),
            "click",
            "1",
        ])
        .status()
        .map_err(|e| format!("xdotool: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("xdotool exited {status}"))
    }
}

#[test]
#[ignore = "requires isolated X11, a window manager and xdotool"]
fn ui_font_picker_opens_and_selects_with_mouse() {
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(30.0), px(30.0)),
                        size(px(1100.0), px(800.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut ticks = 0;
            let mut expected = String::new();
            let mut outcome = Err("UI font picker timed out".to_owned());
            for _ in 0..250 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 3 {
                    let popup = app.update(|cx| {
                        cx.windows()
                            .into_iter()
                            .find_map(|h| h.downcast::<DialogSelectPopupWindow>())
                    });
                    if let Some(popup) = popup {
                        let clicked = app.update_window(popup.into(), |_, window, _| {
                            physical_settings_click(
                                window,
                                Some(Bounds::new(
                                    point(px(15.0), px(40.0)),
                                    size(px(10.0), px(10.0)),
                                )),
                            )
                        });
                        match clicked {
                            Ok(Ok(())) => {
                                phase = 4;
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
                    continue;
                }
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 1;
                        }
                        1 => {
                            if let Some((_, dialog)) = wb.dialog_window {
                                dialog
                                    .update(cx, |dlg, _, dcx| {
                                        dlg.scroll_handle.set_offset(point(px(0.0), px(-170.0)));
                                        dcx.notify();
                                    })
                                    .map_err(|e| e.to_string())?;
                                ticks = 0;
                                phase = 2;
                            }
                        }
                        2 => {
                            ticks += 1;
                            if ticks >= 12 {
                                if let Some((_, dialog)) = wb.dialog_window {
                                    dialog
                                        .update(cx, |dlg, window, _| {
                                            physical_settings_click(
                                                window,
                                                dlg.ui_font_select_bounds.get().map(|mut b| {
                                                    b.origin.x += b.size.width - px(22.0);
                                                    b.size.width = px(20.0);
                                                    b
                                                }),
                                            )
                                        })
                                        .map_err(|e| e.to_string())??;
                                    phase = 21;
                                }
                            }
                        }
                        21 if wb.ui_font_select_open => {
                            if let Some((_, dialog)) = wb.dialog_window {
                                expected = dialog
                                    .update(cx, |dlg, _, _| dlg.font_picker_fonts.first().cloned())
                                    .map_err(|e| e.to_string())?
                                    .ok_or("no installed fonts")?;
                                phase = 3;
                            }
                        }
                        4 if !wb.ui_font_select_open => {
                            if wb.preferences_draft.ui_font.as_deref() != Some(expected.as_str()) {
                                return Err("font option click did not update the draft".into());
                            }
                            if wb.ui_font.is_some() {
                                return Err("font applied before Save".into());
                            }
                            wb.preferences_draft.ui_font_size = 15;
                            if let Some((_, dialog)) = wb.dialog_window {
                                dialog
                                    .update(cx, |dlg, window, _| {
                                        physical_settings_click(
                                            window,
                                            dlg.preferences_save_bounds.get(),
                                        )
                                    })
                                    .map_err(|e| e.to_string())??;
                                phase = 5;
                            }
                        }
                        5 if wb.dialog_window.is_none() => {
                            if wb.ui_font.as_deref() != Some(expected.as_str())
                                || wb.ui_font_size != 15
                            {
                                return Err("font settings did not save".into());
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
                    Ok(Ok(false)) => {}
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
            if outcome
                .as_ref()
                .is_err_and(|e| e == "UI font picker timed out")
            {
                outcome = Err(format!("UI font picker timed out in phase {phase}"));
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
        .expect("GUI result")
        .expect("UI font picker failed");
}

#[test]
#[ignore = "requires isolated X11, a window manager and xdotool"]
fn editable_font_popup_closes_when_the_settings_list_scrolls() {
    use gpui::InputEvent;
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(30.0), px(30.0)),
                        size(px(1100.0), px(800.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut ticks = 0;
            let mut outcome = Err("editable font popup scroll test timed out".to_owned());
            for _ in 0..250 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 1;
                        }
                        1 => {
                            if let Some((_, dialog)) = wb.dialog_window {
                                dialog
                                    .update(cx, |dlg, _, dcx| {
                                        dlg.scroll_handle.set_offset(point(px(0.0), px(-170.0)));
                                        dcx.notify();
                                    })
                                    .map_err(|e| e.to_string())?;
                                ticks = 0;
                                phase = 2;
                            }
                        }
                        2 => {
                            ticks += 1;
                            if ticks >= 12 {
                                let (_, dialog) =
                                    wb.dialog_window.ok_or("settings dialog missing")?;
                                dialog
                                    .update(cx, |dlg, window, _| {
                                        physical_settings_click(
                                            window,
                                            dlg.ui_font_select_bounds.get().map(|mut b| {
                                                b.origin.x += b.size.width - px(22.0);
                                                b.size.width = px(20.0);
                                                b
                                            }),
                                        )
                                    })
                                    .map_err(|e| e.to_string())??;
                                phase = 3;
                            }
                        }
                        3 if wb.ui_font_select_open => {
                            let has_popup = cx
                                .windows()
                                .into_iter()
                                .any(|h| h.downcast::<DialogSelectPopupWindow>().is_some());
                            if !has_popup {
                                return Ok(false);
                            }
                            // Wheel the outer settings list while the popup is open.
                            let (_, dialog) = wb.dialog_window.ok_or("settings dialog missing")?;
                            dialog
                                .update(cx, |_, window, dcx| {
                                    window.dispatch_event(
                                        gpui::ScrollEvent {
                                            position: point(px(120.0), px(260.0)),
                                            delta: gpui::ScrollDelta::Lines(point(0.0, -3.0)),
                                            ..Default::default()
                                        }
                                        .to_platform_input(),
                                        dcx,
                                    );
                                })
                                .map_err(|e| e.to_string())?;
                            ticks = 0;
                            phase = 4;
                        }
                        4 => {
                            ticks += 1;
                            if ticks < 6 {
                                return Ok(false);
                            }
                            if wb.ui_font_select_open {
                                return Err(
                                    "editable font popup stayed open after scrolling".into()
                                );
                            }
                            let has_popup = cx
                                .windows()
                                .into_iter()
                                .any(|h| h.downcast::<DialogSelectPopupWindow>().is_some());
                            if has_popup {
                                return Err("editable font popup window stayed open".into());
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
                    Ok(Ok(false)) => {}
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
            if outcome
                .as_ref()
                .is_err_and(|e| e == "editable font popup scroll test timed out")
            {
                outcome = Err(format!(
                    "editable font popup scroll test timed out in phase {phase}"
                ));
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
        .expect("GUI result")
        .expect("editable font popup should close on outer scroll");
}

#[test]
#[ignore = "requires isolated X11, ImageMagick, and a window manager"]
fn font_dropdown_scrollbar_responds_to_wheel_and_thumb_drag() {
    use gpui::InputEvent;
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(30.0), px(30.0)),
                        size(px(1100.0), px(800.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut ticks = 0;
            let mut outcome = Err("font scrollbar timed out".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if (3..=6).contains(&phase) || phase == 51 || phase == 52 {
                    let popup = app.update(|cx| {
                        cx.windows()
                            .into_iter()
                            .find_map(|h| h.downcast::<DialogSelectPopupWindow>())
                    });
                    if let Some(popup) = popup {
                        let data = popup.update(app, |p, window, _| {
                            (
                                p.select_scroll.clone(),
                                window.bounds(),
                                window.viewport_size(),
                            )
                        });
                        let Ok((state, bounds, viewport_size)) = data else {
                            outcome = Err("popup unavailable".into());
                            break;
                        };
                        let sh = state.handle();
                        let max = f32::from(sh.max_offset().y);
                        if max <= 1.0 || state.track_bounds().is_none() {
                            continue;
                        }
                        let track = state.track_bounds().unwrap();
                        if phase == 3 {
                            // In the thumb's centre, foreground must differ from the empty track below it.
                            let geometry = create_scrollbar_geometry(
                                f32::from(track.size.height),
                                max,
                                f32::from(sh.offset().y),
                            );
                            let x = f32::from(bounds.origin.x + track.origin.x + px(5.0)).round()
                                as i32;
                            let y = f32::from(bounds.origin.y + track.origin.y).round() as i32;
                            let crop = format!(
                                "1x{}+{x}+{y}",
                                f32::from(track.size.height).round() as u32
                            );
                            let capture = std::process::Command::new("import")
                                .args(["-window", "root", "-crop", &crop, "-depth", "8", "rgb:-"])
                                .output();
                            let Ok(capture) = capture else {
                                outcome = Err("could not capture scrollbar".into());
                                break;
                            };
                            let sample = |i: usize| capture.stdout.get(i * 3..i * 3 + 3);
                            let thumb_y =
                                (geometry.thumb_start + geometry.thumb_size * 0.5).round() as usize;
                            let empty_y = (f32::from(track.size.height) - 4.0).round() as usize;
                            if !capture.status.success()
                                || sample(thumb_y).is_none()
                                || sample(thumb_y) == sample(empty_y)
                            {
                                outcome = Err("scrollbar thumb not visible".into());
                                break;
                            }
                            let r = app.update_window(popup.into(), |_, window, cx| {
                                window.dispatch_event(
                                    gpui::ScrollEvent {
                                        position: point(px(30.0), px(30.0)),
                                        delta: gpui::ScrollDelta::Lines(point(0.0, -3.0)),
                                        ..Default::default()
                                    }
                                    .to_platform_input(),
                                    cx,
                                );
                            });
                            if r.is_err() {
                                outcome = Err("wheel dispatch failed".into());
                                break;
                            }
                            phase = 4;
                        } else if phase == 4 {
                            if sh.offset().y >= px(-1.0) {
                                continue;
                            }
                            let g = create_scrollbar_geometry(
                                f32::from(track.size.height),
                                max,
                                f32::from(sh.offset().y),
                            );
                            let start = point(
                                track.origin.x + px(5.0),
                                track.origin.y + px(g.thumb_start + g.thumb_size / 2.0),
                            );
                            let x = f32::from(bounds.origin.x + start.x).round() as i32;
                            let y = f32::from(bounds.origin.y + start.y).round() as i32;
                            let end_y = f32::from(bounds.origin.y + track.bottom() - px(3.0))
                                .round() as i32;
                            let status = std::process::Command::new("xdotool")
                                .args([
                                    "mousemove",
                                    "--sync",
                                    &x.to_string(),
                                    &y.to_string(),
                                    "sleep",
                                    "0.15",
                                    "mousedown",
                                    "1",
                                    "sleep",
                                    "0.15",
                                    "mousemove",
                                    "--sync",
                                    &x.to_string(),
                                    &end_y.to_string(),
                                    "sleep",
                                    "0.15",
                                    "mouseup",
                                    "1",
                                ])
                                .status();
                            if !status.is_ok_and(|s| s.success()) {
                                outcome = Err("drag command failed".into());
                                break;
                            }
                            phase = 5;
                        } else if phase == 5 {
                            if f32::from(sh.offset().y) > -max + 4.0 {
                                continue;
                            }
                            let r = app.update_window(popup.into(), |_, window, _| {
                                physical_settings_click(
                                    window,
                                    Some(Bounds::new(
                                        point(track.origin.x, track.origin.y + px(1.0)),
                                        size(px(10.0), px(4.0)),
                                    )),
                                )
                            });
                            if !matches!(r, Ok(Ok(()))) {
                                outcome = Err("track click failed".into());
                                break;
                            }
                            phase = 51;
                        } else if phase == 51 {
                            if sh.offset().y < px(-2.0) {
                                continue;
                            }
                            let r = app.update_window(popup.into(), |_, window, _| {
                                physical_settings_click(
                                    window,
                                    Some(Bounds::new(
                                        point(track.origin.x, track.bottom() - px(5.0)),
                                        size(px(10.0), px(4.0)),
                                    )),
                                )
                            });
                            if !matches!(r, Ok(Ok(()))) {
                                outcome = Err("bottom track click failed".into());
                                break;
                            }
                            phase = 52;
                        } else if phase == 52 {
                            if f32::from(sh.offset().y) > -max + 4.0 {
                                continue;
                            }
                            let r = app.update_window(popup.into(), |_, window, _| {
                                physical_settings_click(
                                    window,
                                    Some(Bounds::new(
                                        point(px(20.0), viewport_size.height - px(23.0)),
                                        size(px(20.0), px(10.0)),
                                    )),
                                )
                            });
                            if !matches!(r, Ok(Ok(()))) {
                                outcome = Err("option click failed".into());
                                break;
                            }
                            phase = 6;
                        }
                    }
                    if phase != 6 {
                        continue;
                    }
                }
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 1;
                        }
                        1 => {
                            if let Some((_, dialog)) = wb.dialog_window {
                                dialog
                                    .update(cx, |dlg, _, dcx| {
                                        dlg.scroll_handle.set_offset(point(px(0.0), px(-170.0)));
                                        dcx.notify();
                                    })
                                    .map_err(|e| e.to_string())?;
                                phase = 2;
                            }
                        }
                        2 => {
                            ticks += 1;
                            if ticks >= 10 {
                                if let Some((_, dialog)) = wb.dialog_window {
                                    dialog
                                        .update(cx, |dlg, window, _| {
                                            physical_settings_click(
                                                window,
                                                dlg.ui_font_select_bounds.get().map(|mut b| {
                                                    b.origin.x += b.size.width - px(22.0);
                                                    b.size.width = px(20.0);
                                                    b
                                                }),
                                            )
                                        })
                                        .map_err(|e| e.to_string())??;
                                    phase = 3;
                                }
                            }
                        }
                        6 if !wb.ui_font_select_open => {
                            if wb.preferences_draft.ui_font.is_none() {
                                return Err("bottom option did not update font draft".into());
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
                    Ok(Ok(false)) => {}
                    Ok(Err(e)) => {
                        outcome = Err(format!("phase {phase}: {e}"));
                        break;
                    }
                    Err(e) => {
                        outcome = Err(e.to_string());
                        break;
                    }
                }
            }
            if outcome
                .as_ref()
                .is_err_and(|e| e == "font scrollbar timed out")
            {
                outcome = Err(format!("font scrollbar timed out at phase {phase}"));
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result.lock().unwrap().take().unwrap().unwrap();
}

#[test]
#[ignore = "requires isolated X11, a window manager and xdotool"]
fn editable_font_selects_save_cancel_clear_and_restore() {
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(30.0), px(30.0)),
                        size(px(1100.0), px(800.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut ticks = 0;
            let mut outcome = Err("timeout".to_owned());
            for _ in 0..300 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    let click = |wb: &Workbench,
                                 cx: &mut Context<Workbench>,
                                 target: u8|
                     -> Result<(), String> {
                        let (_, dialog) = wb.dialog_window.ok_or("missing settings window")?;
                        dialog
                            .update(cx, |dlg, window, _| {
                                let bounds = match target {
                                    0 => dlg.font_select_bounds.get(),
                                    1 => dlg.ui_font_select_bounds.get(),
                                    2 => dlg.preferences_save_bounds.get(),
                                    _ => dlg.preferences_cancel_bounds.get(),
                                };
                                // Left half of a select is its editable area, not its arrow.
                                let bounds = bounds.map(|mut b| {
                                    if target < 2 {
                                        b.size.width /= 2.0;
                                    }
                                    b
                                });
                                physical_settings_click(window, bounds)
                            })
                            .map_err(|e| e.to_string())?
                    };
                    let keys = |args: &[&str]| -> Result<(), String> {
                        let status = std::process::Command::new("xdotool")
                            .args(args)
                            .status()
                            .map_err(|e| e.to_string())?;
                        if status.success() {
                            Ok(())
                        } else {
                            Err(format!("xdotool failed: {status}"))
                        }
                    };
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            if wb.ui_font_size != 13 || wb.layout.font_size_px != 13.0 {
                                return Err("fresh default font sizes must both be 13".into());
                            }
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 1;
                        }
                        1 => {
                            if let Some((_, dialog)) = wb.dialog_window {
                                dialog
                                    .update(cx, |dlg, _, dcx| {
                                        dlg.scroll_handle.set_offset(point(px(0.0), px(-170.0)));
                                        dcx.notify();
                                    })
                                    .map_err(|e| e.to_string())?;
                                ticks = 0;
                                phase = 2;
                            }
                        }
                        2 => {
                            ticks += 1;
                            if ticks >= 10 {
                                click(wb, cx, 0)?;
                                phase = 3;
                            }
                        }
                        3 if wb.active_input == ActiveTextInput::TerminalFont => {
                            if wb.font_select_open {
                                return Err("text click opened popup".into());
                            }
                            keys(&["type", "--clearmodifiers", "DejaVu Sans Mono"])?;
                            phase = 4;
                        }
                        4 if wb.preferences_draft.terminal_font.as_deref()
                            == Some("DejaVu Sans Mono") =>
                        {
                            // Exercise Unicode clipboard paste, selection, and horizontal scrolling.
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                "中文字体 Very Long Family Name 012345678901234567890123456789"
                                    .to_owned(),
                            ));
                            keys(&["key", "ctrl+a", "ctrl+v"])?;
                            phase = 41;
                        }
                        41 if wb.preferences_draft.terminal_font.as_deref()
                            == Some(
                                "中文字体 Very Long Family Name 012345678901234567890123456789",
                            ) =>
                        {
                            ticks = 0;
                            phase = 42;
                        }
                        42 => {
                            ticks += 1;
                            if ticks >= 5 {
                                let offset = wb
                                    .text_viewports
                                    .borrow()
                                    .get(&ActiveTextInput::TerminalFont)
                                    .map(|v| v.offset())
                                    .unwrap_or(px(0.0));
                                if offset <= px(0.0) {
                                    return Err("long font name did not scroll to caret".into());
                                }
                                keys(&["key", "ctrl+a"])?;
                                keys(&["type", "--clearmodifiers", "Custom Terminal Family"])?;
                                phase = 5;
                            }
                        }
                        5 if wb.preferences_draft.terminal_font.as_deref()
                            == Some("Custom Terminal Family") =>
                        {
                            click(wb, cx, 1)?;
                            phase = 6;
                        }
                        6 if wb.active_input == ActiveTextInput::UiFont => {
                            if wb.ui_font_select_open {
                                return Err("UI text click opened popup".into());
                            }
                            keys(&["type", "--clearmodifiers", "Custom Interface Family"])?;
                            phase = 7;
                        }
                        7 if wb.preferences_draft.ui_font.as_deref()
                            == Some("Custom Interface Family") =>
                        {
                            if let Ok(path) = std::env::var("METROTERM_FONT_TEST_SCREENSHOT") {
                                let status = std::process::Command::new("import")
                                    .args(["-window", "root", &path])
                                    .status()
                                    .map_err(|e| e.to_string())?;
                                if !status.success() {
                                    return Err("screenshot failed".into());
                                }
                            }
                            if wb.ui_font.is_some() || wb.terminal_font.is_some() {
                                return Err("font applied before save".into());
                            }
                            click(wb, cx, 2)?;
                            phase = 8;
                        }
                        8 if wb.dialog_window.is_none() => {
                            if wb.terminal_font.as_deref() != Some("Custom Terminal Family")
                                || wb.ui_font.as_deref() != Some("Custom Interface Family")
                            {
                                return Err("typed fonts not applied".into());
                            }
                            let bytes =
                                std::fs::read(Workbench::settings_path().ok_or("missing path")?)
                                    .map_err(|e| e.to_string())?;
                            let saved: serde_json::Value =
                                serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                            if saved["terminal_font"] != "Custom Terminal Family"
                                || saved["ui_font"] != "Custom Interface Family"
                            {
                                return Err("typed fonts not persisted".into());
                            }
                            let wb2 = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, false, cx));
                            if wb2.read(cx).terminal_font.as_deref()
                                != Some("Custom Terminal Family")
                                || wb2.read(cx).ui_font.as_deref()
                                    != Some("Custom Interface Family")
                            {
                                return Err("typed fonts not restored".into());
                            }
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 9;
                        }
                        9 => {
                            if let Some((_, dialog)) = wb.dialog_window {
                                dialog
                                    .update(cx, |dlg, _, dcx| {
                                        dlg.scroll_handle.set_offset(point(px(0.0), px(-170.0)));
                                        dcx.notify();
                                    })
                                    .map_err(|e| e.to_string())?;
                                ticks = 0;
                                phase = 10;
                            }
                        }
                        10 => {
                            ticks += 1;
                            if ticks >= 10 {
                                click(wb, cx, 0)?;
                                phase = 11;
                            }
                        }
                        11 if wb.active_input == ActiveTextInput::TerminalFont => {
                            keys(&["key", "ctrl+a", "BackSpace"])?;
                            phase = 12;
                        }
                        12 if wb.preferences_draft.terminal_font.as_deref() == Some("") => {
                            click(wb, cx, 3)?;
                            phase = 13;
                        }
                        13 if wb.dialog_window.is_none() => {
                            if wb.terminal_font.as_deref() != Some("Custom Terminal Family") {
                                return Err("cancel changed font".into());
                            }
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 14;
                        }
                        14 => {
                            if let Some((_, dialog)) = wb.dialog_window {
                                dialog
                                    .update(cx, |dlg, _, dcx| {
                                        dlg.scroll_handle.set_offset(point(px(0.0), px(-170.0)));
                                        dcx.notify();
                                    })
                                    .map_err(|e| e.to_string())?;
                                ticks = 0;
                                phase = 15;
                            }
                        }
                        15 => {
                            ticks += 1;
                            if ticks >= 10 {
                                click(wb, cx, 0)?;
                                phase = 16;
                            }
                        }
                        16 if wb.active_input == ActiveTextInput::TerminalFont => {
                            keys(&["key", "ctrl+a", "BackSpace"])?;
                            phase = 17;
                        }
                        17 if wb.preferences_draft.terminal_font.as_deref() == Some("") => {
                            click(wb, cx, 1)?;
                            phase = 18;
                        }
                        18 if wb.active_input == ActiveTextInput::UiFont => {
                            keys(&["key", "ctrl+a", "BackSpace"])?;
                            phase = 19;
                        }
                        19 if wb.preferences_draft.ui_font.as_deref() == Some("") => {
                            click(wb, cx, 2)?;
                            phase = 20;
                        }
                        20 if wb.dialog_window.is_none() => {
                            if wb.terminal_font.is_some() || wb.ui_font.is_some() {
                                return Err("cleared fonts did not restore auto".into());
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
                    Ok(Ok(false)) => {}
                    Ok(Err(e)) => {
                        outcome = Err(format!("phase {phase}: {e}"));
                        break;
                    }
                    Err(e) => {
                        outcome = Err(format!("phase {phase}: {e}"));
                        break;
                    }
                }
            }
            *output.lock().unwrap() = Some(outcome.map_err(|e| format!("phase {phase}: {e}")));
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("result")
        .expect("editable font select GUI");
}

#[test]
#[ignore = "requires isolated X11, a window manager and xdotool"]
fn scrollback_number_wheel_edit_step_and_save() {
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(30.0), px(30.0)),
                        size(px(1100.0), px(800.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut ticks = 0;
            let mut outcome = Err("timeout".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    let number_text = |wb: &Workbench| {
                        wb.number_draft
                            .as_ref()
                            .filter(|d| d.field == "pref-scrollback")
                            .map(|d| d.text.clone())
                    };
                    let action = |wb: &Workbench,
                                  cx: &mut Context<Workbench>,
                                  button: &str|
                     -> Result<(), String> {
                        let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                        dialog
                            .update(cx, |dlg, window, _| {
                                let b = dlg
                                    .scrollback_number_bounds
                                    .get()
                                    .ok_or("missing scrollback bounds")?;
                                if b.top() < px(0.0) || b.bottom() > window.viewport_size().height {
                                    return Err(format!("scrollback control not visible: {b:?}"));
                                }
                                let p = window.bounds().origin + b.center();
                                let status = std::process::Command::new("xdotool")
                                    .args([
                                        "mousemove",
                                        "--sync",
                                        &f32::from(p.x).round().to_string(),
                                        &f32::from(p.y).round().to_string(),
                                        "click",
                                        button,
                                    ])
                                    .status()
                                    .map_err(|e| e.to_string())?;
                                if status.success() {
                                    Ok(())
                                } else {
                                    Err("xdotool click failed".into())
                                }
                            })
                            .map_err(|e| e.to_string())?
                    };
                    let keys = |args: &[&str]| -> Result<(), String> {
                        if std::process::Command::new("xdotool")
                            .args(args)
                            .status()
                            .map_err(|e| e.to_string())?
                            .success()
                        {
                            Ok(())
                        } else {
                            Err("xdotool key failed".into())
                        }
                    };
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 1;
                        }
                        1 => {
                            if let Some((_, dialog)) = wb.dialog_window {
                                dialog
                                    .update(cx, |dlg, _, dcx| {
                                        dlg.scroll_handle.set_offset(point(px(0.0), px(-400.0)));
                                        dcx.notify();
                                    })
                                    .map_err(|e| e.to_string())?;
                                ticks = 0;
                                phase = 2;
                            }
                        }
                        2 => {
                            ticks += 1;
                            if ticks >= 10 {
                                action(wb, cx, "4")?;
                                phase = 3;
                            }
                        }
                        3 => {
                            if wb.preferences_draft.scrollback_lines != 20_000
                                || wb.active_input
                                    == ActiveTextInput::NumberField("pref-scrollback")
                                || number_text(wb).is_some()
                            {
                                return Err("unfocused wheel changed or focused the number".into());
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, _, dcx| -> Result<(), String> {
                                    let offset = f32::from(dlg.scroll_handle.offset().y);
                                    if offset <= -399.0 {
                                        return Err(format!(
                                            "unfocused wheel did not scroll parent: {offset}"
                                        ));
                                    }
                                    dlg.scroll_handle.set_offset(point(px(0.0), px(-400.0)));
                                    dcx.notify();
                                    Ok(())
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 31;
                        }
                        31 => {
                            action(wb, cx, "1")?;
                            phase = 32;
                        }
                        32 if wb.active_input
                            == ActiveTextInput::NumberField("pref-scrollback") =>
                        {
                            action(wb, cx, "4")?;
                            phase = 33;
                        }
                        33 if wb.preferences_draft.scrollback_lines == 21_000 => {
                            if number_text(wb).as_deref() != Some("21000") {
                                return Err(format!(
                                    "focused wheel lost number: {:?}",
                                    number_text(wb)
                                ));
                            }
                            phase = 4;
                        }
                        4 if wb.active_input == ActiveTextInput::NumberField("pref-scrollback") => {
                            keys(&["key", "ctrl+a"])?;
                            keys(&["type", "--clearmodifiers", "54321"])?;
                            phase = 5;
                        }
                        5 if number_text(wb).as_deref() == Some("54321") => {
                            action(wb, cx, "5")?;
                            phase = 6;
                        }
                        6 if wb.preferences_draft.scrollback_lines == 53_321 => {
                            if number_text(wb).as_deref() != Some("53321") {
                                return Err("wheel lost edited value".into());
                            }
                            keys(&["key", "Up"])?;
                            phase = 7;
                        }
                        7 if number_text(wb).as_deref() == Some("54321") => {
                            keys(&["key", "Return"])?;
                            phase = 8;
                        }
                        8 if wb.active_input == ActiveTextInput::None => {
                            if wb.preferences_draft.scrollback_lines != 54_321 {
                                return Err("enter failed to commit".into());
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, window, _| {
                                    physical_settings_click(
                                        window,
                                        dlg.preferences_save_bounds.get(),
                                    )
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 9;
                        }
                        9 if wb.dialog_window.is_none() => {
                            if wb.scrollback_lines != 54_321 {
                                return Err("scrollback save failed".into());
                            }
                            let data =
                                std::fs::read(Workbench::settings_path().ok_or("missing path")?)
                                    .map_err(|e| e.to_string())?;
                            let v: serde_json::Value =
                                serde_json::from_slice(&data).map_err(|e| e.to_string())?;
                            if v["scrollback_lines"] != 54_321 {
                                return Err("scrollback persistence failed".into());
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
                    Ok(Ok(false)) => {}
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
            *output.lock().unwrap() = Some(outcome.map_err(|e| format!("phase {phase}: {e}")));
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("result")
        .expect("scrollback GUI");
}

#[test]
#[ignore = "requires isolated X11, a window manager, xdotool and ALSA null output"]
fn agent_sound_dropdown_preview_cancel_and_save() {
    use crate::shell::agent::AgentSound;
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(30.0), px(30.0)),
                        size(px(1100.0), px(800.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut ticks = 0;
            let mut outcome = Err("sound picker timed out".to_owned());
            for _ in 0..300 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 3 || phase == 9 {
                    let popup = app.update(|cx| {
                        cx.windows()
                            .into_iter()
                            .find_map(|h| h.downcast::<DialogSelectPopupWindow>())
                    });
                    if let Some(popup) = popup {
                        let click = app.update_window(popup.into(), |_, window, _| {
                            let y = 5.0
                                + 3.0 * metroterm_ui::METRO_SELECT_ROW_HEIGHT
                                + metroterm_ui::METRO_SELECT_ROW_HEIGHT / 2.0;
                            physical_settings_click(
                                window,
                                Some(Bounds::new(point(px(20.0), px(y)), size(px(4.0), px(4.0)))),
                            )
                        });
                        match click {
                            Ok(Ok(())) => phase = if phase == 3 { 4 } else { 10 },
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
                    continue;
                }
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.agent_sound = AgentSound::Ding;
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 1;
                        }
                        1 | 7 => {
                            ticks += 1;
                            if ticks == 2 {
                                let (_, dialog) =
                                    wb.dialog_window.ok_or("settings dialog missing")?;
                                dialog
                                    .update(cx, |dlg, _, dcx| {
                                        if let Some(b) = dlg.agent_sound_select_bounds.get() {
                                            let offset = dlg.scroll_handle.offset().y
                                                + dlg.scroll_handle.bounds().center().y
                                                - b.center().y;
                                            dlg.scroll_handle.set_offset(point(px(0.0), offset));
                                            dcx.notify();
                                        }
                                    })
                                    .map_err(|e| e.to_string())?;
                            }
                            if ticks < 10 {
                                return Ok(false);
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("settings dialog missing")?;
                            dialog
                                .update(cx, |dlg, window, _| {
                                    physical_settings_click(
                                        window,
                                        dlg.agent_sound_select_bounds.get(),
                                    )
                                })
                                .map_err(|e| e.to_string())??;
                            phase = if phase == 1 { 2 } else { 8 };
                        }
                        2 | 8 => {
                            let (_, dialog) = wb.dialog_window.ok_or("settings dialog missing")?;
                            if dialog
                                .update(cx, |dlg, _, _| dlg.agent_sound_select_open)
                                .map_err(|e| e.to_string())?
                            {
                                phase = if phase == 2 { 3 } else { 9 };
                            }
                        }
                        4 => {
                            let (_, dialog) = wb.dialog_window.ok_or("settings dialog missing")?;
                            if wb.preferences_draft.agent_sound != AgentSound::Marimba {
                                return Err("mouse selection did not update the draft".into());
                            }
                            if wb.agent_sound != AgentSound::Ding {
                                return Err("sound applied before save".into());
                            }
                            dialog
                                .update(cx, |dlg, window, _| {
                                    physical_settings_click(
                                        window,
                                        dlg.agent_sound_preview_bounds.get(),
                                    )
                                })
                                .map_err(|e| e.to_string())??;
                            ticks = 0;
                            phase = 5;
                        }
                        5 => {
                            ticks += 1;
                            if ticks < 15 {
                                return Ok(false);
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("settings dialog missing")?;
                            dialog
                                .update(cx, |dlg, window, _| -> Result<(), String> {
                                    if !dlg.agent_sound_error.is_empty() {
                                        return Err(format!(
                                            "preview error: {}",
                                            dlg.agent_sound_error
                                        ));
                                    }
                                    physical_settings_click(
                                        window,
                                        dlg.preferences_cancel_bounds.get(),
                                    )
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 6;
                        }
                        6 if wb.dialog_window.is_none() => {
                            if wb.agent_sound != AgentSound::Ding {
                                return Err("cancel changed live sound".into());
                            }
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            ticks = 0;
                            phase = 7;
                        }
                        10 => {
                            if wb.preferences_draft.agent_sound != AgentSound::Marimba {
                                return Err("second selection failed".into());
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("settings dialog missing")?;
                            dialog
                                .update(cx, |dlg, window, _| {
                                    physical_settings_click(
                                        window,
                                        dlg.preferences_save_bounds.get(),
                                    )
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 11;
                        }
                        11 if wb.dialog_window.is_none() => {
                            if wb.agent_sound != AgentSound::Marimba {
                                return Err("saved sound not applied".into());
                            }
                            let path =
                                Workbench::settings_path().ok_or("missing persistence path")?;
                            let data = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
                            let json: serde_json::Value =
                                serde_json::from_str(&data).map_err(|e| e.to_string())?;
                            if json["agent_sound"] != "marimba" {
                                return Err("sound not persisted".into());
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
                    Ok(Ok(false)) => {}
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
            if outcome
                .as_ref()
                .is_err_and(|e| e == "sound picker timed out")
            {
                outcome = Err(format!("sound picker timed out at phase {phase}"));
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
        .expect("GUI result missing")
        .expect("sound picker failed");
}

#[test]
#[ignore = "requires isolated X11, a window manager and xdotool"]
fn window_opacity_preview_cancel_save_and_ligatures_switch() {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let output = Arc::new(Mutex::new(None::<Result<(), String>>));
    let result = output.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(30.0), px(30.0)),
                        size(px(1100.0), px(800.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut ticks = 0;
            let mut old_ligatures = false;
            let mut outcome = Err("opacity and switch GUI timed out".to_owned());
            for _ in 0..220 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    let opacity_property = || -> Result<u32, String> {
                        let id = match HasWindowHandle::window_handle(window)
                            .map_err(|e| e.to_string())?
                            .as_raw()
                        {
                            RawWindowHandle::Xcb(h) => h.window.get(),
                            RawWindowHandle::Xlib(h) => h.window as u32,
                            _ => return Err("not X11".into()),
                        };
                        let (conn, _) = x11rb::connect(None).map_err(|e| e.to_string())?;
                        let atom = conn
                            .intern_atom(false, b"_NET_WM_WINDOW_OPACITY")
                            .map_err(|e| e.to_string())?
                            .reply()
                            .map_err(|e| e.to_string())?
                            .atom;
                        let reply = conn
                            .get_property(false, id, atom, AtomEnum::CARDINAL, 0, 1)
                            .map_err(|e| e.to_string())?
                            .reply()
                            .map_err(|e| e.to_string())?;
                        reply
                            .value32()
                            .and_then(|mut v| v.next())
                            .ok_or("missing opacity property".into())
                    };
                    let click = |w: &Window, p: gpui::Point<Pixels>| -> Result<(), String> {
                        let p = w.bounds().origin + p;
                        if std::process::Command::new("xdotool")
                            .args([
                                "mousemove",
                                "--sync",
                                &f32::from(p.x).round().to_string(),
                                &f32::from(p.y).round().to_string(),
                                "click",
                                "1",
                            ])
                            .status()
                            .map_err(|e| e.to_string())?
                            .success()
                        {
                            Ok(())
                        } else {
                            Err("xdotool failed".into())
                        }
                    };
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            if !wb.window_opacity_supported {
                                return Err("X11 opacity not detected".into());
                            }
                            old_ligatures = wb.font_ligatures;
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 1;
                        }
                        1 => {
                            ticks += 1;
                            if ticks < 10 {
                                return Ok(false);
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, _, dcx| {
                                    dlg.scroll_handle.set_offset(point(px(0.0), px(-160.0)));
                                    dcx.notify();
                                })
                                .map_err(|e| e.to_string())?;
                            phase = 2;
                        }
                        2 => {
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, w, _| -> Result<(), String> {
                                    let b = dlg
                                        .opacity_slider_bounds
                                        .get()
                                        .ok_or("slider bounds unavailable")?;
                                    let viewport = dlg.scroll_handle.bounds();
                                    if !viewport.contains(&b.center()) {
                                        return Err(format!(
                                            "slider outside viewport: {b:?} {viewport:?}"
                                        ));
                                    }
                                    click(w, b.center())
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 3;
                        }
                        3 => {
                            if wb.preferences_draft.window_opacity != 65 || wb.window_opacity != 100
                            {
                                return Err(format!(
                                    "preview changed saved state: {} / {}",
                                    wb.preferences_draft.window_opacity, wb.window_opacity
                                ));
                            }
                            if opacity_property()? != (u64::from(u32::MAX) * 65 / 100) as u32 {
                                return Ok(false);
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, w, _| -> Result<(), String> {
                                    let b =
                                        dlg.opacity_slider_bounds.get().ok_or("slider missing")?;
                                    let p = w.bounds().origin + b.center();
                                    let status = std::process::Command::new("xdotool")
                                        .args([
                                            "mousemove",
                                            "--sync",
                                            &f32::from(p.x).round().to_string(),
                                            &f32::from(p.y).round().to_string(),
                                            "mousedown",
                                            "1",
                                        ])
                                        .status()
                                        .map_err(|e| e.to_string())?;
                                    if status.success() {
                                        Ok(())
                                    } else {
                                        Err("slider mousedown failed".into())
                                    }
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 31;
                        }
                        31 => {
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, w, _| -> Result<(), String> {
                                    if !dlg.opacity_slider_dragging {
                                        return Err("slider drag did not start".into());
                                    }
                                    let b =
                                        dlg.opacity_slider_bounds.get().ok_or("slider missing")?;
                                    let p =
                                        w.bounds().origin + point(b.left() + px(5.0), b.center().y);
                                    let status = std::process::Command::new("xdotool")
                                        .args([
                                            "mousemove",
                                            "--sync",
                                            &f32::from(p.x).round().to_string(),
                                            &f32::from(p.y).round().to_string(),
                                        ])
                                        .status()
                                        .map_err(|e| e.to_string())?;
                                    if status.success() {
                                        Ok(())
                                    } else {
                                        Err("slider move failed".into())
                                    }
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 32;
                        }
                        32 => {
                            if wb.preferences_draft.window_opacity != 30 {
                                return Err(format!(
                                    "drag did not update opacity: {}",
                                    wb.preferences_draft.window_opacity
                                ));
                            }
                            if opacity_property()? != (u64::from(u32::MAX) * 30 / 100) as u32 {
                                return Ok(false);
                            }
                            let status = std::process::Command::new("xdotool")
                                .args(["mouseup", "1"])
                                .status()
                                .map_err(|e| e.to_string())?;
                            if !status.success() {
                                return Err("slider mouseup failed".into());
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, w, _| {
                                    physical_settings_click(w, dlg.preferences_cancel_bounds.get())
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 4;
                        }
                        4 if wb.dialog_window.is_none() => {
                            if opacity_property()? != u32::MAX {
                                return Ok(false);
                            }
                            if wb.window_opacity != 100 {
                                return Err("cancel saved opacity".into());
                            }
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            ticks = 0;
                            phase = 5;
                        }
                        5 => {
                            ticks += 1;
                            if ticks < 10 {
                                return Ok(false);
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, _, dcx| {
                                    dlg.scroll_handle.set_offset(point(px(0.0), px(-160.0)));
                                    dcx.notify();
                                })
                                .map_err(|e| e.to_string())?;
                            phase = 6;
                        }
                        6 => {
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, w, _| -> Result<(), String> {
                                    let b = dlg
                                        .opacity_slider_bounds
                                        .get()
                                        .ok_or("slider bounds unavailable")?;
                                    click(w, point(b.left() + px(5.0), b.center().y))
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 7;
                        }
                        7 => {
                            if wb.preferences_draft.window_opacity != 30 {
                                return Err("slider minimum incorrect".into());
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, _, dcx| {
                                    dlg.scroll_handle.set_offset(point(px(0.0), px(-600.0)));
                                    dcx.notify();
                                })
                                .map_err(|e| e.to_string())?;
                            phase = 8;
                        }
                        8 => {
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, w, _| -> Result<(), String> {
                                    let b = dlg
                                        .ligatures_switch_bounds
                                        .get()
                                        .ok_or("switch bounds unavailable")?;
                                    if !dlg.scroll_handle.bounds().contains(&b.center()) {
                                        return Err(format!("switch outside viewport {b:?}"));
                                    }
                                    if b.size != size(px(43.0), px(30.0)) {
                                        return Err(format!(
                                            "incorrect padded switch hit area: {b:?}"
                                        ));
                                    }
                                    // The surrounding 6px padding is also clickable.
                                    click(w, point(b.left() + px(3.0), b.center().y))
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 9;
                        }
                        9 => {
                            if wb.preferences_draft.ligatures == old_ligatures
                                || wb.font_ligatures != old_ligatures
                            {
                                return Err("switch did not toggle draft only".into());
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("missing settings")?;
                            dialog
                                .update(cx, |dlg, w, _| {
                                    physical_settings_click(w, dlg.preferences_save_bounds.get())
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 10;
                        }
                        10 if wb.dialog_window.is_none() => {
                            if wb.window_opacity != 30 || wb.font_ligatures == old_ligatures {
                                return Err("save did not apply opacity or switch".into());
                            }
                            if opacity_property()? != (u64::from(u32::MAX) * 30 / 100) as u32 {
                                return Ok(false);
                            }
                            let data = std::fs::read(
                                Workbench::settings_path().ok_or("missing persistence path")?,
                            )
                            .map_err(|e| e.to_string())?;
                            let v: serde_json::Value =
                                serde_json::from_slice(&data).map_err(|e| e.to_string())?;
                            if v["window_opacity"] != 30 || v["font_ligatures"] != !old_ligatures {
                                return Err("opacity or ligatures not persisted".into());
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
                    Ok(Ok(false)) => {}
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
            *output.lock().unwrap() = Some(outcome.map_err(|e| format!("phase {phase}: {e}")));
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("result")
        .expect("opacity and switch");
}

#[test]
#[ignore = "requires isolated X11 and real local PTY"]
fn modal_stack_blocks_lower_windows_and_restores_settings_draft() {
    use gpui::{InputEvent, Keystroke};
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let main = app
            .open_window(
                WindowOptions {
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut settings = None;
            let mut about = None;
            let mut outcome = Err("modal stack timeout".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if matches!(phase, 3 | 4 | 6 | 8) {
                    let target = if phase == 3 || phase == 6 {
                        settings
                    } else if phase == 4 {
                        about
                    } else {
                        app.update(|cx| {
                            cx.windows()
                                .into_iter()
                                .find_map(|w| {
                                    w.downcast::<crate::shell::dialogs::confirm::NativeCloseConfirmation>()
                                })
                                .map(Into::into)
                        })
                    };
                    if let Some(target) = target {
                        app.update_window(target, |_, window, cx| {
                            window.dispatch_event(
                                KeyDownEvent {
                                    keystroke: Keystroke::parse("escape").unwrap(),
                                    is_held: false,
                                    prefer_character_input: false,
                                }
                                .to_platform_input(),
                                cx,
                            );
                        })
                        .map_err(|e| e.to_string())
                        .unwrap();
                        phase += 1;
                    }
                    continue;
                }
                let step = main.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.open_modal_window(ActiveModal::Settings, cx);
                            phase = 1;
                        }
                        1 if wb.dialog_window.is_some() => {
                            settings = wb.dialog_window.map(|(_, h)| h.into());
                            wb.preferences_draft.ui_font_size = 15;
                            wb.open_modal_window(ActiveModal::About, cx);
                            phase = 2;
                        }
                        2 if wb
                            .dialog_window
                            .is_some_and(|(m, _)| m == ActiveModal::About) =>
                        {
                            about = wb.dialog_window.map(|(_, h)| h.into());
                            if wb.suspended_dialogs.len() != 1 {
                                return Err("settings was not suspended".into());
                            }
                            phase = 3;
                        }
                        5 if wb.layout.active_modal == Some(ActiveModal::Settings) => {
                            if wb.preferences_draft.ui_font_size != 15
                                || !wb.suspended_dialogs.is_empty()
                            {
                                return Err("draft was lost on restore".into());
                            }
                            wb.request_exit(window, cx);
                            phase = 6;
                        }
                        7 if wb.native_confirmation_open => {
                            if wb.layout.active_modal != Some(ActiveModal::Settings) {
                                return Err("lower settings was closed".into());
                            }
                            phase = 8;
                        }
                        9 if wb.window_dialog.is_none() => {
                            if wb.layout.active_modal != Some(ActiveModal::Settings)
                                || wb.preferences_draft.ui_font_size != 15
                            {
                                return Err("cancel exit did not restore settings".into());
                            }
                            wb.close_modal_window(cx);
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
                    Ok(Ok(false)) => {}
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
            *output.lock().unwrap() = Some(outcome.map_err(|e| format!("phase {phase}: {e}")));
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .expect("modal stack regression");
}
