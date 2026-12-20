//! Deflate compression and CRC-32 through the system zlib, for PNG: the
//! IDAT payload is a zlib stream, and every chunk ends in a CRC-32.
//!
//! Single-chunk streams use compress2. Multi-band streams deflate independent
//! raw blocks in parallel with Z_FULL_FLUSH between bands and Z_FINISH on the
//! last, then wrap them in a standard RFC 1950 header and combined Adler-32
//! trailer.

use core::ffi::{CStr, c_char, c_int, c_uint, c_ulong, c_void};
use core::mem;
use core::ptr::NonNull;

use crate::platform::error::{Error, Result};

/// Zlib 1.x ABI version string passed to deflateInit2_ so zlib rejects an
/// incompatible major version alongside the z_stream size check.
const ZLIB_ABI_VERSION: &CStr = c"1.2.13";

const Z_OK: c_int = 0;
const Z_STREAM_END: c_int = 1;
const Z_BUF_ERROR: c_int = -5;

const Z_NO_FLUSH: c_int = 0;
const Z_FULL_FLUSH: c_int = 3;
const Z_FINISH: c_int = 4;

const Z_DEFLATED: c_int = 8;
const Z_DEFAULT_STRATEGY: c_int = 0;
/// Raw deflate with a 32 KiB window and no zlib header or Adler-32 trailer.
const RAW_WINDOW_BITS: c_int = -15;
const DEFAULT_MEM_LEVEL: c_int = 8;

/// Mirror of zlib's z_stream on Linux LP64. The layout test pins its size and
/// every field offset against zlib.h.
#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: c_uint,
    total_in: c_ulong,
    next_out: *mut u8,
    avail_out: c_uint,
    total_out: c_ulong,
    msg: *const c_char,
    state: *mut c_void,
    zalloc: *mut c_void,
    zfree: *mut c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: c_ulong,
    reserved: c_ulong,
}

/// Owned initialized deflate stream, releasing zlib's internal state on drop.
/// Stored behind a raw heap pointer so ZStream stays at one address and never
/// creates an exclusive Rust reference while zlib holds its internal s->strm
/// back-pointer.
struct DeflateStream {
    strm: NonNull<ZStream>,
}

impl DeflateStream {
    fn new_raw(level: i32) -> Result<Self> {
        let ptr = Box::into_raw(Box::new(ZStream {
            next_in: core::ptr::null(),
            avail_in: 0,
            total_in: 0,
            next_out: core::ptr::null_mut(),
            avail_out: 0,
            total_out: 0,
            msg: core::ptr::null(),
            state: core::ptr::null_mut(),
            zalloc: core::ptr::null_mut(),
            zfree: core::ptr::null_mut(),
            opaque: core::ptr::null_mut(),
            data_type: 0,
            adler: 0,
            reserved: 0,
        }));
        let Some(strm) = NonNull::new(ptr) else {
            return Err(Error::msg("z_stream allocation failed"));
        };
        let Ok(size) = c_int::try_from(mem::size_of::<ZStream>()) else {
            // SAFETY: ptr came from Box::into_raw above and has not been
            // initialized by zlib.
            unsafe { drop(Box::from_raw(strm.as_ptr())) };
            return Err(Error::msg("z_stream size out of range"));
        };
        // SAFETY: ZLIB_ABI_VERSION is a static NUL-terminated string, and
        // deflateInit2_ initializes the heap-allocated ZStream in place using
        // its size.
        let rc = unsafe {
            deflateInit2_(
                strm.as_ptr(),
                level,
                Z_DEFLATED,
                RAW_WINDOW_BITS,
                DEFAULT_MEM_LEVEL,
                Z_DEFAULT_STRATEGY,
                ZLIB_ABI_VERSION.as_ptr(),
                size,
            )
        };
        if rc != Z_OK {
            // SAFETY: ptr came from Box::into_raw above and deflateInit2_
            // failed, so zlib holds no state to end.
            unsafe { drop(Box::from_raw(strm.as_ptr())) };
            return Err(Error::msg(format!("zlib deflateInit2 failed: {rc}")));
        }
        Ok(Self { strm })
    }

