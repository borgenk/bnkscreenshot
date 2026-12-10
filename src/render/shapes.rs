//! Antialiased shapes from signed distance functions.
//!
//! Each shape is a function giving the signed distance from a point to its
//! edge, negative inside. A pixel's coverage is clamp(0.5 - d, 0, 1), measured
//! at the pixel center, over the shape's bounding box intersected with the
//! clip. An outline is the same shape grown by the outline width: its
//! coverage and the fill's are composited together per pixel, outline under
//! fill, so the two never leave a seam or a double-blended edge.
//!
//! Points are device pixels as f32; pixel (x, y) spans [x, x + 1).

use crate::platform::geom::Rect;
use crate::render::canvas::Canvas;

/// A border around a filled shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outline {
    pub argb: u32,
    pub width: f32,
}

/// A rectangle with f32 edges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// The smallest whole-pixel rect that covers this one.
    pub fn covering(self) -> Rect {
        let l = self.x.floor() as i32;
        let t = self.y.floor() as i32;
        let r = (self.x + self.w).ceil() as i32;
        let b = (self.y + self.h).ceil() as i32;
        Rect::new(l, t, r - l, b - t)
    }
}

impl From<Rect> for RectF {
    fn from(r: Rect) -> Self {
        RectF::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
    }
}

pub fn fill_circle(c: &mut Canvas, cx: f32, cy: f32, r: f32, argb: u32) {
    let bounds = RectF::new(cx - r, cy - r, 2.0 * r, 2.0 * r);
    paint(c, bounds, |x, y| (x - cx).hypot(y - cy) - r, argb, None);
}

/// A ring of the given width centered on radius r.
pub fn stroke_circle(c: &mut Canvas, cx: f32, cy: f32, r: f32, width: f32, argb: u32) {
    let outer = r + width / 2.0;
    let bounds = RectF::new(cx - outer, cy - outer, 2.0 * outer, 2.0 * outer);
    let half = width / 2.0;
    paint(
        c,
        bounds,
        |x, y| ((x - cx).hypot(y - cy) - r).abs() - half,
        argb,
        None,
    );
}

pub fn fill_round_rect(c: &mut Canvas, rect: RectF, radius: f32, argb: u32) {
    paint(
        c,
        rect,
        |x, y| round_rect_distance(rect, radius, x, y),
        argb,
        None,
    );
}

/// A border of the given width inside the rectangle's edge.
pub fn stroke_round_rect(c: &mut Canvas, rect: RectF, radius: f32, width: f32, argb: u32) {
    let half = width / 2.0;
    paint(
        c,
        rect,
        |x, y| (round_rect_distance(rect, radius, x, y) + half).abs() - half,
        argb,
        None,
    );
}

/// Connected segments of the given width with round joins and caps,
/// optionally outlined. Where segments overlap a pixel takes the larger
/// coverage, so a joint is never blended twice.
pub fn stroke_polyline(
    c: &mut Canvas,
    points: &[(f32, f32)],
    width: f32,
    argb: u32,
    outline: Option<Outline>,
) {
    let half = width / 2.0;
    let Some(bounds) = points_bounds(points, half) else {
        return;
    };
    paint(
        c,
        bounds,
        |x, y| {
            let mut d = f32::INFINITY;
            for pair in points.windows(2) {
                if let [a, b] = pair {
                    d = d.min(segment_distance(*a, *b, x, y));
                }
            }
            d - half
        },
        argb,
        outline,
    );
}

/// A filled simple polygon (convex or not), optionally outlined.
pub fn polygon(c: &mut Canvas, points: &[(f32, f32)], argb: u32, outline: Option<Outline>) {
    let grow = outline.map_or(0.0, |o| o.width);
    let Some(bounds) = points_bounds(points, grow) else {
        return;
    };
    paint(
        c,
        bounds,
        |x, y| polygon_distance(points, x, y),
        argb,
        outline,
    );
}

