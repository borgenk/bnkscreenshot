//! The frame for one output as data: a list of items in paint order, built
//! from the session and the layout. Damage is the difference between the
//! previous frame's items and the new ones, compared index by index.
//!
//! Items carry plain values, not owned strings: text is read from the session
//! at paint time, and an item that shows text carries a hash of it, so a
//! changed text makes a changed item.
//!
//! The item list is reused across frames, so a rebuild allocates nothing once
//! it has grown.

use crate::drawing;
use crate::layout::{Chip, ChipKind, Layout};
use crate::platform::geom::{Point, Rect};
use crate::session::{
    Button, Choice, Drawing, Hit, Phase, PopoverKind, PopupButton, PopupMode, Provisional, Session,
    Shape, Target,
};
use crate::style::{Style, Tool};
use crate::theme;

/// The geometry of a drawing, without its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stroke {
    Arrow { from: Point, to: Point },
    Line { from: Point, to: Point },
    Text { at: Point },
}

/// The caret and selection of a text being typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caret {
    pub caret: usize,
    pub selection: Option<(usize, usize)>,
    pub visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Dim {
        exclude: Option<Rect>,
        alpha: u8,
    },
    SelectionOutline {
        rect: Rect,
        /// The squares on its corners and sides, which a drag resizes by.
        grips: bool,
    },
    HoverOutline {
        rect: Rect,
    },
    Area {
        index: u16,
        rect: Rect,
        hovered: bool,
    },
    ProvisionalArea {
        rect: Rect,
    },
    /// The Select tool's rubber band.
    Marquee {
        rect: Rect,
    },
    Drawing {
        index: u16,
        stroke: Stroke,
        style: Style,
        text_hash: u64,
        caret: Option<Caret>,
        bounds: Rect,
    },
    /// The handles of the selected arrow or line.
    Selected {
        stroke: Stroke,
        bounds: Rect,
    },
    /// A frame around a text or a grouped thing: in full for the selected,
    /// edited or grouped, lighter for a text only under the pointer.
    Frame {
        rect: Rect,
        strong: bool,
    },
    Marker {
        index: u16,
        center: Point,
        hot: bool,
    },
    Chip {
        chip: Chip,
        text_hash: u64,
    },
    /// The delete button on a hovered text.
    DeleteText {
        rect: Rect,
        hovered: bool,
    },
    /// The bar at the top while selecting. What it shows is fixed for the
    /// output, so its place is all that can change.
    KeyBar {
        rect: Rect,
    },
    Toolbar {
        rect: Rect,
        hovered: Option<Button>,
        tool: Tool,
        style: Style,
        markers_hidden: bool,
        popover: Option<PopoverKind>,
    },
    Popover {
        rect: Rect,
        kind: PopoverKind,
        hovered: Option<Choice>,
        style: Style,
    },
    Popup {
        rect: Rect,
        index: u16,
        mode: PopupMode,
        text_hash: u64,
        caret: Caret,
        hovered: Option<PopupButton>,
    },
}

impl Item {
    /// The pixels this item may touch.
    pub fn bounds(&self, layout: &Layout) -> Rect {
        let px = |v: f64| layout.px(v);
        match *self {
            Item::Dim { .. } => layout.bounds,
            Item::SelectionOutline { rect, grips } => {
                let outline = px(1.0).max(1) + 1;
                if grips {
                    rect.inflate(outline.max(px(theme::GRIP_SIZE) / 2 + 2))
                } else {
                    rect.inflate(outline)
                }
            }
            Item::HoverOutline { rect } => rect,
            Item::Area { rect, .. } => {
                let badge = px(theme::MARKER_RADIUS_HOT) + 2;
                rect.union(&Rect::new(
                    rect.x - badge,
                    rect.y - badge,
                    2 * badge,
                    2 * badge,
                ))
            }
            Item::ProvisionalArea { rect } => rect.inflate(1),
            Item::Marquee { rect } => rect,
            Item::Drawing { bounds, .. } | Item::Selected { bounds, .. } => bounds,
            Item::Marker { center, .. } => {
                let r = px(theme::MARKER_RADIUS_HOT) + 2;
                Rect::new(center.x - r, center.y - r, 2 * r + 1, 2 * r + 1)
            }
            Item::Chip { chip, .. } => chip.rect,
            Item::KeyBar { rect } => rect,
            Item::DeleteText { rect, .. } => rect.inflate(1),
            Item::Frame { rect, .. } => rect,
            Item::Toolbar { rect, .. } | Item::Popover { rect, .. } | Item::Popup { rect, .. } => {
                rect.inflate(1)
            }
        }
    }
}

