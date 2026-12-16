//! Terminal keyboard encoding ported from tty7.
//!
//! The encoder turns a gpui [`Keystroke`] into the bytes a terminal application
//! expects. It follows the modes the application negotiated through DECSET:
//! DECCKM for cursor keys, and the kitty keyboard protocol for disambiguated
//! and report-all-keys encoding.

use alacritty_terminal::term::TermMode;
use gpui::{App, Bounds, InputHandler, Pixels, UTF16Selection, Window};

use crate::TerminalView;

/// Everything about the terminal's current state that changes how a keystroke
/// is encoded: keyboard modes and the PTY that receives the bytes.
#[derive(Clone, Copy, Default)]
pub struct KeyFlags {
    disambiguate: bool,
    report_all_keys: bool,
    report_text: bool,
    /// DECCKM. ncurses apps turn this on via `smkx` and then only recognise the
    /// SS3 form of the arrow keys, because that is what `kcuu1` & co. spell.
    app_cursor: bool,
    local_conpty: bool,
}

impl KeyFlags {
    pub fn from_mode(mode: &TermMode) -> Self {
        Self {
            disambiguate: mode.contains(TermMode::DISAMBIGUATE_ESC_CODES),
            report_all_keys: mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC),
            report_text: mode.contains(TermMode::REPORT_ASSOCIATED_TEXT),
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            local_conpty: false,
        }
    }

    pub fn from_mode_with_local_conpty(mode: &TermMode, local_conpty: bool) -> Self {
        Self {
            local_conpty,
            ..Self::from_mode(mode)
        }
    }

    pub fn kitty_active(self) -> bool {
        self.disambiguate || self.report_all_keys
    }

    pub fn legacy_newline_bytes(self) -> &'static [u8] {
        if self.local_conpty {
            // ConPTY decodes bare LF as Ctrl+Enter. Explicit Ctrl+J events
            // preserve the key for native readers and still produce LF for
            // VT readers such as ssh and WSL.
            b"\x1b[74;36;10;1;8;1_\x1b[74;36;10;0;8;1_"
        } else {
            b"\n"
        }
    }

    pub fn app_cursor(self) -> bool {
        self.app_cursor
    }
}

pub fn reshape_option_keystroke(
    ks: &gpui::Keystroke,
    option_as_alt: bool,
) -> Option<gpui::Keystroke> {
    let m = &ks.modifiers;
    if !m.alt || m.platform || m.control {
        return None;
    }
    if option_as_alt {
        let mut chars = ks.key.chars();
        let base = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        let ch = if m.shift {
            base.to_uppercase().to_string()
        } else {
            base.to_string()
        };
        if ks.key_char.as_deref() == Some(ch.as_str()) {
            return None;
        }
        let mut out = ks.clone();
        out.key_char = Some(ch);
        Some(out)
    } else {
        let ch = ks.key_char.as_deref()?;
        if ch.is_empty() || ch.chars().any(|c| c < '\u{20}' || c == '\u{7f}') {
            return None;
        }
        let mut out = ks.clone();
        out.modifiers.alt = false;
        Some(out)
    }
}

/// Whether a printable keystroke should be delivered through the IME instead of
/// being encoded and written to the PTY directly.
pub fn defer_to_ime(ks: &gpui::Keystroke, flags: KeyFlags) -> bool {
    if flags.report_all_keys {
        return false;
    }
    let m = &ks.modifiers;
    if m.control || m.platform || m.function || m.alt {
        return false;
    }
    ks.key_char
        .as_deref()
        .is_some_and(|ch| !ch.is_empty() && ch.chars().all(|c| c >= '\u{20}' && c != '\u{7f}'))
}

/// An Option-as-Alt chord is a meta chord and must bypass the IME on macOS.
pub fn meta_chord_bypasses_ime(ks: &gpui::Keystroke, option_as_alt: bool) -> bool {
    let m = &ks.modifiers;
    option_as_alt && m.alt && !m.platform && !m.control
}