/// A dashed border of the given width inside rect, walked clockwise from the
/// top-left corner: dash pixels on, gap pixels off, continuing around the
/// corners. Each dash is a run of whole pixels, so dashes have square ends.
pub fn dashed_rect(c: &mut Canvas, rect: Rect, width: i32, dash: i32, gap: i32, argb: u32) {
    if rect.is_empty() || width <= 0 || dash <= 0 {
        return;
    }
    let period = dash + gap.max(0);
    let (w, h) = (rect.w, rect.h);
    let (x0, y0, x1, y1) = (rect.x, rect.y, rect.right(), rect.bottom());
    let width = width.min(w).min(h);
    // Each edge is a run of perimeter steps; step t of an edge maps to a
    // strip one pixel long across the border's width.
    let edges: [(i32, &dyn Fn(i32) -> Rect); 4] = [
        (w, &|t| Rect::new(x0 + t, y0, 1, width)),
        (h, &|t| Rect::new(x1 - width, y0 + t, width, 1)),
        (w, &|t| Rect::new(x1 - 1 - t, y1 - width, 1, width)),
        (h, &|t| Rect::new(x0, y1 - 1 - t, width, 1)),
    ];
    let mut walked = 0;
    for (len, strip) in edges {
        let mut t = 0;
        while t < len {
            let phase = (walked + t) % period;
            let run = if phase < dash {
                (dash - phase).min(len - t)
            } else {
                (period - phase).min(len - t)
            };
            if phase < dash {
                let first = strip(t);
                let last = strip(t + run - 1);
                c.blend_rect(first.union(&last), argb);
            }
            t += run;
        }
        walked += len;
    }
}

/// Paint a shape given by its signed distance, with an optional outline.
fn paint(
    c: &mut Canvas,
    bounds: RectF,
    distance: impl Fn(f32, f32) -> f32,
    argb: u32,
    outline: Option<Outline>,
) {
    let grow = outline.map_or(0.0, |o| o.width) + 1.0;
    let x0 = (bounds.x - grow).floor() as i32;
    let y0 = (bounds.y - grow).floor() as i32;
    let x1 = (bounds.x + bounds.w + grow).ceil() as i32;
    let y1 = (bounds.y + bounds.h + grow).ceil() as i32;
    let r = c.clip().intersect(&Rect::new(x0, y0, x1 - x0, y1 - y0));
    for py in r.y..r.bottom() {
        let y = py as f32 + 0.5;
        for px in r.x..r.right() {
            let x = px as f32 + 0.5;
            let d = distance(x, y);
            if let Some(o) = outline {
                let cov = coverage(d - o.width);
                if cov > 0 {
                    c.blend_pixel(px, py, o.argb, cov);
                }
            }
            let cov = coverage(d);
            if cov > 0 {
                c.blend_pixel(px, py, argb, cov);
            }
        }
    }
}

