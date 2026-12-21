//! An allocation counter for the allocation tests. Under the perf-alloc
//! feature it wraps the system allocator as the global allocator and counts
//! each allocation on the allocating thread, so the test harness's own
//! threads never show up in a test's count. Only Rust-side allocations are
//! counted; FreeType allocates on the C side.

use std::cell::Cell;

thread_local! {
    // Const-initialized with no destructor, so the allocator can touch it
    // at any point in a thread's life, teardown included.
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

/// The number of allocations this thread has made so far.
pub fn count() -> u64 {
    ALLOCS.with(Cell::get)
}

#[cfg(feature = "perf-alloc")]
fn bump() {
    ALLOCS.with(|c| c.set(c.get() + 1));
}

/// Delegates every call to the system allocator, counting on the way
/// through. Each method's caller holds the GlobalAlloc contract for that
/// call, and the system allocator's method of the same name takes the same
/// contract.
#[cfg(feature = "perf-alloc")]
pub struct Counting;

#[cfg(feature = "perf-alloc")]
// SAFETY: every method forwards to System unchanged, which upholds the
// GlobalAlloc contract; counting touches only a thread-local Cell.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        bump();
        // SAFETY: forwarded unchanged; see Counting.
        unsafe { std::alloc::System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        // SAFETY: forwarded unchanged; see Counting.
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        bump();
        // SAFETY: forwarded unchanged; see Counting.
        unsafe { std::alloc::System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        bump();
        // SAFETY: forwarded unchanged; see Counting.
        unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::overlay::{Present, Repaint};
    use crate::dev::alloc::count;
    use crate::dev::frame::Fixture;
    use crate::render::canvas::Canvas;
    use crate::session::{Action, Clicks, Command};
    use crate::style::Tool;

    /// Present every motion along path the way the overlay does, into two
    /// buffers in turn: once to warm the glyph cache and the scenes, then
    /// again while counting allocations.
    fn allocations_along(f: &mut Fixture, path: &[(f64, f64)]) -> u64 {
        let (w, h) = (f.layout.bounds.w, f.layout.bounds.h);
        let mut buffers = [vec![0u32; (w * h) as usize], vec![0u32; (w * h) as usize]];
        let mut current = 0;
        let mut repaint = Repaint::new();
        let mut scratch = String::with_capacity(64);
        let mut present = |f: &mut Fixture| {
            let mut canvas = Canvas::new(&mut buffers[current], w, h, w).expect("canvas");
            let painted = repaint.paint(
                current,
                &mut canvas,
                Present {
                    base: &f.base,
                    base_stride: w,
                    session: &f.session,
                    layout: &f.layout,
                    text: &mut f.text,
                    caret_on: true,
                    scratch: &mut scratch,
                },
            );
            if painted {
                repaint.shown();
                current = (current + 1) % buffers.len();
            }
        };
        present(f);
        for &(x, y) in path {
            f.motion(x, y);
            present(f);
        }
        let before = count();
        for &(x, y) in path {
            f.motion(x, y);
            present(f);
        }
        count() - before
    }

    /// Pointer motion that repaints the overlay touches the allocator zero
    /// times once the first frame has warmed the caches. The motions sweep
    /// the toolbar, the markers, the drawings and empty space, so hover
    /// changes repaint chips, buttons, markers and a text's delete button.
    #[test]
    #[cfg_attr(not(feature = "perf-alloc"), ignore = "needs the counting allocator")]
    fn alloc_pointer_motion_repaints_without_allocating() {
        let mut f = Fixture::new();
        // The fixture ends with a comment popup open, which is modal.
        f.apply(Command::Key(Action::Escape));
        let toolbar = f.layout.toolbar.as_ref().map(|t| t.rect).expect("toolbar");
        let mut shown_delete = false;
        let path: Vec<(f64, f64)> = (0..200)
            .map(|i| {
                let t = f64::from(i) / 199.0;
                match i % 5 {
                    0 => (
                        f64::from(toolbar.x) + t * f64::from(toolbar.w),
                        f64::from(toolbar.y + toolbar.h / 2),
                    ),
                    1 => (220.0 + (t * 6.0).sin() * 8.0, 200.0),
                    2 => (150.0 + t * 400.0, 400.0),
                    3 => (680.0, 100.0 + t * 300.0),
                    _ => (110.0 + t * 120.0, 110.0),
                }
            })
            .collect();
        for &(x, y) in &path {
            f.motion(x, y);
            shown_delete |= f.layout.delete_text.is_some();
        }
        assert!(shown_delete, "the path crosses the text");
        assert_eq!(
            allocations_along(&mut f, &path),
            0,
            "allocations during pointer motion"
        );
    }

    /// While selecting, every motion lays the key bar out again. The motions
    /// sweep the bar and the screen below it.
    #[test]
    #[cfg_attr(not(feature = "perf-alloc"), ignore = "needs the counting allocator")]
    fn alloc_selecting_motion_over_the_key_bar_does_not_allocate() {
        let mut f = Fixture::new();
        // The fixture ends with a comment popup open.
        f.apply(Command::Key(Action::Escape));
        f.apply(Command::Key(Action::Reselect));
        let bar = f.layout.key_bar.map(|b| b.rect).expect("key bar");
        let path: Vec<(f64, f64)> = (0..200)
            .map(|i| {
                let t = f64::from(i) / 199.0;
                match i % 2 {
                    0 => (
                        f64::from(bar.x) + t * f64::from(bar.w),
                        f64::from(bar.y + bar.h / 2),
                    ),
                    _ => (100.0 + t * 500.0, 300.0),
                }
            })
            .collect();
        assert_eq!(
            allocations_along(&mut f, &path),
            0,
            "allocations during pointer motion"
        );
    }

    /// The Select tool's rubber band, swept over everything, and a drag of
    /// the group it picked repaint the frames around what they pick or carry
    /// without allocating.
    #[test]
    #[cfg_attr(not(feature = "perf-alloc"), ignore = "needs the counting allocator")]
    fn alloc_a_rubber_band_and_a_group_drag_do_not_allocate() {
        let mut f = Fixture::new();
        f.apply(Command::Key(Action::Escape));
        f.apply(Command::Key(Action::Tool(Tool::Select)));
        let press = |f: &mut Fixture, (x, y): (f64, f64)| {
            let ev = f.layout.pointer_event(&f.session, &f.text, x, y, false);
            f.apply(Command::Press {
                ev,
                clicks: Clicks::Single,
            });
        };
        let release = |f: &mut Fixture, (x, y): (f64, f64)| {
            let ev = f.layout.pointer_event(&f.session, &f.text, x, y, false);
            f.apply(Command::Release(ev));
        };
        press(&mut f, (300.0, 110.0));
        let band: Vec<(f64, f64)> = (0..200)
            .map(|i| {
                let t = f64::from(i) / 199.0;
                (120.0 + (t * 9.0).sin().abs() * 570.0, 130.0 + t * 320.0)
            })
            .collect();
        assert_eq!(
            allocations_along(&mut f, &band),
            0,
            "allocations while the band is dragged"
        );
        release(&mut f, (690.0, 450.0));
        assert!(f.session.group_len() > 1, "the band picked a group");

        press(&mut f, (220.0, 200.0));
        let carry: Vec<(f64, f64)> = (0..200)
            .map(|i| {
                let t = f64::from(i) / 199.0 * 12.0;
                (220.0 + t.sin() * 60.0, 200.0 + t.cos() * 40.0)
            })
            .collect();
        assert_eq!(
            allocations_along(&mut f, &carry),
            0,
            "allocations while the group is dragged"
        );
    }
}