pub fn keystroke_to_bytes(ks: &gpui::Keystroke, flags: KeyFlags) -> Option<Vec<u8>> {
    if flags.kitty_active() && !ks.modifiers.platform {
        if let Some(bytes) = encode_kitty(ks, flags) {
            return Some(bytes);
        }
    }
    legacy_keystroke_to_bytes(ks, flags)
}

pub fn tab_bytes(shift: bool, flags: KeyFlags) -> Vec<u8> {
    if flags.kitty_active() && (shift || flags.report_all_keys) {
        if shift {
            b"\x1b[9;2u".to_vec()
        } else {
            b"\x1b[9u".to_vec()
        }
    } else if shift {
        b"\x1b[Z".to_vec()
    } else {
        b"\t".to_vec()
    }
}

/// xterm's modifier parameter: 1 plus a bitmask of shift/alt/control. The
/// platform (cmd) modifier has no xterm encoding and is deliberately left out.
fn xterm_mods(m: &gpui::Modifiers) -> u32 {
    1 + u32::from(m.shift) + 2 * u32::from(m.alt) + 4 * u32::from(m.control)
}

fn encode_kitty(ks: &gpui::Keystroke, kitty: KeyFlags) -> Option<Vec<u8>> {
    let m = &ks.modifiers;
    let mods = xterm_mods(m);

    if ks.key.as_str() == "escape" {
        return Some(csi_u(27, mods, None));
    }

    let legacy_ctrl_code = match ks.key.as_str() {
        "enter" => Some(13u32),
        "tab" => Some(9),
        "backspace" => Some(127),
        _ => None,
    };
    if let Some(code) = legacy_ctrl_code {
        if mods == 1 && !kitty.report_all_keys {
            return None;
        }
        return Some(csi_u(code, mods, None));
    }

    // F3 is the one function key the kitty protocol does not share with
    // terminfo. Its first version allowed both `CSI R` and `CSI 13~`, then
    // dropped the letter form outright: `CSI 1;2R` is also a Cursor Position
    // Report for row 1, column 2, so a client that negotiated the protocol
    // cannot tell Shift+F3 from an answer to its own DSR. The table gives F3
    // as `CSI 13~` alone -- the VT220 `kf3` -- so that is what an app that
    // asked for the protocol is told, while the legacy path below keeps the
    // `\EOR` our `$TERM` spells.
    if ks.key.as_str() == "f3" {
        let s = if mods == 1 {
            "\x1b[13~".to_string()
        } else {
            format!("\x1b[13;{mods}~")
        };
        return Some(s.into_bytes());
    }

    if let Some(seq) = functional_key(ks.key.as_str(), mods, kitty.app_cursor()) {
        return Some(seq);
    }

    if let Some(code) = kitty_function_key(ks.key.as_str()) {
        return Some(csi_u(code, mods, None));
    }

    let modified = m.control || m.alt;
    if modified || kitty.report_all_keys {
        if let Some(code) = text_key_code(ks) {
            let text = kitty.report_text.then(|| associated_text(ks)).flatten();
            return Some(csi_u(code, mods, text.as_deref()));
        }
    }

    None
}

fn csi_u(code: u32, mods: u32, text: Option<&[u32]>) -> Vec<u8> {
    let mut s = format!("\x1b[{code}");
    match text {
        Some(cps) => {
            let joined = cps.iter().map(u32::to_string).collect::<Vec<_>>().join(":");
            s.push_str(&format!(";{mods};{joined}"));
        }
        None if mods != 1 => s.push_str(&format!(";{mods}")),
        None => {}
    }
    s.push('u');
    s.into_bytes()
}

