//! Guard untrusted Kitty graphics before decoding in MetroTerm.
//!
//! Buffer bounded transfers, reject unsafe media, and validate compressed data
//! before handing it to the MetroTerm image store.
use super::{MAX_DIMENSION, MAX_ENCODED_BYTES, MAX_PIXELS};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::ZlibDecoder;
use std::io::Read;

const MAX_FRAMES: usize = 65536;
const MAX_EXPANDED: u64 = MAX_PIXELS * 4;

#[derive(Default)]
pub(crate) struct KittyGate {
    pending: Option<Pending>,
}
struct Pending {
    frames: Vec<Vec<u8>>,
    compressed: bool,
    encoded_size: usize,
    payload: Vec<u8>,
    id: Option<u32>,
    number: Option<u32>,
    quiet: u8,
}
pub(crate) enum GateResult {
    Pending,
    Ready { frames: Vec<Vec<u8>> },
    Rejected(Vec<u8>),
}

pub(crate) struct Header<'a> {
    pub(crate) fields: [Option<&'a str>; 128],
    pub(crate) payload: &'a [u8],
}
impl<'a> Header<'a> {
    pub(crate) fn parse(data: &'a [u8]) -> Option<Self> {
        let separator = data.iter().position(|b| *b == b';').unwrap_or(data.len());
        if separator > 1024 {
            return None;
        }
        let mut fields = [None; 128];
        let text = std::str::from_utf8(&data[..separator]).ok()?;
        for item in text.split(',').filter(|s| !s.is_empty()) {
            let (key, val) = item.split_once('=')?;
            if key.len() != 1
                || !key.as_bytes()[0].is_ascii_alphabetic()
                || val.is_empty()
                || val.len() > 32
                || !val.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return None;
            }
            let slot = &mut fields[key.as_bytes()[0] as usize];
            if slot.is_some() {
                return None;
            }
            *slot = Some(val);
        }
        Some(Self {
            fields,
            payload: if separator < data.len() {
                &data[separator + 1..]
            } else {
                &[]
            },
        })
    }
    pub(crate) fn get(&self, key: u8) -> Option<&'a str> {
        self.fields[key as usize]
    }
    pub(crate) fn number(&self, key: u8) -> Option<u32> {
        self.get(key)?.parse().ok()
    }
}

pub(crate) fn reply(id: Option<u32>, number: Option<u32>, quiet: u8, error: &str) -> Vec<u8> {
    if quiet >= 2 || (id.is_none() && number.is_none()) {
        return Vec::new();
    }
    let mut keys = Vec::new();
    if let Some(id) = id {
        keys.push(format!("i={id}"));
    }
    if let Some(number) = number {
        keys.push(format!("I={number}"));
    }
    format!("\x1b_G{};{}\x1b\\", keys.join(","), error).into_bytes()
}
impl KittyGate {
    pub fn discard(&mut self) -> Vec<u8> {
        self.pending.take().map_or_else(Vec::new, |p| {
            reply(
                p.id,
                p.number,
                p.quiet,
                "E2BIG:graphics sequence exceeded limit",
            )
        })
    }
    pub fn accept(&mut self, data: Vec<u8>) -> GateResult {
        let Some(h) = Header::parse(&data) else {
            self.pending = None;
            return GateResult::Rejected(Vec::new());
        };
        let more = match h.get(b'm') {
            None | Some("0") => false,
            Some("1") => true,
            _ => {
                self.pending = None;
                return GateResult::Rejected(Vec::new());
            }
        };
        let id = h.number(b'i');
        let number = h.number(b'I');
        let quiet = h.number(b'q').unwrap_or(0).min(2) as u8;
        let reject = |message| GateResult::Rejected(reply(id, number, quiet, message));
        if h.get(b't').is_some_and(|medium| medium != "d") {
            self.pending = None;
            return reject("EACCES:only direct graphics data is allowed");
        }
        if matches!(h.get(b'a').unwrap_or("t"), "t" | "T" | "q" | "f") {
            if let Some(width) = h.get(b's') {
                if width.parse::<u32>().ok().is_none_or(|n| n > MAX_DIMENSION) {
                    self.pending = None;
                    return reject("E2BIG:image dimensions exceed limit");
                }
            }
            if let Some(height) = h.get(b'v') {
                if height.parse::<u32>().ok().is_none_or(|n| n > MAX_DIMENSION) {
                    self.pending = None;
                    return reject("E2BIG:image dimensions exceed limit");
                }
            }
            if h.number(b's')
                .zip(h.number(b'v'))
                .is_some_and(|(w, h)| u64::from(w) * u64::from(h) > MAX_PIXELS)
            {
                self.pending = None;
                return reject("E2BIG:image dimensions exceed limit");
            }
        }
        // A new action starts a new transfer and abandons an unfinished one.
        if h.get(b'a').is_some() {
            self.pending = None;
        }
        if let Some(pending) = &mut self.pending {
            // The protocol carries forward the initial quiet mode unless a later
            // chunk explicitly selects q=1 or q=2.
            if quiet != 0 {
                pending.quiet = quiet;
            }
            // Continuations carry only m and (optionally) q; rejecting other
            // metadata prevents changing compression or medium mid-transfer.
            if h.fields
                .iter()
                .enumerate()
                .any(|(k, v)| v.is_some() && k != b'm' as usize && k != b'q' as usize)
            {
                let error = reply(
                    pending.id,
                    pending.number,
                    pending.quiet,
                    "EINVAL:invalid graphics continuation",
                );
                self.pending = None;
                return GateResult::Rejected(error);
            }
            if pending.frames.len() >= MAX_FRAMES
                || pending.encoded_size.saturating_add(data.len()) > MAX_ENCODED_BYTES
            {
                let error = self.discard();
                return GateResult::Rejected(error);
            }
            if pending.compressed {
                let Ok(payload) = STANDARD.decode(h.payload) else {
                    let error = self.discard();
                    return GateResult::Rejected(error);
                };
                pending.payload.extend(payload);
            }
            pending.encoded_size += data.len();
            pending.frames.push(data);
            if more {
                return GateResult::Pending;
            }
            let pending = self.pending.take().expect("pending transfer");
            return finish(pending);
        }
        let action = h.get(b'a').unwrap_or("t");
        if !matches!(action, "t" | "T" | "q" | "p" | "d" | "f" | "a" | "c") {
            return reject("EINVAL:unsupported graphics action");
        }
        if matches!(action, "p" | "d" | "a" | "c") && more {
            return reject("EINVAL:invalid graphics chunk");
        }
        let compressed = match h.get(b'o') {
            None => false,
            Some("z") => true,
            _ => return reject("EINVAL:unsupported compression"),
        };
        let payload = if compressed {
            match STANDARD.decode(h.payload) {
                Ok(v) => v,
                Err(_) => return reject("EINVAL:invalid base64"),
            }
        } else {
            Vec::new()
        };
        let pending = Pending {
            encoded_size: data.len(),
            frames: vec![data],
            compressed,
            payload,
            id,
            number,
            quiet,
        };
        if more {
            self.pending = Some(pending);
            GateResult::Pending
        } else {
            finish(pending)
        }
    }
}
/// Return a protocol-level error for a valid transfer that cannot yet be rendered.
pub(crate) fn unsupported(frames: &[Vec<u8>]) -> Vec<u8> {
    let Some(header) = frames.first().and_then(|data| Header::parse(data)) else {
        return Vec::new();
    };
    let mut quiet = header.number(b'q').unwrap_or(0).min(2) as u8;
    for frame in frames.iter().skip(1) {
        if let Some(q) = Header::parse(frame).and_then(|h| h.number(b'q')) {
            quiet = q.min(2) as u8;
        }
    }
    reply(
        header.number(b'i'),
        header.number(b'I'),
        quiet,
        "ENOTSUP:graphics rendering unavailable",
    )
}