#[derive(Default)]
pub struct Scene {
    pub items: Vec<Item>,
}

impl Scene {
    /// Rebuild the items for layout's output. caret_on is the blink phase.
    pub fn build(&mut self, session: &Session, layout: &Layout, caret_on: bool) {
        self.items.clear();
        let items = &mut self.items;
        let phase = session.phase();
        let here = session.selection().filter(|s| s.output == layout.output);

        if *phase == Phase::Selecting {
            let drag = match session.provisional() {
                Some(Provisional::Select { output, rect }) if output == layout.output => Some(rect),
                _ => None,
            };
            let hover = session
                .hover_window()
                .filter(|(o, _)| *o == layout.output)
                .map(|(_, w)| w.rect.intersect(&layout.bounds));
            items.push(Item::Dim {
                exclude: drag.or(hover).filter(|r| !r.is_empty()),
                alpha: theme::DIM_SELECTING,
            });
            if let Some(rect) = drag.filter(|r| !r.is_empty()) {
                items.push(Item::SelectionOutline { rect, grips: false });
            } else if let Some(rect) = hover {
                items.push(Item::HoverOutline { rect });
            }
            if let Some(bar) = layout.key_bar {
                items.push(Item::KeyBar { rect: bar.rect });
            }
            if let Some(chip) = layout.size_chip {
                items.push(Item::Chip { chip, text_hash: 0 });
            }
            return;
        }

        items.push(Item::Dim {
            exclude: here.map(|s| s.rect),
            alpha: theme::DIM_ANNOTATING,
        });
        let Some(sel) = here else {
            return;
        };
        items.push(Item::SelectionOutline {
            rect: sel.rect,
            grips: true,
        });
        let hover = session.hover();
        let shown = !session.markers_hidden();

        if shown {
            for (i, a) in session.annotations().iter().enumerate() {
                if let Target::Area(rect) = a.target {
                    items.push(Item::Area {
                        index: i as u16,
                        rect,
                        hovered: hover == Hit::Annotation(i) || editing(phase, i),
                    });
                }
            }
        }
        match session.provisional() {
            Some(Provisional::Area(rect)) => items.push(Item::ProvisionalArea { rect }),
            Some(Provisional::Marquee(rect)) => items.push(Item::Marquee { rect }),
            Some(Provisional::Stroke { tool, from, to }) => {
                let style = session.style();
                let (stroke, bounds) = straight(tool == Tool::Arrow, from, to, &style, layout.s);
                items.push(Item::Drawing {
                    index: u16::MAX,
                    stroke,
                    style,
                    text_hash: 0,
                    caret: None,
                    bounds,
                });
            }
            _ => {}
        }
        let typing = match phase {
            Phase::Text(edit) => Some(edit),
            _ => None,
        };
        for (i, d) in session.drawings().iter().enumerate() {
            let Some((stroke, bounds)) = drawn(d, i, layout) else {
                continue;
            };
            let caret = typing.filter(|e| e.index == i).map(|e| Caret {
                caret: e.field.caret(),
                selection: e.field.selection(),
                visible: caret_on,
            });
            items.push(Item::Drawing {
                index: i as u16,
                stroke,
                style: d.style,
                text_hash: hash(d.text()),
                caret,
                bounds,
            });
        }
        if let Some(i) = session.selected()
            && let Some(item) = selected_item(session, layout, i)
        {
            items.push(item);
        }
        let [current, hovered] = layout.text_frames;
        for (rect, strong) in [(current, true), (hovered, false)] {
            if let Some(rect) = rect {
                items.push(Item::Frame { rect, strong });
            }
        }
        for &rect in &layout.group_frames {
            items.push(Item::Frame { rect, strong: true });
        }
        if shown {
            for (i, a) in session.annotations().iter().enumerate() {
                if let Target::Marker(center) = a.target {
                    items.push(Item::Marker {
                        index: i as u16,
                        center,
                        hot: hover == Hit::Annotation(i) || editing(phase, i),
                    });
                }
            }
        }
        if let Some((i, rect)) = layout.delete_text {
            items.push(Item::DeleteText {
                rect,
                hovered: hover == Hit::DeleteText(i),
            });
        }
        if let Some(chip) = layout.size_chip {
            items.push(Item::Chip { chip, text_hash: 0 });
        }
        if let Some(chip) = layout.comment_chip {
            let text_hash = match chip.kind {
                ChipKind::Comment(i) => {
                    session.annotations().get(i).map_or(0, |a| hash(&a.comment))
                }
                _ => 0,
            };
            items.push(Item::Chip { chip, text_hash });
        }
        if let Some(t) = &layout.toolbar {
            items.push(Item::Toolbar {
                rect: t.rect,
                hovered: match hover {
                    Hit::Toolbar(b) => Some(b),
                    _ => None,
                },
                tool: session.tool(),
                style: session.style(),
                markers_hidden: session.markers_hidden(),
                popover: session.popover(),
            });
        }
        if let Some(p) = &layout.popover {
            items.push(Item::Popover {
                rect: p.rect,
                kind: p.kind,
                hovered: match hover {
                    Hit::Choice(c) => Some(c),
                    _ => None,
                },
                style: session.style(),
            });
        }
        if let Some(chip) = layout.tooltip {
            items.push(Item::Chip { chip, text_hash: 0 });
        }
        if let (Phase::Popup(p), Some(pl)) = (phase, &layout.popup) {
            items.push(Item::Popup {
                rect: pl.rect,
                index: p.index as u16,
                mode: p.mode,
                text_hash: hash(p.field.text()),
                caret: Caret {
                    caret: p.field.caret(),
                    selection: p.field.selection(),
                    visible: caret_on,
                },
                hovered: match hover {
                    Hit::PopupButton(b) => Some(b),
                    _ => None,
                },
            });
        }
    }