    fn bound(&mut self, source_len: c_ulong) -> c_ulong {
        // SAFETY: self.strm is an initialized deflate stream at its original
        // address.
        unsafe { deflateBound(self.strm.as_ptr(), source_len) }
    }

    /// Run one deflate call, returning (rc, consumed, produced, avail_out_after).
    fn step(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        flush: c_int,
    ) -> (c_int, usize, usize, u32) {
        let chunk_in = input.len().min(c_uint::MAX as usize);
        let avail_out = output.len().min(c_uint::MAX as usize);
        let strm = self.strm.as_ptr();
        // SAFETY: strm is an initialized ZStream owned exclusively by self.
        // When chunk_in > 0, next_in points to chunk_in readable bytes in
        // input; otherwise next_in is null with avail_in == 0. next_out points
        // to avail_out writable bytes in output. Both slices live across the
        // call, do not alias, and field accesses stay on raw pointers so
        // zlib's internal back-pointer remains valid.
        unsafe {
            (*strm).next_in = if chunk_in == 0 {
                core::ptr::null()
            } else {
                input.as_ptr()
            };
            (*strm).avail_in = chunk_in as c_uint;
            (*strm).next_out = output.as_mut_ptr();
            (*strm).avail_out = avail_out as c_uint;
            let rc = deflate(strm, flush);
            let avail_in_after = (*strm).avail_in;
            let avail_out_after = (*strm).avail_out;
            let consumed = chunk_in.saturating_sub(avail_in_after as usize);
            let produced = avail_out.saturating_sub(avail_out_after as usize);
            (rc, consumed, produced, avail_out_after)
        }
    }
}

impl Drop for DeflateStream {
    fn drop(&mut self) {
        // SAFETY: self.strm came from Box::into_raw and was initialized by
        // deflateInit2_; deflateEnd frees zlib's internal state before
        // releasing the ZStream allocation.
        unsafe {
            deflateEnd(self.strm.as_ptr());
            drop(Box::from_raw(self.strm.as_ptr()));
        }
    }
}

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
    fn deflateInit2_(
        strm: *mut ZStream,
        level: c_int,
        method: c_int,
        window_bits: c_int,
        mem_level: c_int,
        strategy: c_int,
        version: *const c_char,
        stream_size: c_int,
    ) -> c_int;
    fn deflateBound(strm: *mut ZStream, source_len: c_ulong) -> c_ulong;
    fn deflate(strm: *mut ZStream, flush: c_int) -> c_int;
    fn deflateEnd(strm: *mut ZStream) -> c_int;
    #[link_name = "adler32"]
    fn adler32_raw(adler: c_ulong, buf: *const u8, len: c_uint) -> c_ulong;
    #[link_name = "crc32"]
    fn crc32_raw(crc: c_ulong, buf: *const u8, len: c_uint) -> c_ulong;
}

/// One raw deflate chunk and the Adler-32 of its uncompressed input, for
/// parallel assembly into a single zlib stream.
pub struct RawBlock {
    pub bytes: Vec<u8>,
    pub adler: u32,
    pub raw_len: usize,
}

/// Deflate data as one raw block (no zlib header or trailer). When finish is
/// false, the block ends on a byte boundary with Z_FULL_FLUSH so another block
/// can follow it directly; when finish is true, it closes the deflate stream
/// with Z_FINISH.
pub fn deflate_raw_block(data: &[u8], level: i32, finish: bool) -> Result<RawBlock> {
    let source_len =
        c_ulong::try_from(data.len()).map_err(|_| Error::msg("input too large to compress"))?;
    let mut stream = DeflateStream::new_raw(level)?;
    let bound = usize::try_from(stream.bound(source_len))
        .ok()
        .and_then(|n| n.checked_add(64))
        .ok_or_else(|| Error::msg("deflate bound out of range"))?;
    deflate_raw_block_with(&mut stream, data, finish, bound)
}

