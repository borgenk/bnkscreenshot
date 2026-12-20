//! Scene items to pixels. Painting reads the session and the layout and
//! never changes them. The export paints annotations and drawings with the
//! same functions, so the image matches what was on screen.

use std::fmt::Write;

use crate::drawing::{self, center};
use crate::layout::{self, Chip, ChipKind, Label, Layout};
use crate::platform::geom::{Point, Rect};
use crate::render::canvas::Canvas;
use crate::render::shapes::{self, Outline, RectF};
use crate::render::text::Text;
use crate::scene::{Caret, Item, Stroke};
use crate::session::{Button, Choice, PopoverKind, PopupButton, Session};
use crate::style::{Size, Style, Swatch, Tool};
use crate::theme;

/// What painting reads, and the scratch it formats numbers into.
pub struct Painter<'a> {
    pub session: &'a Session,
    pub layout: &'a Layout,
    pub text: &'a mut Text,
    pub scratch: &'a mut String,
}

impl Painter<'_> {
    fn px(&self, logical: f64) -> i32 {
        self.layout.px(logical)
    }

    fn pxf(&self, logical: f64) -> f32 {
        (logical * self.layout.s) as f32
    }

    /// Repaint each rect from scratch: the frozen base (stride pixels per
    /// row), then every item that touches it. When the first item is the
    /// screen dim and the clip lies within the output bounds, the base copy
    /// and dim run in one pass.
    pub fn repaint(
        &mut self,
        canvas: &mut Canvas,
        base: &[u32],
        stride: i32,
        items: &[Item],
        rects: &[Rect],
    ) {
        for &rect in rects {
            let mut clipped = canvas.with_clip(rect);
            let all = self.layout.bounds;
            if let Some((&Item::Dim { exclude, alpha }, rest)) = items.split_first()
                && clipped.clip().intersect(&all) == clipped.clip()
            {
                copy_with_dim(&mut clipped, base, stride, all, exclude, alpha);
                self.paint(&mut clipped, rest);
            } else {
                clipped.copy_from(base, stride, rect);
                self.paint(&mut clipped, items);
            }
        }
    }

    /// Paint every item that touches the canvas's clip, in order.
    pub fn paint(&mut self, canvas: &mut Canvas, items: &[Item]) {
        let clip = canvas.clip();
        for item in items {
            if item.bounds(self.layout).intersects(&clip) {
                self.item(canvas, item);
            }
        }
    }

    fn item(&mut self, c: &mut Canvas, item: &Item) {
        match *item {
            Item::Dim { exclude, alpha } => self.dim(c, exclude, alpha),
            Item::SelectionOutline { rect, grips } => {
                self.selection_outline(c, rect);
                if grips {
                    self.grips(c, rect);
                }
            }
            Item::HoverOutline { rect } => {
                let w = self.px(theme::HOVER_OUTLINE_WIDTH).max(1);
                frame(c, rect, w, theme::HOVER_OUTLINE);
            }
            Item::Area {
                index,
                rect,
                hovered,
            } => self.area(c, index, rect, hovered),
            Item::ProvisionalArea { rect } => self.area_body(c, rect),
            Item::Marquee { rect } => {
                c.blend_rect(rect, theme::MARQUEE_FILL);
                frame(c, rect, self.px(1.0).max(1), theme::MARQUEE_LINE);
            }
            Item::Drawing {
                index,
                stroke,
                style,
                caret,
                ..
            } => self.drawing(c, index, stroke, &style, caret),
            Item::Selected { stroke, .. } => self.selected(c, stroke),
            Item::Marker { index, center, hot } => {
                self.badge(c, center, theme::MARKER, index, hot);
            }
            Item::Chip { chip, .. } => self.chip(c, &chip),
            Item::KeyBar { .. } => self.key_bar(c),
            Item::DeleteText { rect, hovered } => self.delete_text(c, rect, hovered),
            Item::Frame { rect, strong, .. } => {
                let color = if strong {
                    theme::ACCENT
                } else {
                    theme::TEXT_FRAME_HOVER
                };
                shapes::stroke_round_rect(
                    c,
                    RectF::from(rect),
                    self.pxf(theme::FRAME_RADIUS),
                    self.pxf(1.0).max(1.0),
                    color,
                );
            }
            Item::Toolbar {
                hovered,
                tool,
                style,
                markers_hidden,
                popover,
                ..
            } => self.toolbar(c, hovered, tool, style, markers_hidden, popover),
            Item::Popover {
                rect,
                kind,
                hovered,
                style,
            } => self.popover(c, rect, kind, hovered, style),
            Item::Popup { caret, hovered, .. } => self.popup(c, caret, hovered),
        }
    }

    fn dim(&self, c: &mut Canvas, exclude: Option<Rect>, alpha: u8) {
        let all = self.layout.bounds;
        let Some(ex) = exclude.map(|e| e.intersect(&all)).filter(|e| !e.is_empty()) else {
            c.dim(all, alpha);
            return;
        };
        c.dim(Rect::new(all.x, all.y, all.w, ex.y - all.y), alpha);
        c.dim(
            Rect::new(all.x, ex.bottom(), all.w, all.bottom() - ex.bottom()),
            alpha,
        );
        c.dim(Rect::new(all.x, ex.y, ex.x - all.x, ex.h), alpha);
        c.dim(
            Rect::new(ex.right(), ex.y, all.right() - ex.right(), ex.h),
            alpha,
        );
    }

    /// One logical pixel of white inside the rect and one of half black just
    /// outside it.
    fn selection_outline(&self, c: &mut Canvas, rect: Rect) {
        let w = self.px(1.0).max(1);
        frame(c, rect, w, theme::SELECTION_INNER);
        frame(c, rect.inflate(w), w, theme::SELECTION_OUTER);
    }

    /// A white square with a dark edge on each corner, and on the middle of
    /// each side long enough to hold three.
    fn grips(&self, c: &mut Canvas, rect: Rect) {
        let size = self.px(theme::GRIP_SIZE).max(3);
        let edge = self.px(1.0).max(1);
        let half = size / 2;
        let (mx, my) = (rect.x + rect.w / 2, rect.y + rect.h / 2);
        let xs = [rect.x, mx, rect.right()];
        let ys = [rect.y, my, rect.bottom()];
        let wide = rect.w >= 3 * size;
        let tall = rect.h >= 3 * size;
        for (i, &x) in xs.iter().enumerate() {
            for (j, &y) in ys.iter().enumerate() {
                let middle_x = i == 1;
                let middle_y = j == 1;
                if (middle_x && middle_y) || (middle_x && !wide) || (middle_y && !tall) {
                    continue;
                }
                let r = Rect::new(x - half, y - half, size, size);
                c.blend_rect(r, theme::SELECTION_OUTER);
                c.fill(r.inflate(-edge), theme::SELECTION_INNER);
            }
        }
    }

    fn area_body(&self, c: &mut Canvas, rect: Rect) {
        c.blend_rect(rect, theme::AREA_FILL);
        shapes::dashed_rect(
            c,
            rect,
            self.px(theme::AREA_STROKE).max(1),
            self.px(theme::AREA_DASH).max(1),
            self.px(theme::AREA_GAP).max(1),
            theme::AREA,
        );
    }

    fn area(&mut self, c: &mut Canvas, index: u16, rect: Rect, hovered: bool) {
        self.area_body(c, rect);
        self.badge(c, Point::new(rect.x, rect.y), theme::AREA, index, hovered);
    }

    /// A numbered disc: a marker, or an area's badge.
    fn badge(&mut self, c: &mut Canvas, at: Point, color: u32, index: u16, hot: bool) {
        let (cx, cy) = center(at);
        let r = self.pxf(if hot {
            theme::MARKER_RADIUS_HOT
        } else {
            theme::MARKER_RADIUS
        });
        let ring = self.pxf(theme::MARKER_RING);
        shapes::fill_circle(c, cx, cy, r, color);
        shapes::stroke_circle(c, cx, cy, r - ring / 2.0, ring, theme::WHITE);
        self.scratch.clear();
        let _ = write!(self.scratch, "{}", u32::from(index) + 1);
        let face = self.layout.faces.marker;
        let w = self.text.measure(face, self.scratch);
        let top = self.text.ink_top(face, '0');
        let baseline = (cy + top as f32 / 2.0).round() as i32;
        self.text.draw(
            c,
            face,
            (cx - w / 2.0, baseline),
            self.scratch,
            theme::WHITE,
        );
    }

    fn drawing(
        &mut self,
        c: &mut Canvas,
        index: u16,
        stroke: Stroke,
        style: &Style,
        caret: Option<Caret>,
    ) {
        let s = self.layout.s;
        // Drawings stay inside the selection.
        let Some(sel) = self.session.selection().map(|sel| sel.rect) else {
            return;
        };
        let mut c = c.with_clip(sel);
        let color = style.color.argb();
        match stroke {
            Stroke::Arrow { from, to } => {
                let width = drawing::stroke_width(style, s);
                let poly = drawing::arrow_polygon(from, to, width, s);
                let outline = drawing::stroke_outline(style, s).map(|w| Outline {
                    argb: style.color.outline_argb(),
                    width: w,
                });
                shapes::polygon(&mut c, &poly, color, outline);
            }
            Stroke::Line { from, to } => {
                let outline = drawing::stroke_outline(style, s).map(|w| Outline {
                    argb: style.color.outline_argb(),
                    width: w,
                });
                shapes::stroke_polyline(
                    &mut c,
                    &[center(from), center(to)],
                    drawing::stroke_width(style, s),
                    color,
                    outline,
                );
            }
            Stroke::Text { .. } => {
                let i = usize::from(index);
                let Some(b) = self.layout.texts.get(i).copied().flatten() else {
                    return;
                };
                let Some(d) = self.session.drawings().get(i) else {
                    return;
                };
                let text = d.text();
                if let Some(Caret {
                    selection: Some((a, z)),
                    ..
                }) = caret
                {
                    let xa = self.text.x_at(b.face, text, a);
                    let xz = self.text.x_at(b.face, text, z);
                    let r = Rect::new(
                        b.rect.x + xa.round() as i32,
                        b.rect.y,
                        (xz - xa).round() as i32,
                        b.rect.h,
                    );
                    c.blend_rect(r, theme::TEXT_SELECTION);
                }
                let outline =
                    drawing::text_outline(style, s).map(|w| (style.color.outline_argb(), w));
                self.text.draw_outlined(
                    &mut c,
                    b.face,
                    (b.rect.x as f32, b.baseline),
                    text,
                    color,
                    outline,
                );
                if let Some(caret) = caret.filter(|k| k.visible) {
                    let x = b.rect.x as f32 + self.text.x_at(b.face, text, caret.caret);
                    let top = b.rect.y as f32;
                    let bottom = b.rect.bottom() as f32;
                    let outline = Outline {
                        argb: style.color.outline_argb(),
                        width: self.pxf(1.0),
                    };
                    shapes::stroke_polyline(
                        &mut c,
                        &[(x, top + 1.0), (x, bottom - 1.0)],
                        self.pxf(2.0),
                        color,
                        Some(outline),
                    );
                }
            }
        }
    }

    fn selected(&mut self, c: &mut Canvas, stroke: Stroke) {
        match stroke {
            Stroke::Arrow { from, to } | Stroke::Line { from, to } => {
                let r = self.pxf(theme::HANDLE_RADIUS);
                let ring = self.pxf(theme::HANDLE_RING);
                for p in [from, to] {
                    let (x, y) = center(p);
                    shapes::fill_circle(c, x, y, r, theme::WHITE);
                    shapes::stroke_circle(c, x, y, r - ring / 2.0, ring, theme::ACCENT);
                }
            }
            Stroke::Text { .. } => {}
        }
    }

    fn chip(&mut self, c: &mut Canvas, chip: &Chip) {
        let r = RectF::from(chip.rect);
        shapes::fill_round_rect(c, r, self.pxf(theme::CHIP_RADIUS), theme::CHIP_BG);
        match chip.kind {
            ChipKind::Size(..) => {
                self.text.draw(
                    c,
                    chip.face,
                    (chip.text_x, chip.baseline),
                    &self.layout.size_label,
                    theme::CHIP_TEXT,
                );
            }
            ChipKind::Tooltip(b) => {
                let label = layout::tooltip(b, self.session);
                self.text.draw(
                    c,
                    chip.face,
                    (chip.text_x, chip.baseline),
                    label,
                    theme::CHIP_TEXT,
                );
            }
            ChipKind::Comment(i) => {
                let Some(a) = self.session.annotations().get(i) else {
                    return;
                };
                let (preview, cut) = layout::comment_preview(&a.comment);
                self.text.draw(
                    c,
                    chip.face,
                    (chip.text_x, chip.baseline),
                    preview,
                    theme::CHIP_TEXT,
                );
                if cut {
                    let x = chip.text_x + self.text.measure(chip.face, preview);
                    self.text.draw(
                        c,
                        chip.face,
                        (x, chip.baseline),
                        layout::ELLIPSIS,
                        theme::CHIP_TEXT,
                    );
                }
            }
        }
    }

    /// The key bar: each key on a cap with what it does.
    fn key_bar(&mut self, c: &mut Canvas) {
        let Some(bar) = self.layout.key_bar else {
            return;
        };
        let rect = RectF::from(bar.rect);
        shapes::fill_round_rect(c, rect, self.pxf(theme::PANEL_RADIUS), theme::CHIP_BG);
        let radius = self.pxf(theme::KEY_RADIUS);
        let border = self.pxf(1.0);
        for (cap, name, what) in bar.keys.into_iter().flatten() {
            let r = RectF::from(cap);
            shapes::fill_round_rect(c, r, radius, theme::KEY_BG);
            shapes::stroke_round_rect(c, r, radius, border, theme::KEY_BORDER);
            self.label(c, &name, theme::CHIP_TEXT);
            self.label(c, &what, theme::CAPTION);
        }
    }

    /// A round button with a cross, red while the pointer is on it.
    fn delete_text(&mut self, c: &mut Canvas, rect: Rect, hovered: bool) {
        let r = rect.w as f32 / 2.0;
        let (cx, cy) = (rect.x as f32 + r, rect.y as f32 + r);
        if hovered {
            shapes::fill_circle(c, cx, cy, r, theme::DELETE_HOT);
        } else {
            let ring = self.pxf(1.0);
            shapes::fill_circle(c, cx, cy, r, theme::DELETE_BG);
            shapes::stroke_circle(c, cx, cy, r - ring / 2.0, ring, theme::DELETE_RING);
        }
        let arm = self.pxf(theme::DELETE_CROSS);
        let width = self.pxf(theme::ICON_STROKE);
        for (dx, dy) in [(arm, arm), (arm, -arm)] {
            shapes::stroke_polyline(
                c,
                &[(cx - dx, cy - dy), (cx + dx, cy + dy)],
                width,
                theme::DELETE_ICON,
                None,
            );
        }
    }

    fn label(&mut self, c: &mut Canvas, label: &Label, argb: u32) {
        self.text
            .draw(c, label.face, (label.x, label.baseline), label.text, argb);
    }

    fn toolbar(
        &mut self,
        c: &mut Canvas,
        hovered: Option<Button>,
        tool: Tool,
        style: Style,
        markers_hidden: bool,
        popover: Option<PopoverKind>,
    ) {
        let Some(t) = &self.layout.toolbar else {
            return;
        };
        let rect = RectF::from(t.rect);
        let border = self.pxf(1.0);
        let radius = self.pxf(theme::PANEL_RADIUS);
        shapes::fill_round_rect(c, rect, radius, theme::TOOLBAR_BG);
        shapes::stroke_round_rect(c, rect, radius, border, theme::TOOLBAR_BORDER);
        for sep in &t.separators {
            c.fill(*sep, theme::SEPARATOR);
        }
        let back = self.pxf(theme::BUTTON_BACK);
        let back_radius = self.pxf(theme::BUTTON_RADIUS);
        for &(b, r) in &t.buttons {
            let (cx, cy) = (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0);
            let active = match b {
                Button::Select => tool == Tool::Select,
                Button::Comment => tool == Tool::Comment,
                Button::Arrow => tool == Tool::Arrow,
                Button::Line => tool == Tool::Line,
                Button::Text => tool == Tool::Text,
                Button::Color => popover == Some(PopoverKind::Color),
                Button::Size => popover == Some(PopoverKind::Size),
                _ => false,
            };
            let square = centered(cx, cy, back);
            if active {
                shapes::fill_round_rect(c, square, back_radius, theme::BUTTON_ACTIVE);
            } else if hovered == Some(b) {
                shapes::fill_round_rect(c, square, back_radius, theme::BUTTON_HOVER);
            }
            let ink = if active {
                theme::ICON_ACTIVE
            } else {
                theme::ICON
            };
            self.button_icon(c, b, (cx, cy), ink, style, markers_hidden);
        }
    }

    fn button_icon(
        &self,
        c: &mut Canvas,
        b: Button,
        (cx, cy): (f32, f32),
        ink: u32,
        style: Style,
        markers_hidden: bool,
    ) {
        match b {
            Button::Color => {
                let r = self.pxf(theme::COLOR_BUTTON_RADIUS);
                let ring = self.pxf(theme::COLOR_BUTTON_RING);
                shapes::fill_circle(c, cx, cy, r, style.color.argb());
                shapes::stroke_circle(c, cx, cy, r - ring / 2.0, ring, theme::SWATCH_RING_COLOR);
            }
            Button::Size => {
                let r = self.pxf(size_dot(style.size));
                shapes::fill_circle(c, cx, cy, r, ink);
            }
            Button::Outline => {
                shapes::fill_circle(c, cx, cy, self.pxf(4.5), ink);
                let ring = if style.outline { ink } else { theme::ICON_OFF };
                shapes::stroke_circle(
                    c,
                    cx,
                    cy,
                    self.pxf(8.0) - self.pxf(1.0),
                    self.pxf(2.0),
                    ring,
                );
            }
            _ => {
                let color = if b == Button::Copy { theme::GREEN } else { ink };
                self.icon(c, b, (cx, cy), color, markers_hidden);
            }
        }
    }

    /// A stroked icon drawn from points in a 24-unit box centered on (cx, cy).
    fn icon(
        &self,
        c: &mut Canvas,
        b: Button,
        (cx, cy): (f32, f32),
        color: u32,
        markers_hidden: bool,
    ) {
        let k = self.pxf(theme::ICON_BOX) / 24.0;
        let width = self.pxf(theme::ICON_STROKE);
        let map = |p: &(f32, f32)| (cx + (p.0 - 12.0) * k, cy + (p.1 - 12.0) * k);
        let mut line = |points: &[(f32, f32)]| {
            let mut mapped = [(0.0f32, 0.0f32); 16];
            let n = points.len().min(mapped.len());
            for (slot, p) in mapped.iter_mut().zip(points) {
                *slot = map(p);
            }
            shapes::stroke_polyline(c, mapped.get(..n).unwrap_or(&[]), width, color, None);
        };
        match b {
            Button::Select => line(&[
                (6.0, 3.0),
                (6.0, 19.0),
                (10.0, 15.5),
                (12.5, 21.0),
                (15.0, 20.0),
                (12.5, 14.5),
                (18.0, 14.5),
                (6.0, 3.0),
            ]),
            Button::Comment => line(&[
                (4.0, 5.0),
                (20.0, 5.0),
                (20.0, 16.0),
                (11.0, 16.0),
                (6.0, 20.0),
                (6.0, 16.0),
                (4.0, 16.0),
                (4.0, 5.0),
            ]),
            Button::Arrow => {
                line(&[(5.0, 19.0), (18.0, 6.0)]);
                line(&[(9.0, 6.0), (18.0, 6.0), (18.0, 15.0)]);
            }
            Button::Line => line(&[(5.0, 19.0), (19.0, 5.0)]),
            Button::Text => {
                line(&[(5.0, 5.0), (19.0, 5.0)]);
                line(&[(12.0, 5.0), (12.0, 19.0)]);
                line(&[(9.0, 19.0), (15.0, 19.0)]);
            }
            Button::Eye => {
                line(&[
                    (2.0, 12.0),
                    (5.0, 7.5),
                    (9.0, 5.2),
                    (12.0, 5.0),
                    (15.0, 5.2),
                    (19.0, 7.5),
                    (22.0, 12.0),
                    (19.0, 16.5),
                    (15.0, 18.8),
                    (12.0, 19.0),
                    (9.0, 18.8),
                    (5.0, 16.5),
                    (2.0, 12.0),
                ]);
                let (x, y) = map(&(12.0, 12.0));
                shapes::fill_circle(c, x, y, 3.0 * k, color);
                if markers_hidden {
                    shapes::stroke_polyline(
                        c,
                        &[map(&(3.0, 3.0)), map(&(21.0, 21.0))],
                        width,
                        color,
                        None,
                    );
                }
            }
            Button::Crop => {
                line(&[(6.0, 2.0), (6.0, 18.0), (22.0, 18.0)]);
                line(&[(2.0, 6.0), (18.0, 6.0), (18.0, 22.0)]);
            }
            Button::Trash => {
                line(&[(3.0, 6.0), (21.0, 6.0)]);
                line(&[(8.0, 6.0), (8.0, 4.0), (16.0, 4.0), (16.0, 6.0)]);
                line(&[(5.0, 6.0), (6.0, 21.0), (18.0, 21.0), (19.0, 6.0)]);
                line(&[(10.0, 10.0), (10.0, 17.0)]);
                line(&[(14.0, 10.0), (14.0, 17.0)]);
            }
            Button::Image => {
                line(&[
                    (3.0, 5.0),
                    (21.0, 5.0),
                    (21.0, 19.0),
                    (3.0, 19.0),
                    (3.0, 5.0),
                ]);
                line(&[
                    (3.0, 16.0),
                    (9.0, 11.0),
                    (14.0, 15.5),
                    (17.0, 13.0),
                    (21.0, 16.5),
                ]);
                let (x, y) = map(&(16.0, 9.5));
                shapes::fill_circle(c, x, y, 1.75 * k, color);
            }
            Button::Copy => line(&[(5.0, 12.5), (10.0, 17.5), (19.0, 7.0)]),
            Button::Cancel => {
                line(&[(6.0, 6.0), (18.0, 18.0)]);
                line(&[(18.0, 6.0), (6.0, 18.0)]);
            }
            Button::Color | Button::Size | Button::Outline => {}
        }
    }

    fn popover(
        &self,
        c: &mut Canvas,
        rect: Rect,
        kind: PopoverKind,
        hovered: Option<Choice>,
        style: Style,
    ) {
        let Some(p) = &self.layout.popover else {
            return;
        };
        let r = RectF::from(rect);
        let radius = self.pxf(theme::PANEL_RADIUS);
        shapes::fill_round_rect(c, r, radius, theme::TOOLBAR_BG);
        shapes::stroke_round_rect(c, r, radius, self.pxf(1.0), theme::TOOLBAR_BORDER);
        let back = self.pxf(theme::BUTTON_BACK);
        let back_radius = self.pxf(theme::BUTTON_RADIUS);
        for &(choice, slot) in p.slots() {
            let (cx, cy) = (
                slot.x as f32 + slot.w as f32 / 2.0,
                slot.y as f32 + slot.h as f32 / 2.0,
            );
            let current = match choice {
                Choice::Swatch(s) => s == style.color,
                Choice::Size(s) => s == style.size,
            };
            let square = centered(cx, cy, back);
            if kind == PopoverKind::Size && current {
                shapes::fill_round_rect(c, square, back_radius, theme::BUTTON_ACTIVE);
            } else if hovered == Some(choice) {
                shapes::fill_round_rect(c, square, back_radius, theme::BUTTON_HOVER);
            }
            match choice {
                Choice::Swatch(s) => {
                    let radius = self.pxf(theme::SWATCH_RADIUS);
                    shapes::fill_circle(c, cx, cy, radius, s.argb());
                    // A faint edge keeps the black swatch visible on the
                    // dark popover.
                    if s == Swatch::Black {
                        let edge = self.pxf(1.0);
                        shapes::stroke_circle(
                            c,
                            cx,
                            cy,
                            radius - edge / 2.0,
                            edge,
                            theme::ICON_OFF,
                        );
                    }
                    if current {
                        let ring = self.pxf(theme::SWATCH_RING);
                        shapes::stroke_circle(
                            c,
                            cx,
                            cy,
                            self.pxf(theme::SWATCH_RING_RADIUS) - ring / 2.0,
                            ring,
                            theme::SWATCH_RING_COLOR,
                        );
                    }
                }
                Choice::Size(s) => {
                    let ink = if current {
                        theme::ICON_ACTIVE
                    } else {
                        theme::ICON
                    };
                    shapes::fill_circle(c, cx, cy, self.pxf(size_dot(s)), ink);
                }
            }
        }
    }

    fn popup(&mut self, c: &mut Canvas, caret: Caret, hovered: Option<PopupButton>) {
        let Some(p) = &self.layout.popup else {
            return;
        };
        let Some(field) = self.session.field() else {
            return;
        };
        let card = RectF::from(p.rect);
        let radius = self.pxf(theme::PANEL_RADIUS);
        shapes::fill_round_rect(c, card, radius, theme::POPUP_BG);
        shapes::stroke_round_rect(c, card, radius, self.pxf(1.0), theme::POPUP_BORDER);
        self.text.draw_ellipsized(
            c,
            self.layout.faces.title,
            (p.title_x, p.title_baseline),
            &self.layout.title,
            theme::POPUP_TITLE,
            p.title_width,
        );

        let f = RectF::from(p.field);
        let fr = self.pxf(theme::FIELD_RADIUS);
        shapes::fill_round_rect(c, f, fr, theme::FIELD_BG);
        shapes::stroke_round_rect(c, f, fr, self.pxf(1.0), theme::FIELD_BORDER);

        let face = self.layout.faces.field;
        let text = field.text();
        let mut inner = c.with_clip(p.text);
        if text.is_empty() {
            self.text.draw(
                &mut inner,
                face,
                (p.text.x as f32, p.text.y + p.baseline),
                theme::PLACEHOLDER_TEXT,
                theme::PLACEHOLDER,
            );
        }
        let caret_line = p.line_of(caret.caret);
        for (row, range) in p
            .lines
            .iter()
            .enumerate()
            .skip(p.first)
            .take(theme::FIELD_MAX_LINES)
        {
            let top = p.text.y + (row - p.first) as i32 * p.line_height;
            let line = text.get(range.clone()).unwrap_or("");
            if let Some((a, z)) = caret.selection {
                let a = a.clamp(range.start, range.end);
                let z = z.clamp(range.start, range.end);
                if z > a {
                    let xa = self.text.x_at(face, line, a - range.start);
                    let xz = self.text.x_at(face, line, z - range.start);
                    inner.blend_rect(
                        Rect::new(
                            p.text.x + xa.round() as i32,
                            top,
                            (xz - xa).round().max(1.0) as i32,
                            p.line_height,
                        ),
                        theme::TEXT_SELECTION,
                    );
                }
            }
            self.text.draw(
                &mut inner,
                face,
                (p.text.x as f32, top + p.baseline),
                line,
                theme::FIELD_TEXT,
            );
            if caret.visible && row == caret_line {
                let x = p.text.x as f32
                    + self
                        .text
                        .x_at(face, line, caret.caret.saturating_sub(range.start));
                let w = self.pxf(theme::CARET_WIDTH);
                shapes::fill_round_rect(
                    &mut inner,
                    RectF::new(x, top as f32, w, p.line_height as f32),
                    0.0,
                    theme::CARET,
                );
            }
        }

        for b in p.buttons.iter().flatten() {
            let r = RectF::from(b.rect);
            let label = b.label;
            match b.button {
                PopupButton::Confirm => {
                    shapes::fill_round_rect(c, r, self.pxf(theme::BUTTON_RADIUS), theme::GREEN);
                    self.text
                        .draw(c, b.face, (b.text_x, b.baseline), label, theme::WHITE);
                }
                PopupButton::Cancel | PopupButton::Delete => {
                    if hovered == Some(b.button) {
                        let radius = self.pxf(theme::BUTTON_RADIUS);
                        shapes::fill_round_rect(c, r, radius, theme::BUTTON_HOVER);
                    }
                    let color = if b.button == PopupButton::Delete {
                        theme::DANGER
                    } else {
                        theme::POPUP_TITLE
                    };
                    self.text
                        .draw(c, b.face, (b.text_x, b.baseline), label, color);
                }
            }
        }
    }
}