    /// Push the rectangles that differ between prev and this scene.
    pub fn diff(&self, prev: &Scene, layout: &Layout, damage: &mut Vec<Rect>) {
        let n = self.items.len().max(prev.items.len());
        for i in 0..n {
            match (prev.items.get(i), self.items.get(i)) {
                (Some(a), Some(b)) if a == b => {}
                (
                    Some(Item::Dim {
                        exclude: ea,
                        alpha: aa,
                    }),
                    Some(Item::Dim {
                        exclude: eb,
                        alpha: ab,
                    }),
                ) if aa == ab => {
                    let a = ea.unwrap_or_default();
                    let b = eb.unwrap_or_default();
                    push(damage, a.union(&b), layout);
                }
                (a, b) => {
                    let a = a.map(|a| a.bounds(layout));
                    let b = b.map(|b| b.bounds(layout));
                    if let Some(a) = a {
                        push(damage, a, layout);
                    }
                    if let Some(b) = b.filter(|b| Some(*b) != a) {
                        push(damage, b, layout);
                    }
                }
            }
        }
    }
}

/// The items the exported image shows, in paint order: areas with their
/// badges, drawings, then markers, each in creation order. No hover,
/// selection, caret or chrome.
pub fn export_items(session: &Session, layout: &Layout, items: &mut Vec<Item>) {
    items.clear();
    for (i, a) in session.annotations().iter().enumerate() {
        if let Target::Area(rect) = a.target {
            items.push(Item::Area {
                index: i as u16,
                rect,
                hovered: false,
            });
        }
    }
    for (i, d) in session.drawings().iter().enumerate() {
        let Some((stroke, bounds)) = drawn(d, i, layout) else {
            continue;
        };
        items.push(Item::Drawing {
            index: i as u16,
            stroke,
            style: d.style,
            text_hash: 0,
            caret: None,
            bounds,
        });
    }
    for (i, a) in session.annotations().iter().enumerate() {
        if let Target::Marker(center) = a.target {
            items.push(Item::Marker {
                index: i as u16,
                center,
                hot: false,
            });
        }
    }
}

