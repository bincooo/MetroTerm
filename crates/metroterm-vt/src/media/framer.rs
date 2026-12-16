//! Bounded, streaming extraction of image strings from terminal output.
//! Other terminal bytes are returned unchanged and in order. Image events are
//! processed by the session's bounded codecs and graphics-protocol gate.
use super::MAX_ENCODED_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageProtocol {
    Iterm,
    Sixel,
    Kitty,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Terminal(Vec<u8>),
    /// OSC payload begins with `File=`; SIXEL includes its `ESC P...q` prefix.
    Image(ImageProtocol, Vec<u8>),
    /// An image exceeded the wire budget and was discarded through its terminator.
    Dropped(ImageProtocol),
}

#[derive(Debug)]
enum State {
    Ground,
    Escape,
    OscPrefix(Vec<u8>),
    DcsPrefix(Vec<u8>),
    ApcPrefix,
    OtherString {
        osc: bool,
    },
    OtherEscape,
    Image {
        protocol: ImageProtocol,
        data: Vec<u8>,
        overflow: bool,
    },
    ImageEscape {
        protocol: ImageProtocol,
        data: Vec<u8>,
        overflow: bool,
    },
}

/// Dispatch a byte following an ESC introducer, preserving it as terminal
/// output when it does not begin a supported control string.
fn escape_next(byte: u8, terminal: &mut Vec<u8>) -> State {
    match byte {
        b']' => State::OscPrefix(b"\x1b]".to_vec()),
        b'P' => State::DcsPrefix(b"\x1bP".to_vec()),
        b'_' => State::ApcPrefix,
        b'^' | b'X' => {
            terminal.extend_from_slice(&[0x1b, byte]);
            State::OtherString { osc: false }
        }
        0x1b => {
            terminal.push(0x1b);
            State::Escape
        }
        _ => {
            terminal.extend_from_slice(&[0x1b, byte]);
            State::Ground
        }
    }
}

/// Stateful image-string extractor. Seven-bit ESC introducers and ST/BEL are
/// supported; it never interprets UTF-8 continuation bytes as C1 controls.
#[derive(Debug)]
pub struct ImageFramer {
    state: State,
}
impl Default for ImageFramer {
    fn default() -> Self {
        Self {
            state: State::Ground,
        }
    }
}

impl ImageFramer {
    /// Incrementally process bytes. A partial image/prefix survives arbitrary
    /// chunk boundaries. A partial image is capped at `MAX_ENCODED_BYTES`;
    /// completed frames accumulate in the returned vector, so callers should
    /// feed bounded chunks when processing untrusted or very large inputs.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Frame> {
        let mut out = Vec::new();
        let mut terminal = Vec::new();
        for &byte in bytes {
            let state = std::mem::replace(&mut self.state, State::Ground);
            self.state = match state {
                State::Ground => {
                    if byte == 0x1b {
                        State::Escape
                    } else {
                        terminal.push(byte);
                        State::Ground
                    }
                }
                State::Escape => escape_next(byte, &mut terminal),
                State::ApcPrefix => match byte {
                    b'G' => {
                        terminal.extend_from_slice(b"\x1b\x18");
                        flush_terminal(&mut terminal, &mut out);
                        State::Image {
                            protocol: ImageProtocol::Kitty,
                            data: Vec::new(),
                            overflow: false,
                        }
                    }
                    0x1b => {
                        terminal.extend_from_slice(b"\x1b_");
                        State::Escape
                    }
                    0x18 | 0x1a => {
                        terminal.extend_from_slice(&[0x1b, b'_', byte]);
                        State::Ground
                    }
                    _ => {
                        terminal.extend_from_slice(&[0x1b, b'_', byte]);
                        State::OtherString { osc: false }
                    }
                },
                State::OscPrefix(mut prefix) => {
                    if byte == 0x1b {
                        terminal.extend_from_slice(&prefix);
                        State::Escape
                    } else {
                        prefix.push(byte);
                        const IMAGE_PREFIX: &[u8] = b"\x1b]1337;File=";
                        if prefix == IMAGE_PREFIX {
                            // Reproduce the original ESC's cancellation of any
                            // preceding incomplete VT sequence, even when decode fails.
                            terminal.extend_from_slice(b"\x1b\x18");
                            flush_terminal(&mut terminal, &mut out);
                            State::Image {
                                protocol: ImageProtocol::Iterm,
                                data: b"File=".to_vec(),
                                overflow: false,
                            }
                        } else if IMAGE_PREFIX.starts_with(&prefix) {
                            State::OscPrefix(prefix)
                        } else {
                            terminal.extend_from_slice(&prefix);
                            if matches!(byte, 0x07 | 0x18 | 0x1a) {
                                State::Ground
                            } else {
                                State::OtherString { osc: true }
                            }
                        }
                    }
                }
                State::DcsPrefix(mut prefix) => {
                    if byte == 0x1b {
                        terminal.extend_from_slice(&prefix);
                        State::Escape
                    } else {
                        prefix.push(byte);
                        if byte == b'q' {
                            // Reproduce the original ESC's cancellation of any
                            // preceding incomplete VT sequence, even when decode fails.
                            terminal.extend_from_slice(b"\x1b\x18");
                            flush_terminal(&mut terminal, &mut out);
                            State::Image {
                                protocol: ImageProtocol::Sixel,
                                data: prefix,
                                overflow: false,
                            }
                        } else if (byte.is_ascii_digit() || byte == b';') && prefix.len() <= 64 {
                            State::DcsPrefix(prefix)
                        } else {
                            terminal.extend_from_slice(&prefix);
                            if matches!(byte, 0x18 | 0x1a) {
                                State::Ground
                            } else {
                                State::OtherString { osc: false }
                            }
                        }
                    }
                }
                State::OtherString { osc } => {
                    if byte == 0x1b {
                        State::OtherEscape
                    } else {
                        terminal.push(byte);
                        if matches!(byte, 0x18 | 0x1a) || (osc && byte == 0x07) {
                            State::Ground
                        } else {
                            State::OtherString { osc }
                        }
                    }
                }
                State::OtherEscape => {
                    if byte == b'\\' {
                        terminal.extend_from_slice(b"\x1b\\");
                        State::Ground
                    } else {
                        // ESC cancels a control string and begins another escape.
                        escape_next(byte, &mut terminal)
                    }
                }
                State::Image {
                    protocol,
                    mut data,
                    mut overflow,
                } => {
                    if byte == 0x1b {
                        State::ImageEscape {
                            protocol,
                            data,
                            overflow,
                        }
                    } else if matches!(byte, 0x18 | 0x1a) {
                        terminal.push(byte);
                        State::Ground
                    } else if byte == 0x9c || (protocol == ImageProtocol::Iterm && byte == 0x07) {
                        flush_terminal(&mut terminal, &mut out);
                        out.push(if overflow {
                            Frame::Dropped(protocol)
                        } else {
                            Frame::Image(protocol, data)
                        });
                        State::Ground
                    } else {
                        let limit = if protocol == ImageProtocol::Kitty {
                            8 * 1024 - 4
                        } else {
                            MAX_ENCODED_BYTES
                        };
                        if data.len() == limit {
                            data.clear();
                            overflow = true;
                        }
                        if !overflow {
                            data.push(byte);
                        }
                        State::Image {
                            protocol,
                            data,
                            overflow,
                        }
                    }
                }
                State::ImageEscape {
                    protocol,
                    data,
                    overflow,
                } => {
                    if byte == b'\\' {
                        flush_terminal(&mut terminal, &mut out);
                        out.push(if overflow {
                            Frame::Dropped(protocol)
                        } else {
                            Frame::Image(protocol, data)
                        });
                        State::Ground
                    } else {
                        // Malformed/interrupted image: discard it, honor the new escape.
                        escape_next(byte, &mut terminal)
                    }
                }
            };
        }
        flush_terminal(&mut terminal, &mut out);
        out
    }
}

