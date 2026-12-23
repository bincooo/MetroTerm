use super::*;
#[cfg(target_os = "linux")]
use gpui::AsyncApp;
#[cfg(target_os = "linux")]
use std::sync::{Arc, Mutex};

#[cfg(target_os = "linux")]
mod agent_gui_test;
mod auth_gui_test;
#[cfg(target_os = "linux")]
mod caret_gui_test;
#[cfg(target_os = "linux")]
mod caret_support;
#[cfg(target_os = "linux")]
mod controls_gui_test;
#[cfg(target_os = "linux")]
mod explorer_caret_gui_test;
#[cfg(target_os = "linux")]
mod export_gui_test;
#[cfg(target_os = "linux")]
mod files_caret_gui_test;
#[cfg(target_os = "linux")]
mod files_gui_test;
#[cfg(target_os = "linux")]
mod find_caret_gui_test;
#[cfg(target_os = "linux")]
mod monitor_caret_gui_test;
#[cfg(target_os = "linux")]
mod monitor_gui_test;
#[cfg(target_os = "linux")]
mod native_controls_gui_test;
mod proxy_gui_test;
#[cfg(target_os = "linux")]
mod search_gui_test;
#[cfg(target_os = "linux")]
mod sender_caret_gui_test;
#[cfg(target_os = "linux")]
mod sender_gui_test;
#[cfg(unix)]
mod serial_gui_test;
#[cfg(target_os = "linux")]
mod session_caret_gui_test;
#[cfg(target_os = "linux")]
mod settings_gui_test;
#[cfg(target_os = "linux")]
mod split_gui_test;
mod telnet_gui_test;
#[cfg(target_os = "linux")]
mod workspace_gui_test;

/// Flattens `WindowHandle::update` / `App::update_window`'s nested result so a phase step
/// only reports "finished / keep polling / error".
#[cfg(target_os = "linux")]
pub(crate) fn flatten_update<R, E: std::fmt::Display>(
    result: Result<Result<R, String>, E>,
) -> Result<R, String> {
    match result {
        Ok(result) => result,
        Err(error) => Err(error.to_string()),
    }
}

/// Flattens `WindowHandle::update`'s nested result so a phase step only reports
/// "finished / keep polling / error". A closed window becomes an error, matching the inline
/// scaffolding these tests used to repeat.
#[cfg(target_os = "linux")]
pub(crate) fn update_workbench(
    handle: WindowHandle<Workbench>,
    app: &mut AsyncApp,
    step: impl FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>) -> Result<bool, String>,
) -> Result<bool, String> {
    match handle.update(app, step) {
        Ok(result) => result,
        Err(error) => Err(error.to_string()),
    }
}

/// Optional hook that appends context to a failed or timed-out phase outcome.
#[cfg(target_os = "linux")]
pub(crate) type GuiDiagnose<T, V> =
    Box<dyn FnMut(&mut T, &mut AsyncApp, WindowHandle<V>, &str) -> String>;

/// Optional hook naming the phase a test stalled in, prefixed to the failure.
#[cfg(target_os = "linux")]
pub(crate) type GuiPhaseOf<T> = Box<dyn Fn(&T) -> u32>;

/// Shared driver for the "phase state machine" GUI tests. It owns the scaffolding each test used
/// to inline: the result slot, application/window/spawn wiring, the poll loop and the quit call.
///
/// `setup` runs on the application before the window opens (e.g. keybinding registration).
/// `state` carries the test's phase machine and captured values; `tick` runs every `interval`
/// until it returns `Ok(true)` or an error and may itself dispatch platform events between
/// phases. `phase_of` labels a failure with the phase it stalled in, which is what makes an
/// ignored X11 test diagnosable. On a failed or timed-out outcome, `diagnose` may append
/// context. Returns the outcome without unwrapping so callers can tear down background
/// runtimes first.
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_gui_phases<T, S, V: 'static + Render>(
    iterations: usize,
    interval: Duration,
    setup: impl FnOnce(&mut App) + 'static,
    window_options: WindowOptions,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    mut state: T,
    timeout: String,
    phase_of: Option<GuiPhaseOf<T>>,
    mut tick: S,
    mut diagnose: Option<GuiDiagnose<T, V>>,
) -> Result<(), String>
where
    T: 'static,
    S: FnMut(&mut T, &mut AsyncApp, WindowHandle<V>) -> Result<bool, String> + 'static,
{
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        setup(app);
        let handle = app.open_window(window_options, build).unwrap();
        app.spawn(async move |app| {
            let mut outcome = Err(timeout);
            for _ in 0..iterations {
                app.background_executor().timer(interval).await;
                match tick(&mut state, app, handle) {
                    Ok(true) => {
                        outcome = Ok(());
                        break;
                    }
                    Ok(false) => {}
                    Err(error) => {
                        outcome = Err(error);
                        break;
                    }
                }
            }
            let outcome = match outcome {
                Ok(()) => Ok(()),
                Err(error) => {
                    // `diagnose` sees the raw message (it branches on it, e.g. `"timed out"`);
                    // the phase label is prepended last so both stay intact.
                    let error = match diagnose.as_mut() {
                        Some(diagnose) => {
                            format!(
                                "{error}; diag: {}",
                                diagnose(&mut state, app, handle, &error)
                            )
                        }
                        None => error,
                    };
                    Err(match &phase_of {
                        Some(phase_of) => format!("phase {}: {error}", phase_of(&state)),
                        None => error,
                    })
                }
            };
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
}