/// The cursor, editing and function keys, encoded the way `xterm-256color`'s terminfo
/// says they are — which is what we advertise in `$TERM`, and what ncurses
/// matches against byte for byte.
///
/// Unmodified, the letter keys follow DECCKM: `CSI A` normally, `SS3 A` once
/// the app has turned on application cursor keys (`smkx`). Modified, they are
/// always the `CSI 1;<mods>A` form — xterm ignores DECCKM there, and so does
/// terminfo (`kUP3=\E[1;3A` and friends).
fn functional_key(key: &str, mods: u32, app_cursor: bool) -> Option<Vec<u8>> {
    let letter = match key {
        "up" => Some('A'),
        "down" => Some('B'),
        "right" => Some('C'),
        "left" => Some('D'),
        "home" => Some('H'),
        "end" => Some('F'),
        _ => None,
    };
    if let Some(l) = letter {
        let s = match (mods, app_cursor) {
            (1, false) => format!("\x1b[{l}"),
            (1, true) => format!("\x1bO{l}"),
            _ => format!("\x1b[1;{mods}{l}"),
        };
        return Some(s.into_bytes());
    }
    if let Some(form) = function_key(key) {
        let s = match form {
            // `kf1=\EOP` .. `kf4=\EOS`, and modified the `CSI 1;<mods>` form
            // the cursor keys use — terminfo spells Shift+F1 `kf13=\E[1;2P`.
            // DECCKM has no say here: unlike `kcuu1`, `kf1` is SS3 under both
            // `smkx` and `rmkx`.
            FunctionKey::Ss3(l) if mods == 1 => format!("\x1bO{l}"),
            FunctionKey::Ss3(l) => format!("\x1b[1;{mods}{l}"),
            FunctionKey::Tilde(n) if mods == 1 => format!("\x1b[{n}~"),
            FunctionKey::Tilde(n) => format!("\x1b[{n};{mods}~"),
        };
        return Some(s.into_bytes());
    }
    let num = match key {
        "insert" => Some(2u32),
        "delete" => Some(3),
        "pageup" => Some(5),
        "pagedown" => Some(6),
        _ => None,
    };
    if let Some(n) = num {
        let s = if mods != 1 {
            format!("\x1b[{n};{mods}~")
        } else {
            format!("\x1b[{n}~")
        };
        return Some(s.into_bytes());
    }
    None
}

/// The two shapes `xterm-256color` gives a function key.
enum FunctionKey {
    /// `SS3 <letter>` unmodified, `CSI 1;<mods> <letter>` with a modifier.
    Ss3(char),
    /// `CSI <n> ~`, or `CSI <n>;<mods> ~` with a modifier.
    Tilde(u32),
}

/// `f1`..`f12` — the name gpui gives these keys on all three platforms, and
/// the range `xterm-256color` gives a key of its own.
///
/// The numbering is the PC-style table xterm has used since patch #94 and the
/// one `kf5`..`kf12` spell: it starts at 15 and skips both 16 and 22, because
/// those two were DEC's "do" and "help" on the VT220 keypad. Guessing a
/// contiguous run here is the classic way to make F6 arrive as F5.
///
/// This deliberately stops at F12. In the entry we advertise, `kf13` onwards
/// are not further keys — they are the *modified* forms of F1..F8 (`kf13` is
/// `\E[1;2P`, Shift+F1), which the `mods` parameter above already produces.
/// A physical F13 therefore has no encoding of its own under this `$TERM`;
/// sending the VT220 `\E[25~` for it would hand ncurses a sequence its own
/// table reads back as Shift+F1, which is worse than sending nothing.
/// `kitty_function_key` picks them up for the one protocol that *can* name
/// them without that clash.
fn function_key(key: &str) -> Option<FunctionKey> {
    Some(match key {
        "f1" => FunctionKey::Ss3('P'),
        "f2" => FunctionKey::Ss3('Q'),
        "f3" => FunctionKey::Ss3('R'),
        "f4" => FunctionKey::Ss3('S'),
        "f5" => FunctionKey::Tilde(15),
        "f6" => FunctionKey::Tilde(17),
        "f7" => FunctionKey::Tilde(18),
        "f8" => FunctionKey::Tilde(19),
        "f9" => FunctionKey::Tilde(20),
        "f10" => FunctionKey::Tilde(21),
        "f11" => FunctionKey::Tilde(23),
        "f12" => FunctionKey::Tilde(24),
        _ => return None,
    })
}

