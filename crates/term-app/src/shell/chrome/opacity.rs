//! True whole-window opacity where the window system exposes it.
use super::*;

pub(in crate::shell) const MIN_WINDOW_OPACITY: u8 = 30;
pub(in crate::shell) const MAX_WINDOW_OPACITY: u8 = 100;

pub(in crate::shell) fn opacity_from_position(x: Pixels, bounds: Bounds<Pixels>) -> u8 {
    let width = f32::from(bounds.size.width).max(10.0) - 10.0;
    let t = (f32::from(x - bounds.origin.x) - 5.0) / width.max(1.0);
    (f32::from(MIN_WINDOW_OPACITY) + t.clamp(0.0, 1.0) * 70.0).round() as u8
}

#[cfg(target_os = "linux")]
pub(in crate::shell) fn is_supported(window: &Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    matches!(
        HasWindowHandle::window_handle(window).map(|h| h.as_raw()),
        Ok(RawWindowHandle::Xcb(_)) | Ok(RawWindowHandle::Xlib(_))
    )
}
#[cfg(not(target_os = "linux"))]
pub(in crate::shell) fn is_supported(_window: &Window) -> bool {
    false
}

/// EWMH's alpha is applied by the compositor after the entire window is rendered,
/// including its text and decorations, rather than fading each element separately.
#[cfg(target_os = "linux")]
pub(in crate::shell) fn apply(window: &Window, percent: u8) -> Result<(), String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::{
        connection::Connection,
        protocol::xproto::{AtomEnum, ConnectionExt, PropMode},
        wrapper::ConnectionExt as _,
    };
    let raw = HasWindowHandle::window_handle(window)
        .map_err(|e| e.to_string())?
        .as_raw();
    let id = match raw {
        RawWindowHandle::Xcb(h) => h.window.get(),
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).map_err(|e| e.to_string())?,
        _ => return Err("Whole-window opacity is not supported by this window system".into()),
    };
    let (conn, _) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let atom = conn
        .intern_atom(false, b"_NET_WM_WINDOW_OPACITY")
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?
        .atom;
    let value = (u64::from(percent.clamp(MIN_WINDOW_OPACITY, MAX_WINDOW_OPACITY))
        * u64::from(u32::MAX)
        / 100) as u32;
    conn.change_property32(PropMode::REPLACE, id, atom, AtomEnum::CARDINAL, &[value])
        .map_err(|e| e.to_string())?
        .check()
        .map_err(|e| e.to_string())?;
    conn.flush().map_err(|e| e.to_string())?;
    Ok(())
}
#[cfg(not(target_os = "linux"))]
pub(in crate::shell) fn apply(_window: &Window, _percent: u8) -> Result<(), String> {
    Err("Whole-window opacity is not supported by this window system".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slider_clamps_and_maps_track_to_percent() {
        let b = Bounds::new(point(px(10.0), px(0.0)), size(px(110.0), px(26.0)));
        assert_eq!(opacity_from_position(px(0.0), b), 30);
        assert_eq!(opacity_from_position(px(65.0), b), 65);
        assert_eq!(opacity_from_position(px(200.0), b), 100);
    }
}
