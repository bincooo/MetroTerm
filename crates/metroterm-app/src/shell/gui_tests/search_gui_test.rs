//! X11 key-dispatch regression with a real local PTY and search across scrollback.
use super::*;
use gpui::{InputEvent, Keystroke};
use std::sync::{Arc, Mutex};

fn key(window: &mut Window, cx: &mut App, name: &'static str, character: Option<&str>) {
    let mut keystroke = Keystroke::parse(name).expect("test keystroke");
    keystroke.key_char = character.map(str::to_owned);
    window.dispatch_event(
        KeyDownEvent {
            keystroke,
            is_held: false,
            prefer_character_input: false,
        }
        .to_platform_input(),
        cx,
    );
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn search_keys_navigate_real_scrollback_and_close() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        crate::actions::register_keybindings(app);
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0),px(30.0)),size(px(1100.0),px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut selected = None;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let view = handle.update(app, |wb, _, _| wb.tabs.first().map(|tab| tab.primary_view.clone())).unwrap().expect("terminal tab");
                let step = app.update_window(handle.into(), |_, window, cx| -> Result<bool,String> {
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            view.read(cx).session.send_raw(b"for i in $(seq 1 80); do printf '\\156\\145\\145\\144\\154\\145\\n'; done; printf 'GUI_END_MARKER\\n'\n".to_vec());
                            phase = 1;
                        }
                        1 if view.read(cx).snapshot.rows.iter().any(|r| r.text.contains("GUI_END_MARKER")) => {
                            let focus = view.read(cx).focus_handle.clone();
                            window.focus(&focus, cx);
                            key(window, cx, "ctrl-f", None);
                            phase = 2;
                        }
                        2 => {
                            if !view.read(cx).find_open { return Err("Ctrl+F did not open search".into()); }
                            for c in ["n", "e", "e", "d", "l", "e"] { key(window, cx, c, Some(c)); }
                            phase = 3;
                        }
                        3 if view.read(cx).snapshot.search.query.as_ref() == "needle" && !view.read(cx).snapshot.search.pending => {
                            let search = &view.read(cx).snapshot.search;
                            if search.total != 80 { return Err(format!("expected 80 matches: {search:?}")); }
                            selected = search.selected;
                            key(window, cx, "shift-enter", None);
                            phase = 4;
                        }
                        4 if view.read(cx).snapshot.search.selected != selected => {
                            key(window, cx, "escape", None);
                            phase = 5;
                        }
                        5 if !view.read(cx).find_open && view.read(cx).snapshot.search.query.is_empty() => {
                            key(window, cx, "ctrl-f", None);
                            key(window, cx, "ctrl-a", None);
                            view.update(cx, |v, vcx| {
                                gpui::EntityInputHandler::replace_text_in_range(v, None, "猫", window, vcx);
                            });
                            phase = 6;
                        }
                        6 if view.read(cx).snapshot.search.query.as_ref() == "猫" && !view.read(cx).snapshot.search.pending => {
                            if view.read(cx).find_query != "猫" || view.read(cx).snapshot.search.total != 0 {
                                return Err("IME query was not searched".into());
                            }
                            key(window, cx, "escape", None);
                            phase = 7;
                        }
                        7 if !view.read(cx).find_open && view.read(cx).snapshot.search.query.is_empty() => {
                            view.read(cx).session.shutdown();
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(format!("phase {phase}: {e}")); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("search GUI regression");
}

#[test]
#[ignore = "requires isolated X11, a local shell and the mock URL opener"]
fn terminal_links_require_control_click_and_only_open_web_targets() {
    let log = std::path::PathBuf::from(
        std::env::var("METROTERM_TEST_LINK_LOG").expect("mock opener log"),
    );
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        crate::actions::register_keybindings(app);
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0),px(30.0)),size(px(1100.0),px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut down_position = None;
            let mut down_revision = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let view = handle.update(app, |wb, _, _| wb.tabs.first().map(|tab| tab.primary_view.clone())).unwrap().expect("terminal tab");
                let step = app.update_window(handle.into(), |_, window, cx| -> Result<bool,String> {
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            view.read(cx).session.send_raw(b"printf '\\033]8;;https://example.test/safe\\033\\\\LINKSAFE\\033]8;;\\033\\\\\\n'\n".to_vec());
                            phase = 1;
                        }
                        1 => {
                            let view_ref = view.read(cx);
                            let target = view_ref.snapshot.rows.iter().enumerate().find_map(|(r,row)| row.cells.iter().find(|c| c.hyperlink.as_deref() == Some("https://example.test/safe")).map(|c| (c.col, r as u16)));
                            if let Some((col,row)) = target && let Some(position) = view_ref.viewport_cell_center(col,row) {
                                window.dispatch_event(gpui::MouseMoveEvent { position, pressed_button: None, modifiers: Default::default() }.to_platform_input(), cx);
                                window.dispatch_event(MouseDownEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                                window.dispatch_event(MouseUpEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                                phase = 2;
                            }
                        }
                        2 => {
                            if log.exists() { return Err("plain click opened a URL".into()); }
                            let view_ref = view.read(cx);
                            let target = view_ref.snapshot.rows.iter().enumerate().find_map(|(r,row)| row.cells.iter().find(|c| c.hyperlink.as_deref() == Some("https://example.test/safe")).map(|c| (c.col, r as u16)));
                            if let Some((col,row)) = target && let Some(position) = view_ref.viewport_cell_center(col,row) {
                                let mods = gpui::Modifiers { control: true, ..Default::default() };
                                down_revision = view_ref.snapshot.revision;
                                down_position = Some(position);
                                window.dispatch_event(MouseDownEvent { button: MouseButton::Left, position, modifiers: mods, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                                view.read(cx).session.send_raw(b"printf 'UNRELATED_OUTPUT_AFTER_LINK\\n'\n".to_vec());
                                phase = 3;
                            }
                        }
                        3 if view.read(cx).snapshot.revision != down_revision && view.read(cx).snapshot.rows.iter().any(|row| row.text.contains("UNRELATED_OUTPUT_AFTER_LINK")) => {
                            let position = down_position.expect("mouse-down position");
                            let mods = gpui::Modifiers { control: true, ..Default::default() };
                            window.dispatch_event(MouseUpEvent { button: MouseButton::Left, position, modifiers: mods, click_count: 1 }.to_platform_input(), cx);
                            phase = 4;
                        }
                        4 if log.exists() => {
                            let opened = std::fs::read_to_string(&log).map_err(|e| e.to_string())?;
                            if opened.trim() != "https://example.test/safe" { return Err(format!("unexpected opened URI: {opened:?}")); }
                            view.read(cx).session.shutdown();
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(format!("phase {phase}: {e}")); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("link GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn keyword_menu_updates_existing_and_new_terminal_views() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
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
            let mut phase = 0;
            let mut highlighted_pixels = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..100 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if !wb.tabs.is_empty()
                            && wb.tabs[0].primary_view.read(cx).session.is_alive() =>
                        {
                            if !wb.layout.highlight_keywords
                                || !wb.tabs[0].primary_view.read(cx).highlight_keywords
                            {
                                return Err("highlight default not enabled".into());
                            }
                            wb.tabs[0].primary_view.read(cx).session.send_raw(
                                b"printf 'ERROR ERROR ERROR ERROR ERROR ERROR ERROR ERROR ERROR ERROR ERROR ERROR \\033[31mERROR\\033[0m warning\\n'\n".to_vec(),
                            );
                            phase = 1;
                        }
                        1 if wb.tabs[0]
                            .primary_view
                            .read(cx)
                            .snapshot
                            .rows
                            .iter()
                            .any(|r| r.text.contains("ERROR")) =>
                        { phase = 2; }
                        2..=4 => { phase += 1; }
                        5 => {
                            highlighted_pixels = keyword_test_pink_pixels()?;
                            if highlighted_pixels < 50 { return Err(format!("keyword color not painted: {highlighted_pixels}")); }
                            wb.execute_top_menu_code(28, window, cx);
                            if wb.layout.highlight_keywords
                                || wb.tabs[0].primary_view.read(cx).highlight_keywords
                            {
                                return Err("menu failed to disable highlight".into());
                            }
                            phase = 6;
                        }
                        6..=8 => { phase += 1; }
                        9 => {
                            let disabled_pixels = keyword_test_pink_pixels()?;
                            if disabled_pixels + 40 >= highlighted_pixels { return Err(format!("keyword color remains after disabling: on={highlighted_pixels} off={disabled_pixels}")); }
                            wb.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
                            if wb.tabs.len() < 2
                                || wb.tabs[1].primary_view.read(cx).highlight_keywords
                            {
                                return Err("new tab ignored disabled setting".into());
                            }
                            phase = 10;
                        }
                        10 => {
                            wb.execute_top_menu_code(28, window, cx);
                            if !wb.layout.highlight_keywords
                                || wb
                                    .tabs
                                    .iter()
                                    .any(|t| !t.primary_view.read(cx).highlight_keywords)
                            {
                                return Err("menu failed to enable all tabs".into());
                            }
                            wb.execute_top_menu_code(28, window, cx);
                            phase = 11;
                        }
                        11 => {
                            let saved = Workbench::persistence_path()
                                .and_then(|path| std::fs::read_to_string(path).ok())
                                .is_some_and(|text| text.contains("\"highlight_keywords\": false"));
                            if saved {
                                for tab in &wb.tabs { tab.primary_view.read(cx).session.shutdown(); }
                                return Ok(true);
                            }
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
        .expect("highlight menu GUI");
}

#[test]
#[ignore = "requires isolated X11 and saved settings from keyword menu test"]
fn keyword_setting_is_restored_in_new_process() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    show: true,
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut outcome = Err("timed out waiting for restored session".to_owned());
            for _ in 0..100 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    if wb.tabs.is_empty()
                        || !wb
                            .tabs
                            .iter()
                            .all(|t| t.primary_view.read(cx).session.is_alive())
                    {
                        return Ok(false);
                    }
                    if wb.layout.highlight_keywords
                        || wb
                            .tabs
                            .iter()
                            .any(|t| t.primary_view.read(cx).highlight_keywords)
                    {
                        return Err("disabled highlighting was not restored to every tab".into());
                    }
                    for tab in &wb.tabs {
                        tab.primary_view.read(cx).session.shutdown();
                    }
                    Ok(true)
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
        .expect("highlight restart GUI");
}

fn keyword_test_pink_pixels() -> Result<usize, String> {
    let capture = std::process::Command::new("import")
        .args(["-window", "root", "-depth", "8", "rgb:-"])
        .output()
        .map_err(|e| e.to_string())?;
    if !capture.status.success() {
        return Err("X11 capture failed".into());
    }
    Ok(capture
        .stdout
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|p| p[0] > 220 && p[1] < 80 && p[2] > 75 && p[2] < 150)
        .count())
}

fn image_test_screen_counts() -> Result<(usize, usize), String> {
    let capture = std::process::Command::new("import")
        .args(["-window", "root", "-depth", "8", "rgb:-"])
        .output()
        .map_err(|e| e.to_string())?;
    if !capture.status.success() {
        return Err(format!(
            "X11 capture failed: {}",
            String::from_utf8_lossy(&capture.stderr)
        ));
    }
    let mut red = 0;
    let mut green = 0;
    for pixel in capture.stdout.as_chunks::<3>().0 {
        if pixel[0] > 240 && pixel[1] < 20 && pixel[2] < 20 {
            red += 1;
        }
        if pixel[0] < 20 && pixel[1] > 240 && pixel[2] < 20 {
            green += 1;
        }
    }
    Ok((red, green))
}

#[test]
#[ignore = "requires isolated X11, ImageMagick import, and a local shell"]
fn real_pty_sixel_and_iterm_images_are_painted() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0), px(30.0)), size(px(1100.0), px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    let view = &wb.tabs[0].primary_view;
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            let command = format!("printf '\\033]1337;File=inline=1;width=40px;height=40px;preserveAspectRatio=0:{PNG}\\007\\n'; printf '\\033P0;1q#1;2;0;100;0{}\\033\\\\\\n'; printf '\\033P0;1q#1{}\\033\\\\\\n'\n", "!40~-".repeat(6), "!40~-".repeat(6));
                            view.read(cx).session.send_raw(command.into_bytes());
                            phase = 1;
                        }
                        1 if view.read(cx).snapshot.images.len() >= 3 => {
                            let green_images = view.read(cx).snapshot.images.iter().filter(|image| image.pixels.bgra.starts_with(&[0, 255, 0, 255])).count();
                            if green_images < 2 { return Err(format!("shared SIXEL palette did not carry green to next image: {green_images}")); }
                            phase = 2;
                        }
                        2..=5 => { phase += 1; }
                        6 => {
                            let (red, green) = image_test_screen_counts()?;
                            if red < 200 || green < 200 { return Err(format!("screen did not paint both images: red={red} green={green}")); }
                            view.read(cx).session.send_raw(b"printf '\\033[2J\\033[HAFTER_IMAGE_CLEAR\\n'\n".to_vec());
                            phase = 7;
                        }
                        7 if view.read(cx).snapshot.images.is_empty() && view.read(cx).snapshot.rows.iter().any(|row| row.text.contains("AFTER_IMAGE_CLEAR")) => { phase = 8; }
                        8..=11 => { phase += 1; }
                        12 => {
                            let (red, green) = image_test_screen_counts()?;
                            if red >= 200 || green >= 200 { return Err(format!("cleared images still painted: red={red} green={green}")); }
                            view.read(cx).session.shutdown();
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(format!("phase {phase}: {e}")); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("image GUI");
}

#[test]
#[ignore = "requires isolated X11, ImageMagick import, and a local shell"]
fn real_pty_sixel_display_mode_is_fixed_to_screen_origin() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0), px(30.0)), size(px(1100.0), px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    let view = &wb.tabs[0].primary_view;
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            let command = format!("printf '\\033[2J\\033[5;10H\\033[?80h\\033P0;1q#1;2;0;100;0{}\\033\\\\\\033[?80lZ\\n'\n", "!40~-".repeat(6));
                            view.read(cx).session.send_raw(command.into_bytes());
                            phase = 1;
                        }
                        1 => {
                            let snapshot = &view.read(cx).snapshot;
                            if let Some(image) = snapshot.images.first() {
                                if (image.viewport_col, image.viewport_row) != (0, 0) {
                                    return Err(format!("display mode placement was {},{}", image.viewport_col, image.viewport_row));
                                }
                                let z = snapshot.rows.get(4).and_then(|row| row.cells.iter().find(|c| c.col == 9).map(|c| (row, c)));
                                if let Some((row, cell)) = z && row.text.get(cell.byte_range.clone()) == Some("Z") { phase = 2; }
                            }
                        }
                        2..=5 => { phase += 1; }
                        6 => {
                            let (_, green) = image_test_screen_counts()?;
                            if green < 200 { return Err(format!("fixed-origin image not painted: green={green}")); }
                            view.read(cx).session.shutdown();
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(format!("phase {phase}: {e}")); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("SIXEL display-mode GUI");
}

#[test]
#[ignore = "requires isolated X11, ImageMagick import, and a local shell"]
fn real_pty_kitty_png_and_rgba_are_painted_and_deleted() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0), px(30.0)), size(px(1100.0), px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    let view = &wb.tabs[0].primary_view;
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            let command = format!("printf '\\033[2J\\033[H\\033_Ga=T,i=71,f=100,c=5,r=2,C=1,q=2;{PNG}\\033\\\\\\033[4;1H\\033_Ga=T,i=72,f=32,s=1,v=1,c=5,r=2,C=1,q=2;AAD//w==\\033\\\\\\n'\n");
                            view.read(cx).session.send_raw(command.into_bytes());
                            phase = 1;
                        }
                        1 if view.read(cx).snapshot.images.len() >= 2 => { phase = 2; }
                        2..=5 => { phase += 1; }
                        6 => {
                            let capture = std::process::Command::new("import").args(["-window", "root", "-depth", "8", "rgb:-"]).output().map_err(|e| e.to_string())?;
                            if !capture.status.success() { return Err("X11 capture failed".into()); }
                            let pixels = capture.stdout.as_chunks::<3>().0;
                            let red = pixels.iter().filter(|p| p[0] > 240 && p[1] < 20 && p[2] < 20).count();
                            let blue = pixels.iter().filter(|p| p[0] < 20 && p[1] < 20 && p[2] > 240).count();
                            if red < 200 || blue < 200 { return Err(format!("Kitty pixels missing: red={red} blue={blue} placements={:?}", view.read(cx).snapshot.images)); }
                            view.read(cx).session.send_raw(b"printf '\\033_Ga=f,i=71,f=32,s=1,v=1,z=2000,q=2;AP8A/w==\\033\\\\\\033_Ga=a,i=71,r=1,z=100,s=3,v=1,q=2\\033\\\\\\n'\n".to_vec());
                            phase = 7;
                        }
                        7 if view.read(cx).snapshot.images.iter().any(|p| p.pixels.bgra.starts_with(&[0,255,0,255])) => { phase = 8; }
                        8..=9 => { phase += 1; }
                        10 => {
                            let (_, green) = image_test_screen_counts()?;
                            if green < 200 { return Err(format!("Kitty animation frame not painted: green={green}")); }
                            view.read(cx).session.send_raw(b"printf '\\033_Ga=d,d=A,q=2\\033\\\\KITTY_CLEARED\\n'\n".to_vec());
                            phase = 11;
                        }
                        11 if view.read(cx).snapshot.images.is_empty() && view.read(cx).snapshot.rows.iter().any(|row| row.text.contains("KITTY_CLEARED")) => {
                            view.read(cx).session.shutdown();
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(format!("phase {phase}: {e}")); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("Kitty image GUI");
}

#[test]
#[ignore = "requires isolated X11, ImageMagick import, and a local shell"]
fn real_pty_static_kitty_coordinate_delete_is_painted() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0), px(30.0)), size(px(1100.0), px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    let view = &wb.tabs[0].primary_view;
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            let command = format!("printf '\\033[2J\\033[H\\033_Ga=T,i=71,f=100,c=5,r=2,C=1,q=2;{PNG}\\033\\\\\\033[4;1H\\033_Ga=T,i=72,f=32,s=1,v=1,c=5,r=2,C=1,q=2;AAD//w==\\033\\\\\\n'\n");
                            view.read(cx).session.send_raw(command.into_bytes());
                            phase = 1;
                        }
                        1 if view.read(cx).snapshot.images.len() >= 2 => { phase = 2; }
                        2..=5 => { phase += 1; }
                        6 => {
                            let capture = std::process::Command::new("import").args(["-window", "root", "-depth", "8", "rgb:-"]).output().map_err(|e| e.to_string())?;
                            if !capture.status.success() { return Err("X11 capture failed".into()); }
                            let pixels = capture.stdout.as_chunks::<3>().0;
                            let red = pixels.iter().filter(|p| p[0] > 240 && p[1] < 20 && p[2] < 20).count();
                            let blue = pixels.iter().filter(|p| p[0] < 20 && p[1] < 20 && p[2] > 240).count();
                            if red < 200 || blue < 200 { return Err(format!("Kitty pixels missing: red={red} blue={blue} placements={:?}", view.read(cx).snapshot.images)); }
                            view.read(cx).session.send_raw(b"printf '\\033_Ga=d,d=P,x=1,y=1,q=2\\033\\\\KITTY_ONE_DELETED\\n'\n".to_vec());
                            phase = 7;
                        }
                        7 if view.read(cx).snapshot.images.len() == 1 && view.read(cx).snapshot.rows.iter().any(|row| row.text.contains("KITTY_ONE_DELETED")) => { phase = 8; }
                        8..=11 => { phase += 1; }
                        12 => {
                            let capture = std::process::Command::new("import").args(["-window", "root", "-depth", "8", "rgb:-"]).output().map_err(|e| e.to_string())?;
                            if !capture.status.success() { return Err("X11 capture failed".into()); }
                            let pixels = capture.stdout.as_chunks::<3>().0;
                            let red = pixels.iter().filter(|p| p[0] > 240 && p[1] < 20 && p[2] < 20).count();
                            let blue = pixels.iter().filter(|p| p[0] < 20 && p[1] < 20 && p[2] > 240).count();
                            if red >= 200 || blue < 200 { return Err(format!("coordinate deletion pixels incorrect: red={red} blue={blue}")); }
                            view.read(cx).session.send_raw(b"printf '\\033_Ga=d,d=A,q=2\\033\\\\KITTY_ALL_DELETED\\n'\n".to_vec());
                            phase = 13;
                        }
                        13 if view.read(cx).snapshot.images.is_empty() && view.read(cx).snapshot.rows.iter().any(|row| row.text.contains("KITTY_ALL_DELETED")) => {
                            view.read(cx).session.shutdown();
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(format!("phase {phase}: {e}")); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("Kitty image GUI");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn file_drop_pastes_quoted_paths_into_real_pty() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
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
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let view = handle
                    .update(app, |wb, _, _| {
                        wb.tabs.first().map(|tab| tab.primary_view.clone())
                    })
                    .unwrap()
                    .expect("terminal tab");
                let step =
                    app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                        match phase {
                            0 if view.read(cx).session.is_alive()
                                && view.read(cx).viewport_cell_center(1, 1).is_some() =>
                            {
                                // The command doesn't contain either full expected output line, so terminal echo cannot satisfy the assertion.
                                view.read(cx).session.send_raw(b"for p in ".to_vec());
                                phase = 1;
                            }
                            1 => {
                                let position = view
                                    .read(cx)
                                    .viewport_cell_center(2, 2)
                                    .ok_or("no terminal canvas")?;
                                let paths = gpui::ExternalPaths(
                                    [
                                        std::path::PathBuf::from("/tmp/a b"),
                                        std::path::PathBuf::from("/tmp/o'brien"),
                                    ]
                                    .into_iter()
                                    .collect(),
                                );
                                window.dispatch_event(
                                    gpui::FileDropEvent::Entered { position, paths }
                                        .to_platform_input(),
                                    cx,
                                );
                                window.dispatch_event(
                                    gpui::FileDropEvent::Submit { position }.to_platform_input(),
                                    cx,
                                );
                                view.read(cx).session.send_raw(
                                    b"; do printf 'DRO%s:<%s>\\n' P_RESULT \"$p\"; done\n".to_vec(),
                                );
                                phase = 2;
                            }
                            2 => {
                                let snap = &view.read(cx).snapshot;
                                let text = snap
                                    .rows
                                    .iter()
                                    .map(|row| row.text.as_ref())
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                if text.contains("DROP_RESULT:</tmp/a b>")
                                    && text.contains("DROP_RESULT:</tmp/o'brien>")
                                {
                                    view.read(cx).session.shutdown();
                                    return Ok(true);
                                }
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("terminal file-drop GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn enter_reconnects_an_exited_local_pty() {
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
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let view = handle
                    .update(app, |wb, _, _| {
                        wb.tabs.first().map(|tab| tab.primary_view.clone())
                    })
                    .unwrap()
                    .expect("terminal tab");
                let step =
                    app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                        match phase {
                            0 if view.read(cx).session.is_alive() => {
                                view.read(cx).session.send_raw(b"exit\n".to_vec());
                                phase = 1;
                            }
                            1 if view.read(cx).session.runtime_state()
                                == metroterm_session::SessionRuntimeState::Disconnected =>
                            {
                                window.focus(&view.read(cx).focus_handle.clone(), cx);
                                key(window, cx, "enter", None);
                                phase = 2;
                            }
                            2 if view.read(cx).session.is_alive() => {
                                view.read(cx)
                                    .session
                                    .send_raw(b"printf 'RECO%s\\n' NNECTED_MARKER\n".to_vec());
                                phase = 3;
                            }
                            3 if view
                                .read(cx)
                                .snapshot
                                .rows
                                .iter()
                                .any(|r| r.text.contains("RECONNECTED_MARKER")) =>
                            {
                                view.read(cx).session.shutdown();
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("PTY Enter reconnect regression");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn clear_scrollback_shortcut_preserves_live_screen() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        crate::actions::register_keybindings(app);
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0), px(30.0)), size(px(1100.0), px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let view = handle.update(app, |wb, _, _| wb.tabs.first().map(|tab| tab.primary_view.clone())).unwrap().expect("terminal tab");
                let step = app.update_window(handle.into(), |_, window, cx| -> Result<bool,String> {
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            view.read(cx).session.send_raw(b"for i in $(seq 1 120); do printf 'HISTORY_LINE_%s\\n' \"$i\"; done; printf 'CLEAR_%s\\n' TEST_MARKER\n".to_vec());
                            phase = 1;
                        }
                        1 if view.read(cx).snapshot.scrollbar.total_rows > view.read(cx).snapshot.scrollbar.viewport_rows && view.read(cx).snapshot.rows.iter().any(|r| r.text.contains("CLEAR_TEST_MARKER")) => {
                            window.focus(&view.read(cx).focus_handle.clone(), cx);
                            key(window, cx, "ctrl-shift-l", None);
                            phase = 2;
                        }
                        2 if view.read(cx).snapshot.scrollbar.total_rows == view.read(cx).snapshot.scrollbar.viewport_rows => {
                            if !view.read(cx).snapshot.rows.iter().any(|r| r.text.contains("CLEAR_TEST_MARKER")) { return Err("clear erased visible screen".into()); }
                            view.read(cx).session.send_raw(b"printf 'STILL_%s\\n' ALIVE_MARKER\n".to_vec());
                            phase = 3;
                        }
                        3 if view.read(cx).snapshot.rows.iter().any(|r| r.text.contains("STILL_ALIVE_MARKER")) => {
                            view.read(cx).session.shutdown();
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(format!("phase {phase}: {e}")); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("clear scrollback GUI regression");
}

#[test]
#[ignore = "requires isolated X11, Python 3 and a local shell"]
fn fullscreen_pty_receives_keyboard_ime_paste_and_mouse() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        crate::actions::register_keybindings(app);
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0), px(30.0)), size(px(1100.0), px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let script = r#"python3 - <<'PY'
import os,select,termios,tty,time
fd=os.open('/dev/tty',os.O_RDWR)
old=termios.tcgetattr(fd)
try:
 tty.setraw(fd)
 os.write(fd,b'\x1b[?1049h\x1b[?1h\x1b[?2004h\x1b[?1000h\x1b[?1006h'+b'TUI_'+b'READY')
 data=b''
 deadline=time.monotonic()+6
 while time.monotonic()<deadline and b'\x1b[<2;3;3m' not in data:
  if select.select([fd],[],[],0.1)[0]: data+=os.read(fd,1024)
 ok=(b'\x1bOA' in data and bytes.fromhex('e78cab') in data and b'\x1b[200~paste\nvalueignored\x1b[201~' in data and b'\x1b[<0;3;3M' in data and b'\x1b[<0;3;3m' in data and b'\x1b[<2;3;3M' in data and b'\x1b[<2;3;3m' in data)
finally:
 os.write(fd,b'\x1b[?1006l\x1b[?1000l\x1b[?2004l\x1b[?1l\x1b[?1049l')
 termios.tcsetattr(fd,termios.TCSADRAIN,old)
 os.close(fd)
print(('TUI_'+'INPUT_'+'OK') if ok else ('TUI_'+'INPUT_'+'FAIL:'+data.hex()))
PY
"#;
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let view = handle.update(app, |wb, _, _| wb.tabs.first().map(|tab| tab.primary_view.clone())).unwrap().expect("terminal tab");
                let step = app.update_window(handle.into(), |_, window, cx| -> Result<bool,String> {
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            view.read(cx).session.send_raw(script.as_bytes().to_vec());
                            phase = 1;
                        }
                        1 if view.read(cx).snapshot.modes.alternate_screen && view.read(cx).snapshot.modes.bracketed_paste && view.read(cx).snapshot.modes.mouse_reporting && view.read(cx).snapshot.rows.iter().any(|r| r.text.contains("TUI_READY")) => {
                            window.focus(&view.read(cx).focus_handle.clone(), cx);
                            key(window, cx, "up", None);
                            view.update(cx, |v, vcx| {
                                v.selection_anchor = Some((0,0));
                                v.selection_head = Some((3,0));
                                gpui::EntityInputHandler::replace_text_in_range(v, None, "猫", window, vcx);
                            });
                            if view.read(cx).selection_anchor.is_some() || view.read(cx).selection_head.is_some() { return Err("IME left stale selection".into()); }
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string("paste\nvalue\x1b[201~ignored".to_owned()));
                            key(window, cx, "ctrl-shift-v", None);
                            let position = view.read(cx).viewport_cell_center(2,2).ok_or("no terminal canvas")?;
                            window.dispatch_event(MouseDownEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                            window.dispatch_event(MouseUpEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                            window.dispatch_event(MouseDownEvent { button: MouseButton::Right, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                            window.dispatch_event(MouseUpEvent { button: MouseButton::Right, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                            phase = 2;
                        }
                        2 => {
                            let text = view.read(cx).snapshot.rows.iter().map(|r| r.text.as_ref()).collect::<Vec<_>>().join("\n");
                            if text.contains("TUI_INPUT_FAIL:") { return Err(text); }
                            if text.contains("TUI_INPUT_OK") {
                                view.read(cx).session.shutdown();
                                return Ok(true);
                            }
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(format!("phase {phase}: {e}")); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("full-screen input GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn terminal_context_menu_copies_the_clicked_line() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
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
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 2 {
                    let popup = app.update(|cx| {
                        cx.windows()
                            .into_iter()
                            .find_map(|h| h.downcast::<WorkbenchNativePopupWindow>())
                    });
                    if let Some(popup) = popup {
                        let required = handle
                            .update(app, |_, window, _| terminal_text_context_width(window))
                            .expect("parent context width");
                        let actual = app
                            .update_window(popup.into(), |_, window, _| {
                                f32::from(window.bounds().size.width)
                            })
                            .expect("popup bounds");
                        if actual + 0.5 < required + 2.0 * metroterm_ui::METRO_COMPACT_SHADOW_INSET
                        {
                            outcome = Err(format!(
                                "terminal menu is too narrow: {actual} < {required} plus shadow"
                            ));
                            break;
                        }
                        let clicked = app.update_window(popup.into(), |_, window, cx| {
                            let inset = metroterm_ui::METRO_COMPACT_SHADOW_INSET;
                            let position = point(
                                px(inset + 30.0),
                                px(inset
                                    + MENU_PANEL_PADDING
                                    + 3.0 * metroterm_ui::METRO_MENU_ROW_HEIGHT
                                    + 13.0),
                            );
                            window.dispatch_event(
                                MouseDownEvent {
                                    button: MouseButton::Left,
                                    position,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                            window.dispatch_event(
                                MouseUpEvent {
                                    button: MouseButton::Left,
                                    position,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if clicked.is_ok() {
                            phase = 3;
                        }
                    }
                    continue;
                }
                let view = handle
                    .update(app, |wb, _, _| {
                        wb.tabs.first().map(|tab| tab.primary_view.clone())
                    })
                    .unwrap()
                    .expect("terminal tab");
                let step =
                    app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                        match phase {
                            0 if view.read(cx).session.is_alive() => {
                                view.read(cx)
                                    .session
                                    .send_raw(b"printf 'CTX_%s\\n' LINE_MARKER\n".to_vec());
                                phase = 1;
                            }
                            1 => {
                                let found = view
                                    .read(cx)
                                    .snapshot
                                    .rows
                                    .iter()
                                    .enumerate()
                                    .find(|(_, r)| r.text.trim_end() == "CTX_LINE_MARKER")
                                    .map(|(i, _)| i as u16);
                                if let Some(row) = found
                                    && let Some(position) =
                                        view.read(cx).viewport_cell_center(2, row)
                                {
                                    window.dispatch_event(
                                        MouseDownEvent {
                                            button: MouseButton::Right,
                                            position,
                                            click_count: 1,
                                            ..Default::default()
                                        }
                                        .to_platform_input(),
                                        cx,
                                    );
                                    window.dispatch_event(
                                        MouseUpEvent {
                                            button: MouseButton::Right,
                                            position,
                                            click_count: 1,
                                            ..Default::default()
                                        }
                                        .to_platform_input(),
                                        cx,
                                    );
                                    phase = 2;
                                }
                            }
                            3 if cx.read_from_clipboard().and_then(|v| v.text()).as_deref()
                                == Some("CTX_LINE_MARKER") =>
                            {
                                view.read(cx).session.shutdown();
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("terminal context GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn context_select_all_copies_scrollback_and_survives_scroll() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        crate::actions::register_keybindings(app);
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0), px(30.0)), size(px(1100.0), px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                if phase == 6 {
                    let checked = handle.update(app, |wb, window, cx| {
                        let view = wb.tabs[0].primary_view.clone();
                        let before_lock = wb.sender.buffer.clone();
                        wb.terminal_context_target = Some(wb.tabs[0].id.clone());
                        wb.lock_view = Some(LockView::Locked);
                        wb.handle_terminal_text_context_action(5, window, cx);
                        let lock_rejected = wb.sender.buffer == before_lock;
                        wb.lock_view = None;
                        let old = std::mem::replace(&mut wb.sender.buffer, "x".repeat(1024 * 1024));
                        wb.append_terminal_selection_to_sender(&view, cx);
                        let rejected = lock_rejected && wb.sender.buffer.len() == 1024 * 1024 && wb.status_message == tr("Selection was not added: Sender limit is 1 MiB.");
                        wb.sender.buffer = old;
                        if rejected { view.read(cx).session.scroll(metroterm_vt::ScrollCommand::Top); }
                        rejected
                    }).unwrap();
                    if !checked { outcome = Err("Sender size limit did not reject selection".into()); break; }
                    phase = 7;
                    continue;
                }
                if phase == 2 || phase == 8 {
                    let popup = app.update(|cx| cx.windows().into_iter().find_map(|h| h.downcast::<WorkbenchNativePopupWindow>()));
                    if let Some(popup) = popup {
                        let clicked = app.update_window(popup.into(), |_, window, cx| {
                            let inset = metroterm_ui::METRO_COMPACT_SHADOW_INSET;
                            let position = point(px(inset + 30.0), px(inset + MENU_PANEL_PADDING + (if phase == 2 { 4.0 } else { 7.0 }) * metroterm_ui::METRO_MENU_ROW_HEIGHT + (if phase == 2 { 0.0 } else { 2.0 * MENU_SEPARATOR_HEIGHT }) + 13.0));
                            window.dispatch_event(MouseDownEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                            window.dispatch_event(MouseUpEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                        });
                        if clicked.is_ok() { phase = if phase == 2 { 3 } else { 9 }; }
                    }
                    continue;
                }
                let (view, sender_text) = handle.update(app, |wb, _, _| (wb.tabs.first().map(|tab| tab.primary_view.clone()), wb.sender.buffer.clone())).unwrap();
                let view = view.expect("terminal tab");
                let step = app.update_window(handle.into(), |_, window, cx| -> Result<bool,String> {
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            view.read(cx).session.send_raw(b"printf 'FIRST_%s\\n' HIST_MARKER; for i in $(seq 1 120); do printf 'line_%s\\n' \"$i\"; done; printf 'LAST_%s\\n' SCREEN_MARKER\n".to_vec());
                            phase = 1;
                        }
                        1 if view.read(cx).snapshot.scrollbar.total_rows > view.read(cx).snapshot.scrollbar.viewport_rows && view.read(cx).snapshot.rows.iter().any(|r| r.text.contains("LAST_SCREEN_MARKER")) => {
                            let position = view.read(cx).viewport_cell_center(2,2).ok_or("no canvas")?;
                            window.dispatch_event(MouseDownEvent { button: MouseButton::Right, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                            window.dispatch_event(MouseUpEvent { button: MouseButton::Right, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                            phase = 2;
                        }
                        3 => {
                            if let Some(text) = view.read(cx).selected_text() {
                                if !text.contains("FIRST_HIST_MARKER") || !text.contains("LAST_SCREEN_MARKER") { return Err("select all omitted retained history or screen".into()); }
                                window.focus(&view.read(cx).focus_handle.clone(), cx);
                                key(window, cx, "ctrl-shift-c", None);
                                phase = 4;
                            }
                        }
                        4 => {
                            if let Some(text) = cx.read_from_clipboard().and_then(|v| v.text()) && text.contains("FIRST_HIST_MARKER") && text.contains("LAST_SCREEN_MARKER") {
                                key(window, cx, "ctrl-alt-shift-d", None);
                                phase = 5;
                            }
                        }
                        5 if sender_text.contains("FIRST_HIST_MARKER") && sender_text.contains("LAST_SCREEN_MARKER") => {
                            let position = view.read(cx).viewport_cell_center(2,2).ok_or("no canvas")?;
                            window.dispatch_event(MouseDownEvent { button: MouseButton::Right, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                            window.dispatch_event(MouseUpEvent { button: MouseButton::Right, position, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                            phase = 8;
                        }
                        9 if sender_text.matches("FIRST_HIST_MARKER").count() >= 2 && sender_text.matches("LAST_SCREEN_MARKER").count() >= 2 => { phase = 6; }
                        7 if view.read(cx).snapshot.scrollbar.offset == 0 => {
                            let v = view.read(cx);
                            let text = v.selected_text().ok_or("scroll cleared select all")?;
                            if !text.contains("FIRST_HIST_MARKER") || !text.contains("LAST_SCREEN_MARKER") {
                                return Err("scroll changed the selected all-buffer text".into());
                            }
                            let expected = Some(((0, 0), (v.snapshot.size.cols - 1, v.snapshot.size.rows - 1)));
                            if v.visible_selection() != expected { return Err("select-all highlight did not follow viewport".into()); }
                            v.session.shutdown();
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(format!("phase {phase}: {e}")); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("select-all GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn select_all_respects_cancellation_and_alternate_screen() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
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
            let mut phase = 0;
            let mut ticks = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let view = handle
                    .update(app, |wb, _, _| {
                        wb.tabs.first().map(|tab| tab.primary_view.clone())
                    })
                    .unwrap()
                    .expect("terminal tab");
                let step =
                    app.update_window(handle.into(), |_, _window, cx| -> Result<bool, String> {
                        match phase {
                            0 if view.read(cx).session.is_alive() => {
                                view.read(cx)
                                    .session
                                    .send_raw(b"printf 'PRIMARY_%s\\n' PRIVATE_MARKER\n".to_vec());
                                phase = 1;
                            }
                            1 if view
                                .read(cx)
                                .snapshot
                                .rows
                                .iter()
                                .any(|r| r.text.contains("PRIMARY_PRIVATE_MARKER")) =>
                            {
                                view.update(cx, |v, vcx| {
                                    v.select_all_retained(vcx);
                                    v.clear_selection();
                                });
                                phase = 2;
                            }
                            2 => {
                                ticks += 1;
                                if view.read(cx).selected_text().is_some() {
                                    return Err("cancelled capture restored selection".into());
                                }
                                if ticks == 5 {
                                    view.read(cx).session.send_raw(
                                        b"printf '\\033[?1049hALT_%s' ONLY_MARKER\n".to_vec(),
                                    );
                                    phase = 3;
                                }
                            }
                            3 if view.read(cx).snapshot.modes.alternate_screen
                                && view
                                    .read(cx)
                                    .snapshot
                                    .rows
                                    .iter()
                                    .any(|r| r.text.contains("ALT_ONLY_MARKER")) =>
                            {
                                view.update(cx, |v, vcx| v.select_all_retained(vcx));
                                phase = 4;
                            }
                            4 => {
                                if let Some(text) = view.read(cx).selected_text() {
                                    if !text.contains("ALT_ONLY_MARKER")
                                        || text.contains("PRIMARY_PRIVATE_MARKER")
                                    {
                                        return Err(
                                            "alternate-screen selection leaked primary history"
                                                .into(),
                                        );
                                    }
                                    view.read(cx).session.shutdown();
                                    return Ok(true);
                                }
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("selection cancellation/alternate GUI regression");
}

#[test]
#[ignore = "requires isolated X11, less and a local shell"]
fn real_less_supports_fullscreen_navigation_and_exit() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        crate::actions::register_keybindings(app);
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0), px(30.0)), size(px(1100.0), px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let view = handle.update(app, |wb, _, _| wb.tabs.first().map(|tab| tab.primary_view.clone())).unwrap().expect("terminal tab");
                let step = app.update_window(handle.into(), |_, window, cx| -> Result<bool,String> {
                    let snapshot = &view.read(cx).snapshot;
                    let text = snapshot.rows.iter().map(|r| r.text.as_ref()).collect::<Vec<_>>().join("\n");
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            view.read(cx).session.send_raw(b"(printf 'LESS_%s\\n' BEGIN; for i in $(seq 1 140); do printf 'record_%s\\n' \"$i\"; done; printf 'LESS_%s\\n' END) | TERM=xterm-256color less; printf 'LESS_%s\\n' DONE\n".to_vec());
                            phase = 1;
                        }
                        1 if snapshot.modes.alternate_screen && text.contains("LESS_BEGIN") => {
                            window.focus(&view.read(cx).focus_handle.clone(), cx);
                            key(window, cx, "shift-g", Some("G"));
                            phase = 2;
                        }
                        2 if snapshot.modes.alternate_screen && text.contains("LESS_END") => {
                            key(window, cx, "q", Some("q"));
                            phase = 3;
                        }
                        3 if !snapshot.modes.alternate_screen && text.contains("LESS_DONE") => {
                            view.read(cx).session.shutdown();
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(format!("phase {phase}: {e}")); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("less GUI regression");
}

#[test]
#[ignore = "requires isolated X11, Python 3 and a local shell"]
fn context_actions_paste_selection_find_and_clear() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0),px(30.0)),size(px(1100.0),px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let script = r#"python3 - <<'PY'
import os, select, termios, tty, time
fd=os.open('/dev/tty', os.O_RDWR); old=termios.tcgetattr(fd); data=b''
try:
 tty.setraw(fd); os.write(fd,b'\r\nMENU_SELECTED\r\n')
 deadline=time.monotonic()+7
 while time.monotonic()<deadline and b'MENU_SELECTED' not in data:
  if select.select([fd],[],[],0.1)[0]: data+=os.read(fd,1024)
finally:
 termios.tcsetattr(fd,termios.TCSADRAIN,old); os.close(fd)
print(('MENU_'+'PASTE_OK') if b'CLIPBOARD_VALUE' in data and b'MENU_SELECTED' in data else ('MENU_'+'PASTE_FAIL:'+data.hex()))
PY
"#;
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let step = handle.update(app, |wb, window, cx| -> Result<bool,String> {
                    let view = wb.tabs[0].primary_view.clone();
                    let snapshot = &view.read(cx).snapshot;
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            view.read(cx).session.send_raw(script.as_bytes().to_vec()); phase=1;
                        }
                        1 => {
                            if let Some(row) = snapshot.rows.iter().position(|row| row.text.trim() == "MENU_SELECTED") {
                                view.update(cx, |v, _| {v.selection_anchor=Some((0,row as u16)); v.selection_head=Some((12,row as u16));});
                                if view.read(cx).selected_text().as_deref() != Some("MENU_SELECTED") { return Err("wrong selected text".into()); }
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string("CLIPBOARD_VALUE".into()));
                                let target = wb.tabs[0].id.clone();
                                wb.terminal_context_target=Some(target.clone());
                                wb.handle_terminal_text_context_action(1, window, cx);
                                wb.terminal_context_target=Some(target.clone());
                                wb.handle_terminal_text_context_action(2, window, cx);
                                wb.terminal_context_target=Some(target.clone());
                                wb.handle_terminal_text_context_action(6, window, cx);
                                if !view.read(cx).find_open { return Err("Find did not open".into()); }
                                wb.terminal_context_target=Some(target);
                                wb.handle_terminal_text_context_action(6, window, cx);
                                if view.read(cx).find_open { return Err("Find did not close".into()); }
                                phase=2;
                            }
                        }
                        2 => {
                            let text=snapshot.rows.iter().map(|r|r.text.as_ref()).collect::<Vec<_>>().join("\n");
                            if text.contains("MENU_PASTE_FAIL:") {return Err(text);}
                            if text.contains("MENU_PASTE_OK") {
                                wb.terminal_context_target=Some(wb.tabs[0].id.clone());
                                wb.handle_terminal_text_context_action(7, window, cx);
                                if view.read(cx).has_selection() { return Err("clear did not clear selection".into()); }
                                phase=3;
                            }
                        }
                        3 if view.read(cx).snapshot.scrollbar.total_rows == view.read(cx).snapshot.scrollbar.viewport_rows => {
                            view.read(cx).session.shutdown(); return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => {outcome=Ok(());break;}, Ok(Ok(false))=>{}, Ok(Err(e))=>{outcome=Err(format!("phase {phase}: {e}"));break;}, Err(e)=>{outcome=Err(e.to_string());break;} }
            }
            *output.lock().unwrap()=Some(outcome); app.update(|app|app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("context actions GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn terminal_fallback_menu_stays_on_screen_and_handles_clicks() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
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
            let mut phase = 0;
            let mut origin = (0.0_f32, 0.0_f32);
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 1 || phase == 2 {
                    if phase == 2 {
                        let ok = handle
                            .update(app, |wb, _, cx| {
                                wb.active_popover == Some(FloatingPopover::TerminalTextContext)
                                    && cx.read_from_clipboard().and_then(|v| v.text()).as_deref()
                                        == Some("unchanged")
                            })
                            .unwrap();
                        if !ok {
                            outcome = Err("disabled copy changed clipboard or closed menu".into());
                            break;
                        }
                    }
                    let row = if phase == 1 { 0.0 } else { 5.0 };
                    let position = point(
                        px(origin.0 + 30.0),
                        px(origin.1
                            + MENU_PANEL_PADDING
                            + row * metroterm_ui::METRO_MENU_ROW_HEIGHT
                            + 13.0),
                    );
                    let event = app.update_window(handle.into(), |_, window, cx| {
                        window.dispatch_event(
                            MouseDownEvent {
                                button: MouseButton::Left,
                                position,
                                click_count: 1,
                                ..Default::default()
                            }
                            .to_platform_input(),
                            cx,
                        );
                        window.dispatch_event(
                            MouseUpEvent {
                                button: MouseButton::Left,
                                position,
                                click_count: 1,
                                ..Default::default()
                            }
                            .to_platform_input(),
                            cx,
                        );
                    });
                    if let Err(e) = event {
                        outcome = Err(e.to_string());
                        break;
                    }
                    phase += 1;
                    continue;
                }
                let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    let view = wb.tabs[0].primary_view.clone();
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            let shadow = crate::shell::WINDOW_SHADOW_INSET;
                            let tiling = match window.window_decorations() {
                                Decorations::Client { tiling }
                                    if !window.is_maximized() && !window.is_fullscreen() =>
                                {
                                    tiling
                                }
                                _ => Tiling::tiled(),
                            };
                            let left = if tiling.left { 0.0 } else { shadow };
                            let right = if tiling.right { 0.0 } else { shadow };
                            let top = if tiling.top { 0.0 } else { shadow };
                            let bottom = if tiling.bottom { 0.0 } else { shadow };
                            let width =
                                (window.bounds().size.width / px(1.0) - left - right).max(1.0);
                            let height =
                                (window.bounds().size.height / px(1.0) - top - bottom).max(1.0);
                            origin = (
                                left + width - terminal_text_context_width(window),
                                top + height - terminal_text_context_height(),
                            );
                            wb.terminal_context_pos = (left + width - 2.0, top + height - 2.0);
                            wb.terminal_context_target = Some(wb.tabs[0].id.clone());
                            view.update(cx, |v, _| {
                                v.clear_selection();
                                v.context_line = Some("FALLBACK_LINE".into());
                            });
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                "unchanged".into(),
                            ));
                            wb.native_workbench_popup_open = false;
                            wb.active_popover = Some(FloatingPopover::TerminalTextContext);
                            cx.notify();
                            phase = 1;
                        }
                        3 if view.read(cx).find_open && wb.active_popover.is_none() => {
                            view.read(cx).session.shutdown();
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("fallback menu GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn terminal_fallback_menu_scrolls_in_short_window() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(30.0), px(30.0)),
                        size(px(800.0), px(170.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut origin = (0.0_f32, 0.0_f32);
            let mut height = 0.0_f32;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 1 {
                    let p = point(px(origin.0 + 40.0), px(origin.1 + height / 2.0));
                    let r = app.update_window(handle.into(), |_, window, cx| {
                        window.dispatch_event(
                            gpui::ScrollEvent {
                                position: p,
                                delta: gpui::ScrollDelta::Lines(point(0.0, -20.0)),
                                ..Default::default()
                            }
                            .to_platform_input(),
                            cx,
                        );
                    });
                    if let Err(e) = r {
                        outcome = Err(e.to_string());
                        break;
                    }
                    phase = 2;
                    continue;
                }
                if phase == 2 {
                    let p = point(px(origin.0 + 40.0), px(origin.1 + height - 17.0));
                    let r = app.update_window(handle.into(), |_, window, cx| {
                        window.dispatch_event(
                            MouseDownEvent {
                                button: MouseButton::Left,
                                position: p,
                                click_count: 1,
                                ..Default::default()
                            }
                            .to_platform_input(),
                            cx,
                        );
                        window.dispatch_event(
                            MouseUpEvent {
                                button: MouseButton::Left,
                                position: p,
                                click_count: 1,
                                ..Default::default()
                            }
                            .to_platform_input(),
                            cx,
                        );
                    });
                    if let Err(e) = r {
                        outcome = Err(e.to_string());
                        break;
                    }
                    phase = 3;
                    continue;
                }
                let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    let view = wb.tabs[0].primary_view.clone();
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            let shadow = crate::shell::WINDOW_SHADOW_INSET;
                            let tiling = match window.window_decorations() {
                                Decorations::Client { tiling }
                                    if !window.is_maximized() && !window.is_fullscreen() =>
                                {
                                    tiling
                                }
                                _ => Tiling::tiled(),
                            };
                            let left = if tiling.left { 0.0 } else { shadow };
                            let top = if tiling.top { 0.0 } else { shadow };
                            let bottom = if tiling.bottom { 0.0 } else { shadow };
                            height =
                                (window.bounds().size.height / px(1.0) - top - bottom).max(1.0);
                            if height >= terminal_text_context_height() {
                                return Err(format!("window not short enough: {height}"));
                            }
                            origin = (left, top);
                            wb.terminal_context_pos = (left, top);
                            wb.terminal_context_target = Some(wb.tabs[0].id.clone());
                            view.update(cx, |v, _| v.picked_abs_line = Some(42));
                            wb.native_workbench_popup_open = false;
                            wb.active_popover = Some(FloatingPopover::TerminalTextContext);
                            cx.notify();
                            phase = 1;
                        }
                        3 if wb.active_popover.is_none() && wb.tabs.len() == 2 => {
                            if wb.terminal_split.is_none() {
                                return Err("bottom split action did not create a split".into());
                            }
                            for tab in &wb.tabs {
                                tab.primary_view.read(cx).session.shutdown();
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("short fallback menu GUI regression");
}

#[test]
#[ignore = "requires isolated X11, Python 3 and a local shell"]
fn context_copy_line_captures_wrapping_beyond_viewport() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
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
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 2 {
                    let popup = app.update(|cx| {
                        cx.windows()
                            .into_iter()
                            .find_map(|h| h.downcast::<WorkbenchNativePopupWindow>())
                    });
                    if let Some(popup) = popup {
                        let r = app.update_window(popup.into(), |_, window, cx| {
                            let position = point(
                                px(metroterm_ui::METRO_COMPACT_SHADOW_INSET + 30.0),
                                px(metroterm_ui::METRO_COMPACT_SHADOW_INSET
                                    + MENU_PANEL_PADDING
                                    + 3.0 * metroterm_ui::METRO_MENU_ROW_HEIGHT
                                    + 13.0),
                            );
                            window.dispatch_event(
                                MouseDownEvent {
                                    button: MouseButton::Left,
                                    position,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                            window.dispatch_event(
                                MouseUpEvent {
                                    button: MouseButton::Left,
                                    position,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if r.is_ok() {
                            phase = 3;
                        }
                    }
                    continue;
                }
                let view = handle
                    .update(app, |wb, _, _| {
                        wb.tabs.first().map(|t| t.primary_view.clone())
                    })
                    .unwrap()
                    .expect("terminal tab");
                let step =
                    app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                        match phase {
                            0 if view.read(cx).session.is_alive() => {
                                view.read(cx).session.send_raw(
                                    b"python3 -c 'print(\"XSTART\"+\"x\"*6000+\"YEND\")'\n"
                                        .to_vec(),
                                );
                                phase = 1;
                            }
                            1 => {
                                if let Some(row) = view
                                    .read(cx)
                                    .snapshot
                                    .rows
                                    .iter()
                                    .position(|r| r.text.contains("YEND"))
                                {
                                    let position = view
                                        .read(cx)
                                        .viewport_cell_center(2, row as u16)
                                        .ok_or("no canvas")?;
                                    window.dispatch_event(
                                        MouseDownEvent {
                                            button: MouseButton::Right,
                                            position,
                                            click_count: 1,
                                            ..Default::default()
                                        }
                                        .to_platform_input(),
                                        cx,
                                    );
                                    window.dispatch_event(
                                        MouseUpEvent {
                                            button: MouseButton::Right,
                                            position,
                                            click_count: 1,
                                            ..Default::default()
                                        }
                                        .to_platform_input(),
                                        cx,
                                    );
                                    phase = 2;
                                }
                            }
                            3 => {
                                if let Some(text) = cx.read_from_clipboard().and_then(|v| v.text())
                                    && text.starts_with("XSTART")
                                    && text.ends_with("YEND")
                                {
                                    if text != format!("XSTART{}YEND", "x".repeat(6000)) {
                                        return Err(format!("wrong wrapped length {}", text.len()));
                                    }
                                    view.read(cx).session.shutdown();
                                    return Ok(true);
                                }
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI test result")
        .expect("wrapped context line GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn terminal_context_duplicate_and_split_target_the_clicked_session() {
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
                        size(px(1100.0), px(720.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut target = String::new();
            let mut outcome = Err("context actions timed out".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 1 || phase == 3 {
                    let popup = app.update(|cx| {
                        cx.windows()
                            .into_iter()
                            .find_map(|h| h.downcast::<WorkbenchNativePopupWindow>())
                    });
                    if let Some(popup) = popup {
                        let action = if phase == 1 { 11 } else { 14 };
                        let rows = terminal_text_context_rows(true, true);
                        let index = rows.iter().position(|r| r.action == action).unwrap();
                        let separators =
                            rows[..=index].iter().filter(|r| r.separator_before).count();
                        let y = metroterm_ui::METRO_COMPACT_SHADOW_INSET
                            + 1.0
                            + MENU_PANEL_PADDING
                            + index as f32 * MENU_ROW_HEIGHT
                            + separators as f32 * MENU_SEPARATOR_HEIGHT
                            + MENU_ROW_HEIGHT * 0.5;
                        let r = app.update_window(popup.into(), |_, window, cx| {
                            let position =
                                point(px(metroterm_ui::METRO_COMPACT_SHADOW_INSET + 40.0), px(y));
                            window.dispatch_event(
                                MouseDownEvent {
                                    button: MouseButton::Left,
                                    position,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                            window.dispatch_event(
                                MouseUpEvent {
                                    button: MouseButton::Left,
                                    position,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase += 1;
                    }
                    continue;
                }
                let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            target = wb.tabs[0].id.clone();
                            wb.tabs[0].profile.name = "Clicked source".into();
                            let mut other = ConnectionProfile::local_default();
                            other.name = "Other session".into();
                            wb.spawn_tab_from_profile(other, cx);
                            wb.terminal_context_target = Some(target.clone());
                            wb.terminal_context_pos = (
                                f32::from(window.bounds().size.width) - 2.0,
                                f32::from(window.bounds().size.height) - 2.0,
                            );
                            wb.active_popover = Some(FloatingPopover::TerminalTextContext);
                            wb.bump_menu_anim();
                            wb.show_workbench_popup(
                                FloatingPopover::TerminalTextContext,
                                window,
                                cx,
                            );
                            phase = 1;
                        }
                        2 if wb.tabs.len() == 3 => {
                            if wb.tabs[2].profile.name != "Clicked source" {
                                return Err("duplicate used the wrong session".into());
                            }
                            wb.terminal_context_target = Some(target.clone());
                            wb.terminal_context_pos = (200.0, 100.0);
                            wb.active_popover = Some(FloatingPopover::TerminalTextContext);
                            wb.bump_menu_anim();
                            wb.show_workbench_popup(
                                FloatingPopover::TerminalTextContext,
                                window,
                                cx,
                            );
                            phase = 3;
                        }
                        4 if wb.tabs.len() == 4 => {
                            if wb.tabs[3].profile.name != "Clicked source" {
                                return Err("split used the wrong session".into());
                            }
                            if wb
                                .terminal_split
                                .as_ref()
                                .and_then(|tree| tree.leaf_for(&target))
                                .is_none()
                            {
                                return Err("source is absent from split".into());
                            }
                            for tab in &wb.tabs {
                                tab.primary_view.read(cx).session.shutdown();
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("missing GUI result")
        .expect("context actions failed");
}

#[test]
#[ignore = "requires isolated X11 screen shorter than the context menu"]
fn terminal_native_menu_scrolls_on_short_display() {
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(10.0), px(10.0)),
                        size(px(800.0), px(350.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut outcome = Err("short display menu timed out".to_owned());
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 1 || phase == 2 {
                    let popup = app.update(|cx| {
                        cx.windows()
                            .into_iter()
                            .find_map(|h| h.downcast::<WorkbenchNativePopupWindow>())
                    });
                    if let Some(popup) = popup {
                        let r = app.update_window(
                            popup.into(),
                            |_, window, cx| -> Result<(), String> {
                                let screen = window.display(cx).ok_or("no display")?.bounds();
                                let bounds = window.bounds();
                                if bounds.size.height
                                    >= px(terminal_text_context_height()
                                        + 2.0 * metroterm_ui::METRO_COMPACT_SHADOW_INSET)
                                {
                                    return Err("test display is not short enough".into());
                                }
                                if bounds.origin.y < screen.origin.y
                                    || bounds.origin.y + bounds.size.height
                                        > screen.origin.y + screen.size.height + px(1.0)
                                {
                                    return Err(format!(
                                        "popup outside display: {bounds:?} / {screen:?}"
                                    ));
                                }
                                let inset = metroterm_ui::METRO_COMPACT_SHADOW_INSET;
                                let p = point(
                                    px(inset + 40.0),
                                    if phase == 1 {
                                        bounds.size.height * 0.5
                                    } else {
                                        bounds.size.height - px(inset + 17.0)
                                    },
                                );
                                if phase == 1 {
                                    window.dispatch_event(
                                        gpui::ScrollEvent {
                                            position: p,
                                            delta: gpui::ScrollDelta::Lines(point(0.0, -30.0)),
                                            ..Default::default()
                                        }
                                        .to_platform_input(),
                                        cx,
                                    );
                                } else {
                                    window.dispatch_event(
                                        MouseDownEvent {
                                            button: MouseButton::Left,
                                            position: p,
                                            click_count: 1,
                                            ..Default::default()
                                        }
                                        .to_platform_input(),
                                        cx,
                                    );
                                    window.dispatch_event(
                                        MouseUpEvent {
                                            button: MouseButton::Left,
                                            position: p,
                                            click_count: 1,
                                            ..Default::default()
                                        }
                                        .to_platform_input(),
                                        cx,
                                    );
                                }
                                Ok(())
                            },
                        );
                        match r {
                            Ok(Ok(())) => phase += 1,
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
                let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.terminal_context_target = Some(wb.tabs[0].id.clone());
                            wb.terminal_context_pos = (700.0, 300.0);
                            wb.active_popover = Some(FloatingPopover::TerminalTextContext);
                            wb.bump_menu_anim();
                            wb.show_workbench_popup(
                                FloatingPopover::TerminalTextContext,
                                window,
                                cx,
                            );
                            phase = 1;
                        }
                        3 if wb.active_popover.is_none() && wb.tabs.len() != 2 => {
                            return Err(format!(
                                "menu closed without split; tabs={}, status={}",
                                wb.tabs.len(),
                                wb.status_message
                            ));
                        }
                        3 if wb.tabs.len() == 2 && wb.terminal_split.is_some() => {
                            for tab in &wb.tabs {
                                tab.primary_view.read(cx).session.shutdown();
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
            if outcome.is_err() {
                outcome = Err(format!("short menu failed in phase {phase}: {outcome:?}"));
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
        .expect("missing GUI result")
        .expect("short native menu failed");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn mouse_selection_survives_wheel_and_scrollback_then_copies_original_text() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        crate::actions::register_keybindings(app);
        let handle = app.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(30.0), px(30.0)), size(px(1100.0), px(720.0)),
                ))),
                show: true, ..Default::default()
            },
            |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
        ).unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut original = String::new();
            let mut offset = 0;
            let mut selected_row = 0;
            let mut outcome = Err("selection scroll timed out".to_owned());
            for _ in 0..180 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let view = handle.update(app, |wb, _, _| wb.tabs[0].primary_view.clone()).unwrap();
                let step = app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            view.read(cx).session.send_raw(b"for i in $(seq 1 120); do printf 'ROW_%03d_TEXT\\n' \"$i\"; done; printf 'FINAL_MARKER\\n'\n".to_vec());
                            phase = 1;
                        }
                        1 if view.read(cx).snapshot.rows.iter().any(|r| r.text.starts_with("FINAL_MARKER")) => {
                            let v = view.read(cx);
                            selected_row = v.snapshot.rows.iter().position(|r| r.text.starts_with("ROW_")).ok_or("no visible row")? as u16;
                            offset = v.snapshot.scrollbar.offset;
                            let start = v.viewport_cell_center(0, selected_row).ok_or("no terminal canvas")?;
                            let end = v.viewport_cell_center(10, selected_row).ok_or("no terminal canvas")?;
                            window.dispatch_event(MouseDownEvent { button: MouseButton::Left, position: start, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                            window.dispatch_event(gpui::MouseMoveEvent { position: end, pressed_button: Some(MouseButton::Left), modifiers: Default::default() }.to_platform_input(), cx);
                            window.dispatch_event(MouseUpEvent { button: MouseButton::Left, position: end, click_count: 1, ..Default::default() }.to_platform_input(), cx);
                            let v = view.read(cx);
                            original = v.selected_text().ok_or("mouse drag did not select text")?;
                            if !original.starts_with("ROW_") { return Err(format!("wrong selection: {original:?}")); }
                            let position = v.viewport_cell_center(3, selected_row).ok_or("no terminal canvas")?;
                            window.dispatch_event(gpui::ScrollEvent { position, delta: gpui::ScrollDelta::Lines(point(0.0, 1.0)), ..Default::default() }.to_platform_input(), cx);
                            phase = 2;
                        }
                        2 if view.read(cx).snapshot.scrollbar.offset < offset => {
                            let v = view.read(cx);
                            if v.selected_text().as_deref() != Some(original.as_str()) { return Err("wheel changed selected text".into()); }
                            let shifted = selected_row as usize + offset - v.snapshot.scrollbar.offset;
                            if shifted < v.snapshot.rows.len() && v.visible_selection() != Some(((0, shifted as u16), (10, shifted as u16))) {
                                return Err(format!("wheel highlight moved incorrectly: {:?}", v.visible_selection()));
                            }
                            v.session.scroll(metroterm_vt::ScrollCommand::Top);
                            phase = 3;
                        }
                        3 if view.read(cx).snapshot.scrollbar.offset == 0 => {
                            let v = view.read(cx);
                            if v.selected_text().as_deref() != Some(original.as_str()) || v.visible_selection().is_some() { return Err("offscreen selection lost or incorrectly painted".into()); }
                            let focus = v.focus_handle.clone();
                            let session = v.session.clone();
                            window.focus(&focus, cx);
                            key(window, cx, "ctrl-shift-c", None);
                            if cx.read_from_clipboard().and_then(|c| c.text()).as_deref() != Some(original.as_str()) { return Err("offscreen copy did not retain original text".into()); }
                            session.scroll(metroterm_vt::ScrollCommand::Bottom);
                            phase = 4;
                        }
                        4 if view.read(cx).snapshot.scrollbar.offset == offset => {
                            let v = view.read(cx);
                            if v.visible_selection() != Some(((0, selected_row), (10, selected_row))) || v.selected_text().as_deref() != Some(original.as_str()) { return Err("returning to original viewport did not restore highlight".into()); }
                            v.session.shutdown();
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(format!("phase {phase}: {e}")); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result.lock().unwrap().take().unwrap().unwrap();
}