/// `f13`..`f24`, encodable only once the kitty protocol is negotiated. Kitty
/// gives them codepoints of its own in the private use area — `CSI 57376 u` is
/// F13, up to `CSI 57387 u` for F24 — so the ambiguity that stops
/// `function_key` at F12 does not arise: nothing else in that protocol spells
/// 57376. An app that never asked for the protocol still gets nothing, because
/// there is nothing in `xterm-256color` to send it.
fn kitty_function_key(key: &str) -> Option<u32> {
    let n: u32 = key.strip_prefix('f')?.parse().ok()?;
    (13..=24).contains(&n).then(|| 57376 + (n - 13))
}

/// Whether a key name is one of the function keys — the range that means
/// nothing to a text editor and everything to a shell. The inline editor asks
/// this to know a keystroke it holds no meaning for but the shell does; it
/// still only hands over what actually encodes, which for F13 and up is the
/// kitty path alone.
pub fn is_function_key(key: &str) -> bool {
    function_key(key).is_some() || kitty_function_key(key).is_some()
}

fn text_key_code(ks: &gpui::Keystroke) -> Option<u32> {
    match ks.key.as_str() {
        "space" => Some(0x20),
        key => {
            let mut chars = key.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            Some(c.to_ascii_lowercase() as u32)
        }
    }
}

fn associated_text(ks: &gpui::Keystroke) -> Option<Vec<u32>> {
    let ch = ks.key_char.as_deref()?;
    let cps: Vec<u32> = ch
        .chars()
        .map(|c| c as u32)
        .filter(|&c| c >= 0x20 && !(0x7f..=0x9f).contains(&c))
        .collect();
    (!cps.is_empty()).then_some(cps)
}

/// The C0 control byte a `Ctrl+<key>` chord stands for, or `None` when the
/// chord is not a control code at all.
///
/// The letters fold onto `0x01..=0x1A` — `Ctrl+A` is 1, `Ctrl+Z` is 26 — which
/// is the whole alphabet in one line instead of twenty-six. The rest is the
/// VT-220 table (chapter 3.2.5): the digits 2..8, and beside each the
/// punctuation that shares its key, because `Ctrl+^` is typed as Ctrl+Shift+6
/// and every platform hands that over as `^` with the Shift already spent.
///
/// `Ctrl+/` is not in that table. xterm and every terminal since encode it as
/// US and editors bind against it — vim's `<C-/>` — but unlike `Ctrl+[` and
/// its neighbours no keyboard layer folds it into a control byte for us, so it
/// has to be spelled out here. `Ctrl+-` is deliberately absent: off macOS that
/// is Decrease Font Size, and the chord this table owes readline's undo is
/// `Ctrl+_`, which arrives as `_`.
fn ctrl_c0(key: &str) -> Option<u8> {
    if let [b] = key.as_bytes()
        && b.is_ascii_alphabetic()
    {
        return Some(b.to_ascii_uppercase() & 0x1f);
    }
    Some(match key {
        "space" | "2" | "@" => 0x00,
        "3" | "[" => 0x1b,
        "4" | "\\" => 0x1c,
        "5" | "]" => 0x1d,
        "6" | "^" => 0x1e,
        "7" | "_" | "/" => 0x1f,
        "8" | "?" => 0x7f,
        _ => return None,
    })
}

