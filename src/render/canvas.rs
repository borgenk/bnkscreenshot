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
            let Ok(s0) = usize::try_from(y * src_stride + r.x) else {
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
        let r = self.clip.intersect(&rect);
        for y in r.y..r.bottom() {
            if let Some(row) = self.span(y, r.x, r.right()) {
                for d in row {
                    *d = blend(*d, argb, a);
                }
            }
        }
    }

    /// Darken rect toward black by alpha out of 255.
    pub fn dim(&mut self, rect: Rect, alpha: u8) {
        self.blend_rect(rect, u32::from(alpha) << 24);
    }

    /// Blend argb at (x, y) with its alpha scaled by coverage out of 255.
    pub fn blend_pixel(&mut self, x: i32, y: i32, argb: u32, coverage: u8) {
        if !self.clip.contains(x, y) {
            return;
        }
        let a = ((argb >> 24) * u32::from(coverage) + 127) / 255;
        if a == 0 {
            return;
        }
        let Some(i) = self.index(x, y) else {
            return;
        };
        if let Some(d) = self.px.get_mut(i) {
            *d = if a == 255 {
                argb | 0xff00_0000
            } else {
                blend(*d, argb, a)
            };
        }
    }
}

/// src's RGB over the opaque dst at alpha a (0 to 255).
fn blend(dst: u32, src: u32, a: u32) -> u32 {
    let inv = 255 - a;
    let ch = |shift: u32| {
        let s = (src >> shift) & 0xff;
        let d = (dst >> shift) & 0xff;
        ((s * a + d * inv + 127) / 255) << shift
    };
    0xff00_0000 | ch(16) | ch(8) | ch(0)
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
        let mut px = buffer(1, 1, 0xff000000);
        let mut c = Canvas::new(&mut px, 1, 1, 1).expect("canvas");
        c.blend_pixel(0, 0, 0xffffffff, 128);
        assert_eq!(c.pixel(0, 0), Some(0xff808080));
        let mut px = buffer(1, 1, 0xff000000);
        let mut c = Canvas::new(&mut px, 1, 1, 1).expect("canvas");
        c.blend_pixel(0, 0, 0x80ffffff, 255);
        assert_eq!(c.pixel(0, 0), Some(0xff808080));
        c.blend_pixel(0, 0, 0xffff0000, 0);
        assert_eq!(c.pixel(0, 0), Some(0xff808080), "zero coverage");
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
    fn an_origin_shifts_every_coordinate() {
        let src: Vec<u32> = (0..100).collect();
        let mut px = buffer(3, 2, 0);
        let mut c = Canvas::with_origin(&mut px, 3, 2, 3, (5, 4)).expect("canvas");
        assert_eq!(c.clip(), Rect::new(5, 4, 3, 2));
        c.copy_from(&src, 10, Rect::new(0, 0, 100, 100));
        assert_eq!(c.pixel(5, 4), Some(45));
        assert_eq!(c.pixel(7, 5), Some(57));
        assert_eq!(c.pixel(0, 0), None);
        c.blend_pixel(6, 4, 0xffffffff, 255);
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
