//! Wayland wire-format encoding and decoding.
//!
//! A message is a u32 object id, then a u32 holding (size << 16 | opcode),
//! where size is the whole message length in bytes including this 8-byte
//! header, then the arguments. Everything is host byte order, and every
//! argument is padded to a 4-byte boundary. File descriptors are not in the
//! byte stream: they travel beside it as SCM_RIGHTS ancillary data, attached
//! and collected by the connection.

use crate::platform::error::{Error, Result};

/// One request argument. Bind is the generic new-id only wl_registry.bind
/// takes: the interface is not known statically, so it goes inline as the
/// interface name, the version and the id.
pub enum Arg<'a> {
    Int(i32),
    Uint(u32),
    Object(u32),
    NewId(u32),
    Str(&'a str),
    Bind {
        interface: &'a str,
        version: u32,
        new_id: u32,
    },
}

/// The longest message libwayland delivers: its connection buffer holds 4096
/// bytes and a message is read whole. A longer request is a protocol error that
/// closes the connection.
pub const MAX_MESSAGE: usize = 4096;

/// Append an encoded request to buf. A request longer than MAX_MESSAGE is
/// refused and buf is left as it was: a cut frame would put the next request's
/// bytes where this one's arguments belong.
pub fn encode(buf: &mut Vec<u8>, object: u32, opcode: u16, args: &[Arg]) -> Result<()> {
    let start = buf.len();
    buf.extend_from_slice(&object.to_ne_bytes());
    // The size and opcode word, written once the length is known.
    buf.extend_from_slice(&[0u8; 4]);
    for arg in args {
        encode_arg(buf, arg);
    }
    let len = buf.len() - start;
    let size = match u16::try_from(len) {
        Ok(size) if len <= MAX_MESSAGE => size,
        _ => {
            buf.truncate(start);
            return Err(Error::msg(format!(
                "wayland request too large to send: {len} bytes"
            )));
        }
    };
    let word = (u32::from(size) << 16) | u32::from(opcode);
    if let Some(header) = buf.get_mut(start + 4..start + 8) {
        header.copy_from_slice(&word.to_ne_bytes());
    }
    Ok(())
}

fn encode_arg(buf: &mut Vec<u8>, arg: &Arg) {
    match arg {
        Arg::Int(v) => buf.extend_from_slice(&v.to_ne_bytes()),
        Arg::Uint(v) | Arg::Object(v) | Arg::NewId(v) => buf.extend_from_slice(&v.to_ne_bytes()),
        Arg::Str(s) => encode_str(buf, s),
        Arg::Bind {
            interface,
            version,
            new_id,
        } => {
            encode_str(buf, interface);
            buf.extend_from_slice(&version.to_ne_bytes());
            buf.extend_from_slice(&new_id.to_ne_bytes());
        }
    }
}

/// Encode a string: its length including the trailing NUL, the bytes, the NUL,
/// and zero padding up to a 4-byte boundary. A string too long for the length
/// word makes the message too long for encode, which then refuses it.
fn encode_str(buf: &mut Vec<u8>, s: &str) {
    let len = u32::try_from(s.len()).unwrap_or(u32::MAX).saturating_add(1);
    buf.extend_from_slice(&len.to_ne_bytes());
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

/// How many argument bytes a message keeps inline. Every event on the input
/// path is smaller (pointer motion is 12 bytes, a key 16), so the events that
/// arrive by the hundred per second never reach the heap; the rare larger one
/// (a registry global, an output name) spills.
const INLINE_BODY: usize = 32;

/// The argument bytes of a received event, owned so the connection buffer can
/// advance independently.
enum Body {
    Inline { len: u8, bytes: [u8; INLINE_BODY] },
    Heap(Vec<u8>),
}

/// A received event: its target object, its opcode, and the argument bytes
/// after the header.
pub struct Message {
    pub object: u32,
    pub opcode: u16,
    body: Body,
}

impl Message {
    /// Take a copy of body, inline when it fits.
    pub fn new(object: u32, opcode: u16, body: &[u8]) -> Message {
        let mut bytes = [0u8; INLINE_BODY];
        let body = match (bytes.get_mut(..body.len()), u8::try_from(body.len())) {
            (Some(inline), Ok(len)) => {
                inline.copy_from_slice(body);
                Body::Inline { len, bytes }
            }
            _ => Body::Heap(body.to_vec()),
        };
        Message {
            object,
            opcode,
            body,
        }
    }

    /// The argument bytes after the header.
    pub fn body(&self) -> &[u8] {
        match &self.body {
            Body::Inline { len, bytes } => bytes.get(..usize::from(*len)).unwrap_or_default(),
            Body::Heap(bytes) => bytes,
        }
    }
}

/// Sequential reader over an event's argument bytes, decoding each argument in
/// host byte order. Every read is bounds-checked: the bytes are the
/// compositor's.
pub struct Reader<'a> {
    /// What is left to read.
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { rest: data }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (head, rest) = self
            .rest
            .split_at_checked(n)
            .ok_or_else(|| Error::msg("truncated wayland message"))?;
        self.rest = rest;
        Ok(head)
    }

    fn word(&mut self) -> Result<[u8; 4]> {
        self.take(4)?
            .try_into()
            .map_err(|_| Error::msg("truncated wayland message"))
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_ne_bytes(self.word()?))
    }

    pub fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_ne_bytes(self.word()?))
    }

    /// A wl_fixed: a signed 24.8 fixed-point number, as used for pointer
    /// positions in surface-local logical pixels. Every value converts to f64
    /// exactly.
    pub fn fixed(&mut self) -> Result<f64> {
        Ok(f64::from(self.i32()?) / 256.0)
    }

    /// A string argument, without its trailing NUL and padding. A null string
    /// (length 0) reads as empty.
    pub fn string(&mut self) -> Result<&'a str> {
        let len = self.u32()? as usize;
        if len == 0 {
            return Ok("");
        }
        let bytes = self.take(len)?;
        let pad = (4 - (len % 4)) % 4;
        self.take(pad)?;
        // len counts the trailing NUL and is nonzero here.
        let text = bytes.split_last().map_or(bytes, |(_, text)| text);
        core::str::from_utf8(text).map_err(|_| Error::msg("invalid utf-8 in wayland string"))
    }
}

