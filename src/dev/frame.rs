//! The reference frame: a fixed scene painted offscreen with the fixture
//! font, measured against tests/fixtures/reference-frame.txt.
//!
//! The measurements avoid exact pixel comparison, since FreeType rounds a
//! glyph edge differently from version to version. Flat regions are read as
//! the mean color of small samples; each item is read as the box its ink sits
//! in and the amount of ink, where ink is any pixel that differs from the
//! base with only the dim applied.
//!
//! BNKSCREENSHOT_FRAME_UPDATE=1 rewrites the reference and writes
//! target/reference-frame.png to look at. A mismatch writes
//! target/reference-frame-actual.png and fails naming it.

use std::fmt::Write as _;

use crate::layout::Layout;
use crate::paint::Painter;
use crate::platform::geom::Rect;
use crate::render::canvas::Canvas;
use crate::render::text::Text;
use crate::render::text::tests::fixture_text;
use crate::scene::{Item, Scene};
use crate::session::{Action, Clicks, Command, FieldEdit, Output, Session};
use crate::style::{Swatch, Tool};

pub const WIDTH: i32 = 900;
pub const HEIGHT: i32 = 560;

/// The frozen capture under the scene: a gradient with no flat areas, so a
/// pixel out of place shows.
pub fn base_pixel(x: i32, y: i32) -> u32 {
    let r = (x * 255 / (WIDTH - 1)) as u32;
    let g = (y * 255 / (HEIGHT - 1)) as u32;
    0xff00_0000 | r << 16 | g << 8 | 64
}

/// The scene: a selection, two markers, an area, an arrow, a line, a large
/// yellow text (selected), and marker 2's popup open for editing.
pub struct Fixture {
    pub session: Session,
    pub layout: Layout,
    pub text: Text,
    pub base: Vec<u32>,
}

impl Fixture {
    pub fn new() -> Self {
        let session = Session::new(vec![Output {
            logical: Rect::new(0, 0, WIDTH, HEIGHT),
            width: WIDTH,
            height: HEIGHT,
            s: 1.0,
            windows: Vec::new(),
        }]);
        let layout = Layout::new(0, 1.0, WIDTH, HEIGHT, false);
        let text = fixture_text(&layout.faces.all());
        let base = (0..HEIGHT)
            .flat_map(|y| (0..WIDTH).map(move |x| base_pixel(x, y)))
            .collect();
        let mut f = Self {
            session,
            layout,
            text,
            base,
        };
        f.layout.update(&f.session, &f.text);
        f.drag((100.0, 80.0), (700.0, 460.0));
        f.comment((220.0, 200.0), "Fix the gap");
        f.comment((400.0, 260.0), "Tighten the spacing");
        f.drag((450.0, 120.0), (650.0, 220.0));
        f.type_text("Card");
        f.key(Action::Enter);
        f.key(Action::Tool(Tool::Arrow));
        f.drag((140.0, 420.0), (300.0, 340.0));
        // A click on empty space deselects without drawing, so the next
        // color applies to the next drawing only.
        f.key(Action::Tool(Tool::Line));
        f.drag((680.0, 300.0), (680.0, 300.0));
        f.key(Action::Swatch(Swatch::Blue));
        f.drag((480.0, 430.0), (660.0, 430.0));
        f.drag((680.0, 300.0), (680.0, 300.0));
        f.key(Action::Swatch(Swatch::Yellow));
        f.key(Action::SizeStep { up: true });
        f.key(Action::Tool(Tool::Text));
        f.drag((130.0, 100.0), (130.0, 100.0));
        f.type_text("Too big");
        f.key(Action::Enter);
        f.key(Action::Tool(Tool::Comment));
        f.drag((400.0, 260.0), (400.0, 260.0));
        f
    }

    pub fn apply(&mut self, cmd: Command) {
        self.session.apply(cmd);
        self.layout.update(&self.session, &self.text);
    }

