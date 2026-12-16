//! Conservative input adapter. Unsupported keyboard protocols are explicit errors.
use super::AlacrittyCore;
use crate::{
    Result, VtEngineError, VtKeyAction, VtKeyInput, VtMouseAction, VtMouseButton, VtMouseInput,
};
use alacritty_terminal::{grid::Scroll, term::TermMode};

impl AlacrittyCore {
    /// Encode the supported legacy keyboard subset. Does not silently downgrade Kitty.
    pub fn encode_key(&mut self, input: &VtKeyInput) -> Result<Vec<u8>> {
        let mode = *self.terminal.lock().mode();
        if mode.intersects(TermMode::KITTY_KEYBOARD_PROTOCOL) {
            return self.encode_kitty_key(input);
        }
        self.encode_legacy_key(input)
    }

    fn encode_legacy_key(&mut self, input: &VtKeyInput) -> Result<Vec<u8>> {
        let mode = *self.terminal.lock().mode();
        if input.action == VtKeyAction::Release {
            return Ok(Vec::new());
        }
        if input.modifiers.super_key {
            return Err(VtEngineError::UnsupportedAlacrittyInput);
        }
        let mods = input.modifiers;
        let app = mode.contains(TermMode::APP_CURSOR);
        let key_name = input.key.to_ascii_lowercase();
        let modifier =
            1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.control);
        let cursor = match key_name.as_str() {
            "up" | "arrowup" => Some('A'),
            "down" | "arrowdown" => Some('B'),
            "right" | "arrowright" => Some('C'),
            "left" | "arrowleft" => Some('D'),
            "home" => Some('H'),
            "end" => Some('F'),
            _ => None,
        };
        let function = match key_name.as_str() {
            "f1" => Some('P'),
            "f2" => Some('Q'),
            "f3" => Some('R'),
            "f4" => Some('S'),
            _ => None,
        };
        let tilde = match key_name.as_str() {
            "insert" => Some(2),
            "delete" => Some(3),
            "pageup" => Some(5),
            "pagedown" => Some(6),
            "f5" => Some(15),
            "f6" => Some(17),
            "f7" => Some(18),
            "f8" => Some(19),
            "f9" => Some(20),
            "f10" => Some(21),
            "f11" => Some(23),
            "f12" => Some(24),
            _ => None,
        };
        let mut prefixed = false;
        let mut bytes = if let Some(suffix) = cursor {
            prefixed = true;
            if modifier == 1 {
                format!("\x1b{}{suffix}", if app { 'O' } else { '[' }).into_bytes()
            } else {
                format!("\x1b[1;{modifier}{suffix}").into_bytes()
            }
        } else if let Some(suffix) = function {
            prefixed = true;
            if modifier == 1 {
                format!("\x1bO{suffix}").into_bytes()
            } else if suffix == 'R' {
                format!("\x1b[13;{modifier}~").into_bytes()
            } else {
                format!("\x1b[1;{modifier}{suffix}").into_bytes()
            }
        } else if let Some(code) = tilde {
            prefixed = true;
            if modifier == 1 {
                format!("\x1b[{code}~").into_bytes()
            } else {
                format!("\x1b[{code};{modifier}~").into_bytes()
            }
        } else if mods.control {
            let control = match key_name.as_str() {
                key if key.len() == 1 && key.as_bytes()[0].is_ascii_lowercase() => {
                    key.as_bytes()[0] - b'a' + 1
                }
                "@" | " " | "space" | "2" => 0,
                "[" | "3" => 27,
                "\\" | "4" => 28,
                "]" | "5" => 29,
                "^" | "6" => 30,
                "_" | "7" | "/" => 31,
                "?" | "8" => 127,
                _ => return Err(VtEngineError::UnsupportedAlacrittyInput),
            };
            vec![control]
        } else {
            match key_name.as_str() {
                "enter" => b"\r".to_vec(),
                "tab" if mods.shift => b"\x1b[Z".to_vec(),
                "tab" => b"\t".to_vec(),
                "backspace" => vec![0x7f],
                "escape" => vec![0x1b],
                _ => match input.text.as_deref().filter(|s| !s.is_empty()) {
                    Some(text) => text.as_bytes().to_vec(),
                    None if input.key.chars().count() == 1 => input.key.as_bytes().to_vec(),
                    _ => return Err(VtEngineError::UnsupportedAlacrittyInput),
                },
            }
        };
        if mods.alt && !prefixed {
            bytes.insert(0, 0x1b);
        }
        if !bytes.is_empty() {
            self.terminal.lock().scroll_display(Scroll::Bottom);
        }
        Ok(bytes)
    }

    /// Encode common Kitty keyboard protocol keys. Physical base-layout and lock
    /// information are not available in VtKeyInput and are therefore omitted.
    fn encode_kitty_key(&mut self, input: &VtKeyInput) -> Result<Vec<u8>> {
        let mode = *self.terminal.lock().mode();
        let all = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
        let events = mode.contains(TermMode::REPORT_EVENT_TYPES);
        let mods = input.modifiers;
        let modifier = 1
            + u8::from(mods.shift)
            + 2 * u8::from(mods.alt)
            + 4 * u8::from(mods.control)
            + 8 * u8::from(mods.super_key);
        let name = input.key.to_ascii_lowercase();
        let special = match name.as_str() {
            "up" | "arrowup" => Some((1, 'A')),
            "down" | "arrowdown" => Some((1, 'B')),
            "right" | "arrowright" => Some((1, 'C')),
            "left" | "arrowleft" => Some((1, 'D')),
            "home" => Some((1, 'H')),
            "end" => Some((1, 'F')),
            "f1" => Some((1, 'P')),
            "f2" => Some((1, 'Q')),
            "f3" => Some((13, '~')),
            "f4" => Some((1, 'S')),
            "insert" => Some((2, '~')),
            "delete" => Some((3, '~')),
            "pageup" => Some((5, '~')),
            "pagedown" => Some((6, '~')),
            "f5" => Some((15, '~')),
            "f6" => Some((17, '~')),
            "f7" => Some((18, '~')),
            "f8" => Some((19, '~')),
            "f9" => Some((20, '~')),
            "f10" => Some((21, '~')),
            "f11" => Some((23, '~')),
            "f12" => Some((24, '~')),
            _ => None,
        };
        let basic = match name.as_str() {
            "escape" | "esc" => Some(27),
            "enter" => Some(13),
            "tab" => Some(9),
            "backspace" => Some(127),
            _ => {
                let mut chars = input.key.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => Some(c.to_lowercase().next().unwrap_or(c) as u32),
                    _ => None,
                }
            }
        };
        let is_text = basic.is_some_and(|c| c >= 32 && c != 127);
        let legacy_basic = matches!(name.as_str(), "enter" | "tab" | "backspace") && !all;
        let disambiguate = mode.contains(TermMode::DISAMBIGUATE_ESC_CODES) || all;
        if !all && special.is_none() && (!disambiguate || legacy_basic) {
            return self.encode_legacy_key(input);
        }
        let escape = all
            || special.is_some()
            || name == "escape"
            || name == "esc"
            || ((mods.alt || mods.control || mods.super_key) && is_text);
        if !escape || legacy_basic {
            if input.action == VtKeyAction::Release {
                return Ok(Vec::new());
            }
            if let Some(text) = input.text.as_deref().filter(|s| !s.is_empty()) {
                self.terminal.lock().scroll_display(Scroll::Bottom);
                return Ok(text.as_bytes().to_vec());
            }
            let bytes = match name.as_str() {
                "enter" => vec![b'\r'],
                "tab" if mods.shift => b"\x1b[Z".to_vec(),
                "tab" => vec![b'\t'],
                "backspace" => vec![0x7f],
                _ if is_text => input.key.as_bytes().to_vec(),
                _ => return Err(VtEngineError::UnsupportedAlacrittyInput),
            };
            self.terminal.lock().scroll_display(Scroll::Bottom);
            return Ok(bytes);
        }
        if input.action == VtKeyAction::Release && !events {
            return Ok(Vec::new());
        }
        let (code, suffix) = special
            .or_else(|| basic.map(|c| (c, 'u')))
            .ok_or(VtEngineError::UnsupportedAlacrittyInput)?;
        let mut key = code.to_string();
        if suffix == 'u' && mode.contains(TermMode::REPORT_ALTERNATE_KEYS) && mods.shift {
            if let Some(text) = input.text.as_deref() {
                let mut chars = text.chars();
                if let (Some(c), None) = (chars.next(), chars.next()) {
                    if c as u32 != code && !c.is_control() {
                        key.push_str(&format!(":{}", c as u32));
                    }
                }
            }
        }
        let event = if events {
            match input.action {
                VtKeyAction::Press => None,
                VtKeyAction::Repeat => Some(2),
                VtKeyAction::Release => Some(3),
            }
        } else {
            None
        };
        let text = if all
            && mode.contains(TermMode::REPORT_ASSOCIATED_TEXT)
            && input.action != VtKeyAction::Release
        {
            input
                .text
                .as_deref()
                .filter(|t| !t.is_empty() && t.chars().all(|c| !c.is_control()))
        } else {
            None
        };
        let mut out = String::from("\x1b[");
        if suffix != 'u' && code == 1 && modifier == 1 && event.is_none() && text.is_none() {
            out.push(suffix);
        } else {
            out.push_str(&key);
            if modifier != 1 || event.is_some() || text.is_some() {
                out.push_str(&format!(";{modifier}"));
                if let Some(event) = event {
                    out.push_str(&format!(":{event}"));
                }
            }
            if let Some(text) = text {
                out.push(';');
                out.push_str(
                    &text
                        .chars()
                        .map(|c| (c as u32).to_string())
                        .collect::<Vec<_>>()
                        .join(":"),
                );
            }
            out.push(suffix);
        }
        if input.action != VtKeyAction::Release {
            self.terminal.lock().scroll_display(Scroll::Bottom);
        }
        Ok(out.into_bytes())
    }

    /// Encode normal, UTF-8 and SGR reports for click, drag, motion and wheel events.
    pub fn encode_mouse(&mut self, input: &VtMouseInput) -> Result<Vec<u8>> {
        let mode = *self.terminal.lock().mode();
        if !mode.intersects(TermMode::MOUSE_MODE) {
            self.last_mouse_motion = None;
            return Ok(Vec::new());
        }
        if input.modifiers.super_key {
            return Err(VtEngineError::UnsupportedAlacrittyInput);
        }
        if input.action == VtMouseAction::Motion
            && !mode.contains(TermMode::MOUSE_MOTION)
            && !(mode.contains(TermMode::MOUSE_DRAG)
                && matches!(
                    input.button,
                    Some(VtMouseButton::Left | VtMouseButton::Middle | VtMouseButton::Right)
                ))
        {
            return Ok(Vec::new());
        }
        // The UI already hit-tests using its own fractional cell metrics.
        let x = u32::from(input.col.min(self.size.cols - 1)) + 1;
        let y = u32::from(input.row.min(self.size.rows - 1)) + 1;
        if input.action == VtMouseAction::Motion {
            let current = (x, y, input.button, input.modifiers);
            if self.last_mouse_motion == Some(current) {
                return Ok(Vec::new());
            }
            self.last_mouse_motion = Some(current);
        } else {
            self.last_mouse_motion = None;
        }
        let button = match input.button {
            Some(VtMouseButton::Left) => 0,
            Some(VtMouseButton::Middle) => 1,
            Some(VtMouseButton::Right) => 2,
            Some(VtMouseButton::WheelUp) if input.action == VtMouseAction::Press => 64,
            Some(VtMouseButton::WheelDown) if input.action == VtMouseAction::Press => 65,
            None if input.action == VtMouseAction::Motion => 3,
            _ => return Err(VtEngineError::UnsupportedAlacrittyInput),
        };
        let modifiers = u8::from(input.modifiers.shift) * 4
            + u8::from(input.modifiers.alt) * 8
            + u8::from(input.modifiers.control) * 16;
        let motion = if input.action == VtMouseAction::Motion {
            32
        } else {
            0
        };
        if mode.contains(TermMode::SGR_MOUSE) {
            let suffix = if input.action == VtMouseAction::Release {
                'm'
            } else {
                'M'
            };
            return Ok(
                format!("\x1b[<{};{x};{y}{suffix}", button + modifiers + motion).into_bytes(),
            );
        }
        let release_button = if input.action == VtMouseAction::Release {
            3
        } else {
            button
        };
        let code = 32 + release_button + modifiers + motion;
        let utf8 = mode.contains(TermMode::UTF8_MOUSE);
        let limit = if utf8 { 2015 } else { 223 };
        if x > limit || y > limit {
            return Ok(Vec::new());
        }
        let mut out = vec![0x1b, b'[', b'M', code];
        for value in [x + 32, y + 32] {
            if utf8 {
                let mut buf = [0; 4];
                let Some(c) = char::from_u32(value) else {
                    return Ok(Vec::new());
                };
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            } else {
                out.push(value as u8);
            }
        }
        Ok(out)
    }

    /// Report focus transitions only when the application enabled DEC mode 1004.
    pub fn encode_focus(&self, focused: bool) -> &'static [u8] {
        if !self.terminal.lock().mode().contains(TermMode::FOCUS_IN_OUT) {
            b""
        } else if focused {
            b"\x1b[I"
        } else {
            b"\x1b[O"
        }
    }

    /// Encode paste without permitting an embedded bracketed-paste terminator.
    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        let sanitized = text.replace("\x1b[201~", "");
        if self
            .terminal
            .lock()
            .mode()
            .contains(TermMode::BRACKETED_PASTE)
        {
            let mut out = Vec::with_capacity(sanitized.len() + 12);
            out.extend_from_slice(b"\x1b[200~");
            out.extend_from_slice(sanitized.as_bytes());
            out.extend_from_slice(b"\x1b[201~");
            out
        } else {
            sanitized
                .replace("\r\n", "\r")
                .replace('\n', "\r")
                .into_bytes()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TerminalGridSize, VtModifiers};

    fn input(key: &str, modifiers: VtModifiers) -> VtKeyInput {
        VtKeyInput {
            key: key.into(),
            text: None,
            modifiers,
            action: VtKeyAction::Press,
        }
    }

    #[test]
    fn focus_reports_follow_the_live_terminal_mode() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 10).unwrap();
        assert_eq!(vt.encode_focus(true), b"");
        vt.feed(b"\x1b[?1004h");
        assert_eq!(vt.encode_focus(true), b"\x1b[I");
        assert_eq!(vt.encode_focus(false), b"\x1b[O");
        vt.feed(b"\x1b[?1004l");
        assert_eq!(vt.encode_focus(false), b"");
    }

    #[test]
    fn legacy_control_characters_and_shift_control_are_encoded() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 100).unwrap();
        let ctrl = VtModifiers {
            control: true,
            ..Default::default()
        };
        let shift_ctrl = VtModifiers {
            shift: true,
            control: true,
            ..Default::default()
        };
        for (key, bytes) in [
            ("a", 1),
            ("z", 26),
            ("space", 0),
            ("2", 0),
            ("[", 27),
            ("\\", 28),
            ("]", 29),
            ("6", 30),
            ("_", 31),
            ("?", 127),
        ] {
            assert_eq!(
                vt.encode_key(&input(key, ctrl)).unwrap(),
                vec![bytes],
                "{key}"
            );
        }
        assert_eq!(vt.encode_key(&input("A", shift_ctrl)).unwrap(), b"\x01");
        let alt_ctrl = VtModifiers {
            alt: true,
            control: true,
            ..Default::default()
        };
        assert_eq!(vt.encode_key(&input("c", alt_ctrl)).unwrap(), b"\x1b\x03");
    }

    #[test]
    fn unsupported_extended_keys_fail_closed() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 100).unwrap();
        assert!(matches!(
            vt.encode_key(&input("unmapped", VtModifiers::default())),
            Err(VtEngineError::UnsupportedAlacrittyInput)
        ));
        vt.feed(b"\x1b[>1u");
        assert!(
            vt.term_handle()
                .lock()
                .mode()
                .intersects(TermMode::KITTY_KEYBOARD_PROTOCOL)
        );
        assert_eq!(
            vt.encode_key(&input("a", VtModifiers::default())).unwrap(),
            b"a"
        );
        assert!(matches!(
            vt.encode_key(&input("unmapped", VtModifiers::default())),
            Err(VtEngineError::UnsupportedAlacrittyInput)
        ));
    }
}

