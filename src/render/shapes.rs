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
use crate::render::canvas::{Canvas, blend_over};

/// Stack capacity for precomputed edges/segments in the scanline fast paths.
const STACK_EDGES: usize = 16;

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
        Rect::new(l, t, r.saturating_sub(l), b.saturating_sub(t))
    }
}

impl From<Rect> for RectF {
    fn from(r: Rect) -> Self {
        RectF::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
    }
}

pub fn fill_circle(c: &mut Canvas, cx: f32, cy: f32, r: f32, argb: u32) {
    let outer = r + 0.5;
    if outer <= 0.0 {
        return;
    }
    let outer2 = outer * outer;
    let inner = (r - 0.5).max(0.0);
    let inner2 = inner * inner;
    let y0 = (cy - outer).floor() as i32;
    let y1 = (cy + outer).ceil() as i32;
    let clip = c.clip();
    for py in y0.max(clip.y)..y1.min(clip.bottom()) {
        let dy = py as f32 + 0.5 - cy;
        let dy2 = dy * dy;
        if dy2 >= outer2 {
            continue;
        }
        let out_hw = (outer2 - dy2).sqrt();
        let ox0 = (cx - out_hw).floor() as i32;
        let ox1 = (cx + out_hw).ceil() as i32;
        let span = CircleRow { cx, dy2, r };
        if dy2 < inner2 {
            let in_hw = (inner2 - dy2).sqrt();
            let ix0 = (cx - in_hw + 0.5).ceil() as i32;
            let ix1 = (cx + in_hw - 0.5).floor() as i32;
            if ix0 < ix1 {
                span.paint_fill(c, py, ox0, ix0, argb);
                c.fill_span(py, ix0, ix1, argb, 255);
                span.paint_fill(c, py, ix1, ox1, argb);
                continue;
            }
        }
        span.paint_fill(c, py, ox0, ox1, argb);
    }
}

/// A ring of the given width centered on radius r.
pub fn stroke_circle(c: &mut Canvas, cx: f32, cy: f32, r: f32, width: f32, argb: u32) {
    let half = width / 2.0;
    let outer = r + half + 0.5;
    if outer <= 0.0 {
        return;
    }
    let outer2 = outer * outer;
    let inner = (r - half - 0.5).max(0.0);
    let inner2 = inner * inner;
    let y0 = (cy - outer).floor() as i32;
    let y1 = (cy + outer).ceil() as i32;
    let clip = c.clip();
    for py in y0.max(clip.y)..y1.min(clip.bottom()) {
        let dy = py as f32 + 0.5 - cy;
        let dy2 = dy * dy;
        if dy2 >= outer2 {
            continue;
        }
        let out_hw = (outer2 - dy2).sqrt();
        let ox0 = (cx - out_hw).floor() as i32;
        let ox1 = (cx + out_hw).ceil() as i32;
        let span = CircleRow { cx, dy2, r };
        if dy2 < inner2 {
            let in_hw = (inner2 - dy2).sqrt();
            let hx0 = (cx - in_hw + 0.5).ceil() as i32;
            let hx1 = (cx + in_hw - 0.5).floor() as i32;
            if hx0 < hx1 {
                span.paint_ring(c, py, ox0, hx0, half, argb);
                span.paint_ring(c, py, hx1, ox1, half, argb);
                continue;
            }
        }
        span.paint_ring(c, py, ox0, ox1, half, argb);
    }
}