fn push(damage: &mut Vec<Rect>, r: Rect, layout: &Layout) {
    let r = r.intersect(&layout.bounds);
    if !r.is_empty() {
        damage.push(r);
    }
}

fn editing(phase: &Phase, index: usize) -> bool {
    matches!(phase, Phase::Popup(p) if p.index == index)
}

/// A straight stroke, an arrow or a line, and the rect it paints.
fn straight(arrow: bool, from: Point, to: Point, style: &Style, s: f64) -> (Stroke, Rect) {
    if arrow {
        let bounds = drawing::arrow_bounds(from, to, style, s);
        (Stroke::Arrow { from, to }, bounds)
    } else {
        let bounds = drawing::line_bounds(from, to, style, s);
        (Stroke::Line { from, to }, bounds)
    }
}

/// Drawing i's stroke and the rect it paints, or None for a text the layout
/// has not placed. A text's rect is its box grown by its outline.
fn drawn(d: &Drawing, i: usize, layout: &Layout) -> Option<(Stroke, Rect)> {
    match d.shape {
        Shape::Arrow { from, to } => Some(straight(true, from, to, &d.style, layout.s)),
        Shape::Line { from, to } => Some(straight(false, from, to, &d.style, layout.s)),
        Shape::Text { at, .. } => {
            let b = layout.texts.get(i).copied().flatten()?;
            let grow = drawing::text_outline(&d.style, layout.s)
                .unwrap_or(0.0)
                .ceil() as i32
                + 2;
            Some((Stroke::Text { at }, b.rect.inflate(grow)))
        }
    }
}

fn selected_item(session: &Session, layout: &Layout, i: usize) -> Option<Item> {
    let d = session.drawings().get(i)?;
    match d.shape {
        Shape::Arrow { from, to } | Shape::Line { from, to } => {
            let r = layout.px(theme::HANDLE_RADIUS) + layout.px(theme::HANDLE_RING) + 2;
            let around = |p: Point| Rect::new(p.x - r, p.y - r, 2 * r + 1, 2 * r + 1);
            let stroke = if matches!(d.shape, Shape::Arrow { .. }) {
                Stroke::Arrow { from, to }
            } else {
                Stroke::Line { from, to }
            };
            Some(Item::Selected {
                stroke,
                bounds: around(from).union(&around(to)),
            })
        }
        Shape::Text { .. } => None,
    }
}