fn legacy_keystroke_to_bytes(ks: &gpui::Keystroke, flags: KeyFlags) -> Option<Vec<u8>> {
    let m = &ks.modifiers;
    let key = ks.key.as_str();

    if m.control && !m.platform {
        if let Some(b) = ctrl_c0(key) {
            if b == b'\n' && !m.alt && !m.shift {
                return Some(flags.legacy_newline_bytes().to_vec());
            }
            if m.alt {
                return Some(vec![0x1b, b]);
            }
            return Some(vec![b]);
        }
    }

    if let Some(seq) = functional_key(key, xterm_mods(m), flags.app_cursor()) {
        return Some(seq);
    }

    let seq: Option<&[u8]> = match key {
        "enter" => Some(b"\r"),
        "tab" => Some(b"\t"),
        "backspace" => Some(b"\x7f"),
        "escape" => Some(b"\x1b"),
        _ => None,
    };
    if let Some(seq) = seq {
        if m.alt {
            let mut v = vec![0x1b];
            v.extend_from_slice(seq);
            return Some(v);
        }
        return Some(seq.to_vec());
    }

    if m.platform {
        return None;
    }
    if let Some(ch) = &ks.key_char {
        if !ch.is_empty() {
            let mut v = Vec::new();
            if m.alt {
                v.push(0x1b);
            }
            v.extend_from_slice(ch.as_bytes());
            return Some(v);
        }
    }
    None
}

/// Routes platform text input (IME composition and commits) to the terminal.
///
/// Ported from tty7's `TerminalInputHandler`, adapted to gpui-pre's
/// [`InputHandler`], whose `prefers_ime_for_printable_keys` no longer receives
/// the triggering keystroke. Option-as-Alt chords are therefore detected in
/// [`TerminalView::on_key_down`](crate::TerminalView) and encoded there instead
/// of being deferred to the IME.
pub struct TerminalInputHandler {
    view: gpui::Entity<TerminalView>,
    cursor_bounds: Option<Bounds<Pixels>>,
}

impl TerminalInputHandler {
    pub fn new(view: gpui::Entity<TerminalView>, cursor_bounds: Option<Bounds<Pixels>>) -> Self {
        Self {
            view,
            cursor_bounds,
        }
    }
}

