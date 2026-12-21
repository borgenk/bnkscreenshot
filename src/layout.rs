//! Where the overlay's chrome and text sit on one output, and what is under a
//! point. The painter draws from this layout and the hit test reads the same
//! rectangles, so a click lands where a thing is drawn by construction.
//!
//! A Layout is kept per output and updated in place every frame; once its
//! buffers have grown, an update allocates nothing.

use std::fmt::Write;
use std::ops::Range;

use crate::drawing::{self, center};
use crate::platform::fontconfig::Weight;
use crate::platform::freetype::FaceKey;
use crate::platform::geom::{Point, Rect, logical_to_device};
use crate::render::text::Text;
use crate::session::{
    Button, Choice, End, Grip, Hit, Phase, Placed, PointerEvent, PopoverKind, PopupButton,
    PopupMode, Session, Shape, Target,
};
use crate::style::{Size, Swatch, Tool};
use crate::theme;

/// The faces the overlay draws with at one output's scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Faces {
    pub bar: FaceKey,
    /// Key names on the key bar's caps.
    pub key: FaceKey,
    pub size: FaceKey,
    pub chip: FaceKey,
    pub marker: FaceKey,
    pub title: FaceKey,
    pub field: FaceKey,
    pub button: FaceKey,
    pub primary: FaceKey,
    /// Drawn text, by size step.
    pub text: [FaceKey; 4],
}

impl Faces {
    pub fn at(s: f64) -> Self {
        let key = |px: f64, weight| FaceKey {
            size: (px * s).round().max(1.0) as u32,
            weight,
        };
        Faces {
            bar: key(theme::BAR_PX, Weight::Regular),
            key: key(theme::KEY_PX, Weight::Medium),
            size: key(theme::SIZE_PX, Weight::Medium),
            chip: key(theme::CHIP_PX, Weight::Regular),
            marker: key(theme::MARKER_PX, Weight::Medium),
            title: key(theme::POPUP_TITLE_PX, Weight::Regular),
            field: key(theme::FIELD_PX, Weight::Regular),
            button: key(theme::BUTTON_PX, Weight::Regular),
            primary: key(theme::BUTTON_PX, Weight::Medium),
            text: Size::ALL.map(|size| key(size.text_px(), Weight::Bold)),
        }
    }

    pub fn all(&self) -> Vec<FaceKey> {
        let mut keys = vec![
            self.bar,
            self.key,
            self.size,
            self.chip,
            self.marker,
            self.title,
            self.field,
            self.button,
            self.primary,
        ];
        keys.extend(self.text);
        keys
    }

    pub fn text(&self, size: Size) -> FaceKey {
        self.text.get(size.index()).copied().unwrap_or(self.field)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipKind {
    Size(i32, i32),
    Tooltip(Button),
    /// The hover preview of an annotation's comment.
    Comment(usize),
}

/// A chip holding one line of text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chip {
    pub kind: ChipKind,
    pub rect: Rect,
    pub face: FaceKey,
    pub text_x: f32,
    pub baseline: i32,
}

/// One run of text placed on a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Label {
    pub text: &'static str,
    pub face: FaceKey,
    pub x: f32,
    pub baseline: i32,
}

