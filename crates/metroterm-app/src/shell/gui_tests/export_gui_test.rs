//! Isolated X11 save flow with a controlled system-picker fallback.
use super::*;
use std::sync::{Arc, Mutex};

#[test]
#[ignore = "requires isolated X11 and controlled zenity"]
fn ansi_save_from_text_context_captures_retained_terminal() {
    let output = std::path::PathBuf::from(std::env::var_os("METROTERM_TEST_EXPORT_PATH").unwrap());
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let result_task = result.clone();
    crate::desktop_application().run(move |app| {
        crate::actions::register_keybindings(app);
        let handle = app.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(30.0), px(30.0)), size(px(1100.0), px(720.0))))),
            show: true, ..Default::default()
        }, |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut locked_ticks = 0;
            let mut outcome = Err("timed out waiting for export".to_owned());
            for _ in 0..200 {
                app.background_executor().timer(Duration::from_millis(100)).await;
                let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    let tab = wb.tabs.first().ok_or("missing initial tab")?;
                    let session = tab.primary_view.read(cx).session.clone();
                    match phase {
                        0 if session.is_alive() => {
                            session.send_raw(b"for i in $(seq 0 64); do printf 'SAVE_LINE_%03d\\n' $i; done; printf '\\033[31mEXPORT_RED\\033[0m\\n'\n");
                            phase = 1;
                        }
                        1 if session.snapshot().rows.iter().any(|row| row.text.contains("EXPORT_RED")) => {
                            wb.save_terminal_text(ExportKind::Selection, window, cx);
                            if wb.save_in_progress { return Err("empty selection started a save".into()); }
                            wb.terminal_context_target = Some(wb.tabs[0].id.clone());
                            wb.handle_terminal_text_context_action(10, window, cx);
                            if !wb.save_in_progress { return Err("ANSI save did not start".into()); }
                            wb.save_terminal_text(ExportKind::Retained, window, cx);
                            if !wb.status_message.contains("already") { return Err("concurrent save not rejected".into()); }
                            phase = 2;
                        }
                        2 if !wb.save_in_progress => {
                            let bytes = std::fs::read(&output).map_err(|e| format!("export absent: {e}; status: {}", wb.status_message))?;
                            let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
                            if !text.contains("SAVE_LINE_000") || !text.contains("SAVE_LINE_064") || !text.contains("EXPORT_RED") || !text.contains("\x1b[") || !text.ends_with("\x1b[0m") { return Err(format!("unexpected ANSI output {text:?}")); }
                            std::fs::remove_file(&output).map_err(|e| e.to_string())?;
                            let marker = std::path::PathBuf::from(std::env::var_os("HOME").ok_or("missing HOME")?).join("delay-picker");
                            std::fs::write(marker, b"delay").map_err(|e| e.to_string())?;
                            wb.save_terminal_text(ExportKind::Retained, window, cx);
                            wb.request_lock(window, cx);
                            if wb.save_in_progress { return Err("lock did not cancel pending save".into()); }
                            phase = 3;
                        }
                        3 => {
                            locked_ticks += 1;
                            if locked_ticks < 25 { return Ok(false); }
                            if output.exists() { return Err("locked pending save unexpectedly wrote a file".into()); }
                            for tab in &wb.tabs { tab.primary_view.read(cx).session.shutdown(); }
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match step { Ok(Ok(true)) => { outcome = Ok(()); break; }, Ok(Ok(false)) => {}, Ok(Err(e)) => { outcome = Err(e); break; }, Err(e) => { outcome = Err(e.to_string()); break; } }
            }
            *result_task.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI task did not finish")
        .expect("export GUI failed");
}
