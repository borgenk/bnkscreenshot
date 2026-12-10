//! Device-pixel geometry shared by every layer: the session keeps selections
//! and annotations in it, layout hit-tests in it, and the painter clips to it.

/// A point in device pixels.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    pub fn offset(self, dx: i32, dy: i32) -> Point {
        Point::new(self.x.saturating_add(dx), self.y.saturating_add(dy))
    }
}

/// An axis-aligned rectangle in device pixels. Left and top are inclusive,
/// right and bottom exclusive. A rectangle with a non-positive width or height
/// is empty.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// The rectangle spanning two corners given in any order.
    pub fn from_corners(ax: i32, ay: i32, bx: i32, by: i32) -> Self {
        let (x0, x1) = (ax.min(bx), ax.max(bx));
        let (y0, y1) = (ay.min(by), ay.max(by));
        Self::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
    }

    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.w)
    }

    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h)
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// Whether the integer point is inside.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// The overlap of two rectangles; empty (all zero) when they do not
    /// overlap.
    pub fn intersect(&self, other: &Rect) -> Rect {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        if x1 <= x0 || y1 <= y0 {
            return Rect::default();
        }
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        !self.intersect(other).is_empty()
    }

    /// The smallest rectangle covering both. An empty side contributes
    /// nothing, so the union of an empty rectangle and r is r.
    pub fn union(&self, other: &Rect) -> Rect {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// The rectangle grown by d on every side (shrunk for a negative d).
    pub fn inflate(&self, d: i32) -> Rect {
        Rect::new(
            self.x.saturating_sub(d),
            self.y.saturating_sub(d),
            self.w.saturating_add(d.saturating_mul(2)),
            self.h.saturating_add(d.saturating_mul(2)),
        )
    }

    /// The point clamped into the rectangle, right and bottom inclusive, so a
    /// drag can reach the far edge.
    pub fn clamp_point(&self, x: i32, y: i32) -> (i32, i32) {
        (
            x.clamp(self.x, self.right().max(self.x)),
            y.clamp(self.y, self.bottom().max(self.y)),
        )
    }
}

/// A logical length in device pixels at factor s, rounded to nearest with
/// halves going up.
pub fn logical_to_device(logical: f64, s: f64) -> i32 {
    let v = (logical * s + 0.5).floor();
    if v.is_nan() {
        0
    } else {
        v.clamp(i32::MIN as f64, i32::MAX as f64) as i32
    }
}

#[cfg(test)]
mod tests {
    use crate::platform::geom::*;

    #[test]
    fn contains_is_inclusive_at_the_top_left_and_exclusive_at_the_bottom_right() {
        let r = Rect::new(10, 20, 30, 40);
        assert!(r.contains(10, 20));
        assert!(r.contains(39, 59));
        assert!(!r.contains(40, 20));
        assert!(!r.contains(10, 60));
        assert!(!r.contains(9, 30));
    }

    #[test]
    fn intersect_overlapping_disjoint_and_touching() {
        let a = Rect::new(0, 0, 10, 10);
        assert_eq!(a.intersect(&Rect::new(5, 5, 10, 10)), Rect::new(5, 5, 5, 5));
        assert!(a.intersect(&Rect::new(20, 20, 5, 5)).is_empty());
        // Edges that only touch share no pixel.
        assert!(a.intersect(&Rect::new(10, 0, 5, 5)).is_empty());
        assert!(!a.intersects(&Rect::new(10, 0, 5, 5)));
        assert!(a.intersects(&Rect::new(9, 9, 5, 5)));
    }

    #[test]
    fn union_covers_both_and_ignores_empty() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(20, 5, 5, 20);
        assert_eq!(a.union(&b), Rect::new(0, 0, 25, 25));
        assert_eq!(Rect::default().union(&b), b);
        assert_eq!(a.union(&Rect::new(50, 50, 0, 3)), a);
    }

    #[test]
    fn is_empty_for_zero_and_negative_sizes() {
        assert!(Rect::new(0, 0, 0, 5).is_empty());
        assert!(Rect::new(0, 0, 5, -1).is_empty());
        assert!(!Rect::new(0, 0, 1, 1).is_empty());
    }

    #[test]
    fn from_corners_normalizes_any_order() {
        assert_eq!(
            Rect::from_corners(30, 40, 10, 20),
            Rect::new(10, 20, 20, 20)
        );
        assert_eq!(
            Rect::from_corners(10, 40, 30, 20),
            Rect::new(10, 20, 20, 20)
        );
    }

    #[test]
    fn clamp_point_reaches_the_far_edge() {
        let r = Rect::new(0, 0, 100, 50);
        assert_eq!(r.clamp_point(-5, 70), (0, 50));
        assert_eq!(r.clamp_point(100, 10), (100, 10));
    }

    #[test]
    fn logical_to_device_rounds_half_up() {
        assert_eq!(logical_to_device(100.0, 1.0), 100);
        assert_eq!(logical_to_device(100.0, 1.5), 150);
        assert_eq!(logical_to_device(11.0, 1.5), 17); // 16.5 rounds up
        assert_eq!(logical_to_device(1.0, 1.25), 1);
        assert_eq!(logical_to_device(-3.0, 1.5), -4); // -4.5 rounds up to -4
        assert_eq!(logical_to_device(f64::NAN, 1.0), 0);
    }
}