fn deflate_raw_block_with(
    stream: &mut DeflateStream,
    data: &[u8],
    finish: bool,
    initial_cap: usize,
) -> Result<RawBlock> {
    let mut out = vec![0u8; initial_cap.max(1)];
    let mut in_pos = 0usize;
    let mut out_pos = 0usize;
    let end_flush = if finish { Z_FINISH } else { Z_FULL_FLUSH };
    // True once end_flush has been submitted after all input was consumed.
    // When Z_FULL_FLUSH ends on an exact buffer boundary (avail_out == 0 with
    // nothing left pending), the follow-up call returns Z_BUF_ERROR.
    let mut flushed_end = false;

    loop {
        let remaining = data.len() - in_pos;
        let chunk_in = remaining.min(c_uint::MAX as usize);
        let flush = if remaining == chunk_in {
            end_flush
        } else {
            Z_NO_FLUSH
        };
        if out_pos == out.len() {
            let grow = (out.len() / 2).max(4096);
            let new_len = out
                .len()
                .checked_add(grow)
                .ok_or_else(|| Error::msg("deflate output overflows"))?;
            out.resize(new_len, 0);
        }
        let Some(input) = data.get(in_pos..) else {
            return Err(Error::msg("deflate input offset out of range"));
        };
        let Some(output) = out.get_mut(out_pos..) else {
            return Err(Error::msg("deflate output offset out of range"));
        };
        let (rc, consumed, produced, avail_out_after) = stream.step(input, output, flush);
        in_pos += consumed;
        out_pos += produced;
        match rc {
            Z_STREAM_END => {
                if finish && in_pos == data.len() {
                    break;
                }
                return Err(Error::msg("zlib deflate ended early"));
            }
            Z_OK => {
                if flush == end_flush && in_pos == data.len() {
                    flushed_end = true;
                }
                if !finish && in_pos == data.len() && avail_out_after > 0 {
                    break;
                }
            }
            Z_BUF_ERROR => {
                if !finish && flushed_end && in_pos == data.len() {
                    break;
                }
                return Err(Error::msg("zlib deflate stalled"));
            }
            rc => return Err(Error::msg(format!("zlib deflate failed: {rc}"))),
        }
    }
    out.truncate(out_pos);
    Ok(RawBlock {
        bytes: out,
        adler: adler32(data),
        raw_len: data.len(),
    })
}