/// The bar centered at the top of an output while selecting: each key that
/// works there, with what it does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyBar {
    pub rect: Rect,
    /// Each key's cap, its name on the cap, and what it does. The first is
    /// the windows key, shown only when there is window data.
    pub keys: [Option<(Rect, Label, Label)>; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Toolbar {
    pub rect: Rect,
    pub buttons: [(Button, Rect); 14],
    pub separators: [Rect; 3],
}

impl Toolbar {
    pub fn button(&self, b: Button) -> Option<Rect> {
        self.buttons.iter().find(|(x, _)| *x == b).map(|(_, r)| *r)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Popover {
    pub kind: PopoverKind,
    pub rect: Rect,
    slots: [(Choice, Rect); 8],
    len: usize,
}

impl Popover {
    pub fn slots(&self) -> &[(Choice, Rect)] {
        self.slots.get(..self.len).unwrap_or(&[])
    }
}

/// One button in the popup's row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupButtonLayout {
    pub button: PopupButton,
    pub label: &'static str,
    pub rect: Rect,
    pub face: FaceKey,
    pub text_x: f32,
    pub baseline: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PopupLayout {
    pub rect: Rect,
    pub title_x: f32,
    pub title_baseline: i32,
    pub title_width: f32,
    pub field: Rect,
    /// The text area inside the field's padding.
    pub text: Rect,
    pub line_height: i32,
    /// The baseline offset from a line's top.
    pub baseline: i32,
    /// The field text's lines as byte ranges.
    pub lines: Vec<Range<usize>>,
    /// The first line shown: the field shows at most FIELD_MAX_LINES and
    /// keeps the caret's line in view.
    pub first: usize,
    pub buttons: [Option<PopupButtonLayout>; 3],
}

impl PopupLayout {
    pub fn line_of(&self, offset: usize) -> usize {
        line_of(&self.lines, offset)
    }
}

/// The line holding byte offset. An offset at a wrap belongs to the line it
/// starts; the text's end belongs to the last line.
pub fn line_of(lines: &[Range<usize>], offset: usize) -> usize {
    lines
        .iter()
        .position(|r| offset < r.end)
        .unwrap_or(lines.len().saturating_sub(1))
}

/// A text drawing's box: its top-left is the drawing's point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextBox {
    pub rect: Rect,
    pub face: FaceKey,
    pub baseline: i32,
}

pub struct Layout {
    pub output: usize,
    pub s: f64,
    pub faces: Faces,
    pub bounds: Rect,
    pub key_bar: Option<KeyBar>,
    pub size_chip: Option<Chip>,
    pub tooltip: Option<Chip>,
    pub comment_chip: Option<Chip>,
    pub toolbar: Option<Toolbar>,
    pub popover: Option<Popover>,
    pub popup: Option<PopupLayout>,
    /// The delete button of the hovered text: its drawing index and the
    /// square around its circle.
    pub delete_text: Option<(usize, Rect)>,
    /// The frames shown around texts: the selected or edited one, then the
    /// one under the pointer.
    pub text_frames: [Option<Rect>; 2],
    /// The frame around each grouped thing, and around what a rubber band
    /// being dragged would pick.
    pub group_frames: Vec<Rect>,
    /// Text drawings' boxes, by drawing index; None for strokes.
    pub texts: Vec<Option<TextBox>>,
    /// The size chip's label, formatted in place.
    pub size_label: String,
    /// The popup title, formatted in place.
    pub title: String,
    has_windows: bool,
    popup_lines: Vec<Range<usize>>,
}

impl Layout {
    pub fn new(output: usize, s: f64, width: i32, height: i32, has_windows: bool) -> Self {
        Self {
            output,
            s,
            faces: Faces::at(s),
            bounds: Rect::new(0, 0, width, height),
            key_bar: None,
            size_chip: None,
            tooltip: None,
            comment_chip: None,
            toolbar: None,
            popover: None,
            popup: None,
            delete_text: None,
            text_frames: [None; 2],
            group_frames: Vec::new(),
            texts: Vec::new(),
            size_label: String::new(),
            title: String::new(),
            has_windows,
            popup_lines: Vec::new(),
        }
    }

    pub fn px(&self, logical: f64) -> i32 {
        logical_to_device(logical, self.s)
    }

    /// Whether a point is on the band along the frame of the text with box
    /// text, which moves the text: the reach to either side of the frame's
    /// line.
    fn on_text_edge(&self, text: Rect, px: i32, py: i32) -> bool {
        let frame = self.text_frame(text);
        let reach = self.px(theme::TEXT_EDGE_REACH);
        let line = self.px(1.0).max(1);
        frame.inflate(reach).contains(px, py) && !frame.inflate(-reach - line).contains(px, py)
    }

    /// The frame drawn around an edited, selected or hovered text; the
    /// hovered text's delete button sits on its top-right corner.
    pub fn text_frame(&self, text: Rect) -> Rect {
        text.inflate(self.px(theme::TEXT_FRAME_GAP) + self.px(1.0).max(1))
    }

    fn pxf(&self, logical: f64) -> f32 {
        (logical * self.s) as f32
    }

    /// Recompute everything from the session.
    pub fn update(&mut self, session: &Session, text: &Text) {
        self.key_bar = None;
        self.size_chip = None;
        self.tooltip = None;
        self.comment_chip = None;
        self.toolbar = None;
        self.popover = None;
        if let Some(p) = self.popup.take() {
            self.popup_lines = p.lines;
        }
        self.texts.clear();
        self.delete_text = None;
        self.text_frames = [None; 2];
        self.group_frames.clear();

        let phase = session.phase();
        if *phase == Phase::Selecting {
            if !session.dragging_selection() {
                self.key_bar = Some(self.key_bar_at(text));
            }
            if let Some(crate::session::Provisional::Select { output, rect }) =
                session.provisional()
                && output == self.output
                && !rect.is_empty()
            {
                self.size_chip = Some(self.size_chip(text, rect, None));
            }
            return;
        }

        let Some(sel) = session.selection() else {
            return;
        };
        if sel.output != self.output {
            return;
        }
        self.layout_texts(session, text);
        let current = match phase {
            Phase::Text(edit) => Some(edit.index),
            _ => session.selected(),
        };
        let hovered = match (phase, session.hover()) {
            (Phase::Annotating, Hit::Drawing(i) | Hit::TextEdge(i) | Hit::DeleteText(i)) => Some(i),
            _ => None,
        };
        // A grouped text has its group frame; the hover adds no second one.
        let hover_frame = hovered.filter(|&i| !session.in_group(Placed::Drawing(i)));
        let frame_of = |i: Option<usize>| {
            let b = self.texts.get(i?).copied().flatten()?;
            Some(self.text_frame(b.rect))
        };
        let frames = [
            frame_of(current),
            frame_of(hover_frame.filter(|&i| Some(i) != current)),
        ];
        let delete = hovered.and_then(|i| {
            let frame = frame_of(Some(i))?;
            let r = self.px(theme::DELETE_RADIUS);
            Some((i, Rect::new(frame.right() - r, frame.y - r, 2 * r, 2 * r)))
        });
        self.text_frames = frames;
        self.delete_text = delete;
        self.layout_group_frames(session, current);

        let toolbar = self.toolbar_at(sel.rect);
        self.size_chip = Some(self.size_chip(text, sel.rect, Some(toolbar.rect)));
        if let Some(kind) = session.popover() {
            self.popover = Some(self.popover_for(kind, &toolbar));
        }
        if let Hit::Toolbar(b) = session.hover()
            && self.popover.is_none()
            && !matches!(phase, Phase::Popup(_))
        {
            let label = tooltip(b, session);
            if let Some(r) = toolbar.button(b) {
                let above = (r.x + r.w / 2, toolbar.rect.y - self.px(theme::TOOLTIP_GAP));
                self.tooltip = Some(self.chip(
                    text,
                    ChipKind::Tooltip(b),
                    self.faces.chip,
                    label,
                    theme::CHIP_PAD,
                    above,
                ));
            }
        }
        self.toolbar = Some(toolbar);

        if let Phase::Popup(_) = phase {
            self.popup = Some(self.popup_for(session, text));
        } else if *phase == Phase::Annotating && !session.markers_hidden() {
            let hovered = match session.hover() {
                Hit::Annotation(i) => Some(i),
                _ => None,
            };
            if let Some(i) = hovered
                && let Some(a) = session.annotations().get(i)
                && !a.comment.trim().is_empty()
            {
                let c = a.badge_center();
                let radius = self.px(theme::MARKER_RADIUS_HOT);
                let above = (c.x, c.y - radius - self.px(theme::CHIP_GAP));
                let (preview, cut) = comment_preview(&a.comment);
                let mut width = text.measure(self.faces.chip, preview);
                if cut {
                    width += text.measure(self.faces.chip, ELLIPSIS);
                }
                self.comment_chip = Some(self.chip_of_width(
                    text,
                    ChipKind::Comment(i),
                    self.faces.chip,
                    width,
                    theme::CHIP_PAD,
                    above,
                ));
            }
        }
    }

    /// The frames around grouped things: a marker's disc, an area's rect
    /// with the badge on its corner and a stroke's pixels, each with a gap,
    /// and a text's frame. The text being edited or selected already has its
    /// frame and gets no second one.
    fn layout_group_frames(&mut self, session: &Session, current: Option<usize>) {
        let gap = self.px(theme::GROUP_FRAME_GAP);
        if !session.markers_hidden() {
            let r = self.px(theme::MARKER_RADIUS_HOT);
            let disc = |c: Point| Rect::new(c.x - r, c.y - r, 2 * r + 1, 2 * r + 1);
            for (i, a) in session.annotations().iter().enumerate() {
                if !session.in_group(Placed::Annotation(i)) {
                    continue;
                }
                let drawn = match a.target {
                    Target::Marker(c) => disc(c),
                    Target::Area(rect) => rect.union(&disc(Point::new(rect.x, rect.y))),
                };
                self.group_frames.push(drawn.inflate(gap));
            }
        }
        for (i, d) in session.drawings().iter().enumerate() {
            if current == Some(i) || !session.in_group(Placed::Drawing(i)) {
                continue;
            }
            let frame = match d.shape {
                Shape::Arrow { from, to } => {
                    drawing::arrow_bounds(from, to, &d.style, self.s).inflate(gap)
                }
                Shape::Line { from, to } => {
                    drawing::line_bounds(from, to, &d.style, self.s).inflate(gap)
                }
                Shape::Text { .. } => match self.texts.get(i).copied().flatten() {
                    Some(b) => self.text_frame(b.rect),
                    None => continue,
                },
            };
            self.group_frames.push(frame);
        }
    }

    fn layout_texts(&mut self, session: &Session, text: &Text) {
        for d in session.drawings() {
            let Shape::Text { at, text: s } = &d.shape else {
                self.texts.push(None);
                continue;
            };
            let face = self.faces.text(d.style.size);
            let m = text.metrics(face);
            let w = text.measure(face, s).ceil() as i32;
            // An empty text being typed still has room for its caret.
            let w = w.max(self.px(theme::CARET_WIDTH).max(1));
            self.texts.push(Some(TextBox {
                rect: Rect::new(at.x, at.y, w, m.line_height),
                face,
                baseline: at.y + m.baseline,
            }));
        }
    }

    /// The size chip above the rect's top-left corner, or inside that corner
    /// when there is no room above or the toolbar is there.
    fn size_chip(&mut self, text: &Text, rect: Rect, toolbar: Option<Rect>) -> Chip {
        self.size_label.clear();
        let _ = write!(self.size_label, "{} \u{d7} {}", rect.w, rect.h);
        let face = self.faces.size;
        let (pv, ph) = (self.px(theme::SIZE_PAD.0), self.px(theme::SIZE_PAD.1));
        let m = text.metrics(face);
        let w = text.measure(face, &self.size_label).ceil() as i32 + 2 * ph;
        let h = m.line_height + 2 * pv;
        let gap = self.px(theme::SIZE_GAP);
        let fit_x = |x: i32| x.min(self.bounds.right() - w).max(self.bounds.x);
        let mut r = Rect::new(fit_x(rect.x), rect.y - gap - h, w, h);
        if r.y < self.bounds.y || toolbar.is_some_and(|t| t.intersects(&r)) {
            let y = (rect.y + gap)
                .min(self.bounds.bottom() - h)
                .max(self.bounds.y);
            r = Rect::new(fit_x(rect.x + gap), y, w, h);
        }
        Chip {
            kind: ChipKind::Size(rect.w, rect.h),
            rect: r,
            face,
            text_x: (r.x + ph) as f32,
            baseline: r.y + pv + m.baseline,
        }
    }

    /// A chip centered on above.0 with its bottom at above.1, kept inside
    /// the output.
    fn chip(
        &self,
        text: &Text,
        kind: ChipKind,
        face: FaceKey,
        label: &str,
        pad: (f64, f64),
        above: (i32, i32),
    ) -> Chip {
        let width = text.measure(face, label);
        self.chip_of_width(text, kind, face, width, pad, above)
    }

    fn chip_of_width(
        &self,
        text: &Text,
        kind: ChipKind,
        face: FaceKey,
        text_width: f32,
        pad: (f64, f64),
        (cx, bottom): (i32, i32),
    ) -> Chip {
        let (pv, ph) = (self.px(pad.0), self.px(pad.1));
        let m = text.metrics(face);
        let w = text_width.ceil() as i32 + 2 * ph;
        let h = m.line_height + 2 * pv;
        let (x, y) = (cx - w / 2, bottom - h);
        let margin = self.px(theme::EDGE_MARGIN);
        let x = x.clamp(margin, (self.bounds.right() - margin - w).max(margin));
        let y = y.clamp(margin, (self.bounds.bottom() - margin - h).max(margin));
        let r = Rect::new(x, y, w, h);
        Chip {
            kind,
            rect: r,
            face,
            text_x: (r.x + ph) as f32,
            baseline: r.y + pv + m.baseline,
        }
    }

    /// The key bar, centered at the top of the output and kept inside it.
    /// Its keys are measured first, then placed left to right.
    fn key_bar_at(&self, text: &Text) -> KeyBar {
        let (bar_face, key_face) = (self.faces.bar, self.faces.key);
        let measure = |face, s| text.measure(face, s).ceil() as i32;
        let gap = self.px(theme::BAR_GAP);
        let key_pad = self.px(theme::KEY_PAD);
        let key_gap = self.px(theme::KEY_GAP);
        let key_h = self.px(theme::KEY_HEIGHT);
        let height = self.px(theme::BAR_HEIGHT);
        // The first cap sits as far in from the left as from the top.
        let start = (height - key_h) / 2;

        let windows = self.has_windows.then_some(theme::BAR_WINDOWS_KEY);
        let [enter, esc] = theme::BAR_KEYS;
        let keys = [windows, Some(enter), Some(esc)].map(|key| {
            key.map(|(name, what)| {
                let cap_w = measure(key_face, name) + 2 * key_pad;
                (name, what, cap_w, measure(bar_face, what))
            })
        });
        let keys_w: i32 = keys
            .iter()
            .flatten()
            .map(|k| gap + k.2 + key_gap + k.3)
            .sum();
        // Gaps go between keys only.
        let width = start + keys_w - gap + self.px(theme::BAR_END);

        let margin = self.px(theme::EDGE_MARGIN);
        let x = (self.bounds.x + (self.bounds.w - width) / 2).clamp(
            self.bounds.x + margin,
            (self.bounds.right() - margin - width).max(self.bounds.x + margin),
        );
        let rect = Rect::new(x, self.bounds.y + self.px(theme::BAR_TOP), width, height);
        let label = |s: &'static str, face: FaceKey, x: i32, row: Rect| {
            let m = text.metrics(face);
            Label {
                text: s,
                face,
                x: x as f32,
                baseline: row.y + (row.h - m.line_height) / 2 + m.baseline,
            }
        };
        let mut x = rect.x + start - gap;
        let keys = keys.map(|key| {
            key.map(|(name, what, cap_w, what_w)| {
                x += gap;
                let cap = Rect::new(x, rect.y + (height - key_h) / 2, cap_w, key_h);
                x += cap_w + key_gap;
                let caption = label(what, bar_face, x, rect);
                x += what_w;
                (cap, label(name, key_face, cap.x + key_pad, cap), caption)
            })
        });
        KeyBar { rect, keys }
    }

    /// The toolbar centered under the selection, or over it when there is no
    /// room below, or inside its bottom edge when there is room for neither.
    /// It stays inside the output.
    pub fn toolbar_at(&self, selection: Rect) -> Toolbar {
        let button = self.px(theme::TOOL_BUTTON);
        let gap = self.px(theme::TOOL_GAP);
        let pad = self.px(theme::TOOL_PAD);
        let sep_margin = self.px(theme::SEPARATOR_MARGIN);
        let sep_w = self.px(1.0).max(1);
        let groups: [&[Button]; 4] = [
            &[
                Button::Select,
                Button::Comment,
                Button::Arrow,
                Button::Line,
                Button::Text,
            ],
            &[Button::Color, Button::Size, Button::Outline],
            &[Button::Eye, Button::Crop, Button::Trash],
            &[Button::Image, Button::Copy, Button::Cancel],
        ];
        let mut width = 2 * pad;
        for (i, group) in groups.iter().enumerate() {
            let n = group.len() as i32;
            width += n * button + (n - 1) * gap;
            if i + 1 < groups.len() {
                width += 2 * sep_margin + sep_w;
            }
        }
        let height = self.px(theme::TOOLBAR_HEIGHT);
        let margin = self.px(theme::EDGE_MARGIN);
        let x = (selection.x + (selection.w - width) / 2).clamp(
            self.bounds.x + margin,
            (self.bounds.right() - margin - width).max(self.bounds.x + margin),
        );
        let off = self.px(theme::TOOLBAR_GAP);
        let below = selection.bottom() + off;
        let above = selection.y - off - height;
        let y = if below + height <= self.bounds.bottom() - margin {
            below
        } else if above >= self.bounds.y + margin {
            above
        } else {
            (selection.bottom() - self.px(theme::TOOLBAR_EDGE) - height).clamp(
                self.bounds.y + margin,
                (self.bounds.bottom() - margin - height).max(self.bounds.y + margin),
            )
        };
        let rect = Rect::new(x, y, width, height);
        let by = rect.y + (height - button) / 2;
        let mut buttons = [(Button::Select, Rect::default()); 14];
        let mut separators = [Rect::default(); 3];
        let mut cx = rect.x + pad;
        let mut slot = 0;
        for (i, group) in groups.iter().enumerate() {
            for (j, &b) in group.iter().enumerate() {
                if j > 0 {
                    cx += gap;
                }
                if let Some(entry) = buttons.get_mut(slot) {
                    *entry = (b, Rect::new(cx, by, button, button));
                }
                slot += 1;
                cx += button;
            }
            if let Some(sep) = separators.get_mut(i) {
                let sh = self.px(theme::SEPARATOR_HEIGHT);
                *sep = Rect::new(cx + sep_margin, rect.y + (height - sh) / 2, sep_w, sh);
                cx += 2 * sep_margin + sep_w;
            }
        }
        Toolbar {
            rect,
            buttons,
            separators,
        }
    }

    fn popover_for(&self, kind: PopoverKind, toolbar: &Toolbar) -> Popover {
        let button = self.px(theme::TOOL_BUTTON);
        let gap = self.px(theme::TOOL_GAP);
        let pad = self.px(theme::TOOL_PAD);
        let height = self.px(theme::TOOLBAR_HEIGHT);
        let mut slots = [(Choice::Swatch(Swatch::Red), Rect::default()); 8];
        let (anchor, len) = match kind {
            PopoverKind::Color => {
                for (slot, s) in slots.iter_mut().zip(Swatch::ALL) {
                    slot.0 = Choice::Swatch(s);
                }
                (Button::Color, Swatch::ALL.len())
            }
            PopoverKind::Size => {
                for (slot, s) in slots.iter_mut().zip(Size::ALL) {
                    slot.0 = Choice::Size(s);
                }
                (Button::Size, Size::ALL.len())
            }
        };
        let n = len as i32;
        let width = 2 * pad + n * button + (n - 1) * gap;
        let b = toolbar.button(anchor).unwrap_or(toolbar.rect);
        let margin = self.px(theme::EDGE_MARGIN);
        let x = (b.x + b.w / 2 - width / 2)
            .clamp(margin, (self.bounds.right() - margin - width).max(margin));
        let gap_y = self.px(theme::TOOLTIP_GAP);
        let above = toolbar.rect.y - gap_y - height;
        let y = if above >= self.bounds.y {
            above
        } else {
            toolbar.rect.bottom() + gap_y
        };
        let rect = Rect::new(x, y, width, height);
        let by = y + (height - button) / 2;
        for (i, slot) in slots.iter_mut().take(len).enumerate() {
            slot.1 = Rect::new(x + pad + i as i32 * (button + gap), by, button, button);
        }
        Popover {
            kind,
            rect,
            slots,
            len,
        }
    }

    fn popup_for(&mut self, session: &Session, text: &Text) -> PopupLayout {
        let mut lines = std::mem::take(&mut self.popup_lines);
        let Phase::Popup(p) = session.phase() else {
            return self.empty_popup(lines);
        };
        let Some(a) = session.annotations().get(p.index) else {
            return self.empty_popup(lines);
        };
        let pad = self.px(theme::POPUP_PAD);
        let width = self.px(theme::POPUP_WIDTH);
        let inner = width - 2 * pad;

        // Title: "Marker N" or "Area N", then the window's app id.
        self.title.clear();
        let kind = match a.target {
            Target::Marker(_) => "Marker",
            Target::Area(_) => "Area",
        };
        let _ = write!(self.title, "{kind} {}", p.index + 1);
        if let Some(w) = &a.window {
            let _ = write!(self.title, " \u{b7} {}", w.app_id);
        }
        let title_m = text.metrics(self.faces.title);

        // The field wraps the comment to its inner width.
        let field_m = text.metrics(self.faces.field);
        let (fpv, fph) = (self.px(theme::FIELD_PAD.0), self.px(theme::FIELD_PAD.1));
        let text_w = inner - 2 * fph;
        text.wrap(self.faces.field, p.field.text(), text_w as f32, &mut lines);
        let shown = lines.len().clamp(1, theme::FIELD_MAX_LINES) as i32;
        let field_h = shown * field_m.line_height + 2 * fpv;

        let button_m = text.metrics(self.faces.button);
        let (bpv, _) = (self.px(theme::BUTTON_PAD.0), 0);
        let button_h = button_m.line_height + 2 * bpv;
        let height = pad
            + title_m.line_height
            + self.px(theme::FIELD_GAP)
            + field_h
            + self.px(theme::BUTTONS_GAP)
            + button_h
            + pad;

        let rect = self.place_popup(a.target, width, height);
        let title_baseline = rect.y + pad + title_m.baseline;
        let field = Rect::new(
            rect.x + pad,
            rect.y + pad + title_m.line_height + self.px(theme::FIELD_GAP),
            inner,
            field_h,
        );
        let text_rect = Rect::new(
            field.x + fph,
            field.y + fpv,
            text_w,
            shown * field_m.line_height,
        );
        let row_y = field.bottom() + self.px(theme::BUTTONS_GAP);
        let caret_line = line_of(&lines, p.field.caret());
        let first = caret_line.saturating_sub(theme::FIELD_MAX_LINES - 1);

        let mut buttons = [None; 3];
        let confirm = match p.mode {
            PopupMode::New => "Add",
            PopupMode::Edit => "Save",
        };
        // Right-aligned from the card's inner right edge, confirm last.
        let mut right = rect.right() - pad;
        let spacing = self.px(theme::BUTTON_SPACING);
        for (slot, b, label) in [
            (2, PopupButton::Confirm, confirm),
            (1, PopupButton::Cancel, "Cancel"),
        ] {
            let laid = self.popup_button(text, b, label, right, row_y, button_h);
            right = laid.rect.x - spacing;
            if let Some(entry) = buttons.get_mut(slot) {
                *entry = Some(laid);
            }
        }
        if p.mode == PopupMode::Edit {
            let laid = self.popup_button(
                text,
                PopupButton::Delete,
                "Delete",
                rect.x + pad,
                row_y,
                button_h,
            );
            if let Some(entry) = buttons.get_mut(0) {
                *entry = Some(laid);
            }
        }
        PopupLayout {
            rect,
            title_x: (rect.x + pad) as f32,
            title_baseline,
            title_width: inner as f32,
            field,
            text: text_rect,
            line_height: field_m.line_height,
            baseline: field_m.baseline,
            lines,
            first,
            buttons,
        }
    }

    fn empty_popup(&self, mut lines: Vec<Range<usize>>) -> PopupLayout {
        lines.clear();
        PopupLayout {
            rect: Rect::default(),
            title_x: 0.0,
            title_baseline: 0,
            title_width: 0.0,
            field: Rect::default(),
            text: Rect::default(),
            line_height: 0,
            baseline: 0,
            lines,
            first: 0,
            buttons: [None; 3],
        }
    }

    /// A popup button with its left edge at x for Delete, which sits at the
    /// card's left, and its right edge at x for the others.
    fn popup_button(
        &self,
        text: &Text,
        button: PopupButton,
        label: &'static str,
        x: i32,
        y: i32,
        h: i32,
    ) -> PopupButtonLayout {
        let primary = button == PopupButton::Confirm;
        let face = if primary {
            self.faces.primary
        } else {
            self.faces.button
        };
        let pad = if primary {
            theme::PRIMARY_PAD
        } else {
            theme::BUTTON_PAD
        };
        let ph = self.px(pad.1);
        let w = text.measure(face, label).ceil() as i32 + 2 * ph;
        let left = if button == PopupButton::Delete {
            x
        } else {
            x - w
        };
        let m = text.metrics(face);
        let rect = Rect::new(left, y, w, h);
        PopupButtonLayout {
            button,
            label,
            rect,
            face,
            text_x: (left + ph) as f32,
            baseline: y + (h - m.line_height) / 2 + m.baseline,
        }
    }

    /// The card's rect for an annotation: beside a marker, right of an area,
    /// then left of it, then below it, and always inside the output.
    fn place_popup(&self, target: Target, w: i32, h: i32) -> Rect {
        let margin = self.px(theme::EDGE_MARGIN);
        let max_right = self.bounds.right() - margin;
        let (x, y) = match target {
            Target::Marker(p) => {
                let off = self.px(theme::POPUP_MARKER_OFFSET);
                let x = if p.x + off + w > max_right {
                    p.x - off - w
                } else {
                    p.x + off
                };
                (x, p.y - off)
            }
            Target::Area(r) => {
                let gap = self.px(theme::POPUP_AREA_GAP);
                if r.right() + gap + w <= max_right {
                    (r.right() + gap, r.y)
                } else if r.x - gap - w >= self.bounds.x + margin {
                    (r.x - gap - w, r.y)
                } else {
                    (r.x, r.bottom() + gap)
                }
            }
        };
        let x = x.clamp(
            self.bounds.x + margin,
            (max_right - w).max(self.bounds.x + margin),
        );
        let y = y.clamp(
            self.bounds.y + margin,
            (self.bounds.bottom() - margin - h).max(self.bounds.y + margin),
        );
        Rect::new(x, y, w, h)
    }

    /// What is under (x, y), in this output's device pixels.
    pub fn hit(&self, session: &Session, x: f64, y: f64) -> Hit {
        let (px, py) = (x.floor() as i32, y.floor() as i32);
        // The key bar takes no presses: a drag or a window click starts
        // under it as anywhere else.
        if *session.phase() == Phase::Selecting {
            return Hit::Nothing;
        }
        let Some(sel) = session.selection() else {
            return Hit::Nothing;
        };
        if sel.output != self.output {
            return Hit::Nothing;
        }
        let phase = session.phase();
        if let Phase::Popup(_) = phase {
            let Some(popup) = &self.popup else {
                return Hit::Nothing;
            };
            for b in popup.buttons.iter().flatten() {
                if b.rect.contains(px, py) {
                    return Hit::PopupButton(b.button);
                }
            }
            if popup.field.contains(px, py) {
                return Hit::PopupField;
            }
            return Hit::Nothing;
        }
        if let Some(popover) = &self.popover {
            for (choice, r) in popover.slots() {
                if r.contains(px, py) {
                    return Hit::Choice(*choice);
                }
            }
            if popover.rect.contains(px, py) {
                return Hit::Nothing;
            }
        }
        if let Some(toolbar) = &self.toolbar {
            for (b, r) in &toolbar.buttons {
                if r.contains(px, py) {
                    return Hit::Toolbar(*b);
                }
            }
            if toolbar.rect.contains(px, py) {
                return Hit::Nothing;
            }
        }
        if let Phase::Text(edit) = phase {
            let Some(b) = self.texts.get(edit.index).copied().flatten() else {
                return Hit::Nothing;
            };
            if self.on_text_edge(b.rect, px, py) {
                return Hit::TextEdge(edit.index);
            }
            return if b.rect.contains(px, py) {
                Hit::TextBox
            } else {
                Hit::Nothing
            };
        }
        if *phase != Phase::Annotating {
            return Hit::Nothing;
        }
        let (fx, fy) = (x as f32, y as f32);
        if let Some((i, r)) = self.delete_text {
            let (cx, cy) = (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0);
            if (fx - cx).hypot(fy - cy) <= r.w as f32 / 2.0 + 1.0 {
                return Hit::DeleteText(i);
            }
        }
        // While Ctrl is held, the whole selection is one handle.
        if session.selection_is_handle() && sel.rect.contains(px, py) {
            return Hit::Selection;
        }
        if let Some(i) = session.selected()
            && let Some(d) = session.drawings().get(i)
            && let Shape::Arrow { from, to } | Shape::Line { from, to } = d.shape
        {
            let reach = (self.px(theme::HANDLE_RADIUS) + self.px(theme::DRAWING_HIT_SLOP)) as f32;
            for (end, p) in [(End::To, to), (End::From, from)] {
                let (cx, cy) = center(p);
                if (fx - cx).hypot(fy - cy) <= reach {
                    return Hit::Handle(i, end);
                }
            }
        }
        let marker_reach = self.pxf(theme::MARKER_RADIUS) + self.pxf(theme::MARKER_HIT_SLOP);
        let markers_shown = !session.markers_hidden();
        if markers_shown {
            for (i, a) in session.annotations().iter().enumerate().rev() {
                if let Target::Marker(p) = a.target {
                    let (cx, cy) = center(p);
                    if (fx - cx).hypot(fy - cy) <= marker_reach {
                        return Hit::Annotation(i);
                    }
                }
            }
        }
        let slop = self.pxf(theme::DRAWING_HIT_SLOP);
        for (i, d) in session.drawings().iter().enumerate().rev() {
            let near = match &d.shape {
                Shape::Arrow { from, to } => {
                    drawing::arrow_distance(*from, *to, &d.style, self.s, fx, fy) <= slop
                }
                Shape::Line { from, to } => {
                    drawing::line_distance(*from, *to, &d.style, self.s, fx, fy) <= slop
                }
                Shape::Text { .. } => self
                    .texts
                    .get(i)
                    .copied()
                    .flatten()
                    .is_some_and(|b| b.rect.contains(px, py)),
            };
            if near {
                return Hit::Drawing(i);
            }
        }
        if markers_shown {
            for (i, a) in session.annotations().iter().enumerate().rev() {
                if let Target::Area(r) = a.target {
                    let (cx, cy) = center(Point::new(r.x, r.y));
                    if (fx - cx).hypot(fy - cy) <= marker_reach {
                        return Hit::Annotation(i);
                    }
                }
            }
        }
        // Grips run along whole edges and come after everything placed,
        // which has only its own spot to be grabbed by.
        if let Some(grip) = self.grip_at(sel.rect, px, py) {
            return Hit::Grip(grip);
        }
        // A text's edge band shows nothing until it is hovered, so
        // everything drawn takes a press before it.
        for (i, b) in self.texts.iter().enumerate().rev() {
            if b.is_some_and(|b| self.on_text_edge(b.rect, px, py)) {
                return Hit::TextEdge(i);
            }
        }
        if sel.rect.contains(px, py) {
            return Hit::Selection;
        }
        Hit::Nothing
    }

    /// The side or corner of rect within reach of (x, y). Inside the rect
    /// the reach is at most a quarter of its size, so the middle half of a
    /// small selection is still its inside and takes annotations.
    fn grip_at(&self, rect: Rect, x: i32, y: i32) -> Option<Grip> {
        let reach = self.px(theme::GRIP_REACH);
        let span = |v: i32, lo: i32, hi: i32| v >= lo - reach && v <= hi + reach;
        if !span(x, rect.x, rect.right()) || !span(y, rect.y, rect.bottom()) {
            return None;
        }
        // Which of two opposite edges v is within reach of: (low, high).
        // With the inner reach under half the size, they never both are.
        let side = |v: i32, lo: i32, hi: i32| {
            let inner = reach.min((hi - lo) / 4);
            (v <= lo + inner, v >= hi - inner)
        };
        let (left, right) = side(x, rect.x, rect.right());
        let (top, bottom) = side(y, rect.y, rect.bottom());
        Grip::of(left, right, top, bottom)
    }

    /// The byte offset nearest (x, y) in the text the pointer can edit.
    pub fn text_offset(
        &self,
        session: &Session,
        text: &Text,
        hit: Hit,
        x: f64,
        y: f64,
    ) -> Option<usize> {
        match session.phase() {
            Phase::Popup(p) => {
                let popup = self.popup.as_ref()?;
                let row = ((y as i32 - popup.text.y).max(0) / popup.line_height.max(1)) as usize;
                let row = (row + popup.first).min(popup.lines.len().saturating_sub(1));
                let line = popup.lines.get(row)?.clone();
                let s = p.field.text().get(line.clone())?;
                let local = (x as f32 - popup.text.x as f32).max(0.0);
                Some(line.start + text.index_at(self.faces.field, s, local))
            }
            Phase::Text(edit) => {
                let b = self.texts.get(edit.index).copied().flatten()?;
                Some(text.index_at(b.face, edit.field.text(), x as f32 - b.rect.x as f32))
            }
            Phase::Annotating => {
                let Hit::Drawing(i) = hit else {
                    return None;
                };
                let d = session.drawings().get(i)?;
                let b = self.texts.get(i).copied().flatten()?;
                Some(text.index_at(b.face, d.text(), x as f32 - b.rect.x as f32))
            }
            Phase::Selecting => None,
        }
    }

    /// A pointer event at (x, y) with what the layout finds there.
    pub fn pointer_event(
        &self,
        session: &Session,
        text: &Text,
        x: f64,
        y: f64,
        shift: bool,
    ) -> PointerEvent {
        let hit = self.hit(session, x, y);
        PointerEvent {
            output: self.output,
            x,
            y,
            hit,
            text_offset: self.text_offset(session, text, hit, x, y),
            shift,
        }
    }

    /// The pointer shape for a hit.
    pub fn cursor(&self, session: &Session, hit: Hit) -> Cursor {
        if let Some(grip) = session.resizing() {
            return Cursor::resize(grip);
        }
        if session.moving_selection() {
            return Cursor::Move;
        }
        match hit {
            Hit::Toolbar(_) | Hit::DeleteText(_) | Hit::Choice(_) | Hit::PopupButton(_) => {
                Cursor::Pointer
            }
            // A click opens a comment, except in the Select tool, where a
            // press picks it and a drag moves it.
            Hit::Annotation(_) if session.tool() == Tool::Select => Cursor::Move,
            Hit::Annotation(_) => Cursor::Pointer,
            Hit::PopupField | Hit::TextBox => Cursor::Text,
            Hit::Drawing(i) => {
                let is_text = session.drawings().get(i).is_some_and(|d| d.is_text());
                if is_text && session.tool() == Tool::Text {
                    Cursor::Text
                } else {
                    Cursor::Move
                }
            }
            Hit::TextEdge(_) => Cursor::Move,
            Hit::Handle(..) => Cursor::Crosshair,
            Hit::Grip(grip) => Cursor::resize(grip),
            Hit::Selection if session.selection_is_handle() => Cursor::Move,
            Hit::Selection => match session.tool() {
                Tool::Text => Cursor::Text,
                Tool::Select => Cursor::Default,
                Tool::Comment | Tool::Arrow | Tool::Line => Cursor::Crosshair,
            },
            Hit::Nothing => match session.phase() {
                Phase::Selecting => Cursor::Crosshair,
                _ => Cursor::Default,
            },
        }
    }
}

/// The pointer shapes the overlay uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    Default,
    Pointer,
    Crosshair,
    Text,
    Move,
    /// Up and down.
    ResizeNs,
    /// Left and right.
    ResizeEw,
    /// Top-left and bottom-right.
    ResizeNwse,
    /// Top-right and bottom-left.
    ResizeNesw,
}

