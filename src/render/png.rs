//! PNG encoder for 8-bit RGB (color type 2, no alpha). Each row is filtered
//! with whichever of the five filters (None, Sub, Up, Average, Paeth) gives
//! the smallest sum of absolute signed bytes, then the image is deflated by
//! zlib into one IDAT chunk. Large images split into horizontal row bands
//! filtered and deflated in parallel.

use crate::platform::error::{Error, Result};
use crate::platform::zlib::{self, RawBlock};

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
/// Highest fast-engine deflate level in zlib.
const LEVEL: i32 = 3;
const BPP: usize = 3;
/// Minimum RGB payload size before splitting into parallel worker bands.
const PARALLEL_THRESHOLD: usize = 256 * 1024;
/// Minimum rows per band so each worker keeps enough deflate history.
const MIN_ROWS_PER_BAND: usize = 64;
const MAX_BANDS: usize = 16;

/// Scratch buffers reused across rows within one band.
struct FilterBufs {
    sub: Vec<u8>,
    up: Vec<u8>,
    avg: Vec<u8>,
    paeth: Vec<u8>,
}

impl FilterBufs {
    fn new(row_len: usize) -> Self {
        Self {
            sub: vec![0u8; row_len],
            up: vec![0u8; row_len],
            avg: vec![0u8; row_len],
            paeth: vec![0u8; row_len],
        }
    }
}

/// Encode width x height XRGB pixels, row after row.
pub fn encode_rgb(px: &[u32], width: u32, height: u32) -> Result<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(Error::msg(format!(
            "cannot encode a {width}x{height} image"
        )));
    }
    let w = width as usize;
    let h = height as usize;
    let need = w
        .checked_mul(h)
        .ok_or_else(|| Error::msg("image size overflows"))?;
    let Some(px) = px.get(..need) else {
        return Err(Error::msg("pixel buffer shorter than the image"));
    };
    let row_len = w
        .checked_mul(BPP)
        .ok_or_else(|| Error::msg("image row overflows"))?;
    let raw_total = row_len
        .checked_add(1)
        .and_then(|r| r.checked_mul(h))
        .ok_or_else(|| Error::msg("image size overflows"))?;
    let bands = band_count(raw_total, h);
    let data = if bands <= 1 {
        let raw = filter_band(px, w, 0, h, row_len);
        zlib::compress(&raw, LEVEL)?
    } else {
        encode_parallel(px, w, h, row_len, bands)?
    };

    let mut out = Vec::with_capacity(data.len() + 64);
    out.extend_from_slice(&SIGNATURE);
    // Width, height, bit depth 8, color type 2 (RGB), then compression,
    // filter and interlace methods 0.
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    write_chunk(&mut out, b"IHDR", &ihdr)?;
    write_chunk(&mut out, b"IDAT", &data)?;
    write_chunk(&mut out, b"IEND", &[])?;
    Ok(out)
}

fn band_count(raw_total: usize, height: usize) -> usize {
    if raw_total < PARALLEL_THRESHOLD {
        return 1;
    }
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_BANDS);
    threads.min(height / MIN_ROWS_PER_BAND).max(1)
}