/// Copy the base into c with alpha dimming everywhere outside exclude.
fn copy_with_dim(
    c: &mut Canvas,
    base: &[u32],
    stride: i32,
    all: Rect,
    exclude: Option<Rect>,
    alpha: u8,
) {
    let Some(ex) = exclude.map(|e| e.intersect(&all)).filter(|e| !e.is_empty()) else {
        c.copy_dimmed_from(base, stride, all, alpha);
        return;
    };
    c.copy_from(base, stride, ex);
    for band in [
        Rect::new(all.x, all.y, all.w, ex.y - all.y),
        Rect::new(all.x, ex.bottom(), all.w, all.bottom() - ex.bottom()),
        Rect::new(all.x, ex.y, ex.x - all.x, ex.h),
        Rect::new(ex.right(), ex.y, all.right() - ex.right(), ex.h),
    ] {
        c.copy_dimmed_from(base, stride, band, alpha);
    }
}

/// The square of side size centered on (cx, cy).
fn centered(cx: f32, cy: f32, size: f32) -> RectF {
    RectF {
        x: cx - size / 2.0,
        y: cy - size / 2.0,
        w: size,
        h: size,
    }
}

/// A border w pixels wide inside rect.
fn frame(c: &mut Canvas, rect: Rect, w: i32, argb: u32) {
    let w = w.min(rect.w / 2).min(rect.h / 2).max(1);
    c.blend_rect(Rect::new(rect.x, rect.y, rect.w, w), argb);
    c.blend_rect(Rect::new(rect.x, rect.bottom() - w, rect.w, w), argb);
    c.blend_rect(Rect::new(rect.x, rect.y + w, w, rect.h - 2 * w), argb);
    c.blend_rect(
        Rect::new(rect.right() - w, rect.y + w, w, rect.h - 2 * w),
        argb,
    );
}