pub fn fill_round_rect(c: &mut Canvas, rect: RectF, radius: f32, argb: u32) {
    let bounds = clipped_bounds(c, rect, 1.0);
    if bounds.is_empty() {
        return;
    }
    let hw = rect.w / 2.0;
    let hh = rect.h / 2.0;
    if rect.w <= 0.0 || rect.h <= 0.0 {
        paint(
            c,
            rect,
            |x, y| round_rect_distance(rect, radius, x, y),
            argb,
            None,
        );
        return;
    }
    let r = radius.min(hw).min(hh).max(0.0);
    let cx = rect.x + hw;
    let cy = rect.y + hh;
    let hx = hw - r;
    let rx0 = (rect.x + r).ceil() as i32;
    let rx1 = (rect.x + rect.w - r).floor() as i32;
    let ix0 = (rect.x + 1.0).ceil() as i32;
    let ix1 = (rect.x + rect.w - 1.0).floor() as i32;
    for py in bounds.y..bounds.bottom() {
        let y = py as f32 + 0.5;
        let qy = (y - cy).abs() - (hh - r);
        let row = RoundRectRow::new(cx, hx, qy, r);
        if qy <= 0.0 && qy <= r - 0.5 && ix0 < ix1 {
            row.paint_fill(c, py, bounds.x, ix0, argb);
            c.fill_span(py, ix0, ix1, argb, 255);
            row.paint_fill(c, py, ix1, bounds.right(), argb);
        } else if rx0 < rx1 {
            row.paint_fill(c, py, bounds.x, rx0, argb);
            c.fill_span(py, rx0, rx1, argb, coverage(qy - r));
            row.paint_fill(c, py, rx1, bounds.right(), argb);
        } else {
            row.paint_fill(c, py, bounds.x, bounds.right(), argb);
        }
    }
}

/// A border of the given width inside the rectangle's edge.
pub fn stroke_round_rect(c: &mut Canvas, rect: RectF, radius: f32, width: f32, argb: u32) {
    let bounds = clipped_bounds(c, rect, 1.0);
    if bounds.is_empty() {
        return;
    }
    let hw = rect.w / 2.0;
    let hh = rect.h / 2.0;
    let half = width / 2.0;
    if rect.w <= 0.0 || rect.h <= 0.0 || width <= 0.0 {
        paint(
            c,
            rect,
            |x, y| (round_rect_distance(rect, radius, x, y) + half).abs() - half,
            argb,
            None,
        );
        return;
    }
    let r = radius.min(hw).min(hh).max(0.0);
    let cx = rect.x + hw;
    let cy = rect.y + hh;
    let hx = hw - r;
    let m = width + 0.5;
    let inset = r.max(m + 0.5);
    let mx0 = (rect.x + inset).ceil() as i32;
    let mx1 = (rect.x + rect.w - inset).floor() as i32;
    let hx0 = (rect.x + m + 0.5).ceil() as i32;
    let hx1 = (rect.x + rect.w - m - 0.5).floor() as i32;
    for py in bounds.y..bounds.bottom() {
        let y = py as f32 + 0.5;
        let qy = (y - cy).abs() - (hh - r);
        let row = RoundRectRow::new(cx, hx, qy, r);
        if qy <= 0.0 && qy <= r - m && hx0 < hx1 {
            row.paint_stroke(c, py, bounds.x, hx0, half, argb);
            row.paint_stroke(c, py, hx1, bounds.right(), half, argb);
        } else if mx0 < mx1 {
            row.paint_stroke(c, py, bounds.x, mx0, half, argb);
            if qy > r - m {
                let cov = coverage((qy - r + half).abs() - half);
                c.fill_span(py, mx0, mx1, argb, cov);
            }
            row.paint_stroke(c, py, mx1, bounds.right(), half, argb);
        } else {
            row.paint_stroke(c, py, bounds.x, bounds.right(), half, argb);
        }
    }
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
    if points.len() < 2 {
        return;
    }
    let half = width / 2.0;
    let Some(bounds) = points_bounds(points, half) else {
        return;
    };
    let n_segs = points.len() - 1;
    if n_segs > STACK_EDGES {
        paint(
            c,
            bounds,
            |x, y| {
                let mut d2 = f32::INFINITY;
                for pair in points.windows(2) {
                    if let [a, b] = pair {
                        d2 = d2.min(segment_distance_sq(*a, *b, x, y));
                    }
                }
                d2.sqrt() - half
            },
            argb,
            outline,
        );
        return;
    }
    let out_w = outline.map_or(0.0, |o| o.width).max(0.0);
    let max_d = half + out_w + 0.5;
    if max_d <= 0.0 {
        return;
    }
    let grow = half.max(0.0) + out_w + 1.0;
    let r = clipped_bounds(c, bounds, out_w + 1.0);
    if r.is_empty() {
        return;
    }
    let mut segs = [Edge::ZERO; STACK_EDGES];
    for (slot, pair) in segs.iter_mut().zip(points.windows(2)) {
        if let [a, b] = pair {
            *slot = Edge::new(*a, *b);
        }
    }
    let segs = segs.get(..n_segs).unwrap_or(&[]);
    let max_d2 = max_d * max_d;
    let solid_r = (half - 0.5).max(0.0);
    let solid_r2 = solid_r * solid_r;
    let argb_opaque = (argb >> 24) == 255;
    let mut active = [0usize; STACK_EDGES];

    for py in r.y..r.bottom() {
        let y = py as f32 + 0.5;
        let mut na = 0usize;
        let mut rx0 = f32::INFINITY;
        let mut rx1 = f32::NEG_INFINITY;
        for (idx, seg) in segs.iter().enumerate() {
            if y >= seg.ymin - grow && y <= seg.ymax + grow {
                if let Some(slot) = active.get_mut(na) {
                    *slot = idx;
                    na += 1;
                }
                let (x_lo, x_hi) = seg.x_span_at(y, grow);
                rx0 = rx0.min(x_lo);
                rx1 = rx1.max(x_hi);
            }
        }
        if na == 0 {
            continue;
        }
        let sx0 = (rx0.floor() as i32).max(r.x);
        let sx1 = (rx1.ceil() as i32).min(r.right());
        let Some((start_x, row)) = c.row_mut(py, sx0, sx1) else {
            continue;
        };
        let act = active.get(..na).unwrap_or(&[]);
        for (i, dst) in row.iter_mut().enumerate() {
            let x = (start_x + i as i32) as f32 + 0.5;
            let mut d2 = f32::INFINITY;
            for &si in act {
                if let Some(seg) = segs.get(si) {
                    d2 = d2.min(seg.distance_sq(x, y));
                }
            }
            if d2 >= max_d2 {
                continue;
            }
            if argb_opaque && solid_r > 0.0 && d2 <= solid_r2 {
                *dst = argb | 0xff00_0000;
                continue;
            }
            blend_shape(dst, d2.sqrt() - half, argb, argb_opaque, outline);
        }
    }
}