#[cfg(test)]
mod mouse_tests {
    use super::*;
    use crate::{TerminalGridSize, VtModifiers};

    fn mouse(
        action: VtMouseAction,
        button: Option<VtMouseButton>,
        col: u16,
        row: u16,
    ) -> VtMouseInput {
        VtMouseInput {
            action,
            button,
            modifiers: VtModifiers::default(),
            col,
            row,
            pixel_x: 0.0,
            pixel_y: 0.0,
            cell_width_px: 8,
            cell_height_px: 18,
        }
    }
    #[test]
    fn sgr_reports_clicks_wheel_and_motion_without_duplicates() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 100).unwrap();
        vt.feed(b"\x1b[?1002h\x1b[?1006h");
        assert_eq!(
            vt.encode_mouse(&mouse(VtMouseAction::Motion, None, 3, 1))
                .unwrap(),
            b""
        );
        assert_eq!(
            vt.encode_mouse(&mouse(
                VtMouseAction::Press,
                Some(VtMouseButton::Left),
                3,
                1
            ))
            .unwrap(),
            b"\x1b[<0;4;2M"
        );
        assert_eq!(
            vt.encode_mouse(&mouse(
                VtMouseAction::Motion,
                Some(VtMouseButton::Left),
                4,
                1
            ))
            .unwrap(),
            b"\x1b[<32;5;2M"
        );
        assert_eq!(
            vt.encode_mouse(&mouse(
                VtMouseAction::Motion,
                Some(VtMouseButton::Left),
                4,
                1
            ))
            .unwrap(),
            b""
        );
        assert_eq!(
            vt.encode_mouse(&mouse(
                VtMouseAction::Release,
                Some(VtMouseButton::Left),
                4,
                1
            ))
            .unwrap(),
            b"\x1b[<0;5;2m"
        );
        vt.feed(b"\x1b[?1003h");
        assert_eq!(
            vt.encode_mouse(&mouse(VtMouseAction::Motion, None, 5, 1))
                .unwrap(),
            b"\x1b[<35;6;2M"
        );
        assert_eq!(
            vt.encode_mouse(&mouse(
                VtMouseAction::Press,
                Some(VtMouseButton::WheelDown),
                5,
                1
            ))
            .unwrap(),
            b"\x1b[<65;6;2M"
        );
    }
    #[test]
    fn legacy_and_utf8_coordinates_and_release_are_encoded_safely() {
        let mut vt = AlacrittyCore::new(
            TerminalGridSize {
                cols: 300,
                rows: 10,
                ..Default::default()
            },
            0,
        )
        .unwrap();
        vt.feed(b"\x1b[?1000h");
        assert_eq!(
            vt.encode_mouse(&mouse(
                VtMouseAction::Press,
                Some(VtMouseButton::Right),
                0,
                0
            ))
            .unwrap(),
            b"\x1b[M\x22!!"
        );
        assert_eq!(
            vt.encode_mouse(&mouse(
                VtMouseAction::Release,
                Some(VtMouseButton::Right),
                0,
                0
            ))
            .unwrap(),
            b"\x1b[M\x23!!"
        );
        assert!(
            vt.encode_mouse(&mouse(
                VtMouseAction::Press,
                Some(VtMouseButton::Left),
                250,
                0
            ))
            .unwrap()
            .is_empty()
        );
        vt.feed(b"\x1b[?1005h");
        assert_eq!(
            vt.encode_mouse(&mouse(
                VtMouseAction::Press,
                Some(VtMouseButton::Left),
                250,
                0
            ))
            .unwrap(),
            b"\x1b[M \xc4\x9b!"
        );
        vt.feed(b"\x1b[?1000l");
        assert!(
            vt.encode_mouse(&mouse(
                VtMouseAction::Press,
                Some(VtMouseButton::Left),
                0,
                0
            ))
            .unwrap()
            .is_empty()
        );
    }
}

