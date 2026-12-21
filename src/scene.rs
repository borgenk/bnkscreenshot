//! The frame for one output as data: a list of items in paint order, built
//! from the session and the layout. Damage is the disjoint set of rectangles
//! that differ between the previous frame's items and the new ones, matched by
//! stable item identity.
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
        group: bool,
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

/// Maximum number of disjoint rects kept in a damage or stale list.
pub const MAX_DAMAGE: usize = 32;

/// Stack scratch capacity when subtracting existing rects from an incoming one.
const SUBTRACT_SCRATCH: usize = 32;

/// Unique identity for scene items that appear at most once per key in a
/// frame, so inserting or removing an earlier item does not shift later ones
/// in Scene::diff.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKey {
    Dim,
    SelectionOutline,
    HoverOutline,
    Area(u16),
    ProvisionalArea,
    Marquee,
    Drawing(u16),
    Selected,
    TextFrame(bool),
    Marker(u16),
    Chip(u8),
    DeleteText,
    KeyBar,
    Toolbar,
    Popover,
    Popup,
}

impl Item {
    /// The item's stable identity within a scene, or None for items matched by
    /// value (Item::Frame).
    fn key(&self) -> Option<ItemKey> {
        Some(match *self {
            Item::Dim { .. } => ItemKey::Dim,
            Item::SelectionOutline { .. } => ItemKey::SelectionOutline,
            Item::HoverOutline { .. } => ItemKey::HoverOutline,
            Item::Area { index, .. } => ItemKey::Area(index),
            Item::ProvisionalArea { .. } => ItemKey::ProvisionalArea,
            Item::Marquee { .. } => ItemKey::Marquee,
            Item::Drawing { index, .. } => ItemKey::Drawing(index),
            Item::Selected { .. } => ItemKey::Selected,
            Item::Frame {
                strong,
                group: false,
                ..
            } => ItemKey::TextFrame(strong),
            Item::Frame { group: true, .. } => return None,
            Item::Marker { index, .. } => ItemKey::Marker(index),
            Item::Chip { chip, .. } => ItemKey::Chip(match chip.kind {
                ChipKind::Size(..) => 0,
                ChipKind::Tooltip(..) => 1,
                ChipKind::Comment(..) => 2,
            }),
            Item::DeleteText { .. } => ItemKey::DeleteText,
            Item::KeyBar { .. } => ItemKey::KeyBar,
            Item::Toolbar { .. } => ItemKey::Toolbar,
            Item::Popover { .. } => ItemKey::Popover,
            Item::Popup { .. } => ItemKey::Popup,
        })
    }

