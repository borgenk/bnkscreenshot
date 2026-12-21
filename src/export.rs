//! The exported image: the selection cut from the frozen capture at full
//! device resolution, with every annotation and drawing painted in by the
//! same code the overlay uses, and nothing else (no dim, hover, popup or
//! toolbar).

use crate::layout::Layout;
use crate::paint::Painter;
use crate::render::canvas::Canvas;
use crate::render::text::Text;
use crate::scene;
use crate::session::Session;

/// An XRGB image, width times height, rows packed.
pub struct Image {
    pub pixels: Vec<u32>,
    pub width: u32,
    pub height: u32,
}

/// The selection of the frozen capture base (stride pixels per row) with
/// the session's annotations painted in. layout is the selection output's
/// layout, updated for the session. None without a selection.
pub fn export(
    session: &Session,
    layout: &Layout,
    text: &mut Text,
    base: &[u32],
    stride: i32,
) -> Option<Image> {
    let sel = session.selection()?.rect;
    if sel.is_empty() {
        return None;
    }
    let mut pixels = vec![0u32; usize::try_from(sel.w).ok()? * usize::try_from(sel.h).ok()?];
    let mut canvas = Canvas::with_origin(&mut pixels, sel.w, sel.h, sel.w, (sel.x, sel.y))?;
    canvas.copy_from(base, stride, sel);
    let mut items = Vec::new();
    scene::export_items(session, layout, &mut items);
    let mut scratch = String::new();
    Painter {
        session,
        layout,
        text,
        scratch: &mut scratch,
    }
    .paint(&mut canvas, &items);
    Some(Image {
        pixels,
        width: sel.w as u32,
        height: sel.h as u32,
    })
}

#[cfg(test)]
mod tests {
    use crate::export::*;
    use crate::platform::geom::Rect;
    use crate::render::text::tests::fixture_text;
    use crate::session::{Action, Clicks, Command, Output};
    use crate::style::Tool;
    use crate::theme;

    const W: i32 = 640;
    const H: i32 = 400;

    fn base_pixel(x: i32, y: i32) -> u32 {
        0xff00_0000
            | (((x * 7) & 0xff) as u32) << 16
            | (((y * 13) & 0xff) as u32) << 8
            | ((x + y) & 0xff) as u32
    }

    /// A session on one output at scale s, driven through the same pointer
    /// events the overlay produces.
    struct Drive {
        session: Session,
        layout: Layout,
        text: Text,
        base: Vec<u32>,
    }

    impl Drive {
        fn new(s: f64) -> Self {
            let session = Session::new(vec![Output {
                logical: Rect::new(0, 0, (f64::from(W) / s) as i32, (f64::from(H) / s) as i32),
                width: W,
                height: H,
                s,
                windows: Vec::new(),
            }]);
            let layout = Layout::new(0, s, W, H, false);
            let text = fixture_text(&layout.faces.all());
            let base = (0..H)
                .flat_map(|y| (0..W).map(move |x| base_pixel(x, y)))
                .collect();
            let mut d = Self {
                session,
                layout,
                text,
                base,
            };
            d.layout.update(&d.session, &d.text);
            d
        }

        fn apply(&mut self, cmd: Command) {
            self.session.apply(cmd);
            self.layout.update(&self.session, &self.text);
        }

        fn drag(&mut self, from: (f64, f64), to: (f64, f64)) {
            for (i, &(x, y)) in [from, to].iter().enumerate() {
                let ev = self
                    .layout
                    .pointer_event(&self.session, &self.text, x, y, false);
                self.apply(Command::Motion(ev));
                self.apply(if i == 0 {
                    Command::Press {
                        ev,
                        clicks: Clicks::Single,
                    }
                } else {
                    Command::Release(ev)
                });
            }
        }

        fn click(&mut self, at: (f64, f64)) {
            self.drag(at, at);
        }

        fn key(&mut self, action: Action) {
            self.apply(Command::Key(action));
        }

        fn export(&mut self) -> Image {
            export(&self.session, &self.layout, &mut self.text, &self.base, W).expect("an image")
        }
    }

    fn at(image: &Image, x: i32, y: i32) -> u32 {
        let i = (y * image.width as i32 + x) as usize;
        image.pixels[i]
    }

    #[test]
    fn the_export_is_the_capture_crop_where_nothing_is_drawn() {
        let mut d = Drive::new(1.0);
        d.drag((100.0, 80.0), (300.0, 230.0));
        d.click((200.0, 150.0));
        d.key(Action::Enter);
        let image = d.export();
        assert_eq!((image.width, image.height), (200, 150));
        for (x, y) in [(0, 0), (199, 0), (0, 149), (199, 149), (150, 20)] {
            assert_eq!(at(&image, x, y), base_pixel(100 + x, 80 + y), "at {x},{y}");
        }
    }

    /// The marker is drawn around its point at the output's scale: at s = 2
    /// its disc is twice as wide.
    #[test]
    fn a_marker_is_painted_at_its_point_at_any_scale() {
        for s in [1.0, 2.0] {
            let mut d = Drive::new(s);
            d.drag((100.0, 100.0), (500.0, 360.0));
            d.click((300.0, 200.0));
            d.key(Action::Enter);
            let image = d.export();
            let (cx, cy) = (200, 100);
            let inside = (7.0 * s) as i32;
            assert_eq!(
                at(&image, cx - inside, cy),
                theme::MARKER,
                "inside the disc at s = {s}"
            );
            let beyond = (theme::MARKER_RADIUS * 1.5) as i32;
            let expected = if s > 1.0 {
                theme::MARKER
            } else {
                base_pixel(100 + cx - beyond, 100 + cy)
            };
            assert_eq!(
                at(&image, cx - beyond, cy),
                expected,
                "{beyond} px left at s = {s}"
            );
        }
    }

    #[test]
    fn an_area_outline_and_an_arrow_land_in_the_export() {
        let mut d = Drive::new(1.0);
        d.drag((100.0, 100.0), (500.0, 360.0));
        d.drag((150.0, 150.0), (350.0, 250.0));
        d.key(Action::Enter);
        d.key(Action::Tool(Tool::Arrow));
        d.drag((120.0, 330.0), (420.0, 330.0));
        let image = d.export();
        // The area's top edge, clear of the badge on its corner: a dash.
        assert_eq!(at(&image, 50 + 30, 50), theme::AREA, "dashed outline");
        // The arrow's shaft halfway along, and its outline above the shaft.
        let red = d.session.style().color.argb();
        assert_eq!(at(&image, 170, 230), red, "shaft");
        assert_eq!(at(&image, 170, 227), 0xffffffff, "outline");
        assert_eq!(
            at(&image, 170, 230 - 12),
            base_pixel(270, 318),
            "clear of the arrow"
        );
    }
}
