//! A clipped view of an XRGB8888 pixel buffer.
//!
//! Coordinates are relative to an origin, so a buffer holding a crop of a
//! larger image can be painted in the larger image's coordinates.
//!
//! Colors in the API are 0xAARRGGBB with straight alpha. The destination is
//! opaque: its top byte is ignored on read and written as 0xff. Blending is
//! integer math per channel, (s * a + d * (255 - a) + 127) / 255, on sRGB
//! values with no gamma step. Every write is clipped to the canvas bounds and
//! its clip rectangle, so callers never index outside the buffer.

use crate::platform::geom::Rect;

pub struct Canvas<'a> {
    px: &'a mut [u32],
    width: i32,
    height: i32,
    /// Row pitch in pixels.
    stride: i32,
    /// The coordinates of the buffer's first pixel.
    origin: (i32, i32),
    /// In canvas coordinates, inside the buffer.
    clip: Rect,
}

impl<'a> Canvas<'a> {
    /// A canvas over px, or None when the buffer is smaller than stride times
    /// height or the sizes are negative.
    pub fn new(px: &'a mut [u32], width: i32, height: i32, stride: i32) -> Option<Self> {
        Self::with_origin(px, width, height, stride, (0, 0))
    }

    /// A canvas whose first pixel has coordinates origin.
    pub fn with_origin(
        px: &'a mut [u32],
        width: i32,
        height: i32,
        stride: i32,
        origin: (i32, i32),
    ) -> Option<Self> {
        if width < 0 || height < 0 || stride < width {
            return None;
        }
        let needed = usize::try_from(stride)
            .ok()?
            .checked_mul(usize::try_from(height).ok()?)?;
        if px.len() < needed {
            return None;
        }
        Some(Self {
            px,
            width,
            height,
            stride,
            origin,
            clip: Rect::new(origin.0, origin.1, width, height),
        })
    }

    pub fn clip(&self) -> Rect {
        self.clip
    }

    /// A reborrow of this canvas clipped further to rect.
    pub fn with_clip(&mut self, rect: Rect) -> Canvas<'_> {
        let clip = self.clip.intersect(&rect);
        Canvas {
            px: self.px,
            width: self.width,
            height: self.height,
            stride: self.stride,
            origin: self.origin,
            clip,
        }
    }

    /// The pixel at (x, y), ignoring the clip, or None outside the buffer.
    #[cfg(test)]
    pub fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        let i = self.index(x, y)?;
        self.px.get(i).copied()
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = (x - self.origin.0, y - self.origin.1);
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return None;
        }
        usize::try_from(y * self.stride + x).ok()
    }

    /// The row slice for the clipped span [x0, x1) of row y.
    fn span(&mut self, y: i32, x0: i32, x1: i32) -> Option<&mut [u32]> {
        let start = self.index(x0, y)?;
        let len = usize::try_from(x1 - x0).ok()?;
        self.px.get_mut(start..start.checked_add(len)?)
    }

    /// Copy rect from src, a full image whose first pixel is at (0, 0), with
    /// its own stride, to the same coordinates here.
    pub fn copy_from(&mut self, src: &[u32], src_stride: i32, rect: Rect) {
        let r = self.clip.intersect(&rect);
        if r.is_empty() {
            return;
        }
        for y in r.y..r.bottom() {
            let Some(s0) = y
                .checked_mul(src_stride)
                .and_then(|v| v.checked_add(r.x))
                .and_then(|v| usize::try_from(v).ok())
            else {
                continue;
            };
            let Some(from) = s0
                .checked_add(r.w as usize)
                .and_then(|end| src.get(s0..end))
            else {
                continue;
            };
            if let Some(to) = self.span(y, r.x, r.right()) {
                to.copy_from_slice(from);
            }
        }
    }

    /// Copy rect from src, darkening each pixel toward black by alpha out of
    /// 255 in one pass.
    pub fn copy_dimmed_from(&mut self, src: &[u32], src_stride: i32, rect: Rect, alpha: u8) {
        if alpha == 0 {
            self.copy_from(src, src_stride, rect);
            return;
        }
        let r = self.clip.intersect(&rect);
        if r.is_empty() {
            return;
        }
        let inv = 255 - u32::from(alpha);
        for y in r.y..r.bottom() {
            let Some(s0) = y
                .checked_mul(src_stride)
                .and_then(|v| v.checked_add(r.x))
                .and_then(|v| usize::try_from(v).ok())
            else {
                continue;
            };
            let Some(from) = s0
                .checked_add(r.w as usize)
                .and_then(|end| src.get(s0..end))
            else {
                continue;
            };
            if let Some(to) = self.span(y, r.x, r.right()) {
                if alpha == 255 {
                    to.fill(0xff00_0000);
                } else {
                    for (dst, &px) in to.iter_mut().zip(from) {
                        *dst = blend_pre(px, 0x0080_0080, 0x80, inv);
                    }
                }
            }
        }
    }

    /// The clipped portion of row y within [x0, x1), as its starting x
    /// coordinate and mutable pixel slice, or None when empty or outside the
    /// clip.
    pub fn row_mut(&mut self, y: i32, x0: i32, x1: i32) -> Option<(i32, &mut [u32])> {
        if y < self.clip.y || y >= self.clip.bottom() {
            return None;
        }
        let l = x0.max(self.clip.x);
        let r = x1.min(self.clip.right());
        if l >= r {
            return None;
        }
        self.span(y, l, r).map(|row| (l, row))
    }

    /// Blend argb across [x0, x1) on row y at a uniform coverage out of 255.
    pub fn fill_span(&mut self, y: i32, x0: i32, x1: i32, argb: u32, coverage: u8) {
        let a = effective_alpha(argb, coverage);
        if a == 0 {
            return;
        }
        let Some((_, row)) = self.row_mut(y, x0, x1) else {
            return;
        };
        if a == 255 {
            row.fill(argb | 0xff00_0000);
            return;
        }
        let inv = 255 - a;
        let src_rb = (argb & 0x00ff_00ff) * a + 0x0080_0080;
        let src_g = ((argb >> 8) & 0xff) * a + 0x80;
        for d in row {
            *d = blend_pre(*d, src_rb, src_g, inv);
        }
    }

    /// Replace rect with the opaque color's RGB.
    pub fn fill(&mut self, rect: Rect, color: u32) {
        let r = self.clip.intersect(&rect);
        let v = color | 0xff00_0000;
        for y in r.y..r.bottom() {
            if let Some(row) = self.span(y, r.x, r.right()) {
                row.fill(v);
            }
        }
    }

    /// Blend argb over rect.
    pub fn blend_rect(&mut self, rect: Rect, argb: u32) {
        let a = argb >> 24;
        if a == 0 {
            return;
        }
        if a == 255 {
            self.fill(rect, argb);
            return;
        }
        let inv = 255 - a;
        let src_rb = (argb & 0x00ff_00ff) * a + 0x0080_0080;
        let src_g = ((argb >> 8) & 0xff) * a + 0x80;
        let r = self.clip.intersect(&rect);
        for y in r.y..r.bottom() {
            if let Some(row) = self.span(y, r.x, r.right()) {
                for d in row {
                    *d = blend_pre(*d, src_rb, src_g, inv);
                }
            }
        }
    }

    /// Darken rect toward black by alpha out of 255.
    pub fn dim(&mut self, rect: Rect, alpha: u8) {
        self.blend_rect(rect, u32::from(alpha) << 24);
    }
}