#[cfg(test)]
mod tests {
    use crate::platform::wire::*;

    fn header(buf: &[u8]) -> (u32, u32) {
        let object = u32::from_ne_bytes(buf[0..4].try_into().unwrap());
        let word = u32::from_ne_bytes(buf[4..8].try_into().unwrap());
        (object, word)
    }

    #[test]
    fn the_header_carries_size_and_opcode() {
        let mut buf = Vec::new();
        encode(&mut buf, 5, 2, &[Arg::Uint(0xdead_beef), Arg::Int(-1)]).unwrap();
        assert_eq!(buf.len(), 8 + 4 + 4);
        let (object, word) = header(&buf);
        assert_eq!(object, 5);
        assert_eq!(word >> 16, 16, "size in bytes");
        assert_eq!(word & 0xffff, 2, "opcode");
    }

    #[test]
    fn ids_and_numbers_encode_as_one_word_each_in_order() {
        // wl_shm_pool.create_buffer: a new id, then offset, size, stride and
        // format; and an object argument as wl_surface.attach takes one.
        let mut buf = Vec::new();
        let args = [Arg::NewId(12), Arg::Object(7), Arg::Int(-4), Arg::Uint(1)];
        encode(&mut buf, 9, 0, &args).unwrap();
        assert_eq!(buf.len(), 8 + 4 * 4);
        let mut r = Reader::new(&buf[8..]);
        assert_eq!(r.u32().unwrap(), 12);
        assert_eq!(r.u32().unwrap(), 7);
        assert_eq!(r.i32().unwrap(), -4);
        assert_eq!(r.u32().unwrap(), 1);
        assert!(r.u32().is_err(), "nothing after the last argument");
    }

    #[test]
    fn a_string_then_a_uint_round_trip_with_padding() {
        let mut buf = Vec::new();
        encode(&mut buf, 1, 0, &[Arg::Str("wl_shm"), Arg::Uint(7)]).unwrap();
        // The string is 4 (length) + "wl_shm\0" (7) padded to 8, so 12 bytes,
        // then the uint and the 8-byte header.
        assert_eq!(buf.len(), 8 + 12 + 4);
        let mut r = Reader::new(&buf[8..]);
        assert_eq!(r.string().unwrap(), "wl_shm");
        assert_eq!(r.u32().unwrap(), 7);
    }

    #[test]
    fn a_string_of_a_multiple_of_four_gets_a_whole_padding_word() {
        let mut buf = Vec::new();
        encode(&mut buf, 1, 0, &[Arg::Str("abc"), Arg::Str("abcd")]).unwrap();
        // "abc\0" is exactly 4; "abcd\0" is 5, padded to 8.
        assert_eq!(buf.len(), 8 + (4 + 4) + (4 + 8));
        let mut r = Reader::new(&buf[8..]);
        assert_eq!(r.string().unwrap(), "abc");
        assert_eq!(r.string().unwrap(), "abcd");
    }

