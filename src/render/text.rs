//! Text on a canvas: measuring, wrapping, caret mapping and drawing, with an
//! optional outline around the glyphs.
//!
//! Placement is per scalar by advance, with no kerning and no shaping. The pen
//! position is a float; each glyph's bitmap lands on the whole pixel nearest
//! the pen. Rasterized glyphs are cached per face and character, so a repeat
//! draw allocates nothing. Annotation text is user input and can hold any
//! character, so each cache is emptied when it reaches GLYPH_CAP and refills
//! as text is drawn again.
//!
//! An outline is each glyph's coverage dilated by a disc of the outline's
//! width, drawn in the outline color under all of the text's glyphs.

use std::collections::HashMap;
use std::ops::Range;

use crate::platform::freetype::{FaceKey, Fonts, Glyph, Metrics};
use crate::platform::grapheme;
use crate::render::canvas::{Canvas, blend_over};

/// How many glyphs each cache holds before it is emptied: far more distinct
/// glyphs than one frame draws, so painting a frame never refills it.
const GLYPH_CAP: usize = 4096;

/// Fonts and the glyphs rasterized from them.
pub struct Text {
    fonts: Fonts,
    glyphs: HashMap<(FaceKey, char), Glyph>,
    /// Dilated glyphs, keyed by outline width in quarter pixels.
    outlines: HashMap<(FaceKey, char, u32), Glyph>,
}

impl Text {
    pub fn new(fonts: Fonts) -> Self {
        Self {
            fonts,
            glyphs: HashMap::new(),
            outlines: HashMap::new(),
        }
    }

    pub fn metrics(&self, key: FaceKey) -> Metrics {
        self.fonts.face(key).metrics()
    }

    /// How far c's ink reaches above the baseline, for centering by ink.
    pub fn ink_top(&mut self, key: FaceKey, c: char) -> i32 {
        self.glyph(key, c).top
    }

    /// The width of text in pixels.
    pub fn measure(&self, key: FaceKey, text: &str) -> f32 {
        let face = self.fonts.face(key);
        text.chars().map(|c| face.advance(c)).sum()
    }

    /// The pen offset of byte index within text.
    pub fn x_at(&self, key: FaceKey, text: &str, index: usize) -> f32 {
        self.measure(key, text.get(..index).unwrap_or(text))
    }

    /// The grapheme boundary nearest x, as a byte index into text.
    pub fn index_at(&self, key: FaceKey, text: &str, x: f32) -> usize {
        let face = self.fonts.face(key);
        let mut pen = 0.0;
        for (at, cluster) in grapheme::graphemes(text) {
            let w: f32 = cluster.chars().map(|c| face.advance(c)).sum();
            if x < pen + w / 2.0 {
                return at;
            }
            pen += w;
        }
        text.len()
    }

    /// Break text into lines no wider than width, into lines (cleared
    /// first). Lines break after spaces; a word wider than a line breaks at a
    /// grapheme boundary. Trailing spaces stay on their line. Empty text is one
    /// empty line.
    pub fn wrap(&self, key: FaceKey, text: &str, width: f32, lines: &mut Vec<Range<usize>>) {
        lines.clear();
        let face = self.fonts.face(key);
        let mut start = 0;
        let mut pen = 0.0;
        // The end of the last space run on this line: a break after it.
        let mut last_break: Option<(usize, f32)> = None;
        let mut iter = grapheme::graphemes(text).peekable();
        while let Some((at, cluster)) = iter.next() {
            let w: f32 = cluster.chars().map(|c| face.advance(c)).sum();
            let is_space = cluster.chars().all(|c| c == ' ');
            if !is_space && pen + w > width && at > start {
                match last_break {
                    Some((brk, brk_pen)) if brk > start => {
                        lines.push(start..brk);
                        start = brk;
                        pen -= brk_pen;
                    }
                    _ => {
                        lines.push(start..at);
                        start = at;
                        pen = 0.0;
                    }
                }
                last_break = None;
            }
            pen += w;
            if is_space && iter.peek().is_none_or(|(_, next)| !next.starts_with(' ')) {
                last_break = Some((at + cluster.len(), pen));
            }
        }
        if start < text.len() || lines.is_empty() {
            lines.push(start..text.len());
        }
    }

