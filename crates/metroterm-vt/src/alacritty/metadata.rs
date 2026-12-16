//! Bounded streaming observer for OSC 7 working-directory reports and
//! OSC 133/633 shell-integration prompt marks.
use crate::{MetadataEvents, PromptMark, PromptMarkKind};

const MAX_OSC: usize = 8192;

#[derive(Default)]
pub(super) struct MetadataObserver {
    state: State,
}
#[derive(Default)]
enum State {
    #[default]
    Ground,
    Escape,
    Osc(Vec<u8>),
    OscEscape(Vec<u8>),
    OscOverflow,
    OscOverflowEscape,
    OtherString,
    OtherEscape,
}

impl MetadataObserver {
    pub fn feed(&mut self, data: &[u8]) -> MetadataEvents {
        let mut events = MetadataEvents::default();
        for (offset, &b) in data.iter().enumerate() {
            let state = std::mem::take(&mut self.state);
            self.state = match state {
                State::Ground => {
                    if b == 0x1b {
                        State::Escape
                    } else {
                        State::Ground
                    }
                }
                State::Escape => match b {
                    b']' => State::Osc(Vec::new()),
                    b'P' | b'_' | b'^' | b'X' => State::OtherString,
                    0x1b => State::Escape,
                    _ => State::Ground,
                },
                State::Osc(mut value) => match b {
                    7 => {
                        Self::finish(&value, offset, &mut events);
                        State::Ground
                    }
                    0x18 | 0x1a => State::Ground,
                    0x1b => State::OscEscape(value),
                    _ if value.len() >= MAX_OSC => State::OscOverflow,
                    _ => {
                        value.push(b);
                        State::Osc(value)
                    }
                },
                State::OscEscape(value) => {
                    if b == b'\\' {
                        Self::finish(&value, offset, &mut events);
                        State::Ground
                    } else {
                        Self::after_escape(b)
                    }
                }
                State::OscOverflow => match b {
                    7 | 0x18 | 0x1a => State::Ground,
                    0x1b => State::OscOverflowEscape,
                    _ => State::OscOverflow,
                },
                State::OscOverflowEscape => {
                    if b == b'\\' {
                        State::Ground
                    } else {
                        Self::after_escape(b)
                    }
                }
                State::OtherString => match b {
                    0x18 | 0x1a => State::Ground,
                    0x1b => State::OtherEscape,
                    _ => State::OtherString,
                },
                State::OtherEscape => {
                    if b == b'\\' {
                        State::Ground
                    } else {
                        Self::after_escape(b)
                    }
                }
            };
        }
        events
    }

    fn after_escape(b: u8) -> State {
        match b {
            b']' => State::Osc(Vec::new()),
            b'P' | b'_' | b'^' | b'X' => State::OtherString,
            0x1b => State::Escape,
            _ => State::Ground,
        }
    }

    fn finish(value: &[u8], offset: usize, events: &mut MetadataEvents) {
        if let Some(raw) = value.strip_prefix(b"7;") {
            if let Ok(raw) = std::str::from_utf8(raw) {
                events.cwd = Some(crate::decode_osc7_cwd(raw));
            }
            return;
        }
        // OSC 633 is the extended variant used by VS Code-style integration.
        let Some(rest) = value
            .strip_prefix(b"133;")
            .or_else(|| value.strip_prefix(b"633;"))
        else {
            return;
        };
        let (kind, exit_code) = match rest.first() {
            Some(b'A') => (PromptMarkKind::PromptStart, None),
            Some(b'B') => (PromptMarkKind::PromptEnd, None),
            Some(b'C') => (PromptMarkKind::CommandStart, None),
            Some(b'D') => {
                let exit_code = rest
                    .get(2..)
                    .filter(|_| rest.get(1) == Some(&b';'))
                    .and_then(|raw| std::str::from_utf8(raw).ok())
                    // Only the first field is the exit code; extended payloads
                    // may append further `;`-separated parameters.
                    .and_then(|raw| raw.split(';').next())
                    .and_then(|raw| raw.trim().parse::<i32>().ok());
                (PromptMarkKind::CommandEnd, exit_code)
            }
            _ => return,
        };
        events.marks.push((offset, PromptMark { kind, exit_code }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragmented_osc7_is_bounded_and_ignores_other_strings() {
        let bytes = b"before\x1b]7;file://localhost/home/a%20b\x1b\\after";
        for split in 0..=bytes.len() {
            let mut observer = MetadataObserver::default();
            let a = observer.feed(&bytes[..split]);
            let b = observer.feed(&bytes[split..]);
            assert_eq!(
                b.cwd.or(a.cwd).as_deref(),
                Some("/home/a b"),
                "split={split}"
            );
        }
        let mut observer = MetadataObserver::default();
        assert!(
            observer
                .feed(b"\x1bPfoo]7;file://localhost/bad\x1b\\")
                .cwd
                .is_none()
        );
        assert!(
            observer
                .feed(b"\x1b]7;file://localhost/bad\x18")
                .cwd
                .is_none()
        );
        let mut over = b"\x1b]7;".to_vec();
        over.extend(vec![b'x'; MAX_OSC + 1]);
        over.push(7);
        assert!(observer.feed(&over).cwd.is_none());
        assert_eq!(
            observer
                .feed(b"\x1b]7;file://localhost/good\x07")
                .cwd
                .as_deref(),
            Some("/good")
        );
    }

    #[test]
    fn prompt_marks_report_kind_and_terminator_offset_across_splits() {
        let bytes = b"ab\x1b]133;A\x07cd\x1b]633;D;7\x07ef";
        for split in 0..=bytes.len() {
            let mut observer = MetadataObserver::default();
            let mut events = observer.feed(&bytes[..split]);
            let tail = observer.feed(&bytes[split..]);
            events.marks.extend(tail.marks);
            let kinds: Vec<_> = events.marks.iter().map(|(_, m)| m.kind).collect();
            assert_eq!(
                kinds,
                [PromptMarkKind::PromptStart, PromptMarkKind::CommandEnd],
                "split={split}"
            );
            assert_eq!(events.marks[0].1.exit_code, None);
            assert_eq!(events.marks[1].1.exit_code, Some(7));
        }
        // Offsets point at the terminating BEL within the chunk that contains it.
        let mut observer = MetadataObserver::default();
        let first = observer.feed(b"ab\x1b]133;A\x07");
        assert_eq!(first.marks.len(), 1);
        assert_eq!(first.marks[0].0, 9);
    }

    #[test]
    fn prompt_marks_parse_st_terminator_and_ignore_extended_payloads() {
        let mut observer = MetadataObserver::default();
        let events = observer.feed(b"\x1b]133;B\x1b\\\x1b]633;E;echo hi\x07\x1b]633;C\x07");
        let kinds: Vec<_> = events.marks.iter().map(|(_, m)| m.kind).collect();
        assert_eq!(
            kinds,
            [PromptMarkKind::PromptEnd, PromptMarkKind::CommandStart]
        );
        assert!(events.cwd.is_none());
    }
}