/// Wrap raw deflate blocks (the last closed with finish = true) in a standard
/// zlib header and combined Adler-32 trailer. An empty slice produces a valid
/// empty zlib stream.
pub fn finish_raw_stream(blocks: &[RawBlock], level: i32) -> Vec<u8> {
    let payload: usize = if blocks.is_empty() {
        2
    } else {
        blocks.iter().map(|b| b.bytes.len()).sum()
    };
    let mut out = Vec::with_capacity(2 + payload + 4);
    out.extend_from_slice(&zlib_header(level));
    let mut adler = 1u32;
    if blocks.is_empty() {
        // RFC 1951 empty final fixed-Huffman block (BFINAL=1, BTYPE=01, EOB=0).
        out.extend_from_slice(&[0x03, 0x00]);
    } else {
        for b in blocks {
            out.extend_from_slice(&b.bytes);
            adler = adler32_combine(adler, b.adler, b.raw_len);
        }
    }
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

/// RFC 1950 two-byte header for 32 KiB deflate with FCHECK satisfying
/// (CMF * 256 + FLG) % 31 == 0.
fn zlib_header(level: i32) -> [u8; 2] {
    let flg = match level {
        ..=1 => 0x01,
        2..=5 => 0x5e,
        6 => 0x9c,
        _ => 0xda,
    };
    [0x78, flg]
}

fn adler32(data: &[u8]) -> u32 {
    let mut adler: c_ulong = 1;
    for chunk in data.chunks(c_uint::MAX as usize) {
        // SAFETY: chunk is readable for its length, which fits c_uint.
        adler = unsafe { adler32_raw(adler, chunk.as_ptr(), chunk.len() as c_uint) };
    }
    adler as u32
}

/// The Adler-32 of two concatenated buffers given their individual checksums
/// and the second buffer's byte length.
fn adler32_combine(a1: u32, a2: u32, len2: usize) -> u32 {
    const BASE: u64 = 65_521;
    let rem = (len2 as u64) % BASE;
    let s1_a = u64::from(a1 & 0xffff) % BASE;
    let s2_a = u64::from(a1 >> 16) % BASE;
    let s1_b = u64::from(a2 & 0xffff) % BASE;
    let s2_b = u64::from(a2 >> 16) % BASE;
    let s1 = (s1_a + s1_b + BASE - 1) % BASE;
    let s2 = (s2_a + s2_b + rem * (s1_a + BASE - 1)) % BASE;
    ((s2 as u32) << 16) | (s1 as u32)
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
    use core::mem::{offset_of, size_of};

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

    /// sizeof and offsetof over zlib.h from a C compiler, LP64.
    #[test]
    fn z_stream_layout_matches_the_c_abi() {
        assert_eq!(size_of::<ZStream>(), 112);
        assert_eq!(offset_of!(ZStream, next_in), 0);
        assert_eq!(offset_of!(ZStream, avail_in), 8);
        assert_eq!(offset_of!(ZStream, total_in), 16);
        assert_eq!(offset_of!(ZStream, next_out), 24);
        assert_eq!(offset_of!(ZStream, avail_out), 32);
        assert_eq!(offset_of!(ZStream, total_out), 40);
        assert_eq!(offset_of!(ZStream, msg), 48);
        assert_eq!(offset_of!(ZStream, state), 56);
        assert_eq!(offset_of!(ZStream, zalloc), 64);
        assert_eq!(offset_of!(ZStream, zfree), 72);
        assert_eq!(offset_of!(ZStream, opaque), 80);
        assert_eq!(offset_of!(ZStream, data_type), 88);
        assert_eq!(offset_of!(ZStream, adler), 96);
        assert_eq!(offset_of!(ZStream, reserved), 104);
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
        assert!(deflate_raw_block(b"data", 42, true).is_err());
    }

    #[test]
    fn zlib_header_passes_fcheck_for_every_level() {
        for level in 0..=9 {
            let h = zlib_header(level);
            assert_eq!(u16::from_be_bytes(h) % 31, 0, "level {level}");
        }
    }

    #[test]
    fn adler32_combine_matches_whole_buffer_checksum() {
        let data: Vec<u8> = (0..150_000u32)
            .map(|i| ((i.wrapping_mul(37) ^ (i >> 5)) & 0xff) as u8)
            .collect();
        let whole = adler32(&data);
        for split in [0, 1, 17, 65_520, 65_521, 65_522, 100_000, data.len()] {
            let (left, right) = data.split_at(split);
            let combined = adler32_combine(adler32(left), adler32(right), right.len());
            assert_eq!(combined, whole, "split at {split}");
        }
        // Trigger s1_a == 0 mod 65521 (257 * 255 = 65535; sum = 65520 gives s1 = 0).
        let mut zero_s1 = vec![255u8; 256];
        zero_s1.push(240); // 256 * 255 + 240 = 65520 -> s1 = (1 + 65520) % 65521 = 0
        assert_eq!(adler32(&zero_s1) & 0xffff, 0);
        let tail = b"after zero s1";
        let mut both = zero_s1.clone();
        both.extend_from_slice(tail);
        assert_eq!(
            adler32_combine(adler32(&zero_s1), adler32(tail), tail.len()),
            adler32(&both)
        );
    }

    #[test]
    fn raw_blocks_assemble_into_a_valid_zlib_stream() {
        let mut state = 0x1234_5678u32;
        let data: Vec<u8> = (0..200_000)
            .map(|i| {
                if (i / 1024) % 3 == 0 {
                    (i % 13) as u8
                } else {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    state as u8
                }
            })
            .collect();

        for level in [0, 1, 3, 6, 9] {
            for parts in [1, 2, 4, 16] {
                let chunk = data.len().div_ceil(parts);
                let slices: Vec<&[u8]> = data.chunks(chunk).collect();
                let blocks: Vec<RawBlock> = slices
                    .iter()
                    .enumerate()
                    .map(|(idx, slice)| {
                        deflate_raw_block(slice, level, idx + 1 == slices.len()).expect("deflate")
                    })
                    .collect();
                let stream = finish_raw_stream(&blocks, level);
                assert_eq!(
                    inflate(&stream, data.len()),
                    data,
                    "level {level}, {parts} parts"
                );
            }
        }
    }

    #[test]
    fn raw_blocks_handle_empty_slices_and_exact_buffer_boundaries() {
        let payload: Vec<u8> = (0..4096u32).map(|i| (i * 11 % 251) as u8).collect();
        for level in [0, 1, 3, 6] {
            // Empty blocks before, between, and at the end of non-empty blocks.
            let blocks = [
                deflate_raw_block(&[], level, false).expect("empty head"),
                deflate_raw_block(&payload, level, false).expect("middle"),
                deflate_raw_block(&[], level, false).expect("empty gap"),
                deflate_raw_block(&payload[..17], level, true).expect("tail"),
            ];
            let mut expected = payload.clone();
            expected.extend_from_slice(&payload[..17]);
            let stream = finish_raw_stream(&blocks, level);
            assert_eq!(inflate(&stream, expected.len()), expected, "level {level}");

            // Single empty finishing block and empty block list.
            let empty = [deflate_raw_block(&[], level, true).expect("empty finish")];
            let stream = finish_raw_stream(&empty, level);
            assert_eq!(inflate(&stream, 0), b"", "empty finish level {level}");
            let no_blocks = finish_raw_stream(&[], level);
            assert_eq!(inflate(&no_blocks, 0), b"", "empty list level {level}");
        }

        // Force exact-boundary output buffer exhaustion on both Z_FULL_FLUSH
        // and Z_FINISH, plus tiny initial capacity growth.
        let tail = deflate_raw_block(b"tail", 3, true).expect("tail");
        let mut with_tail = payload.clone();
        with_tail.extend_from_slice(b"tail");
        for finish in [false, true] {
            let reference = deflate_raw_block(&payload, 3, finish).expect("reference");
            let exact = reference.bytes.len();
            for cap in [1, exact.saturating_sub(1), exact, exact + 1] {
                let mut stream = DeflateStream::new_raw(3).expect("init");
                let got =
                    deflate_raw_block_with(&mut stream, &payload, finish, cap).expect("deflate");
                assert_eq!(got.adler, reference.adler);
                if finish {
                    assert_eq!(
                        got.bytes, reference.bytes,
                        "finish=true, cap={cap}, exact={exact}"
                    );
                    let wrapped = finish_raw_stream(&[got], 3);
                    assert_eq!(inflate(&wrapped, payload.len()), payload);
                } else {
                    let wrapped = finish_raw_stream(
                        &[
                            got,
                            RawBlock {
                                bytes: tail.bytes.clone(),
                                adler: tail.adler,
                                raw_len: tail.raw_len,
                            },
                        ],
                        3,
                    );
                    assert_eq!(
                        inflate(&wrapped, with_tail.len()),
                        with_tail,
                        "finish=false, cap={cap}, exact={exact}"
                    );
                }
            }
        }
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