fn flush_terminal(terminal: &mut Vec<u8>, out: &mut Vec<Frame>) {
    if !terminal.is_empty() {
        out.push(Frame::Terminal(std::mem::take(terminal)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn collect(chunks: &[&[u8]]) -> Vec<Frame> {
        let mut framer = ImageFramer::default();
        let mut combined: Vec<Frame> = Vec::new();
        for chunk in chunks {
            for frame in framer.feed(chunk) {
                if let Frame::Terminal(bytes) = frame {
                    if let Some(Frame::Terminal(last)) = combined.last_mut() {
                        last.extend(bytes);
                    } else {
                        combined.push(Frame::Terminal(bytes));
                    }
                } else {
                    combined.push(frame);
                }
            }
        }
        combined
    }
    #[test]
    fn extracts_images_with_all_single_split_positions() {
        let input = b"before\x1b]1337;File=inline=1:abc\x07middle\x1bP0;1q#1;2;100;0;0~\x1b\\after";
        let expected = vec![
            Frame::Terminal(b"before\x1b\x18".to_vec()),
            Frame::Image(ImageProtocol::Iterm, b"File=inline=1:abc".to_vec()),
            Frame::Terminal(b"middle\x1b\x18".to_vec()),
            Frame::Image(ImageProtocol::Sixel, b"\x1bP0;1q#1;2;100;0;0~".to_vec()),
            Frame::Terminal(b"after".to_vec()),
        ];
        for i in 0..=input.len() {
            assert_eq!(collect(&[&input[..i], &input[i..]]), expected, "split={i}");
        }
        assert_eq!(collect(&input.chunks(1).collect::<Vec<_>>()), expected);
    }
    #[test]
    fn ordinary_strings_are_forwarded_unchanged_and_do_not_nest() {
        for input in [
            b"\x1b]0;1337;File=inline=1:abc\x07normal".as_slice(),
            b"\x1bP$qnot-an-image\x1b\\ok",
            b"\x1b_Hhello]1337;File=inline=1:abc\x1b\\after",
            "é猫".as_bytes(),
        ] {
            assert_eq!(
                collect(&input.chunks(1).collect::<Vec<_>>()),
                vec![Frame::Terminal(input.to_vec())]
            );
        }
    }
    #[test]
    fn interrupted_and_excessive_images_do_not_leak_payload() {
        let mut bytes = b"\x1b]1337;File=inline=1:".to_vec();
        bytes.extend(std::iter::repeat_n(b'A', MAX_ENCODED_BYTES + 1));
        bytes.extend_from_slice(b"\x07ok");
        assert_eq!(
            collect(&bytes.chunks(3071).collect::<Vec<_>>()),
            vec![
                Frame::Terminal(b"\x1b\x18".to_vec()),
                Frame::Dropped(ImageProtocol::Iterm),
                Frame::Terminal(b"ok".to_vec())
            ]
        );
        assert_eq!(
            collect(&[b"\x1b]1337;File=inline=1:broken\x1b[31mred"]),
            vec![Frame::Terminal(b"\x1b\x18\x1b[31mred".to_vec())]
        );
    }
}