impl InputHandler for TerminalInputHandler {
    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(
        &mut self,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<std::ops::Range<usize>> {
        let marked = &self.view.read(cx).marked_text;
        if marked.is_empty() {
            None
        } else {
            Some(0..marked.encode_utf16().count())
        }
    }

    fn text_for_range(
        &mut self,
        _range_utf16: std::ops::Range<usize>,
        _adjusted: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<String> {
        None
    }

    fn replace_text_in_range(
        &mut self,
        _replacement_range: Option<std::ops::Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut App,
    ) {
        let text = text.to_string();
        self.view.update(cx, |view, cx| {
            view.clear_marked_text(cx);
            view.input_text(&text, cx);
        });
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range_utf16: Option<std::ops::Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<std::ops::Range<usize>>,
        _window: &mut Window,
        cx: &mut App,
    ) {
        let new_text = new_text.to_string();
        self.view
            .update(cx, |view, cx| view.set_marked_text(new_text, cx));
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut App) {
        self.view.update(cx, |view, cx| view.clear_marked_text(cx));
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        let mut bounds = self.cursor_bounds?;
        // The terminal grid is one cell per UTF-16 unit; there is no shaped
        // text to measure, so advance the anchor by whole cells.
        let cell_width = self.view.read(cx).fallback_metrics().cell_w;
        bounds.origin.x += cell_width * range_utf16.start as f32;
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        _point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<usize> {
        None
    }

    fn apple_press_and_hold_enabled(&mut self) -> bool {
        false
    }

    /// gpui-pre dropped the triggering `Keystroke` from this callback, so the
    /// Option-as-Alt check moved into `TerminalView::on_key_down`.
    fn prefers_ime_for_printable_keys(&mut self, window: &mut Window, cx: &mut App) -> bool {
        if self.view.read(cx).key_flags().report_all_keys {
            return false;
        }
        if window.has_pending_keystrokes() {
            return false;
        }
        // An Option-as-Alt chord is a meta chord, not composition input. The
        // macOS backend asks this before gpui dispatch, so returning false here
        // is what lets the chord reach `on_key_down` and be encoded even while
        // a CJK IME is active.
        #[cfg(target_os = "macos")]
        {
            let m = window.modifiers();
            if crate::MACOS_OPTION_AS_ALT && m.alt && !m.platform && !m.control {
                return false;
            }
        }
        !cfg!(target_os = "linux")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        KeyFlags, defer_to_ime, keystroke_to_bytes, meta_chord_bypasses_ime,
        reshape_option_keystroke, tab_bytes,
    };
    use alacritty_terminal::term::TermMode;
    use gpui::{Keystroke, Modifiers};

    fn ks(key: &str, ch: Option<&str>, m: Modifiers) -> Keystroke {
        Keystroke {
            key: key.into(),
            key_char: ch.map(Into::into),
            modifiers: m,
        }
    }

    #[test]
    fn keyboard_encoding_matches_modes() {
        let legacy = KeyFlags::default();
        assert_eq!(
            keystroke_to_bytes(&ks("up", None, Modifiers::default()), legacy),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            keystroke_to_bytes(
                &ks(
                    "c",
                    Some("c"),
                    Modifiers {
                        control: true,
                        ..Default::default()
                    }
                ),
                legacy
            ),
            Some(vec![0x03])
        );
        assert_eq!(tab_bytes(true, legacy), b"\x1b[Z");
        let app = KeyFlags::from_mode(&TermMode::APP_CURSOR);
        assert_eq!(
            keystroke_to_bytes(&ks("up", None, Modifiers::default()), app),
            Some(b"\x1bOA".to_vec())
        );
        let kitty = KeyFlags::from_mode(&TermMode::DISAMBIGUATE_ESC_CODES);
        assert_eq!(
            keystroke_to_bytes(&ks("a", Some("a"), Modifiers::default()), kitty),
            Some(b"a".to_vec())
        );
        let report_all = KeyFlags::from_mode(&TermMode::REPORT_ALL_KEYS_AS_ESC);
        assert_eq!(
            keystroke_to_bytes(&ks("a", Some("a"), Modifiers::default()), report_all),
            Some(b"\x1b[97u".to_vec())
        );
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        assert_eq!(
            keystroke_to_bytes(&ks("a", Some("a"), ctrl), kitty),
            Some(b"\x1b[97;5u".to_vec())
        );
    }

    #[test]
    fn defer_to_ime_gates_printable_text() {
        let plain = ks("a", Some("a"), Modifiers::default());
        assert!(defer_to_ime(&plain, KeyFlags::default()));

        let ctrl = ks(
            "a",
            Some("a"),
            Modifiers {
                control: true,
                ..Default::default()
            },
        );
        assert!(!defer_to_ime(&ctrl, KeyFlags::default()));

        let report_all = KeyFlags::from_mode(&TermMode::REPORT_ALL_KEYS_AS_ESC);
        assert!(!defer_to_ime(&plain, report_all));
    }

    #[test]
    fn defer_to_ime_rules() {
        let plain = gpui::Keystroke {
            key: "a".into(),
            key_char: Some("a".into()),
            ..Default::default()
        };
        assert!(defer_to_ime(&plain, KeyFlags::default()));
        let ctrl = gpui::Keystroke {
            key: "a".into(),
            key_char: Some("a".into()),
            modifiers: gpui::Modifiers {
                control: true,
                ..Default::default()
            },
        };
        assert!(!defer_to_ime(&ctrl, KeyFlags::default()));
        let report_all = KeyFlags::from_mode(&TermMode::REPORT_ALL_KEYS_AS_ESC);
        assert!(!defer_to_ime(&plain, report_all));
        assert!(!meta_chord_bypasses_ime(&ctrl, true));
    }

    #[test]
    fn meta_chords_skip_the_ime_only_when_option_is_meta() {
        let alt = Modifiers {
            alt: true,
            ..Default::default()
        };
        let option_b = ks("b", Some("∫"), alt);
        assert!(meta_chord_bypasses_ime(&option_b, true));
        assert!(!meta_chord_bypasses_ime(&option_b, false));

        assert!(!meta_chord_bypasses_ime(
            &ks("n", Some("n"), Modifiers::default()),
            true
        ));
        let cmd_alt = Modifiers {
            alt: true,
            platform: true,
            ..Default::default()
        };
        assert!(!meta_chord_bypasses_ime(&ks("b", None, cmd_alt), true));
        let ctrl_alt = Modifiers {
            alt: true,
            control: true,
            ..Default::default()
        };
        assert!(!meta_chord_bypasses_ime(&ks("b", None, ctrl_alt), true));
        // Named keys are meta chords too; the encoder spells their modifiers.
        assert!(meta_chord_bypasses_ime(&ks("left", None, alt), true));
    }

    #[test]
    fn option_reshape_rewrites_composed_alt_text() {
        let alt = Modifiers {
            alt: true,
            ..Default::default()
        };
        let option_b = ks("b", Some("∫"), alt);

        let reshaped =
            reshape_option_keystroke(&option_b, true).expect("rewritten to the base key");
        assert_eq!(reshaped.key_char.as_deref(), Some("b"));
        assert_eq!(
            keystroke_to_bytes(&reshaped, KeyFlags::default()),
            Some(b"\x1bb".to_vec())
        );

        // Option-as-Alt off: the composed character is sent bare, without meta.
        let bare = reshape_option_keystroke(&option_b, false).expect("composed text");
        assert!(!bare.modifiers.alt);
        assert_eq!(
            keystroke_to_bytes(&bare, KeyFlags::default()),
            Some("∫".as_bytes().to_vec())
        );

        // Named keys and Ctrl chords are left to the encoder.
        assert!(reshape_option_keystroke(&ks("up", None, alt), true).is_none());
        let ctrl_alt = Modifiers {
            alt: true,
            control: true,
            ..Default::default()
        };
        assert!(reshape_option_keystroke(&ks("c", None, ctrl_alt), true).is_none());
    }

    /// Encoding is on the input latency path, so keep a rough cost per key
    /// visible. Not part of the default suite; run with
    /// `cargo test -p metroterm-terminal keystroke_encode_throughput -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn keystroke_encode_throughput() {
        use std::hint::black_box;
        use std::time::Instant;

        const N: usize = 100_000;
        let plain = Modifiers::default();
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        let alt = Modifiers {
            alt: true,
            ..Default::default()
        };

        // A representative mix: printable text, cursor keys, Ctrl chords,
        // Alt chords and function keys.
        let keys = [
            ks("a", Some("a"), plain),
            ks("z", Some("z"), plain),
            ks("space", Some(" "), plain),
            ks("up", None, plain),
            ks("down", None, plain),
            ks("left", None, plain),
            ks("right", None, plain),
            ks("c", Some("c"), ctrl),
            ks("d", Some("d"), ctrl),
            ks("a", Some("a"), ctrl),
            ks("left", None, alt),
            ks("f1", None, plain),
            ks("f5", None, plain),
            ks("f12", None, plain),
        ];
        let flags = [
            KeyFlags::default(),
            KeyFlags::from_mode(&TermMode::APP_CURSOR),
            KeyFlags::from_mode(&TermMode::DISAMBIGUATE_ESC_CODES),
            KeyFlags::from_mode(&TermMode::REPORT_ALL_KEYS_AS_ESC),
        ];

        for (i, key) in keys.iter().enumerate() {
            black_box(keystroke_to_bytes(key, flags[i % flags.len()]));
        }

        let start = Instant::now();
        let mut sink = 0usize;
        for i in 0..N {
            let f = flags[i % flags.len()];
            if i % 8 == 7 {
                sink += tab_bytes(i % 16 == 7, f).len();
            } else if let Some(bytes) = keystroke_to_bytes(&keys[i % keys.len()], f) {
                sink += bytes.len();
            }
        }
        let elapsed = start.elapsed();
        let per_key_us = elapsed.as_secs_f64() * 1_000_000.0 / N as f64;
        println!(
            "keystroke_encode_throughput: {N} keys in {elapsed:?} => {per_key_us:.3} us/key (sink={sink})"
        );
    }
}