fn encode_band(
    px: &[u32],
    w: usize,
    y0: usize,
    y1: usize,
    row_len: usize,
    finish: bool,
) -> Result<RawBlock> {
    let raw = filter_band(px, w, y0, y1, row_len);
    zlib::deflate_raw_block(&raw, LEVEL, finish)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the bands only compute, so the caller waits for the slowest band and nothing else"
)]
fn encode_parallel(
    px: &[u32],
    w: usize,
    h: usize,
    row_len: usize,
    bands: usize,
) -> Result<Vec<u8>> {
    enum BandWork<'a> {
        Spawned(std::thread::ScopedJoinHandle<'a, Result<RawBlock>>),
        Inline { y0: usize, y1: usize, finish: bool },
    }

    let bands = bands.max(1);
    let rows_per = h.div_ceil(bands);
    let first_y1 = rows_per.min(h);
    let first_finish = first_y1 == h;
    let blocks: Vec<RawBlock> = std::thread::scope(|scope| -> Result<Vec<RawBlock>> {
        let mut work = Vec::with_capacity(bands - 1);
        for b in 1..bands {
            let y0 = b.saturating_mul(rows_per);
            let y1 = y0.saturating_add(rows_per).min(h);
            if y0 >= y1 {
                continue;
            }
            let finish = y1 == h;
            match std::thread::Builder::new()
                .spawn_scoped(scope, move || encode_band(px, w, y0, y1, row_len, finish))
            {
                Ok(handle) => work.push(BandWork::Spawned(handle)),
                Err(_) => work.push(BandWork::Inline { y0, y1, finish }),
            }
        }
        let first = encode_band(px, w, 0, first_y1, row_len, first_finish)?;
        let mut out = Vec::with_capacity(1 + work.len());
        out.push(first);
        for item in work {
            let block = match item {
                BandWork::Spawned(handle) => handle
                    .join()
                    .map_err(|_| Error::msg("PNG worker thread failed"))??,
                BandWork::Inline { y0, y1, finish } => encode_band(px, w, y0, y1, row_len, finish)?,
            };
            out.push(block);
        }
        Ok(out)
    })?;
    Ok(zlib::finish_raw_stream(&blocks, LEVEL))
}

fn unpack_rgb(dst: &mut [u8], row: &[u32]) {
    for (rgb, &p) in dst.as_chunks_mut::<3>().0.iter_mut().zip(row) {
        *rgb = [(p >> 16) as u8, (p >> 8) as u8, p as u8];
    }
}

/// Filter rows y0..y1 of px (width w), seeding prev from row y0 - 1 when y0 > 0.
fn filter_band(px: &[u32], w: usize, y0: usize, y1: usize, row_len: usize) -> Vec<u8> {
    let mut raw = Vec::with_capacity((row_len + 1) * (y1 - y0));
    let mut prev = vec![0u8; row_len];
    let mut cur = vec![0u8; row_len];
    let mut bufs = FilterBufs::new(row_len);
    if y0 > 0
        && let Some(above) = px.get((y0 - 1) * w..y0 * w)
    {
        unpack_rgb(&mut prev, above);
    }
    for y in y0..y1 {
        let Some(row) = px.get(y * w..(y + 1) * w) else {
            continue;
        };
        unpack_rgb(&mut cur, row);
        let (kind, bytes) = filter_row(&cur, &prev, &mut bufs);
        raw.push(kind);
        raw.extend_from_slice(bytes);
        std::mem::swap(&mut prev, &mut cur);
    }
    raw
}

#[inline]
fn score(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .map(|&b| u64::from((b as i8).unsigned_abs()))
        .sum()
}

