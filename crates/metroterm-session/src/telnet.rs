//! Stateful Telnet framing and conservative option negotiation.
//! Input may be split at any byte boundary; untrusted subnegotiations are bounded.
use metroterm_vt::TerminalGridSize;

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;
const BINARY: u8 = 0;
const ECHO: u8 = 1;
const SUPPRESS_GO_AHEAD: u8 = 3;
const TERMINAL_TYPE: u8 = 24;
const NAWS: u8 = 31;
const MAX_SUBNEGOTIATION: usize = 4096;

#[derive(Clone, Copy, Debug)]
enum State {
    Data,
    Command,
    Option(u8),
    SubOption,
    SubData,
    SubCommand,
}

pub(super) struct Telnet {
    state: State,
    sub_option: u8,
    sub: Vec<u8>,
    overflow: bool,
    local: [bool; 256],
    remote: [bool; 256],
    received_cr: bool,
    pending_cr: bool,
    size: TerminalGridSize,
    /// Terminal type answered to a `TERMINAL-TYPE` subnegotiation.
    term: Vec<u8>,
}

impl Telnet {
    pub(super) fn new(size: TerminalGridSize, term: String) -> Self {
        Self {
            state: State::Data,
            sub_option: 0,
            sub: Vec::new(),
            overflow: false,
            local: [false; 256],
            remote: [false; 256],
            received_cr: false,
            pending_cr: false,
            size,
            term: term.into_bytes(),
        }
    }
    pub(super) fn server_echo(&self) -> bool {
        self.remote[ECHO as usize]
    }
    pub(super) fn encode(data: &[u8]) -> Vec<u8> {
        let mut result = Vec::with_capacity(data.len());
        for &b in data {
            result.push(b);
            if b == IAC {
                result.push(IAC);
            }
        }
        result
    }
    /// Preserve CR/LF pairs even if the terminal splits them across writes.
    /// The transport flushes a bare CR after a short idle delay for Enter.
    pub(super) fn encode_input(&mut self, data: &[u8]) -> Vec<u8> {
        if self.local[BINARY as usize] {
            return Self::encode(data);
        }
        let mut nvt = Vec::with_capacity(data.len() + 1);
        for &byte in data {
            if self.pending_cr {
                nvt.push(b'\r');
                self.pending_cr = false;
                if byte == b'\n' {
                    nvt.push(b'\n');
                    continue;
                }
                nvt.push(0);
            }
            match byte {
                b'\r' => self.pending_cr = true,
                b'\n' => nvt.extend(b"\r\n"),
                _ => nvt.push(byte),
            }
        }
        Self::encode(&nvt)
    }
    pub(super) fn has_pending_cr(&self) -> bool {
        self.pending_cr
    }
    pub(super) fn flush_input(&mut self) -> Vec<u8> {
        if std::mem::take(&mut self.pending_cr) {
            vec![b'\r', 0]
        } else {
            Vec::new()
        }
    }
    fn push_data(&mut self, byte: u8, output: &mut Vec<u8>) {
        if !self.remote[BINARY as usize] {
            let previous_cr = self.received_cr;
            self.received_cr = byte == b'\r';
            if previous_cr && byte == 0 {
                return;
            }
        } else {
            self.received_cr = false;
        }
        output.push(byte);
    }
    pub(super) fn resize(&mut self, size: TerminalGridSize) -> Vec<u8> {
        self.size = size;
        if self.local[NAWS as usize] {
            self.naws()
        } else {
            Vec::new()
        }
    }
    fn naws(&self) -> Vec<u8> {
        let mut result = vec![IAC, SB, NAWS];
        result.extend(Self::encode(&self.size.cols.to_be_bytes()));
        result.extend(Self::encode(&self.size.rows.to_be_bytes()));
        result.extend([IAC, SE]);
        result
    }
    fn negotiate(&mut self, command: u8, option: u8, replies: &mut Vec<u8>) {
        let i = option as usize;
        match command {
            WILL if matches!(option, BINARY | ECHO | SUPPRESS_GO_AHEAD) => {
                if !self.remote[i] {
                    self.remote[i] = true;
                    replies.extend([IAC, DO, option]);
                }
            }
            WILL => replies.extend([IAC, DONT, option]),
            WONT => {
                if self.remote[i] {
                    self.remote[i] = false;
                    replies.extend([IAC, DONT, option]);
                }
            }
            DO if matches!(option, BINARY | SUPPRESS_GO_AHEAD | TERMINAL_TYPE | NAWS) => {
                if !self.local[i] {
                    // Finish NVT data before changing the outgoing encoding.
                    if option == BINARY {
                        replies.extend(self.flush_input());
                    }
                    self.local[i] = true;
                    replies.extend([IAC, WILL, option]);
                    if option == NAWS {
                        replies.extend(self.naws());
                    }
                }
            }
            DO => replies.extend([IAC, WONT, option]),
            DONT if self.local[i] => {
                self.local[i] = false;
                replies.extend([IAC, WONT, option]);
            }
            _ => {}
        }
    }
    fn push_sub(&mut self, byte: u8) {
        if self.sub.len() < MAX_SUBNEGOTIATION {
            self.sub.push(byte);
        } else {
            self.overflow = true;
        }
    }
    pub(super) fn receive(&mut self, data: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut output = Vec::with_capacity(data.len());
        let mut replies = Vec::new();
        for &byte in data {
            match self.state {
                State::Data if byte == IAC => self.state = State::Command,
                State::Data => self.push_data(byte, &mut output),
                State::Command => match byte {
                    IAC => {
                        self.push_data(IAC, &mut output);
                        self.state = State::Data;
                    }
                    DO | DONT | WILL | WONT => self.state = State::Option(byte),
                    SB => self.state = State::SubOption,
                    _ => self.state = State::Data,
                },
                State::Option(command) => {
                    self.negotiate(command, byte, &mut replies);
                    self.state = State::Data;
                }
                State::SubOption => {
                    self.sub_option = byte;
                    self.sub.clear();
                    self.overflow = false;
                    self.state = State::SubData;
                }
                State::SubData if byte == IAC => self.state = State::SubCommand,
                State::SubData => self.push_sub(byte),
                State::SubCommand => match byte {
                    IAC => {
                        self.push_sub(IAC);
                        self.state = State::SubData;
                    }
                    SE => {
                        if !self.overflow
                            && self.sub_option == TERMINAL_TYPE
                            && self.local[TERMINAL_TYPE as usize]
                            && self.sub == [1]
                        {
                            replies.extend([IAC, SB, TERMINAL_TYPE, 0]);
                            replies.extend_from_slice(&self.term);
                            replies.extend([IAC, SE]);
                        }
                        self.sub.clear();
                        self.state = State::Data;
                    }
                    _ => {
                        self.overflow = true;
                        self.state = State::SubData;
                    }
                },
            }
        }
        (output, replies)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragmented_negotiations_escape_and_resize() {
        let mut t = Telnet::new(
            TerminalGridSize {
                cols: 255,
                rows: 24,
                ..TerminalGridSize::default()
            },
            "xterm-256color".into(),
        );
        let mut output = Vec::new();
        let mut replies = Vec::new();
        for b in [
            b'a',
            IAC,
            IAC,
            b'b',
            IAC,
            WILL,
            ECHO,
            IAC,
            DO,
            NAWS,
            IAC,
            DO,
            TERMINAL_TYPE,
            IAC,
            SB,
            TERMINAL_TYPE,
            1,
            IAC,
            SE,
            IAC,
            DO,
            42,
        ] {
            let (o, r) = t.receive(&[b]);
            output.extend(o);
            replies.extend(r);
        }
        assert_eq!(output, [b'a', IAC, b'b']);
        assert!(t.server_echo());
        assert_eq!(
            replies,
            [
                vec![
                    IAC,
                    DO,
                    ECHO,
                    IAC,
                    WILL,
                    NAWS,
                    IAC,
                    SB,
                    NAWS,
                    0,
                    IAC,
                    IAC,
                    0,
                    24,
                    IAC,
                    SE,
                    IAC,
                    WILL,
                    TERMINAL_TYPE,
                    IAC,
                    SB,
                    TERMINAL_TYPE,
                    0
                ],
                b"xterm-256color".to_vec(),
                vec![IAC, SE, IAC, WONT, 42]
            ]
            .concat()
        );
        assert_eq!(Telnet::encode(&[1, IAC, 2]), [1, IAC, IAC, 2]);
        assert_eq!(
            t.resize(TerminalGridSize {
                cols: 80,
                rows: 50,
                ..TerminalGridSize::default()
            }),
            [IAC, SB, NAWS, 0, 80, 0, 50, IAC, SE]
        );
        assert_eq!(t.receive(&[IAC, WONT, ECHO]).1, [IAC, DONT, ECHO]);
        assert!(!t.server_echo());
    }
    #[test]
    fn nvt_carriage_return_and_binary_are_separate_directions() {
        let mut t = Telnet::new(TerminalGridSize::default(), "xterm-256color".into());
        assert_eq!(
            t.encode_input(b"a\rb\r\nc\nd\xff"),
            b"a\r\0b\r\nc\r\nd\xff\xff"
        );
        assert_eq!(t.encode_input(b"end\r"), b"end");
        assert_eq!(t.encode_input(b"\nnext\r"), b"\r\nnext");
        assert_eq!(t.flush_input(), b"\r\0");
        assert_eq!(t.encode_input(b"\r"), b"");
        assert_eq!(
            t.receive(&[IAC, DO, BINARY]).1,
            [b'\r', 0, IAC, WILL, BINARY]
        );
        assert!(!t.has_pending_cr());
        assert_eq!(t.receive(b"a\r").0, b"a\r");
        assert_eq!(t.receive(b"\0b\r\nc").0, b"b\r\nc");
        t.receive(&[IAC, DO, BINARY]);
        assert_eq!(t.encode_input(b"\r\xff"), b"\r\xff\xff");
        assert_eq!(t.receive(b"\r\0").0, b"\r");
        t.receive(&[IAC, WILL, BINARY]);
        assert_eq!(t.receive(b"\r\0").0, b"\r\0");
    }
    #[test]
    fn oversized_subnegotiation_is_discarded_and_parser_recovers() {
        let mut t = Telnet::new(TerminalGridSize::default(), "xterm-256color".into());
        t.receive(&[IAC, DO, TERMINAL_TYPE]);
        t.receive(&[IAC, SB, TERMINAL_TYPE]);
        t.receive(&vec![1; MAX_SUBNEGOTIATION + 100]);
        let (out, replies) = t.receive(&[IAC, SE, b'z']);
        assert_eq!(out, b"z");
        assert!(replies.is_empty());
    }
    #[test]
    fn terminal_type_answer_uses_configured_term() {
        let mut t = Telnet::new(TerminalGridSize::default(), "xterm-kitty".into());
        t.receive(&[IAC, DO, TERMINAL_TYPE]);
        let (_, replies) = t.receive(&[IAC, SB, TERMINAL_TYPE, 1, IAC, SE]);
        assert_eq!(
            replies,
            [
                vec![IAC, SB, TERMINAL_TYPE, 0],
                b"xterm-kitty".to_vec(),
                vec![IAC, SE]
            ]
            .concat()
        );
    }
}
