//! `metroterm` binary entrypoint.
//!
//! This is a GUI-only desktop application: launching the binary opens the native
//! GPUI workbench. It takes no command-line modes or options.

mod actions;
mod shell;
#[cfg(unix)]
mod single_instance;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use gpui::{
    AppContext, Bounds, Focusable, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowOptions, point, px, size,
};
use log::info;
use metroterm_theme::MetroThemeMode;

use crate::actions::register_keybindings;
use crate::shell::Workbench;

/// The application and all GPUI test windows share the same embedded icon source.
fn desktop_application() -> gpui::Application {
    gpui_platform::application().with_assets(metroterm_ui::icons::IconAssets)
}

/// The desktop window icon, decoded once from the mainline MetroTerm artwork.
fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    use std::sync::{Arc, OnceLock};
    static ICON: OnceLock<Option<Arc<image::RgbaImage>>> = OnceLock::new();
    ICON.get_or_init(|| {
        image::load_from_memory(include_bytes!("../assets/app-icon.png"))
            .ok()
            .map(|img| Arc::new(img.to_rgba8()))
    })
    .clone()
}

fn main() -> Result<()> {
    let config_dir = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(".metroterm");
    // One-time migration: early GPUI builds persisted into `~/.metrotermGpu`.
    // Adopt that data only when the shared `~/.metroterm` directory is absent,
    // so an existing mainline install is never overwritten.
    let legacy_dir = config_dir.with_file_name(".metrotermGpu");
    if !config_dir.exists() && legacy_dir.exists() {
        let _ = std::fs::rename(&legacy_dir, &config_dir);
    }
    metroterm_logging::install_panic_reporter(config_dir);
    info!("Starting MetroTerm v{}", env!("CARGO_PKG_VERSION"));

    #[cfg(unix)]
    let instance = match single_instance::PrimaryInstance::acquire()? {
        Some(primary) => primary,
        None => return Ok(()),
    };

    desktop_application().run(move |cx| {
        Workbench::generate_builtin_terminal_themes();
        metroterm_terminal::register_bundled_terminal_fonts(cx);
        register_keybindings(cx);

        let mut window_bounds = Bounds::new(point(px(60.0), px(40.0)), size(px(1440.0), px(900.0)));
        if let Some((width, height)) = Workbench::saved_main_window_size() {
            if let Some(display) = cx.primary_display() {
                let area = display.visible_bounds();
                let w = width.min(f32::from(area.size.width).max(800.0));
                let h = height.min(f32::from(area.size.height).max(520.0));
                let x = (f32::from(area.size.width) - w).clamp(0.0, 60.0);
                let y = (f32::from(area.size.height) - h).clamp(0.0, 40.0);
                window_bounds = Bounds::new(area.origin + point(px(x), px(y)), size(px(w), px(h)));
            } else {
                window_bounds.size = size(px(width), px(height));
            }
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(window_bounds)),
            window_min_size: Some(size(px(800.0), px(520.0))),
            window_decorations: Some(WindowDecorations::Client),
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some("metroterm-gpui".to_owned()),
            titlebar: Some(TitlebarOptions {
                title: Some("MetroTerm (GPUI)".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            focus: true,
            show: true,
            icon: window_icon(),
            is_movable: true,
            is_resizable: true,
            is_minimizable: true,
            ..Default::default()
        };

        let opened = cx.open_window(options, |window, cx| {
            // Publish the CSD shadow insets before the window is mapped so the
            // window manager's first placement already accounts for them
            // (mutter otherwise grows the client by 2×insets after mapping).
            window.set_client_inset(px(crate::shell::WINDOW_SHADOW_INSET));
            let view = cx.new(|vcx| Workbench::new(MetroThemeMode::Dark, true, vcx));
            view.update(cx, |workbench, vcx| {
                workbench.observe_popup_parent(window, vcx)
            });
            let weak_view = view.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                let _ = weak_view.update(cx, |workbench, wcx| workbench.request_exit(window, wcx));
                false
            });
            let fh = if view.read(cx).screen_locked() {
                view.read(cx).focus_handle(cx)
            } else {
                view.read(cx)
                    .tabs
                    .get(view.read(cx).active_tab_idx)
                    .map(|t| t.primary_view.read(cx).focus_handle.clone())
                    .unwrap_or_else(|| view.read(cx).focus_handle(cx))
            };
            window.focus(&fh, cx);
            view
        });
        match opened {
            Ok(handle) => {
                #[cfg(unix)]
                cx.spawn(async move |cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(150))
                            .await;
                        if instance.requested() {
                            if handle
                                .update(cx, |_, window, cx| {
                                    cx.activate(true);
                                    window.activate_window();
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                })
                .detach();
                #[cfg(not(unix))]
                let _ = handle;
            }
            Err(err) => {
                eprintln!("Failed to open GPUI desktop window: {err:#}");
                cx.quit();
            }
        }
    });

    Ok(())
}