fn finish(p: Pending) -> GateResult {
    if p.compressed {
        let mut decoder = ZlibDecoder::new(p.payload.as_slice()).take(MAX_EXPANDED + 1);
        let mut output = Vec::new();
        if decoder.read_to_end(&mut output).is_err() || output.len() as u64 > MAX_EXPANDED {
            return GateResult::Rejected(reply(
                p.id,
                p.number,
                p.quiet,
                "E2BIG:invalid or oversized compressed image",
            ));
        }
    }
    GateResult::Ready { frames: p.frames }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_empty_chunk_flood_and_allows_a_new_transfer() {
        let mut gate = KittyGate::default();
        assert!(matches!(
            gate.accept(b"a=t,i=44,f=32,s=1,v=1,m=1;".to_vec()),
            GateResult::Pending
        ));
        for _ in 1..MAX_FRAMES {
            assert!(matches!(gate.accept(b"m=1;".to_vec()), GateResult::Pending));
        }
        let GateResult::Rejected(reply) = gate.accept(b"m=1;".to_vec()) else {
            panic!("chunk flood accepted")
        };
        assert!(String::from_utf8_lossy(&reply).contains("i=44;E2BIG"));
        assert!(matches!(
            gate.accept(b"a=T,f=32,s=1,v=1;/wAA/w==".to_vec()),
            GateResult::Ready { .. }
        ));
    }

    #[test]
    fn rejects_duplicate_keys_changed_continuation_and_quiet_file() {
        let mut gate = KittyGate::default();
        assert!(matches!(
            gate.accept(b"a=T,t=d,t=f;L2V0Yy9wYXNzd2Q=".to_vec()),
            GateResult::Rejected(_)
        ));
        assert!(matches!(
            gate.accept(b"a=t,i=8,f=32,s=1,v=1,m=1;".to_vec()),
            GateResult::Pending
        ));
        let GateResult::Rejected(reply) = gate.accept(b"m=0,o=z;".to_vec()) else {
            panic!("metadata change accepted")
        };
        assert!(String::from_utf8_lossy(&reply).contains("i=8;EINVAL"));
        let GateResult::Rejected(reply) = gate.accept(b"a=t,i=9,t=s,q=2;".to_vec()) else {
            panic!("shared memory accepted")
        };
        assert!(reply.is_empty(), "q=2 suppresses errors");
    }
}