    /// Draw one line with its baseline at (x, baseline).
    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        key: FaceKey,
        (x, baseline): (f32, i32),
        text: &str,
        argb: u32,
    ) {
        let mut pen = x;
        for c in text.chars() {
            let glyph = self.glyph(key, c);
            blit(canvas, glyph, pen.round() as i32, baseline, argb);
            pen += glyph.advance;
        }
    }

    /// Draw a line cut to max_width with an ellipsis when it does not fit.
    pub fn draw_ellipsized(
        &mut self,
        canvas: &mut Canvas,
        key: FaceKey,
        (x, baseline): (f32, i32),
        text: &str,
        argb: u32,
        max_width: f32,
    ) {
        if self.measure(key, text) <= max_width {
            self.draw(canvas, key, (x, baseline), text, argb);
            return;
        }
        let ellipsis = self.measure(key, "\u{2026}");
        let room = (max_width - ellipsis).max(0.0);
        let end = self.fit(key, text, room);
        let head = text.get(..end).unwrap_or("").trim_end();
        self.draw(canvas, key, (x, baseline), head, argb);
        let w = self.measure(key, head);
        self.draw(canvas, key, (x + w, baseline), "\u{2026}", argb);
    }

    /// The longest grapheme prefix of text no wider than width, as a byte
    /// length.
    pub fn fit(&self, key: FaceKey, text: &str, width: f32) -> usize {
        let face = self.fonts.face(key);
        let mut pen = 0.0;
        for (at, cluster) in grapheme::graphemes(text) {
            pen += cluster.chars().map(|c| face.advance(c)).sum::<f32>();
            if pen > width {
                return at;
            }
        }
        text.len()
    }

    /// Draw a line with an outline of the given width around its glyphs.
    pub fn draw_outlined(
        &mut self,
        canvas: &mut Canvas,
        key: FaceKey,
        (x, baseline): (f32, i32),
        text: &str,
        argb: u32,
        outline: Option<(u32, f32)>,
    ) {
        if let Some((outline_argb, width)) = outline {
            let quarters = (width * 4.0).round().max(1.0) as u32;
            let mut pen = x;
            for c in text.chars() {
                let advance = self.glyph(key, c).advance;
                let dilated = self.outline_glyph(key, c, quarters);
                blit(canvas, dilated, pen.round() as i32, baseline, outline_argb);
                pen += advance;
            }
        }
        self.draw(canvas, key, (x, baseline), text, argb);
    }

    fn glyph(&mut self, key: FaceKey, c: char) -> &Glyph {
        if self.glyphs.len() >= GLYPH_CAP && !self.glyphs.contains_key(&(key, c)) {
            self.glyphs.clear();
        }
        let fonts = &self.fonts;
        self.glyphs
            .entry((key, c))
            .or_insert_with(|| fonts.face(key).rasterize(c))
    }

    fn outline_glyph(&mut self, key: FaceKey, c: char, quarters: u32) -> &Glyph {
        let k = (key, c, quarters);
        if !self.outlines.contains_key(&k) {
            let dilated = dilate(self.glyph(key, c), quarters as f32 / 4.0);
            if self.outlines.len() >= GLYPH_CAP {
                self.outlines.clear();
            }
            self.outlines.insert(k, dilated);
        }
        self.outlines.entry(k).or_insert_with(empty_glyph)
    }
}

fn empty_glyph() -> Glyph {
    Glyph {
        left: 0,
        top: 0,
        width: 0,
        rows: 0,
        advance: 0.0,
        coverage: Vec::new(),
    }
}

