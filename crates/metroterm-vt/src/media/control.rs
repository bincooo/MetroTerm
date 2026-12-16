//! Observe only graphics-related reset controls; Alacritty remains the VT parser
//! responsible for all terminal state and events.
use vte::{Params, Parser, Perform};

pub(crate) struct GraphicsControls {
    parser: Parser,
    pub sixel: icy_sixel::SixelDecoder,
    /// DECSDM set: draw at the viewport origin without scrolling.
    pub sixel_display_mode: bool,
}

impl Default for GraphicsControls {
    fn default() -> Self {
        Self {
            parser: Parser::new(),
            sixel: icy_sixel::SixelDecoder::new(),
            sixel_display_mode: false,
        }
    }
}

impl GraphicsControls {
    /// Returns true when a full terminal reset (RIS) was parsed.
    pub fn observe(&mut self, data: &[u8]) -> bool {
        let mut hard_reset = false;
        self.parser.advance(
            &mut GraphicsEvents {
                sixel: &mut self.sixel,
                display_mode: &mut self.sixel_display_mode,
                hard_reset: &mut hard_reset,
            },
            data,
        );
        hard_reset
    }
}

struct GraphicsEvents<'a> {
    sixel: &'a mut icy_sixel::SixelDecoder,
    display_mode: &'a mut bool,
    hard_reset: &'a mut bool,
}
impl Perform for GraphicsEvents<'_> {
    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if !ignore && intermediates.is_empty() && byte == b'c' {
            self.sixel.reset_palette(); // RIS
            *self.display_mode = false;
            *self.hard_reset = true;
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if ignore {
            return;
        }
        let graphics_palette_reset = intermediates == b"?"
            && action == 'S'
            && params
                .iter()
                .map(|p| p.first().copied().unwrap_or_default())
                .eq([1, 2]);
        if intermediates == b"!" && action == 'p' {
            self.sixel.reset_palette(); // DECSTR
            *self.display_mode = false;
        } else if graphics_palette_reset {
            self.sixel.reset_palette();
        } else if intermediates == b"?"
            && matches!(action, 'h' | 'l')
            && params.iter().any(|p| p == [80])
        {
            *self.display_mode = action == 'h';
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observes_fragmented_mode_and_reset_controls_not_string_payloads() {
        let mut controls = GraphicsControls::default();
        controls.observe(b"\x1b]2;?80h [!p\x07text");
        assert!(!controls.sixel_display_mode);
        for byte in b"\x1b[?25;80h" {
            controls.observe(std::slice::from_ref(byte));
        }
        assert!(controls.sixel_display_mode);
        controls.observe(b"\x1b[?80l");
        assert!(!controls.sixel_display_mode);
        controls.observe(b"\x1b[?80h\x1b[!p");
        assert!(!controls.sixel_display_mode);
        controls.observe(b"\x1b[?80h\x1bc");
        assert!(!controls.sixel_display_mode);
        controls.observe(b"\x1b[?80h\x1b[?1;2S");
        assert!(
            controls.sixel_display_mode,
            "palette reset is not a mode reset"
        );
    }
}