/// clamp(0.5 - d, 0, 1) as a byte.
fn coverage(d: f32) -> u8 {
    ((0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// The rect around the points grown by grow on every side, or None when there
/// are no points.
pub fn points_bounds(points: &[(f32, f32)], grow: f32) -> Option<RectF> {
    let first = points.first()?;
    let (mut x0, mut y0, mut x1, mut y1) = (first.0, first.1, first.0, first.1);
    for &(x, y) in points {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    Some(RectF::new(
        x0 - grow,
        y0 - grow,
        x1 - x0 + 2.0 * grow,
        y1 - y0 + 2.0 * grow,
    ))
}

fn round_rect_distance(rect: RectF, radius: f32, x: f32, y: f32) -> f32 {
    let hw = rect.w / 2.0;
    let hh = rect.h / 2.0;
    let r = radius.min(hw).min(hh).max(0.0);
    let qx = (x - rect.x - hw).abs() - (hw - r);
    let qy = (y - rect.y - hh).abs() - (hh - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// The distance from (x, y) to the segment a-b.
pub fn segment_distance(a: (f32, f32), b: (f32, f32), x: f32, y: f32) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((x - a.0) * dx + (y - a.1) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (x - a.0 - t * dx).hypot(y - a.1 - t * dy)
}

/// Signed distance to a simple polygon's edge, negative inside (even-odd).
pub fn polygon_distance(points: &[(f32, f32)], x: f32, y: f32) -> f32 {
    let n = points.len();
    if n < 3 {
        return f32::INFINITY;
    }
    let mut d = f32::INFINITY;
    let mut inside = false;
    for i in 0..n {
        let (Some(&a), Some(&b)) = (points.get(i), points.get((i + 1) % n)) else {
            continue;
        };
        d = d.min(segment_distance(a, b, x, y));
        if (a.1 > y) != (b.1 > y) {
            let cross_x = a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0);
            if x < cross_x {
                inside = !inside;
            }
        }
    }
    if inside { -d } else { d }
}

#[cfg(test)]
mod tests {
    use crate::platform::geom::Rect;
    use crate::render::canvas::Canvas;
    use crate::render::shapes::*;

    const BLACK: u32 = 0xff000000;
    const WHITE: u32 = 0xffffffff;

    fn canvas_test(w: i32, h: i32, draw: impl FnOnce(&mut Canvas)) -> Vec<u32> {
        let mut px = vec![BLACK; (w * h) as usize];
        let mut c = Canvas::new(&mut px, w, h, w).expect("canvas");
        draw(&mut c);
        px
    }

    fn at(px: &[u32], w: i32, x: i32, y: i32) -> u32 {
        px[(y * w + x) as usize]
    }

    #[test]
    fn a_circle_is_full_at_its_center_and_empty_outside() {
        let px = canvas_test(40, 40, |c| fill_circle(c, 20.0, 20.0, 11.0, WHITE));
        assert_eq!(at(&px, 40, 20, 20), WHITE);
        assert_eq!(at(&px, 40, 20, 5), BLACK);
        assert_eq!(at(&px, 40, 35, 20), BLACK);
        // The edge pixel is partly covered.
        let edge = at(&px, 40, 30, 20) & 0xff;
        assert!(edge > 0 && edge < 255, "edge {edge}");
    }

    #[test]
    fn a_circle_is_symmetric() {
        let px = canvas_test(40, 40, |c| fill_circle(c, 20.0, 20.0, 9.3, WHITE));
        for y in 0..40 {
            for x in 0..40 {
                assert_eq!(at(&px, 40, x, y), at(&px, 40, 39 - x, y), "({x},{y})");
                assert_eq!(at(&px, 40, x, y), at(&px, 40, x, 39 - y), "({x},{y})");
            }
        }
    }

    #[test]
    fn a_ring_leaves_its_center_alone() {
        let px = canvas_test(40, 40, |c| stroke_circle(c, 20.0, 20.0, 10.0, 2.0, WHITE));
        assert_eq!(at(&px, 40, 20, 20), BLACK);
        assert_eq!(at(&px, 40, 20, 10) & 0xff, 0xff, "on the ring");
    }

    #[test]
    fn a_round_rect_fills_its_middle_and_rounds_its_corners() {
        let r = RectF::new(10.0, 10.0, 40.0, 20.0);
        let px = canvas_test(60, 40, |c| fill_round_rect(c, r, 8.0, WHITE));
        assert_eq!(at(&px, 60, 30, 20), WHITE);
        assert_eq!(at(&px, 60, 10, 10), BLACK, "the corner is cut");
        assert_eq!(at(&px, 60, 10, 20), WHITE, "the straight edge is full");
        let px = canvas_test(60, 40, |c| stroke_round_rect(c, r, 8.0, 1.0, WHITE));
        assert_eq!(at(&px, 60, 30, 20), BLACK, "a stroke leaves the middle");
        assert_eq!(at(&px, 60, 30, 10), WHITE, "the top edge row");
        assert_eq!(at(&px, 60, 30, 9), BLACK, "nothing outside");
    }

    #[test]
    fn a_polyline_joint_is_not_blended_twice() {
        let gray = 0x80ffffff;
        let corner = canvas_test(40, 40, |c| {
            stroke_polyline(
                c,
                &[(5.0, 20.5), (20.0, 20.5), (20.0, 35.0)],
                3.0,
                gray,
                None,
            )
        });
        let straight = canvas_test(40, 40, |c| {
            stroke_polyline(c, &[(5.0, 20.5), (35.0, 20.5)], 3.0, gray, None)
        });
        assert_eq!(at(&corner, 40, 20, 20), at(&straight, 40, 20, 20));
        assert_eq!(at(&corner, 40, 10, 20), at(&straight, 40, 10, 20));
    }

    #[test]
    fn an_outline_surrounds_the_fill_without_a_seam() {
        let red = 0xffff0000;
        let outline = Some(Outline {
            argb: WHITE,
            width: 3.0,
        });
        let px = canvas_test(60, 30, |c| {
            stroke_polyline(c, &[(10.0, 15.0), (50.0, 15.0)], 6.0, red, outline)
        });
        assert_eq!(at(&px, 60, 30, 15), red | BLACK, "the middle is the fill");
        assert_eq!(at(&px, 60, 30, 10), WHITE, "the border band is white");
        assert_eq!(at(&px, 60, 30, 3), BLACK, "outside both");
        // Across the fill's edge the color goes from white to red with no
        // darker pixel between, which a seam would leave.
        for y in 9..=12 {
            let p = at(&px, 60, 30, y);
            let (r, g) = ((p >> 16) & 0xff, (p >> 8) & 0xff);
            assert_eq!(r, 0xff, "row {y}: {p:08x}");
            assert!(g <= 0xff);
        }
    }

    #[test]
    fn a_concave_polygon_is_filled_only_inside() {
        // An L shape.
        let l = [
            (10.0, 10.0),
            (20.0, 10.0),
            (20.0, 30.0),
            (40.0, 30.0),
            (40.0, 40.0),
            (10.0, 40.0),
        ];
        let px = canvas_test(50, 50, |c| polygon(c, &l, WHITE, None));
        assert_eq!(at(&px, 50, 15, 15), WHITE);
        assert_eq!(at(&px, 50, 35, 35), WHITE);
        assert_eq!(at(&px, 50, 30, 20), BLACK, "the notch stays empty");
    }

    #[test]
    fn the_dash_pattern_walks_the_perimeter() {
        let rect = Rect::new(0, 0, 100, 40);
        let px = canvas_test(100, 40, |c| dashed_rect(c, rect, 2, 6, 4, WHITE));
        // The top edge starts with a dash at the corner: ten 6 px dashes
        // before the right edge's border columns.
        let mut dashes = 0;
        let mut run = 0;
        for x in 0..98 {
            if at(&px, 100, x, 0) == WHITE {
                run += 1;
            } else if run > 0 {
                assert_eq!(run, 6);
                dashes += 1;
                run = 0;
            }
        }
        if run > 0 {
            dashes += 1;
        }
        assert_eq!(dashes, 10);
        assert_eq!(at(&px, 100, 0, 1), WHITE, "the border is two pixels deep");
        assert_eq!(at(&px, 100, 0, 2), BLACK);
        assert_eq!(at(&px, 100, 50, 20), BLACK, "the inside is untouched");
        // The right edge continues the count at 100, a whole number of
        // periods, so it starts with a dash at its top.
        assert_eq!(at(&px, 100, 99, 5), WHITE);
        assert_eq!(at(&px, 100, 99, 7), BLACK);
        assert_eq!(at(&px, 100, 99, 10), WHITE);
        // The bottom edge starts at 240 and runs right to left.
        assert_eq!(at(&px, 100, 99, 39), WHITE);
        assert_eq!(at(&px, 100, 93, 39), BLACK);
    }
}