    pub fn motion(&mut self, x: f64, y: f64) {
        let ev = self
            .layout
            .pointer_event(&self.session, &self.text, x, y, false);
        self.apply(Command::Motion(ev));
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

    fn key(&mut self, action: Action) {
        self.apply(Command::Key(action));
    }

    fn type_text(&mut self, s: &str) {
        self.key(Action::Field(FieldEdit::Insert(s.to_string())));
    }

    fn comment(&mut self, at: (f64, f64), comment: &str) {
        self.drag(at, at);
        self.type_text(comment);
        self.key(Action::Enter);
    }

    pub fn painter<'a>(&'a mut self, scratch: &'a mut String) -> Painter<'a> {
        Painter {
            session: &self.session,
            layout: &self.layout,
            text: &mut self.text,
            scratch,
        }
    }

    /// The whole frame, with the caret shown.
    pub fn paint(&mut self) -> Vec<u32> {
        let mut scene = Scene::default();
        scene.build(&self.session, &self.layout, true);
        self.paint_items(&scene.items)
    }

    fn paint_items(&mut self, items: &[Item]) -> Vec<u32> {
        let mut pixels = vec![0u32; (WIDTH * HEIGHT) as usize];
        let mut canvas = Canvas::new(&mut pixels, WIDTH, HEIGHT, WIDTH).expect("the frame canvas");
        let base = std::mem::take(&mut self.base);
        let mut scratch = String::new();
        self.painter(&mut scratch).repaint(
            &mut canvas,
            &base,
            WIDTH,
            items,
            &[Rect::new(0, 0, WIDTH, HEIGHT)],
        );
        self.base = base;
        pixels
    }

    /// The frame with only the dim painted: what every pixel would be if no
    /// item had ink there.
    fn reference(&mut self) -> Vec<u32> {
        let mut scene = Scene::default();
        scene.build(&self.session, &self.layout, true);
        scene.items.retain(|i| matches!(i, Item::Dim { .. }));
        self.paint_items(&scene.items)
    }

    /// The named regions measured for ink, from the scene's own bounds.
    /// Items that sit on a flat fill (the popup, the toolbar, the chip, the
    /// comment field) are measured twice: against the dimmed base, which
    /// sees the fill, and against the fill itself, which sees the text and
    /// icons on it.
    fn regions(&self) -> Vec<(String, Rect, Against)> {
        let mut scene = Scene::default();
        scene.build(&self.session, &self.layout, true);
        let mut out = Vec::new();
        for item in &scene.items {
            let bounds = item.bounds(&self.layout);
            let (name, flat) = match item {
                Item::Marker { index, .. } => (format!("marker-{}", index + 1), false),
                Item::Area { index, .. } => (format!("area-{}", index + 1), false),
                Item::Drawing { index, .. } => (format!("drawing-{}", index + 1), false),
                Item::Selected { .. } => ("selected".to_string(), false),
                Item::Popup { .. } => ("popup".to_string(), true),
                Item::Toolbar { .. } => ("toolbar".to_string(), true),
                Item::Chip { .. } => ("chip".to_string(), true),
                _ => continue,
            };
            out.push((name.clone(), bounds, Against::Base));
            if flat {
                out.push((format!("{name}-content"), bounds, Against::Fill));
            }
        }
        if let Some(p) = &self.layout.popup {
            out.push(("popup-field".to_string(), p.text, Against::Fill));
        }
        out
    }

    /// Flat spots for the mean-color samples: inside the selection away
    /// from every item, in the dim, inside the popup card, inside the
    /// toolbar.
    fn samples(&self) -> [(&'static str, Rect); 4] {
        let popup = self
            .layout
            .popup
            .as_ref()
            .map(|p| p.rect)
            .unwrap_or_default();
        // Left of the first separator, between two buttons.
        let separator = self
            .layout
            .toolbar
            .as_ref()
            .map(|t| t.separators[0])
            .unwrap_or_default();
        [
            ("selection", Rect::new(300, 230, 10, 10)),
            ("dim", Rect::new(20, 20, 10, 10)),
            ("popup", Rect::new(popup.right() - 20, popup.y + 6, 10, 10)),
            ("toolbar", Rect::new(separator.x - 5, separator.y, 4, 10)),
        ]
    }
}

impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}

/// A pixel differs from the reference when any channel moves by more than
/// this: above the faintest antialiased edge, below any real color change.
const INK_TOLERANCE: i32 = 8;
const BOX_TOLERANCE: i32 = 2;
const MASS_TOLERANCE: f64 = 0.10;
const COLOR_TOLERANCE: i32 = 3;
/// Edge pixels pull an item's mean ink color around a little; another fill
/// color moves it far more.
const INK_COLOR_TOLERANCE: i32 = 6;

/// What a region's ink differs from.
#[derive(Clone, Copy)]
enum Against {
    /// The base with only the dim painted.
    Base,
    /// The region's most common color.
    Fill,
}

#[derive(Debug, PartialEq)]
struct Ink {
    name: String,
    /// x0, y0, x1, y1 inclusive, or None for no ink.
    bounds: Option<(i32, i32, i32, i32)>,
    mass: u64,
    /// The mean color of the ink.
    rgb: [i32; 3],
}

#[derive(Debug, PartialEq)]
struct Sample {
    name: String,
    rgb: [i32; 3],
}

#[derive(Debug, PartialEq)]
struct Measured {
    size: (i32, i32),
    samples: Vec<Sample>,
    ink: Vec<Ink>,
}

/// The color that covers the most of r in px.
fn most_common(px: &[u32], r: Rect) -> u32 {
    let mut counts: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            if let Some(&p) = px.get((y * WIDTH + x) as usize) {
                *counts.entry(p).or_default() += 1;
            }
        }
    }
    counts
        .into_iter()
        .max_by_key(|&(color, n)| (n, color))
        .map_or(0, |(color, _)| color)
}

