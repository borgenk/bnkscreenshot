//! PNG encoder for 8-bit RGB (color type 2, no alpha). Each row is filtered
//! with whichever of the five filters (None, Sub, Up, Average, Paeth) gives
//! the smallest sum of absolute signed bytes, then the whole image is deflated
//! by zlib at level 6 into one IDAT chunk.

use crate::platform::error::{Error, Result};
use crate::platform::zlib;

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
const LEVEL: i32 = 6;

/// Encode width x height XRGB pixels, row after row.
pub fn encode_rgb(px: &[u32], width: u32, height: u32) -> Result<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(Error::msg(format!(
            "cannot encode a {width}x{height} image"
        )));
    }
    let need = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| Error::msg("image size overflows"))?;
    if px.len() < need {
        return Err(Error::msg("pixel buffer shorter than the image"));
    }
    let row_len = width as usize * 3;
    let mut raw = Vec::with_capacity((row_len + 1) * height as usize);
    let mut prev = vec![0u8; row_len];
    let mut cur = vec![0u8; row_len];
    let mut candidates: [Vec<u8>; 5] = std::array::from_fn(|_| vec![0u8; row_len]);
    for row in px.chunks_exact(width as usize).take(height as usize) {
        for (rgb, &p) in cur.as_chunks_mut::<3>().0.iter_mut().zip(row) {
            *rgb = [(p >> 16) as u8, (p >> 8) as u8, p as u8];
        }
        let best = filter_row(&cur, &prev, &mut candidates);
        raw.push(best as u8);
        if let Some(c) = candidates.get(best) {
            raw.extend_from_slice(c);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let data = zlib::compress(&raw, LEVEL)?;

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

/// Fill each candidate with the row under one filter and return the index of
/// the one with the smallest sum of absolute signed bytes (which is also the
/// filter type byte).
fn filter_row(cur: &[u8], prev: &[u8], candidates: &mut [Vec<u8>; 5]) -> usize {
    const BPP: usize = 3;
    let [none, sub, up, avg, paeth] = candidates;
    for i in 0..cur.len() {
        let x = cur.get(i).copied().unwrap_or(0);
        let a = if i >= BPP {
            cur.get(i - BPP).copied().unwrap_or(0)
        } else {
            0
        };
        let b = prev.get(i).copied().unwrap_or(0);
        let c = if i >= BPP {
            prev.get(i - BPP).copied().unwrap_or(0)
        } else {
            0
        };
        let set = |v: &mut Vec<u8>, byte: u8| {
            if let Some(slot) = v.get_mut(i) {
                *slot = byte;
            }
        };
        set(none, x);
        set(sub, x.wrapping_sub(a));
        set(up, x.wrapping_sub(b));
        set(
            avg,
            x.wrapping_sub(((u16::from(a) + u16::from(b)) / 2) as u8),
        );
        set(paeth, x.wrapping_sub(paeth_predictor(a, b, c)));
    }
    let score =
        |v: &Vec<u8>| -> u64 { v.iter().map(|&b| u64::from((b as i8).unsigned_abs())).sum() };
    let mut best = 0;
    let mut best_score = u64::MAX;
    for (i, v) in candidates.iter().enumerate() {
        let s = score(v);
        if s < best_score {
            best = i;
            best_score = s;
        }
    }
    best
}

fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let pa = (p - i16::from(a)).abs();
    let pb = (p - i16::from(b)).abs();
    let pc = (p - i16::from(c)).abs();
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
        let mut candidates: [Vec<u8>; 5] = std::array::from_fn(|_| vec![0u8; 12]);
        let zeros = [0u8; 12];
        // None: an all-zero row is already as small as it gets.
        assert_eq!(filter_row(&zeros, &[50; 12], &mut candidates), 0);
        // Sub: a horizontal ramp on top of a noisy previous row.
        let ramp: Vec<u8> = (0..12).map(|i| 100 + (i / 3) as u8 * 10).collect();
        let noise = [7, 200, 13, 90, 1, 250, 66, 3, 180, 40, 120, 9];
        assert_eq!(filter_row(&ramp, &noise, &mut candidates), 1);
        // Up: a row equal to the previous noisy row.
        assert_eq!(filter_row(&noise, &noise, &mut candidates), 2);
        // Average: each byte is the mean of its left and up neighbors.
        let prev = [100, 100, 100, 200, 200, 200, 100, 100, 100, 200, 200, 200];
        let mut cur = [0u8; 12];
        for i in 0..12 {
            let a = if i >= 3 { u16::from(cur[i - 3]) } else { 0 };
            cur[i] = ((a + u16::from(prev[i])) / 2) as u8;
        }
        assert_eq!(filter_row(&cur, &prev, &mut candidates), 3);
        // Paeth: a gray row whose pixels follow the Paeth predictor, which
        // picks the left, the up and the upper-left neighbor in turn.
        let gray = |v: [u8; 4]| -> Vec<u8> { v.iter().flat_map(|&g| [g, g, g]).collect() };
        let prev = gray([243, 141, 230, 72]);
        let cur = gray([13, 13, 141, 72]);
        assert_eq!(filter_row(&cur, &prev, &mut candidates), 4);
    }

    #[test]
    fn an_empty_image_or_short_buffer_is_an_error() {
        assert!(encode_rgb(&[], 0, 1).is_err());
        assert!(encode_rgb(&[0; 3], 2, 2).is_err());
    }
}