/// glyph's ink grown by r pixels. A pixel of coverage c is read as ink whose
/// edge lies 0.5 - c from its center, so the grown coverage at distance d
/// from it is clamp(r + c - d): solid near the glyph even around a thin,
/// partly covered stem, with an antialiased outer edge.
fn dilate(glyph: &Glyph, r: f32) -> Glyph {
    let pad = r.ceil() as i32 + 1;
    let (w, h) = (glyph.width as i32, glyph.rows as i32);
    if w == 0 || h == 0 {
        return Glyph {
            advance: glyph.advance,
            ..empty_glyph()
        };
    }
    let (ow, oh) = (w + 2 * pad, h + 2 * pad);
    let side = 2 * pad + 1;
    let mut distance = Vec::with_capacity((side * side) as usize);
    for dy in -pad..=pad {
        for dx in -pad..=pad {
            distance.push(((dx * dx + dy * dy) as f32).sqrt());
        }
    }
    let mut coverage = vec![0u8; (ow * oh) as usize];
    for (i, &c) in glyph.coverage.iter().enumerate() {
        if c == 0 {
            continue;
        }
        let c = f32::from(c) / 255.0;
        let (gx, gy) = ((i as i32) % w, (i as i32) / w);
        for dy in -pad..=pad {
            let oy = gy + pad + dy;
            for dx in -pad..=pad {
                let ox = gx + pad + dx;
                let d = distance
                    .get(((dy + pad) * side + dx + pad) as usize)
                    .copied()
                    .unwrap_or(f32::INFINITY);
                let v = ((r + c - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                if let Some(slot) = coverage.get_mut((oy * ow + ox) as usize) {
                    *slot = (*slot).max(v);
                }
            }
        }
    }
    Glyph {
        left: glyph.left - pad,
        top: glyph.top + pad,
        width: ow as usize,
        rows: oh as usize,
        advance: glyph.advance,
        coverage,
    }
}

/// Blend a glyph's coverage in argb with its pen at (x, baseline).
fn blit(canvas: &mut Canvas, glyph: &Glyph, x: i32, baseline: i32, argb: u32) {
    if glyph.width == 0 || glyph.rows == 0 {
        return;
    }
    let left = x + glyph.left;
    let top = baseline - glyph.top;
    let w = glyph.width as i32;
    for (row, line) in glyph.coverage.chunks_exact(glyph.width).enumerate() {
        let y = top + row as i32;
        let Some((rx, dst)) = canvas.row_mut(y, left, left + w) else {
            continue;
        };
        let skip = (rx - left) as usize;
        let Some(covs) = line.get(skip..skip + dst.len()) else {
            continue;
        };
        for (px, &cov) in dst.iter_mut().zip(covs) {
            if cov != 0 {
                *px = blend_over(*px, argb, cov);
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::path::PathBuf;

    use crate::platform::fontconfig::{FontFile, Weight};
    use crate::platform::freetype::{FaceKey, FontFiles, Fonts};
    use crate::render::canvas::Canvas;
    use crate::render::text::*;

    pub const KEY: FaceKey = FaceKey {
        size: 13,
        weight: Weight::Regular,
    };

    pub fn fixture_text(keys: &[FaceKey]) -> Text {
        let file = FontFile {
            path: PathBuf::from(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/test-font.ttf"
            )),
            index: 0,
        };
        Text::new(Fonts::open(&FontFiles::single(file), keys).expect("the fixture font opens"))
    }

    #[test]
    fn measure_grows_with_every_character() {
        let t = fixture_text(&[KEY]);
        let s = "Tighten the spacing, please";
        let mut last = 0.0;
        for (i, _) in s.char_indices().skip(1) {
            let w = t.measure(KEY, &s[..i]);
            assert!(w > last, "{i}: {w} <= {last}");
            last = w;
        }
    }

    #[test]
    fn wrap_covers_the_text_once_without_empty_lines() {
        let t = fixture_text(&[KEY]);
        let mut lines = Vec::new();
        let texts = [
            "a few words that need several lines to fit in the field",
            "averyveryverylongwordthatcannotfitononelineatallnomatterwhat",
            "two  spaces   between    words and a long tail",
            "x",
        ];
        for text in texts {
            for width in [40.0, 80.0, 150.0, 1000.0] {
                t.wrap(KEY, text, width, &mut lines);
                let mut at = 0;
                for line in &lines {
                    assert_eq!(line.start, at, "{text:?} at {width}: {lines:?}");
                    assert!(line.end > line.start, "an empty line: {lines:?}");
                    let visible = text[line.clone()].trim_end();
                    if visible.chars().count() > 1 {
                        assert!(
                            t.measure(KEY, visible) <= width + 0.01,
                            "{visible:?} is wider than {width}"
                        );
                    }
                    at = line.end;
                }
                assert_eq!(at, text.len());
            }
        }
        t.wrap(KEY, "", 100.0, &mut lines);
        assert_eq!((lines.len(), lines.first()), (1, Some(&(0..0))));
    }

    #[test]
    fn wrap_breaks_after_spaces() {
        let t = fixture_text(&[KEY]);
        let mut lines = Vec::new();
        let text = "alpha beta gamma";
        let width = t.measure(KEY, "alpha beta ") + 1.0;
        t.wrap(KEY, text, width, &mut lines);
        assert_eq!(lines, [0..11, 11..16]);
    }

    #[test]
    fn index_at_inverts_x_at_on_grapheme_boundaries() {
        let t = fixture_text(&[KEY]);
        let text = "cafe\u{301} au lait";
        for (i, _) in grapheme::graphemes(text) {
            let x = t.x_at(KEY, text, i);
            assert_eq!(t.index_at(KEY, text, x), i, "boundary {i}");
        }
        assert_eq!(t.index_at(KEY, text, 1e6), text.len());
        assert_eq!(t.index_at(KEY, text, -5.0), 0);
    }

    #[test]
    fn fit_stops_before_the_first_cluster_that_overflows() {
        let t = fixture_text(&[KEY]);
        let text = "abcdef";
        let w = t.measure(KEY, "abc");
        assert_eq!(t.fit(KEY, text, w), 3);
        assert_eq!(t.fit(KEY, text, w - 0.5), 2);
        assert_eq!(t.fit(KEY, text, 1e6), 6);
    }

    #[test]
    fn an_outline_surrounds_the_glyph_and_the_glyph_stays_on_top() {
        let mut t = fixture_text(&[KEY]);
        let mut px = vec![0xff000000u32; 40 * 30];
        let mut c = Canvas::new(&mut px, 40, 30, 40).expect("canvas");
        t.draw_outlined(
            &mut c,
            KEY,
            (10.0, 20),
            "I",
            0xffff0000,
            Some((0xffffffff, 2.0)),
        );
        let red = px.iter().filter(|&&p| p == 0xffff0000).count();
        let white = px.iter().filter(|&&p| p == 0xffffffff).count();
        assert!(red > 5, "the glyph is drawn: {red}");
        assert!(white > red, "the outline is wider than the stem: {white}");
        let mut plain = vec![0xff000000u32; 40 * 30];
        let mut c = Canvas::new(&mut plain, 40, 30, 40).expect("canvas");
        t.draw_outlined(&mut c, KEY, (10.0, 20), "I", 0xffff0000, None);
        assert!(
            plain.iter().all(|&p| p & 0xffff == 0),
            "without an outline only red is drawn"
        );
    }

    #[test]
    fn a_repeat_draw_is_identical() {
        let mut t = fixture_text(&[KEY]);
        let mut a = vec![0xff000000u32; 80 * 20];
        let mut b = a.clone();
        for px in [&mut a, &mut b] {
            let mut c = Canvas::new(px, 80, 20, 80).expect("canvas");
            t.draw(&mut c, KEY, (2.0, 15), "Hello", 0xffffffff);
        }
        assert_eq!(a, b);
        assert!(a.iter().any(|&p| p != 0xff000000));
    }

    #[test]
    fn the_glyph_caches_stop_at_their_cap_and_still_draw_the_same() {
        let mut t = fixture_text(&[KEY]);
        let before = t.glyph(KEY, 'A').clone();
        let outlined = t.outline_glyph(KEY, 'A', 4).clone();
        for c in ('\u{100}'..).take(GLYPH_CAP + 100) {
            t.glyph(KEY, c);
            t.outline_glyph(KEY, c, 4);
            assert!(t.glyphs.len() <= GLYPH_CAP, "{} glyphs", t.glyphs.len());
            assert!(
                t.outlines.len() <= GLYPH_CAP,
                "{} outlines",
                t.outlines.len()
            );
        }
        assert_eq!(t.glyph(KEY, 'A'), &before);
        assert_eq!(t.outline_glyph(KEY, 'A', 4), &outlined);
    }
}