fn channels(p: u32) -> [i32; 3] {
    [
        ((p >> 16) & 0xff) as i32,
        ((p >> 8) & 0xff) as i32,
        (p & 0xff) as i32,
    ]
}

impl Measured {
    fn of(f: &Fixture, frame: &[u32], reference: &[u32]) -> Self {
        let at =
            |px: &[u32], x: i32, y: i32| px.get((y * WIDTH + x) as usize).copied().unwrap_or(0);
        let samples = f
            .samples()
            .iter()
            .map(|&(name, r)| {
                let mut sum = [0i64; 3];
                for y in r.y..r.bottom() {
                    for x in r.x..r.right() {
                        for (s, c) in sum.iter_mut().zip(channels(at(frame, x, y))) {
                            *s += i64::from(c);
                        }
                    }
                }
                let n = i64::from((r.w * r.h).max(1));
                Sample {
                    name: name.to_string(),
                    rgb: sum.map(|s| (s / n) as i32),
                }
            })
            .collect();
        let ink = f
            .regions()
            .into_iter()
            .map(|(name, r, against)| {
                let r = r.intersect(&Rect::new(0, 0, WIDTH, HEIGHT));
                let fill = match against {
                    Against::Base => None,
                    Against::Fill => Some(most_common(frame, r)),
                };
                let mut bounds: Option<(i32, i32, i32, i32)> = None;
                let mut mass = 0u64;
                let mut sum = [0i64; 3];
                for y in r.y..r.bottom() {
                    for x in r.x..r.right() {
                        let a = channels(at(frame, x, y));
                        let b = channels(fill.unwrap_or_else(|| at(reference, x, y)));
                        let d = a
                            .iter()
                            .zip(b)
                            .map(|(a, b)| (a - b).abs())
                            .max()
                            .unwrap_or(0);
                        if d > INK_TOLERANCE {
                            mass += 1;
                            for (s, c) in sum.iter_mut().zip(a) {
                                *s += i64::from(c);
                            }
                            bounds = Some(match bounds {
                                None => (x, y, x, y),
                                Some((x0, y0, x1, y1)) => {
                                    (x0.min(x), y0.min(y), x1.max(x), y1.max(y))
                                }
                            });
                        }
                    }
                }
                let n = i64::try_from(mass.max(1)).unwrap_or(1);
                Ink {
                    name,
                    bounds,
                    mass,
                    rgb: sum.map(|s| (s / n) as i32),
                }
            })
            .collect();
        Measured {
            size: (WIDTH, HEIGHT),
            samples,
            ink,
        }
    }