/// Exact rounded division by 255 for x in 0..=65025, matching (x + 127) / 255.
#[inline]
fn div255(x: u32) -> u32 {
    let t = x + 128;
    (t + (t >> 8)) >> 8
}

/// Alpha of argb scaled by coverage out of 255.
#[inline]
fn effective_alpha(argb: u32, coverage: u8) -> u32 {
    if coverage == 0 {
        return 0;
    }
    let src_a = argb >> 24;
    if src_a == 255 {
        u32::from(coverage)
    } else {
        div255(src_a * u32::from(coverage))
    }
}

/// Blend argb over the opaque dst with its alpha scaled by coverage out of
/// 255.
#[inline]
pub fn blend_over(dst: u32, argb: u32, coverage: u8) -> u32 {
    let a = effective_alpha(argb, coverage);
    if a == 0 {
        dst
    } else if a == 255 {
        argb | 0xff00_0000
    } else {
        blend(dst, argb, a)
    }
}

/// src's RGB over the opaque dst at alpha a (0 to 255).
///
/// Packing R and B in one word leaves 8 bits of headroom above each channel
/// (max 255 * 255 + 128 + 254 = 65407 <= 0xffff), so the two lanes never carry
/// into each other.
#[inline]
fn blend(dst: u32, src: u32, a: u32) -> u32 {
    let inv = 255 - a;
    let src_rb = (src & 0x00ff_00ff) * a + 0x0080_0080;
    let src_g = ((src >> 8) & 0xff) * a + 0x80;
    blend_pre(dst, src_rb, src_g, inv)
}

/// Blend with the source terms precomputed for a uniform color and alpha.
#[inline]
fn blend_pre(dst: u32, src_rb: u32, src_g: u32, inv: u32) -> u32 {
    let rb = src_rb + (dst & 0x00ff_00ff) * inv;
    let rb = ((rb + ((rb >> 8) & 0x00ff_00ff)) >> 8) & 0x00ff_00ff;
    let g = src_g + ((dst >> 8) & 0xff) * inv;
    let g = (g + (g >> 8)) & 0x0000_ff00;
    0xff00_0000 | rb | g
}