    #[test]
    fn bind_encodes_interface_version_and_id() {
        let mut buf = Vec::new();
        let bind = Arg::Bind {
            interface: "wl_compositor",
            version: 4,
            new_id: 9,
        };
        encode(&mut buf, 2, 0, &[Arg::Uint(3), bind]).unwrap();
        let mut r = Reader::new(&buf[8..]);
        assert_eq!(r.u32().unwrap(), 3, "global name");
        assert_eq!(r.string().unwrap(), "wl_compositor");
        assert_eq!(r.u32().unwrap(), 4, "version");
        assert_eq!(r.u32().unwrap(), 9, "new id");
    }

    #[test]
    fn a_request_too_large_for_the_compositor_is_refused_whole() {
        let mut buf = Vec::new();
        encode(&mut buf, 3, 1, &[Arg::Uint(7)]).unwrap();
        let before = buf.clone();
        let long = "x".repeat(MAX_MESSAGE);
        assert!(encode(&mut buf, 5, 2, &[Arg::Str(&long)]).is_err());
        assert_eq!(buf, before, "the buffer holds only the request that fit");
    }

    #[test]
    fn a_request_of_exactly_the_maximum_is_sent() {
        let mut buf = Vec::new();
        // Header 8, length word 4, string and NUL padded: 4084 bytes of text.
        let text = "x".repeat(MAX_MESSAGE - 8 - 4 - 4);
        encode(&mut buf, 5, 2, &[Arg::Str(&text)]).unwrap();
        assert_eq!(buf.len(), MAX_MESSAGE);
        assert_eq!(header(&buf).1 >> 16, MAX_MESSAGE as u32);
    }

    #[test]
    fn the_reader_rejects_truncation() {
        let mut r = Reader::new(&[0u8, 0, 0]);
        assert!(r.u32().is_err());
        // A string whose length runs past the end of the body.
        let mut body = 100u32.to_ne_bytes().to_vec();
        body.extend_from_slice(b"abcd");
        assert!(Reader::new(&body).string().is_err());
    }

    #[test]
    fn a_null_string_reads_as_empty() {
        let body = 0u32.to_ne_bytes();
        assert_eq!(Reader::new(&body).string().unwrap(), "");
    }

    #[test]
    fn invalid_utf8_in_a_string_is_an_error() {
        let mut body = 3u32.to_ne_bytes().to_vec();
        body.extend_from_slice(&[0xff, 0xfe, 0, 0]);
        assert!(Reader::new(&body).string().is_err());
    }

    #[test]
    fn signed_ints_read_back_negative() {
        let mut buf = Vec::new();
        encode(&mut buf, 1, 0, &[Arg::Int(-1920), Arg::Int(i32::MIN)]).unwrap();
        let mut r = Reader::new(&buf[8..]);
        assert_eq!(r.i32().unwrap(), -1920);
        assert_eq!(r.i32().unwrap(), i32::MIN);
    }

    #[test]
    fn fixed_decodes_signed_24_8() {
        let mut body = Vec::new();
        for raw in [256i32, -256, 128, 1, i32::MAX] {
            body.extend_from_slice(&raw.to_ne_bytes());
        }
        let mut r = Reader::new(&body);
        assert_eq!(r.fixed().unwrap(), 1.0);
        assert_eq!(r.fixed().unwrap(), -1.0);
        assert_eq!(r.fixed().unwrap(), 0.5);
        assert_eq!(r.fixed().unwrap(), 1.0 / 256.0, "the smallest step");
        assert_eq!(
            r.fixed().unwrap(),
            8_388_607.996_093_75,
            "the largest value, exactly"
        );
    }

    #[test]
    fn a_small_body_rides_inline_and_reads_back_whole() {
        let body: Vec<u8> = (0..16).collect();
        let msg = Message::new(3, 2, &body);
        assert!(
            matches!(msg.body, Body::Inline { .. }),
            "a 16-byte body must not reach the heap"
        );
        assert_eq!(msg.body(), &body[..]);
        assert_eq!((msg.object, msg.opcode), (3, 2));
    }

    #[test]
    fn a_body_at_the_inline_bound_still_rides_inline() {
        let body = vec![0xab; INLINE_BODY];
        let msg = Message::new(1, 0, &body);
        assert!(matches!(msg.body, Body::Inline { .. }), "the bound fits");
        assert_eq!(msg.body(), &body[..]);
    }

    #[test]
    fn an_oversized_body_spills_to_the_heap_and_reads_back_whole() {
        let body: Vec<u8> = (0..INLINE_BODY as u32 * 3).map(|i| i as u8).collect();
        let msg = Message::new(2, 0, &body);
        assert!(
            matches!(msg.body, Body::Heap(_)),
            "past the bound it spills"
        );
        assert_eq!(msg.body(), &body[..]);
    }

    #[test]
    fn an_empty_body_reads_back_empty() {
        // wl_callback.done carries a u32, but wl_pointer.frame carries nothing.
        let msg = Message::new(9, 5, &[]);
        assert!(msg.body().is_empty());
    }
}