/// A filled simple polygon (convex or not), optionally outlined.
pub fn polygon(c: &mut Canvas, points: &[(f32, f32)], argb: u32, outline: Option<Outline>) {
    let n = points.len();
    if n < 3 {
        return;
    }
    let out_w = outline.map_or(0.0, |o| o.width);
    let Some(bounds) = points_bounds(points, out_w.max(0.0)) else {
        return;
    };
    let outline_nonneg = outline.is_none_or(|o| o.width >= 0.0);
    if n > STACK_EDGES || !outline_nonneg {
        paint(
            c,
            bounds,
            |x, y| polygon_distance(points, x, y),
            argb,
            outline,
        );
        return;
    }
    let grow = out_w.max(0.0) + 1.0;
    let r = clipped_bounds(c, bounds, 1.0);
    if r.is_empty() {
        return;
    }
    let mut edges = [Edge::ZERO; STACK_EDGES];
    for i in 0..n {
        if let (Some(&a), Some(&b), Some(slot)) =
            (points.get(i), points.get((i + 1) % n), edges.get_mut(i))
        {
            *slot = Edge::new(a, b);
        }
    }
    let edges = edges.get(..n).unwrap_or(&[]);
    let max_d = out_w.max(0.0) + 0.5;
    let max_d2 = max_d * max_d;
    let argb_opaque = (argb >> 24) == 255;
    let mut active = [0usize; STACK_EDGES];
    let mut crossings = [0.0f32; STACK_EDGES];

    for py in r.y..r.bottom() {
        let y = py as f32 + 0.5;
        let mut na = 0usize;
        let mut nc = 0usize;
        let mut rx0 = f32::INFINITY;
        let mut rx1 = f32::NEG_INFINITY;
        for (idx, e) in edges.iter().enumerate() {
            if (e.ay > y) != (e.by > y) {
                let cx = e.ax + (y - e.ay) / e.dy * e.dx;
                if let Some(slot) = crossings.get_mut(nc) {
                    *slot = cx;
                    nc += 1;
                }
                rx0 = rx0.min(cx - grow);
                rx1 = rx1.max(cx + grow);
            }
            if y >= e.ymin - grow && y <= e.ymax + grow {
                if let Some(slot) = active.get_mut(na) {
                    *slot = idx;
                    na += 1;
                }
                let (x_lo, x_hi) = e.x_span_at(y, grow);
                rx0 = rx0.min(x_lo);
                rx1 = rx1.max(x_hi);
            }
        }
        if na == 0 && nc == 0 {
            continue;
        }
        let sx0 = (rx0.floor() as i32).max(r.x);
        let sx1 = (rx1.ceil() as i32).min(r.right());
        let Some((start_x, row)) = c.row_mut(py, sx0, sx1) else {
            continue;
        };
        let act = active.get(..na).unwrap_or(&[]);
        let cross = crossings.get(..nc).unwrap_or(&[]);
        for (i, dst) in row.iter_mut().enumerate() {
            let x = (start_x + i as i32) as f32 + 0.5;
            let mut inside = false;
            for &cx in cross {
                if x < cx {
                    inside = !inside;
                }
            }
            let mut d2 = f32::INFINITY;
            for &ei in act {
                if let Some(e) = edges.get(ei) {
                    d2 = d2.min(e.distance_sq(x, y));
                }
            }
            if !inside {
                if d2 >= max_d2 {
                    continue;
                }
                blend_shape(dst, d2.sqrt(), argb, argb_opaque, outline);
            } else if d2 >= 0.25 {
                if argb_opaque {
                    *dst = argb | 0xff00_0000;
                } else {
                    if let Some(o) = outline {
                        *dst = blend_over(*dst, o.argb, 255);
                    }
                    *dst = blend_over(*dst, argb, 255);
                }
            } else {
                blend_shape(dst, -d2.sqrt(), argb, argb_opaque, outline);
            }
        }
    }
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

/// Precomputed segment geometry for scanline distance evaluation.
#[derive(Clone, Copy)]
struct Edge {
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    dx: f32,
    dy: f32,
    inv_len2: f32,
    inv_dy: f32,
    ymin: f32,
    ymax: f32,
}

impl Edge {
    const ZERO: Self = Self {
        ax: 0.0,
        ay: 0.0,
        bx: 0.0,
        by: 0.0,
        dx: 0.0,
        dy: 0.0,
        inv_len2: 0.0,
        inv_dy: 0.0,
        ymin: 0.0,
        ymax: 0.0,
    };

    fn new(a: (f32, f32), b: (f32, f32)) -> Self {
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let len2 = dx * dx + dy * dy;
        let inv_len2 = 1.0 / len2;
        Self {
            ax: a.0,
            ay: a.1,
            bx: b.0,
            by: b.1,
            dx,
            dy,
            inv_len2: if inv_len2.is_finite() { inv_len2 } else { 0.0 },
            inv_dy: if dy.abs() > 1e-3 { 1.0 / dy } else { 0.0 },
            ymin: a.1.min(b.1),
            ymax: a.1.max(b.1),
        }
    }

    #[inline]
    fn distance_sq(&self, x: f32, y: f32) -> f32 {
        let t =
            (((x - self.ax) * self.dx + (y - self.ay) * self.dy) * self.inv_len2).clamp(0.0, 1.0);
        let ex = x - self.ax - t * self.dx;
        let ey = y - self.ay - t * self.dy;
        ex * ex + ey * ey
    }

    /// Horizontal range containing every point on row y within distance grow
    /// of this segment.
    #[inline]
    fn x_span_at(&self, y: f32, grow: f32) -> (f32, f32) {
        if self.inv_dy != 0.0 {
            let t0 = ((y - grow - self.ay) * self.inv_dy).clamp(0.0, 1.0);
            let t1 = ((y + grow - self.ay) * self.inv_dy).clamp(0.0, 1.0);
            let xa = self.ax + t0 * self.dx;
            let xb = self.ax + t1 * self.dx;
            (xa.min(xb) - grow, xa.max(xb) + grow)
        } else {
            (self.ax.min(self.bx) - grow, self.ax.max(self.bx) + grow)
        }
    }
}

fn clipped_bounds(c: &Canvas, bounds: RectF, grow: f32) -> Rect {
    let clip = c.clip();
    let l = ((bounds.x - grow).floor() as i32).max(clip.x);
    let t = ((bounds.y - grow).floor() as i32).max(clip.y);
    let r = ((bounds.x + bounds.w + grow).ceil() as i32).min(clip.right());
    let b = ((bounds.y + bounds.h + grow).ceil() as i32).min(clip.bottom());
    if l >= r || t >= b {
        Rect::default()
    } else {
        Rect::new(l, t, r - l, b - t)
    }
}

#[inline]
fn blend_shape(dst: &mut u32, d: f32, argb: u32, argb_opaque: bool, outline: Option<Outline>) {
    let fcov = coverage(d);
    if fcov == 255 && argb_opaque {
        *dst = argb | 0xff00_0000;
        return;
    }
    if let Some(o) = outline {
        let ocov = coverage(d - o.width);
        if ocov > 0 {
            *dst = blend_over(*dst, o.argb, ocov);
        }
    }
    if fcov > 0 {
        *dst = blend_over(*dst, argb, fcov);
    }
}

/// Row-invariant parameters for circle and ring span painting.
struct CircleRow {
    cx: f32,
    dy2: f32,
    r: f32,
}

impl CircleRow {
    fn paint_fill(&self, c: &mut Canvas, py: i32, x0: i32, x1: i32, argb: u32) {
        let Some((start_x, row)) = c.row_mut(py, x0, x1) else {
            return;
        };
        for (i, dst) in row.iter_mut().enumerate() {
            let dx = (start_x + i as i32) as f32 + 0.5 - self.cx;
            let cov = coverage((dx * dx + self.dy2).sqrt() - self.r);
            if cov > 0 {
                *dst = blend_over(*dst, argb, cov);
            }
        }
    }

    fn paint_ring(&self, c: &mut Canvas, py: i32, x0: i32, x1: i32, half: f32, argb: u32) {
        let Some((start_x, row)) = c.row_mut(py, x0, x1) else {
            return;
        };
        for (i, dst) in row.iter_mut().enumerate() {
            let dx = (start_x + i as i32) as f32 + 0.5 - self.cx;
            let d = ((dx * dx + self.dy2).sqrt() - self.r).abs() - half;
            let cov = coverage(d);
            if cov > 0 {
                *dst = blend_over(*dst, argb, cov);
            }
        }
    }
}

/// Row-invariant parameters for rounded-rectangle span painting.
struct RoundRectRow {
    cx: f32,
    hx: f32,
    qy: f32,
    oy2: f32,
    r: f32,
}

impl RoundRectRow {
    fn new(cx: f32, hx: f32, qy: f32, r: f32) -> Self {
        let oy = qy.max(0.0);
        Self {
            cx,
            hx,
            qy,
            oy2: oy * oy,
            r,
        }
    }

    #[inline]
    fn distance(&self, x: f32) -> f32 {
        let qx = (x - self.cx).abs() - self.hx;
        let ox = qx.max(0.0);
        (ox * ox + self.oy2).sqrt() + qx.max(self.qy).min(0.0) - self.r
    }

    fn paint_fill(&self, c: &mut Canvas, py: i32, x0: i32, x1: i32, argb: u32) {
        let Some((start_x, row)) = c.row_mut(py, x0, x1) else {
            return;
        };
        for (i, dst) in row.iter_mut().enumerate() {
            let x = (start_x + i as i32) as f32 + 0.5;
            let cov = coverage(self.distance(x));
            if cov > 0 {
                *dst = blend_over(*dst, argb, cov);
            }
        }
    }

    fn paint_stroke(&self, c: &mut Canvas, py: i32, x0: i32, x1: i32, half: f32, argb: u32) {
        let Some((start_x, row)) = c.row_mut(py, x0, x1) else {
            return;
        };
        for (i, dst) in row.iter_mut().enumerate() {
            let x = (start_x + i as i32) as f32 + 0.5;
            let cov = coverage((self.distance(x) + half).abs() - half);
            if cov > 0 {
                *dst = blend_over(*dst, argb, cov);
            }
        }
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
    let grow = outline.map_or(0.0, |o| o.width).max(0.0) + 1.0;
    let r = clipped_bounds(c, bounds, grow);
    let argb_opaque = (argb >> 24) == 255;
    for py in r.y..r.bottom() {
        let y = py as f32 + 0.5;
        let Some((start_x, row)) = c.row_mut(py, r.x, r.right()) else {
            continue;
        };
        for (i, dst) in row.iter_mut().enumerate() {
            let x = (start_x + i as i32) as f32 + 0.5;
            blend_shape(dst, distance(x, y), argb, argb_opaque, outline);
        }
    }
}

/// clamp(0.5 - d, 0, 1) as a byte.
#[inline]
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
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// Squared distance from (x, y) to the segment a-b.
#[inline]
fn segment_distance_sq(a: (f32, f32), b: (f32, f32), x: f32, y: f32) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((x - a.0) * dx + (y - a.1) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let ex = x - a.0 - t * dx;
    let ey = y - a.1 - t * dy;
    ex * ex + ey * ey
}

/// The distance from (x, y) to the segment a-b.
pub fn segment_distance(a: (f32, f32), b: (f32, f32), x: f32, y: f32) -> f32 {
    segment_distance_sq(a, b, x, y).sqrt()
}

/// Signed distance to a simple polygon's edge, negative inside (even-odd).
pub fn polygon_distance(points: &[(f32, f32)], x: f32, y: f32) -> f32 {
    let n = points.len();
    if n < 3 {
        return f32::INFINITY;
    }
    let mut d2 = f32::INFINITY;
    let mut inside = false;
    for i in 0..n {
        let (Some(&a), Some(&b)) = (points.get(i), points.get((i + 1) % n)) else {
            continue;
        };
        d2 = d2.min(segment_distance_sq(a, b, x, y));
        if (a.1 > y) != (b.1 > y) {
            let cross_x = a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0);
            if x < cross_x {
                inside = !inside;
            }
        }
    }
    let d = d2.sqrt();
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

    /// Reference rasterizer evaluating an arbitrary signed distance over every
    /// pixel in the canvas, used to verify the fast paths match.
    fn reference_sdf(
        w: i32,
        h: i32,
        bg: u32,
        clip: Rect,
        argb: u32,
        outline: Option<Outline>,
        distance: impl Fn(f32, f32) -> f32,
    ) -> Vec<u32> {
        let mut px = vec![bg; (w * h) as usize];
        for py in clip.y.max(0)..clip.bottom().min(h) {
            let y = py as f32 + 0.5;
            for px_i in clip.x.max(0)..clip.right().min(w) {
                let x = px_i as f32 + 0.5;
                let d = distance(x, y);
                let slot = &mut px[(py * w + px_i) as usize];
                if let Some(o) = outline {
                    let cov = coverage(d - o.width);
                    if cov > 0 {
                        *slot = blend_over(*slot, o.argb, cov);
                    }
                }
                let cov = coverage(d);
                if cov > 0 {
                    *slot = blend_over(*slot, argb, cov);
                }
            }
        }
        px
    }

    fn assert_pixels_match(actual: &[u32], expected: &[u32], label: &str) {
        assert_eq!(actual.len(), expected.len(), "{label}");
        for (i, (&a, &b)) in actual.iter().zip(expected).enumerate() {
            let dr = (((a >> 16) & 0xff) as i32 - ((b >> 16) & 0xff) as i32).abs();
            let dg = (((a >> 8) & 0xff) as i32 - ((b >> 8) & 0xff) as i32).abs();
            let db = ((a & 0xff) as i32 - (b & 0xff) as i32).abs();
            assert!(
                dr <= 1 && dg <= 1 && db <= 1,
                "{label} pixel {i}: actual={a:08x} expected={b:08x}"
            );
        }
    }

    #[test]
    fn every_fast_shape_matches_its_direct_signed_distance() {
        let (w, h) = (120, 90);
        let bg = 0xff223344;
        let clips = [Rect::new(0, 0, w, h), Rect::new(17, 13, 63, 51)];
        let colors = [0xffef4444, 0x993b82f6];
        let outlines = [
            None,
            Some(Outline {
                argb: 0xccffffff,
                width: 2.5,
            }),
        ];

        for clip in clips {
            for argb in colors {
                // Circles and rings, including fractional radii and tiny circles.
                for (cx, cy, r) in [(55.3, 44.7, 19.4), (20.0, 20.0, 0.8), (60.5, 45.5, 3.0)] {
                    let mut actual = vec![bg; (w * h) as usize];
                    let mut c = Canvas::new(&mut actual, w, h, w).expect("canvas");
                    fill_circle(&mut c.with_clip(clip), cx, cy, r, argb);
                    let expected = reference_sdf(w, h, bg, clip, argb, None, |x, y| {
                        (x - cx).hypot(y - cy) - r
                    });
                    assert_pixels_match(&actual, &expected, "fill_circle");

                    let mut actual = vec![bg; (w * h) as usize];
                    let mut c = Canvas::new(&mut actual, w, h, w).expect("canvas");
                    stroke_circle(&mut c.with_clip(clip), cx, cy, r, 2.25, argb);
                    let expected = reference_sdf(w, h, bg, clip, argb, None, |x, y| {
                        ((x - cx).hypot(y - cy) - r).abs() - 1.125
                    });
                    assert_pixels_match(&actual, &expected, "stroke_circle");
                }

                // Rounded rectangles: large, narrow, sharp (radius 0), and thick border.
                for (rect, radius, width) in [
                    (RectF::new(12.3, 14.7, 74.4, 48.6), 9.5, 1.5),
                    (RectF::new(30.0, 20.0, 60.0, 40.0), 0.0, 2.0),
                    (RectF::new(40.2, 25.4, 3.0, 30.0), 6.0, 4.0),
                    (RectF::new(15.0, 15.0, 80.0, 50.0), 3.0, 8.0),
                ] {
                    let mut actual = vec![bg; (w * h) as usize];
                    let mut c = Canvas::new(&mut actual, w, h, w).expect("canvas");
                    fill_round_rect(&mut c.with_clip(clip), rect, radius, argb);
                    let expected = reference_sdf(w, h, bg, clip, argb, None, |x, y| {
                        round_rect_distance(rect, radius, x, y)
                    });
                    assert_pixels_match(&actual, &expected, "fill_round_rect");

                    let mut actual = vec![bg; (w * h) as usize];
                    let mut c = Canvas::new(&mut actual, w, h, w).expect("canvas");
                    stroke_round_rect(&mut c.with_clip(clip), rect, radius, width, argb);
                    let half = width / 2.0;
                    let expected = reference_sdf(w, h, bg, clip, argb, None, |x, y| {
                        (round_rect_distance(rect, radius, x, y) + half).abs() - half
                    });
                    assert_pixels_match(&actual, &expected, "stroke_round_rect");
                }

                // Polylines: shallow diagonal, steep diagonal, horizontal, multi-segment, and > STACK_EDGES.
                let long_poly: Vec<(f32, f32)> = (0..22)
                    .map(|i| (10.0 + i as f32 * 4.5, 20.0 + ((i % 3) as f32) * 18.0))
                    .collect();
                let polylines: [&[(f32, f32)]; 4] = [
                    &[(8.5, 12.5), (108.5, 22.5)],
                    &[(25.2, 8.1), (42.8, 81.4)],
                    &[(15.0, 45.0), (55.0, 45.0), (85.0, 75.0), (100.0, 20.0)],
                    &long_poly,
                ];
                for pts in polylines {
                    for outline in outlines {
                        let width = 4.5;
                        let mut actual = vec![bg; (w * h) as usize];
                        let mut c = Canvas::new(&mut actual, w, h, w).expect("canvas");
                        stroke_polyline(&mut c.with_clip(clip), pts, width, argb, outline);
                        let expected = reference_sdf(w, h, bg, clip, argb, outline, |x, y| {
                            let mut d = f32::INFINITY;
                            for pair in pts.windows(2) {
                                d = d.min(segment_distance(pair[0], pair[1], x, y));
                            }
                            d - width / 2.0
                        });
                        assert_pixels_match(&actual, &expected, "stroke_polyline");
                    }
                }

                // Polygons: arrow, concave L, and > STACK_EDGES regular polygon.
                let arrow = [
                    (12.5, 15.5),
                    (86.0, 62.0),
                    (80.0, 72.0),
                    (106.5, 74.5),
                    (94.0, 50.0),
                    (89.0, 57.5),
                    (14.5, 13.5),
                ];
                let concave = [
                    (15.0, 15.0),
                    (35.0, 15.0),
                    (35.0, 55.0),
                    (95.0, 55.0),
                    (95.0, 75.0),
                    (15.0, 75.0),
                ];
                let many: Vec<(f32, f32)> = (0..20)
                    .map(|i| {
                        let a = i as f32 * std::f32::consts::TAU / 20.0;
                        let r = if i % 2 == 0 { 32.0 } else { 18.0 };
                        (60.0 + r * a.cos(), 45.0 + r * a.sin())
                    })
                    .collect();
                for pts in [&arrow[..], &concave[..], &many[..]] {
                    for outline in outlines {
                        let mut actual = vec![bg; (w * h) as usize];
                        let mut c = Canvas::new(&mut actual, w, h, w).expect("canvas");
                        polygon(&mut c.with_clip(clip), pts, argb, outline);
                        let expected = reference_sdf(w, h, bg, clip, argb, outline, |x, y| {
                            polygon_distance(pts, x, y)
                        });
                        assert_pixels_match(&actual, &expected, "polygon");
                    }
                }
            }
        }
    }

    #[test]
    fn huge_coordinates_and_degenerate_segments_render_without_overflow() {
        let (w, h) = (40, 20);
        // Huge coordinates whose unclipped span exceeds i32::MAX still clip
        // cleanly and paint the visible part.
        let px = canvas_test(w, h, |c| {
            fill_round_rect(c, RectF::new(-1.5e9, 4.0, 3.0e9, 10.0), 4.0, WHITE);
        });
        assert_eq!(at(&px, w, 20, 9), WHITE);
        assert_eq!(at(&px, w, 20, 0), BLACK);

        let px = canvas_test(w, h, |c| {
            stroke_polyline(c, &[(-1.5e9, 10.5), (1.5e9, 10.5)], 4.0, WHITE, None);
        });
        assert_eq!(at(&px, w, 20, 10), WHITE);

        // A subnormal-length segment paints its round cap without NaN.
        let px = canvas_test(w, h, |c| {
            stroke_polyline(c, &[(20.5, 10.5), (20.5 + 1e-22, 10.5)], 6.0, WHITE, None);
        });
        assert_eq!(at(&px, w, 20, 10), WHITE);

        // A negative outline width matches the direct SDF on polygons.
        let sq = [(8.0, 4.0), (32.0, 4.0), (32.0, 16.0), (8.0, 16.0)];
        let neg = Some(Outline {
            argb: WHITE,
            width: -3.0,
        });
        let actual = canvas_test(w, h, |c| polygon(c, &sq, 0x80ff0000, neg));
        let expected = reference_sdf(
            w,
            h,
            BLACK,
            Rect::new(0, 0, w, h),
            0x80ff0000,
            neg,
            |x, y| polygon_distance(&sq, x, y),
        );
        assert_pixels_match(&actual, &expected, "negative outline polygon");
    }
}