#[cfg(test)]
mod tests {
    use crate::platform::geom::Rect;
    use crate::render::canvas::*;

    fn buffer(w: i32, h: i32, v: u32) -> Vec<u32> {
        vec![v; (w * h) as usize]
    }

    #[test]
    fn a_short_buffer_is_refused() {
        let mut px = buffer(4, 3, 0);
        assert!(Canvas::new(&mut px, 4, 4, 4).is_none());
        assert!(
            Canvas::new(&mut px, 4, 3, 3).is_none(),
            "stride below width"
        );
        assert!(Canvas::new(&mut px, 4, 3, 4).is_some());
    }

    #[test]
    fn fills_are_clipped_at_every_edge() {
        let mut px = buffer(10, 10, 0xff000000);
        let mut c = Canvas::new(&mut px, 10, 10, 10).expect("canvas");
        c.fill(Rect::new(-5, -5, 30, 30), 0x00ff0000);
        assert_eq!(c.pixel(0, 0), Some(0xffff0000));
        assert_eq!(c.pixel(9, 9), Some(0xffff0000));
        let mut clipped = c.with_clip(Rect::new(2, 3, 4, 5));
        clipped.fill(Rect::new(0, 0, 10, 10), 0x0000ff00);
        assert_eq!(c.pixel(2, 3), Some(0xff00ff00));
        assert_eq!(c.pixel(5, 7), Some(0xff00ff00));
        assert_eq!(c.pixel(1, 3), Some(0xffff0000), "left of the clip");
        assert_eq!(c.pixel(6, 3), Some(0xffff0000), "right of the clip");
        assert_eq!(c.pixel(2, 2), Some(0xffff0000), "above the clip");
        assert_eq!(c.pixel(2, 8), Some(0xffff0000), "below the clip");
    }

    #[test]
    fn a_wider_stride_leaves_the_padding_alone() {
        let mut px = buffer(6, 2, 7);
        let mut c = Canvas::new(&mut px, 4, 2, 6).expect("canvas");
        c.fill(Rect::new(0, 0, 4, 2), 0);
        assert_eq!(&px[4..6], &[7, 7]);
        assert_eq!(px[6], 0xff000000);
    }

    #[test]
    fn opaque_blends_replace_and_zero_alpha_does_nothing() {
        let mut px = buffer(2, 1, 0xff102030);
        let mut c = Canvas::new(&mut px, 2, 1, 2).expect("canvas");
        c.blend_rect(Rect::new(0, 0, 1, 1), 0xffaabbcc);
        c.blend_rect(Rect::new(1, 0, 1, 1), 0x00aabbcc);
        assert_eq!(c.pixel(0, 0), Some(0xffaabbcc));
        assert_eq!(c.pixel(1, 0), Some(0xff102030));
    }

    #[test]
    fn half_coverage_lands_halfway() {
        assert_eq!(blend_over(0xff000000, 0xffffffff, 128), 0xff808080);
        assert_eq!(blend_over(0xff000000, 0x80ffffff, 255), 0xff808080);
        assert_eq!(blend_over(0xff808080, 0xffff0000, 0), 0xff808080);
    }

    #[test]
    fn dim_multiplies_toward_black() {
        let mut px = buffer(1, 1, 0xffc8c8c8);
        let mut c = Canvas::new(&mut px, 1, 1, 1).expect("canvas");
        c.dim(Rect::new(0, 0, 1, 1), 64);
        // 200 * 191 / 255 = 149.8
        assert_eq!(c.pixel(0, 0), Some(0xff969696));
    }