fn size_dot(size: Size) -> f64 {
    theme::SIZE_DOTS.get(size.index()).copied().unwrap_or(4.0)
}

#[cfg(test)]
mod tests {
    use crate::paint::copy_with_dim;
    use crate::platform::geom::Rect;
    use crate::render::canvas::Canvas;

    #[test]
    fn copy_with_dim_matches_copy_then_dim_around_exclude() {
        let (w, h) = (32, 24);
        let all = Rect::new(0, 0, w, h);
        let base: Vec<u32> = (0..(w * h) as u32)
            .map(|i| 0xff00_0000 | (((i * 5) & 0xff) << 16) | (((i * 11) & 0xff) << 8) | (i & 0xff))
            .collect();
        for exclude in [None, Some(Rect::new(8, 6, 14, 10))] {
            for clip in [all, Rect::new(4, 4, 20, 12)] {
                let mut fused = vec![0xff112233u32; (w * h) as usize];
                let mut separate = fused.clone();
                {
                    let mut c = Canvas::new(&mut fused, w, h, w).expect("canvas");
                    copy_with_dim(&mut c.with_clip(clip), &base, w, all, exclude, 115);
                }
                {
                    let mut c = Canvas::new(&mut separate, w, h, w).expect("canvas");
                    let mut c = c.with_clip(clip);
                    c.copy_from(&base, w, clip);
                    match exclude {
                        None => c.dim(all, 115),
                        Some(ex) => {
                            c.dim(Rect::new(all.x, all.y, all.w, ex.y - all.y), 115);
                            c.dim(
                                Rect::new(all.x, ex.bottom(), all.w, all.bottom() - ex.bottom()),
                                115,
                            );
                            c.dim(Rect::new(all.x, ex.y, ex.x - all.x, ex.h), 115);
                            c.dim(
                                Rect::new(ex.right(), ex.y, all.right() - ex.right(), ex.h),
                                115,
                            );
                        }
                    }
                }
                assert_eq!(fused, separate, "exclude={exclude:?} clip={clip:?}");
            }
        }
    }
}
