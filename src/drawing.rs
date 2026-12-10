//! The geometry of drawings in an output's device pixels: stroke and outline
//! widths, the arrow's outline polygon, and how near a point is to a stroke.
//! The painter, the scene's damage bounds and the hit test all use these, so
//! a click lands where the stroke is drawn.
//!
//! Points are pixel indices; strokes run through pixel centers.

use crate::platform::geom::{Point, Rect};
use crate::render::shapes::{self, RectF};
use crate::style::Style;

/// Logical length of an arrow's head beyond 3 stroke widths.
const HEAD_LENGTH: f64 = 8.0;
/// Logical half-width of an arrow's head beyond 1.5 stroke widths.
const HEAD_HALF: f64 = 5.0;

/// Stroke width in device pixels.
pub fn stroke_width(style: &Style, s: f64) -> f32 {
    (style.size.stroke() * s) as f32
}

/// Outline width around a stroke in device pixels, when the style has one.
pub fn stroke_outline(style: &Style, s: f64) -> Option<f32> {
    style
        .outline
        .then(|| (Style::stroke_outline(style.size.stroke()) * s) as f32)
}

/// Outline width around text in device pixels, when the style has one.
pub fn text_outline(style: &Style, s: f64) -> Option<f32> {
    style
        .outline
        .then(|| (Style::text_outline(style.size.text_px()) * s) as f32)
}

pub fn center(p: Point) -> (f32, f32) {
    (p.x as f32 + 0.5, p.y as f32 + 0.5)
}

/// The arrow as one polygon: a shaft widening from the tail to the head's
/// base, then the head. On a short arrow the head and shaft scale down so the
/// head takes at most two thirds of the length.
pub fn arrow_polygon(from: Point, to: Point, width: f32, s: f64) -> [(f32, f32); 7] {
    let (fx, fy) = center(from);
    let (tx, ty) = center(to);
    let (dx, dy) = (tx - fx, ty - fy);
    let len = dx.hypot(dy).max(1e-3);
    let (ux, uy) = (dx / len, dy / len);
    let (nx, ny) = (-uy, ux);
    let mut head_len = 3.0 * width + (HEAD_LENGTH * s) as f32;
    let mut head_half = 1.5 * width + (HEAD_HALF * s) as f32;
    let mut tail_half = 0.3 * width;
    let mut shaft_half = 0.5 * width;
    let room = len / 1.5;
    if head_len > room {
        let k = room / head_len;
        head_len *= k;
        head_half *= k;
        tail_half *= k;
        shaft_half *= k;
    }
    let (bx, by) = (tx - ux * head_len, ty - uy * head_len);
    [
        (fx + nx * tail_half, fy + ny * tail_half),
        (bx + nx * shaft_half, by + ny * shaft_half),
        (bx + nx * head_half, by + ny * head_half),
        (tx, ty),
        (bx - nx * head_half, by - ny * head_half),
        (bx - nx * shaft_half, by - ny * shaft_half),
        (fx - nx * tail_half, fy - ny * tail_half),
    ]
}

/// The pixels an arrow touches, outline included.
pub fn arrow_bounds(from: Point, to: Point, style: &Style, s: f64) -> Rect {
    let poly = arrow_polygon(from, to, stroke_width(style, s), s);
    let grow = stroke_outline(style, s).unwrap_or(0.0) + 1.0;
    covering(&poly, grow)
}

/// The pixels a line touches, outline included.
pub fn line_bounds(from: Point, to: Point, style: &Style, s: f64) -> Rect {
    let grow = stroke_width(style, s) / 2.0 + stroke_outline(style, s).unwrap_or(0.0) + 1.0;
    covering(&[center(from), center(to)], grow)
}

/// The whole pixels around the points grown by grow on every side.
fn covering(points: &[(f32, f32)], grow: f32) -> Rect {
    shapes::points_bounds(points, grow)
        .map(RectF::covering)
        .unwrap_or_default()
}

/// How far (x, y) is outside the arrow's polygon; zero or less inside.
pub fn arrow_distance(from: Point, to: Point, style: &Style, s: f64, x: f32, y: f32) -> f32 {
    let poly = arrow_polygon(from, to, stroke_width(style, s), s);
    crate::render::shapes::polygon_distance(&poly, x, y)
}

/// How far (x, y) is outside the line's stroke; zero or less inside.
pub fn line_distance(from: Point, to: Point, style: &Style, s: f64, x: f32, y: f32) -> f32 {
    shapes::segment_distance(center(from), center(to), x, y) - stroke_width(style, s) / 2.0
}

#[cfg(test)]
mod tests {
    use crate::drawing::*;
    use crate::style::{Size, Style};

    #[test]
    fn an_arrow_widens_toward_its_head_and_ends_at_its_tip() {
        let style = Style::default();
        let w = stroke_width(&style, 1.0);
        let p = arrow_polygon(Point::new(0, 100), Point::new(200, 100), w, 1.0);
        assert_eq!(p[3], (200.5, 100.5), "the tip is the head point");
        let tail = (p[0].1 - p[6].1).abs();
        let shaft = (p[1].1 - p[5].1).abs();
        let head = (p[2].1 - p[4].1).abs();
        assert!(tail < shaft && shaft < head, "{tail} {shaft} {head}");
        assert!(
            (shaft - w).abs() < 1e-4,
            "the shaft is the stroke wide at the head"
        );
        assert!((head - (3.0 * w + 10.0)).abs() < 1e-4);
        // The head's base sits 3w + 8 before the tip.
        assert!((p[3].0 - p[2].0 - (3.0 * w + 8.0)).abs() < 1e-4);
    }

    #[test]
    fn a_short_arrow_scales_its_head_down() {
        let style = Style {
            size: Size::Huge,
            ..Style::default()
        };
        let w = stroke_width(&style, 1.0);
        let p = arrow_polygon(Point::new(0, 0), Point::new(30, 0), w, 1.0);
        let head_len = p[3].0 - p[2].0;
        assert!(
            (head_len - 20.0).abs() < 1e-3,
            "two thirds of 30: {head_len}"
        );
        assert!(p[2].0 > p[0].0, "the head starts after the tail");
    }

    #[test]
    fn bounds_cover_the_outline() {
        let style = Style::default();
        let r = line_bounds(Point::new(10, 10), Point::new(110, 10), &style, 1.0);
        let reach = 2.5 + 2.0;
        assert!(
            r.y as f32 <= 10.5 - reach && r.bottom() as f32 >= 10.5 + reach,
            "{r:?}"
        );
        let plain = Style {
            outline: false,
            ..style
        };
        let r2 = line_bounds(Point::new(10, 10), Point::new(110, 10), &plain, 1.0);
        assert!(r2.h < r.h);
    }

    #[test]
    fn distances_are_negative_inside_and_grow_outside() {
        let style = Style::default();
        let (a, b) = (Point::new(0, 50), Point::new(100, 50));
        assert!(line_distance(a, b, &style, 1.0, 50.5, 50.5) < 0.0);
        let d = line_distance(a, b, &style, 1.0, 50.5, 60.5);
        assert!((d - 7.5).abs() < 1e-4, "{d}");
        assert!(arrow_distance(a, b, &style, 1.0, 95.0, 50.5) < 0.0);
        assert!(arrow_distance(a, b, &style, 1.0, 50.5, 70.5) > 10.0);
    }
}