    #[test]
    fn packed_blending_matches_exact_per_channel_division() {
        for x in 0..=255u32 * 255 {
            assert_eq!(div255(x), (x + 127) / 255, "div255({x})");
        }
        let samples = [0u32, 1, 2, 127, 128, 253, 254, 255];
        for a in 0..=255u32 {
            let inv = 255 - a;
            for &sr in &samples {
                for &sb in &samples {
                    for &dr in &samples {
                        for &db in &samples {
                            let src = (sr << 16) | (sb << 8) | sb;
                            let dst = 0xff00_0000 | (dr << 16) | (db << 8) | db;
                            let want = 0xff00_0000
                                | (((sr * a + dr * inv + 127) / 255) << 16)
                                | (((sb * a + db * inv + 127) / 255) << 8)
                                | ((sb * a + db * inv + 127) / 255);
                            assert_eq!(
                                blend(dst, src, a),
                                want,
                                "a={a} src={src:08x} dst={dst:08x}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn copy_dimmed_from_matches_copy_then_dim() {
        let src: Vec<u32> = (0..120u32)
            .map(|i| {
                0xff00_0000
                    | (((i * 7) & 0xff) << 16)
                    | (((i * 13) & 0xff) << 8)
                    | ((i * 29) & 0xff)
            })
            .collect();
        for alpha in [0u8, 64, 115, 255] {
            let mut two_pass = buffer(10, 8, 0xff112233);
            let mut one_pass = two_pass.clone();
            let clip = Rect::new(2, 1, 6, 5);
            let target = Rect::new(1, 0, 8, 7);
            {
                let mut c = Canvas::new(&mut two_pass, 10, 8, 10).expect("canvas");
                let mut c = c.with_clip(clip);
                c.copy_from(&src, 12, target);
                c.dim(target, alpha);
            }
            {
                let mut c = Canvas::new(&mut one_pass, 10, 8, 10).expect("canvas");
                let mut c = c.with_clip(clip);
                c.copy_dimmed_from(&src, 12, target, alpha);
            }
            assert_eq!(one_pass, two_pass, "alpha {alpha}");
        }
        // Rows past a short source are skipped at every alpha, including 255.
        let mut px = buffer(4, 4, 0xff112233);
        let mut c = Canvas::new(&mut px, 4, 4, 4).expect("canvas");
        c.copy_dimmed_from(&src[..8], 5, Rect::new(0, 0, 3, 4), 255);
        assert_eq!(c.pixel(0, 0), Some(0xff000000));
        assert_eq!(c.pixel(0, 2), Some(0xff112233), "row 2 is past the source");
    }

    #[test]
    fn row_mut_and_fill_span_respect_clip_and_origin() {
        let mut px = buffer(6, 4, 0xff102030);
        let mut c = Canvas::with_origin(&mut px, 6, 4, 6, (10, 20)).expect("canvas");
        let mut clipped = c.with_clip(Rect::new(12, 21, 3, 2));
        assert!(clipped.row_mut(20, 10, 16).is_none(), "above clip");
        assert!(clipped.row_mut(23, 10, 16).is_none(), "below clip");
        assert!(clipped.row_mut(21, 15, 20).is_none(), "right of clip");
        assert!(clipped.row_mut(21, 14, 12).is_none(), "inverted range");
        let (start, row) = clipped.row_mut(21, 10, 20).expect("row");
        assert_eq!((start, row.len()), (12, 3));
        row.fill(0xffaabbcc);
        clipped.fill_span(22, 10, 20, 0x80ffffff, 255);
        assert_eq!(c.pixel(11, 21), Some(0xff102030));
        assert_eq!(c.pixel(12, 21), Some(0xffaabbcc));
        assert_eq!(c.pixel(14, 21), Some(0xffaabbcc));
        assert_eq!(c.pixel(15, 21), Some(0xff102030));
        assert_eq!(
            c.pixel(12, 22),
            Some(blend_over(0xff102030, 0x80ffffff, 255))
        );
        assert_eq!(c.pixel(11, 22), Some(0xff102030));
    }

    #[test]
    fn an_origin_shifts_every_coordinate() {
        let src: Vec<u32> = (0..100).collect();
        let mut px = buffer(3, 2, 0);
        let mut c = Canvas::with_origin(&mut px, 3, 2, 3, (5, 4)).expect("canvas");
        assert_eq!(c.clip(), Rect::new(5, 4, 3, 2));
        c.copy_from(&src, 10, Rect::new(0, 0, 100, 100));
        assert_eq!(c.pixel(5, 4), Some(45));
        assert_eq!(c.pixel(7, 5), Some(57));
        assert_eq!(c.pixel(0, 0), None);
        c.fill_span(4, 6, 7, 0xffffffff, 255);
        assert_eq!(px, [45, 0xffffffff, 47, 55, 56, 57]);
    }

    #[test]
    fn copy_from_takes_the_same_rect_from_a_strided_source() {
        let src: Vec<u32> = (0..20).collect();
        let mut px = buffer(4, 4, 0);
        let mut c = Canvas::new(&mut px, 4, 4, 4).expect("canvas");
        c.copy_from(&src, 5, Rect::new(1, 1, 2, 2));
        assert_eq!(c.pixel(1, 1), Some(6));
        assert_eq!(c.pixel(2, 2), Some(12));
        assert_eq!(c.pixel(0, 0), Some(0));
        // Rows a short source does not hold are skipped, not indexed past.
        c.copy_from(&src[..8], 5, Rect::new(0, 0, 3, 4));
        assert_eq!(c.pixel(2, 0), Some(2));
        assert_eq!(c.pixel(0, 1), Some(5));
        assert_eq!(c.pixel(0, 2), Some(0), "row 2 is past the source");
    }
}
