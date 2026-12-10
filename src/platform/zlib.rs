//! Deflate compression and CRC-32 through the system zlib, for PNG: the
//! IDAT payload is a zlib stream, and every chunk ends in a CRC-32.

use core::ffi::{c_int, c_uint, c_ulong};

use crate::platform::error::{Error, Result};

const Z_OK: c_int = 0;

#[link(name = "z")]
unsafe extern "C" {
    fn compressBound(source_len: c_ulong) -> c_ulong;
    fn compress2(
        dest: *mut u8,
        dest_len: *mut c_ulong,
        source: *const u8,
        source_len: c_ulong,
        level: c_int,
    ) -> c_int;
    #[link_name = "crc32"]
    fn crc32_raw(crc: c_ulong, buf: *const u8, len: c_uint) -> c_ulong;
}

/// data as one zlib stream (a header, deflate blocks, an Adler-32 trailer) at
/// level 0 (stored) through 9 (smallest).
pub fn compress(data: &[u8], level: i32) -> Result<Vec<u8>> {
    let source_len =
        c_ulong::try_from(data.len()).map_err(|_| Error::msg("input too large to compress"))?;
    // SAFETY: compressBound is a pure function of its argument.
    let bound = unsafe { compressBound(source_len) };
    let mut out =
        vec![0u8; usize::try_from(bound).map_err(|_| Error::msg("compress bound out of range"))?];
    let mut out_len = bound;
    // SAFETY: out is writable for bound bytes and out_len says so; data is
    // readable for source_len bytes. zlib writes at most out_len bytes and
    // stores the count written back into out_len.
    let rc = unsafe {
        compress2(
            out.as_mut_ptr(),
            &mut out_len,
            data.as_ptr(),
            source_len,
            level,
        )
    };
    if rc != Z_OK {
        return Err(Error::msg(format!("zlib compress2 failed: {rc}")));
    }
    out.truncate(usize::try_from(out_len).unwrap_or(0));
    Ok(out)
}

/// The CRC-32 of data, continuing from initial: 0 to start, or the CRC of the
/// bytes before data to extend it. Fed in pieces zlib's length type holds.
pub fn crc32(initial: u32, data: &[u8]) -> u32 {
    let mut crc = c_ulong::from(initial);
    for chunk in data.chunks(c_uint::MAX as usize) {
        // SAFETY: chunk is readable for its length, which fits c_uint.
        crc = unsafe { crc32_raw(crc, chunk.as_ptr(), chunk.len() as c_uint) };
    }
    // A CRC-32 is 32 bits; zlib returns it in an unsigned long.
    crc as u32
}

#[cfg(test)]
mod tests {
    use crate::platform::zlib::*;

    // The inverse, declared for the tests only.
    #[link(name = "z")]
    unsafe extern "C" {
        fn uncompress(
            dest: *mut u8,
            dest_len: *mut c_ulong,
            source: *const u8,
            source_len: c_ulong,
        ) -> c_int;
    }

    fn inflate(stream: &[u8], len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len.max(1)];
        let mut out_len = out.len() as c_ulong;
        // SAFETY: out is writable for out_len bytes and stream readable for
        // its length.
        let rc = unsafe {
            uncompress(
                out.as_mut_ptr(),
                &mut out_len,
                stream.as_ptr(),
                stream.len() as c_ulong,
            )
        };
        assert_eq!(rc, Z_OK, "the stream inflates");
        out.truncate(out_len as usize);
        out
    }

    #[test]
    fn a_compressed_stream_inflates_to_the_input() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 251) as u8).collect();
        for level in [0, 1, 6, 9] {
            let stream = compress(&data, level).expect("compresses");
            assert_eq!(inflate(&stream, data.len()), data, "level {level}");
        }
    }

    #[test]
    fn repetitive_input_shrinks() {
        let data = vec![0x42u8; 1 << 20];
        let stream = compress(&data, 6).unwrap();
        assert!(stream.len() < data.len() / 100, "{} bytes", stream.len());
    }

    #[test]
    fn an_empty_input_is_a_valid_empty_stream() {
        let stream = compress(&[], 6).expect("compresses");
        assert!(!stream.is_empty(), "a header and a trailer");
        assert_eq!(inflate(&stream, 0), b"");
        assert_eq!(crc32(0, &[]), 0);
        assert_eq!(crc32(0x1234_5678, &[]), 0x1234_5678, "nothing to extend by");
    }

    #[test]
    fn an_invalid_level_is_an_error() {
        assert!(compress(b"data", 42).is_err());
    }

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
        // The CRC of a PNG IEND chunk: its type with no data.
        assert_eq!(crc32(0, b"IEND"), 0xAE42_6082);
    }

    #[test]
    fn crc32_continues_across_pieces() {
        let whole = crc32(0, b"123456789");
        assert_eq!(crc32(crc32(0, b"1234"), b"56789"), whole);
    }
}