/// FNV-1a over the bytes: cheap, allocation free, and good enough to tell
/// one comment from its edit.
pub fn hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use crate::layout::Layout;
    use crate::platform::geom::Rect;
    use crate::render::text::Text;
    use crate::render::text::tests::fixture_text;
    use crate::scene::*;
    use crate::session::{Command, Output, PointerEvent};

    fn setup() -> (Session, Layout, Text) {
        let out = Output {
            logical: Rect::new(0, 0, 900, 560),
            width: 900,
            height: 560,
            s: 1.0,
            windows: Vec::new(),
        };
        let mut session = Session::new(vec![out]);
        let layout = Layout::new(0, 1.0, 900, 560, false);
        let text = fixture_text(&layout.faces.all());
        for (x, y, kind) in [(100.0, 80.0, 0), (700.0, 460.0, 1), (700.0, 460.0, 2)] {
            let ev = PointerEvent {
                output: 0,
                x,
                y,
                hit: Hit::Nothing,
                text_offset: None,
                shift: false,
            };
            session.apply(match kind {
                0 => Command::Press { ev, double: false },
                1 => Command::Motion(ev),
                _ => Command::Release(ev),
            });
        }
        (session, layout, text)
    }

    fn frame(session: &Session, layout: &mut Layout, text: &Text) -> Scene {
        layout.update(session, text);
        let mut scene = Scene::default();
        scene.build(session, layout, true);
        scene
    }

    fn motion(session: &mut Session, layout: &Layout, text: &Text, x: f64, y: f64) {
        let ev = layout.pointer_event(session, text, x, y, false);
        session.apply(Command::Motion(ev));
    }

    #[test]
    fn an_identical_scene_has_no_damage() {
        let (session, mut layout, text) = setup();
        let a = frame(&session, &mut layout, &text);
        let b = frame(&session, &mut layout, &text);
        let mut damage = Vec::new();
        b.diff(&a, &layout, &mut damage);
        assert!(damage.is_empty(), "{damage:?}");
    }

    #[test]
    fn hovering_a_toolbar_button_damages_only_the_toolbar_and_its_tooltip() {
        let (mut session, mut layout, text) = setup();
        let a = frame(&session, &mut layout, &text);
        let toolbar = layout.toolbar.clone().expect("a toolbar");
        let eye = toolbar.button(Button::Eye).expect("the eye");
        motion(
            &mut session,
            &layout,
            &text,
            f64::from(eye.x + 4),
            f64::from(eye.y + 4),
        );
        let b = frame(&session, &mut layout, &text);
        let mut damage = Vec::new();
        b.diff(&a, &layout, &mut damage);
        let tooltip = layout.tooltip.expect("a tooltip").rect;
        assert!(!damage.is_empty());
        for r in &damage {
            let inside = toolbar.rect.inflate(1).union(&tooltip);
            assert_eq!(
                r.intersect(&inside),
                *r,
                "{r:?} leaves the toolbar and tooltip"
            );
        }
    }

    #[test]
    fn a_dim_exclude_change_damages_the_union_of_both_rects() {
        let (_, layout, _) = setup();
        let a = Scene {
            items: vec![Item::Dim {
                exclude: Some(Rect::new(10, 10, 50, 50)),
                alpha: 64,
            }],
        };
        let b = Scene {
            items: vec![Item::Dim {
                exclude: Some(Rect::new(20, 30, 100, 40)),
                alpha: 64,
            }],
        };
        let mut damage = Vec::new();
        b.diff(&a, &layout, &mut damage);
        assert_eq!(damage, [Rect::new(10, 10, 110, 60)]);
        let c = Scene {
            items: vec![Item::Dim {
                exclude: Some(Rect::new(20, 30, 100, 40)),
                alpha: 115,
            }],
        };
        damage.clear();
        c.diff(&b, &layout, &mut damage);
        assert_eq!(damage, [layout.bounds], "an alpha change repaints all");
    }

    #[test]
    fn a_removed_item_damages_its_bounds() {
        let (_, layout, _) = setup();
        let marker = Item::Marker {
            index: 0,
            center: Point::new(200, 200),
            hot: false,
        };
        let a = Scene {
            items: vec![marker],
        };
        let b = Scene::default();
        let mut damage = Vec::new();
        b.diff(&a, &layout, &mut damage);
        assert_eq!(damage, [marker.bounds(&layout)]);
    }

    #[test]
    fn text_hashes_tell_an_edit_apart() {
        assert_ne!(hash("abc"), hash("abd"));
        assert_eq!(hash(""), hash(""));
    }
}
