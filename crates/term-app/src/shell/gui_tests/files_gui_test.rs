//! Linux/X11 GUI regression for the Files panel crate integration.
use super::*;
use term_files::FilerOperation;

#[test]
#[ignore = "requires isolated X11"]
fn files_gui_confirms_local_batch_without_overwriting() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let dest = root.path().join("dest");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&dest).unwrap();
    std::fs::write(source.join("one"), b"1").unwrap();
    std::fs::write(source.join("two"), b"2").unwrap();
    let result = run_gui_phases(
        100,
        Duration::from_millis(100),
        crate::actions::register_keybindings,
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(20.0), px(20.0)),
                size(px(1000.0), px(700.0)),
            ))),
            show: true,
            ..Default::default()
        },
        |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
        0u32,
        "timed out waiting for file batch".to_string(),
        None,
        move |phase, app, handle| {
            update_workbench(handle, app, |wb, window, cx| -> Result<bool, String> {
                let select_two = |wb: &mut Workbench, cx: &mut Context<Workbench>| {
                    wb.files_panel.update(cx, |panel, _| {
                        panel.state_mut().filer.navigate_to(&source);
                        panel
                            .state_mut()
                            .filer
                            .select_path(&source.join("one"), false, false);
                        panel
                            .state_mut()
                            .filer
                            .select_path(&source.join("two"), true, false);
                    });
                };
                match *phase {
                    0 => {
                        select_two(wb, cx);
                        if wb.files_panel.read(cx).state().filer.selected_paths.len() != 2 {
                            return Err("multi-select failed".into());
                        }
                        std::fs::write(dest.join("two"), b"existing").map_err(|e| e.to_string())?;
                        wb.files_panel.update(cx, |panel, pcx| {
                            panel.begin_filer_operation(FilerOperation::Copy, window, pcx)
                        });
                        if wb.files_panel.read(cx).state().operation_paths.len() != 2 {
                            return Err("batch was not captured".into());
                        }
                        wb.files_panel.update(cx, |panel, _| {
                            panel.state_mut().operation_text = dest.to_string_lossy().into_owned();
                        });
                        wb.files_panel
                            .update(cx, |panel, pcx| panel.submit_filer_operation(pcx));
                        *phase = 1;
                    }
                    1 if !wb.files_panel.read(cx).state().batch_in_progress => {
                        if dest.join("one").exists()
                            || std::fs::read(dest.join("two")).map_err(|e| e.to_string())?
                                != b"existing"
                        {
                            return Err("conflict overwrote or partially copied".into());
                        }
                        select_two(wb, cx);
                        wb.files_panel.update(cx, |panel, pcx| {
                            panel.begin_filer_operation(FilerOperation::Permissions, window, pcx)
                        });
                        wb.files_panel.update(cx, |panel, _| {
                            panel.state_mut().operation_text = "640".into();
                        });
                        wb.files_panel
                            .update(cx, |panel, pcx| panel.submit_filer_operation(pcx));
                        *phase = 2;
                    }
                    2 if !wb.files_panel.read(cx).state().batch_in_progress => {
                        use std::os::unix::fs::PermissionsExt;
                        if std::fs::metadata(source.join("one"))
                            .map_err(|e| e.to_string())?
                            .permissions()
                            .mode()
                            & 0o777
                            != 0o640
                        {
                            return Err("batch permissions were not applied".into());
                        }
                        select_two(wb, cx);
                        wb.files_panel.update(cx, |panel, pcx| {
                            panel.begin_filer_operation(FilerOperation::Delete, window, pcx)
                        });
                        if wb.files_panel.read(cx).state().operation_paths.len() != 2 {
                            return Err("delete selection was not captured".into());
                        }
                        if !source.join("one").exists() || !source.join("two").exists() {
                            return Err("files removed before confirmation".into());
                        }
                        wb.files_panel
                            .update(cx, |panel, pcx| panel.submit_filer_operation(pcx));
                        *phase = 3;
                    }
                    3 if !wb.files_panel.read(cx).state().batch_in_progress => {
                        if source.join("one").exists() || source.join("two").exists() {
                            return Err("confirmed batch was not deleted".into());
                        }
                        std::fs::write(source.join("single"), b"single")
                            .map_err(|e| e.to_string())?;
                        wb.files_panel.update(cx, |panel, _| {
                            let _ = panel.state_mut().filer.refresh();
                            panel.state_mut().filer.select_path(
                                &source.join("single"),
                                false,
                                false,
                            );
                        });
                        wb.files_panel.update(cx, |panel, pcx| {
                            panel.begin_filer_operation(FilerOperation::Copy, window, pcx)
                        });
                        wb.files_panel.update(cx, |panel, _| {
                            panel.state_mut().operation_text = dest.to_string_lossy().into_owned();
                        });
                        wb.files_panel
                            .update(cx, |panel, pcx| panel.submit_filer_operation(pcx));
                        if !wb.files_panel.read(cx).state().batch_in_progress {
                            return Err("single copy did not start in background".into());
                        }
                        *phase = 4;
                    }
                    4 if !wb.files_panel.read(cx).state().batch_in_progress => {
                        if std::fs::read(dest.join("single")).map_err(|e| e.to_string())?
                            != b"single"
                        {
                            return Err("single copy failed".into());
                        }
                        let move_dir = dest.join("move-dir");
                        std::fs::create_dir(&move_dir).map_err(|e| e.to_string())?;
                        wb.files_panel.update(cx, |panel, _| {
                            panel.state_mut().filer.select_path(
                                &source.join("single"),
                                false,
                                false,
                            );
                        });
                        wb.files_panel.update(cx, |panel, pcx| {
                            panel.begin_filer_operation(FilerOperation::Move, window, pcx)
                        });
                        wb.files_panel.update(cx, |panel, _| {
                            panel.state_mut().operation_text =
                                move_dir.to_string_lossy().into_owned();
                        });
                        wb.files_panel
                            .update(cx, |panel, pcx| panel.submit_filer_operation(pcx));
                        if !wb.files_panel.read(cx).state().batch_in_progress {
                            return Err("single move did not start in background".into());
                        }
                        *phase = 5;
                    }
                    5 if !wb.files_panel.read(cx).state().batch_in_progress => {
                        if source.join("single").exists()
                            || std::fs::read(dest.join("move-dir/single"))
                                .map_err(|e| e.to_string())?
                                != b"single"
                        {
                            return Err("single move failed".into());
                        }
                        std::fs::write(source.join("delete-one"), b"delete")
                            .map_err(|e| e.to_string())?;
                        wb.files_panel.update(cx, |panel, _| {
                            let _ = panel.state_mut().filer.refresh();
                            panel.state_mut().filer.select_path(
                                &source.join("delete-one"),
                                false,
                                false,
                            );
                        });
                        wb.files_panel.update(cx, |panel, pcx| {
                            panel.begin_filer_operation(FilerOperation::Delete, window, pcx)
                        });
                        if !source.join("delete-one").exists() {
                            return Err("single delete before confirmation".into());
                        }
                        wb.files_panel
                            .update(cx, |panel, pcx| panel.submit_filer_operation(pcx));
                        if !wb.files_panel.read(cx).state().batch_in_progress {
                            return Err("single delete did not start in background".into());
                        }
                        *phase = 6;
                    }
                    6 if !wb.files_panel.read(cx).state().batch_in_progress => {
                        if source.join("delete-one").exists() {
                            return Err("single delete failed".into());
                        }
                        std::fs::write(source.join("guard"), b"old").map_err(|e| e.to_string())?;
                        wb.files_panel.update(cx, |panel, _| {
                            let _ = panel.state_mut().filer.refresh();
                            panel.state_mut().filer.select_path(
                                &source.join("guard"),
                                false,
                                false,
                            );
                        });
                        wb.files_panel.update(cx, |panel, pcx| {
                            panel.begin_filer_operation(FilerOperation::Delete, window, pcx)
                        });
                        std::fs::rename(source.join("guard"), source.join("guard-original"))
                            .map_err(|e| e.to_string())?;
                        std::fs::write(source.join("guard"), b"new").map_err(|e| e.to_string())?;
                        wb.files_panel
                            .update(cx, |panel, pcx| panel.submit_filer_operation(pcx));
                        *phase = 7;
                    }
                    7 if !wb.files_panel.read(cx).state().batch_in_progress => {
                        if std::fs::read(source.join("guard")).map_err(|e| e.to_string())? != b"new"
                            || !source.join("guard-original").exists()
                            || !wb.status_message.contains("changed since listing")
                        {
                            return Err(format!(
                                "stale selection was not rejected: {}",
                                wb.status_message
                            ));
                        }
                        for tab in &wb.tabs {
                            tab.primary_view.read(cx).session.shutdown();
                        }
                        return Ok(true);
                    }
                    _ => {}
                }
                Ok(false)
            })
        },
        None,
    );
    result.expect("local batch GUI failed");
}