/// Filter cur against prev with whichever of the five PNG filters minimizes
/// the sum of absolute signed bytes, returning its filter type byte and bytes.
fn filter_row<'a>(cur: &'a [u8], prev: &[u8], bufs: &'a mut FilterBufs) -> (u8, &'a [u8]) {
    let n = cur.len();
    if prev.len() != n
        || bufs.sub.len() != n
        || bufs.up.len() != n
        || bufs.avg.len() != n
        || bufs.paeth.len() != n
    {
        return (0, cur);
    }
    for ((d, &x), &b) in bufs.up.iter_mut().zip(cur).zip(prev) {
        *d = x.wrapping_sub(b);
    }
    let up_s = score(&bufs.up);
    if up_s == 0 {
        return (2, &bufs.up);
    }
    let none_s = score(cur);
    if none_s == 0 {
        return (0, cur);
    }

    let head = n.min(BPP);
    let (
        Some((cur_h, cur_t)),
        Some((cur_a, _)),
        Some((prev_h, prev_t)),
        Some((prev_c, _)),
        Some((sub_h, sub_t)),
        Some((avg_h, avg_t)),
        Some((paeth_h, paeth_t)),
    ) = (
        cur.split_at_checked(head),
        cur.split_at_checked(n - head),
        prev.split_at_checked(head),
        prev.split_at_checked(prev.len().saturating_sub(head)),
        bufs.sub.split_at_mut_checked(head),
        bufs.avg.split_at_mut_checked(head),
        bufs.paeth.split_at_mut_checked(head),
    )
    else {
        return (0, cur);
    };

    sub_h.copy_from_slice(cur_h);
    for ((d, &x), &a) in sub_t.iter_mut().zip(cur_t).zip(cur_a) {
        *d = x.wrapping_sub(a);
    }
    let sub_s = score(&bufs.sub);

    for ((d, &x), &b) in avg_h.iter_mut().zip(cur_h).zip(prev_h) {
        *d = x.wrapping_sub(b >> 1);
    }
    for (((d, &x), &a), &b) in avg_t.iter_mut().zip(cur_t).zip(cur_a).zip(prev_t) {
        *d = x.wrapping_sub(((u16::from(a) + u16::from(b)) >> 1) as u8);
    }
    let avg_s = score(&bufs.avg);

    for ((d, &x), &b) in paeth_h.iter_mut().zip(cur_h).zip(prev_h) {
        *d = x.wrapping_sub(b);
    }
    for ((((d, &x), &a), &b), &c) in paeth_t
        .iter_mut()
        .zip(cur_t)
        .zip(cur_a)
        .zip(prev_t)
        .zip(prev_c)
    {
        *d = x.wrapping_sub(paeth_predictor(a, b, c));
    }
    let paeth_s = score(&bufs.paeth);

    let mut best = (0u8, none_s);
    for (kind, s) in [(1u8, sub_s), (2, up_s), (3, avg_s), (4, paeth_s)] {
        if s < best.1 {
            best = (kind, s);
        }
    }
    match best.0 {
        0 => (0, cur),
        1 => (1, &bufs.sub),
        2 => (2, &bufs.up),
        3 => (3, &bufs.avg),
        _ => (4, &bufs.paeth),
    }
}