#[cfg(test)]
mod kitty_tests {
    use super::*;
    use crate::{TerminalGridSize, VtModifiers};
    fn key(
        name: &str,
        text: Option<&str>,
        modifiers: VtModifiers,
        action: VtKeyAction,
    ) -> VtKeyInput {
        VtKeyInput {
            key: name.into(),
            text: text.map(str::to_owned),
            modifiers,
            action,
        }
    }
    #[test]
    fn disambiguation_preserves_text_and_encodes_control_and_navigation() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 10).unwrap();
        vt.feed(b"\x1b[>1u");
        let plain = VtModifiers::default();
        let ctrl = VtModifiers {
            control: true,
            ..plain
        };
        assert_eq!(
            vt.encode_key(&key("a", Some("a"), plain, VtKeyAction::Press))
                .unwrap(),
            b"a"
        );
        assert_eq!(
            vt.encode_key(&key("c", None, ctrl, VtKeyAction::Press))
                .unwrap(),
            b"\x1b[99;5u"
        );
        assert_eq!(
            vt.encode_key(&key("escape", None, plain, VtKeyAction::Press))
                .unwrap(),
            b"\x1b[27u"
        );
        assert_eq!(
            vt.encode_key(&key("up", None, ctrl, VtKeyAction::Press))
                .unwrap(),
            b"\x1b[1;5A"
        );
        assert_eq!(
            vt.encode_key(&key("enter", None, plain, VtKeyAction::Press))
                .unwrap(),
            b"\r"
        );
        assert!(
            vt.encode_key(&key("up", None, plain, VtKeyAction::Release))
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn release_does_not_move_scrollback() {
        let mut vt = AlacrittyCore::new(
            TerminalGridSize {
                cols: 20,
                rows: 2,
                ..Default::default()
            },
            10,
        )
        .unwrap();
        vt.feed(b"one\r\ntwo\r\nthree\x1b[>11u");
        vt.scroll(Scroll::Top);
        let before = vt.term_handle().lock().grid().display_offset();
        assert!(before > 0);
        let release = key("a", None, VtModifiers::default(), VtKeyAction::Release);
        assert_eq!(vt.encode_key(&release).unwrap(), b"\x1b[97;1:3u");
        assert_eq!(vt.term_handle().lock().grid().display_offset(), before);
        let press = key("a", Some("a"), VtModifiers::default(), VtKeyAction::Press);
        vt.encode_key(&press).unwrap();
        assert_eq!(vt.term_handle().lock().grid().display_offset(), 0);
    }

    #[test]
    fn all_keys_events_and_associated_text() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 10).unwrap();
        vt.feed(b"\x1b[>31u");
        let shift = VtModifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            vt.encode_key(&key("a", Some("A"), shift, VtKeyAction::Press))
                .unwrap(),
            b"\x1b[97:65;2;65u"
        );
        assert_eq!(
            vt.encode_key(&key("a", Some("A"), shift, VtKeyAction::Repeat))
                .unwrap(),
            b"\x1b[97:65;2:2;65u"
        );
        assert_eq!(
            vt.encode_key(&key("a", None, shift, VtKeyAction::Release))
                .unwrap(),
            b"\x1b[97;2:3u"
        );
        assert_eq!(
            vt.encode_key(&key("up", None, Default::default(), VtKeyAction::Release))
                .unwrap(),
            b"\x1b[1;1:3A"
        );
        vt.feed(b"\x1b[<u");
        assert_eq!(
            vt.encode_key(&key("a", Some("a"), Default::default(), VtKeyAction::Press))
                .unwrap(),
            b"a"
        );
    }
}