    /// The pixels this item may touch.
    pub fn bounds(&self, layout: &Layout) -> Rect {
        match *self {
            Item::Dim { .. } => layout.bounds,
            Item::SelectionOutline { rect, grips } => {
                rect.inflate(selection_outline_pad(layout, grips))
            }
            Item::HoverOutline { rect } => rect,
            Item::Area { rect, .. } => rect.union(&badge_bounds(rect.x, rect.y, layout)),
            Item::ProvisionalArea { rect } => rect.inflate(1),
            Item::Marquee { rect } => rect,
            Item::Drawing { bounds, .. } | Item::Selected { bounds, .. } => bounds,
            Item::Marker { center, .. } => badge_bounds(center.x, center.y, layout),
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
                items.push(Item::Frame {
                    rect,
                    strong,
                    group: false,
                });
            }
        }
        for &rect in &layout.group_frames {
            items.push(Item::Frame {
                rect,
                strong: true,
                group: true,
            });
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

    /// Push the disjoint rectangles that differ between prev and this scene.
    pub fn diff(&self, prev: &Scene, layout: &Layout, damage: &mut Vec<Rect>) {
        for (i, a) in prev.items.iter().enumerate() {
            match a.key() {
                Some(key) => match find_by_key(&self.items, key, i) {
                    Some(b) if a == b => {}
                    Some(b) => diff_pair(a, b, layout, damage),
                    None => emit_item(a, layout, damage),
                },
                None => {
                    if count_item(&prev.items, a) != count_item(&self.items, a) {
                        emit_item(a, layout, damage);
                    }
                }
            }
        }
        for (i, b) in self.items.iter().enumerate() {
            match b.key() {
                Some(key) => {
                    if find_by_key(&prev.items, key, i).is_none() {
                        emit_item(b, layout, damage);
                    }
                }
                None => {
                    if count_item(&prev.items, b) != count_item(&self.items, b) {
                        emit_item(b, layout, damage);
                    }
                }
            }
        }
    }
}

/// Find the item with key in items, probing hint first so unshifted scenes
/// match in one step.
fn find_by_key(items: &[Item], key: ItemKey, hint: usize) -> Option<&Item> {
    if let Some(item) = items.get(hint)
        && item.key() == Some(key)
    {
        return Some(item);
    }
    items.iter().find(|item| item.key() == Some(key))
}

/// How many times target appears in items.
fn count_item(items: &[Item], target: &Item) -> usize {
    items.iter().filter(|&item| item == target).count()
}

fn selection_outline_pad(layout: &Layout, grips: bool) -> i32 {
    let outline = layout.px(1.0).max(1) + 1;
    if grips {
        let size = layout.px(theme::GRIP_SIZE).max(3);
        outline.max(size - size / 2 + 2)
    } else {
        outline
    }
}

fn badge_bounds(x: i32, y: i32, layout: &Layout) -> Rect {
    let r = layout.px(theme::MARKER_RADIUS_HOT) + 2;
    Rect::new(x - r, y - r, 2 * r + 1, 2 * r + 1)
}

/// Emit the pixels an added or removed item touches. Hollow borders emit only
/// their four edge strips; filled items emit their full bounds.
fn emit_item(item: &Item, layout: &Layout, damage: &mut Vec<Rect>) {
    match *item {
        Item::SelectionOutline { rect, grips } => {
            let pad = selection_outline_pad(layout, grips);
            push_border(damage, rect.inflate(pad), rect.inflate(-pad), layout);
        }
        Item::HoverOutline { rect } => {
            let w = layout.px(theme::HOVER_OUTLINE_WIDTH).max(1);
            push_border(damage, rect, rect.inflate(-w), layout);
        }
        Item::Frame { rect, .. } => {
            let inset = layout.px(theme::FRAME_RADIUS) + layout.px(1.0).max(1) + 2;
            push_border(damage, rect, rect.inflate(-inset), layout);
        }
        _ => push(damage, item.bounds(layout), layout),
    }
}

/// Emit the minimal pixels that changed between two versions of the same item.
fn diff_pair(a: &Item, b: &Item, layout: &Layout, damage: &mut Vec<Rect>) {
    match (*a, *b) {
        (
            Item::Dim {
                exclude: ea,
                alpha: aa,
            },
            Item::Dim {
                exclude: eb,
                alpha: ab,
            },
        ) if aa == ab => {
            let ra = ea.map_or(Rect::default(), |r| r.intersect(&layout.bounds));
            let rb = eb.map_or(Rect::default(), |r| r.intersect(&layout.bounds));
            push_symmetric_diff(damage, ra, rb, layout);
        }
        (Item::Dim { .. }, Item::Dim { .. }) => {
            push(damage, layout.bounds, layout);
        }
        (Item::Area { rect: ra, .. }, Item::Area { rect: rb, .. }) if ra == rb => {
            push(damage, badge_bounds(ra.x, ra.y, layout), layout);
        }
        (Item::Area { rect: ra, .. }, Item::Area { rect: rb, .. }) => {
            let w = layout.px(theme::AREA_STROKE).max(1);
            push_symmetric_diff(damage, ra, rb, layout);
            push_border(damage, ra, ra.inflate(-w), layout);
            push_border(damage, rb, rb.inflate(-w), layout);
            push(damage, badge_bounds(ra.x, ra.y, layout), layout);
            push(damage, badge_bounds(rb.x, rb.y, layout), layout);
        }
        (Item::ProvisionalArea { rect: ra }, Item::ProvisionalArea { rect: rb }) => {
            let w = layout.px(theme::AREA_STROKE).max(1) + 1;
            push_symmetric_diff(damage, ra, rb, layout);
            push_border(damage, ra.inflate(1), ra.inflate(-w), layout);
            push_border(damage, rb.inflate(1), rb.inflate(-w), layout);
        }
        (Item::Marquee { rect: ra }, Item::Marquee { rect: rb }) => {
            let w = layout.px(1.0).max(1);
            push_symmetric_diff(damage, ra, rb, layout);
            push_border(damage, ra, ra.inflate(-w), layout);
            push_border(damage, rb, rb.inflate(-w), layout);
        }
        _ => {
            emit_item(a, layout, damage);
            emit_item(b, layout, damage);
        }
    }
}

fn push_symmetric_diff(damage: &mut Vec<Rect>, a: Rect, b: Rect, layout: &Layout) {
    for r in a.subtract(&b) {
        push(damage, r, layout);
    }
    for r in b.subtract(&a) {
        push(damage, r, layout);
    }
}

fn push_border(damage: &mut Vec<Rect>, outer: Rect, inner: Rect, layout: &Layout) {
    for r in outer.subtract(&inner) {
        push(damage, r, layout);
    }
}

/// Add rect into a list of pairwise-disjoint non-empty rects, coalescing
/// edge-adjacent neighbors and keeping the length at most cap without
/// allocating beyond cap + 1 entries.
pub fn region_add(region: &mut Vec<Rect>, rect: Rect, cap: usize) {
    if rect.is_empty() || cap == 0 {
        return;
    }
    if region.iter().any(|e| e.contains_rect(&rect)) {
        return;
    }
    region.retain(|e| !rect.contains_rect(e));

    let mut pending = [Rect::default(); SUBTRACT_SCRATCH];
    pending[0] = rect;
    let mut pending_len = 1usize;
    let mut next = [Rect::default(); SUBTRACT_SCRATCH];
    let mut overflow = false;

    for &existing in region.iter() {
        let mut next_len = 0usize;
        for &p in pending.get(..pending_len).unwrap_or(&[]) {
            if !p.intersects(&existing) {
                if let Some(slot) = next.get_mut(next_len) {
                    *slot = p;
                    next_len += 1;
                } else {
                    overflow = true;
                    break;
                }
            } else {
                for piece in p.subtract(&existing) {
                    if piece.is_empty() {
                        continue;
                    }
                    if let Some(slot) = next.get_mut(next_len) {
                        *slot = piece;
                        next_len += 1;
                    } else {
                        overflow = true;
                        break;
                    }
                }
            }
            if overflow {
                break;
            }
        }
        if overflow {
            break;
        }
        if let (Some(dst), Some(src)) = (pending.get_mut(..next_len), next.get(..next_len)) {
            dst.copy_from_slice(src);
        }
        pending_len = next_len;
        if pending_len == 0 {
            return;
        }
    }

    if overflow {
        absorb(region, rect);
        while region.len() > cap {
            merge_closest_pair(region);
        }
        return;
    }

    let mut merged = false;
    for &piece in pending.get(..pending_len).unwrap_or(&[]) {
        if merged {
            if region.iter().any(|e| e.contains_rect(&piece)) {
                continue;
            }
            absorb(region, piece);
        } else {
            push_coalesced(region, piece);
        }
        while region.len() > cap {
            merge_closest_pair(region);
            merged = true;
        }
    }
}

/// Insert a rect that does not intersect any entry in region, merging with
/// any neighbor that shares an exact full edge.
fn push_coalesced(region: &mut Vec<Rect>, mut r: Rect) {
    loop {
        let Some(i) = region.iter().position(|e| shares_edge(*e, r)) else {
            region.push(r);
            return;
        };
        if let Some(e) = region.get(i).copied() {
            r = r.union(&e);
            region.swap_remove(i);
        }
    }
}

/// Whether two disjoint rects share an entire horizontal or vertical edge, so
/// their union adds no area.
fn shares_edge(a: Rect, b: Rect) -> bool {
    (a.y == b.y && a.h == b.h && (a.right() == b.x || b.right() == a.x))
        || (a.x == b.x && a.w == b.w && (a.bottom() == b.y || b.bottom() == a.y))
}

/// Union merged with every intersecting rect in region until disjoint, then
/// insert it.
fn absorb(region: &mut Vec<Rect>, mut merged: Rect) {
    loop {
        let mut changed = false;
        let mut k = 0;
        while k < region.len() {
            if region.get(k).is_some_and(|e| e.intersects(&merged)) {
                if let Some(e) = region.get(k).copied() {
                    merged = merged.union(&e);
                }
                region.swap_remove(k);
                changed = true;
            } else {
                k += 1;
            }
        }
        if !changed {
            break;
        }
    }
    push_coalesced(region, merged);
}

/// Merge the pair of rects whose bounding box adds the least extra area, then
/// absorb any rect overlapping that union so region stays disjoint and shorter.
fn merge_closest_pair(region: &mut Vec<Rect>) {
    let n = region.len();
    if n < 2 {
        return;
    }
    let mut best = (0usize, 1usize);
    let mut best_waste = u64::MAX;
    for i in 0..n {
        let Some(&a) = region.get(i) else {
            continue;
        };
        let area_a = rect_area(a);
        for j in (i + 1)..n {
            let Some(&b) = region.get(j) else {
                continue;
            };
            let waste = rect_area(a.union(&b)).saturating_sub(area_a + rect_area(b));
            if waste < best_waste {
                best_waste = waste;
                best = (i, j);
                if waste == 0 {
                    break;
                }
            }
        }
        if best_waste == 0 {
            break;
        }
    }
    let (i, j) = best;
    let (Some(&a), Some(&b)) = (region.get(i), region.get(j)) else {
        return;
    };
    region.swap_remove(j);
    region.swap_remove(i);
    absorb(region, a.union(&b));
}

fn rect_area(r: Rect) -> u64 {
    if r.is_empty() {
        0
    } else {
        (r.w as u64) * (r.h as u64)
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
        region_add(damage, r, MAX_DAMAGE);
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
    use crate::session::{Clicks, Command, Output, PointerEvent};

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
                0 => Command::Press {
                    ev,
                    clicks: Clicks::Single,
                },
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

    fn assert_disjoint(rects: &[Rect]) {
        for i in 0..rects.len() {
            assert!(!rects[i].is_empty(), "empty rect at {i}");
            for j in (i + 1)..rects.len() {
                assert!(
                    !rects[i].intersects(&rects[j]),
                    "rects overlap: {:?} and {:?}",
                    rects[i],
                    rects[j]
                );
            }
        }
    }

    #[test]
    fn a_dim_exclude_change_damages_only_the_symmetric_difference() {
        let (_, layout, _) = setup();
        let ra = Rect::new(10, 10, 50, 50);
        let rb = Rect::new(20, 30, 100, 40);
        let a = Scene {
            items: vec![Item::Dim {
                exclude: Some(ra),
                alpha: 64,
            }],
        };
        let b = Scene {
            items: vec![Item::Dim {
                exclude: Some(rb),
                alpha: 64,
            }],
        };
        let mut damage = Vec::new();
        b.diff(&a, &layout, &mut damage);
        assert_disjoint(&damage);
        for y in 0..80 {
            for x in 0..130 {
                let want = ra.contains(x, y) != rb.contains(x, y);
                let got = damage.iter().any(|r| r.contains(x, y));
                assert_eq!(got, want, "at ({x},{y}): {damage:?}");
            }
        }
        let c = Scene {
            items: vec![Item::Dim {
                exclude: Some(rb),
                alpha: 115,
            }],
        };
        damage.clear();
        c.diff(&b, &layout, &mut damage);
        assert_eq!(damage, [layout.bounds], "an alpha change repaints all");
    }

    #[test]
    fn hollow_borders_and_area_hover_leave_interiors_undamaged() {
        let (_, layout, _) = setup();
        // Resizing SelectionOutline skips the interior of the selection.
        let a = Scene {
            items: vec![Item::SelectionOutline {
                rect: Rect::new(100, 100, 500, 300),
                grips: true,
            }],
        };
        let b = Scene {
            items: vec![Item::SelectionOutline {
                rect: Rect::new(100, 100, 510, 305),
                grips: true,
            }],
        };
        let mut damage = Vec::new();
        b.diff(&a, &layout, &mut damage);
        assert_disjoint(&damage);
        assert!(
            damage.iter().all(|r| !r.contains(350, 250)),
            "selection interior should stay undamaged: {damage:?}"
        );

        // Hovering an Area damages only its corner badge, not its body.
        let area_a = Scene {
            items: vec![Item::Area {
                index: 0,
                rect: Rect::new(150, 150, 400, 250),
                hovered: false,
            }],
        };
        let area_b = Scene {
            items: vec![Item::Area {
                index: 0,
                rect: Rect::new(150, 150, 400, 250),
                hovered: true,
            }],
        };
        damage.clear();
        area_b.diff(&area_a, &layout, &mut damage);
        assert_eq!(damage, [badge_bounds(150, 150, &layout)]);

        // Growing a Marquee leaves the overlap interior undamaged.
        let ma = Scene {
            items: vec![Item::Marquee {
                rect: Rect::new(100, 100, 400, 250),
            }],
        };
        let mb = Scene {
            items: vec![Item::Marquee {
                rect: Rect::new(100, 100, 420, 260),
            }],
        };
        damage.clear();
        mb.diff(&ma, &layout, &mut damage);
        assert_disjoint(&damage);
        assert!(
            damage.iter().all(|r| !r.contains(250, 200)),
            "marquee overlap interior should stay undamaged: {damage:?}"
        );
    }

    #[test]
    fn inserting_a_frame_mid_list_does_not_damage_later_items() {
        let (_, layout, _) = setup();
        let marker = Item::Marker {
            index: 0,
            center: Point::new(700, 400),
            hot: false,
        };
        let frame_item = Item::Frame {
            rect: Rect::new(120, 120, 120, 40),
            strong: false,
            group: false,
        };
        let a = Scene {
            items: vec![marker],
        };
        let b = Scene {
            items: vec![frame_item, marker],
        };
        let mut damage = Vec::new();
        b.diff(&a, &layout, &mut damage);
        assert_disjoint(&damage);
        let marker_bounds = marker.bounds(&layout);
        assert!(
            damage.iter().all(|r| !r.intersects(&marker_bounds)),
            "unchanged marker should not be damaged: {damage:?}"
        );

        // Removing one copy of a duplicate group frame still damages its border.
        let dup = Item::Frame {
            rect: Rect::new(120, 120, 100, 60),
            strong: true,
            group: true,
        };
        let two = Scene {
            items: vec![dup, dup],
        };
        let one = Scene { items: vec![dup] };
        damage.clear();
        one.diff(&two, &layout, &mut damage);
        assert!(
            !damage.is_empty(),
            "duplicate frame count change must damage"
        );

        // Moving a frame from selected text to group across a hovered text frame
        // damages the frame so z-order updates cleanly.
        let text_cur = Item::Frame {
            rect: Rect::new(100, 100, 80, 30),
            strong: true,
            group: false,
        };
        let text_hov = Item::Frame {
            rect: Rect::new(110, 105, 80, 30),
            strong: false,
            group: false,
        };
        let grouped = Item::Frame {
            rect: Rect::new(100, 100, 80, 30),
            strong: true,
            group: true,
        };
        let before = Scene {
            items: vec![text_cur, text_hov],
        };
        let after = Scene {
            items: vec![text_hov, grouped],
        };
        damage.clear();
        after.diff(&before, &layout, &mut damage);
        assert!(!damage.is_empty(), "frame slot change must damage");
    }

    #[test]
    fn region_add_stays_disjoint_coalesces_and_respects_cap() {
        // Adjacent strips sharing an edge coalesce into one rect.
        let mut region = Vec::with_capacity(MAX_DAMAGE + 1);
        region_add(&mut region, Rect::new(10, 10, 20, 50), MAX_DAMAGE);
        region_add(&mut region, Rect::new(30, 10, 15, 50), MAX_DAMAGE);
        assert_eq!(region, [Rect::new(10, 10, 35, 50)]);

        // A mid-pending cap merge cannot leave later pending pieces overlapping.
        let mut region = vec![
            Rect::new(10, 10, 10, 10),
            Rect::new(30, 10, 10, 10),
            Rect::new(20, 15, 10, 5),
        ];
        region_add(&mut region, Rect::new(15, 0, 20, 15), 3);
        assert!(region.len() <= 3);
        assert_disjoint(&region);

        // Deterministic stress across many random overlapping rectangles.
        let mut state = 0x9e37_79b9_u32;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        for cap in [3usize, 8, MAX_DAMAGE] {
            for _ in 0..40 {
                let mut region = Vec::with_capacity(cap + 1);
                let mut added = Vec::with_capacity(60);
                for _ in 0..60 {
                    let x = (next() % 100) as i32;
                    let y = (next() % 100) as i32;
                    let w = (next() % 35 + 1) as i32;
                    let h = (next() % 35 + 1) as i32;
                    let r = Rect::new(x, y, w, h);
                    added.push(r);
                    region_add(&mut region, r, cap);
                    assert!(region.len() <= cap, "cap {cap}: len {}", region.len());
                    assert_disjoint(&region);
                }
                assert_eq!(region.capacity(), cap + 1, "no reallocation past cap + 1");
                for r in &added {
                    // Sample corners and center of every added rect.
                    for (px, py) in [
                        (r.x, r.y),
                        (r.right() - 1, r.y),
                        (r.x, r.bottom() - 1),
                        (r.right() - 1, r.bottom() - 1),
                        (r.x + r.w / 2, r.y + r.h / 2),
                    ] {
                        assert!(
                            region.iter().any(|e| e.contains(px, py)),
                            "missed pixel ({px},{py}) from {r:?}"
                        );
                    }
                }
            }
        }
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