#[inline]
fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let a16 = i16::from(a);
    let b16 = i16::from(b);
    let c16 = i16::from(c);
    let pa = (b16 - c16).abs();
    let pb = (a16 - c16).abs();
    let pc = (a16 + b16 - 2 * c16).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) -> Result<()> {
    let len = u32::try_from(data.len()).map_err(|_| Error::msg("PNG chunk too large"))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = zlib::crc32(zlib::crc32(0, kind), data);
    out.extend_from_slice(&crc.to_be_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::render::png::*;

    /// Decode with an independent decoder into (width, height, RGB bytes).
    fn decode(png: &[u8]) -> (usize, usize, Vec<u8>) {
        let mut decoder = zune_png::PngDecoder::new(std::io::Cursor::new(png));
        let samples = match decoder.decode().expect("decode") {
            zune_core::result::DecodingResult::U8(s) => s,
            _ => panic!("not 8 bits a channel"),
        };
        let (w, h) = decoder.dimensions().expect("dimensions");
        (w, h, samples)
    }

    fn rgb_of(px: &[u32]) -> Vec<u8> {
        px.iter()
            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
            .collect()
    }

    #[test]
    fn a_gradient_round_trips() {
        let (w, h) = (7u32, 5u32);
        let px: Vec<u32> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                0xff00_0000 | (x * 36) << 16 | (y * 60) << 8 | 0x40
            })
            .collect();
        let png = encode_rgb(&px, w, h).expect("encode");
        assert_eq!(decode(&png), (7, 5, rgb_of(&px)));
    }

    #[test]
    fn a_single_pixel_round_trips() {
        let png = encode_rgb(&[0xff123456], 1, 1).expect("encode");
        assert_eq!(decode(&png), (1, 1, vec![0x12, 0x34, 0x56]));
    }

    #[test]
    fn a_large_noise_image_round_trips() {
        let (w, h) = (4000u32, 2400u32);
        let mut state = 0x2545_f491_u32;
        let px: Vec<u32> = (0..w * h)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state | 0xff00_0000
            })
            .collect();
        let png = encode_rgb(&px, w, h).expect("encode");
        let (dw, dh, rgb) = decode(&png);
        assert_eq!((dw, dh), (4000, 2400));
        assert!(rgb == rgb_of(&px), "the pixels differ");
    }

    #[test]
    fn each_filter_wins_on_a_row_made_for_it() {
        let mut bufs = FilterBufs::new(12);
        let zeros = [0u8; 12];
        // None: an all-zero row is already as small as it gets.
        assert_eq!(filter_row(&zeros, &[50; 12], &mut bufs).0, 0);
        // Sub: a horizontal ramp on top of a noisy previous row.
        let ramp: Vec<u8> = (0..12).map(|i| 100 + (i / 3) as u8 * 10).collect();
        let noise = [7, 200, 13, 90, 1, 250, 66, 3, 180, 40, 120, 9];
        assert_eq!(filter_row(&ramp, &noise, &mut bufs).0, 1);
        // Up: a row equal to the previous noisy row.
        assert_eq!(filter_row(&noise, &noise, &mut bufs).0, 2);
        // Average: each byte is the mean of its left and up neighbors.
        let prev = [100, 100, 100, 200, 200, 200, 100, 100, 100, 200, 200, 200];
        let mut cur = [0u8; 12];
        for i in 0..12 {
            let a = if i >= 3 { u16::from(cur[i - 3]) } else { 0 };
            cur[i] = ((a + u16::from(prev[i])) / 2) as u8;
        }
        assert_eq!(filter_row(&cur, &prev, &mut bufs).0, 3);
        // Paeth: a gray row whose pixels follow the Paeth predictor, which
        // picks the left, the up and the upper-left neighbor in turn.
        let gray = |v: [u8; 4]| -> Vec<u8> { v.iter().flat_map(|&g| [g, g, g]).collect() };
        let prev = gray([243, 141, 230, 72]);
        let cur = gray([13, 13, 141, 72]);
        assert_eq!(filter_row(&cur, &prev, &mut bufs).0, 4);
    }

    fn reference_filter(kind: u8, cur: &[u8], prev: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(cur.len());
        for i in 0..cur.len() {
            let x = cur[i];
            let a = if i >= BPP { cur[i - BPP] } else { 0 };
            let b = prev[i];
            let c = if i >= BPP { prev[i - BPP] } else { 0 };
            let pred = match kind {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                _ => {
                    let p = i32::from(a) + i32::from(b) - i32::from(c);
                    let pa = (p - i32::from(a)).abs();
                    let pb = (p - i32::from(b)).abs();
                    let pc = (p - i32::from(c)).abs();
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
            };
            out.push(x.wrapping_sub(pred));
        }
        out
    }

    #[test]
    fn filter_row_matches_reference_across_widths_and_patterns() {
        let mut state = 0x9e37_79b9u32;
        let mut next_byte = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        };

        for width in [1usize, 2, 4, 17, 33] {
            let n = width * BPP;
            let mut bufs = FilterBufs::new(n);
            let cases: Vec<(Vec<u8>, Vec<u8>)> = vec![
                (vec![0; n], vec![0; n]),
                (vec![0; n], vec![42; n]),
                (vec![99; n], vec![99; n]),
                (
                    (0..n).map(|_| next_byte()).collect(),
                    (0..n).map(|_| next_byte()).collect(),
                ),
                (
                    (0..n).map(|i| ((i / 3) * 19) as u8).collect(),
                    (0..n).map(|i| ((i / 3) * 19 + 5) as u8).collect(),
                ),
            ];
            for (cur, prev) in cases {
                let (kind, bytes) = filter_row(&cur, &prev, &mut bufs);
                let expected = reference_filter(kind, &cur, &prev);
                assert_eq!(bytes, expected.as_slice(), "width {width}, kind {kind}");
                let min_score = (0u8..5)
                    .map(|k| score(&reference_filter(k, &cur, &prev)))
                    .min()
                    .unwrap();
                assert_eq!(score(bytes), min_score, "width {width}, kind {kind}");
            }
        }
    }

    #[test]
    fn parallel_bands_filter_identically_and_round_trip() {
        // Mixed flat UI, smooth gradient, and sharp vertical stripes at an odd
        // height not divisible by any power-of-two band count.
        let (w, h) = (320u32, 301u32);
        let px: Vec<u32> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let rgb = if y < 100 {
                    0x20_24_28
                } else if y < 200 {
                    ((x * 255 / w) << 16) | ((y * 255 / h) << 8) | ((x ^ y) & 0xff)
                } else {
                    ((((x / 7) * 53) & 0xff) << 16) | (((y * 11) & 0xff) << 8) | 0xaa
                };
                0xff00_0000 | rgb
            })
            .collect();

        // Band-by-band filtering seeded from y0 - 1 matches a single full scan.
        let row_len = w as usize * BPP;
        let single_raw = filter_band(&px, w as usize, 0, h as usize, row_len);
        let mut banded_raw = Vec::new();
        for (y0, y1) in [(0, 61), (61, 140), (140, 250), (250, h as usize)] {
            banded_raw.extend_from_slice(&filter_band(&px, w as usize, y0, y1, row_len));
        }
        assert_eq!(banded_raw, single_raw);

        // Full encode_rgb path (above PARALLEL_THRESHOLD) and explicit band counts.
        let expected = rgb_of(&px);
        let png = encode_rgb(&px, w, h).expect("encode");
        assert_eq!(decode(&png), (w as usize, h as usize, expected.clone()));

        for bands in [1, 2, 3, 4, 8, 16] {
            let idat =
                encode_parallel(&px, w as usize, h as usize, row_len, bands).expect("parallel");
            let mut png = Vec::new();
            png.extend_from_slice(&SIGNATURE);
            let mut ihdr = Vec::with_capacity(13);
            ihdr.extend_from_slice(&w.to_be_bytes());
            ihdr.extend_from_slice(&h.to_be_bytes());
            ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
            write_chunk(&mut png, b"IHDR", &ihdr).unwrap();
            write_chunk(&mut png, b"IDAT", &idat).unwrap();
            write_chunk(&mut png, b"IEND", &[]).unwrap();
            assert_eq!(
                decode(&png),
                (w as usize, h as usize, expected.clone()),
                "{bands} bands"
            );
        }

        // Wide, shallow image stays single-band and round-trips cleanly.
        let (sw, sh) = (2000u32, 3u32);
        let strip: Vec<u32> = (0..sw * sh).map(|i| 0xff00_0000 | (i * 97)).collect();
        let strip_png = encode_rgb(&strip, sw, sh).expect("strip encode");
        assert_eq!(
            decode(&strip_png),
            (sw as usize, sh as usize, rgb_of(&strip))
        );
    }

    #[test]
    fn band_count_respects_size_and_height_floors() {
        assert_eq!(band_count(PARALLEL_THRESHOLD - 1, 1000), 1);
        assert_eq!(
            band_count(PARALLEL_THRESHOLD * 10, MIN_ROWS_PER_BAND - 1),
            1
        );
        assert_eq!(band_count(PARALLEL_THRESHOLD * 10, MIN_ROWS_PER_BAND), 1);
        let multi = band_count(PARALLEL_THRESHOLD * 10, MIN_ROWS_PER_BAND * 32);
        assert!((1..=MAX_BANDS).contains(&multi));
    }

    #[test]
    fn an_empty_image_or_short_buffer_is_an_error() {
        assert!(encode_rgb(&[], 0, 1).is_err());
        assert!(encode_rgb(&[0; 3], 2, 2).is_err());
    }
}