impl Cursor {
    fn resize(grip: Grip) -> Self {
        match grip {
            Grip::Top | Grip::Bottom => Cursor::ResizeNs,
            Grip::Left | Grip::Right => Cursor::ResizeEw,
            Grip::TopLeft | Grip::BottomRight => Cursor::ResizeNwse,
            Grip::TopRight | Grip::BottomLeft => Cursor::ResizeNesw,
        }
    }
}

pub const ELLIPSIS: &str = "\u{2026}";

/// The first characters of a comment for its hover chip, and whether it was
/// cut (the chip then ends in an ellipsis).
pub fn comment_preview(comment: &str) -> (&str, bool) {
    let comment = comment.trim();
    match comment.char_indices().nth(theme::CHIP_COMMENT_CHARS) {
        Some((at, _)) => (comment.get(..at).unwrap_or("").trim_end(), true),
        None => (comment, false),
    }
}

pub fn tooltip(b: Button, session: &Session) -> &'static str {
    match b {
        Button::Select => "Select (V)",
        Button::Comment => "Comment (C)",
        Button::Arrow => "Arrow (A)",
        Button::Line => "Line (L)",
        Button::Text => "Text (T)",
        Button::Color => "Color (1-8)",
        Button::Size => "Size (- +)",
        Button::Outline if session.style().outline => "Outline on (O)",
        Button::Outline => "Outline off (O)",
        Button::Eye if session.markers_hidden() => "Show markers (H)",
        Button::Eye => "Hide markers (H)",
        Button::Crop => "Reselect (R)",
        Button::Trash => "Clear all (Del)",
        Button::Image => "Copy image (Ctrl+C)",
        Button::Copy => "Copy and save (Enter)",
        Button::Cancel => "Cancel (Esc)",
    }
}

