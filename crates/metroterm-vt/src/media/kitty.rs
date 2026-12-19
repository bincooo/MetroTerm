//! Guard untrusted Kitty graphics before decoding in MetroTerm.
//!
//! Buffer bounded transfers, reject unsafe media, and validate compressed data
//! before handing it to the MetroTerm image store.
use super::{MAX_DIMENSION, MAX_ENCODED_BYTES, MAX_PIXELS};
use base64::{
    Engine, alphabet,
    engine::{
        DecodePaddingMode,
        general_purpose::{GeneralPurpose, GeneralPurposeConfig},
    },
};
use flate2::read::ZlibDecoder;
use std::io::Read;

const MAX_FRAMES: usize = 65536;
const MAX_EXPANDED: u64 = MAX_PIXELS * 4;

/// Lenient base64 for Kitty payloads. Two wire styles exist: kitty streams a
/// single base64 payload split at arbitrary chunk boundaries, while `chafa -f
/// kitty` encodes every chunk as an independent base64 ending in `=` padding
/// whose final symbol may keep non-zero padding bits (`+fP=`). Kitty itself
/// and Python accept both, so decode the joined payloads first (kitty style,
/// covering splits that land mid-quantum) and fall back to per-chunk decoding
/// for chafa's interior padding.
pub(crate) fn decode_payload(chunks: &[&[u8]]) -> Result<Vec<u8>, ()> {
    const LENIENT: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let mut joined = Vec::new();
    for chunk in chunks {
        joined.extend_from_slice(chunk);
    }
    if let Ok(bytes) = LENIENT.decode(&joined) {
        return Ok(bytes);
    }
    let mut out = Vec::with_capacity(joined.len() / 4 * 3 + chunks.len() * 2);
    for chunk in chunks {
        let Ok(bytes) = LENIENT.decode(chunk) else {
            return Err(());
        };
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}

#[derive(Default)]
pub struct KittyGate {
    pending: Option<Pending>,
}
struct Pending {
    frames: Vec<Vec<u8>>,
    compressed: bool,
    encoded_size: usize,
    id: Option<u32>,
    number: Option<u32>,
    quiet: u8,
}
pub enum GateResult {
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
        // Direct (`d`) and regular-file (`f`) media are supported; temporary
        // files (`t`) and shared memory (`s`) remain refused because they would
        // require writing files or attaching shared-memory objects.
        let medium = h.get(b't').unwrap_or("d");
        if !matches!(medium, "d" | "f") {
            self.pending = None;
            return reject("EACCES:only direct or file graphics data is allowed");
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
        // A file transfer's payload is a base64 path, never compressed image
        // data, so do not try to decompress it here; the decoder reads and then
        // decompresses the file with its own bounded budget.
        let compressed = if medium == "f" {
            false
        } else {
            match h.get(b'o') {
                None => false,
                Some("z") => true,
                _ => return reject("EINVAL:unsupported compression"),
            }
        };
        let pending = Pending {
            encoded_size: data.len(),
            frames: vec![data],
            compressed,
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
        // Validate the compressed stream up front so an invalid transfer is
        // rejected before it reaches the image store.
        let mut payloads = Vec::with_capacity(p.frames.len());
        for frame in &p.frames {
            let Some(h) = Header::parse(frame) else {
                return GateResult::Rejected(reply(
                    p.id,
                    p.number,
                    p.quiet,
                    "EINVAL:invalid chunk",
                ));
            };
            payloads.push(h.payload);
        }
        let Ok(compressed) = decode_payload(&payloads) else {
            return GateResult::Rejected(reply(p.id, p.number, p.quiet, "EINVAL:invalid base64"));
        };
        let mut decoder = ZlibDecoder::new(compressed.as_slice()).take(MAX_EXPANDED + 1);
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

/// Combining diacritics kitty uses to encode row/column indices (and an
/// image-id high byte) in Unicode placeholders (U+10EEEE). Index == value.
/// Derived from kitty's rowcolumn-diacritics.txt (Unicode 6.0, combining
/// class 230). Kept in ascending codepoint order for binary search.
const ROWCOLUMN_DIACRITICS: [u32; 297] = [
    0x0305, 0x030d, 0x030e, 0x0310, 0x0312, 0x033d, 0x033e, 0x033f, 0x0346, 0x034a, 0x034b, 0x034c,
    0x0350, 0x0351, 0x0352, 0x0357, 0x035b, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369,
    0x036a, 0x036b, 0x036c, 0x036d, 0x036e, 0x036f, 0x0483, 0x0484, 0x0485, 0x0486, 0x0487, 0x0592,
    0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599, 0x059c, 0x059d, 0x059e, 0x059f, 0x05a0, 0x05a1,
    0x05a8, 0x05a9, 0x05ab, 0x05ac, 0x05af, 0x05c4, 0x0610, 0x0611, 0x0612, 0x0613, 0x0614, 0x0615,
    0x0616, 0x0617, 0x0657, 0x0658, 0x0659, 0x065a, 0x065b, 0x065d, 0x065e, 0x06d6, 0x06d7, 0x06d8,
    0x06d9, 0x06da, 0x06db, 0x06dc, 0x06df, 0x06e0, 0x06e1, 0x06e2, 0x06e4, 0x06e7, 0x06e8, 0x06eb,
    0x06ec, 0x0730, 0x0732, 0x0733, 0x0735, 0x0736, 0x073a, 0x073d, 0x073f, 0x0740, 0x0741, 0x0743,
    0x0745, 0x0747, 0x0749, 0x074a, 0x07eb, 0x07ec, 0x07ed, 0x07ee, 0x07ef, 0x07f0, 0x07f1, 0x07f3,
    0x0816, 0x0817, 0x0818, 0x0819, 0x081b, 0x081c, 0x081d, 0x081e, 0x081f, 0x0820, 0x0821, 0x0822,
    0x0823, 0x0825, 0x0826, 0x0827, 0x0829, 0x082a, 0x082b, 0x082c, 0x082d, 0x0951, 0x0953, 0x0954,
    0x0f82, 0x0f83, 0x0f86, 0x0f87, 0x135d, 0x135e, 0x135f, 0x17dd, 0x193a, 0x1a17, 0x1a75, 0x1a76,
    0x1a77, 0x1a78, 0x1a79, 0x1a7a, 0x1a7b, 0x1a7c, 0x1b6b, 0x1b6d, 0x1b6e, 0x1b6f, 0x1b70, 0x1b71,
    0x1b72, 0x1b73, 0x1cd0, 0x1cd1, 0x1cd2, 0x1cda, 0x1cdb, 0x1ce0, 0x1dc0, 0x1dc1, 0x1dc3, 0x1dc4,
    0x1dc5, 0x1dc6, 0x1dc7, 0x1dc8, 0x1dc9, 0x1dcb, 0x1dcc, 0x1dd1, 0x1dd2, 0x1dd3, 0x1dd4, 0x1dd5,
    0x1dd6, 0x1dd7, 0x1dd8, 0x1dd9, 0x1dda, 0x1ddb, 0x1ddc, 0x1ddd, 0x1dde, 0x1ddf, 0x1de0, 0x1de1,
    0x1de2, 0x1de3, 0x1de4, 0x1de5, 0x1de6, 0x1dfe, 0x20d0, 0x20d1, 0x20d4, 0x20d5, 0x20d6, 0x20d7,
    0x20db, 0x20dc, 0x20e1, 0x20e7, 0x20e9, 0x20f0, 0x2cef, 0x2cf0, 0x2cf1, 0x2de0, 0x2de1, 0x2de2,
    0x2de3, 0x2de4, 0x2de5, 0x2de6, 0x2de7, 0x2de8, 0x2de9, 0x2dea, 0x2deb, 0x2dec, 0x2ded, 0x2dee,
    0x2def, 0x2df0, 0x2df1, 0x2df2, 0x2df3, 0x2df4, 0x2df5, 0x2df6, 0x2df7, 0x2df8, 0x2df9, 0x2dfa,
    0x2dfb, 0x2dfc, 0x2dfd, 0x2dfe, 0x2dff, 0xa66f, 0xa67c, 0xa67d, 0xa6f0, 0xa6f1, 0xa8e0, 0xa8e1,
    0xa8e2, 0xa8e3, 0xa8e4, 0xa8e5, 0xa8e6, 0xa8e7, 0xa8e8, 0xa8e9, 0xa8ea, 0xa8eb, 0xa8ec, 0xa8ed,
    0xa8ee, 0xa8ef, 0xa8f0, 0xa8f1, 0xaab0, 0xaab2, 0xaab3, 0xaab7, 0xaab8, 0xaabe, 0xaabf, 0xaac1,
    0xfe20, 0xfe21, 0xfe22, 0xfe23, 0xfe24, 0xfe25, 0xfe26, 0x10a0f, 0x10a38, 0x1d185, 0x1d186,
    0x1d187, 0x1d188, 0x1d189, 0x1d1aa, 0x1d1ab, 0x1d1ac, 0x1d1ad, 0x1d242, 0x1d243, 0x1d244,
];

/// Index of `c` in the placeholder diacritic table, if it is one.
pub fn placeholder_diacritic_index(c: char) -> Option<u32> {
    ROWCOLUMN_DIACRITICS
        .binary_search(&(c as u32))
        .ok()
        .map(|index| index as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode_payload_accepts_chafa_chunks_and_noncanonical_padding() {
        // chafa encodes each chunk independently with its own `=` padding, and
        // the final symbol may keep non-zero padding bits (`+fP=` = f9 f3).
        assert_eq!(decode_payload(&[b"+fP="]).unwrap(), [0xf9, 0xf3]);
        assert_eq!(
            decode_payload(&[b"AQIDBA==", b"+fP="]).unwrap(),
            [1, 2, 3, 4, 0xf9, 0xf3]
        );
        // kitty splits one continuous stream at arbitrary offsets; the joined
        // decode must win so `TWFu` split as `TW`/`Fu` stays "Man" instead of
        // silently decoding to two one-byte groups.
        assert_eq!(decode_payload(&[b"TW", b"Fu"]).unwrap(), b"Man");
    }

    #[test]
    fn chafa_padded_chunks_reach_ready() {
        let mut gate = KittyGate::default();
        assert!(matches!(
            gate.accept(b"a=T,i=5,f=24,s=2,v=1,m=1;AQIDBA==".to_vec()),
            GateResult::Pending
        ));
        assert!(matches!(
            gate.accept(b"m=0;+fP=".to_vec()),
            GateResult::Ready { .. }
        ));
    }

    #[test]
    fn chafa_padded_compressed_chunks_validate() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use flate2::{Compression, write::ZlibEncoder};
        use std::io::Write;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&[0xaa, 0xbb, 0xcc, 0xdd]).unwrap();
        let zlib = encoder.finish().unwrap();
        // Split the stream into two independently base64-encoded chunks; the
        // first ends with `=` padding mid-transfer (chafa style).
        let (first, second) = zlib.split_at(4);
        let a = STANDARD.encode(first);
        let b = STANDARD.encode(second);
        assert!(a.ends_with('=') && b.ends_with('='));
        let mut gate = KittyGate::default();
        assert!(matches!(
            gate.accept(format!("a=t,i=6,f=32,s=1,v=1,o=z,m=1;{a}").into_bytes()),
            GateResult::Pending
        ));
        assert!(matches!(
            gate.accept(format!("m=0;{b}").into_bytes()),
            GateResult::Ready { .. }
        ));
    }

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