    fn write(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "size {}x{}", self.size.0, self.size.1);
        for sample in &self.samples {
            let [r, g, b] = sample.rgb;
            let _ = writeln!(s, "sample {} {r},{g},{b}", sample.name);
        }
        for ink in &self.ink {
            let [r, g, b] = ink.rgb;
            match ink.bounds {
                Some((x0, y0, x1, y1)) => {
                    let _ = writeln!(
                        s,
                        "ink {} {x0},{y0},{x1},{y1} {} {r},{g},{b}",
                        ink.name, ink.mass
                    );
                }
                None => {
                    let _ = writeln!(s, "ink {} - 0 {r},{g},{b}", ink.name);
                }
            }
        }
        s
    }

    fn read(text: &str) -> Option<Self> {
        let mut size = None;
        let mut samples = Vec::new();
        let mut ink = Vec::new();
        let nums = |s: &str| -> Option<Vec<i32>> { s.split(',').map(|n| n.parse().ok()).collect() };
        for line in text.lines() {
            let parts: Vec<&str> = line.split(' ').collect();
            match parts.as_slice() {
                ["size", wh] => {
                    let (w, h) = wh.split_once('x')?;
                    size = Some((w.parse().ok()?, h.parse().ok()?));
                }
                ["sample", name, rgb] => {
                    let v = nums(rgb)?;
                    samples.push(Sample {
                        name: (*name).to_string(),
                        rgb: [*v.first()?, *v.get(1)?, *v.get(2)?],
                    });
                }
                ["ink", name, b, mass, rgb] => {
                    let bounds = if *b == "-" {
                        None
                    } else {
                        let v = nums(b)?;
                        Some((*v.first()?, *v.get(1)?, *v.get(2)?, *v.get(3)?))
                    };
                    let c = nums(rgb)?;
                    ink.push(Ink {
                        name: (*name).to_string(),
                        bounds,
                        mass: mass.parse().ok()?,
                        rgb: [*c.first()?, *c.get(1)?, *c.get(2)?],
                    });
                }
                [] | [""] => {}
                _ => return None,
            }
        }
        Some(Measured {
            size: size?,
            samples,
            ink,
        })
    }

    /// Every way self differs from reference beyond the tolerances.
    fn differences(&self, reference: &Measured) -> Vec<String> {
        let mut out = Vec::new();
        if self.size != reference.size {
            out.push(format!("size {:?} != {:?}", self.size, reference.size));
        }
        if self.samples.len() != reference.samples.len() || self.ink.len() != reference.ink.len() {
            out.push("a different set of measurements".to_string());
        }
        for (a, b) in self.samples.iter().zip(&reference.samples) {
            let off = a
                .rgb
                .iter()
                .zip(b.rgb)
                .any(|(a, b)| (a - b).abs() > COLOR_TOLERANCE);
            if a.name != b.name || off {
                out.push(format!(
                    "sample {} {:?} != {} {:?}",
                    a.name, a.rgb, b.name, b.rgb
                ));
            }
        }
        for (a, b) in self.ink.iter().zip(&reference.ink) {
            let boxes = match (a.bounds, b.bounds) {
                (None, None) => true,
                (Some(p), Some(q)) => [p.0 - q.0, p.1 - q.1, p.2 - q.2, p.3 - q.3]
                    .iter()
                    .all(|d| d.abs() <= BOX_TOLERANCE),
                _ => false,
            };
            let mass = (a.mass as f64 - b.mass as f64).abs() <= b.mass as f64 * MASS_TOLERANCE;
            let color = a
                .rgb
                .iter()
                .zip(b.rgb)
                .all(|(a, b)| (a - b).abs() <= INK_COLOR_TOLERANCE);
            if a.name != b.name || !boxes || !mass || !color {
                out.push(format!(
                    "ink {} {:?} {} {:?} != {} {:?} {} {:?}",
                    a.name, a.bounds, a.mass, a.rgb, b.name, b.bounds, b.mass, b.rgb
                ));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::dev::frame::*;
    use crate::render::png;

    const REFERENCE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/reference-frame.txt"
    );

    fn target(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(name)
    }

    fn write_png(pixels: &[u32], name: &str) -> PathBuf {
        let path = target(name);
        let bytes = png::encode_rgb(pixels, WIDTH as u32, HEIGHT as u32).expect("png");
        std::fs::write(&path, bytes).expect("write the png");
        path
    }

    #[test]
    fn the_frame_matches_its_reference() {
        let mut f = Fixture::new();
        let frame = f.paint();
        let reference = f.reference();
        let measured = Measured::of(&f, &frame, &reference);
        if std::env::var_os("BNKSCREENSHOT_FRAME_UPDATE").is_some() {
            std::fs::write(REFERENCE, measured.write()).expect("write the reference");
            let png = write_png(&frame, "reference-frame.png");
            eprintln!("wrote {REFERENCE} and {}", png.display());
            return;
        }
        let text = std::fs::read_to_string(REFERENCE)
            .expect("the reference exists; run make frame-update");
        let expected = Measured::read(&text).expect("the reference parses");
        let differences = measured.differences(&expected);
        if !differences.is_empty() {
            let png = write_png(&frame, "reference-frame-actual.png");
            panic!(
                "the frame differs from its reference (see {}):\n{}",
                png.display(),
                differences.join("\n")
            );
        }
    }

    /// A popup moved by 3 px, a recolored marker and erased popup text each
    /// fail the comparison.
    #[test]
    fn the_measurements_notice_a_frame_that_changed() {
        let mut f = Fixture::new();
        let frame = f.paint();
        let reference = f.reference();
        let original = Measured::of(&f, &frame, &reference);
        let regions = f.regions();
        let region = |name: &str| {
            regions
                .iter()
                .find(|(n, ..)| n == name)
                .map(|(_, r, _)| *r)
                .expect("region")
        };
        let at = |x: i32, y: i32| (y * WIDTH + x) as usize;

        let popup = region("popup");
        let mut shifted = frame.clone();
        for y in popup.y..popup.bottom() {
            for x in popup.x..(popup.right() + 3).min(WIDTH) {
                shifted[at(x, y)] = if x - 3 >= popup.x {
                    frame[at(x - 3, y)]
                } else {
                    reference[at(x, y)]
                };
            }
        }
        let marker = region("marker-1");
        let mut recolored = frame.clone();
        for y in marker.y..marker.bottom() {
            for x in marker.x..marker.right() {
                if recolored[at(x, y)] == crate::theme::MARKER {
                    recolored[at(x, y)] = 0xffef4444;
                }
            }
        }
        let field = f.layout.popup.as_ref().map(|p| p.text).expect("popup text");
        let mut erased = frame.clone();
        let fill = frame[at(field.x - 2, field.y)];
        for y in field.y..field.bottom() {
            for x in field.x..field.right() {
                erased[at(x, y)] = fill;
            }
        }
        for (what, changed) in [
            ("shifted popup", shifted),
            ("recolored marker", recolored),
            ("erased text", erased),
        ] {
            let m = Measured::of(&f, &changed, &reference);
            assert!(
                !m.differences(&original).is_empty(),
                "the {what} went unnoticed"
            );
        }
        assert!(original.differences(&original).is_empty());
        assert_eq!(Measured::read(&original.write()), Some(original));
    }
}