#[cfg(test)]
mod tests {
    use crate::layout::*;
    use crate::render::text::tests::fixture_text;
    use crate::session::{Action, Choice, Clicks, Command, FieldEdit, Output, PopupButton};
    use crate::style::Swatch;

    const W: i32 = 1280;
    const H: i32 = 720;

    struct Drive {
        session: Session,
        layout: Layout,
        text: Text,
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
            let mut d = Self {
                session,
                layout,
                text,
            };
            d.layout.update(&d.session, &d.text);
            d
        }

        fn apply(&mut self, cmd: Command) {
            self.session.apply(cmd);
            self.layout.update(&self.session, &self.text);
        }

        fn motion(&mut self, x: f64, y: f64) {
            let ev = self
                .layout
                .pointer_event(&self.session, &self.text, x, y, false);
            self.apply(Command::Motion(ev));
        }

        fn drag(&mut self, from: (i32, i32), to: (i32, i32)) {
            for (i, &(x, y)) in [from, to].iter().enumerate() {
                let (x, y) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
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

        fn click(&mut self, at: (i32, i32)) {
            self.drag(at, at);
        }

        fn popup(&self) -> Rect {
            self.layout.popup.as_ref().map(|p| p.rect).expect("a popup")
        }

        fn toolbar(&self) -> &Toolbar {
            self.layout.toolbar.as_ref().expect("a toolbar")
        }

        fn hit_at(&self, r: Rect) -> Hit {
            let (x, y) = center(r);
            self.layout.hit(&self.session, x, y)
        }
    }

    fn center(r: Rect) -> (f64, f64) {
        (
            f64::from(r.x) + f64::from(r.w) / 2.0,
            f64::from(r.y) + f64::from(r.h) / 2.0,
        )
    }

    fn inside_margin(r: Rect) -> bool {
        r.x >= 8 && r.y >= 8 && r.right() <= W - 8 && r.bottom() <= H - 8
    }

    #[test]
    fn a_marker_popup_opens_to_the_right_or_flips_left() {
        let mut d = Drive::new(1.0);
        d.drag((100, 100), (1270, 600));
        d.click((300, 300));
        let p = d.popup();
        assert_eq!((p.x, p.y), (320, 280), "right of the marker, 20 px up");
        d.apply(Command::Key(Action::Escape));
        d.click((1200, 300));
        let p = d.popup();
        assert_eq!(
            p.right(),
            1180,
            "no room on the right: its right edge 20 px left of the marker"
        );
    }

    #[test]
    fn an_area_popup_tries_right_then_left_then_below() {
        let mut d = Drive::new(1.0);
        d.drag((20, 20), (1260, 700));
        d.drag((100, 100), (300, 200));
        let p = d.popup();
        assert_eq!((p.x, p.y), (312, 100), "right of the area");
        d.apply(Command::Key(Action::Escape));
        d.drag((900, 100), (1200, 200));
        let p = d.popup();
        assert_eq!((p.right(), p.y), (888, 100), "left of the area");
        d.apply(Command::Key(Action::Escape));
        d.drag((40, 100), (1240, 200));
        let p = d.popup();
        assert_eq!((p.x, p.y), (40, 212), "below the area, left-aligned");
    }

    /// A target in a corner still gets a popup wholly inside the output, at
    /// any scale. The targets sit just past the reach of the selection's
    /// corner grips.
    #[test]
    fn the_popup_stays_inside_the_output_at_the_edges() {
        for s in [1.0, 1.5, 2.0] {
            for at in [(20, 20), (1259, 20), (20, 699), (1259, 699)] {
                let mut d = Drive::new(s);
                d.drag((0, 0), (1279, 719));
                d.click(at);
                assert!(
                    inside_margin(d.popup()),
                    "{at:?} at s = {s}: {:?}",
                    d.popup()
                );
            }
        }
    }

    #[test]
    fn the_toolbar_sits_under_the_selection_or_over_it_or_inside_it() {
        let mut d = Drive::new(1.0);
        d.drag((100, 100), (500, 300));
        let t = d.toolbar().rect;
        assert_eq!(t.y, 312, "12 px under the selection");
        assert!((t.x * 2 + t.w - 600).abs() <= 1, "centered on it: {t:?}");
        d.apply(Command::Key(Action::Reselect));
        d.drag((100, 400), (1200, 719));
        assert_eq!(d.toolbar().rect.bottom(), 388, "no room below: over it");
        d.apply(Command::Key(Action::Reselect));
        d.apply(Command::Key(Action::Enter));
        assert_eq!(
            d.toolbar().rect.bottom(),
            H - 24,
            "no room around the whole output: inside its bottom edge"
        );
        assert!(inside_margin(d.toolbar().rect));
        d.apply(Command::Key(Action::Reselect));
        d.drag((0, 100), (50, 200));
        assert_eq!(d.toolbar().rect.x, 8, "kept inside the output");
    }

    #[test]
    fn every_toolbar_button_sits_inside_the_toolbar() {
        for s in [1.0, 1.5, 2.0] {
            let mut d = Drive::new(s);
            d.drag((100, 150), (900, 400));
            let t = d.toolbar();
            for &(b, r) in &t.buttons {
                assert_eq!(r.intersect(&t.rect), r, "{b:?} at s = {s}");
            }
            let last = t.buttons[t.buttons.len() - 1].1;
            assert_eq!(
                t.rect.right() - last.right(),
                d.layout.px(theme::TOOL_PAD),
                "the last button ends one padding short of the toolbar's end at s = {s}"
            );
        }
    }

    #[test]
    fn the_size_chip_sits_over_the_top_left_corner_unless_that_is_taken() {
        let mut d = Drive::new(1.0);
        d.drag((100, 100), (500, 300));
        let chip = d.layout.size_chip.expect("a size chip").rect;
        assert_eq!((chip.x, chip.bottom()), (100, 94), "6 px above the corner");
        d.apply(Command::Key(Action::Reselect));
        d.apply(Command::Key(Action::Enter));
        let chip = d.layout.size_chip.expect("a size chip").rect;
        assert_eq!((chip.x, chip.y), (6, 6), "no room above: inside the corner");
        // A narrow selection low on the output puts the toolbar over it,
        // where the chip would go.
        d.apply(Command::Key(Action::Reselect));
        d.drag((600, 400), (700, 719));
        let chip = d.layout.size_chip.expect("a size chip").rect;
        assert!(!chip.intersects(&d.toolbar().rect));
        assert_eq!((chip.x, chip.y), (606, 406));
        // Inside the corner of a selection narrower than the chip at the
        // output's right edge, the chip is kept on the output.
        d.apply(Command::Key(Action::Reselect));
        d.drag((1250, 5), (1279, 300));
        let chip = d.layout.size_chip.expect("a size chip").rect;
        assert_eq!((chip.right(), chip.y), (W, 11));
    }

    #[test]
    fn the_selection_edges_and_corners_grab_within_reach() {
        let mut d = Drive::new(1.0);
        d.drag((100, 100), (500, 400));
        let at = |d: &Drive, x: i32, y: i32| d.layout.hit(&d.session, f64::from(x), f64::from(y));
        assert_eq!(at(&d, 100, 100), Hit::Grip(Grip::TopLeft));
        assert_eq!(at(&d, 500, 400), Hit::Grip(Grip::BottomRight));
        assert_eq!(at(&d, 504, 98), Hit::Grip(Grip::TopRight));
        assert_eq!(at(&d, 96, 405), Hit::Grip(Grip::BottomLeft));
        assert_eq!(at(&d, 300, 96), Hit::Grip(Grip::Top));
        assert_eq!(at(&d, 300, 405), Hit::Grip(Grip::Bottom));
        assert_eq!(at(&d, 95, 250), Hit::Grip(Grip::Left));
        assert_eq!(at(&d, 505, 250), Hit::Grip(Grip::Right));
        assert_eq!(at(&d, 300, 407), Hit::Nothing, "beyond reach");
        assert_eq!(at(&d, 300, 250), Hit::Selection);
        // A selection 10 px tall keeps its middle as its inside.
        d.apply(Command::Key(Action::Reselect));
        d.drag((100, 100), (500, 110));
        assert_eq!(at(&d, 300, 100), Hit::Grip(Grip::Top));
        assert_eq!(at(&d, 300, 105), Hit::Selection);
        assert_eq!(at(&d, 300, 110), Hit::Grip(Grip::Bottom));
        d.apply(Command::Key(Action::Reselect));
        d.drag((100, 100), (500, 400));
        assert_eq!(
            d.layout.cursor(&d.session, Hit::Grip(Grip::Left)),
            Cursor::ResizeEw
        );
        // The cursor keeps its shape for the whole drag, also where the
        // pointer leaves the edge behind.
        let ev = d
            .layout
            .pointer_event(&d.session, &d.text, 95.0, 250.0, false);
        d.apply(Command::Press {
            ev,
            clicks: Clicks::Single,
        });
        d.motion(700.0, 250.0);
        assert_eq!(
            d.layout.cursor(&d.session, d.session.hover()),
            Cursor::ResizeEw
        );
        assert_eq!(
            d.session.selection().map(|s| s.rect.x),
            Some(496),
            "the left edge stops short of the right"
        );
    }

    /// An area dragged into the selection's corner has its badge there, and
    /// the badge is the only spot it can be grabbed by.
    #[test]
    fn a_badge_on_the_selection_corner_wins_over_the_grip() {
        let mut d = Drive::new(1.0);
        d.drag((100, 100), (500, 400));
        d.drag((200, 200), (90, 90));
        d.apply(Command::Key(Action::Enter));
        assert_eq!(d.session.phase(), &Phase::Annotating);
        let hit = d.layout.hit(&d.session, 100.5, 100.5);
        assert_eq!(hit, Hit::Annotation(0));
        assert_eq!(
            d.layout.hit(&d.session, 300.5, 100.5),
            Hit::Grip(Grip::Top),
            "the rest of the edge"
        );
    }

    /// The bar's caps sit inside it in order at any scale, and none takes a
    /// press: a drag or a window click can start anywhere on it. On an
    /// output narrower than the bar it starts at the margin.
    #[test]
    fn the_key_bar_is_centered_and_takes_no_presses() {
        let cases = [
            (1.0, W, true),
            (1.5, W, true),
            (2.0, W, true),
            (1.0, 320, false),
        ];
        for (s, width, fits) in cases {
            let mut d = Drive::new(s);
            d.layout = Layout::new(0, s, width, H, true);
            d.layout.update(&d.session, &d.text);
            let bar = d.layout.key_bar.expect("a key bar");
            let margin = d.layout.px(theme::EDGE_MARGIN);
            if fits {
                assert!(
                    (bar.rect.x * 2 + bar.rect.w - width).abs() <= 1,
                    "centered at s = {s}"
                );
            } else {
                assert!(bar.rect.right() > width - margin, "wider than the output");
                assert_eq!(bar.rect.x, margin, "too wide to center");
            }
            assert_eq!(bar.rect.y, d.layout.px(theme::BAR_TOP));
            let inside = |r: Rect| r.intersect(&bar.rect) == r;
            let mut last = bar.rect.x as f32;
            for (cap, name, what) in bar.keys.into_iter().flatten() {
                assert!(inside(cap), "{} at s = {s}", name.text);
                assert!(cap.x as f32 > last && what.x > cap.right() as f32);
                assert!(name.x > cap.x as f32 && name.baseline < cap.bottom());
                last = what.x;
                let (cx, cy) = (cap.x + cap.w / 2, cap.y + cap.h / 2);
                assert_eq!(
                    d.layout.hit(&d.session, f64::from(cx), f64::from(cy)),
                    Hit::Nothing
                );
            }
            assert!(last < bar.rect.right() as f32);
            let first = bar.keys.into_iter().flatten().next().expect("a key").0;
            assert_eq!(
                first.x - bar.rect.x,
                first.y - bar.rect.y,
                "the first cap sits as far in from the left as from the top at s = {s}"
            );
        }
    }

    /// The delete button shows while the pointer is on a text or on the
    /// button, sits on the frame's top-right corner, and is hit where it is
    /// drawn. Strokes get none.
    #[test]
    fn the_delete_button_shows_on_a_hovered_text() {
        let mut d = Drive::new(1.0);
        d.drag((100, 100), (600, 400));
        d.apply(Command::Key(Action::Tool(Tool::Text)));
        d.click((200, 200));
        d.apply(Command::Key(Action::Field(FieldEdit::Insert(
            "hello".into(),
        ))));
        d.apply(Command::Key(Action::Enter));
        d.apply(Command::Key(Action::Tool(Tool::Arrow)));
        d.drag((300, 300), (400, 350));
        let text = d
            .layout
            .texts
            .first()
            .copied()
            .flatten()
            .expect("a text box");

        d.motion(f64::from(text.rect.x + 2), f64::from(text.rect.y + 2));
        let (i, button) = d.layout.delete_text.expect("shown over the text");
        assert_eq!(i, 0);
        let frame = d.layout.text_frame(text.rect);
        let (cx, cy) = (button.x + button.w / 2, button.y + button.h / 2);
        assert_eq!((cx, cy), (frame.right(), frame.y));
        assert_eq!(button.w, 2 * d.layout.px(theme::DELETE_RADIUS));

        d.motion(f64::from(cx) + 0.5, f64::from(cy) + 0.5);
        assert_eq!(d.session.hover(), Hit::DeleteText(0));
        assert!(d.layout.delete_text.is_some(), "still shown on the button");
        assert_eq!(
            d.layout.cursor(&d.session, Hit::DeleteText(0)),
            Cursor::Pointer
        );

        d.motion(350.5, 325.5);
        assert_eq!(d.session.hover(), Hit::Drawing(1));
        assert_eq!(d.layout.delete_text, None, "an arrow has none");
        d.motion(500.5, 150.5);
        assert_eq!(d.layout.delete_text, None);
    }

    /// A text shows its frame while edited, selected or under the pointer,
    /// lighter when only under the pointer. The band along the frame hits
    /// as its edge with the move cursor; inside is the text.
    #[test]
    fn a_text_frame_shows_and_its_edge_hits_where_it_is_drawn() {
        let mut d = Drive::new(1.0);
        d.drag((100, 100), (600, 400));
        d.apply(Command::Key(Action::Tool(Tool::Text)));
        d.click((200, 200));
        d.apply(Command::Key(Action::Field(FieldEdit::Insert(
            "hello".into(),
        ))));
        let text = d
            .layout
            .texts
            .first()
            .copied()
            .flatten()
            .expect("a text box");
        let frame = d.layout.text_frame(text.rect);
        assert_eq!(d.layout.text_frames, [Some(frame), None], "while edited");
        let on_frame = |f: Rect| (f64::from(f.x) + 0.5, f64::from(f.y + f.h / 2) + 0.5);
        let (ex, ey) = on_frame(frame);
        assert_eq!(d.layout.hit(&d.session, ex, ey), Hit::TextEdge(0));
        let (ix, iy) = (f64::from(text.rect.x) + 3.5, f64::from(text.rect.y) + 3.5);
        assert_eq!(d.layout.hit(&d.session, ix, iy), Hit::TextBox);

        d.apply(Command::Key(Action::Enter));
        assert_eq!(d.layout.text_frames, [Some(frame), None], "selected");
        d.apply(Command::Key(Action::Tool(Tool::Arrow)));
        d.click((500, 350));
        d.motion(450.5, 330.5);
        assert_eq!(d.layout.text_frames, [None, None]);

        d.motion(ix, iy);
        assert_eq!(d.session.hover(), Hit::Drawing(0));
        assert_eq!(
            d.layout.text_frames,
            [None, Some(frame)],
            "under the pointer"
        );
        // The band reaches to either side of the frame's line and stops
        // short of the letters, so the box's first column is the text.
        let reach = f64::from(d.layout.px(theme::TEXT_EDGE_REACH));
        let first_column = f64::from(text.rect.x) + 0.5;
        assert!(ex + reach + 1.0 < first_column, "a gap before the letters");
        for (x, y, hit) in [
            (ex, ey, Hit::TextEdge(0)),
            (ex - reach, ey, Hit::TextEdge(0)),
            (ex - reach - 1.0, ey, Hit::Selection),
            (ex + reach, ey, Hit::TextEdge(0)),
            (ex + reach + 1.0, ey, Hit::Selection),
            (first_column, ey, Hit::Drawing(0)),
            (f64::from(frame.right()) - 0.5, ey, Hit::TextEdge(0)),
            (ex, f64::from(frame.y) + 0.5, Hit::TextEdge(0)),
            (ix, iy, Hit::Drawing(0)),
        ] {
            assert_eq!(d.layout.hit(&d.session, x, y), hit, "at {x},{y}");
        }
        d.motion(ex, ey);
        assert_eq!(d.session.hover(), Hit::TextEdge(0));
        assert_eq!(d.layout.text_frames, [None, Some(frame)]);
        assert_eq!(d.layout.cursor(&d.session, Hit::TextEdge(0)), Cursor::Move);
        assert!(
            d.layout.delete_text.is_some(),
            "the edge shows the delete button"
        );
    }

    /// A text's edge band is not drawn until hovered, so it takes no press
    /// that something drawn takes: another text's letters, or a grip of
    /// the selection.
    #[test]
    fn a_text_edge_gives_way_to_drawn_things() {
        for scale in [1.0, 1.5] {
            let mut d = Drive::new(scale);
            d.drag((100, 100), (600, 400));
            d.apply(Command::Key(Action::Tool(Tool::Text)));
            // Presses on empty selection space, so a text can start where
            // another's edge band reaches; a drag of its edge gets it
            // there just the same.
            let add = |d: &mut Drive, x: i32, y: i32, words: &str| {
                let ev = PointerEvent {
                    output: 0,
                    x: f64::from(x) + 0.5,
                    y: f64::from(y) + 0.5,
                    hit: Hit::Selection,
                    text_offset: None,
                    shift: false,
                };
                d.apply(Command::Press {
                    ev,
                    clicks: Clicks::Single,
                });
                d.apply(Command::Release(ev));
                d.apply(Command::Key(Action::Field(FieldEdit::Insert(words.into()))));
                d.apply(Command::Key(Action::Enter));
            };
            let sel = d.session.selection().map(|s| s.rect).expect("a selection");
            add(&mut d, sel.x, sel.y, "corner");
            add(&mut d, sel.x + 100, sel.y + 100, "first line");
            let first = d.layout.texts.get(1).copied().flatten().expect("a box");
            add(&mut d, first.rect.x, first.rect.bottom(), "second line");
            let second = d.layout.texts.get(2).copied().flatten().expect("a box");
            assert_eq!(second.rect.y, first.rect.bottom(), "stacked at {scale}");

            for row in first.rect.y..first.rect.bottom() {
                let (px, py) = (f64::from(first.rect.x + 6) + 0.5, f64::from(row) + 0.5);
                assert_eq!(
                    d.layout.hit(&d.session, px, py),
                    Hit::Drawing(1),
                    "row {row} of the first text at {scale}"
                );
            }
            let (cx, cy) = (f64::from(sel.x) - 2.5, f64::from(sel.y) - 2.5);
            assert_eq!(
                d.layout.hit(&d.session, cx, cy),
                Hit::Grip(Grip::TopLeft),
                "the corner under a text's edge at {scale}"
            );
        }
    }

    /// While Ctrl is held, everything inside the selection hits as
    /// the selection, which shows the move cursor.
    #[test]
    fn ctrl_makes_the_selection_one_handle() {
        let mut d = Drive::new(1.0);
        d.drag((100, 100), (600, 400));
        d.click((200, 200));
        d.apply(Command::Key(Action::Enter));
        assert_eq!(d.layout.hit(&d.session, 200.5, 200.5), Hit::Annotation(0));
        d.apply(Command::Ctrl(true));
        assert_eq!(d.layout.hit(&d.session, 200.5, 200.5), Hit::Selection);
        assert_eq!(d.layout.cursor(&d.session, Hit::Selection), Cursor::Move);
        assert_eq!(
            d.layout.hit(&d.session, 98.5, 300.5),
            Hit::Grip(Grip::Left),
            "the grips outside the edge still resize"
        );
    }

    /// The windows key leads the keys only when windows can be picked.
    #[test]
    fn the_key_bar_lists_the_windows_key_only_with_window_data() {
        let names = |d: &Drive| -> Vec<&str> {
            let bar = d.layout.key_bar.expect("a key bar");
            bar.keys
                .iter()
                .flatten()
                .map(|(_, name, _)| name.text)
                .collect()
        };
        let mut d = Drive::new(1.0);
        assert_eq!(names(&d), ["Enter", "Esc"]);
        d.layout = Layout::new(0, 1.0, W, H, true);
        d.layout.update(&d.session, &d.text);
        assert_eq!(names(&d), ["Ctrl", "Enter", "Esc"]);
        let bar = d.layout.key_bar.expect("a key bar");
        assert!(bar.rect.right() <= W - d.layout.px(theme::EDGE_MARGIN));
    }

    /// The bar stays through a press and the slop a click may move, goes
    /// once the drag passes that, and comes back when the release is only a
    /// click.
    #[test]
    fn the_key_bar_goes_away_once_a_drag_starts() {
        let mut d = Drive::new(1.0);
        let ev = d
            .layout
            .pointer_event(&d.session, &d.text, 300.5, 300.5, false);
        d.apply(Command::Press {
            ev,
            clicks: Clicks::Single,
        });
        d.motion(302.5, 302.5);
        assert!(d.layout.key_bar.is_some(), "within the click slop");
        d.motion(310.5, 300.5);
        assert!(d.layout.key_bar.is_none(), "past the slop");
        d.motion(300.5, 300.5);
        assert!(d.layout.key_bar.is_none(), "until the release");
        let ev = d
            .layout
            .pointer_event(&d.session, &d.text, 300.5, 300.5, false);
        d.apply(Command::Release(ev));
        assert_eq!(d.session.phase(), &Phase::Selecting);
        assert!(d.layout.key_bar.is_some(), "back after a click on nothing");
    }

    #[test]
    fn a_tooltip_sits_above_its_button() {
        let mut d = Drive::new(1.0);
        d.drag((100, 100), (500, 300));
        let (b, r) = d.toolbar().buttons[2];
        let (x, y) = center(r);
        d.motion(x, y);
        let chip = d.layout.tooltip.expect("a tooltip");
        assert!(matches!(chip.kind, ChipKind::Tooltip(t) if t == b));
        assert_eq!(chip.rect.bottom(), d.toolbar().rect.y - 8);
        assert!(
            (chip.rect.x + chip.rect.w / 2 - (r.x + r.w / 2)).abs() <= 1,
            "centered on the button"
        );
    }

    /// A press lands where its target is painted: every drawn button, slot
    /// and marker hit-tests as itself at its center.
    #[test]
    fn every_hit_test_agrees_with_the_drawn_rects() {
        let mut d = Drive::new(1.5);
        d.drag((100, 100), (900, 500));
        for &(b, r) in &d.toolbar().buttons {
            assert_eq!(d.hit_at(r), Hit::Toolbar(b), "{b:?}");
        }
        d.click((300, 300));
        let popup = d.layout.popup.clone().expect("popup");
        for b in popup.buttons.iter().flatten() {
            assert_eq!(d.hit_at(b.rect), Hit::PopupButton(b.button));
        }
        assert_eq!(d.hit_at(popup.text), Hit::PopupField);
        d.apply(Command::Key(Action::Enter));
        assert_eq!(d.hit_at(Rect::new(299, 299, 2, 2)), Hit::Annotation(0));
        d.click((300, 300));
        let popup = d.layout.popup.clone().expect("edit popup");
        let delete = popup
            .buttons
            .iter()
            .flatten()
            .find(|b| b.button == PopupButton::Delete)
            .expect("an edit popup has Delete");
        assert_eq!(d.hit_at(delete.rect), Hit::PopupButton(PopupButton::Delete));
        d.apply(Command::Key(Action::Escape));
        let color = d.toolbar().button(Button::Color).expect("color");
        d.click((color.x + color.w / 2, color.y + color.h / 2));
        let popover = d.layout.popover.clone().expect("the color popover");
        assert_eq!(popover.slots().len(), Swatch::ALL.len());
        for &(choice, r) in popover.slots() {
            assert_eq!(d.hit_at(r), Hit::Choice(choice));
        }
        assert!(matches!(popover.slots()[0].0, Choice::Swatch(Swatch::Red)));
        assert!(inside_margin(popover.rect));
    }

    /// Every grouped thing, and everything a rubber band being dragged would
    /// pick, is framed around what is drawn of it, an area with its badge; a
    /// grouped text gets no second frame on hover or while edited. The Select
    /// tool's cursors say what a press does.
    #[test]
    fn the_group_is_framed_around_what_is_drawn() {
        for s in [1.0, 1.5] {
            let mut d = Drive::new(s);
            let px = |v: i32| (f64::from(v) * s) as i32;
            d.drag((px(100), px(100)), (px(600), px(400)));
            d.click((px(150), px(150)));
            d.apply(Command::Key(Action::Field(FieldEdit::Insert("one".into()))));
            d.apply(Command::Key(Action::Enter));
            d.drag((px(420), px(150)), (px(520), px(220)));
            d.apply(Command::Key(Action::Field(FieldEdit::Insert("two".into()))));
            d.apply(Command::Key(Action::Enter));
            d.apply(Command::Key(Action::Tool(Tool::Arrow)));
            d.drag((px(250), px(150)), (px(350), px(200)));
            d.apply(Command::Key(Action::Tool(Tool::Text)));
            d.click((px(250), px(300)));
            d.apply(Command::Key(Action::Field(FieldEdit::Insert("hi".into()))));
            d.apply(Command::Key(Action::Enter));
            d.apply(Command::Key(Action::Tool(Tool::Select)));
            assert_eq!(d.layout.group_frames.len(), 1, "the text just finished");
            d.click((px(500), px(380)));
            assert!(d.layout.group_frames.is_empty(), "let go at s = {s}");
            assert_eq!(d.layout.cursor(&d.session, Hit::Selection), Cursor::Default);
            assert_eq!(
                d.layout.cursor(&d.session, Hit::Annotation(0)),
                Cursor::Move
            );

            let ev = d.layout.pointer_event(
                &d.session,
                &d.text,
                f64::from(px(120)),
                f64::from(px(120)),
                false,
            );
            d.apply(Command::Press {
                ev,
                clicks: Clicks::Single,
            });
            d.motion(f64::from(px(560)), f64::from(px(350)));
            let targets: Vec<Target> = d.session.annotations().iter().map(|a| a.target).collect();
            let [Target::Marker(c), Target::Area(area)] = targets[..] else {
                panic!("a marker and an area");
            };
            let Some(Shape::Arrow { from, to }) =
                d.session.drawings().first().map(|d| d.shape.clone())
            else {
                panic!("an arrow");
            };
            let style = d.session.drawings()[0].style;
            let text = d.layout.texts[1].expect("a text box");
            let r = d.layout.px(theme::MARKER_RADIUS_HOT);
            let disc = |c: Point| Rect::new(c.x - r, c.y - r, 2 * r + 1, 2 * r + 1);
            let drawn = [
                disc(c),
                area.union(&disc(Point::new(area.x, area.y))),
                drawing::arrow_bounds(from, to, &style, s),
                d.layout.text_frame(text.rect),
            ];
            assert_eq!(d.layout.group_frames.len(), 4, "while dragged at s = {s}");
            for (frame, drawn) in d.layout.group_frames.iter().zip(drawn) {
                assert_eq!(frame.intersect(&drawn), drawn, "{drawn:?} in {frame:?}");
            }
            let ev = d.layout.pointer_event(
                &d.session,
                &d.text,
                f64::from(px(560)),
                f64::from(px(350)),
                false,
            );
            d.apply(Command::Release(ev));
            assert_eq!(d.layout.group_frames.len(), 4, "after the release");

            d.motion(f64::from(text.rect.x) + 2.5, f64::from(text.rect.y) + 2.5);
            assert_eq!(d.session.hover(), Hit::Drawing(1));
            assert_eq!(d.layout.text_frames, [None, None], "no hover frame");

            let at = (text.rect.x + 2, text.rect.y + 2);
            d.click(at);
            assert_eq!(
                d.layout.group_frames.len(),
                1,
                "a click narrows to the text"
            );
            let ev = d.layout.pointer_event(
                &d.session,
                &d.text,
                f64::from(at.0) + 0.5,
                f64::from(at.1) + 0.5,
                false,
            );
            d.apply(Command::Press {
                ev,
                clicks: Clicks::Double,
            });
            d.apply(Command::Release(ev));
            assert!(matches!(d.session.phase(), Phase::Text(_)));
            assert!(d.session.in_group(Placed::Drawing(1)));
            let edited = d.layout.texts[1].expect("the edited text");
            assert_eq!(
                d.layout.text_frames[0],
                Some(d.layout.text_frame(edited.rect))
            );
            assert!(d.layout.group_frames.is_empty(), "one frame while edited");
        }
    }
}
